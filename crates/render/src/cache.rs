//! Incremental rendering for the interactive canvas.
//!
//! Re-rasterizing every annotation (text shaping, shadow blur) on every frame
//! gets slow with many objects. [`RenderCache`] keeps:
//! * the premultiplied base image, keyed by its `Arc` pointer, and
//! * one finished layer (object + shadow + opacity) per vector object, keyed
//!   by the object's content relative to its own origin — so moving an object
//!   by whole pixels reuses its layer.
//!
//! Raster-effect objects (blur, spotlight, magnify, highlight) depend on the
//! pixels below them and are always drawn live.

use crate::objects::{draw_object, is_layered, rasterize_layer, rasterize_layer_sized};
use crate::pixels::{image_to_pixmap, pixmap_to_image};
use crate::{RenderOptions, apply_effects};
use image::RgbaImage;
use peekture_doc::{Document, Object, ObjectKind, Pt};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use tiny_skia::{Pixmap, PixmapPaint, Transform};

struct CachedLayer {
    key: u64,
    pm: Pixmap,
    used: bool,
}

#[derive(Default)]
pub struct RenderCache {
    base: Option<(usize, Pixmap)>,
    layers: HashMap<u64, CachedLayer>,
}

/// Pixels ready for display.
pub struct DisplayImage {
    pub width: u32,
    pub height: u32,
    /// RGBA bytes; premultiplied when `premultiplied` is true.
    pub data: Vec<u8>,
    pub premultiplied: bool,
    /// Document origin inside the image (effects can add margins).
    pub origin: Pt,
}

fn layer_key(local: &Object) -> u64 {
    let mut h = DefaultHasher::new();
    match &local.kind {
        // Never format pixel buffers; identify them by allocation instead.
        ObjectKind::Image { rect, pixels } => {
            format!("{rect:?}").hash(&mut h);
            (Arc::as_ptr(pixels) as usize).hash(&mut h);
        }
        k => format!("{k:?}").hash(&mut h),
    }
    format!("{:?}", local.style).hash(&mut h);
    h.finish()
}

