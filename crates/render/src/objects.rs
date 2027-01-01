//! Rasterization of individual annotation objects.

use crate::pixels::{
    box_blur, box_blur_rgba, draw_over, fill_over, image_to_pixmap, in_strips, pixelate_rgba,
};
use crate::text::{TextAlign, draw_text, draw_text_color};
use peekture_doc::{
    ArrowCap, Badge, BlurMode, CalloutPart, CalloutShape, Color, Object, ObjectKind, Pt, Rect,
    ShapeKind, StampKind, Style, callout_fold, callout_parts, callout_text_rect, lens_link,
};
use tiny_skia::{
    BlendMode, FillRule, FilterQuality, IntSize, LineCap, LineJoin, Mask, Paint, Path, PathBuilder,
    Pixmap, PixmapPaint, Stroke, StrokeDash, Transform,
};

const SHADOW_OFFSET: f32 = 3.0;
const SHADOW_BLUR: u32 = 4;
/// How far a drop shadow reaches past its object, in the shadow's direction.
pub const SHADOW_REACH: f32 = SHADOW_OFFSET + SHADOW_BLUR as f32;

pub(crate) fn draw_object(pm: &mut Pixmap, obj: &Object) {
    let size = (pm.width(), pm.height());
    draw_object_in(pm, obj, (0, 0), size);
}

/// [`draw_object`] on `pm` holding only part of the canvas: its pixels
/// from `at` on, of a canvas `image` (width, height) in all.
pub(crate) fn draw_object_in(pm: &mut Pixmap, obj: &Object, at: (u32, u32), image: (u32, u32)) {
    if is_layered(obj) {
        draw_layered(pm, obj, at, image);
    } else {
        draw_raster(pm, obj, at, image);
    }
}

/// The pixels (x0, y0, x1, y1) a raster-effect object reads and writes:
/// its bounds with the layer margin (its outline), in whole pixels, within
/// the canvas `image`; `None` when nothing of it is on the canvas. A
/// spotlight also dims everything outside it.
pub fn frame(obj: &Object, (w, h): (u32, u32)) -> Option<(u32, u32, u32, u32)> {
    let b = obj.bounds().expand(layer_margin(obj));
    let clamp = |v: f32, max: u32| {
        if v.is_nan() {
            0
        } else {
            v.clamp(0.0, max as f32) as u32
        }
    };
    let (x0, y0) = (clamp(b.min.x.floor(), w), clamp(b.min.y.floor(), h));
    let (x1, y1) = (clamp(b.max.x.ceil(), w), clamp(b.max.y.ceil(), h));
    (x0 < x1 && y0 < y1).then_some((x0, y0, x1, y1))
}

/// Where an object shows, in whole pixels.
#[derive(Clone, Copy, Debug)]
pub struct Drawn {
    /// Without its shadow; for a spotlight that dims, the whole image.
    pub body: Rect,
    /// Every pixel it changes, and every one it reads: with all of its
    /// shadow, also where that is hardly seen
    /// (`an_object_changes_nothing_outside_its_drawn_bounds`).
    pub all: Rect,
}

impl Drawn {
    /// Whether it matters which of the two is on top. Where only their
    /// shadows meet it does not: dark over dark is the same either way.
    pub fn meets(&self, other: &Drawn) -> bool {
        let over = |a: &Rect, b: &Rect| {
            a.min.x < b.max.x && a.max.x > b.min.x && a.min.y < b.max.y && a.max.y > b.min.y
        };
        over(&self.body, &other.all) || over(&self.all, &other.body)
    }
}

/// Where `obj` shows on an image of the given size.
pub fn drawn_bounds(obj: &Object, (w, h): (u32, u32)) -> Drawn {
    let mut r = obj.outer_bounds();
    if let ObjectKind::Highlight { .. } = obj.kind {
        // The corners of its square ends, on a slanted stroke.
        r = r.expand(obj.style.width.max(1.0) * 0.25 + 0.5);
    }
    let mut body = r;
    if is_layered(obj) && obj.style.shadow {
        // The blur's three passes, and the offset.
        let [dx, dy] = obj
            .style
            .shadow_dir
            .map(|d| f32::from(d.clamp(-1, 1)) * SHADOW_OFFSET);
        let shadow = r.expand(SHADOW_BLUR as f32 * 3.0);
        r = r.union(&shadow.translate(Pt::new(dx, dy)));
    }
    if matches!(obj.kind, ObjectKind::Spotlight { .. }) && obj.style.dim > 0.0 {
        body = body.union(&Rect::from_xywh(0.0, 0.0, w as f32, h as f32));
    }
    let whole = |r: Rect| {
        Rect::new(
            Pt::new(r.min.x.floor(), r.min.y.floor()),
            Pt::new(r.max.x.ceil(), r.max.y.ceil()),
        )
    };
    Drawn {
        body: whole(body),
        all: whole(r.union(&body)),
    }
}

/// Whether anything of `obj` is to be seen in `area` (whole pixels) of an
/// image. The bounds do not tell: a crop inside a frame, or beside a slanted
/// arrow, has nothing of it
/// (`a_crop_deletes_what_does_not_show_in_the_box` in `peekture-engine`).
/// A spotlight that dims shows everywhere.
pub fn shows_in(obj: &Object, area: &Rect) -> bool {
    let (w, h) = (area.width() as u32, area.height() as u32);
    let mut o = obj.clone();
    o.translate(Pt::new(-area.min.x, -area.min.y));
    match &mut o.kind {
        ObjectKind::Spotlight { .. } if o.style.dim > 0.0 => return true,
        // A stroke like the pen's, that darkens what it lies on, but with
        // square ends: their corners reach √2 times as far as round ones.
        ObjectKind::Highlight { points } => {
            o.kind = ObjectKind::Pen {
                points: std::mem::take(points),
            };
            o.style.width = o.style.width.max(1.0) * std::f32::consts::SQRT_2;
            o.style.shadow = false;
        }
        _ => {}
    }
    if !is_layered(&o) {
        return o.bounds().to_pixel_bounds(w, h).is_some();
    }
    let Some(spot) = layer_spot(&o, (w, h)) else {
        return false;
    };
    let Some(layer) = rasterize_spot(&spot) else {
        return false;
    };
    // The layer's part on the image. Alpha 1 to 3 of 255, the end of a
    // shadow, cannot be seen.
    let part = |at: i32, len: u32, side: u32| {
        let (at, len) = (i64::from(at), i64::from(len));
        let from = (-at).clamp(0, len);
        let to = (i64::from(side) - at).clamp(from, len);
        (from as usize, (to - from) as usize)
    };
    let (x, cols) = part(spot.at.0, layer.width(), w);
    let (y, rows) = part(spot.at.1, layer.height(), h);
    let row_bytes = layer.width() as usize * 4;
    layer
        .data()
        .chunks_exact(row_bytes)
        .skip(y)
        .take(rows)
        .any(|row| {
            let pixels = row.as_chunks::<4>().0;
            pixels.iter().skip(x).take(cols).any(|p| p[3] > 3)
        })
}

/// Whether `obj` reads pixels around the one it writes (a blur, pixelation
/// or magnifier), so what lies below it within its [`frame`] matters.
pub(crate) fn reads_around(obj: &Object) -> bool {
    match &obj.kind {
        ObjectKind::Blur { .. } => obj.style.blur != BlurMode::Solid,
        ObjectKind::Magnify { .. } => true,
        _ => false,
    }
}

/// The largest frame, in pixels, an object is drawn in on its own: 64 MB.
/// Its own picture costs 4 bytes a pixel of it, on top of the canvas: 1.6
/// GB for a spotlight over a 400 MP image. A larger one is drawn where it
/// lies, as the canvas always drew it, and no region holds one
/// (`a_large_object_is_drawn_where_it_lies`).
const FRAME_LIMIT: u64 = if cfg!(test) { 200_000 } else { 16 << 20 };

/// Whether frame `f` is small enough to draw an object in on its own.
pub(crate) fn fits_a_frame((x0, y0, x1, y1): (u32, u32, u32, u32)) -> bool {
    u64::from(x1.saturating_sub(x0)) * u64::from(y1.saturating_sub(y0)) <= FRAME_LIMIT
}

/// A raster-effect object drawn in its own [`frame`]: the frame's pixels
/// are copied out, the object drawn there, and copied back. It is then the
/// same pixels whatever part of the canvas `pm` holds, however large (on a
/// pixmap over 8191 px a side tiny-skia draws a path in tiles, rounding it
/// a little differently), and costs its frame, not the canvas.
fn draw_raster(pm: &mut Pixmap, obj: &Object, at: (u32, u32), image: (u32, u32)) {
    let (pw, ph) = (pm.width(), pm.height());
    let (ax, ay) = (at.0 as i64, at.1 as i64);
    let f = frame(obj, image);
    if let Some((x0, y0, x1, y1)) = f
        && !fits_a_frame((x0, y0, x1, y1))
    {
        // Too large to copy: drawn where it lies (`FRAME_LIMIT`). Only a
        // spotlight changes pixels outside its frame; the others are left
        // out where `pm` does not hold their frame (a magnifier copied its
        // whole source for nothing).
        let outside = i64::from(x1) <= ax
            || i64::from(y1) <= ay
            || i64::from(x0) >= ax + i64::from(pw)
            || i64::from(y0) >= ay + i64::from(ph);
        if outside && !matches!(obj.kind, ObjectKind::Spotlight { .. }) {
            return;
        }
        let mut o = obj.clone();
        o.translate(Pt::new(-(at.0 as f32), -(at.1 as f32)));
        draw_raster_kind(pm, &o);
        return;
    }
    if let ObjectKind::Spotlight { .. } = obj.kind {
        // Everything outside the frame is dimmed alike.
        let dim = Color::rgba(0, 0, 0, (obj.style.dim.clamp(0.0, 1.0) * 255.0) as u8);
        let mut p = paint(dim);
        p.anti_alias = false;
        let win = (0i64, 0i64, pw as i64, ph as i64);
        let parts = match f {
            None => vec![win],
            Some((x0, y0, x1, y1)) => {
                let (x0, y0, x1, y1) = (
                    x0 as i64 - ax,
                    y0 as i64 - ay,
                    x1 as i64 - ax,
                    y1 as i64 - ay,
                );
                vec![
                    (win.0, win.1, win.2, y0),
                    (win.0, y1, win.2, win.3),
                    (win.0, y0, x0, y1),
                    (x1, y0, win.2, y1),
                ]
            }
        };
        for (x0, y0, x1, y1) in parts {
            let (x0, y0) = (x0.clamp(0, pw as i64), y0.clamp(0, ph as i64));
            let (x1, y1) = (x1.clamp(0, pw as i64), y1.clamp(0, ph as i64));
            if x0 < x1 && y0 < y1 {
                fill_over(pm, (x0 as u32, y0 as u32, x1 as u32, y1 as u32), &p);
            }
        }
    }
    let Some((fx0, fy0, fx1, fy1)) = f else {
        return;
    };
    // The frame's part that `pm` holds, in `pm`'s pixels.
    let ix0 = (fx0 as i64 - ax).clamp(0, pw as i64) as usize;
    let iy0 = (fy0 as i64 - ay).clamp(0, ph as i64) as usize;
    let ix1 = (fx1 as i64 - ax).clamp(0, pw as i64) as usize;
    let iy1 = (fy1 as i64 - ay).clamp(0, ph as i64) as usize;
    if ix0 >= ix1 || iy0 >= iy1 {
        return;
    }
    let Some(mut local) = Pixmap::new(fx1 - fx0, fy1 - fy0) else {
        return;
    };
    // The frame pixel of `pm`'s pixel (x, y): (x + dx, y + dy), never negative
    // for one inside the frame.
    let (lw, stride) = (local.width() as usize * 4, pw as usize * 4);
    let (dx, dy) = (ax - fx0 as i64, ay - fy0 as i64);
    let at = |x: usize, y: usize| ((y as i64 + dy) as usize * lw) + (x as i64 + dx) as usize * 4;
    let n = (ix1 - ix0) * 4;
    for y in iy0..iy1 {
        let (s, d) = (y * stride + ix0 * 4, at(ix0, y));
        if let (Some(src), Some(dst)) =
            (pm.data().get(s..s + n), local.data_mut().get_mut(d..d + n))
        {
            dst.copy_from_slice(src);
        }
    }
    let mut o = obj.clone();
    o.translate(Pt::new(-(fx0 as f32), -(fy0 as f32)));
    draw_raster_kind(&mut local, &o);
    for y in iy0..iy1 {
        let (d, s) = (y * stride + ix0 * 4, at(ix0, y));
        if let (Some(src), Some(dst)) =
            (local.data().get(s..s + n), pm.data_mut().get_mut(d..d + n))
        {
            dst.copy_from_slice(src);
        }
    }
}

