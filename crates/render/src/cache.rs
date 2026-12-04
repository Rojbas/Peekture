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

use crate::objects::{
    draw_object, is_layered, layer_margin, rasterize_layer, rasterize_layer_sized, shadow_at,
};
use crate::pixels::{image_to_pixmap, pixmap_into_image};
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
}

/// What the cache keeps of the base image (by its allocation).
enum CachedBase {
    /// Fully opaque: premultiplied it is the same bytes, so each render
    /// copies the document's own pixels and nothing more is kept. A large
    /// screenshot (always opaque) held a second full copy here
    /// (`an_opaque_base_is_not_copied_into_the_cache`).
    Opaque,
    /// With transparency: the base premultiplied, as tiny-skia draws on it.
    Premultiplied(Pixmap),
}

#[derive(Default)]
pub struct RenderCache {
    /// Keyed by the base's allocation, held weakly: a freed base's address
    /// cannot then be taken by a new one and its result reused for it.
    base: Option<(std::sync::Weak<RgbaImage>, CachedBase)>,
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
        let Some((ptr, cached)) = &mut self.base else {
            return;
        };
        let pm = match cached {
            CachedBase::Premultiplied(pm) => pm,
            // Still opaque: renders copy the edited pixels as they are. Made
            // see-through (the eraser): look at the whole base again.
            CachedBase::Opaque => {
                if !region_opaque(base, region) {
                    self.base = None;
                } else {
                    *ptr = Arc::downgrade(base);
                }
                return;
            }
        };
        if (pm.width(), pm.height()) != base.dimensions() {
            self.base = None;
            return;
        }
        *ptr = Arc::downgrade(base);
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

    /// Whether `base` is fully opaque (kept for its allocation, as renders do).
    pub fn base_is_opaque(&mut self, base: &Arc<RgbaImage>) -> bool {
        if self
            .base
            .as_ref()
            .is_none_or(|(p, _)| p.as_ptr() != Arc::as_ptr(base))
        {
            self.base = None;
            let cached = if is_opaque(base) {
                CachedBase::Opaque
            } else {
                CachedBase::Premultiplied(image_to_pixmap(base))
            };
            self.base = Some((Arc::downgrade(base), cached));
        }
        matches!(self.base, Some((_, CachedBase::Opaque)))
    }

    /// Composite base + annotations, reusing cached work where possible.
    pub fn render_canvas(&mut self, doc: &Document, opts: &RenderOptions) -> Pixmap {
        // A new base: the old one goes first (with it, three full copies were
        // alive), and an opaque one is not copied at all.
        self.base_is_opaque(&doc.base);
        let mut pm = match &self.base {
            Some((_, CachedBase::Premultiplied(b))) => b.clone(),
            _ => opaque_pixmap(&doc.base),
        };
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
        pm
    }

    /// The object's finished layer and its canvas position, reused from the
    /// cache when the object only moved by whole pixels.
    fn layer(&mut self, obj: &Object) -> Option<(i32, i32, &Pixmap)> {
        let (ox, oy, local) = local_object(obj);
        let key = layer_key(&local);
        if self.layers.get(&obj.id).is_none_or(|l| l.key != key) {
            let pm = rasterize_layer(&local)?;
            self.layers.insert(obj.id, CachedLayer { key, pm });
        }
        let l = self.layers.get(&obj.id)?;
        Some((ox, oy, &l.pm))
    }

    /// The cached layer of `obj` and its canvas position, when the cache
    /// holds one for the object as it is now.
    fn cached(&self, obj: &Object) -> Option<(i32, i32, &Pixmap)> {
        let (ox, oy, local) = local_object(obj);
        let l = self.layers.get(&obj.id)?;
        (l.key == layer_key(&local)).then_some((ox, oy, &l.pm))
    }