impl RenderCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// The base pixels were edited in place inside `region` (x, y, width,
    /// height), as the eraser does while it is dragged. The base is cached by
    /// its allocation, which such an edit does not change, so without this the
    /// canvas would keep showing the old pixels. Only the region is converted.
    pub fn base_edited(&mut self, base: &Arc<RgbaImage>, region: (u32, u32, u32, u32)) {
        let Some((ptr, pm)) = &mut self.base else {
            return;
        };
        if (pm.width(), pm.height()) != base.dimensions() {
            self.base = None;
            return;
        }
        *ptr = Arc::as_ptr(base) as usize;
        let (x, y, w, h) = region;
        let stride = base.width() as usize * 4;
        let (x0, x1) = (
            x.min(base.width()) as usize * 4,
            (x + w).min(base.width()) as usize * 4,
        );
        let (src, dst) = (base.as_raw(), pm.data_mut());
        for row in y.min(base.height())..(y + h).min(base.height()) {
            let at = row as usize * stride;
            let (Some(s), Some(d)) = (src.get(at + x0..at + x1), dst.get_mut(at + x0..at + x1))
            else {
                continue;
            };
            for (s, d) in s
                .as_chunks::<4>()
                .0
                .iter()
                .zip(d.as_chunks_mut::<4>().0.iter_mut())
            {
                let [r, g, b, a] = *s;
                let mul = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
                *d = [mul(r), mul(g), mul(b), a];
            }
        }
    }

    /// Composite base + annotations, reusing cached work where possible.
    pub fn render_canvas(&mut self, doc: &Document, opts: &RenderOptions) -> Pixmap {
        let ptr = Arc::as_ptr(&doc.base) as usize;
        let mut pm = match &self.base {
            Some((p, b)) if *p == ptr => b.clone(),
            _ => {
                let b = image_to_pixmap(&doc.base);
                self.base = Some((ptr, b.clone()));
                b
            }
        };
        for l in self.layers.values_mut() {
            l.used = false;
        }
        for obj in &doc.objects {
            if Some(obj.id) == opts.skip_object {
                continue;
            }
            if !is_layered(obj) {
                draw_object(&mut pm, obj);
                continue;
            }
            if let Some((ox, oy, layer)) = self.layer(obj) {
                pm.draw_pixmap(
                    ox,
                    oy,
                    layer.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
        }
        // Forget layers of deleted objects.
        self.layers.retain(|_, l| l.used);
        pm
    }

    /// The object's finished layer and its canvas position, reused from the
    /// cache when the object only moved by whole pixels.
    fn layer(&mut self, obj: &Object) -> Option<(i32, i32, &Pixmap)> {
        let (ox, oy, local) = local_object(obj);
        let key = layer_key(&local);
        if self.layers.get(&obj.id).is_none_or(|l| l.key != key) {
            let pm = rasterize_layer(&local)?;
            self.layers.insert(
                obj.id,
                CachedLayer {
                    key,
                    pm,
                    used: true,
                },
            );
        }
        let l = self.layers.get_mut(&obj.id)?;
        l.used = true;
        Some((ox, oy, &l.pm))
    }

    /// `objs` as [`Self::render_overlay`] draws them, but at `scale` image
    /// pixels per document pixel and only the part inside `view` (document
    /// coordinates): for the screen, while they are dragged far past the
    /// image. The cost is that of the part on screen at screen resolution,
    /// however far they reach. Returns the image and the document rectangle
    /// it covers; `None` as for [`Self::render_overlay`], or when nothing of
    /// them is in view.
    pub fn render_overlay_in_view(
        &self,
        objs: &[&Object],
        scale: f32,
        view: peekture_doc::Rect,
    ) -> Option<(DisplayImage, peekture_doc::Rect)> {
        if objs.iter().any(|o| !is_layered(o)) || !(scale.is_finite() && scale > 0.0) {
            return None;
        }
        let reach = objs
            .iter()
            .map(|o| o.bounds().expand(crate::objects::layer_margin(o)))
            .reduce(|a, b| a.union(&b))?;
        let area = reach.intersect(&view.normalized());
        if area.width() < 1.0 || area.height() < 1.0 {
            return None;
        }
        // Whole document pixels, so the picture lines up with the canvas.
        let area = peekture_doc::Rect::new(
            Pt::new(area.min.x.floor(), area.min.y.floor()),
            Pt::new(area.max.x.ceil(), area.max.y.ceil()),
        );
        let w = (area.width() * scale).ceil().max(1.0) as u32;
        let h = (area.height() * scale).ceil().max(1.0) as u32;
        let mut pm = Pixmap::new(w, h)?;
        for obj in objs {
            let mut local = (*obj).clone();
            local.translate(Pt::new(-area.min.x, -area.min.y));
            local.scale(scale, scale);
            if let Some(l) = rasterize_layer_sized(&local, w, h) {
                pm.draw_pixmap(
                    0,
                    0,
                    l.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
        }
        Some((
            DisplayImage {
                width: pm.width(),
                height: pm.height(),
                data: pm.take(),
                premultiplied: true,
                origin: Pt::new(-area.min.x, -area.min.y),
            },
            area,
        ))
    }

    /// `objs` drawn on their own and not clipped to the canvas, for the
    /// screen to show above the rest of the document while they are
    /// dragged. The image's `origin` is the document origin inside it.
    /// `None` when one of them is drawn from the pixels below it (blur,
    /// spotlight, magnify, highlight).
    pub fn render_overlay(&mut self, objs: &[&Object]) -> Option<DisplayImage> {
        let mut parts = Vec::with_capacity(objs.len());
        for obj in objs {
            if !is_layered(obj) {
                return None;
            }
            let (x, y, l) = self.layer(obj)?;
            parts.push((obj.id, x, y, l.width() as i32, l.height() as i32));
        }
        let x0 = parts.iter().map(|p| p.1).min()?;
        let y0 = parts.iter().map(|p| p.2).min()?;
        let x1 = parts.iter().map(|p| p.1 + p.3).max()?;
        let y1 = parts.iter().map(|p| p.2 + p.4).max()?;
        let mut pm = Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32)?;
        for (id, x, y, ..) in parts {
            if let Some(l) = self.layers.get(&id) {
                pm.draw_pixmap(
                    x - x0,
                    y - y0,
                    l.pm.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
        }
        Some(DisplayImage {
            width: pm.width(),
            height: pm.height(),
            data: pm.take(),
            premultiplied: true,
            origin: Pt::new(-x0 as f32, -y0 as f32),
        })
    }

    /// Render for the screen. Skips the un-premultiply pass when there are no
    /// whole-image effects.
    pub fn render_display(&mut self, doc: &Document, opts: &RenderOptions) -> DisplayImage {
        let pm = self.render_canvas(doc, opts);
        let (w, h) = (pm.width(), pm.height());
        if opts.canvas_only || (doc.effects.is_empty() && doc.corner_radius < 0.5) {
            return DisplayImage {
                width: w,
                height: h,
                data: pm.take(),
                premultiplied: true,
                origin: Pt::ZERO,
            };
        }
        let (img, origin) = apply_effects(pixmap_to_image(&pm), doc.corner_radius, &doc.effects);
        DisplayImage {
            width: img.width(),
            height: img.height(),
            data: img.into_raw(),
            premultiplied: false,
            origin,
        }
    }
}

/// The object moved so its layer starts at the origin; returns the integer
/// canvas position of that layer and the local copy.
fn local_object(obj: &Object) -> (i32, i32, Object) {
    let b = obj.bounds().expand(crate::objects::layer_margin(obj));
    let (ox, oy) = (b.min.x.floor(), b.min.y.floor());
    let mut local = obj.clone();
    local.translate(Pt::new(-ox, -oy));
    (ox as i32, oy as i32, local)
}

#[cfg(test)]
mod tests {
    use super::*;
    use peekture_doc::{Color, ObjectKind, Rect, Style};

    #[test]
    fn cached_render_matches_uncached() {
        let mut doc = Document::new(image::RgbaImage::from_pixel(
            120,
            90,
            image::Rgba([250, 250, 250, 255]),
        ));
        doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(10.0, 10.0, 40.0, 30.0),
            },
            Style {
                fill: Color::BLUE,
                ..Style::default()
            },
        );
        doc.add(
            ObjectKind::Arrow {
                a: Pt::new(5.0, 80.0),
                b: Pt::new(100.0, 20.0),
            },
            Style::default(),
        );
        doc.add(
            ObjectKind::Blur {
                rect: Rect::from_xywh(0.0, 0.0, 60.0, 60.0),
            },
            Style::default(),
        );
        let reference = crate::render_canvas(&doc, &RenderOptions::default());
        let mut cache = RenderCache::new();
        let first = cache.render_canvas(&doc, &RenderOptions::default());
        let second = cache.render_canvas(&doc, &RenderOptions::default());
        assert_eq!(first.data(), reference.data());
        assert_eq!(second.data(), reference.data());
    }

    #[test]
    fn an_in_place_edit_shows_after_base_edited() {
        let mut doc = Document::new(image::RgbaImage::from_pixel(
            60,
            40,
            image::Rgba([250, 250, 250, 255]),
        ));
        let mut cache = RenderCache::new();
        cache.render_canvas(&doc, &RenderOptions::default());
        // Edit in place, as the eraser does after its first dab: the
        // allocation stays the same, so the cache cannot notice by itself.
        let before = Arc::as_ptr(&doc.base);
        for (x, y) in [(10, 10), (11, 10), (59, 39)] {
            doc.base_mut()
                .put_pixel(x, y, image::Rgba([200, 0, 0, 128]));
        }
        assert_eq!(Arc::as_ptr(&doc.base), before);
        let stale = cache.render_canvas(&doc, &RenderOptions::default());
        assert_ne!(
            stale.data(),
            crate::render_canvas(&doc, &RenderOptions::default()).data()
        );

        cache.base_edited(&doc.base, (10, 10, 2, 1));
        // A region reaching past the image is clipped, not a crash.
        cache.base_edited(&doc.base, (58, 38, 10, 10));
        let fresh = cache.render_canvas(&doc, &RenderOptions::default());
        assert_eq!(
            fresh.data(),
            crate::render_canvas(&doc, &RenderOptions::default()).data()
        );
    }

    #[test]
    fn moving_by_whole_pixels_reuses_layer() {
        let mut doc = Document::new(image::RgbaImage::new(200, 200));
        let id = doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(10.0, 10.0, 40.0, 30.0),
            },
            Style::default(),
        );
        let mut cache = RenderCache::new();
        cache.render_canvas(&doc, &RenderOptions::default());
        let key = cache.layers[&id].key;
        doc.get_mut(id).unwrap().translate(Pt::new(7.0, 3.0));
        cache.render_canvas(&doc, &RenderOptions::default());
        assert_eq!(cache.layers[&id].key, key);
        let fresh = crate::render_canvas(&doc, &RenderOptions::default());
        assert_eq!(
            cache.render_canvas(&doc, &RenderOptions::default()).data(),
            fresh.data()
        );
    }

    #[test]
    fn the_overlay_reaches_past_the_canvas_and_skips_raster_effects() {
        let mut doc = Document::new(image::RgbaImage::new(100, 80));
        let arrow = doc.add(
            ObjectKind::Arrow {
                a: Pt::new(50.0, 40.0),
                b: Pt::new(160.0, 40.0),
            },
            Style::default(),
        );
        let blur = doc.add(
            ObjectKind::Blur {
                rect: Rect::from_xywh(0.0, 0.0, 20.0, 20.0),
            },
            Style::default(),
        );
        let mut cache = RenderCache::new();
        let pick = |id| {
            doc.objects
                .iter()
                .filter(|o| o.id == id)
                .collect::<Vec<_>>()
        };
        let over = cache.render_overlay(&pick(arrow)).unwrap();
        assert!(over.premultiplied);
        // Its right end is the arrow's head, 60 px past the canvas.
        let right = over.width as f32 - over.origin.x;
        assert!(right > 160.0, "ends at {right}");
        let head = |x: f32| {
            let (x, y) = (
                (x + over.origin.x) as usize,
                (40.0 + over.origin.y) as usize,
            );
            over.data[(y * over.width as usize + x) * 4 + 3]
        };
        assert!(head(150.0) > 200, "head not drawn");
        assert!(cache.render_overlay(&pick(blur)).is_none());
    }
}
