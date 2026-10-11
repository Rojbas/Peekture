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

use crate::objects::{draw_object, is_layered, rasterize_layer};
use crate::pixels::{image_to_pixmap, pixmap_to_image};
use crate::{RenderOptions, apply_effects};
use snapcraft_doc::{Document, Object, ObjectKind, Pt};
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

    /// Composite base + annotations, reusing cached work where possible.
    pub fn render_canvas(&mut self, doc: &Document, opts: &RenderOptions) -> Pixmap {
        let ptr = Arc::as_ptr(&doc.base) as usize;
        if self.base.as_ref().is_none_or(|(p, _)| *p != ptr) {
            self.base = Some((ptr, image_to_pixmap(&doc.base)));
        }
        let mut pm = self
            .base
            .as_ref()
            .map(|(_, b)| b.clone())
            .expect("base cached above");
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
            let (ox, oy, local) = local_object(obj);
            let key = layer_key(&local);
            let hit = self.layers.get(&obj.id).is_some_and(|l| l.key == key);
            if !hit {
                match rasterize_layer(&local) {
                    Some(layer) => {
                        self.layers.insert(
                            obj.id,
                            CachedLayer {
                                key,
                                pm: layer,
                                used: true,
                            },
                        );
                    }
                    None => continue,
                }
            }
            if let Some(l) = self.layers.get_mut(&obj.id) {
                l.used = true;
                pm.draw_pixmap(
                    ox,
                    oy,
                    l.pm.as_ref(),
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
    use snapcraft_doc::{Color, ObjectKind, Rect, Style};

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
}