/// A raster-effect object drawn on `pm` where it lies.
fn draw_raster_kind(pm: &mut Pixmap, o: &Object) {
    match &o.kind {
        ObjectKind::Blur { rect } => draw_blur(pm, *rect, &o.style),
        ObjectKind::Spotlight { rect, corners } => draw_spotlight(pm, *rect, corners, &o.style),
        ObjectKind::Magnify { rect, .. } => draw_magnify(pm, *rect, o),
        ObjectKind::Highlight { points } => draw_highlight(pm, points, &o.style),
        ObjectKind::HighlightArea { rect } => draw_highlight_area(pm, *rect, &o.style),
        _ => {}
    }
}

/// Objects drawn on their own layer (vector annotations). The others are
/// raster effects that read the pixels beneath them.
pub fn is_layered(obj: &Object) -> bool {
    !matches!(
        obj.kind,
        ObjectKind::Blur { .. }
            | ObjectKind::Spotlight { .. }
            | ObjectKind::Magnify { .. }
            | ObjectKind::Highlight { .. }
            | ObjectKind::HighlightArea { .. }
    )
}

/// Room around an object's bounds for stroke caps and the drop shadow.
pub(crate) fn layer_margin(obj: &Object) -> f32 {
    obj.style.width * 2.0 + 16.0 + SHADOW_OFFSET + SHADOW_BLUR as f32 * 3.0
}

/// The largest layer, in pixels, an object is drawn on whole: 64 MB. A
/// larger one (a hostile file's arrow from -3e9 asked for 40 PB, and the
/// allocation aborted) is drawn only where it can show: the canvas and
/// [`LAYER_PAD`] around it (`a_huge_object_is_drawn_only_near_the_image`).
/// There a clipped layer's curved or slanted edges can come out a few
/// tenths of a pixel off the whole one's (tiny-skia flattens a clipped
/// curve anew); shadows and opacity are exact.
pub(crate) const LAYER_LIMIT: u64 = if cfg!(test) { 200_000 } else { 16 << 20 };

/// How far past the canvas a clipped layer reaches: the drop shadow's blur
/// reads 3 × its radius around a pixel, from 3 px away (its offset); 8 was
/// 2 levels off (`a_huge_object_is_drawn_only_near_the_image`).
const LAYER_PAD: f64 = (SHADOW_BLUR * 3) as f64 + SHADOW_OFFSET as f64 + 2.0;

/// Where an object's layer goes on the canvas and what it is drawn from.
pub(crate) struct LayerSpot {
    /// The layer's top-left corner, in canvas pixels.
    pub at: (i32, i32),
    /// The object moved so the layer starts at the origin.
    pub local: Object,
    /// The layer's size when it is clipped to the canvas; `None` when it
    /// holds the whole object ([`rasterize_layer`] sizes it).
    pub size: Option<(u32, u32)>,
}

/// The layer of `obj` on a canvas of `image` (width, height): the whole
/// object, as always, when that fits [`LAYER_LIMIT`] or lies within the
/// canvas and its pad anyway; otherwise only its part within them. `None`
/// when nothing of it can show, or its bounds are not finite (nothing was
/// drawn for those before either).
pub(crate) fn layer_spot(obj: &Object, (w, h): (u32, u32)) -> Option<LayerSpot> {
    let b = obj.bounds().expand(layer_margin(obj));
    if ![b.min.x, b.min.y, b.max.x, b.max.y]
        .iter()
        .all(|v| v.is_finite())
    {
        return None;
    }
    let (ox, oy) = (b.min.x.floor(), b.min.y.floor());
    let whole = |at: (f32, f32)| {
        let mut local = obj.clone();
        local.translate(Pt::new(-at.0, -at.1));
        Some(LayerSpot {
            at: (at.0 as i32, at.1 as i32),
            local,
            size: None,
        })
    };
    // In f64: f32 sides of a far-reaching object lose whole pixels. A
    // negative width inverts the bounds: such a side counts as 1 pixel
    // (`rasterize_layer` makes it 1 wide), so the other side alone still
    // has to fit; counted as 0, a 1e9-tall one asked for 4 GB
    // (`an_inverted_huge_object_is_not_drawn_whole`).
    let (x0, y0) = (f64::from(ox), f64::from(oy));
    let (x1, y1) = (f64::from(b.max.x.ceil()), f64::from(b.max.y.ceil()));
    // A layer away from the canvas and its pad shows nothing (its bounds
    // hold its shadow). Decided first: a small object at x = 3e9 had its
    // position saturate to i32::MAX, and tiny-skia panicked placing it
    // (`a_huge_object_is_drawn_only_near_the_image`). After this, a whole
    // layer's corner is within LAYER_LIMIT pixels of the canvas: an i32.
    let (cx0, cy0) = (x0.max(-LAYER_PAD), y0.max(-LAYER_PAD));
    let cx1 = x1.min(f64::from(w) + LAYER_PAD);
    let cy1 = y1.min(f64::from(h) + LAYER_PAD);
    if cx0 >= cx1 || cy0 >= cy1 {
        return None;
    }
    let area = (x1 - x0).max(1.0) * (y1 - y0).max(1.0);
    if area <= LAYER_LIMIT as f64 {
        return whole((ox, oy));
    }
    if (cx0, cy0, cx1, cy1) == (x0, y0, x1, y1) {
        return whole((ox, oy));
    }
    // Whole pixels within the canvas and its pad: exact in f32 and i32.
    let mut local = obj.clone();
    local.translate(Pt::new(-cx0 as f32, -cy0 as f32));
    Some(LayerSpot {
        at: (cx0 as i32, cy0 as i32),
        local,
        size: Some(((cx1 - cx0) as u32, (cy1 - cy0) as u32)),
    })
}

/// The finished layer of a [`LayerSpot`].
pub(crate) fn rasterize_spot(spot: &LayerSpot) -> Option<Pixmap> {
    match spot.size {
        None => rasterize_layer(&spot.local),
        Some((w, h)) => rasterize_layer_sized(&spot.local, w, h, Transform::identity()),
    }
}

/// Rasterize an object already translated so its layer starts at (0,0):
/// object, drop shadow and opacity composited into one premultiplied pixmap.
pub(crate) fn rasterize_layer(local: &Object) -> Option<Pixmap> {
    let lb = local.bounds().expand(layer_margin(local));
    let (w, h) = (
        lb.max.x.ceil().max(1.0) as u32,
        lb.max.y.ceil().max(1.0) as u32,
    );
    rasterize_layer_sized(local, w, h, Transform::identity())
}

/// [`rasterize_layer`] on a layer of `w` × `h`, with `ts` (a scale and a
/// move) from the object's coordinates to the layer's: what lies outside
/// is left out (drawn but clipped), so the cost is that of the layer,
/// however large the object. Everything is drawn as at scale 1, only
/// smaller or larger: text wraps the same, and the drop shadow keeps its
/// size relative to the object.
pub(crate) fn rasterize_layer_sized(
    local: &Object,
    w: u32,
    h: u32,
    ts: Transform,
) -> Option<Pixmap> {
    let mut layer = Pixmap::new(w, h)?;
    draw_vector(&mut layer, local, ts);
    let (offset, blur) = shadow_at(ts.sx);
    let opacity = local.style.opacity.clamp(0.0, 1.0);
    let mut out = Pixmap::new(w, h)?;
    if local.style.shadow {
        // Black: only its alpha is blurred, a quarter of the work of the
        // whole pixels (same sums, so the same shadow).
        let mut alpha: Vec<[u8; 1]> = layer
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| [(p[3] as u32 * 110 / 255) as u8])
            .collect();
        box_blur(&mut alpha, w as usize, h as usize, blur);
        let mut shadow = Pixmap::new(w, h)?;
        for (p, [a]) in shadow
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(alpha)
        {
            p[3] = a;
        }
        let [dx, dy] = local.style.shadow_dir;
        let (sx, sy) = (
            dx.clamp(-1, 1) as i32 * offset,
            dy.clamp(-1, 1) as i32 * offset,
        );
        draw_over(&mut out, sx, sy, &shadow, opacity);
    }
    draw_over(&mut out, 0, 0, &layer, opacity);
    Some(out)
}

/// The drop shadow's offset and blur radius (pixels) at `scale` pixels per
/// document pixel: the offset scaled and rounded; the radius whose
/// three-pass blur spreads as far as the scaled blur (a box of radius r,
/// three times, spreads by about √(r(r+1))). At scale 1 they are
/// [`SHADOW_OFFSET`] and [`SHADOW_BLUR`].
pub(crate) fn shadow_at(scale: f32) -> (i32, usize) {
    let spread = |r: f32| (r * (r + 1.0)).sqrt();
    let want = spread(SHADOW_BLUR as f32) * scale;
    let blur = (0..=SHADOW_BLUR as usize * 8)
        .min_by(|&a, &b| {
            let d = |r: usize| (spread(r as f32) - want).abs();
            d(a).total_cmp(&d(b))
        })
        .unwrap_or(SHADOW_BLUR as usize);
    ((SHADOW_OFFSET * scale).round() as i32, blur)
}

/// Draw a vector object on its own layer so shadow and opacity apply to
/// the object as a whole.
fn draw_layered(pm: &mut Pixmap, obj: &Object, at: (u32, u32), image: (u32, u32)) {
    let Some(spot) = layer_spot(obj, image) else {
        return;
    };
    if let Some(layer) = rasterize_spot(&spot) {
        let x = spot.at.0.saturating_sub_unsigned(at.0);
        let y = spot.at.1.saturating_sub_unsigned(at.1);
        draw_over(pm, x, y, &layer, 1.0);
    }
}