    /// `objs` drawn on their own, for the screen to show above the rest of
    /// the document while they are dragged: at `scale` pixels per document
    /// pixel, whole when that is at most twice the pixels of `view`
    /// (document coordinates) and otherwise only the part inside it, at
    /// most `max_side` pixels a side. The cost is about that of the view at
    /// screen resolution, however large the objects or far they reach, and
    /// they are not clipped to the canvas. Pixels lie on a grid
    /// of `1 / scale` document pixels from the document's origin, so the
    /// picture does not shift against the object from frame to frame.
    /// Returns the picture, the document rectangle it covers and whether it
    /// shows them whole; `None`
    /// when one of them is drawn from the pixels below it (blur, spotlight,
    /// magnify, highlight) or nothing of them is in view.
    pub fn render_overlay_in_view(
        &self,
        objs: &[&Object],
        scale: f32,
        view: peekture_doc::Rect,
        max_side: u32,
    ) -> Option<(DisplayImage, peekture_doc::Rect, bool)> {
        let s = scale;
        if objs.iter().any(|o| !is_layered(o)) || !(s.is_finite() && s > 0.0) || max_side == 0 {
            return None;
        }
        let reach = |o: &Object| o.bounds().expand(layer_margin(o));
        let all = objs.iter().map(|o| reach(o)).reduce(|a, b| a.union(&b))?;
        let all = snap(all, s)?;
        // Whole when that costs at most twice the pixels of the view: then each
        // object is drawn exactly as when placed. Larger, clipped to the view:
        // an edge cut by the clip can come out a few levels lighter or darker
        // (tiny-skia rounds a clipped line's ends anew).
        let (aw, ah) = sides(all, s);
        let (vw, vh) = sides(view.normalized(), s);
        let whole = aw <= max_side
            && ah <= max_side
            && u64::from(aw) * u64::from(ah) <= 2 * u64::from(vw) * u64::from(vh);
        // The shadow's blur near the view's edge reads pixels past it: draw
        // that much more, so the part in view is as it will be.
        let (offset, blur) = shadow_at(s);
        let clip = (3 * blur as i32 + offset.abs() + 2) as f32 / s;
        let mut area = if whole {
            all
        } else {
            snap(all.intersect(&view.normalized().expand(clip)), s)?
        };
        let (w, h) = sides(area, s);
        let (w, h) = (w.min(max_side), h.min(max_side));
        area.max = Pt::new(area.min.x + w as f32 / s, area.min.y + h as f32 / s);
        let mut pm = Pixmap::new(w, h)?;
        let paint = PixmapPaint::default();
        for obj in objs {
            // At full size an object whose layer is cached (moved, not
            // changed) is that layer: exact, and nothing is drawn again.
            if s == 1.0
                && let Some((ox, oy, l)) = self.cached(obj)
            {
                let (x, y) = (ox - area.min.x as i32, oy - area.min.y as i32);
                pm.draw_pixmap(x, y, l.as_ref(), &paint, Transform::identity(), None);
                continue;
            }
            // Its own part of the picture, so each object costs only its
            // own size on screen.
            let Some(sub) = snap(reach(obj).intersect(&area), s) else {
                continue;
            };
            let (pw, ph) = sides(sub, s);
            let at = (sub.min - area.min) * s;
            let origin = Pt::new(sub.min.x.floor(), sub.min.y.floor());
            let frac = (sub.min - origin) * s;
            let mut local = (*obj).clone();
            local.translate(Pt::new(-origin.x, -origin.y));
            let ts = Transform::from_row(s, 0.0, 0.0, s, -frac.x, -frac.y);
            if let Some(l) = rasterize_layer_sized(&local, pw, ph, ts) {
                let (x, y) = (at.x.round() as i32, at.y.round() as i32);
                pm.draw_pixmap(x, y, l.as_ref(), &paint, Transform::identity(), None);
            }
        }
        Some((
            DisplayImage {
                width: pm.width(),
                height: pm.height(),
                data: pm.take(),
                premultiplied: true,
                origin: Pt::new(-area.min.x * s, -area.min.y * s),
            },
            area,
            whole,
        ))
    }

