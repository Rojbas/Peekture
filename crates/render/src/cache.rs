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
    LAYER_LIMIT, draw_object, draw_object_in, fits_a_frame, frame, is_layered, layer_margin,
    layer_spot, rasterize_layer_sized, rasterize_spot, reads_around, shadow_at,
};
use crate::pixels::{image_to_pixmap, pixmap_into_image};
use crate::{RenderOptions, apply_effects};
use image::RgbaImage;
use peekture_doc::{Document, Object, ObjectKind, Pt};
use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use tiny_skia::{Pixmap, PixmapPaint, Transform};

/// Most pixels the layers over [`LAYER_LIMIT`] that are kept have together,
/// 256 MB, unless one alone takes more: that one is kept. Drawn anew, a frame
/// around a long page took 10 seconds at every edit
/// (`a_layer_the_size_of_the_canvas_is_kept`). More of them, 1.6 GB each on a
/// 400 megapixel image, are drawn every time
/// (`large_layers_are_kept_within_a_bound`).
const LARGE_LAYERS: u64 = if cfg!(test) { 2_000_000 } else { 64 << 20 };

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

/// The cache key of a layer: the object as drawn on it and, for one
/// clipped to the canvas, its size.
fn spot_key(local: &Object, size: Option<(u32, u32)>) -> u64 {
    let mut h = DefaultHasher::new();
    layer_key(local).hash(&mut h);
    size.hash(&mut h);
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
            if let Some((ox, oy, layer)) = self.layer(obj, (doc.width(), doc.height())) {
                pm.draw_pixmap(
                    ox,
                    oy,
                    layer.as_ref().as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
        }
        pm
    }

    /// The canvas ([`Self::render_canvas`]: base and objects, no whole-image
    /// effects) where it may have changed: `dirty` (x0, y0, x1, y1 pixels)
    /// changed because objects from index `from` on changed. Returns the
    /// rectangle drawn, `dirty` grown by the blurs and magnifiers above the
    /// change that read it, and its pixels: exactly the full render's there
    /// (`a_region_is_drawn_as_the_whole_canvas_draws_it`). `None` when that
    /// would cost more than a quarter of the canvas: render it all instead.
    pub fn render_region(
        &mut self,
        doc: &Document,
        dirty: (u32, u32, u32, u32),
        from: usize,
    ) -> Option<((u32, u32, u32, u32), Pixmap)> {
        let image = (doc.width(), doc.height());
        let clip = |(x0, y0, x1, y1): Px| (x0, y0, x1.min(image.0), y1.min(image.1));
        let mut d = clip(dirty);
        if d.0 >= d.2 || d.1 >= d.3 {
            return None;
        }
        // What changed shows through every blur and magnifier above it
        // that reads it: they are drawn anew where they write.
        for o in doc.objects.iter().skip(from) {
            if reads_around(o)
                && let Some(f) = frame(o, image)
                && meets(f, d)
            {
                d = union(d, f);
            }
        }
        // And each of those needs what lies below it right: draw that too.
        let mut r = d;
        for o in doc.objects.iter().rev() {
            if reads_around(o)
                && let Some(f) = frame(o, image)
                && meets(f, r)
            {
                r = union(r, f);
            }
        }
        let area = |(x0, y0, x1, y1): Px| u64::from(x1 - x0) * u64::from(y1 - y0);
        let frames: Vec<Px> = doc
            .objects
            .iter()
            .filter(|o| !is_layered(o))
            .filter_map(|o| frame(o, image))
            .filter(|&f| meets(f, r))
            .collect();
        // One too large to draw on its own is drawn where it lies: only the
        // whole canvas draws it so (`no_region_holds_a_large_object`).
        if !frames.iter().all(|&f| fits_a_frame(f)) {
            return None;
        }
        let frames: u64 = frames.into_iter().map(area).sum();
        if (area(r) + frames) * 4 > u64::from(image.0) * u64::from(image.1) {
            return None;
        }
        // The base's pixels there, then every object as the whole canvas
        // draws it, moved by whole pixels.
        self.base_is_opaque(&doc.base);
        let src: &[u8] = match &self.base {
            Some((_, CachedBase::Premultiplied(b))) => b.data(),
            _ => doc.base.as_raw(),
        };
        let (rw, rh) = (r.2 - r.0, r.3 - r.1);
        let mut pm = Pixmap::new(rw, rh)?;
        let (stride, n) = (image.0 as usize * 4, rw as usize * 4);
        for (y, row) in (r.1..r.3).zip(pm.data_mut().chunks_exact_mut(n)) {
            let at = y as usize * stride + r.0 as usize * 4;
            if let Some(s) = src.get(at..at + n) {
                row.copy_from_slice(s);
            }
        }
        for obj in &doc.objects {
            if !is_layered(obj) {
                draw_object_in(&mut pm, obj, (r.0, r.1), image);
                continue;
            }
            // Not those whose frame lies elsewhere on the image. One without a
            // frame (off the image, or a hostile negative width) is drawn as
            // the whole canvas draws it, its offset saturated: far off,
            // `ox - r.0` overflowed
            // (`an_object_far_off_the_image_leaves_a_region_alone`).
            if frame(obj, image).is_some_and(|f| !meets(f, r)) {
                continue;
            }
            if let Some((ox, oy, layer)) = self.layer(obj, image) {
                pm.draw_pixmap(
                    ox.saturating_sub_unsigned(r.0),
                    oy.saturating_sub_unsigned(r.1),
                    layer.as_ref().as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    None,
                );
            }
        }
        // Only `d`: around it the region is right only as far as `d` needs.
        if d == r {
            return Some((d, pm));
        }
        let (dw, dh) = (d.2 - d.0, d.3 - d.1);
        let mut out = Pixmap::new(dw, dh)?;
        let m = dw as usize * 4;
        for (y, row) in (d.1..d.3).zip(out.data_mut().chunks_exact_mut(m)) {
            let at = (y - r.1) as usize * n + (d.0 - r.0) as usize * 4;
            if let Some(s) = pm.data().get(at..at + m) {
                row.copy_from_slice(s);
            }
        }
        Some((d, out))
    }

    /// The object's finished layer and its canvas position, reused from the
    /// cache when the object only moved by whole pixels.
    /// A layer clipped to the canvas (`LAYER_LIMIT`) is keyed by where it
    /// was clipped too: moved, it holds another part of the object.
    fn layer(&mut self, obj: &Object, image: (u32, u32)) -> Option<(i32, i32, Cow<'_, Pixmap>)> {
        let spot = layer_spot(obj, image)?;
        let key = spot_key(&spot.local, spot.size);
        let (x, y) = spot.at;
        if self.layers.get(&obj.id).is_none_or(|l| l.key != key) {
            self.layers.remove(&obj.id);
            let pm = rasterize_spot(&spot)?;
            let pixels = |pm: &Pixmap| u64::from(pm.width()) * u64::from(pm.height());
            let large = |n: &u64| *n > LAYER_LIMIT;
            let new = pixels(&pm);
            let kept: u64 = self
                .layers
                .values()
                .map(|l| pixels(&l.pm))
                .filter(large)
                .sum();
            if large(&new) && kept + new > LARGE_LAYERS {
                if new <= kept {
                    return Some((x, y, Cow::Owned(pm)));
                }
                // The one that takes longest to draw stays, not those that
                // happened to come first.
                self.layers.retain(|_, l| !large(&pixels(&l.pm)));
            }
            self.layers.insert(obj.id, CachedLayer { key, pm });
        }
        let l = self.layers.get(&obj.id)?;
        Some((x, y, Cow::Borrowed(&l.pm)))
    }

    /// The cached layer of `obj` and its canvas position, when the cache
    /// holds the whole one for the object as it is now (a clipped one's key
    /// never matches).
    fn cached(&self, obj: &Object) -> Option<(i32, i32, &Pixmap)> {
        let (ox, oy, local) = local_object(obj);
        let l = self.layers.get(&obj.id)?;
        (l.key == spot_key(&local, None)).then_some((ox, oy, &l.pm))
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

/// Pixels x0, y0, x1, y1 (ends excluded).
type Px = (u32, u32, u32, u32);

fn meets(a: Px, b: Px) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

fn union(a: Px, b: Px) -> Px {
    (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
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
    use crate::objects::rasterize_layer;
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
        // The canvas holds the arrows: their layers are whole, not clipped
        // to it (`LAYER_LIMIT`), so the cache can keep them for the overlay.
        let mut doc = Document::new(image::RgbaImage::new(9100, 200));
        let shadow = Style {
            shadow: true,
            ..Style::default()
        };
        let arrow = |doc: &mut Document, to: f32| {
            let id = doc.add(
                ObjectKind::Arrow {
                    a: Pt::new(40.0, 37.5),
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

    /// A canvas taller than tiny-skia's 8191 px tiles, opaque or not, with
    /// every kind that reads or dims the pixels below it, some crossing
    /// row 8191, and an arrow with a shadow.
    fn tall(opaque: bool) -> Document {
        let mut doc = Document::new(image::RgbaImage::from_fn(300, 9000, |x, y| {
            let a = if opaque || (x / 40 + y / 50) % 3 != 0 {
                255
            } else {
                120
            };
            let v = |k: u32| ((x * k + y * 3) % 256) as u8;
            image::Rgba([v(7).min(a), v(13).min(a), v(5).min(a), a])
        }));
        let style = |f: &dyn Fn(&mut Style)| {
            let mut s = Style::default();
            f(&mut s);
            s
        };
        let r = Rect::from_xywh;
        doc.add(
            ObjectKind::Arrow {
                a: Pt::new(20.0, 8100.0),
                b: Pt::new(260.0, 8240.0),
            },
            style(&|s| s.shadow = true),
        );
        doc.add(
            ObjectKind::Blur {
                rect: r(30.0, 8150.0, 120.0, 90.0),
            },
            style(&|s| s.intensity = 6.0),
        );
        doc.add(
            ObjectKind::Blur {
                rect: r(150.0, 8120.0, 100.0, 140.0),
            },
            style(&|s| {
                s.blur = peekture_doc::BlurMode::Pixelate;
                s.intensity = 9.0;
            }),
        );
        doc.add(
            ObjectKind::Spotlight {
                rect: r(60.3, 8170.7, 150.0, 80.0),
            },
            style(&|s| {
                s.shape = peekture_doc::ShapeKind::Ellipse;
                s.dim = 0.4;
            }),
        );
        doc.add(
            ObjectKind::Highlight {
                points: vec![
                    Pt::new(10.5, 8180.0),
                    Pt::new(140.2, 8200.3),
                    Pt::new(280.0, 8185.0),
                ],
            },
            style(&|s| {
                s.width = 18.0;
                s.stroke = Color::rgba(250, 230, 0, 255);
            }),
        );
        doc.add(
            ObjectKind::Magnify {
                rect: r(100.0, 8140.0, 110.0, 110.0),
            },
            style(&|s| s.zoom = 2.0),
        );
        doc.add(
            ObjectKind::Blur {
                rect: r(200.0, 8000.0, 60.0, 400.0),
            },
            style(&|s| {
                s.blur = peekture_doc::BlurMode::Solid;
                s.fill = Color::BLUE;
            }),
        );
        doc.add(
            ObjectKind::Spotlight {
                rect: r(5.0, 8300.0, 50.0, 40.0),
            },
            style(&|s| s.dim = 0.2),
        );
        doc
    }

    /// The pixels `r` of a full render, row by row.
    fn crop(pm: &Pixmap, (x0, y0, x1, y1): Px) -> Vec<u8> {
        let w = pm.width() as usize * 4;
        (y0..y1)
            .flat_map(|y| {
                pm.data()[y as usize * w + x0 as usize * 4..][..(x1 - x0) as usize * 4].to_vec()
            })
            .collect()
    }

    /// Any part of the canvas drawn alone is the whole canvas's pixels
    /// there, however the part cuts the objects or row 8191, and drawn on a
    /// pixmap of its own size (tiny-skia tiles one over 8191 px a side, so
    /// an object drawn where it lies on the canvas came out a little
    /// different).
    #[test]
    fn a_region_is_drawn_as_the_whole_canvas_draws_it() {
        for opaque in [true, false] {
            let doc = tall(opaque);
            let full = RenderCache::new().render_canvas(&doc, &RenderOptions::default());
            assert_eq!(
                full.data(),
                crate::render_canvas(&doc, &RenderOptions::default()).data()
            );
            let mut cache = RenderCache::new();
            for dirty in [
                (0, 8150, 300, 8250),
                (40, 8180, 41, 8200),
                (120, 8185, 200, 8195),
                (0, 8300, 60, 8350),
                (290, 0, 300, 40),
                (0, 8191, 300, 8192),
            ] {
                // Changed from the first object on, or only the top one: the
                // blurs below it still read around the part.
                for from in [0, doc.objects.len() - 1] {
                    let (d, pm) = cache.render_region(&doc, dirty, from).unwrap();
                    assert!(d.0 <= dirty.0 && d.1 <= dirty.1 && d.2 >= dirty.2 && d.3 >= dirty.3);
                    assert!(
                        pm.data() == crop(&full, d).as_slice(),
                        "opaque {opaque}, from {from}: {dirty:?} drawn as {d:?} differs"
                    );
                }
            }
        }
    }

    /// A layered object far off the image (a hostile file) is left out of a
    /// region: placing its layer overflowed.
    #[test]
    fn an_object_far_off_the_image_leaves_a_region_alone() {
        let mut doc = tall(true);
        doc.add(
            ObjectKind::Step {
                center: Pt::new(-3.0e9, -3.0e9),
                number: 1,
            },
            Style::default(),
        );
        let full = RenderCache::new().render_canvas(&doc, &RenderOptions::default());
        let (d, pm) = RenderCache::new()
            .render_region(&doc, (0, 8150, 300, 8250), 0)
            .unwrap();
        assert!(pm.data() == crop(&full, d).as_slice());
    }

    /// Objects across a very large image each took as much memory as the image,
    /// kept as long as the capture was open. What does not fit the bound is
    /// drawn again, the same.
    #[test]
    fn large_layers_are_kept_within_a_bound() {
        let mut doc = Document::new(image::RgbaImage::new(1000, 500));
        for i in 0..6 {
            let rect = Rect::from_xywh(5.0 + i as f32, 5.0, 900.0, 450.0);
            doc.add(ObjectKind::Shape { rect }, Style::default());
        }
        let rect = Rect::from_xywh(5.0, 5.0, 90.0, 45.0);
        let small = doc.add(ObjectKind::Shape { rect }, Style::default());
        let mut cache = RenderCache::new();
        let opts = RenderOptions::default();
        let first = cache.render_canvas(&doc, &opts);
        assert!(first.data() == crate::render_canvas(&doc, &opts).data());
        let held = |cache: &RenderCache| -> u64 {
            let layers = cache.layers.values().map(|l| l.pm.data().len() as u64 / 4);
            layers.filter(|&n| n > LAYER_LIMIT).sum()
        };
        assert!(
            (1..=LARGE_LAYERS).contains(&held(&cache)),
            "{}",
            held(&cache)
        );
        assert!(cache.layers.contains_key(&small));
        assert!(cache.render_canvas(&doc, &opts).data() == first.data());
    }

    /// A frame around a page larger than `LARGE_LAYERS` is drawn once, not at
    /// every edit, also when a smaller large layer was kept before it.
    #[test]
    fn a_layer_the_size_of_the_canvas_is_kept() {
        let mut doc = Document::new(image::RgbaImage::new(1000, 3000));
        let mut shape = |x, y, w, h| {
            let rect = Rect::from_xywh(x, y, w, h);
            let style = Style {
                shadow: true,
                ..Style::default()
            };
            doc.add(ObjectKind::Shape { rect }, style)
        };
        let small = shape(100.0, 100.0, 800.0, 400.0);
        // Its layer is clipped to the canvas and all of the pad around it.
        let page = shape(-100.0, -100.0, 1200.0, 3200.0);
        let mut cache = RenderCache::new();
        let opts = RenderOptions::default();
        let first = cache.render_canvas(&doc, &opts);
        let at = |cache: &RenderCache| cache.layers.get(&page).map(|l| l.pm.data().as_ptr());
        let drawn = at(&cache);
        assert!(drawn.is_some());
        assert!(!cache.layers.contains_key(&small));
        assert!(cache.render_canvas(&doc, &opts).data() == first.data());
        assert_eq!(at(&cache), drawn, "drawn again");
        assert!(first.data() == crate::render_canvas(&doc, &opts).data());
    }

    /// Huge vector objects (`LAYER_LIMIT`), over the image and far off it,
    /// come out the same in the export, the cached canvas and a region of
    /// it, and dragging one far off draws nothing instead of aborting.
    #[test]
    fn a_huge_object_is_drawn_alike_by_every_path() {
        let mut doc = Document::new(image::RgbaImage::from_fn(100, 100, |x, y| {
            image::Rgba([(x * 2) as u8, (y * 2) as u8, 90, 255])
        }));
        let shadow = Style {
            shadow: true,
            ..Style::default()
        };
        let far = doc.add(
            ObjectKind::Arrow {
                a: Pt::new(-3e9, -3e9),
                b: Pt::new(-2.9e9, -2.9e9),
            },
            shadow.clone(),
        );
        doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(-600.0, 20.0, 1300.0, 500.0),
            },
            Style {
                fill: Color::rgba(200, 30, 30, 200),
                ..shadow.clone()
            },
        );
        doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(-500.0, -500.0, 1100.0, 560.0),
            },
            Style {
                shape: peekture_doc::ShapeKind::Ellipse,
                ..shadow.clone()
            },
        );
        doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(-30.0, -5000.0, 16.0, 10000.0),
            },
            shadow,
        );
        // Small but far off: its layer position overflowed i32.
        doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(3e9, 3e9, 10.0, 10.0),
            },
            Style::default(),
        );
        let opts = RenderOptions::default();
        let export = crate::render_canvas(&doc, &opts);
        let mut cache = RenderCache::new();
        let canvas = cache.render_canvas(&doc, &opts);
        assert!(export.data() == canvas.data());
        // Cached: drawn again from the clipped layers.
        assert!(cache.render_canvas(&doc, &opts).data() == canvas.data());
        let (d, pm) = RenderCache::new()
            .render_region(&doc, (10, 10, 50, 50), 0)
            .unwrap();
        assert!(pm.data() == crop(&canvas, d).as_slice());
        let far = doc.get(far).unwrap();
        let view = Rect::from_xywh(0.0, 0.0, 100.0, 100.0);
        assert!(
            cache
                .render_overlay_in_view(&[far], 1.0, view, 4096)
                .is_none()
        );
    }

    /// A huge object's clipped layer is the canvas's width: on a wider
    /// canvas (an image resized or replaced) the same object gets a layer of
    /// the new width, not the narrower one cached for the old canvas.
    #[test]
    fn a_clipped_layer_follows_the_canvas_size() {
        let opts = RenderOptions::default();
        let mut cache = RenderCache::new();
        for w in [100, 200] {
            let mut doc = Document::new(image::RgbaImage::from_pixel(
                w,
                100,
                image::Rgba([255, 255, 255, 255]),
            ));
            doc.add(
                ObjectKind::Shape {
                    rect: Rect::from_xywh(-600.0, 20.0, 1300.0, 500.0),
                },
                Style {
                    fill: Color::rgba(200, 30, 30, 255),
                    ..Style::default()
                },
            );
            let canvas = cache.render_canvas(&doc, &opts);
            assert!(
                canvas.data() == crate::render_canvas(&doc, &opts).data(),
                "{w}"
            );
        }
    }

    /// An object too large to draw on its own (`FRAME_LIMIT`, 200 000 pixels
    /// in tests) is drawn where it lies: a part of the canvas it reaches is
    /// refused (only the whole canvas draws it so), one away from it is the
    /// whole canvas's pixels there.
    #[test]
    fn no_region_holds_a_large_object() {
        let mut doc = tall(true);
        let mut s = Style {
            dim: 0.5,
            ..Style::default()
        };
        doc.add(
            ObjectKind::Spotlight {
                rect: Rect::from_xywh(10.3, 7000.6, 280.0, 1000.0),
            },
            s.clone(),
        );
        s.intensity = 6.0;
        doc.add(
            ObjectKind::Blur {
                rect: Rect::from_xywh(0.0, 100.0, 300.0, 800.0),
            },
            s,
        );
        let full = RenderCache::new().render_canvas(&doc, &RenderOptions::default());
        let mut cache = RenderCache::new();
        for dirty in [(0, 7600, 300, 7700), (100, 200, 110, 210)] {
            assert!(cache.render_region(&doc, dirty, 0).is_none(), "{dirty:?}");
        }
        for dirty in [(0, 8150, 300, 8250), (0, 8300, 60, 8350), (290, 0, 300, 40)] {
            let (d, pm) = cache.render_region(&doc, dirty, 0).unwrap();
            assert!(pm.data() == crop(&full, d).as_slice(), "{dirty:?}");
        }
    }

    /// An object moved under a magnifier, a blur and a pixelation: the
    /// canvas before, with only the changed part drawn anew, is the canvas
    /// after, every pixel; the blurs and the magnifier above it are drawn
    /// anew where it shows through them.
    #[test]
    fn what_shows_through_a_blur_or_a_magnifier_is_drawn_anew_too() {
        // A step under them all, at the bottom of the stack.
        let mut start = tall(true);
        let from = Pt::new(20.0, 7990.0);
        let id = start.add(
            ObjectKind::Step {
                center: from,
                number: 1,
            },
            Style::default(),
        );
        let step = start.objects.pop().unwrap();
        start.objects.insert(0, step);
        // And on top, a magnifier that shows it three times as large, far
        // from where it is.
        let zoom = Style {
            zoom: 3.0,
            ..Style::default()
        };
        start.add(
            ObjectKind::Magnify {
                rect: Rect::from_xywh(20.0, 7900.0, 260.0, 420.0),
            },
            zoom,
        );
        let mut cache = RenderCache::new();
        let before = cache.render_canvas(&start, &RenderOptions::default());
        let old = frame(start.get(id).unwrap(), (300, 9000)).unwrap();
        for to in [
            Pt::new(140.0, 8190.0),
            Pt::new(60.0, 8170.0),
            Pt::new(190.0, 8150.0),
            Pt::new(180.0, 8160.0),
        ] {
            let mut after = start.clone();
            after.get_mut(id).unwrap().translate(to - from);
            let new = frame(after.get(id).unwrap(), (300, 9000)).unwrap();
            let (d, pm) = cache.render_region(&after, union(old, new), 0).unwrap();
            let mut patched = before.clone();
            let w = 300 * 4;
            for (y, row) in (d.1..d.3).zip(pm.data().chunks_exact((d.2 - d.0) as usize * 4)) {
                patched.data_mut()[y as usize * w + d.0 as usize * 4..][..row.len()]
                    .copy_from_slice(row);
            }
            let want = RenderCache::new().render_canvas(&after, &RenderOptions::default());
            assert!(patched.data() == want.data(), "moved to {to:?}");
        }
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