fn draw_vector(pm: &mut Pixmap, obj: &Object, ts: Transform) {
    let s = &obj.style;
    match &obj.kind {
        ObjectKind::Arrow { a, b } | ObjectKind::Line { a, b } => draw_arrow(pm, *a, *b, s, ts),
        ObjectKind::Shape { rect } => draw_shape(pm, *rect, s, ts),
        ObjectKind::Text { rect, text } => {
            let r = rect.normalized();
            let (line, stroke) = line_inside(r, s);
            if let Some(path) = rect_path(line) {
                if s.fill.a > 0 {
                    pm.fill_path(&path, &paint(s.fill), FillRule::Winding, ts, None);
                }
                if let Some(stroke) = stroke {
                    pm.stroke_path(&path, &paint(s.stroke), &stroke, ts, None);
                }
            }
            let area = Object::text_area(rect, s);
            draw_text(pm, text, area, s, TextAlign::TopLeft, ts);
        }
        ObjectKind::Callout {
            rect,
            tail,
            text,
            extra_tails,
        } => draw_callout(
            pm,
            *rect,
            &Object::callout_tails(rect, *tail, extra_tails, s),
            text,
            s,
            ts,
        ),
        ObjectKind::Step { number, .. } => {
            if let Some(badge) = obj.badge() {
                draw_step(pm, &badge, *number, s, ts);
            }
        }
        ObjectKind::Stamp { rect } => draw_stamp(pm, rect.normalized(), s, ts),
        ObjectKind::Pen { points } => {
            if let Some(path) = smooth_polyline(points) {
                let st = Stroke {
                    width: s.width.max(0.5),
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pm.stroke_path(&path, &paint(s.stroke), &st, ts, None);
            }
        }
        ObjectKind::Image { rect, pixels } => draw_image(pm, *rect, pixels, ts),
        // Raster-effect kinds are handled in `draw_object`.
        ObjectKind::Highlight { .. }
        | ObjectKind::HighlightArea { .. }
        | ObjectKind::Blur { .. }
        | ObjectKind::Spotlight { .. }
        | ObjectKind::Magnify { .. } => {}
    }
}

// ---------------------------------------------------------------- helpers

pub(crate) fn paint(c: Color) -> Paint<'static> {
    let mut p = Paint {
        anti_alias: true,
        ..Default::default()
    };
    p.set_color_rgba8(c.r, c.g, c.b, c.a);
    p
}