    /// What the picture of `objs` from [`Self::render_overlay_in_view`] at
    /// `scale` depends on apart from where they are, and the position of the
    /// first one's layer: objects only moved together by whole pixels keep
    /// the key, and their whole picture is the old one moved by as much.
    pub fn overlay_key(objs: &[&Object], scale: f32) -> Option<(u64, (i32, i32))> {
        let mut h = DefaultHasher::new();
        scale.to_bits().hash(&mut h);
        let mut first = None;
        for o in objs {
            let (x, y, local) = local_object(o);
            let (fx, fy) = *first.get_or_insert((x, y));
            (x - fx, y - fy).hash(&mut h);
            layer_key(&local).hash(&mut h);
        }
        Some((h.finish(), first?))
    }

    /// Forget the layers of objects no longer in `doc`. Rendering part of a
    /// document (all but the objects being dragged) keeps the others'
    /// layers, so a dragged object's layer is still there on the next frame.
    pub fn prune(&mut self, doc: &Document) {
        self.layers
            .retain(|id, _| doc.objects.iter().any(|o| o.id == *id));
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
        let (img, origin) = apply_effects(pixmap_into_image(pm), doc.corner_radius, &doc.effects);
        DisplayImage {
            width: img.width(),
            height: img.height(),
            data: img.into_raw(),
            premultiplied: false,
            origin,
        }
    }
}

/// `r` grown to whole pixels of a grid of `1 / s` document pixels from the
/// document's origin; `None` when nothing of it is left.
fn snap(r: peekture_doc::Rect, s: f32) -> Option<peekture_doc::Rect> {
    let r = peekture_doc::Rect::new(
        Pt::new((r.min.x * s).floor() / s, (r.min.y * s).floor() / s),
        Pt::new((r.max.x * s).ceil() / s, (r.max.y * s).ceil() / s),
    );
    (r.width() > 0.0 && r.height() > 0.0).then_some(r)
}

/// Width and height in pixels of `r` (snapped with [`snap`]) at scale `s`.
fn sides(r: peekture_doc::Rect, s: f32) -> (u32, u32) {
    let side = |v: f32| (v * s).round().max(1.0) as u32;
    (side(r.width()), side(r.height()))
}

/// Whether every pixel of `img` is opaque.
fn is_opaque(img: &RgbaImage) -> bool {
    use rayon::prelude::*;
    img.as_raw()
        .par_chunks(4 * 4096)
        .all(|c| c.as_chunks::<4>().0.iter().all(|p| p[3] == 255))
}

/// Whether every pixel of `img` inside `region` (x, y, width, height) is opaque.
fn region_opaque(img: &RgbaImage, (x, y, w, h): (u32, u32, u32, u32)) -> bool {
    let (x1, y1) = ((x + w).min(img.width()), (y + h).min(img.height()));
    (y.min(y1)..y1).all(|yy| (x.min(x1)..x1).all(|xx| img.get_pixel(xx, yy).0[3] == 255))
}