fn stroke_for(s: &Style) -> Stroke {
    let mut st = Stroke {
        width: s.width.max(0.5),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    if s.dotted {
        // Zero-length dashes with round caps draw as dots.
        st.line_cap = LineCap::Round;
        st.dash = StrokeDash::new(vec![0.01, s.width.max(0.5) * 2.0], 0.0);
    } else if s.dashed {
        st.line_cap = LineCap::Butt;
        st.dash = StrokeDash::new(vec![s.width * 2.5, s.width * 1.5], 0.0);
    }
    st
}

/// The rectangle with its edges moved to the nearest pixel boundaries, so
/// straight edges cover whole pixels instead of blending with what is below.
fn pixel_aligned(r: Rect) -> Rect {
    let r = r.normalized();
    let mut out = Rect::new(
        Pt::new(r.min.x.round(), r.min.y.round()),
        Pt::new(r.max.x.round(), r.max.y.round()),
    );
    // A thin shape stays one pixel instead of vanishing.
    if r.width() > 0.0 && out.width() < 1.0 {
        out.max.x = out.min.x + 1.0;
    }
    if r.height() > 0.0 && out.height() < 1.0 {
        out.max.y = out.min.y + 1.0;
    }
    out
}

/// Fill and outline a shape on the pixel grid, the outline inside `rect`.
fn draw_shape(pm: &mut Pixmap, rect: Rect, s: &Style, ts: Transform) {
    let r = pixel_aligned(rect);
    let (line, stroke) = line_inside(r, s);
    let path = shape_path(line, s.shape);
    if s.fill.a > 0
        && let Some(path) = &path
    {
        pm.fill_path(path, &paint(s.fill), FillRule::Winding, ts, None);
    }
    if let Some(stroke) = stroke {
        if s.shape == ShapeKind::Rectangle && !s.dashed && !s.dotted {
            // A solid rectangle outline is the area between two rectangles.
            // Filling it is exact; a stroked path is antialiased as a
            // hairline at small widths and never lands on whole pixels.
            let inner = r.expand(-stroke.width);
            let mut pb = PathBuilder::new();
            if let Some(o) = sk_rect(r) {
                pb.push_rect(o);
            }
            if inner.width() > 0.0
                && inner.height() > 0.0
                && let Some(i) = sk_rect(inner)
            {
                pb.push_rect(i);
            }
            if let Some(ring) = pb.finish() {
                pm.fill_path(&ring, &paint(s.stroke), FillRule::EvenOdd, ts, None);
            }
        } else if let Some(path) = path {
            pm.stroke_path(&path, &paint(s.stroke), &stroke, ts, None);
        }
    }
}

/// The outline of `s`, when it has one, and the box its middle runs along to
/// lie wholly inside `r`, the outer side on the edge. What is filled is that
/// box too: filled up to `r`, corners showed outside the outline's round ones
/// (`a_fill_stays_within_its_outline`). It is no thicker than fills `r`: past
/// the middle it came out on the far side.
fn line_inside(r: Rect, s: &Style) -> (Rect, Option<Stroke>) {
    if s.stroke.a == 0 || s.width <= 0.0 {
        return (r, None);
    }
    let mut stroke = stroke_for(s);
    let short = r.width().min(r.height());
    stroke.width = stroke.width.min(short / 2.0).max(0.5);
    (r.expand(-stroke.width / 2.0), Some(stroke))
}

fn sk_rect(r: Rect) -> Option<tiny_skia::Rect> {
    let r = r.normalized();
    tiny_skia::Rect::from_ltrb(
        r.min.x,
        r.min.y,
        r.max.x.max(r.min.x + 0.5),
        r.max.y.max(r.min.y + 0.5),
    )
}

fn rect_path(r: Rect) -> Option<Path> {
    Some(PathBuilder::from_rect(sk_rect(r)?))
}

fn ellipse_path(r: Rect) -> Option<Path> {
    PathBuilder::from_oval(sk_rect(r)?)
}

pub(crate) fn rounded_rect_path(r: Rect, radius: f32) -> Option<Path> {
    let r = r.normalized();
    let rad = radius.min(r.width() * 0.5).min(r.height() * 0.5).max(0.0);
    if rad < 0.5 {
        return rect_path(r);
    }
    // Cubic approximation of a quarter circle.
    let k = rad * 0.552_284_8;
    let (l, t, rr, b) = (r.min.x, r.min.y, r.max.x, r.max.y);
    let mut pb = PathBuilder::new();
    pb.move_to(l + rad, t);
    pb.line_to(rr - rad, t);
    pb.cubic_to(rr - rad + k, t, rr, t + rad - k, rr, t + rad);
    pb.line_to(rr, b - rad);
    pb.cubic_to(rr, b - rad + k, rr - rad + k, b, rr - rad, b);
    pb.line_to(l + rad, b);
    pb.cubic_to(l + rad - k, b, l, b - rad + k, l, b - rad);
    pb.line_to(l, t + rad);
    pb.cubic_to(l, t + rad - k, l + rad - k, t, l + rad, t);
    pb.close();
    pb.finish()
}

fn shape_path(r: Rect, kind: ShapeKind) -> Option<Path> {
    let r = r.normalized();
    match kind {
        ShapeKind::Rectangle => rect_path(r),
        ShapeKind::RoundedRectangle => rounded_rect_path(r, Object::rounded_corner_radius(r)),
        ShapeKind::Ellipse | ShapeKind::Drop => ellipse_path(r),
        ShapeKind::Triangle => polygon(&[
            Pt::new(r.center().x, r.min.y),
            Pt::new(r.max.x, r.max.y),
            Pt::new(r.min.x, r.max.y),
        ]),
        ShapeKind::Polygon => polygon(&Object::polygon_corners(r, &[])),
    }
}

fn polygon(pts: &[Pt]) -> Option<Path> {
    let mut pb = PathBuilder::new();
    let (first, rest) = pts.split_first()?;
    pb.move_to(first.x, first.y);
    for p in rest {
        pb.line_to(p.x, p.y);
    }
    pb.close();
    pb.finish()
}

fn circle(c: Pt, r: f32) -> Option<Path> {
    PathBuilder::from_circle(c.x, c.y, r.max(0.5))
}

/// Polyline smoothed with quadratic curves through segment midpoints.
fn smooth_polyline(points: &[Pt]) -> Option<Path> {
    let mut pb = PathBuilder::new();
    match points {
        [] => return None,
        [p] => {
            pb.move_to(p.x, p.y);
            pb.line_to(p.x + 0.01, p.y + 0.01);
        }
        [a, b] => {
            pb.move_to(a.x, a.y);
            pb.line_to(b.x, b.y);
        }
        [first, .., last] => {
            pb.move_to(first.x, first.y);
            for (a, b) in points.iter().skip(1).zip(points.iter().skip(2)) {
                let mid = a.lerp(*b, 0.5);
                pb.quad_to(a.x, a.y, mid.x, mid.y);
            }
            pb.line_to(last.x, last.y);
        }
    }
    pb.finish()
}

// ---------------------------------------------------------------- arrows

/// An arrow or line in its colour. The line and its ends overlap; they are
/// drawn opaque on their own and put down once with the colour's alpha, so
/// a see-through arrow shows as one shape
/// (`see_through_parts_of_one_object_show_once`).
fn draw_arrow(pm: &mut Pixmap, a: Pt, b: Pt, s: &Style, ts: Transform) {
    if s.stroke.a == 0 {
        return;
    }
    let Some(mut part) = Pixmap::new(pm.width(), pm.height()) else {
        return;
    };
    arrow_shape(&mut part, a, b, s, ts);
    put_down(pm, &part, s.stroke.a);
}

/// The colour with full alpha: parts drawn with it merge where they overlap.
fn opaque(c: Color) -> Color {
    Color { a: 255, ..c }
}

/// Puts a part drawn opaque on `pm` with `alpha`.
fn put_down(pm: &mut Pixmap, part: &Pixmap, alpha: u8) {
    pm.draw_pixmap(
        0,
        0,
        part.as_ref(),
        &PixmapPaint {
            opacity: f32::from(alpha) / 255.0,
            ..Default::default()
        },
        Transform::identity(),
        None,
    );
}

/// Puts `top` (drawn opaque, shown with `top_alpha`) over `under` (drawn
/// opaque, shown with `under_alpha`) on `pm`. Where `top` covers a pixel,
/// `under` gives way by as much, so the two never add up, and their
/// anti-aliased edges meet without a seam. `top` covers with its shape even
/// when `top_alpha` is 0 (a callout without a fill still hides the inner
/// halves of its outline).
fn put_over(pm: &mut Pixmap, top: &Pixmap, top_alpha: u8, under: &Pixmap, under_alpha: u8) {
    let Some(mut out) = Pixmap::new(pm.width(), pm.height()) else {
        return;
    };
    let ta = u32::from(top_alpha);
    let ua = u32::from(under_alpha);
    let (top_px, _) = top.data().as_chunks::<4>();
    let (under_px, _) = under.data().as_chunks::<4>();
    let (out_px, _) = out.data_mut().as_chunks_mut::<4>();
    for ((o, t), u) in out_px.iter_mut().zip(top_px).zip(under_px) {
        // Premultiplied: each channel is scaled the same way as alpha.
        let gives_way = 255 - u32::from(t[3]);
        for ((oc, tc), uc) in o.iter_mut().zip(t).zip(u) {
            let v = u32::from(*tc) * ta * 255 + u32::from(*uc) * gives_way * ua;
            *oc = ((v + 255 * 255 / 2) / (255 * 255)).min(255) as u8;
        }
    }
    pm.draw_pixmap(
        0,
        0,
        out.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
}

/// The arrow drawn opaque in its colour on `pm` (see [`draw_arrow`]).
fn arrow_shape(pm: &mut Pixmap, a: Pt, b: Pt, s: &Style, ts: Transform) {
    let dir = (b - a).normalized();
    if dir == Pt::ZERO {
        return;
    }
    let w = s.width.max(1.0);
    let len = a.distance(b);
    let fill = paint(opaque(s.stroke));
    // Head geometry scales with the line width and the per-end size setting
    // (size 3 ≈ the classic proportions).
    let head_len = |size: f32| (w * size.max(0.5) * 1.07).max(8.0);
    let head_half = |size: f32| (w * size.max(0.5) * 0.6).max(4.0);

    let trim = |cap: ArrowCap, size: f32| match cap {
        ArrowCap::Arrow => (head_len(size) * 0.8).min(len * 0.5),
        _ => 0.0,
    };
    let la = a + dir * trim(s.start_cap, s.start_size);
    let lb = b - dir * trim(s.end_cap, s.end_size);

    let mut pb = PathBuilder::new();
    pb.move_to(la.x, la.y);
    pb.line_to(lb.x, lb.y);
    if let Some(path) = pb.finish() {
        let mut st = stroke_for(s);
        if (s.start_cap == ArrowCap::Arrow || s.end_cap == ArrowCap::Arrow) && !s.dotted {
            st.line_cap = if s.dashed {
                LineCap::Butt
            } else {
                LineCap::Round
            };
        }
        pm.stroke_path(&path, &fill, &st, ts, None);
    }

    let mut cap = |tip: Pt, d: Pt, kind: ArrowCap, size: f32| {
        let path = match kind {
            ArrowCap::None => None,
            ArrowCap::Arrow => {
                let hl = head_len(size).min(len * 0.6);
                let base = tip - d * hl;
                let n = d.perp() * head_half(size);
                polygon(&[tip, base + n, tip - d * (hl * 0.8), base - n])
            }
            ArrowCap::Circle => circle(tip, w * size * 0.53),
            ArrowCap::Square => {
                let hs = w * size * 0.53;
                rect_path(Rect::from_center(tip, hs, hs))
            }
        };
        if let Some(path) = path {
            pm.fill_path(&path, &fill, FillRule::Winding, ts, None);
        }
    };
    cap(b, dir, s.end_cap, s.end_size);
    cap(a, dir * -1.0, s.start_cap, s.start_size);
}

// ---------------------------------------------------------------- callout

fn draw_callout(pm: &mut Pixmap, rect: Rect, tails: &[Pt], text: &str, s: &Style, ts: Transform) {
    let r = rect.normalized();
    let parts: Vec<Path> = callout_parts(r, tails, s)
        .iter()
        .filter_map(|part| match part {
            CalloutPart::Box(r, radius) => rounded_rect_path(*r, *radius),
            CalloutPart::Oval(r) => ellipse_path(*r),
            CalloutPart::Polygon(points) => polygon(points),
        })
        .collect();
    let fold = callout_fold(r, s);
    // The body (every part, merged) and the outline around it are each
    // drawn opaque, then put down with their colours' alphas: a see-through
    // callout shows its box and pointers as one shape, outlined once
    // (`see_through_parts_of_one_object_show_once`). The outline is every
    // part's stroke at twice the width with the body taken out of it: only
    // the outer half shows, tracing the merged silhouette.
    let (Some(mut body), Some(mut outline)) = (
        Pixmap::new(pm.width(), pm.height()),
        Pixmap::new(pm.width(), pm.height()),
    ) else {
        return;
    };
    let body_paint = paint(if s.fill.a > 0 {
        opaque(s.fill)
    } else {
        Color::WHITE
    });
    for path in &parts {
        body.fill_path(path, &body_paint, FillRule::Winding, ts, None);
    }
    if s.fill.a > 0
        && let Some(flap) = fold.and_then(|f| polygon(&f))
    {
        // The back of the page: the colour, a little darker.
        let dim = |c: u8| (u16::from(c) * 4 / 5) as u8;
        let c = opaque(s.fill);
        let back = Color::rgb(dim(c.r), dim(c.g), dim(c.b));
        body.fill_path(&flap, &paint(back), FillRule::Winding, ts, None);
    }
    let has_outline = s.stroke.a > 0 && s.width > 0.0;
    // A whisper's outline is always broken.
    let broken = Style {
        dashed: s.dashed || s.callout == CalloutShape::Whisper,
        ..s.clone()
    };
    if has_outline {
        let st = Stroke {
            width: (s.width * 2.0).max(0.5),
            ..stroke_for(&broken)
        };
        for path in &parts {
            outline.stroke_path(path, &paint(opaque(s.stroke)), &st, ts, None);
        }
    }
    if s.has_arrow_pointer() {
        // Arrow pointers: from the box edge to each tip, in the bubble
        // colour (part of the body), or the outline's when it has none.
        let color = if s.fill.a > 0 { s.fill } else { s.stroke };
        let width = Object::callout_arrow_width(r);
        let arrow = Style {
            stroke: color,
            width,
            start_cap: ArrowCap::None,
            end_cap: ArrowCap::Arrow,
            end_size: 3.0,
            dashed: false,
            dotted: false,
            ..s.clone()
        };
        let onto = if s.fill.a > 0 {
            &mut body
        } else {
            &mut outline
        };
        for &t in tails {
            if !r.contains(t) {
                arrow_shape(onto, box_edge_toward(r, t), t, &arrow, ts);
            }
        }
    }
    put_over(pm, &body, s.fill.a, &outline, s.stroke.a);
    if has_outline && let Some([a, corner, b]) = fold {
        let mut pb = PathBuilder::new();
        pb.move_to(a.x, a.y);
        pb.line_to(corner.x, corner.y);
        pb.line_to(b.x, b.y);
        if let Some(edge) = pb.finish() {
            // Its ends stop at the outline, which may be see-through.
            let st = Stroke {
                line_cap: LineCap::Butt,
                ..stroke_for(s)
            };
            pm.stroke_path(&edge, &paint(s.stroke), &st, ts, None);
        }
    }
    let inner = callout_text_rect(r, tails, s);
    draw_text(pm, text, inner, s, TextAlign::Center, ts);
}

// ---------------------------------------------------------------- step

/// A raindrop: the badge's circle with a point.
fn drop_path(b: &Badge) -> Option<Path> {
    let (tip, from, span) = b.drop();
    let mut pb = PathBuilder::new();
    pb.move_to(tip.x, tip.y);
    let start = b.round(from);
    pb.line_to(start.x, start.y);
    // Round the far side in four curves, each a part of the circle.
    let part = span / 4.0;
    let pull = 4.0 / 3.0 * (part / 4.0).tan();
    let on = |angle: f32| {
        let way = Pt::new(-angle.sin() * b.half.x, angle.cos() * b.half.y);
        (b.round(angle), way * pull)
    };
    for i in 0..4 {
        let (a, a_way) = on(from + part * i as f32);
        let (z, z_way) = on(from + part * (i + 1) as f32);
        let (c1, c2) = (a + a_way, z - z_way);
        pb.cubic_to(c1.x, c1.y, c2.x, c2.y, z.x, z.y);
    }
    pb.close();
    pb.finish()
}

fn draw_step(pm: &mut Pixmap, b: &Badge, number: u32, s: &Style, ts: Transform) {
    let bg = if s.fill.a > 0 { s.fill } else { s.stroke };
    let path = match b.shape {
        ShapeKind::Rectangle => rect_path(b.frame()),
        ShapeKind::RoundedRectangle => {
            let r = b.frame();
            rounded_rect_path(r, r.width().min(r.height()) * 0.175)
        }
        ShapeKind::Drop => drop_path(b),
        _ => ellipse_path(Rect::from_center(b.center, b.half.x, b.half.y)),
    };
    let path = if b.angle == 0.0 {
        path
    } else {
        let turn = Transform::from_rotate_at(b.angle.to_degrees(), b.center.x, b.center.y);
        path.and_then(|p| p.transform(turn))
    };
    if let Some(path) = path {
        pm.fill_path(&path, &paint(bg), FillRule::Winding, ts, None);
        if s.stroke.a > 0 && s.fill.a > 0 && s.width > 0.0 {
            let st = Stroke {
                width: (s.width * 0.5).max(1.0),
                line_join: if b.shape == ShapeKind::Drop || (2.0 * b.angle).sin().abs() > 1e-3 {
                    // A sharp point, or the corner of a slanted square, stuck
                    // out of the bounds.
                    LineJoin::Round
                } else {
                    LineJoin::Miter
                },
                ..Default::default()
            };
            pm.stroke_path(&path, &paint(s.stroke), &st, ts, None);
        }
    }
    let label = s.step_label.format(number);
    let (center, label_style) = step_label(b, &label, s);
    let r = b.half.x.max(b.half.y);
    draw_text(
        pm,
        &label,
        Rect::from_center(center, r * 1.5, r),
        &label_style,
        TextAlign::Center,
        ts,
    );
}

/// Where the middle of `label` goes on badge `b` of a step with style `s`, and
/// the style it is drawn in there. Also for typing it on the canvas.
pub fn step_label(b: &Badge, label: &str, s: &Style) -> (Pt, Style) {
    // How much of the badge it may take.
    let room = match b.shape {
        ShapeKind::Rectangle => 1.53,
        ShapeKind::RoundedRectangle => 1.44,
        _ => 1.5,
    };
    let mut label_style = Style {
        bold: true,
        opacity: 1.0,
        ..s.clone()
    };
    // Long labels ("XVIII", "AB", "100") shrink to fit across the badge, and
    // all of them in a flat one. Capitals and digits are 0.72 of the size.
    let (w, _) = crate::text::measure_text(label, &label_style, None);
    let fits = b.chord() * room;
    let k = (fits.x / w.max(1.0)).min(fits.y / (label_style.font_size * 0.72));
    label_style.font_size *= k.min(1.0);
    let r = b.half.x.max(b.half.y);
    // In a narrow raindrop, a little towards its point: it fills the width.
    let center = if b.shape == ShapeKind::Drop {
        let ahead = 0.25 * b.half.x * (1.0 - b.half.x / r);
        let way = if b.left { -ahead } else { ahead };
        b.turned(b.center + Pt::new(way, 0.0))
    } else {
        b.center
    };
    (center, label_style)
}

// ---------------------------------------------------------------- stamps

fn draw_stamp(pm: &mut Pixmap, r: Rect, s: &Style, ts: Transform) {
    let c = r.center();
    let rad = r.width().min(r.height()) * 0.5;
    let fill = |pm: &mut Pixmap, path: Option<Path>, col: Color| {
        if let Some(p) = path {
            pm.fill_path(&p, &paint(col), FillRule::Winding, ts, None);
        }
    };
    let line = |pm: &mut Pixmap, pts: &[Pt], w: f32, col: Color| {
        let mut pb = PathBuilder::new();
        if let Some((f, rest)) = pts.split_first() {
            pb.move_to(f.x, f.y);
            rest.iter().for_each(|p| pb.line_to(p.x, p.y));
        }
        if let Some(path) = pb.finish() {
            let st = Stroke {
                width: w,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            };
            pm.stroke_path(&path, &paint(col), &st, ts, None);
        }
    };
    let at = |x: f32, y: f32| Pt::new(c.x + x * rad, c.y + y * rad);
    let glyph = |pm: &mut Pixmap, g: &str, col: Color| {
        let glyph_style = Style {
            font_size: rad * 1.3,
            bold: true,
            opacity: 1.0,
            font_family: "Segoe UI".into(),
            ..s.clone()
        };
        draw_text_color(
            pm,
            g,
            Rect::from_center(c, rad, rad),
            &glyph_style,
            TextAlign::Center,
            col,
            ts,
        );
    };
    match s.stamp {
        StampKind::Check => {
            fill(pm, circle(c, rad), Color::GREEN);
            line(
                pm,
                &[at(-0.45, 0.0), at(-0.12, 0.35), at(0.48, -0.3)],
                rad * 0.22,
                Color::WHITE,
            );
        }
        StampKind::Cross => {
            fill(pm, circle(c, rad), Color::RED);
            line(
                pm,
                &[at(-0.38, -0.38), at(0.38, 0.38)],
                rad * 0.22,
                Color::WHITE,
            );
            line(
                pm,
                &[at(0.38, -0.38), at(-0.38, 0.38)],
                rad * 0.22,
                Color::WHITE,
            );
        }
        StampKind::Star => {
            let pts: Vec<Pt> = (0..10)
                .map(|i| {
                    let ang = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                    let rr = if i % 2 == 0 { 1.0 } else { 0.45 };
                    at(ang.cos() * rr, ang.sin() * rr)
                })
                .collect();
            fill(pm, polygon(&pts), Color::YELLOW);
            if let Some(p) = polygon(&pts) {
                let st = Stroke {
                    width: rad * 0.06,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pm.stroke_path(&p, &paint(Color::ORANGE), &st, ts, None);
            }
        }
        StampKind::Warning => {
            let tri = [at(0.0, -0.95), at(0.95, 0.8), at(-0.95, 0.8)];
            if let Some(p) = polygon(&tri) {
                pm.fill_path(&p, &paint(Color::YELLOW), FillRule::Winding, ts, None);
                let st = Stroke {
                    width: rad * 0.12,
                    line_join: LineJoin::Round,
                    ..Default::default()
                };
                pm.stroke_path(&p, &paint(Color::YELLOW), &st, ts, None);
            }
            line(
                pm,
                &[at(0.0, -0.4), at(0.0, 0.25)],
                rad * 0.16,
                Color::BLACK,
            );
            fill(pm, circle(at(0.0, 0.55), rad * 0.1), Color::BLACK);
        }
        StampKind::Info => {
            fill(pm, circle(c, rad), Color::BLUE);
            fill(pm, circle(at(0.0, -0.45), rad * 0.12), Color::WHITE);
            line(pm, &[at(0.0, -0.15), at(0.0, 0.5)], rad * 0.2, Color::WHITE);
        }
        StampKind::Question => {
            fill(pm, circle(c, rad), Color::PURPLE);
            glyph(pm, "?", Color::WHITE);
        }
        StampKind::Heart => {
            let mut pb = PathBuilder::new();
            let p = |x: f32, y: f32| at(x, y);
            let (s0, e) = (p(0.0, 0.85), p(0.0, -0.45));
            pb.move_to(s0.x, s0.y);
            let (c1, c2, m) = (p(-1.1, 0.1), p(-1.0, -1.0), e);
            pb.cubic_to(c1.x, c1.y, c2.x, c2.y, m.x, m.y);
            let (c3, c4) = (p(1.0, -1.0), p(1.1, 0.1));
            pb.cubic_to(c3.x, c3.y, c4.x, c4.y, s0.x, s0.y);
            pb.close();
            fill(pm, pb.finish(), Color::RED);
        }
        StampKind::Pin => {
            let mut pb = PathBuilder::new();
            let tip = at(0.0, 0.95);
            let head = at(0.0, -0.3);
            let hr = rad * 0.6;
            pb.move_to(tip.x, tip.y);
            pb.line_to(head.x - hr * 0.9, head.y + hr * 0.45);
            pb.cubic_to(
                head.x - hr * 1.6,
                head.y - hr * 0.6,
                head.x - hr * 0.5,
                head.y - hr * 1.3,
                head.x,
                head.y - hr * 1.2,
            );
            pb.cubic_to(
                head.x + hr * 0.5,
                head.y - hr * 1.3,
                head.x + hr * 1.6,
                head.y - hr * 0.6,
                head.x + hr * 0.9,
                head.y + hr * 0.45,
            );
            pb.close();
            fill(pm, pb.finish(), Color::RED);
            fill(
                pm,
                circle(Pt::new(head.x, head.y - hr * 0.3), hr * 0.4),
                Color::WHITE,
            );
        }
    }
}

// ---------------------------------------------------------------- images

fn draw_image(pm: &mut Pixmap, rect: Rect, pixels: &image::RgbaImage, ts: Transform) {
    if pixels.width() == 0 || pixels.height() == 0 {
        return;
    }
    let r = rect.normalized();
    let src = image_to_pixmap(pixels);
    let sx = r.width() / pixels.width() as f32;
    let sy = r.height() / pixels.height() as f32;
    pm.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..Default::default()
        },
        ts.pre_concat(Transform::from_row(sx, 0.0, 0.0, sy, r.min.x, r.min.y)),
        None,
    );
}

// ---------------------------------------------------------------- raster effects

/// The highlighter's ink: it darkens what it lies on, so text stays readable.
fn marker(s: &Style) -> Paint<'static> {
    let mut c = s.stroke;
    c.a = (c.a as f32 * s.opacity.clamp(0.0, 1.0)) as u8;
    Paint {
        blend_mode: BlendMode::Multiply,
        ..paint(c)
    }
}

fn draw_highlight_area(pm: &mut Pixmap, rect: Rect, s: &Style) {
    let Some((x, y, w, h)) = rect.to_pixel_bounds(pm.width(), pm.height()) else {
        return;
    };
    let [x, y, w, h] = [x, y, w, h].map(|v| v as f32);
    if let Some(area) = tiny_skia::Rect::from_xywh(x, y, w, h) {
        let ink = Paint {
            anti_alias: false,
            ..marker(s)
        };
        pm.fill_rect(area, &ink, Transform::identity(), None);
    }
}

fn draw_highlight(pm: &mut Pixmap, points: &[Pt], s: &Style) {
    let Some(path) = smooth_polyline(points) else {
        return;
    };
    let st = Stroke {
        width: s.width.max(1.0),
        line_cap: LineCap::Square,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    // Multiply on a transparent layer would vanish, so draw straight onto the canvas
    // via a mask to avoid double-darkening where the stroke overlaps itself.
    let Some(mut mask) = Mask::new(pm.width(), pm.height()) else {
        return;
    };
    let Some(stroked) = path.stroke(&st, 1.0) else {
        return;
    };
    mask.fill_path(&stroked, FillRule::Winding, true, Transform::identity());
    let Some(full) = rect_path(Rect::from_xywh(
        0.0,
        0.0,
        pm.width() as f32,
        pm.height() as f32,
    )) else {
        return;
    };
    pm.fill_path(
        &full,
        &marker(s),
        FillRule::Winding,
        Transform::identity(),
        Some(&mask),
    );
}

fn draw_blur(pm: &mut Pixmap, rect: Rect, s: &Style) {
    let (w, h) = (pm.width(), pm.height());
    let Some(bounds) = rect.to_pixel_bounds(w, h) else {
        return;
    };
    if s.shape == ShapeKind::Ellipse {
        draw_blur_ellipse(pm, rect, bounds, s);
        return;
    }
    match s.blur {
        BlurMode::Gaussian => {
            box_blur_rgba(pm.data_mut(), w, bounds, s.intensity.max(1.0) as u32);
        }
        BlurMode::Pixelate => {
            pixelate_rgba(pm.data_mut(), w, bounds, s.intensity.max(2.0) as u32);
        }
        BlurMode::Solid => {
            let col = if s.fill.a > 0 { s.fill } else { Color::BLACK };
            if let Some(path) = rect_path(rect) {
                let mut p = paint(col);
                p.anti_alias = false;
                pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
            }
        }
    }
}

/// A blur in the shape of the ellipse in `rect`: `bounds`, its pixels
/// (x, y, width, height) on `pm`, are blurred as a rectangle would be, in a
/// copy, and the ellipse is filled with that.
fn draw_blur_ellipse(pm: &mut Pixmap, rect: Rect, bounds: (u32, u32, u32, u32), s: &Style) {
    let Some(path) = ellipse_path(rect.normalized()) else {
        return;
    };
    let fill = |pm: &mut Pixmap, p: &Paint| {
        pm.fill_path(&path, p, FillRule::Winding, Transform::identity(), None);
    };
    if s.blur == BlurMode::Solid {
        let col = if s.fill.a > 0 { s.fill } else { Color::BLACK };
        fill(pm, &paint(col));
        return;
    }
    let (x, y, w, h) = bounds;
    let Some(mut area) = Pixmap::new(w, h) else {
        return;
    };
    let (x, y) = (x as i32, y as i32);
    area.draw_pixmap(
        x.saturating_neg(),
        y.saturating_neg(),
        pm.as_ref(),
        &PixmapPaint {
            blend_mode: BlendMode::Source,
            ..Default::default()
        },
        Transform::identity(),
        None,
    );
    let all = (0, 0, w, h);
    if s.blur == BlurMode::Pixelate {
        pixelate_rgba(area.data_mut(), w, all, s.intensity.max(2.0) as u32);
    } else {
        // In place: `box_blur_rgba` would copy the area once more.
        let pixels = area.data_mut().as_chunks_mut::<4>().0;
        box_blur(
            pixels,
            w as usize,
            h as usize,
            s.intensity.max(1.0) as usize,
        );
    }
    let p = Paint {
        // Instead of what is there, not over it: a blur is see-through where
        // the image is, and the sharp pixels showed through.
        blend_mode: BlendMode::Source,
        shader: tiny_skia::Pattern::new(
            area.as_ref(),
            tiny_skia::SpreadMode::Pad,
            FilterQuality::Nearest,
            1.0,
            Transform::from_translate(x as f32, y as f32),
        ),
        anti_alias: true,
        ..Default::default()
    };
    fill(pm, &p);
}

fn draw_spotlight(pm: &mut Pixmap, rect: Rect, corners: &[Pt], s: &Style) {
    // Dimmed up to the middle of the outline.
    let (r, stroke) = line_inside(rect.normalized(), s);
    let full = Rect::from_xywh(0.0, 0.0, pm.width() as f32, pm.height() as f32);
    let mut pb = PathBuilder::new();
    if let Some(fr) = sk_rect(full) {
        pb.push_rect(fr);
    }
    let lit = match s.shape {
        ShapeKind::Ellipse => ellipse_path(r),
        ShapeKind::Polygon => polygon(&Object::polygon_corners(r, corners)),
        _ => rect_path(r),
    };
    if let Some(lit) = &lit {
        pb.push_path(lit);
    }
    if let Some(path) = pb.finish() {
        let dim = Color::rgba(0, 0, 0, (s.dim.clamp(0.0, 1.0) * 255.0) as u8);
        pm.fill_path(
            &path,
            &paint(dim),
            FillRule::EvenOdd,
            Transform::identity(),
            None,
        );
    }
    if let (Some(stroke), Some(path)) = (stroke, lit) {
        pm.stroke_path(
            &path,
            &paint(s.stroke),
            &stroke,
            Transform::identity(),
            None,
        );
    }
}

fn draw_magnify(pm: &mut Pixmap, rect: Rect, o: &Object) {
    let s = &o.style;
    let r = rect.normalized();
    let zoom = o.lens_zoom();
    let source = o.lens_source();
    let (sw, sh) = (r.width() / zoom, r.height() / zoom);
    let c = source.unwrap_or(r).center();
    let (sx, sy) = (c.x - sw * 0.5, c.y - sh * 0.5);
    let path = |r: Rect| {
        if o.lens_shape() == ShapeKind::Rectangle {
            rect_path(r)
        } else {
            ellipse_path(r)
        }
    };
    let Some(lens) = path(r) else { return };
    // At least 1 px wide, and inside at that width.
    let at_least = Style {
        width: if s.width > 0.0 { s.width.max(1.0) } else { 0.0 },
        ..s.clone()
    };
    let (line, stroke) = line_inside(r, &at_least);
    let stroke = stroke.map(|st| Stroke {
        width: st.width,
        ..Default::default()
    });
    let draw_line = |pm: &mut Pixmap, path: Option<Path>| {
        if let (Some(path), Some(stroke)) = (path, &stroke) {
            pm.stroke_path(&path, &paint(s.stroke), stroke, Transform::identity(), None);
        }
    };
    if s.lens_apart && source.is_none() {
        // Still being drawn: around what is to be enlarged.
        draw_line(pm, path(line));
        return;
    }
    // The source: document pixels floor(s) .. floor(s) + ceil(side) + 2,
    // only as far as `pm` holds them and 4 transparent pixels past its edge;
    // sized by the lens it overflowed or asked for terabytes
    // (`a_huge_magnifier_is_drawn_from_the_image`). tiny-skia antialiases
    // the edge of the picture it draws: 4 pixels keep that edge off the
    // image's own at any zoom from 1 (with 1, a lens across the image's
    // edge came out up to 42 levels different;
    // `a_magnifier_cut_to_the_image_draws_as_before`). In f64: an f32 far
    // off loses whole pixels.
    let span = |s: f32, side: f32, max: u32| {
        let lo = f64::from(s).floor();
        let hi = lo + f64::from(side).ceil().max(1.0) + 2.0;
        let edge = f64::from(max) + 4.0;
        (lo.clamp(-4.0, edge), hi.clamp(-4.0, edge))
    };
    let (x0, x1) = span(sx, sw, pm.width());
    let (y0, y1) = span(sy, sh, pm.height());
    if x0 < x1
        && y0 < y1
        && let Some(mut src) = Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32)
        && let Some(mut mask) = Mask::new(pm.width(), pm.height())
    {
        // Not `draw_over`: tiny-skia draws the last row and column of a
        // picture moved up or left once more, and lenses at the image's edge
        // show it.
        src.draw_pixmap(
            -(x0 as i32),
            -(y0 as i32),
            pm.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
        if source.is_some() {
            // In the proportions of the lens's line; over the source only after
            // that was copied.
            let around =
                Rect::from_center(c, line.width() / zoom / 2.0, line.height() / zoom / 2.0);
            // As one: see-through, it was darker where the two met.
            let mut joined = PathBuilder::new();
            if let Some(around) = path(around) {
                joined.push_path(&around);
            }
            if let Some((a, b)) = lens_link(around, line, o.lens_shape()) {
                joined.move_to(a.x, a.y);
                joined.line_to(b.x, b.y);
            }
            draw_line(pm, joined.finish());
            // What lies under the lens would show where the source is
            // transparent.
            let mut clear = paint(Color::BLACK);
            clear.blend_mode = BlendMode::DestinationOut;
            pm.fill_path(
                &lens,
                &clear,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        mask.fill_path(&lens, FillRule::Winding, true, Transform::identity());
        // src pixel (0,0) is document pixel (x0, y0), which must land at
        // r.min + (x0 - s) * zoom.
        let z = f64::from(zoom);
        let tx = (f64::from(r.min.x) + (x0 - f64::from(sx)) * z) as f32;
        let ty = (f64::from(r.min.y) + (y0 - f64::from(sy)) * z) as f32;
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..Default::default()
        };
        let ts = Transform::from_row(zoom, 0.0, 0.0, zoom, tx, ty);
        // On all cores: a large lens took 40 ms.
        let wide = pm.width();
        in_strips(pm.data_mut(), wide, |y, mut strip| {
            let (at, len) = ((y * wide) as usize, (wide * strip.height()) as usize);
            let mask = mask.data().get(at..at + len).unwrap_or_default().to_vec();
            let size = IntSize::from_wh(wide, strip.height());
            if let Some(mask) = size.and_then(|size| Mask::from_vec(mask, size)) {
                let ts = ts.post_translate(0.0, -(y as f32));
                strip.draw_pixmap(0, 0, src.as_ref(), &paint, ts, Some(&mask));
            }
        });
    }
    draw_line(pm, path(line));
}

/// Point where the ray from the box center toward `t` leaves the box.
fn box_edge_toward(r: Rect, t: Pt) -> Pt {
    let c = r.center();
    let d = t - c;
    let sx = if d.x.abs() > f32::EPSILON {
        (r.width() * 0.5) / d.x.abs()
    } else {
        f32::INFINITY
    };
    let sy = if d.y.abs() > f32::EPSILON {
        (r.height() * 0.5) / d.y.abs()
    } else {
        f32::INFINITY
    };
    c + d * sx.min(sy).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A huge vector object is drawn only near the image (`LAYER_LIMIT`,
    /// 200 000 pixels in tests): one far off has no layer at all (a hostile
    /// file's arrow from -3e9 asked for 40 PB), one over the image a layer
    /// the size of the image and its pad, whose pixels on the image are the
    /// whole layer's: fill, opacity, and a shadow falling in from outside
    /// (which needs the pad: 8 px came out 2 levels off).
    #[test]
    fn a_huge_object_is_drawn_only_near_the_image() {
        let (w, h) = (100u32, 100u32);
        let far = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Arrow {
                a: Pt::new(-3e9, -3e9),
                b: Pt::new(-2.9e9, -2.9e9),
            },
            style: Style::default(),
        };
        assert!(layer_spot(&far, (w, h)).is_none());
        let shadow = Style {
            shadow: true,
            ..Style::default()
        };
        let cases = [
            Object {
                id: 2,
                cut: false,
                kind: ObjectKind::Shape {
                    rect: Rect::from_xywh(-600.0, -600.0, 1300.0, 1300.0),
                },
                style: Style {
                    fill: Color::rgba(200, 30, 30, 255),
                    opacity: 0.7,
                    ..shadow.clone()
                },
            },
            Object {
                id: 3,
                cut: false,
                kind: ObjectKind::Shape {
                    rect: Rect::from_xywh(-30.0, -5000.0, 16.0, 10000.0),
                },
                style: shadow,
            },
        ];
        let on_canvas = |layer: &Pixmap, at: (i32, i32)| {
            let mut pm = Pixmap::new(w, h).unwrap();
            pm.fill(tiny_skia::Color::WHITE);
            let paint = PixmapPaint::default();
            pm.draw_pixmap(
                at.0,
                at.1,
                layer.as_ref(),
                &paint,
                Transform::identity(),
                None,
            );
            pm
        };
        for obj in cases {
            let spot = layer_spot(&obj, (w, h)).unwrap();
            let (lw, lh) = spot.size.expect("clipped");
            let pad = 2 * LAYER_PAD as u32;
            assert!(lw <= w + pad && lh <= h + pad, "{lw}×{lh}");
            let clipped = on_canvas(&rasterize_spot(&spot).unwrap(), spot.at);
            let b = obj.bounds().expand(layer_margin(&obj));
            let (ox, oy) = (b.min.x.floor(), b.min.y.floor());
            let mut local = obj.clone();
            local.translate(Pt::new(-ox, -oy));
            let whole = on_canvas(&rasterize_layer(&local).unwrap(), (ox as i32, oy as i32));
            let diff = clipped
                .data()
                .iter()
                .zip(whole.data())
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            assert_eq!(diff, Some(0), "{:?}", obj.kind);
        }
    }

    /// A huge object whose negative line width inverts one side of its
    /// bounds still counts as huge: counted as empty it was drawn whole, on
    /// a layer 1 × 1e9 (4 GB).
    #[test]
    fn an_inverted_huge_object_is_not_drawn_whole() {
        let obj = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Shape {
                rect: Rect::from_xywh(0.0, -5e8, 10.0, 1e9),
            },
            style: Style {
                width: -100.0,
                ..Style::default()
            },
        };
        assert!(layer_spot(&obj, (100, 100)).is_none_or(|s| s.size.is_some()));
        let mut pm = Pixmap::new(100, 100).unwrap();
        draw_object(&mut pm, &obj);
    }

    /// Text in a box billions of pixels long, drawn on its clipped layer:
    /// glyph positions past i32 are skipped, and a box past
    /// `MAX_TEXT_BOX_PX` is not laid out, not overflowed (panics in debug
    /// builds, in our code and in cosmic-text's for a centred box).
    #[test]
    fn far_off_text_is_skipped_not_overflowed() {
        let text = "jag\u{303} j\u{303}".to_string();
        for kind in [
            ObjectKind::Text {
                rect: Rect::from_xywh(-3e9, 0.0, 3e9 + 80.0, 60.0),
                text: text.clone(),
            },
            ObjectKind::Callout {
                rect: Rect::from_xywh(-3e9, 0.0, 6e9, 60.0),
                tail: Pt::new(50.0, 90.0),
                text,
                extra_tails: Vec::new(),
            },
        ] {
            let obj = Object {
                id: 1,
                cut: false,
                kind,
                style: Style::default(),
            };
            let mut pm = Pixmap::new(100, 100).unwrap();
            draw_object(&mut pm, &obj);
        }
    }

    /// A magnifier's source is the part of the image under it, not a
    /// picture the lens's size: a lens 2e10 wide overflowed, one 1e6 a side
    /// asked for 62 GB. A lens whose source lies off the image still draws
    /// its outline.
    #[test]
    fn a_huge_magnifier_is_drawn_from_the_image() {
        let mut pm = Pixmap::new(100, 100).unwrap();
        pm.fill(tiny_skia::Color::WHITE);
        let style = Style {
            zoom: 2.0,
            stroke: Color::rgba(0, 0, 255, 255),
            width: 4.0,
            shape: ShapeKind::Rectangle,
            ..Style::default()
        };
        magnify(&mut pm, Rect::from_xywh(-1e10, 0.0, 2e10, 50.0), &style);
        magnify(&mut pm, Rect::from_xywh(-5e5, -5e5, 1e6, 1e6), &style);
        let mut pm = Pixmap::new(100, 100).unwrap();
        pm.fill(tiny_skia::Color::WHITE);
        magnify(
            &mut pm,
            Rect::from_xywh(-4e6, -4e6, 4e6 + 50.0, 4e6 + 50.0),
            &style,
        );
        let px = pm.pixel(48, 25).unwrap();
        assert_eq!((px.red(), px.green(), px.blue()), (0, 0, 255));
    }

    /// Outlined boxes of every kind stay inside their rectangle, and what
    /// they are filled with inside their outline, also where it is round;
    /// one thicker than the box fills it.
    #[test]
    fn a_fill_stays_within_its_outline() {
        let rect = Rect::from_xywh(20.0, 20.0, 240.0, 200.0);
        let text = ObjectKind::Text {
            rect,
            text: String::new(),
        };
        let shapes = [
            ShapeKind::Rectangle,
            ShapeKind::RoundedRectangle,
            ShapeKind::Ellipse,
            ShapeKind::Triangle,
        ];
        let mut kinds: Vec<_> = shapes.map(|k| (ObjectKind::Shape { rect }, k)).into();
        kinds.push((text, ShapeKind::Rectangle));
        for (kind, shape) in kinds {
            for width in [6.0, 20.0, 41.0, 300.0] {
                let style = Style {
                    width,
                    shape,
                    fill: Color::rgb(0, 0, 255),
                    stroke: Color::rgb(255, 0, 0),
                    shadow: false,
                    ..Style::default()
                };
                let what = format!("{} {shape:?} {width}", kind.name());
                let kind = kind.clone();
                let mut pm = Pixmap::new(280, 240).unwrap();
                draw_object(
                    &mut pm,
                    &Object {
                        id: 1,
                        kind,
                        style,
                        cut: false,
                    },
                );
                let at = |x: u32, y: u32| pm.pixel(x, y).unwrap();
                for y in 0..240 {
                    let inside = (20..220).contains(&y);
                    let drawn = |x: &u32| at(*x, y).alpha() > 0;
                    let (first, last) = ((0..280).find(drawn), (0..280).rev().find(drawn));
                    if let (Some(a), Some(b)) = (first, last) {
                        assert!(inside && a >= 20 && b < 260, "{what}: row {y}, {a} to {b}");
                        // The outermost pixels are the outline's.
                        assert_eq!(at(a, y).blue(), 0, "{what}: fill at {a}, {y}");
                        assert_eq!(at(b, y).blue(), 0, "{what}: fill at {b}, {y}");
                    }
                }
                let middle = at(140, 140);
                let fills = width > 200.0;
                assert_eq!(middle.red() == 255, fills, "{what}: the middle");
            }
        }
    }

    /// Nothing outside the outline of a spotlight stays bright.
    #[test]
    fn an_outlined_spotlight_dims_up_to_its_outline() {
        let mut pm = Pixmap::new(280, 240).unwrap();
        pm.fill(tiny_skia::Color::WHITE);
        let style = Style {
            width: 20.0,
            stroke: Color::rgb(255, 0, 0),
            ..Style::default()
        };
        draw_spotlight(
            &mut pm,
            Rect::from_xywh(20.0, 20.0, 240.0, 200.0),
            &[],
            &style,
        );
        let corner = pm.pixel(21, 21).unwrap();
        assert!(corner.green() < 255, "{corner:?}");
        assert_eq!(pm.pixel(140, 120).unwrap().green(), 255);
    }

    /// Text past `MAX_GLYPH_PX` is left out, not rasterised glyph by glyph
    /// at its size: a file's 1e6-px text, Step label or Question stamp
    /// asked for a terabyte each and aborted.
    #[test]
    fn huge_text_is_not_drawn() {
        let big = Style {
            font_size: 1e6,
            ..Style::default()
        };
        let objs = [
            ObjectKind::Text {
                rect: Rect::from_xywh(0.0, 0.0, 50.0, 50.0),
                text: "Hello".into(),
            },
            ObjectKind::Step {
                center: Pt::new(50.0, 50.0),
                number: 7,
                turn: peekture_doc::Object::STEP_TURN,
                stretch: None,
            },
            ObjectKind::Stamp {
                rect: Rect::from_xywh(-5e5, -5e5, 1e6, 1e6),
            },
        ];
        for kind in objs {
            let mut style = big.clone();
            style.stamp = StampKind::Question;
            let obj = Object {
                id: 1,
                kind,
                style,
                cut: false,
            };
            let mut pm = Pixmap::new(100, 100).unwrap();
            draw_object(&mut pm, &obj);
        }
    }

    #[test]
    fn a_see_through_outline_is_even_where_the_line_meets_it() {
        for shape in [ShapeKind::Ellipse, ShapeKind::Rectangle] {
            for way in [Pt::new(1.0, 1.0), Pt::new(-1.0, 0.4), Pt::new(0.1, -1.0)] {
                let mut pm = Pixmap::new(400, 400).unwrap();
                pm.fill(tiny_skia::Color::WHITE);
                let part = Rect::from_center(Pt::new(200.0, 200.0), 25.0, 20.0);
                let lens = Rect::from_center(part.center() + way * 120.0, 50.0, 40.0);
                let o = Object {
                    id: 1,
                    cut: false,
                    kind: ObjectKind::Magnify {
                        rect: lens,
                        source: Some(part),
                    },
                    style: Style {
                        stroke: Color::rgba(0, 0, 0, 128),
                        width: 9.0,
                        zoom: 2.0,
                        shape,
                        lens_apart: true,
                        ..Style::default()
                    },
                };
                draw_raster(&mut pm, &o, (0, 0), (400, 400));
                let darkest = pm.pixels().iter().map(|p| p.red()).min();
                // Drawn twice it was 63; 126 but for the soft edge pixels.
                assert!(darkest >= Some(100), "{shape:?} {way:?}: {darkest:?}");
                // And it has no gap there.
                let line = lens_link(part, lens, shape).unwrap().0;
                let at = pm.pixel(line.x as u32, line.y as u32).unwrap();
                assert!(at.red() < 130, "{shape:?} {way:?}: {at:?}");
            }
        }
    }

    /// A lens beside what it enlarges shows that, without the outline around
    /// it, and is joined to it; while it is drawn there is only the outline.
    #[test]
    fn a_lens_apart_shows_its_source_enlarged() {
        // White, with a green square of 20 px in the middle of a source of 40.
        let mut pm = Pixmap::new(300, 200).unwrap();
        pm.fill(tiny_skia::Color::WHITE);
        let green = sk_rect(Rect::from_xywh(40.0, 90.0, 20.0, 20.0)).unwrap();
        let mut p = paint(Color::rgba(0, 200, 0, 255));
        p.anti_alias = false;
        pm.fill_rect(green, &p, Transform::identity(), None);
        let mut o = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Magnify {
                rect: Rect::from_xywh(30.0, 80.0, 40.0, 40.0),
                source: None,
            },
            style: Style {
                stroke: Color::rgba(255, 0, 0, 255),
                width: 2.0,
                zoom: 3.0,
                shape: ShapeKind::Rectangle,
                lens_apart: true,
                ..Style::default()
            },
        };
        let at = |pm: &Pixmap, x: f32, y: f32| {
            let c = pm.pixel(x as u32, y as u32).unwrap();
            [c.red(), c.green(), c.blue()]
        };
        let (white, lime, red) = ([255; 3], [0, 200, 0], [255, 0, 0]);
        let mut drawing = pm.clone();
        draw_raster(&mut drawing, &o, (0, 0), (300, 200));
        assert_eq!(at(&drawing, 30.0, 100.0), red);
        assert_eq!(at(&drawing, 50.0, 100.0), lime);
        assert_eq!(at(&drawing, 200.0, 100.0), white);

        o.settle_lens(None, Rect::from_xywh(0.0, 0.0, 300.0, 200.0));
        draw_raster(&mut pm, &o, (0, 0), (300, 200));
        let lens = o.lens_apart().unwrap();
        let c = lens.center();
        assert_eq!((lens.width(), lens.height()), (120.0, 120.0));
        assert_eq!(at(&pm, 50.0, 100.0), lime, "the source stays");
        assert_eq!(at(&pm, 30.0, 100.0), red, "outlined");
        assert_eq!(at(&pm, c.x + 27.0, c.y), lime, "three times as large");
        assert_eq!(at(&pm, c.x + 33.0, c.y), white);
        assert_eq!(at(&pm, c.x + 57.0, c.y), white, "not the source's outline");
        assert_eq!(at(&pm, lens.max.x - 1.0, c.y), red);
        // A transparent source leaves nothing of what is under the lens.
        let mut half = Pixmap::new(300, 200).unwrap();
        half.fill_rect(
            sk_rect(Rect::from_xywh(80.0, 0.0, 220.0, 200.0)).unwrap(),
            &p,
            Transform::identity(),
            None,
        );
        draw_raster(&mut half, &o, (0, 0), (300, 200));
        assert_eq!(half.pixel(c.x as u32, c.y as u32).unwrap().alpha(), 0);
        // Between the two, on the line.
        let x = (70.0 + lens.min.x) / 2.0;
        let rows = 0..200;
        let marked = rows.filter(|y| at(&pm, x, *y as f32) != white).count();
        assert!((3..20).contains(&marked), "{marked}");
    }

    fn magnify(pm: &mut Pixmap, rect: Rect, s: &Style) {
        let o = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Magnify { rect, source: None },
            style: s.clone(),
        };
        draw_magnify(pm, rect, &o);
    }

    /// The magnifier as it was before its source was cut to the image: a
    /// source the lens's size, drawn from wherever the lens lies.
    fn magnify_uncut(pm: &mut Pixmap, rect: Rect, s: &Style) {
        let r = rect.normalized();
        let zoom = s.zoom.clamp(1.0, 8.0);
        let (sw, sh) = (r.width() / zoom, r.height() / zoom);
        let c = r.center();
        let (sx, sy) = (c.x - sw * 0.5, c.y - sh * 0.5);
        let (w, h) = (sw.ceil().max(1.0) as u32 + 2, sh.ceil().max(1.0) as u32 + 2);
        let mut src = Pixmap::new(w, h).unwrap();
        let (dx, dy) = (-(sx.floor() as i32), -(sy.floor() as i32));
        let paint = PixmapPaint::default();
        src.draw_pixmap(dx, dy, pm.as_ref(), &paint, Transform::identity(), None);
        let lens = if s.shape == ShapeKind::Rectangle {
            rect_path(r)
        } else {
            ellipse_path(r)
        }
        .unwrap();
        let mut mask = Mask::new(pm.width(), pm.height()).unwrap();
        mask.fill_path(&lens, FillRule::Winding, true, Transform::identity());
        let tx = r.min.x - (sx - sx.floor()) * zoom;
        let ty = r.min.y - (sy - sy.floor()) * zoom;
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..Default::default()
        };
        let ts = Transform::from_row(zoom, 0.0, 0.0, zoom, tx, ty);
        pm.draw_pixmap(0, 0, src.as_ref(), &paint, ts, Some(&mask));
        if s.stroke.a > 0 && s.width > 0.0 {
            let (line, st) = line_inside(r, s);
            let st = Stroke {
                width: st.unwrap().width,
                ..Default::default()
            };
            let edge = if s.shape == ShapeKind::Rectangle {
                rect_path(line)
            } else {
                ellipse_path(line)
            };
            pm.stroke_path(
                &edge.unwrap(),
                &super::paint(s.stroke),
                &st,
                Transform::identity(),
                None,
            );
        }
    }

    /// A magnifier whose source is cut to the image (and 4 transparent
    /// pixels past it) draws what the lens-sized source drew, inside the
    /// image, across its edges and with its centre past them, at any zoom
    /// (a channel may round 1 level the other way: the source starts
    /// elsewhere). With 1 transparent pixel, tiny-skia's antialiased edge of
    /// the source reached the image's pixels: up to 42 levels off.
    #[test]
    fn a_magnifier_cut_to_the_image_draws_as_before() {
        let (w, h) = (400u32, 300u32);
        let mut canvas = Pixmap::new(w, h).unwrap();
        for (i, px) in canvas.pixels_mut().iter_mut().enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            let v = |k: u32| ((x * k + y * 3) % 256) as u8;
            *px = tiny_skia::PremultipliedColorU8::from_rgba(v(7), v(13), v(5), 255).unwrap();
        }
        for rect in [
            Rect::from_xywh(50.3, 40.7, 120.0, 90.0),
            Rect::from_xywh(-30.2, 250.6, 100.0, 90.0),
            Rect::from_xywh(380.5, -20.0, 60.0, 60.0),
            Rect::from_xywh(-61.7, -33.1, 140.0, 101.0),
            Rect::from_xywh(330.9, 222.2, 140.0, 120.0),
        ] {
            for zoom in [1.0, 1.7, 2.5, 4.0, 8.0] {
                for shape in [ShapeKind::Rectangle, ShapeKind::Ellipse] {
                    let s = Style {
                        zoom,
                        shape,
                        ..Style::default()
                    };
                    let (mut old, mut new) = (canvas.clone(), canvas.clone());
                    magnify_uncut(&mut old, rect, &s);
                    magnify(&mut new, rect, &s);
                    let diff = old
                        .data()
                        .iter()
                        .zip(new.data())
                        .map(|(a, b)| a.abs_diff(*b));
                    let diff = diff.max();
                    assert!(
                        diff.is_some_and(|d| d <= 1),
                        "{rect:?} zoom {zoom} {shape:?}: off by {diff:?}"
                    );
                }
            }
        }
    }

    /// A blur, a spotlight, a magnifier and a highlighter drawn in their own
    /// frame are the pixels drawing them over the whole canvas gave (on a
    /// canvas tiny-skia does not tile): inside the image, cut by its edge,
    /// partly or wholly outside it.
    #[test]
    fn drawn_in_its_frame_an_object_looks_as_drawn_on_the_canvas() {
        let (w, h) = (400u32, 300u32);
        let mut canvas = Pixmap::new(w, h).unwrap();
        for (i, px) in canvas
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .enumerate()
        {
            let (x, y) = (i as u32 % w, i as u32 / w);
            let a = if (x / 30 + y / 40) % 4 == 0 { 140 } else { 255 };
            let v = |k: u32| (((x * k + y * 3) % 256) * a / 255) as u8;
            *px = [v(7), v(13), v(5), a as u8];
        }
        let style = |f: &dyn Fn(&mut Style)| {
            let mut s = Style::default();
            f(&mut s);
            s
        };
        let r = Rect::from_xywh;
        let mut kinds = Vec::new();
        for rect in [
            r(50.3, 40.7, 120.0, 90.0),
            r(-30.0, 250.0, 100.0, 90.0),
            r(380.5, -20.0, 60.0, 60.0),
            r(500.0, 10.0, 50.0, 50.0),
        ] {
            kinds.push((ObjectKind::Blur { rect }, style(&|s| s.intensity = 6.0)));
            kinds.push((
                ObjectKind::Blur { rect },
                style(&|s| {
                    s.blur = BlurMode::Pixelate;
                    s.intensity = 9.0;
                }),
            ));
            kinds.push((
                ObjectKind::Spotlight {
                    rect,
                    corners: Vec::new(),
                },
                style(&|s| {
                    s.shape = ShapeKind::Ellipse;
                    s.dim = 0.4;
                }),
            ));
            kinds.push((
                ObjectKind::Spotlight {
                    rect,
                    corners: Vec::new(),
                },
                style(&|s| s.dim = 0.7),
            ));
            kinds.push((
                ObjectKind::Magnify { rect, source: None },
                style(&|s| s.zoom = 2.5),
            ));
            kinds.push((
                ObjectKind::HighlightArea { rect },
                style(&|s| (s.stroke, s.opacity) = (Color::YELLOW, 0.75)),
            ));
        }
        kinds.push((
            ObjectKind::Highlight {
                points: vec![
                    Pt::new(-10.5, 80.0),
                    Pt::new(140.2, 100.3),
                    Pt::new(410.0, 85.0),
                ],
            },
            style(&|s| {
                s.width = 18.0;
                s.stroke = Color::rgba(250, 230, 0, 255);
            }),
        ));
        for (kind, style) in kinds {
            let obj = Object {
                id: 1,
                kind,
                style,
                cut: false,
            };
            let mut old = canvas.clone();
            match &obj.kind {
                ObjectKind::Blur { rect } => draw_blur(&mut old, *rect, &obj.style),
                ObjectKind::Spotlight { rect, corners } => {
                    draw_spotlight(&mut old, *rect, corners, &obj.style)
                }
                ObjectKind::Magnify { rect, .. } => draw_magnify(&mut old, *rect, &obj),
                ObjectKind::Highlight { points } => draw_highlight(&mut old, points, &obj.style),
                ObjectKind::HighlightArea { rect } => {
                    draw_highlight_area(&mut old, *rect, &obj.style)
                }
                _ => {}
            }
            let mut new = canvas.clone();
            draw_object(&mut new, &obj);
            let diff = old
                .data()
                .iter()
                .zip(new.data())
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            // The magnifier samples its source bilinearly at other coordinates
            // in its frame: a channel may round the other way.
            let tolerance = u8::from(matches!(obj.kind, ObjectKind::Magnify { .. }));
            assert!(
                diff.is_some_and(|d| d <= tolerance),
                "{:?}: off by up to {diff:?}",
                obj.kind
            );
        }
    }

    /// The ink of a stroke, on whole pixels: black text stays black, and the
    /// opacity tells how much of the paper takes the colour.
    #[test]
    fn a_highlighted_area_is_tinted_and_its_text_stays() {
        let mut canvas = Pixmap::new(40, 30).unwrap();
        canvas.fill(tiny_skia::Color::WHITE);
        canvas.data_mut()[(10 * 40 + 12) * 4..][..4].copy_from_slice(&[0, 0, 0, 255]);
        let style = Style {
            stroke: Color::YELLOW,
            opacity: 0.75,
            width: 20.0,
            ..Style::default()
        };
        let at =
            |pm: &Pixmap, x: u32, y: u32| pm.data()[((y * 40 + x) * 4) as usize..][..4].to_vec();
        let mut area = canvas.clone();
        draw_object(
            &mut area,
            &Object {
                id: 1,
                kind: ObjectKind::HighlightArea {
                    rect: Rect::from_xywh(5.0, 5.0, 20.0, 10.0),
                },
                style: style.clone(),
                cut: false,
            },
        );
        for (x, y) in [(4, 10), (25, 10), (10, 4), (10, 15)] {
            assert_eq!(at(&area, x, y), [255; 4], "{x} {y}");
        }
        assert_eq!(at(&area, 12, 10), [0, 0, 0, 255]);
        let ink = at(&area, 5, 5);
        assert_eq!(ink, at(&area, 24, 14));
        let part = |c: u8| (f32::from(c) * 0.75 + 255.0 * 0.25).round() as u8;
        let Color { r, g, b, .. } = Color::YELLOW;
        for (got, want) in ink.iter().zip([part(r), part(g), part(b), 255]) {
            assert!(got.abs_diff(want) <= 1, "{ink:?}");
        }
        let mut stroke = canvas.clone();
        draw_highlight(
            &mut stroke,
            &[Pt::new(5.0, 10.0), Pt::new(25.0, 10.0)],
            &style,
        );
        assert_eq!(at(&stroke, 15, 8), ink);
    }

    /// Lit within its corners only, and its outline lies inside its box.
    #[test]
    fn a_polygon_spotlight_lights_its_polygon() {
        let corners = [
            Pt::new(20.0, 20.0),
            Pt::new(180.0, 20.0),
            Pt::new(20.0, 180.0),
        ];
        let kind = Object::polygon_spotlight(&corners);
        let ObjectKind::Spotlight { rect, corners } = &kind else {
            panic!("{kind:?}");
        };
        let mut style = Style {
            shape: ShapeKind::Polygon,
            stroke: Color::TRANSPARENT,
            dim: 0.5,
            ..Default::default()
        };
        let draw = |style: &Style| {
            let mut pm = Pixmap::new(200, 200).unwrap();
            pm.fill(tiny_skia::Color::WHITE);
            draw_spotlight(&mut pm, *rect, corners, style);
            pm
        };
        let red = |pm: &Pixmap, x, y| pm.pixel(x, y).unwrap().red();
        let pm = draw(&style);
        assert_eq!(red(&pm, 50, 50), 255);
        // In its box, but beside it, and outside its box.
        assert_eq!(red(&pm, 150, 150), red(&pm, 5, 5));
        assert!(red(&pm, 5, 5) < 140);

        style.stroke = Color::rgb(0, 0, 255);
        style.width = 8.0;
        let outlined = draw(&style);
        assert_eq!(red(&outlined, 60, 23), 0);
        assert_eq!(red(&outlined, 60, 17), red(&pm, 60, 17));
        // Without corners of its own it is a hexagon.
        style.stroke = Color::TRANSPARENT;
        let mut hexagon = Pixmap::new(200, 200).unwrap();
        hexagon.fill(tiny_skia::Color::WHITE);
        draw_spotlight(&mut hexagon, *rect, &[], &style);
        assert_eq!(red(&hexagon, 100, 100), 255);
        assert!(red(&hexagon, 25, 25) < 140);
    }
}