/// An opaque image as a pixmap: premultiplied it is the same bytes.
fn opaque_pixmap(img: &RgbaImage) -> Pixmap {
    tiny_skia::IntSize::from_wh(img.width(), img.height())
        .and_then(|size| Pixmap::from_vec(img.as_raw().clone(), size))
        .unwrap_or_else(|| crate::pixels::new_pixmap(img.width(), img.height()))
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

    /// The box (x0, y0, x1, y1) of the pixels at least `min` opaque, in a
    /// `w`-wide premultiplied picture.
    fn ink(data: &[u8], w: usize, min: u8) -> Option<(usize, usize, usize, usize)> {
        let mut b: Option<(usize, usize, usize, usize)> = None;
        for (i, p) in data.as_chunks::<4>().0.iter().enumerate() {
            if p[3] >= min {
                let (x, y) = (i % w, i / w);
                b = Some(match b {
                    None => (x, y, x + 1, y + 1),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)),
                });
            }
        }
        b
    }

    #[test]
    fn an_object_drawn_small_is_its_full_size_picture_shrunk() {
        let mut doc = Document::new(image::RgbaImage::new(10, 10));
        let shadowed = Style {
            shadow: true,
            ..Style::default()
        };
        let objs = [
            doc.add(
                ObjectKind::Arrow {
                    a: Pt::new(40.0, 40.0),
                    b: Pt::new(360.0, 200.0),
                },
                shadowed.clone(),
            ),
            doc.add(
                ObjectKind::Text {
                    rect: Rect::from_xywh(40.0, 40.0, 200.0, 240.0),
                    text: "Several words that wrap onto a few lines of the box".into(),
                },
                // No box: the ink is the text, so a line more or less shows.
                Style {
                    font_size: 24.0,
                    fill: Color::rgba(0, 0, 0, 0),
                    stroke: Color::rgba(0, 0, 0, 0),
                    ..shadowed.clone()
                },
            ),
            doc.add(
                ObjectKind::Step {
                    center: Pt::new(80.0, 80.0),
                    number: 7,
                },
                Style {
                    font_size: 6.0,
                    fill: Color::BLUE,
                    ..shadowed
                },
            ),
        ];
        let cache = RenderCache::new();
        let view = Rect::from_xywh(0.0, 0.0, 400.0, 320.0);
        let mut wrong = Vec::new();
        for id in objs {
            let o = doc.get(id).unwrap();
            let (full, _, _) = cache.render_overlay_in_view(&[o], 1.0, view, 4096).unwrap();
            let (small, _, _) = cache
                .render_overlay_in_view(&[o], 0.25, view, 4096)
                .unwrap();
            // Ink of the object itself (and of its shadow, fainter).
            for min in [96, 8] {
                let b = |d: &DisplayImage| {
                    ink(&d.data, d.width as usize, min)
                        .map(|b| [b.0, b.1, b.2, b.3].map(|v| v as f32))
                };
                let want = b(&full).map(|b| b.map(|v| v * 0.25));
                let got = b(&small);
                let near =
                    |w: [f32; 4], g: [f32; 4]| w.iter().zip(&g).all(|(w, g)| (w - g).abs() <= 1.5);
                if !want.zip(got).is_some_and(|(w, g)| near(w, g)) {
                    wrong.push(format!(
                        "{} at alpha {min}: full size {want:?} / 4, small {got:?}",
                        o.kind.name()
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// At full size a dragged object is drawn exactly as the canvas will
    /// show it once placed, from its cached layer or afresh. One larger than
    /// twice the view is drawn only in view (and never more than `max_side`
    /// a side): an arrow 9000 px long was a picture that wide every frame,
    /// past the graphics card's texture limit. Its part in view is still the
    /// cached layer, or within a few levels of it on edges the clip cuts.
    #[test]
    fn a_dragged_object_is_drawn_as_placed_and_only_in_view_when_large() {
        let mut doc = Document::new(image::RgbaImage::new(10, 10));
        let shadow = Style {
            shadow: true,
            ..Style::default()
        };
        let arrow = |doc: &mut Document, to: f32| {
            let id = doc.add(
                ObjectKind::Arrow {
                    a: Pt::new(-300.0, 37.5),
                    b: Pt::new(to, 120.0),
                },
                shadow.clone(),
            );
            doc.get(id).unwrap().clone()
        };
        let short = arrow(&mut doc, 1500.0);
        let long = arrow(&mut doc, 9000.0);
        let mut cache = RenderCache::new();
        cache.render_canvas(&doc, &RenderOptions::default());
        // (object, view, max side, whole, how far off a fresh drawing may be)
        let wide = Rect::from_xywh(100.0, 20.0, 1600.0, 400.0);
        let narrow = Rect::from_xywh(100.0, 20.0, 800.0, 100.0);
        let cases = [
            (&short, wide, 4096, true, 0),
            (&long, narrow, 4096, false, 32),
            (&long, narrow, 300, false, 32),
        ];
        for (o, view, max_side, whole, slack) in cases {
            let (ox, oy, local) = local_object(o);
            let layer = rasterize_layer(&local).unwrap();
            for cached in [true, false] {
                let cache = if cached { &cache } else { &RenderCache::new() };
                let (over, area, _) = cache
                    .render_overlay_in_view(&[o], 1.0, view, max_side)
                    .unwrap();
                let (w, h) = (over.width as usize, over.height as usize);
                let case = format!("{}×{} view, cached {cached}", view.width(), view.height());
                assert!(
                    w <= max_side as usize && h <= max_side as usize,
                    "{case}: {w}×{h}"
                );
                assert_eq!((area.width(), area.height()), (w as f32, h as f32));
                if whole {
                    assert_eq!(
                        (w as u32, h as u32),
                        (layer.width(), layer.height()),
                        "{case}"
                    );
                } else {
                    assert!(w as f32 <= view.width() + 40.0, "{case}: {w} wide");
                }
                // Every pixel in view (and in the picture) against the layer.
                let mut worst = 0;
                for y in view.min.y as i32..view.max.y as i32 {
                    for x in view.min.x as i32..view.max.x as i32 {
                        let (px, py) = (x - area.min.x as i32, y - area.min.y as i32);
                        let (lx, ly) = (x - ox, y - oy);
                        if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 {
                            continue;
                        }
                        let got = &over.data[(py as usize * w + px as usize) * 4..][..4];
                        let want = (lx >= 0 && ly >= 0)
                            .then(|| layer.pixel(lx as u32, ly as u32))
                            .flatten()
                            .map_or([0; 4], |p| [p.red(), p.green(), p.blue(), p.alpha()]);
                        for (g, w) in got.iter().zip(want) {
                            worst = worst.max(g.abs_diff(w));
                        }
                    }
                }
                let allowed = if cached { 0 } else { slack };
                assert!(worst <= allowed, "{case}: off by {worst}");
            }
        }
    }

    /// A large screenshot is opaque: the cache keeps no premultiplied copy
    /// of it (the same bytes), and renders it the same. One with
    /// transparency keeps its copy.
    #[test]
    fn an_opaque_base_is_not_copied_into_the_cache() {
        let opaque = Document::new(image::RgbaImage::from_pixel(
            30,
            20,
            image::Rgba([9, 99, 199, 255]),
        ));
        let mut clear = opaque.clone();
        clear
            .base_mut()
            .put_pixel(3, 4, image::Rgba([200, 100, 50, 77]));
        for (doc, copied) in [(opaque, false), (clear, true)] {
            let mut cache = RenderCache::new();
            let out = cache.render_canvas(&doc, &RenderOptions::default());
            assert_eq!(
                matches!(cache.base, Some((_, CachedBase::Premultiplied(_)))),
                copied
            );
            assert_eq!(
                out.data(),
                crate::render_canvas(&doc, &RenderOptions::default()).data()
            );
        }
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
        // Edit in place, as the eraser does after its first dab: the pixels
        // are not copied (the cache holds the base only weakly, so the
        // edit moves just its small handle).
        let before = doc.base.as_raw().as_ptr();
        for (x, y) in [(10, 10), (11, 10), (59, 39)] {
            doc.base_mut()
                .put_pixel(x, y, image::Rgba([200, 0, 0, 128]));
        }
        assert_eq!(doc.base.as_raw().as_ptr(), before);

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
        let cache = RenderCache::new();
        let pick = |id| {
            doc.objects
                .iter()
                .filter(|o| o.id == id)
                .collect::<Vec<_>>()
        };
        let all = Rect::from_xywh(-500.0, -500.0, 2000.0, 2000.0);
        let (over, _, _) = cache
            .render_overlay_in_view(&pick(arrow), 1.0, all, 4096)
            .unwrap();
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
        assert!(
            cache
                .render_overlay_in_view(&pick(blur), 1.0, all, 4096)
                .is_none()
        );
    }
}