#[cfg(test)]
mod blur_shape {
    use super::*;

    /// An elliptical blur is the rectangular one inside its ellipse, and
    /// leaves the corners of its box as they were.
    #[test]
    fn an_elliptical_blur_keeps_to_its_ellipse() {
        for opaque in [true, false] {
            keeps_to_its_ellipse(opaque);
        }
    }

    /// On a canvas with nothing see-through, or one of dark marks on nothing.
    fn keeps_to_its_ellipse(opaque: bool) {
        let mut canvas = Pixmap::new(120, 90).unwrap();
        let pixels = canvas.data_mut().as_chunks_mut::<4>().0;
        for (i, px) in pixels.iter_mut().enumerate() {
            let (x, y) = (i % 120, i / 120);
            let v = if (x / 3 + y / 3) % 2 == 0 { 230 } else { 20 };
            *px = match opaque {
                true => [v, (x * 2) as u8, (y * 2) as u8, 255],
                false if v > 100 => [0, 0, 0, 255],
                false => [0; 4],
            };
        }
        let rect = Rect::from_xywh(20.0, 10.0, 80.0, 60.0);
        for blur in [BlurMode::Gaussian, BlurMode::Pixelate, BlurMode::Solid] {
            let draw = |shape| {
                let mut pm = canvas.clone();
                let style = Style {
                    blur,
                    shape,
                    intensity: 8.0,
                    ..Style::default()
                };
                let kind = ObjectKind::Blur { rect };
                draw_object(
                    &mut pm,
                    &Object {
                        id: 1,
                        kind,
                        style,
                        cut: false,
                    },
                );
                pm
            };
            let (round, square) = (draw(ShapeKind::Ellipse), draw(ShapeKind::Rectangle));
            for y in 0..90u32 {
                for x in 0..120u32 {
                    let dx = (x as f32 + 0.5 - 60.0) / 40.0;
                    let dy = (y as f32 + 0.5 - 40.0) / 30.0;
                    let d = (dx * dx + dy * dy).sqrt();
                    let want = match d {
                        d if d < 0.95 => &square,
                        d if d > 1.05 => &canvas,
                        _ => continue, // the antialiased edge
                    };
                    let (got, want) = (round.pixel(x, y).unwrap(), want.pixel(x, y).unwrap());
                    let near = |a: u8, b: u8| a.abs_diff(b) <= 1;
                    assert!(
                        near(got.red(), want.red())
                            && near(got.green(), want.green())
                            && near(got.blue(), want.blue())
                            && near(got.alpha(), want.alpha()),
                        "{blur:?} at {x},{y}: {got:?}, not {want:?}"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod large {
    use super::*;

    /// An object too large to draw on its own (`FRAME_LIMIT`, 200 000
    /// pixels in tests) is drawn where it lies, as the canvas always drew it
    /// (not in a copy of its frame): the same pixels as drawing it on the
    /// canvas, even one over 8191 px tall, where a frame of its own comes
    /// out a little different.
    #[test]
    fn a_large_object_is_drawn_where_it_lies() {
        let (w, h) = (300u32, 9000u32);
        let mut canvas = Pixmap::new(w, h).unwrap();
        for (i, px) in canvas
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .enumerate()
        {
            let (x, y) = (i as u32 % w, i as u32 / w);
            *px = [
                (x * 7 % 256) as u8,
                (y * 3 % 256) as u8,
                ((x ^ y) % 256) as u8,
                255,
            ];
        }
        let rect = Rect::from_xywh(10.3, 7500.6, 280.0, 1000.0);
        let style = Style {
            dim: 0.5,
            intensity: 6.0,
            ..Style::default()
        };
        let blur = ObjectKind::Blur { rect };
        for (kind, shape) in [
            (
                ObjectKind::Spotlight {
                    rect,
                    corners: Vec::new(),
                },
                ShapeKind::Ellipse,
            ),
            (blur.clone(), ShapeKind::Ellipse),
            (blur, ShapeKind::Rectangle),
        ] {
            let obj = Object {
                id: 1,
                cut: false,
                kind,
                style: Style {
                    shape,
                    ..style.clone()
                },
            };
            assert!(!fits_a_frame(frame(&obj, (w, h)).unwrap()));
            let mut old = canvas.clone();
            draw_raster_kind(&mut old, &obj);
            let mut new = canvas.clone();
            draw_object(&mut new, &obj);
            assert!(old.data() == new.data(), "{:?}", obj.kind);
        }
    }
}
