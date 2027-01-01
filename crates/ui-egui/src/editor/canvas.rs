//! The editing canvas: displays the rendered document and turns pointer
//! input into tool actions.

use super::canvas_keys::CanvasKeys;
use super::{
    CanvasTile, Drag, Editor, Grab, align, border, default_rect, grow_text_box, selecting,
};
use crate::settings::Settings;
use crate::theme::Palette;
use egui::{
    Align2, Color32, CursorIcon, FontId, Id, Key, Modifiers, Order, Pos2, Rect as ERect, Sense,
    Shape, Stroke, StrokeKind, TextureOptions, Ui, Vec2, pos2, vec2,
};
use peekture_doc::{
    CalloutTail, Handle, HandleId, Object, ObjectKind, Pt, Rect, Style, TIP_AHEAD, callout_tip,
};
use peekture_engine::{Tool, ops};
use peekture_render::RenderOptions;
use rayon::prelude::*;

/// Screen ↔ document transform for the current frame.
#[derive(Clone, Copy)]
pub struct Xf {
    /// Screen position of rendered-image pixel (0,0).
    pub img_min: Pos2,
    /// Screen points per document pixel.
    pub scale: f32,
    /// Document origin inside the rendered image.
    pub origin: Pt,
}

impl Xf {
    pub fn to_doc(&self, p: Pos2) -> Pt {
        Pt::new(
            (p.x - self.img_min.x) / self.scale - self.origin.x,
            (p.y - self.img_min.y) / self.scale - self.origin.y,
        )
    }

    pub fn to_screen(&self, p: Pt) -> Pos2 {
        pos2(
            self.img_min.x + (p.x + self.origin.x) * self.scale,
            self.img_min.y + (p.y + self.origin.y) * self.scale,
        )
    }

    pub fn rect_to_screen(&self, r: Rect) -> ERect {
        ERect::from_two_pos(self.to_screen(r.min), self.to_screen(r.max))
    }
}

const HANDLE_RADIUS: f32 = 5.0;
/// How far above a step the point that turns it is, on screen.
const TURN_AHEAD: f32 = 24.0;
/// The square round a crop handle in which nothing else may lie.
const CROP_HANDLE: f32 = 28.0;

fn canvas_texture_options(level: u32) -> TextureOptions {
    TextureOptions {
        // Full resolution: crisp pixels when zoomed in. A reduced level is
        // shown at 50–100 % of its size, so filter both ways.
        magnification: if level == 0 {
            egui::TextureFilter::Nearest
        } else {
            egui::TextureFilter::Linear
        },
        minification: egui::TextureFilter::Linear,
        ..TextureOptions::LINEAR
    }
}

/// The mip level to show at `zoom` (image pixels per screen pixel): the
/// image halved this many times is shown at 50–100 % of its size. The wgpu
/// renderer has no mipmaps, and minifying a long capture straight from full
/// resolution makes text jagged and shimmering.
pub(crate) fn mip_level(zoom: f32) -> u32 {
    if zoom >= 1.0 || zoom <= 0.0 {
        return 0;
    }
    ((1.0 / zoom).log2().floor() as u32).min(6)
}

/// Halve premultiplied RGBA `data` (`w`×`h`) with a 2×2 box filter (an odd
/// last row / column averages what exists).
#[doc(hidden)]
pub fn halve(data: &[u8], w: usize, h: usize) -> (Vec<u8>, usize, usize) {
    let (w2, h2) = (w.div_ceil(2), h.div_ceil(2));
    let src = data.as_chunks::<4>().0;
    let mean = |four: [[u8; 4]; 4]| {
        let mut sum = [2u32; 4];
        for p in four {
            for (s, v) in sum.iter_mut().zip(p) {
                *s += v as u32;
            }
        }
        sum.map(|s| (s / 4) as u8)
    };
    let mut out = vec![[0; 4]; w2 * h2];
    let rows = out.par_chunks_mut(w2.max(1)).with_min_len(16);
    rows.enumerate().for_each(|(y, out)| {
        let row = |y: usize| src.get(y * w..(y + 1) * w).unwrap_or_default();
        let (above, below) = (row(y * 2), row((y * 2 + 1).min(h - 1)));
        let ((a, last_a), (b, last_b)) = (above.as_chunks::<2>(), below.as_chunks::<2>());
        for (o, (&[a, b], &[c, d])) in out.iter_mut().zip(a.iter().zip(b)) {
            *o = mean([a, b, c, d]);
        }
        if let (Some(o), &[a], &[b]) = (out.last_mut(), last_a, last_b) {
            *o = mean([a, a, b, b]);
        }
    });
    (out.into_flattened(), w2, h2)
}

/// Side of a canvas tile, in pixels of its mip level.
const TILE: usize = 1024;

/// Upload the tiles of the image at the mip level for `zoom` that show in
/// `visible` (full-resolution image pixels: min x, min y, max x, max y), and
/// those around them a few a frame; tiles two away go. The whole level was
/// uploaded at once: at 100 % a large capture took about three more copies
/// of itself on its way to the graphics card
/// (`only_the_tiles_on_screen_are_uploaded`).
fn ensure_tiles(ctx: &egui::Context, ed: &mut Editor, zoom: f32, visible: [f32; 4]) {
    let cache = &mut ed.cache;
    if cache.pixels.is_empty() {
        return;
    }
    let level = mip_level(zoom);
    let [w, h] = cache.size;
    // A new picture (`level` reset to None) or another level: start over.
    if cache.level != Some(level) {
        cache.tiles.clear();
        cache.level_image = None;
        cache.level = Some(level);
        if level > 0 {
            let (mut data, mut lw, mut lh) =
                (std::borrow::Cow::Borrowed(cache.pixels.bytes()), w, h);
            for _ in 0..level {
                if lw <= 1 && lh <= 1 {
                    break;
                }
                let (d, w2, h2) = halve(&data, lw, lh);
                (data, lw, lh) = (std::borrow::Cow::Owned(d), w2, h2);
            }
            cache.level_image = Some((data.into_owned(), lw, lh));
        }
    }
    let (src, lw, lh): (&[u8], usize, usize) = match &cache.level_image {
        Some((d, lw, lh)) => (d, *lw, *lh),
        None => (cache.pixels.bytes(), w, h),
    };
    // Level pixels to full-resolution pixels.
    let (sx, sy) = (w as f32 / lw as f32, h as f32 / lh as f32);
    let side = tile_side(ctx);
    let (cols, rows) = (lw.div_ceil(side), lh.div_ceil(side));
    let tile = |v: f32, s: f32| (v / s).max(0.0) as usize / side;
    let (c0, c1) = (tile(visible[0], sx), tile(visible[2], sx).min(cols - 1));
    let (r0, r1) = (tile(visible[1], sy), tile(visible[3], sy).min(rows - 1));
    cache
        .tiles
        .retain(|&(c, r), _| c + 2 >= c0 && c <= c1 + 2 && r + 2 >= r0 && r <= r1 + 2);
    // Tiles just off screen, a few a frame: panning finds them ready.
    let mut spare = 2;
    for r in r0.saturating_sub(1)..=(r1 + 1).min(rows - 1) {
        for c in c0.saturating_sub(1)..=(c1 + 1).min(cols - 1) {
            if cache.tiles.contains_key(&(c, r)) {
                continue;
            }
            let shown = (c0..=c1).contains(&c) && (r0..=r1).contains(&r);
            if !shown {
                if spare == 0 {
                    ctx.request_repaint();
                    continue;
                }
                spare -= 1;
            }
            let (x0, y0) = (c * side, r * side);
            let (x1, y1) = ((x0 + side).min(lw), (y0 + side).min(lh));
            let (image, uv) = cut_tile(src, lw, lh, [x0, y0, x1, y1]);
            let tex = ctx.load_texture(
                format!("canvas-{level}-{c}-{r}"),
                image,
                canvas_texture_options(level),
            );
            let rect = [
                x0 as f32 * sx,
                y0 as f32 * sy,
                x1 as f32 * sx,
                y1 as f32 * sy,
            ];
            cache.tiles.insert((c, r), CanvasTile { tex, rect, uv });
        }
    }
}

/// The part `[x0, y0, x1, y1]` of premultiplied RGBA `src` (`w`×`h`) as a
/// texture image, with a one-pixel apron of its neighbours where it has
/// them, and the part of the texture that is the tile itself. Filtered at
/// its edge, a tile then blends with its neighbour's pixels as one image
/// would, not with its own edge again (a seam every tile).
pub(crate) fn cut_tile(
    src: &[u8],
    w: usize,
    h: usize,
    [x0, y0, x1, y1]: [usize; 4],
) -> (egui::ColorImage, ERect) {
    let (l, t) = (usize::from(x0 > 0), usize::from(y0 > 0));
    let (r, b) = (usize::from(x1 < w), usize::from(y1 < h));
    let (ax0, ay0, ax1, ay1) = (x0 - l, y0 - t, x1 + r, y1 + b);
    let (tw, th) = (ax1 - ax0, ay1 - ay0);
    let uv = ERect::from_min_max(
        pos2(l as f32 / tw as f32, t as f32 / th as f32),
        pos2(1.0 - r as f32 / tw as f32, 1.0 - b as f32 / th as f32),
    );
    (sub_image(src, w, [ax0, ay0, ax1, ay1]), uv)
}

/// Re-render the active document if it changed since the last frame.
fn ensure_render(ctx: &egui::Context, ed: &mut Editor) {
    let Some(i) = ed.active else { return };
    let editing = ed.text_edit.as_ref().map(|t| t.id);
    let live = ed.live_objects();
    if editing.is_none() && !live.is_empty() {
        if render_live(ctx, ed, i, live) {
            ed.cache.drawn = None;
            return;
        }
        if render_changed(ctx, ed, i) {
            return;
        }
    }
    ed.cache.overlay = None;
    ed.cache.overlay_key = None;
    let Some(tab) = ed.tabs.get(i) else {
        return;
    };
    let key = (i, tab.version, editing);
    if ed.cache.key == Some(key) && ed.cache.live.is_none() && !ed.cache.pixels.is_empty() {
        return;
    }
    // Nothing drawn on an opaque image: the canvas shows the document's own
    // pixels, not a copy (`a_plain_capture_is_shown_without_a_copy`). Not
    // during a drag: the eraser edits the pixels in place, and a second
    // holder would make it copy them at every dab.
    let doc = &tab.doc;
    let plain = editing.is_none()
        && matches!(ed.drag, Drag::None)
        && doc.objects.is_empty()
        && doc.effects.is_empty()
        && doc.corner_radius < 0.5;
    if plain && ed.cache.renderer.base_is_opaque(&doc.base) {
        ed.cache.pixels = super::CanvasPixels::Shared(doc.base.clone());
        ed.cache.level = None;
        ed.cache.origin = Pt::ZERO;
        ed.cache.size = [doc.width() as usize, doc.height() as usize];
        ed.cache.renderer.prune(doc);
        ed.cache.key = Some(key);
        ed.cache.live = None;
        ed.cache.drawn = None;
        return;
    }
    if editing.is_none() && render_changed(ctx, ed, i) {
        return;
    }
    let Some(tab) = ed.tabs.get(i) else {
        return;
    };
    // The old picture goes before the new one is made: both were alive.
    ed.cache.pixels = super::CanvasPixels::default();
    let renderer = &mut ed.cache.renderer;
    let out = if let Some(id) = editing {
        // Hide the text being edited; the live TextEdit shows it instead.
        let mut d = tab.doc.clone();
        if let Some(o) = d.get_mut(id) {
            if super::is_step(o) {
                o.style.text_color = peekture_doc::Color::TRANSPARENT;
            } else if let Some(t) = o.text_mut() {
                t.clear();
            }
        }
        renderer.render_display(&d, &RenderOptions::default())
    } else {
        renderer.render_display(&tab.doc, &RenderOptions::default())
    };
    // Layers of deleted objects go; a drag keeps the dragged ones (`prune`).
    ed.cache.renderer.prune(&tab.doc);
    store_render(ed, out);
    ed.cache.key = Some(key);
    ed.cache.live = None;
    // The whole document as it is, so a drag can draw only what changes.
    ed.cache.drawn = ed.tabs.get(i).and_then(|t| {
        let d = &t.doc;
        (editing.is_none() && d.effects.is_empty() && d.corner_radius < 0.5).then(|| super::Drawn {
            tab: i,
            base: std::sync::Arc::downgrade(&d.base),
            size: (d.width(), d.height()),
            objects: d.objects.clone(),
        })
    });
}

/// Only the part of the picture that changed since the last frame is drawn
/// and sent to the graphics card, for a drag of an object drawn from the
/// pixels below it (a blur, a spotlight, a magnifier, the highlighter) as for
/// a step of a style slider or an undo: a frame cost a full render of the
/// image and its upload (`dragging_a_blur_draws_only_what_changed`,
/// `a_step_of_a_style_draws_only_the_object`). False when that cannot be
/// done (another picture shown, the image or its effects changed, objects
/// added or removed, a spotlight restyled, or too large a part): then the
/// whole picture is drawn.
fn render_changed(ctx: &egui::Context, ed: &mut Editor, i: usize) -> bool {
    let (Some(tab), Some(drawn)) = (ed.tabs.get(i), &ed.cache.drawn) else {
        return false;
    };
    let doc = &tab.doc;
    let size = (doc.width(), doc.height());
    let same_picture = drawn.tab == i
        && drawn.size == size
        && drawn.base.as_ptr() == std::sync::Arc::as_ptr(&doc.base)
        && drawn.base.strong_count() > 0
        && doc.effects.is_empty()
        && doc.corner_radius < 0.5
        && ed.cache.live.is_none()
        && matches!(ed.cache.pixels, super::CanvasPixels::Owned(_))
        && ed.cache.size == [size.0 as usize, size.1 as usize]
        && ed.cache.origin == Pt::ZERO;
    if !same_picture {
        return false;
    }
    let Some(dirty) = peekture_render::changed(&drawn.objects, &doc.objects, size) else {
        return false;
    };
    let version = tab.version;
    if let Some((dirty, from)) = dirty {
        let Some((d, pm)) = ed.cache.renderer.render_region(doc, dirty, from) else {
            return false;
        };
        let super::CanvasPixels::Owned(pixels) = &mut ed.cache.pixels else {
            return false;
        };
        let (stride, n) = (size.0 as usize * 4, (d.2 - d.0) as usize * 4);
        for (y, row) in (d.1..d.3).zip(pm.data().chunks_exact(n)) {
            let at = y as usize * stride + d.0 as usize * 4;
            if let Some(dst) = pixels.get_mut(at..at + n) {
                dst.copy_from_slice(row);
            }
        }
        patch_tiles(ctx, &mut ed.cache, d);
        ed.cache.renderer.prune(doc);
        ed.cache.region_renders += 1;
    }
    if let Some(drawn) = &mut ed.cache.drawn {
        drawn.objects.clone_from(&doc.objects);
    }
    ed.cache.key = Some((i, version, None));
    ed.cache.overlay = None;
    ed.cache.overlay_key = None;
    true
}

/// Send the part `d` (x0, y0, x1, y1 full-resolution pixels) of the canvas
/// picture, just changed, to the tiles shown or kept
/// (`patched_tiles_are_the_tiles_cut_anew`).
fn patch_tiles(ctx: &egui::Context, cache: &mut super::CanvasCache, d: (u32, u32, u32, u32)) {
    let Some(level) = cache.level else {
        return;
    };
    let [w, h] = cache.size;
    let d = [d.0 as usize, d.1 as usize, d.2 as usize, d.3 as usize];
    let region = match &mut cache.level_image {
        Some(level_image) if level > 0 => {
            patch_level(cache.pixels.bytes(), w, h, level, level_image, d)
        }
        _ if level == 0 => Some(d),
        _ => None,
    };
    let Some(region) = region else {
        // Not the level the tiles were cut from: cut them all again.
        cache.level = None;
        return;
    };
    let (src, lw, lh): (&[u8], usize, usize) = match &cache.level_image {
        Some((data, lw, lh)) if level > 0 => (data, *lw, *lh),
        _ => (cache.pixels.bytes(), w, h),
    };
    let side = tile_side(ctx);
    for (&key, tile) in &mut cache.tiles {
        if let Some((at, image)) = tile_patch(src, lw, lh, side, key, region) {
            tile.tex
                .set_partial(at, image, canvas_texture_options(level));
        }
    }
}

/// Halve the part `d` of `full` (`w`×`h`, just changed) again into
/// `level_image`, `full` halved `level` times: from the whole blocks of
/// 2^level pixels it lies in, the last one cut by the image's edge as the
/// full halving cuts it, so the same pixels as halving it all. The part of
/// the level image written, or `None` when `level_image` is not that.
pub(crate) fn patch_level(
    full: &[u8],
    w: usize,
    h: usize,
    level: u32,
    (img, lw, lh): &mut (Vec<u8>, usize, usize),
    [x0, y0, x1, y1]: [usize; 4],
) -> Option<[usize; 4]> {
    let s = 1usize.checked_shl(level)?;
    let (ax0, ay0) = (x0 / s * s, y0 / s * s);
    let (ax1, ay1) = ((x1.div_ceil(s) * s).min(w), (y1.div_ceil(s) * s).min(h));
    if ax0 >= ax1 || ay0 >= ay1 {
        return None;
    }
    let mut part = Vec::with_capacity((ax1 - ax0) * (ay1 - ay0) * 4);
    for y in ay0..ay1 {
        part.extend_from_slice(full.get((y * w + ax0) * 4..(y * w + ax1) * 4)?);
    }
    let (mut pw, mut ph) = (ax1 - ax0, ay1 - ay0);
    for _ in 0..level {
        (part, pw, ph) = halve(&part, pw, ph);
    }
    let (lx, ly) = (ax0 / s, ay0 / s);
    // A tiny image is halved fewer times (`ensure_tiles`).
    if (w.div_ceil(s), h.div_ceil(s)) != (*lw, *lh) || lx + pw > *lw || ly + ph > *lh {
        return None;
    }
    for (row, y) in part.chunks_exact(pw * 4).zip(ly..) {
        img.get_mut((y * *lw + lx) * 4..(y * *lw + lx + pw) * 4)?
            .copy_from_slice(row);
    }
    Some([lx, ly, lx + pw, ly + ph])
}

/// What of `region` (pixels of `src`, `lw`×`lh`) goes into tile `(c, r)`
/// of side `side`, apron included, as [`cut_tile`] cut it: where in its
/// texture, and the pixels. `None` when the tile does not reach it.
pub(crate) fn tile_patch(
    src: &[u8],
    lw: usize,
    lh: usize,
    side: usize,
    (c, r): (usize, usize),
    region: [usize; 4],
) -> Option<([usize; 2], egui::ColorImage)> {
    let (tx0, ty0) = (c.checked_mul(side)?, r.checked_mul(side)?);
    let (tx1, ty1) = ((tx0 + side).min(lw), (ty0 + side).min(lh));
    let (ax0, ay0) = (tx0.saturating_sub(1), ty0.saturating_sub(1));
    let (ax1, ay1) = ((tx1 + 1).min(lw), (ty1 + 1).min(lh));
    let (ix0, iy0) = (region[0].max(ax0), region[1].max(ay0));
    let (ix1, iy1) = (region[2].min(ax1), region[3].min(ay1));
    if ix0 >= ix1 || iy0 >= iy1 {
        return None;
    }
    Some((
        [ix0 - ax0, iy0 - ay0],
        sub_image(src, lw, [ix0, iy0, ix1, iy1]),
    ))
}

/// The part `[x0, y0, x1, y1]` of premultiplied RGBA `src` (`w` wide) as a
/// texture image.
fn sub_image(src: &[u8], w: usize, [x0, y0, x1, y1]: [usize; 4]) -> egui::ColorImage {
    let (tw, th) = (x1 - x0, y1 - y0);
    let mut pixels = Vec::with_capacity(tw * th);
    for y in y0..y1 {
        let row = src.get((y * w + x0) * 4..(y * w + x1) * 4).unwrap_or(&[]);
        pixels.extend(
            row.as_chunks::<4>()
                .0
                .iter()
                .map(|&[r, g, b, a]| Color32::from_rgba_premultiplied(r, g, b, a)),
        );
    }
    // A short read (it cannot happen) leaves the rest transparent.
    pixels.resize(tw * th, Color32::TRANSPARENT);
    egui::ColorImage::new([tw, th], pixels)
}

/// Side of the canvas tiles: [`TILE`], or less on a graphics card that
/// takes smaller textures (room left for the apron).
fn tile_side(ctx: &egui::Context) -> usize {
    TILE.min(ctx.input(|i| i.max_texture_side).clamp(256, 8192) - 2)
}

/// While objects are dragged, the rest of the document is rendered once and
/// the dragged objects alone each frame, shown above it and not clipped to
/// the canvas: one drawn past the edge shows before the canvas grows on
/// release. Only their part on screen is drawn, and zoomed out at screen
/// resolution, so a frame costs about the same however large they are or
/// far they reach (`a_dragged_object_costs_only_its_part_on_screen`). False
/// when they cannot be drawn on their own (blur and the like are drawn from
/// the pixels below them).
fn render_live(ctx: &egui::Context, ed: &mut Editor, i: usize, live: Vec<u64>) -> bool {
    let Some(tab) = ed.tabs.get(i) else {
        return false;
    };
    let objs: Vec<_> = tab
        .doc
        .objects
        .iter()
        .filter(|o| live.contains(&o.id))
        .collect();
    if objs.iter().any(|o| !peekture_render::is_layered(o)) {
        return false;
    }
    // Set by every frame the canvas shows, so there by the time of a drag.
    let Some(view) = tab.view.visible else {
        return false;
    };
    let scale = tab.view.zoom.min(1.0);
    let live = Some((i, live));
    // Only moved since they were last drawn whole: the same picture, moved
    // (`a_moved_object_is_not_drawn_again`).
    let key = peekture_render::RenderCache::overlay_key(&objs, scale);
    if ed.cache.live == live
        && let (Some((k, (x, y))), Some((was, (wx, wy))), Some((_, at))) =
            (key, ed.cache.overlay_key, &mut ed.cache.overlay)
        && k == was
    {
        let d = Pt::new((x - wx) as f32, (y - wy) as f32);
        *at = Rect::new(at.min + d, at.max + d);
        ed.cache.overlay_key = key;
        return true;
    }
    let max_side = ctx.input(|i| i.max_texture_side).clamp(256, 8192) as u32;
    let over = ed
        .cache
        .renderer
        .render_overlay_in_view(&objs, scale, view, max_side);
    ed.cache.overlay_renders += 1;
    if ed.cache.live != live {
        let mut rest = tab.doc.clone();
        rest.objects.retain(|o| !objs.iter().any(|l| l.id == o.id));
        let out = ed
            .cache
            .renderer
            .render_display(&rest, &RenderOptions::default());
        store_render(ed, out);
        ed.cache.key = None;
        ed.cache.live = live;
    }
    let Some((over, at, whole)) = over else {
        ed.cache.overlay = None;
        ed.cache.overlay_key = None;
        return true;
    };
    ed.cache.overlay_key = if whole { key } else { None };
    let (w, h) = (over.width as usize, over.height as usize);
    let image = egui::ColorImage::from_rgba_premultiplied([w, h], &over.data);
    // Drawn smaller than the image: shown at more than its size, so filtered.
    let level = u32::from(scale < 1.0);
    match &mut ed.cache.overlay {
        Some((tex, r)) => {
            tex.set(image, canvas_texture_options(level));
            *r = at;
        }
        None => {
            let tex = ctx.load_texture("canvas-live", image, canvas_texture_options(level));
            ed.cache.overlay = Some((tex, at));
        }
    }
    true
}

/// Keep a finished render as the canvas image.
fn store_render(ed: &mut Editor, out: peekture_render::DisplayImage) {
    let size = [out.width as usize, out.height as usize];
    ed.cache.pixels = super::CanvasPixels::Owned(out.data);
    ed.cache.level = None;
    ed.cache.origin = out.origin;
    ed.cache.size = size;
}

/// Room (points) kept around an image shown whole, and how far past its
/// edge a larger image can be moved.
pub(super) const VIEW_MARGIN: f32 = 24.0;

/// How far the image may sit off centre along each axis: not at all along
/// an axis where it fits in the canvas with the margin either side;
/// otherwise until its edge, plus the margin, meets the canvas edge.
fn pan_room(image: Vec2, canvas: Vec2) -> Vec2 {
    let room = (image + Vec2::splat(2.0 * VIEW_MARGIN) - canvas) * 0.5;
    vec2(room.x.max(0.0), room.y.max(0.0))
}

/// `pan` kept within [`pan_room`].
fn clamp_pan(pan: Vec2, image: Vec2, canvas: Vec2) -> Vec2 {
    let room = pan_room(image, canvas);
    vec2(pan.x.clamp(-room.x, room.x), pan.y.clamp(-room.y, room.y))
}

/// Side of one transparency check in image pixels when one image pixel is
/// `scale` points on screen: the power of two (at least 1) nearest to 8 points.
fn checker_size(scale: f32) -> f32 {
    if !(scale.is_finite() && scale > 0.0) {
        return 1.0;
    }
    (8.0 / scale).log2().round().exp2().max(1.0)
}

/// The two colours of the transparency checks.
const CHECK_LIGHT: Color32 = Color32::from_gray(255);
const CHECK_DARK: Color32 = Color32::from_gray(228);

pub fn show(ui: &mut Ui, ed: &mut Editor, settings: &mut Settings) {
    ed.selecting.set_options(settings.selection);
    if ed.selecting.polygon_open() {
        ed.selecting
            .set_spotlight(settings.style_for(Tool::Spotlight));
    }
    let pal = Palette::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Canvas"));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0, pal.canvas_bg);

    if ed.tool != Tool::Crop || ed.active.is_none() {
        ed.ocr.keep_clear.clear();
    }
    if ed.active.is_none() {
        // Nothing to pick a colour from.
        super::color_picker::cancel_eyedropper(ui.ctx());
        empty_state(&painter, rect, &pal);
        return;
    }
    let ctx = ui.ctx().clone();
    ensure_render(&ctx, ed);
    let ppp = ctx.pixels_per_point();
    ed.ppp = ppp;
    let [w, h] = ed.cache.size;
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);

    // ---- zoom & pan
    {
        let shrink = ed.shrink_to_fit;
        let before = ed.canvas_size.replace(rect.size());
        let Some(tab) = ed.tab_mut() else { return };
        // The largest zoom that shows the whole image in a canvas of `size`.
        let largest_whole = |size: Vec2| {
            let avail = (size - Vec2::splat(2.0 * VIEW_MARGIN)).max(vec2(32.0, 32.0));
            (avail.x * ppp / w).min(avail.y * ppp / h)
        };
        // The zoom that fits the image to the window (never above 100 %).
        let fit_in = |size: Vec2| largest_whole(size).min(1.0);
        if tab.view.opened {
            tab.view.opened = false;
            // Always shrink to fit off: new images open at 100 %.
            if !shrink {
                tab.view.fit_pending = false;
            }
        }
        if tab.view.fit_pending {
            tab.view.zoom = fit_in(rect.size());
            tab.view.pan = Vec2::ZERO;
            tab.view.fit_pending = false;
            tab.view.keep_whole = false;
        } else if std::mem::take(&mut tab.view.keep_whole) {
            // Zoom out only as far as needed to show it whole again.
            let whole = largest_whole(rect.size());
            if tab.view.zoom > whole {
                tab.view.zoom = whole;
            }
        } else if shrink
            && let Some(prev) = before
            && prev != rect.size()
        {
            // The canvas got smaller: an image that fitted is shrunk to fit again.
            let fit = fit_in(rect.size());
            if tab.view.zoom <= fit_in(prev) + 1e-4 && tab.view.zoom > fit + 1e-4 {
                tab.view.zoom = fit;
                tab.view.pan = Vec2::ZERO;
            }
        }
        if resp.hovered() {
            let (scroll, zoom_delta, mods, hover) = ctx.input(|i| {
                (
                    i.smooth_scroll_delta,
                    i.zoom_delta(),
                    i.modifiers,
                    i.pointer.hover_pos(),
                )
            });
            if zoom_delta != 1.0 || (mods.command && scroll.y != 0.0) {
                let factor = if zoom_delta != 1.0 {
                    zoom_delta
                } else {
                    (scroll.y / 200.0).exp()
                };
                let old = tab.view.zoom;
                let new = (old * factor).clamp(0.05, 16.0);
                if let Some(hp) = hover {
                    // Keep the point under the cursor fixed.
                    let c = rect.center() + tab.view.pan;
                    let d = hp - c;
                    tab.view.pan += d - d * (new / old);
                }
                tab.view.zoom = new;
            } else if scroll != Vec2::ZERO {
                tab.view.pan += scroll;
            }
        }
        // Only an image larger than the canvas moves, and only as far as
        // its edge (`the_image_moves_only_along_an_axis_it_overflows`).
        let shown = vec2(w, h) * (tab.view.zoom / ppp);
        tab.view.pan = clamp_pan(tab.view.pan, shown, rect.size());
    }
    let Some(view) = ed.tab().map(|t| t.view) else {
        return;
    };
    let mut scale = view.zoom / ppp;
    let mut img_rect = ERect::from_center_size(rect.center() + view.pan, vec2(w, h) * scale);
    // Dragged before the picture is drawn, so that both are of one view
    // (`the_frame_stays_on_the_picture_while_a_side_runs_on`).
    if let Drag::Border(b) = &mut ed.drag {
        if let Some(pos) = ctx.pointer_interact_pos() {
            border::drag(b, &ctx, pos);
        }
        let min;
        (min, scale) = b.view(vec2(ed.cache.origin.x, ed.cache.origin.y));
        img_rect = ERect::from_min_size(min, vec2(w, h) * scale);
    }
    let xf = Xf {
        img_min: img_rect.min,
        scale,
        origin: ed.cache.origin,
    };
    if let Some(t) = ed.tab_mut() {
        t.view.visible = Some(Rect::from_points(xf.to_doc(rect.min), xf.to_doc(rect.max)));
    }

    // ---- image
    checks(&painter, img_rect, img_rect.intersect(rect), scale);
    // The part of the image on the canvas, in full-resolution image pixels.
    let seen = rect.intersect(img_rect);
    let visible = [
        (seen.min.x - img_rect.min.x) / scale,
        (seen.min.y - img_rect.min.y) / scale,
        (seen.max.x - img_rect.min.x) / scale,
        (seen.max.y - img_rect.min.y) / scale,
    ];
    ensure_tiles(&ctx, ed, scale * ppp, visible);
    for t in ed.cache.tiles.values() {
        let [x0, y0, x1, y1] = t.rect;
        painter.image(
            t.tex.id(),
            ERect::from_min_max(
                img_rect.min + vec2(x0, y0) * scale,
                img_rect.min + vec2(x1, y1) * scale,
            ),
            t.uv,
            Color32::WHITE,
        );
    }
    // Where a white image ends on the white canvas; a dragged object goes over it.
    painter.rect_stroke(
        img_rect,
        0,
        Stroke::new(1.0, pal.border),
        StrokeKind::Outside,
    );
    if let Some((tex, r)) = &ed.cache.overlay {
        let uv = ERect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        let to = |p: Pt| xf.to_screen(p);
        painter.image(
            tex.id(),
            ERect::from_min_max(to(r.min), to(r.max)),
            uv,
            Color32::WHITE,
        );
    }
    // ---- input
    // While a colour control waits for the eyedropper, a click picks a
    // colour instead of using the tool.
    let mut enter = false;
    if !eyedropper(ui, &resp, ed, xf, rect) {
        let keys = CanvasKeys::read(ui.ctx(), ed.covered);
        enter = keys.pressed(Key::Enter);
        handle_keys(ui, ed, &keys);
        // The crop buttons sit over the canvas, which also senses drags: a
        // press on them must not start a new crop box.
        let buttons = crop_button_rects(ed, xf, rect);
        let room = pan_room(vec2(w, h) * scale, rect.size());
        handle_pointer(ui, &resp, ed, settings, xf, &buttons, keys.space_down, room);
        context_menu(&resp, ed, xf);
    }

    // ---- overlays
    border::paint(&painter, ed, xf, rect, &pal);
    // Over the square at that corner.
    corner_handle(ui, ed, xf, rect);
    draw_overlays(&painter, ed, settings, xf, &pal, ui);
    // None while the crop box is dragged: the card stays where it is.
    let buttons = crop_button_rects(ed, xf, rect);
    if !buttons.is_empty() {
        let mut handles: Vec<_> = crop_rect(ed)
            .into_iter()
            .flat_map(|r| r.handles())
            .collect();
        // Under a small canvas's card, better a corner than the top side.
        handles.sort_by_key(|(h, _)| *h != Handle::Top);
        let handles = handles
            .into_iter()
            .map(|(_, at)| ERect::from_center_size(xf.to_screen(at), Vec2::splat(CROP_HANDLE)));
        ed.ocr.keep_clear = buttons.into_iter().chain(handles).collect();
    }
    crop_buttons(ui, ed, xf, rect, &pal);
    text_edit_area(ui, ed, xf, rect, enter);
}

/// Transparency in `shown`, a part of `image` (on screen): checks about 8
/// points large at any zoom, so zoomed out they stay checks instead of
/// blending to grey (`checker_size`). A light fill and one mesh of the darker
/// checks, on whole pixels, over the part on screen only.
pub(super) fn checks(painter: &egui::Painter, image: ERect, shown: ERect, scale: f32) {
    let ppp = painter.ctx().pixels_per_point();
    let side = checker_size(scale) * scale;
    if side > 0.0 && shown.is_positive() {
        painter.rect_filled(shown, 0, CHECK_LIGHT);
        let snap = |v: f32| (v * ppp).round() / ppp;
        let first = ((shown.min - image.min) / side).floor();
        let last = ((shown.max - image.min) / side).ceil();
        let mut mesh = egui::Mesh::default();
        let mut y = first.y;
        while y < last.y {
            // Start each row on a dark check: (x + y) odd.
            let mut x = first.x + (first.x + y + 1.0).rem_euclid(2.0);
            while x < last.x {
                let a = image.min + vec2(x, y) * side;
                let b = a + vec2(side, side);
                let r = ERect::from_min_max(pos2(snap(a.x), snap(a.y)), pos2(snap(b.x), snap(b.y)))
                    .intersect(shown);
                if r.is_positive() {
                    mesh.add_colored_rect(r, CHECK_DARK);
                }
                x += 2.0;
            }
            y += 1.0;
        }
        painter.add(mesh);
    }
}

/// The eyedropper on the image (where the whole desktop cannot be used:
/// tests, the control channel), while a colour control waits for it: a
/// crosshair and the colour's label; a click picks the pixel's colour, Esc, a
/// right-click or a click outside the canvas cancels. False when no
/// control is waiting.
fn eyedropper(ui: &Ui, resp: &egui::Response, ed: &Editor, xf: Xf, canvas: ERect) -> bool {
    use super::color_picker;
    let ctx = ui.ctx();
    if color_picker::eyedropper_target(ctx).is_none() {
        return false;
    }
    let (pressed, secondary, pos) = ctx.input(|i| {
        (
            i.pointer.primary_pressed(),
            i.pointer.secondary_pressed(),
            i.pointer.hover_pos(),
        )
    });
    let escape = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    let over = pos.filter(|p| resp.hovered() && canvas.contains(*p));
    if escape || secondary || (pressed && over.is_none()) {
        color_picker::cancel_eyedropper(ctx);
        return true;
    }
    let Some(pos) = over else { return true };
    ctx.set_cursor_icon(CursorIcon::Crosshair);
    let picked = sample(ed, xf, pos).filter(|c| c.a() > 0).map(|c| {
        let [r, g, b, _] = c.to_srgba_unmultiplied();
        peekture_doc::Color::rgb(r, g, b)
    });
    if pressed {
        if let Some(c) = picked {
            color_picker::finish_eyedropper(ctx, c);
        }
        return true;
    }

    if let Some(c) = picked {
        let p = ctx
            .layer_painter(egui::LayerId::new(Order::Foreground, Id::new("eyedropper")))
            .with_clip_rect(canvas);
        color_picker::paint_pick_chip(&p, canvas, pos, c);
    }
    true
}

/// The rendered image's pixel under `pos` (premultiplied, as the canvas
/// shows it), if it is inside the image.
fn sample(ed: &Editor, xf: Xf, pos: Pos2) -> Option<Color32> {
    let [w, h] = ed.cache.size;
    let x = ((pos.x - xf.img_min.x) / xf.scale).floor() as i64;
    let y = ((pos.y - xf.img_min.y) / xf.scale).floor() as i64;
    if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 {
        return None;
    }
    let i = (y as usize * w + x as usize) * 4;
    match ed.cache.pixels.bytes().get(i..i + 4)? {
        &[r, g, b, a] => Some(Color32::from_rgba_premultiplied(r, g, b, a)),
        _ => None,
    }
}

fn empty_state(painter: &egui::Painter, rect: ERect, pal: &Palette) {
    let c = rect.center();
    crate::icons::paint(
        painter,
        ERect::from_center_size(c - vec2(0.0, 56.0), vec2(64.0, 64.0)),
        crate::icons::Icon::Capture,
        pal.capture_red,
    );
    painter.text(
        c,
        Align2::CENTER_CENTER,
        "No capture open",
        FontId::proportional(20.0),
        pal.text,
    );
    painter.text(
        c + vec2(0.0, 28.0),
        Align2::CENTER_CENTER,
        "Click Capture (or press Print Screen), open an image with Ctrl+O, or paste with Ctrl+V",
        FontId::proportional(13.0),
        pal.text_dim,
    );
}

// --------------------------------------------------------------------- keys

fn handle_keys(ui: &Ui, ed: &mut Editor, keys: &CanvasKeys) {
    if ed.text_edit.is_some() {
        if keys.pressed(Key::Escape) {
            ed.commit_text_edit();
        }
        return;
    }
    if ui.ctx().egui_wants_keyboard_input() {
        return;
    }
    if selecting::keys(ed, keys) {
        return;
    }
    let mods = keys.mods;
    for &key in &keys.pressed {
        // While the pointer drags, only Escape (which cancels the drag)
        // acts. Enter cropped while a crop box was still being drawn, and
        // the drag went on to draw a stray box; a tool letter switched tools
        // under a crop drag (leaving its box live under another tool) or a
        // move (dropping the rest of the selection when the new tool takes
        // other objects); an arrow key nudged a half-dragged object into
        // its own undo step
        // (`keys_wait_for_a_drag_to_end`, `arrow_keys_wait_for_a_drag_to_end`).
        if key != Key::Escape && !matches!(ed.drag, Drag::None) {
            continue;
        }
        match key {
            Key::Delete | Key::Backspace if ed.selected.is_some() || ed.everything_selected() => {
                ed.delete_selected()
            }
            Key::Escape => {
                if !matches!(ed.drag, Drag::None) {
                    cancel_drag(ed);
                } else if ed.crop.is_some() {
                    ed.crop = None;
                } else {
                    ed.clear_selection();
                }
            }
            Key::Enter if ed.crop.is_some() || ed.tool == Tool::Crop => apply_crop(ed),
            Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown
                if ed.selected.is_some() || ed.everything_selected() =>
            {
                let step = if mods.shift { 10.0 } else { 1.0 };
                let d = match key {
                    Key::ArrowLeft => Pt::new(-step, 0.0),
                    Key::ArrowRight => Pt::new(step, 0.0),
                    Key::ArrowUp => Pt::new(0.0, -step),
                    _ => Pt::new(0.0, step),
                };
                ed.nudge(d);
            }
            _ if mods.is_none() => {
                if let Some(t) = Tool::ALL.iter().find(|t| {
                    t.shortcut()
                        .is_some_and(|c| key.name().eq_ignore_ascii_case(&c.to_string()))
                }) && t.implemented()
                {
                    select_tool(ed, *t);
                }
            }
            _ => {}
        }
    }
}

pub fn select_tool(ed: &mut Editor, t: Tool) {
    ed.commit_text_edit();
    // Picking another tool drops a selection of a different kind, so the
    // properties panel shows the new tool. The whole image stays selected for
    // the Selection tool (`Editor::set_tool`).
    if ed.target_tool() != t && !ed.everything_selected() {
        ed.clear_selection();
    }
    ed.set_tool(t);
}

/// The user confirmed the crop box (Enter, the Crop button). Once the image
/// is cropped, the tool is Move; until then, and when it fails, the Crop tool
/// and its box stay (`a_confirmed_crop_ends_with_the_move_tool`).
pub fn apply_crop(ed: &mut Editor) {
    // A box under another tool is a leftover (every tool change drops it):
    // never crop with it (`a_crop_box_crops_only_under_the_crop_tool`).
    if ed.tool != Tool::Crop {
        ed.crop = None;
        return;
    }
    let size = ed.doc().map(|d| (d.width(), d.height()));
    // A box that comes to the whole image in pixels crops nothing; the
    // command then records nothing and would leave the box on screen
    // (`a_crop_box_of_the_whole_image_goes_away`).
    let Some(r) = ed
        .crop
        .filter(|r| size.is_none_or(|(w, h)| r.to_pixel_bounds(w, h) != Some((0, 0, w, h))))
    else {
        select_tool(ed, Tool::Move);
        return;
    };
    // The `image.crop` command, as the user starts it: work that may slow
    // the computer down stops to ask first, and the app shows the question
    // (`cropping_on_the_canvas_asks_before_slow_work`). Refused for memory
    // or waiting for the answer, the box stays for later
    // (`a_crop_refused_for_memory_keeps_its_box`); done, the command drops
    // it and the selection, and the view fits the new size.
    let params = serde_json::json!({
        "x": r.min.x,
        "y": r.min.y,
        "width": r.width(),
        "height": r.height(),
    });
    if ed.run_asking("image.crop", &params) {
        select_tool(ed, Tool::Move);
    }
}

/// Whether a new object may start at `p` ([`ops::placement_area`]); when not,
/// the status bar says why it is not placed.
fn may_start_at(ed: &mut Editor, p: Pt) -> bool {
    let near = ed.doc().is_some_and(|d| ops::placement_area(d).contains(p));
    if !near {
        ed.set_status("Too far outside the image: not placed");
    }
    near
}

fn cancel_drag(ed: &mut Editor) {
    match std::mem::replace(&mut ed.drag, Drag::None) {
        Drag::Create { before, .. }
        | Drag::BoxMove { before, .. }
        | Drag::Move { before, .. }
        | Drag::Handle { before, .. }
        | Drag::Stroke { before, .. }
        | Drag::Erase { before, .. } => {
            if let Some(t) = ed.tab_mut() {
                t.doc = before;
                t.version += 1;
            }
            ed.clear_selection();
        }
        _ => {}
    }
}

// ------------------------------------------------------------------ pointer

/// The primary button went down or up.
pub struct Click {
    at: Pos2,
    pressed: bool,
    mods: Modifiers,
    /// On the canvas, not on something above it; not known yet at first.
    over: Option<bool>,
    /// Let go for the second time in a row.
    double: bool,
}

/// The next press and release, in the order they came, and what is for the
/// next frame. One frame, a long one on a large image, can hold the end of a
/// drag and the start of the next: the press took the place of the drag,
/// and what was drawn stayed without an undo step
/// (`a_drag_that_starts_as_the_last_one_ends_loses_nothing`). The next frame
/// also knows where the image is now, which a drag may have moved.
fn next_click(
    ctx: &egui::Context,
    resp: &egui::Response,
    ed: &mut Editor,
    buttons: &[ERect],
    pointer: Option<Pos2>,
    diamond: egui::Id,
) -> (Option<Click>, Option<Click>, Vec<Click>) {
    let waited = ed.later_clicks.take();
    let waited = waited.filter(|(frame, _)| frame + 1 >= ctx.cumulative_frame_nr());
    let mut clicks = waited.map(|(_, c)| c).unwrap_or_default();
    let double = ctx.input(|i| {
        clicks.extend(i.events.iter().filter_map(|e| match e {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers,
            } => Some(Click {
                at: *pos,
                pressed: *pressed,
                mods: *modifiers,
                over: None,
                double: false,
            }),
            _ => None,
        }));
        i.pointer
            .button_double_clicked(egui::PointerButton::Primary)
    });
    if double && let Some(b) = clicks.iter_mut().rev().find(|b| !b.pressed) {
        b.double = true;
    }
    // On the same layer as the canvas: the tool drew while the corners were
    // rounded (`a_drag_of_the_corner_diamond_draws_nothing`).
    let diamond = ctx
        .read_response(diamond)
        .filter(|r| r.sense.senses_drag())
        .map(|r| r.rect);
    for b in clicks.iter_mut().filter(|b| b.pressed && b.over.is_none()) {
        // What the pointer is over is known for where it is now only.
        let on_top = if pointer == Some(b.at) {
            resp.hovered()
        } else {
            resp.rect.contains(b.at)
                && ctx.layer_id_at(b.at) == Some(resp.layer_id)
                && !diamond.is_some_and(|r| r.contains(b.at))
        };
        b.over = Some(on_top && !buttons.iter().any(|r| r.contains(b.at)));
    }
    let mut rest = clicks.into_iter().peekable();
    let press = rest.next_if(|b| b.pressed);
    let release = rest.next_if(|b| !b.pressed);
    (press, release, rest.collect())
}

fn handle_pointer(
    ui: &Ui,
    resp: &egui::Response,
    ed: &mut Editor,
    settings: &mut Settings,
    xf: Xf,
    buttons: &[ERect],
    space_down: bool,
    pan_room: Vec2,
) {
    let ctx = ui.ctx();
    // Must be queried outside `ctx.input(..)`: calling back into the context
    // while its input lock is held deadlocks (typing a space used to freeze).
    let typing = ctx.egui_wants_keyboard_input() || ed.text_edit.is_some();
    let space = space_down && !typing;
    let (down, pos, mods, middle_down) = ctx.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.interact_pos().or(i.pointer.hover_pos()),
            i.modifiers,
            i.pointer.middle_down(),
        )
    });
    let (press, release, later) = next_click(ctx, resp, ed, buttons, pos, diamond_id(ui));
    // A drag ends where and as the button is let go: the pointer may have
    // moved on, or a key come up, within the same frame.
    let (pos, mods) = match &release {
        Some(b) => (Some(b.at), b.mods),
        None => (pos, mods),
    };
    let Some(pos) = pos else { return };
    let p = xf.to_doc(pos);
    let over_canvas = resp.hovered() && !buttons.iter().any(|r| r.contains(pos));
    let double = release.as_ref().is_some_and(|b| b.double);

    // Middle mouse or Space+drag pans.
    // Not in the middle of a drag: it ended without its undo step
    // (`a_drag_goes_on_while_the_middle_button_is_down`).
    let panning = matches!(ed.drag, Drag::Pan);
    let pans = (middle_down || (space && down)) && matches!(ed.drag, Drag::None);
    if pans && resp.hovered() || panning {
        if middle_down || (space && down) {
            if pan_room == Vec2::ZERO {
                // The whole image is in view: there is nowhere to pan to.
                return;
            }
            ed.drag = Drag::Pan;
            let delta = ctx.input(|i| i.pointer.delta());
            if let Some(t) = ed.tab_mut() {
                t.view.pan += delta;
            }
            ctx.set_cursor_icon(CursorIcon::Grabbing);
            return;
        }
        // As far as the pointer went in the frame the button was let go in.
        let delta = ctx.input(|i| i.pointer.delta());
        if pan_room != Vec2::ZERO
            && let Some(t) = ed.tab_mut()
        {
            t.view.pan += delta;
        }
        ed.drag = Drag::None;
    }

    if over_canvas && matches!(ed.drag, Drag::None) {
        let icon = match border::handle_at(ed, xf, resp.rect, pos) {
            Some(h) => resize_cursor(HandleId::Rect(h)),
            None => hover_cursor(ed, settings, p, pos, xf),
        };
        ctx.set_cursor_icon(icon);
    }

    // Two quick dabs of a tool that paints stay dabs.
    if double
        && over_canvas
        && !matches!(ed.tool, Tool::Eraser | Tool::Fill)
        && !ed.selecting.polygon_open()
        && let Some(id) = ed.doc().and_then(|d| d.hit_test(p, 4.0 / xf.scale))
        && ed
            .doc()
            .and_then(|d| d.get(id))
            .is_some_and(super::can_be_typed_in)
    {
        cancel_drag(ed);
        ed.open_text_edit(id);
        return;
    }

    if !later.is_empty() {
        ed.later_clicks = Some((ctx.cumulative_frame_nr(), later));
        ctx.request_repaint();
    }
    if let Some(b) = press.as_ref().filter(|b| b.over == Some(true)) {
        ed.guides.clear();
        if !border::press(ed, xf, resp.rect, b.at) {
            let now = ctx.input(|i| i.time);
            on_press(ed, settings, xf.to_doc(b.at), b.at, xf, b.mods, now);
        }
    }
    let released = release.is_some();
    if (released || down && press.is_none()) && !matches!(ed.drag, Drag::None) {
        // Also where it is let go: the pointer may have moved since the last
        // frame, and a fast stroke ended short
        // (`a_drag_goes_to_where_it_is_let_go`).
        let snap = snap_tolerance(xf, mods);
        if matches!(ed.drag, Drag::Select { .. } | Drag::Lasso { .. }) {
            selecting::drag(ed, p, mods, snap, xf.scale);
        } else {
            on_drag(ed, p, mods, snap);
        }
    }
    if released && !matches!(ed.drag, Drag::None) {
        if let Drag::Border(b) = &ed.drag {
            let b = b.clone();
            ed.drag = Drag::None;
            border::release(ed, &b, resp.rect);
            return;
        }
        on_release(ed, settings);
    }
}

/// Screen position of a handle. The callout move handle sits a fixed
/// distance above the box on screen, independent of zoom.
fn handle_screen_pos(obj: &peekture_doc::Object, h: HandleId, hp: Pt, xf: Xf) -> Pos2 {
    match (&obj.kind, h) {
        (ObjectKind::Callout { rect, .. }, HandleId::MoveBox) => {
            let r = rect.normalized().expand(obj.outline_outset());
            xf.to_screen(Pt::new(r.center().x, r.min.y)) - vec2(0.0, 22.0)
        }
        (
            ObjectKind::Callout {
                rect,
                tail,
                extra_tails,
                ..
            },
            HandleId::AddTail,
        ) => {
            // Next to the last pointer, on the side facing away from the box.
            let tails = peekture_doc::Object::callout_tails(rect, *tail, extra_tails, &obj.style);
            let last = *tails.last().unwrap_or(tail);
            let away = if last.x >= rect.normalized().center().x {
                1.0
            } else {
                -1.0
            };
            xf.to_screen(last) + vec2(away * 20.0, 0.0)
        }
        (ObjectKind::Callout { rect, .. }, HandleId::Tail)
            if obj.style.callout.tail() == CalloutTail::Direction =>
        {
            // As far ahead of the point at every zoom: clear of the resize
            // handle there.
            let way = (hp - rect.normalized().center()).normalized();
            let edge = hp - way * (TIP_AHEAD - obj.outline_outset());
            xf.to_screen(edge) + vec2(way.x, way.y) * TIP_AHEAD
        }
        (_, HandleId::Turn) => {
            let up = obj.badge().map_or(0.0, |b| b.angle);
            xf.to_screen(hp) + vec2(up.sin(), -up.cos()) * TURN_AHEAD
        }
        _ => xf.to_screen(hp),
    }
}

pub(super) fn handle_at(ed: &Editor, pos: Pos2, xf: Xf) -> Option<(u64, HandleId)> {
    near_handle(ed, pos, xf).map(|(_, id, h)| (id, h))
}

/// The handle at `pos` and how far from it its middle is.
pub(super) fn near_handle(ed: &Editor, pos: Pos2, xf: Xf) -> Option<(f32, u64, HandleId)> {
    let obj = ed.selected_object()?;
    // A step shows none while its number is typed.
    if selecting::is_in_place(ed) || (ed.text_edit.is_some() && super::is_step(obj)) {
        return None;
    }
    // The middle of a step stays free to move it: at a low zoom the handles
    // of its sides reach over it (`a_small_step_can_be_moved`).
    let middle = obj
        .badge()
        .map(|b| xf.to_screen(b.turned(b.frame().center())).distance(pos));
    obj.handles()
        .into_iter()
        .filter_map(|(h, hp)| {
            let r = if h == HandleId::MoveBox {
                HANDLE_RADIUS + 7.0
            } else {
                HANDLE_RADIUS + 3.0
            };
            let d = handle_screen_pos(obj, h, hp, xf).distance(pos);
            (d <= r && middle.is_none_or(|m| d <= m)).then_some((d, h))
        })
        // The nearest: a small fold's diamond is close to the corner's handle
        // (`a_page_callout_is_drawn_like_a_box_and_its_fold_is_dragged`).
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(d, h)| (d, obj.id, h))
}

/// The crop box: the one being edited, or the whole image while the Crop tool
/// is active (its handles are on the image edges, like the reference app's).
pub fn crop_rect(ed: &Editor) -> Option<Rect> {
    ed.crop
        .or_else(|| (ed.tool == Tool::Crop).then(|| ed.doc().map(|d| d.bounds()))?)
}

fn crop_handle_at(ed: &Editor, pos: Pos2, xf: Xf) -> Option<(Handle, Pt)> {
    let r = crop_rect(ed)?;
    r.handles()
        .into_iter()
        .find(|(_, hp)| xf.to_screen(*hp).distance(pos) <= HANDLE_RADIUS + 4.0)
}

/// The cursor over handle `h` of `obj`, which may be turned.
fn handle_cursor(obj: &peekture_doc::Object, h: HandleId) -> CursorIcon {
    let HandleId::Rect(mut side) = h else {
        return resize_cursor(h);
    };
    let eighths = obj
        .badge()
        .map_or(0.0, |b| (b.angle / std::f32::consts::FRAC_PI_4).round());
    for _ in 0..(eighths as u8 % 8) {
        side = match side {
            Handle::TopLeft => Handle::Top,
            Handle::Top => Handle::TopRight,
            Handle::TopRight => Handle::Right,
            Handle::Right => Handle::BottomRight,
            Handle::BottomRight => Handle::Bottom,
            Handle::Bottom => Handle::BottomLeft,
            Handle::BottomLeft => Handle::Left,
            Handle::Left => Handle::TopLeft,
        };
    }
    resize_cursor(HandleId::Rect(side))
}

fn resize_cursor(h: HandleId) -> CursorIcon {
    match h {
        HandleId::Turn => CursorIcon::Grab,
        HandleId::MoveBox => CursorIcon::Move,
        HandleId::AddTail => CursorIcon::PointingHand,
        HandleId::Fold => CursorIcon::ResizeNwSe,
        HandleId::Rect(Handle::TopLeft | Handle::BottomRight) => CursorIcon::ResizeNwSe,
        HandleId::Rect(Handle::TopRight | Handle::BottomLeft) => CursorIcon::ResizeNeSw,
        HandleId::Rect(Handle::Left | Handle::Right) => CursorIcon::ResizeHorizontal,
        HandleId::Rect(Handle::Top | Handle::Bottom) => CursorIcon::ResizeVertical,
        _ => CursorIcon::Crosshair,
    }
}

/// The object that a press at `p` takes hold of, to select and move it: the
/// cursor shows it, also over one just drawn
/// (`an_object_just_drawn_shows_the_move_cursor_and_is_moved`).
fn grabbed_at(ed: &Editor, settings: &Settings, p: Pt, tol: f32) -> Option<u64> {
    let through = match ed.tool {
        Tool::Fill | Tool::Eraser | Tool::CutOut | Tool::Pen | Tool::GrabText => true,
        // A stroke may start on an object, as the pen's.
        Tool::Highlight if settings.style_for(Tool::Highlight).freehand => true,
        _ => false,
    };
    if through {
        return None;
    }
    let doc = ed.doc()?;
    doc.hit_test(p, tol)
        .filter(|id| !(ed.is_selected(*id) && selecting::beside_piece(ed, p)))
        // What these cover, a text or a pasted picture, is beneath them
        // (`the_highlighter_and_the_blur_cover_a_text_box`).
        .filter(|id| {
            let tool = || doc.get(*id).and_then(|o| super::tool_for_kind(&o.kind));
            let covers = matches!(ed.tool, Tool::Highlight | Tool::Blur);
            !covers || ed.is_selected(*id) || tool() == Some(ed.tool)
        })
}

fn hover_cursor(ed: &Editor, settings: &Settings, p: Pt, pos: Pos2, xf: Xf) -> CursorIcon {
    if ed.selecting.polygon_open() {
        return CursorIcon::Crosshair;
    }
    if let Some((_, h)) = handle_at(ed, pos, xf)
        && let Some(o) = ed.selected_object()
    {
        return handle_cursor(o, h);
    }
    if ed.tool == Tool::Crop {
        if let Some((h, _)) = crop_handle_at(ed, pos, xf) {
            return resize_cursor(HandleId::Rect(h));
        }
        return CursorIcon::Crosshair;
    }
    if ed.everything_selected() && ed.tool == Tool::Selection {
        let over = ed.doc().is_some_and(|d| d.bounds().contains(p));
        return if over {
            CursorIcon::Move
        } else {
            CursorIcon::Crosshair
        };
    }
    if grabbed_at(ed, settings, p, 4.0 / xf.scale).is_some() {
        return CursorIcon::Move;
    }
    match ed.tool {
        Tool::Move => CursorIcon::Default,
        Tool::Text => CursorIcon::Text,
        Tool::CutOut => {
            if ed.cut_vertical {
                CursorIcon::ResizeColumn
            } else {
                CursorIcon::ResizeRow
            }
        }
        _ => CursorIcon::Crosshair,
    }
}

fn on_press(
    ed: &mut Editor,
    settings: &mut Settings,
    p: Pt,
    pos: Pos2,
    xf: Xf,
    mods: Modifiers,
    now: f64,
) {
    // Clicking outside the text being edited, or grabbing one of its handles
    // (resize, pointer, move), finishes editing; the press then continues
    // as a normal handle drag.
    if let Some(te) = &ed.text_edit {
        let inside = ed.doc().and_then(|d| d.get(te.id)).is_some_and(|o| {
            o.frame().is_some_and(|r| r.contains(p)) || o.hit_test(p, 4.0 / xf.scale)
        });
        if inside && handle_at(ed, pos, xf).is_none() {
            return;
        }
        let step = ed.selected_object().is_some_and(super::is_step);
        ed.commit_text_edit();
        if step {
            // Its handles were not to be seen: the press is not for them.
            ed.clear_selection();
        }
    }
    if selecting::polygon_press(ed, p, xf.scale, now) {
        return;
    }
    let Some(doc) = ed.doc() else { return };
    let before = doc.clone();
    let tol = 4.0 / xf.scale;
    ed.pressed = Some((p, tol / 2.0));
    // The whole image is moved with the Selection tool only; any other press
    // ends its selection and does what the tool does.
    if ed.everything_selected() {
        if ed.tool == Tool::Selection && before.bounds().contains(p) {
            if ed.room_for(2 * ed.image_bytes()) {
                ed.drag = Drag::Whole { start: p };
            }
            return;
        }
        ed.clear_selection();
    }

    if let Some((id, handle)) = handle_at(ed, pos, xf) {
        ed.drag = if handle == HandleId::MoveBox {
            Drag::BoxMove {
                before,
                id,
                start: p,
                last: p,
                deselect: false,
            }
        } else if handle == HandleId::AddTail {
            // The blue dot creates a pointer right here and then drags it.
            let mut new_handle = handle;
            if let Some(o) = ed.tab_mut().and_then(|t| t.doc.get_mut(id)) {
                o.drag_handle(HandleId::AddTail, p);
                if let ObjectKind::Callout { extra_tails, .. } = &o.kind {
                    new_handle = HandleId::TailN(extra_tails.len().saturating_sub(1) as u8);
                }
            }
            ed.touch();
            Drag::Handle {
                before,
                id,
                handle: new_handle,
                grab: Grab {
                    at: p,
                    off: Pt::ZERO,
                },
            }
        } else {
            let middle = before.get(id).and_then(|o| {
                let at = o.handles().into_iter().find(|(h, _)| *h == handle);
                at.map(|(h, hp)| xf.to_doc(handle_screen_pos(o, h, hp, xf)))
            });
            let grab = Grab {
                at: p,
                off: middle.map_or(Pt::ZERO, |m| m - p),
            };
            Drag::Handle {
                before,
                id,
                handle,
                grab,
            }
        };
        return;
    }
    if ed.tool == Tool::Crop {
        if let Some((h, middle)) = crop_handle_at(ed, pos, xf) {
            ed.crop = crop_rect(ed);
            if let Some(start) = ed.crop {
                ed.drag = Drag::CropHandle {
                    handle: h,
                    start: start.normalized(),
                    grab: Grab {
                        at: p,
                        off: middle - p,
                    },
                };
            }
        } else {
            ed.drag = Drag::Crop {
                start: clamp_to(p, &before),
            };
        }
        return;
    }

    if let Some(id) = grabbed_at(ed, settings, p, tol) {
        let picks = mods.shift || mods.command;
        // Taken out of the selection only when let go in place: Ctrl may be
        // the start of a move in a straight line.
        let was_selected = ed.is_selected(id);
        let deselect = picks && was_selected;
        if picks && !deselect {
            ed.toggle_select(id);
        } else if !ed.is_selected(id) {
            ed.select_only(id);
        }
        // The lens of a magnifier is moved alone, by the shape around what it
        // enlarges or the line both are.
        let on_lens = before.get(id).is_some_and(|o| o.on_lens_apart(p, tol));
        if on_lens && ed.extra.is_empty() {
            ed.drag = Drag::BoxMove {
                before,
                id,
                start: p,
                last: p,
                deselect,
            };
            return;
        }
        ed.drag = Drag::Move {
            before,
            id,
            start: p,
            last: p,
            moved: false,
            deselect,
            only: !picks && was_selected && !ed.extra.is_empty(),
        };
        return;
    }
    // The first object on a capture with nothing drawn on it: the canvas then
    // shows a rendered copy instead of the image itself. Checked here for every
    // tool that draws one (Fill and the eraser check their own work).
    let draws = matches!(
        ed.tool,
        Tool::Arrow
            | Tool::Line
            | Tool::Text
            | Tool::Callout
            | Tool::Shape
            | Tool::Stamp
            | Tool::Step
            | Tool::Pen
            | Tool::Highlight
            | Tool::Blur
            | Tool::Magnify
            | Tool::Spotlight
    );
    if draws && !room_for_first_object(ed) {
        return;
    }
    let tool = ed.tool;
    let style = settings.style_for(tool);
    match tool {
        Tool::Move => {
            if !(mods.shift || mods.command) {
                ed.clear_selection();
            }
            ed.drag = Drag::SelectBox { start: p, cur: p };
        }
        Tool::Highlight if !style.freehand => {
            let rect = Rect::new(p, p);
            let kind = ObjectKind::HighlightArea { rect };
            create(ed, before, kind, style, p, 4.0 / xf.scale);
        }
        Tool::Selection => selecting::press(ed, p),
        Tool::Spotlight if style.shape == peekture_doc::ShapeKind::Polygon => {
            selecting::start_spotlight(ed, p, style);
        }
        Tool::Arrow | Tool::Line => {
            let kind = if tool == Tool::Arrow {
                ObjectKind::Arrow { a: p, b: p }
            } else {
                ObjectKind::Line { a: p, b: p }
            };
            create(ed, before, kind, style, p, 4.0 / xf.scale);
        }
        Tool::Shape | Tool::Blur | Tool::Spotlight | Tool::Magnify | Tool::Stamp | Tool::Text => {
            let r = Rect::new(p, p);
            let kind = match tool {
                Tool::Shape => ObjectKind::Shape { rect: r },
                Tool::Blur => ObjectKind::Blur { rect: r },
                Tool::Spotlight => ObjectKind::Spotlight {
                    rect: r,
                    corners: Vec::new(),
                },
                Tool::Magnify => ObjectKind::Magnify {
                    rect: r,
                    source: None,
                },
                Tool::Stamp => ObjectKind::Stamp { rect: r },
                _ => ObjectKind::Text {
                    rect: r,
                    text: String::new(),
                },
            };
            // Stamps are placed with a click; everything else needs a drag.
            let threshold = if tool == Tool::Stamp {
                0.0
            } else {
                4.0 / xf.scale
            };
            create(ed, before, kind, style, p, threshold);
        }
        Tool::Callout => {
            create(
                ed,
                before,
                ObjectKind::Callout {
                    rect: Rect::new(p, p),
                    tail: p,
                    text: String::new(),
                    extra_tails: Vec::new(),
                },
                style,
                p,
                4.0 / xf.scale,
            );
        }
        Tool::Step => {
            if !may_start_at(ed, p) {
                ed.clear_selection();
                return;
            }
            let number = ed.tab().map_or(1, |t| t.next_step_number());
            let (size, turn, stretch) =
                before
                    .last_step_pose()
                    .unwrap_or((style.font_size, Object::STEP_TURN, None));
            let style = Style {
                font_size: size,
                ..style
            };
            let mut new_id = 0;
            if let Some(t) = ed.tab_mut() {
                new_id = t.doc.add(
                    ObjectKind::Step {
                        center: p,
                        number,
                        turn,
                        stretch,
                    },
                    style,
                );
                t.step_placed(new_id);
                t.version += 1;
            }
            ed.select_only(new_id);
            ed.drag = Drag::Move {
                before,
                id: new_id,
                start: p,
                last: p,
                moved: true,
                deselect: false,
                only: false,
            };
        }
        Tool::Pen | Tool::Highlight => {
            if !may_start_at(ed, p) {
                ed.clear_selection();
                return;
            }
            let kind = if tool == Tool::Pen {
                ObjectKind::Pen { points: vec![p] }
            } else {
                ObjectKind::Highlight { points: vec![p] }
            };
            let mut new_id = 0;
            if let Some(t) = ed.tab_mut() {
                new_id = t.doc.add(kind, style);
                t.version += 1;
            }
            ed.clear_selection();
            ed.drag = Drag::Stroke { before, id: new_id };
        }
        Tool::Fill => {
            // A copy of the image to fill, a map of the pixels reached, a render.
            if !ed.room_for(ed.image_bytes() * 9 / 4) {
                return;
            }
            let color = style.fill;
            let tol = style.intensity as i32;
            ed.edit("Fill", |d| {
                ops::flood_fill(d, p, color, tol);
            });
        }
        Tool::Eraser => {
            // A copy of the image, a map of what was erased, a render a frame.
            if !ed.room_for(ed.image_bytes() * 9 / 4) {
                return;
            }
            if let Some(t) = ed.active.and_then(|i| ed.tabs.get_mut(i)) {
                // The first dab copies the pixels (undo keeps the old ones),
                // so the display picks it up as a new image by itself.
                let mut stroke = ops::EraseStroke::new(&t.doc);
                let brush = eraser_brush(&style);
                ops::erase_segment(&mut t.doc, &before.base, &mut stroke, p, p, brush);
                t.version += 1;
                ed.drag = Drag::Erase {
                    before,
                    last: p,
                    brush,
                    stroke,
                };
            }
        }
        Tool::CutOut => {
            let s = snap_cut(p, &before);
            ed.drag = Drag::CutOut { start: s, cur: s };
        }
        Tool::GrabText => {
            let s = clamp_to(p, &before);
            ed.drag = Drag::Marquee { start: s, cur: s };
        }
        Tool::Crop | Tool::MagicWand | Tool::Simplify | Tool::SmartMove => {}
    }
}

/// Screen distance (points) within which an edge snaps to the image border.
const SNAP_DISTANCE: f32 = 6.0;

/// The snap distance (to the border and to other objects) in document
/// pixels; Alt switches it off.
fn snap_tolerance(xf: Xf, mods: Modifiers) -> f32 {
    if mods.alt {
        0.0
    } else {
        SNAP_DISTANCE / xf.scale
    }
}

/// The capture inside the canvas: what shapes snap to. The canvas itself can
/// be larger when an object reaches past the capture.
fn image_area(d: &peekture_doc::Document) -> Rect {
    d.original.unwrap_or_else(|| d.bounds())
}

/// The border (`lo` or `hi`) that `v` is within `tol` of.
fn border_coord(v: f32, lo: f32, hi: f32, tol: f32) -> Option<f32> {
    [lo, hi]
        .into_iter()
        .find(|b| tol > 0.0 && (v - b).abs() <= tol)
}

/// A point on whole pixels that sticks to the border of `area` when it is
/// within `tol` of it. Further out it is free, so objects can still extend
/// past the image. With `tol` 0 it only goes to whole pixels.
fn snap_to_border(p: Pt, area: Rect, tol: f32) -> Pt {
    snap_corner(p, area.center(), area, &[], tol)
}

/// Like [`snap_to_border`] for the corner of a box: it lands on the border,
/// or else on an edge of one of `others`. `fixed` is the corner
/// across: snapping never turns the shape over it, nor leaves less than 3 px,
/// which counts as nothing drawn (`Object::is_degenerate`;
/// `a_thin_box_does_not_snap_onto_itself`).
fn snap_corner(p: Pt, fixed: Pt, area: Rect, others: &[Rect], tol: f32) -> Pt {
    let axis = |v: f32, fixed: f32, lo: f32, hi: f32, vertical: bool| {
        let side = if v >= fixed { 1.0 } else { -1.0 };
        let fits = |to: &f32| (to - fixed) * side >= 3.0;
        border_coord(v, lo, hi, tol)
            .filter(fits)
            .unwrap_or_else(|| {
                let to = align::edges(others, vertical).filter(fits).map(|to| to - v);
                (v + align::closest(to, tol).unwrap_or(0.0)).round()
            })
    };
    Pt::new(
        axis(p.x, fixed.x, area.min.x, area.max.x, true),
        axis(p.y, fixed.y, area.min.y, area.max.y, false),
    )
}

/// Where a cut starts or ends: on whole pixels, no snapping; past the
/// canvas it stays on the canvas edge.
fn snap_cut(p: Pt, d: &peekture_doc::Document) -> Pt {
    snap_to_border(clamp_to(p, d), d.bounds(), 0.0)
}

/// How far to move `r` so that an edge close to the border of `area` lies on
/// it, or else one close to an edge of `others`.
fn snap_rect_offset(r: Rect, area: Option<Rect>, others: &[Rect], tol: f32) -> Pt {
    let axis = |min: f32, max: f32, border: Option<(f32, f32)>, vertical: bool| {
        if let Some((lo, _)) = border
            && (min - lo).abs() <= tol
        {
            lo - min
        } else if let Some((_, hi)) = border
            && (max - hi).abs() <= tol
        {
            hi - max
        } else {
            let to = align::edges(others, vertical).flat_map(|e| [e - min, e - max]);
            align::closest(to, tol).unwrap_or(0.0)
        }
    };
    Pt::new(
        axis(r.min.x, r.max.x, area.map(|a| (a.min.x, a.max.x)), true),
        axis(r.min.y, r.max.y, area.map(|a| (a.min.y, a.max.y)), false),
    )
}

/// Where an edge is whose outline, reaching `outset` outside it, ends at `p`;
/// `fixed` is the corner across. Within the outline of that corner it leaves
/// 3 px, or the box was 0 wide all the way past it
/// (`a_box_narrower_than_its_outline_keeps_a_side`).
fn without_outline(p: Pt, fixed: Pt, outset: f32) -> Pt {
    let axis = |v: f32, fixed: f32| {
        let d = v - fixed;
        v - d.signum() * outset.min((d.abs() - 3.0).max(0.0))
    };
    Pt::new(axis(p.x, fixed.x), axis(p.y, fixed.y))
}

/// The rectangle (the outline is inside it) of the box-shaped objects that
/// snap to the image border.
fn snap_rect(o: &peekture_doc::Object) -> Option<Rect> {
    match &o.kind {
        ObjectKind::Shape { rect }
        | ObjectKind::HighlightArea { rect }
        | ObjectKind::Blur { rect }
        | ObjectKind::Spotlight { rect, .. } => Some(rect.normalized()),
        ObjectKind::Magnify { .. } => o.frame(),
        _ => None,
    }
}

fn clamp_to(p: Pt, d: &peekture_doc::Document) -> Pt {
    Pt::new(
        p.x.clamp(0.0, d.width() as f32),
        p.y.clamp(0.0, d.height() as f32),
    )
}

/// The crop box from `r` on whole pixels: what it shows, its label and the
/// cropped image are then the same. Within the image, and at least one pixel
/// wide and high (`the_crop_box_lies_on_whole_pixels`).
fn on_pixels(r: Rect, d: &peekture_doc::Document) -> Rect {
    let side = |a: f32, b: f32, len: u32| {
        let len = len as f32;
        let at = |v: f32| v.round().clamp(0.0, len);
        let (lo, hi) = (at(a.min(b)), at(a.max(b)));
        if hi > lo {
            (lo, hi)
        } else {
            let lo = lo.min(len - 1.0).max(0.0);
            (lo, lo + 1.0)
        }
    };
    let (x0, x1) = side(r.min.x, r.max.x, d.width());
    let (y0, y1) = side(r.min.y, r.max.y, d.height());
    Rect::new(Pt::new(x0, y0), Pt::new(x1, y1))
}

/// Start creating an object. With a `threshold` (document px) the object only
/// appears once the pointer has been dragged that far, so a plain click
/// creates nothing.
fn create(
    ed: &mut Editor,
    before: peekture_doc::Document,
    kind: ObjectKind,
    style: Style,
    start: Pt,
    threshold: f32,
) {
    ed.clear_selection();
    if threshold > 0.0 {
        ed.drag = Drag::Pending {
            before,
            kind,
            style,
            start,
            threshold,
        };
        return;
    }
    add_created(ed, before, kind, style, start);
}

/// Room for the first object, effect or rounded corner on a capture with
/// nothing drawn on it: the canvas then shows a rendered copy of the image
/// instead of the image itself. True when there is room or it is not the
/// first.
pub(crate) fn room_for_first_object(ed: &mut Editor) -> bool {
    let plain = ed
        .doc()
        .is_some_and(|d| d.objects.is_empty() && d.effects.is_empty() && d.corner_radius < 0.5);
    !plain || ed.room_for(ed.image_bytes())
}

fn add_created(
    ed: &mut Editor,
    before: peekture_doc::Document,
    kind: ObjectKind,
    style: Style,
    start: Pt,
) {
    if !may_start_at(ed, start) {
        ed.clear_selection();
        return;
    }
    let mut id = 0;
    if let Some(t) = ed.tab_mut() {
        id = t.doc.add(kind, style);
        t.version += 1;
    }
    // For its size on screen and the pointer's frame while it is drawn.
    ed.selected = Some(id);
    ed.extra.clear();
    ed.drag = Drag::Create { before, id, start };
}

fn snap45(a: Pt, b: Pt) -> Pt {
    let d = b - a;
    let len = d.length();
    let ang = d.y.atan2(d.x);
    let step = std::f32::consts::FRAC_PI_4;
    let snapped = (ang / step).round() * step;
    a + Pt::new(snapped.cos(), snapped.sin()) * len
}

/// `p` on the horizontal or the vertical line through `start`, whichever is
/// closer.
fn on_axis(start: Pt, p: Pt) -> Pt {
    let d = p - start;
    if d.x.abs() >= d.y.abs() {
        Pt::new(p.x, start.y)
    } else {
        Pt::new(start.x, p.y)
    }
}

/// The corner near `p` of a box with `fixed` across (or in its centre) and
/// the proportions of `r`, on whole pixels.
fn in_proportion(fixed: Pt, p: Pt, r: Rect) -> Pt {
    let d = p - fixed;
    let (w, h) = (r.width().max(1.0), r.height().max(1.0));
    let k = (d.x.abs() / w).max(d.y.abs() / h);
    fixed + Pt::new(k * w * d.x.signum(), k * h * d.y.signum())
}

/// `r` with the side or corner `h` at `p` and the one across mirrored, so
/// that the centre stays.
fn resized_around_center(r: Rect, h: Handle, p: Pt) -> Rect {
    let across = match h {
        Handle::TopLeft => Handle::BottomRight,
        Handle::Top => Handle::Bottom,
        Handle::TopRight => Handle::BottomLeft,
        Handle::Right => Handle::Left,
        Handle::BottomRight => Handle::TopLeft,
        Handle::Bottom => Handle::Top,
        Handle::BottomLeft => Handle::TopRight,
        Handle::Left => Handle::Right,
    };
    r.drag_handle(h, p)
        .drag_handle(across, r.center() * 2.0 - p)
}

pub(super) fn square_from(start: Pt, p: Pt) -> Pt {
    let d = p - start;
    let s = d.x.abs().max(d.y.abs());
    start + Pt::new(s * d.x.signum(), s * d.y.signum())
}

fn on_drag(ed: &mut Editor, p: Pt, mods: Modifiers, snap: f32) {
    if let Drag::Pending {
        start, threshold, ..
    } = &ed.drag
    {
        if p.distance(*start) < *threshold {
            return;
        }
        if let Drag::Pending {
            before,
            kind,
            style,
            start,
            ..
        } = std::mem::replace(&mut ed.drag, Drag::None)
        {
            add_created(ed, before, kind, style, start);
        }
    }
    if matches!(
        ed.drag,
        Drag::Move { .. } | Drag::Handle { .. } | Drag::BoxMove { .. } | Drag::Whole { .. }
    ) && let Some((at, far)) = ed.pressed
    {
        if p.distance(at) < far {
            return;
        }
        ed.pressed = None;
    }
    if let Drag::Whole { start } = ed.drag {
        let to = if mods.command { on_axis(start, p) } else { p };
        let d = to - start;
        if d.x.round() == 0.0 && d.y.round() == 0.0 {
            return;
        }
        let Some(t) = ed.tab_mut() else { return };
        let before = t.doc.clone();
        let ids = ops::lift_everything(&mut t.doc);
        t.version += 1;
        ed.select_many(&ids);
        ed.drag = Drag::Move {
            before,
            id: ids.first().copied().unwrap_or_default(),
            start,
            last: start,
            moved: false,
            deselect: false,
            only: false,
        };
    }
    let Some(i) = ed.active else { return };
    let group = ed.selection();
    let Some(tab) = ed.tabs.get_mut(i) else {
        return;
    };
    let area = image_area(&tab.doc);
    // The boxes of the objects that stay where they are: what the dragged one
    // lines up with. With Alt, none.
    let dragged = match &ed.drag {
        Drag::Create { id, .. } | Drag::Handle { id, .. } => Some(*id),
        Drag::Move { id, .. } if group.len() < 2 || !group.contains(id) => Some(*id),
        _ => None,
    };
    let others: Vec<Rect> = match dragged {
        Some(id) if snap > 0.0 => (tab.doc.objects.iter())
            .filter(|o| o.id != id)
            .flat_map(align::outlines)
            .collect(),
        _ => Vec::new(),
    };
    match &mut ed.drag {
        Drag::Create { id, start, .. } => {
            let start = *start;
            if let Some(o) = tab.doc.get_mut(*id) {
                match &mut o.kind {
                    ObjectKind::Arrow { b, .. } | ObjectKind::Line { b, .. } => {
                        *b = if mods.shift { snap45(start, p) } else { p };
                    }
                    ObjectKind::Callout { rect, tail, .. } => {
                        // The pointer tip stays where the drag started; the
                        // bubble follows the cursor in the drag direction.
                        *tail = start;
                        let kind = o.style.callout.tail();
                        if matches!(kind, CalloutTail::None | CalloutTail::Direction) {
                            // Not from what it points at but from corner to
                            // corner, like a shape. An arrow points right as
                            // in the list, or left when drawn to the left.
                            // Without a pointer the tip is for when it is
                            // given a shape that has one.
                            let q = if mods.shift { square_from(start, p) } else { p };
                            let from = if mods.command { start * 2.0 - q } else { start };
                            *rect = Rect::from_points(from, q);
                            *tail = if kind == CalloutTail::None {
                                Object::tail_below(rect)
                            } else {
                                let way = if p.x < start.x { -1.0 } else { 1.0 };
                                callout_tip(*rect, Pt::new(way, 0.0))
                            };
                        } else if p.distance(start) < 8.0 {
                            *rect = Rect::new(start, start); // treated as a click on release
                        } else {
                            // The box spans the far half of the drag, so it grows as
                            // the drag gets longer; keep a usable minimum size.
                            let k = (o.style.font_size / 22.0).clamp(0.6, 4.0);
                            let (min_w, min_h) = (120.0 * k, 56.0 * k);
                            let near = start.lerp(p, 0.5);
                            let mut r = Rect::from_points(near, p);
                            let dx = if p.x >= start.x { 1.0 } else { -1.0 };
                            let dy = if p.y >= start.y { 1.0 } else { -1.0 };
                            if r.width() < min_w {
                                if dx > 0.0 {
                                    r.max.x = r.min.x + min_w
                                } else {
                                    r.min.x = r.max.x - min_w
                                }
                            }
                            if r.height() < min_h {
                                if dy > 0.0 {
                                    r.max.y = r.min.y + min_h
                                } else {
                                    r.min.y = r.max.y - min_h
                                }
                            }
                            *rect = r;
                        }
                    }
                    ObjectKind::Stamp { rect } => {
                        let q = square_from(start, p);
                        let from = if mods.command { start * 2.0 - q } else { start };
                        *rect = Rect::from_points(from, q);
                    }
                    ObjectKind::Shape { rect }
                    | ObjectKind::Text { rect, .. }
                    | ObjectKind::HighlightArea { rect }
                    | ObjectKind::Blur { rect }
                    | ObjectKind::Spotlight { rect, .. }
                    | ObjectKind::Magnify { rect, .. } => {
                        // Whole pixels, and onto the image border or in line
                        // with another object when close to it. Shift keeps the
                        // sides equal; Ctrl grows the box from its centre.
                        let start = if mods.command {
                            Pt::new(start.x.round(), start.y.round())
                        } else {
                            snap_corner(start, p, area, &others, snap)
                        };
                        let q = if mods.shift {
                            square_from(start, Pt::new(p.x.round(), p.y.round()))
                        } else {
                            snap_corner(p, start, area, &others, snap)
                        };
                        let from = if mods.command { start * 2.0 - q } else { start };
                        *rect = Rect::from_points(from, q);
                    }
                    _ => {}
                }
                tab.version += 1;
            }
        }
        Drag::Move {
            id,
            start,
            last,
            moved,
            ..
        } => {
            let to = if mods.command { on_axis(*start, p) } else { p };
            // Whole-pixel steps keep the object's cached layer valid.
            let raw = to - *last;
            let mut d = Pt::new(raw.x.round(), raw.y.round());
            // Drag the whole multi-selection when the grabbed object is part of it.
            let ids = if group.contains(id) {
                group.clone()
            } else {
                vec![*id]
            };
            // A single object lines up with others, and a shape sticks to the
            // image border, while it is close; not off a straight line. `last`
            // follows the snapped position, so the pointer pulls it free again
            // once it has moved further than the snap distance.
            if let [only] = ids[..]
                && let Some(o) = tab.doc.get(only)
                && let Some(r) = snap_rect(o).or_else(|| align::outline(o))
            {
                let border = snap_rect(o).map(|_| area);
                let s = snap_rect_offset(r.translate(d), border, &others, snap);
                if !mods.command || to.y == start.y {
                    d.x += s.x.round();
                }
                if !mods.command || to.x == start.x {
                    d.y += s.y.round();
                }
            }
            if d != Pt::ZERO {
                for oid in ids {
                    if let Some(o) = tab.doc.get_mut(oid) {
                        o.translate(d);
                        o.align_to_pixels();
                        *moved = true;
                    }
                }
                tab.version += 1;
                *last = *last + d;
            }
        }
        Drag::BoxMove {
            id, start, last, ..
        } => {
            let to = if mods.command { on_axis(*start, p) } else { p };
            let raw = to - *last;
            let d = Pt::new(raw.x.round(), raw.y.round());
            if let Some(o) = tab.doc.get_mut(*id) {
                o.store_pointers();
                if let ObjectKind::Callout { rect, .. } | ObjectKind::Magnify { rect, .. } =
                    &mut o.kind
                {
                    *rect = rect.translate(d);
                    tab.version += 1;
                }
            }
            *last = *last + d;
        }
        // Back where it was pressed, with nothing left of the way. A pointer
        // added by the press stays (`a_pointer_dragged_back_is_still_added`).
        Drag::Handle {
            before,
            id,
            handle,
            grab,
        } if p == grab.at
            && before
                .get(*id)
                .is_some_and(|o| o.handles().iter().any(|(h, _)| h == handle)) =>
        {
            if let (Some(o), Some(was)) = (tab.doc.get_mut(*id), before.get(*id)) {
                *o = was.clone();
                tab.version += 1;
            }
        }
        Drag::Handle {
            before,
            id,
            handle,
            grab,
        } => {
            let p = p + grab.off;
            if let Some(o) = tab.doc.get_mut(*id) {
                let rect_handle = matches!(handle, HandleId::Rect(_));
                let was = before.get(*id).and_then(|o| o.frame());
                let mut to = None;
                let p = if let (HandleId::Rect(h), Some(r)) = (*handle, was) {
                    let p = before.get(*id).map_or(p, |o| o.on_frame(p));
                    // The corner across from the handle.
                    let left = matches!(h, Handle::Left | Handle::TopLeft | Handle::BottomLeft);
                    let top = matches!(h, Handle::Top | Handle::TopLeft | Handle::TopRight);
                    let fixed = if mods.command {
                        r.center()
                    } else {
                        Pt::new(
                            if left { r.max.x } else { r.min.x },
                            if top { r.max.y } else { r.min.y },
                        )
                    };
                    let side = matches!(
                        h,
                        Handle::Left | Handle::Right | Handle::Top | Handle::Bottom
                    );
                    // The handle is on the outer side of the outline: that
                    // side snaps.
                    let outset = o.outline_outset();
                    let snaps = snap_rect(o).is_some() && !(mods.shift && !side);
                    let p = if snaps {
                        snap_corner(p, fixed, area, &others, snap)
                    } else {
                        p
                    };
                    let p = without_outline(p, fixed, outset);
                    let p = if mods.shift && !side {
                        let q = in_proportion(fixed, p, r);
                        // The sides of a step lie between pixels.
                        if o.badge().is_some() {
                            q
                        } else {
                            Pt::new(q.x.round(), q.y.round())
                        }
                    } else {
                        p
                    };
                    to = Some(if mods.command {
                        resized_around_center(r, h, p)
                    } else {
                        r.drag_handle(h, p)
                    });
                    p
                } else {
                    match &o.kind {
                        ObjectKind::Arrow { a, b } | ObjectKind::Line { a, b } if mods.shift => {
                            snap45(if *handle == HandleId::Start { *b } else { *a }, p)
                        }
                        ObjectKind::Step { .. } if mods.shift => o
                            .badge()
                            .map_or(p, |b| snap45(b.turned(b.frame().center()), p)),
                        _ => p,
                    }
                };
                // A box from the object as the drag began, not as last drawn:
                // past the edge the handle does not move, the box grows the
                // other way. Normalized every frame, the moved edge became the
                // fixed one and the box jumped
                // (`a_box_resized_past_its_other_edge_turns_over`).
                if rect_handle && let Some(start) = before.get(*id) {
                    o.kind = start.kind.clone();
                    // The size of a step is kept there.
                    o.style.font_size = start.style.font_size;
                }
                if let Some(r) = to {
                    o.set_frame(r);
                } else {
                    o.drag_handle(*handle, p);
                }
                tab.version += 1;
            }
        }
        Drag::Stroke { id, .. } => {
            if let Some(o) = tab.doc.get_mut(*id)
                && let ObjectKind::Pen { points } | ObjectKind::Highlight { points } = &mut o.kind
                && points.last().is_none_or(|l| l.distance(p) > 1.5)
            {
                if mods.shift && !points.is_empty() {
                    // Shift draws a straight segment from the start.
                    points.truncate(1);
                }
                points.push(p);
                tab.version += 1;
            }
        }
        Drag::Erase {
            before,
            last,
            brush,
            stroke,
        } => {
            if let Some(region) =
                ops::erase_segment(&mut tab.doc, &before.base, stroke, *last, p, *brush)
            {
                ed.cache.renderer.base_edited(&tab.doc.base, region);
                // Its pixels changed: never patch over them in part.
                ed.cache.drawn = None;
            }
            *last = p;
            tab.version += 1;
        }
        Drag::Crop { start } => {
            ed.crop = Some(on_pixels(Rect::new(*start, p), &tab.doc));
        }
        // From the box as the drag began, not as last drawn: past the edge
        // it does not move, the box grows the other way. Normalized every
        // frame, the moved edge became the fixed one and the box jumped
        // (`a_box_resized_past_its_other_edge_turns_over`).
        Drag::CropHandle {
            handle,
            start,
            grab,
        } => {
            let to = if p == grab.at {
                *start
            } else {
                start.drag_handle(*handle, p + grab.off)
            };
            ed.crop = Some(on_pixels(to, &tab.doc));
        }
        // The cut snaps to the image border when the cursor goes past it.
        Drag::CutOut { cur, .. } => *cur = snap_cut(p, &tab.doc),
        Drag::Marquee { cur, .. } | Drag::SelectBox { cur, .. } => *cur = p,
        Drag::Border(_)
        | Drag::Pan
        | Drag::None
        | Drag::Pending { .. }
        | Drag::Whole { .. }
        | Drag::Select { .. }
        | Drag::Lasso { .. } => {}
    }
    // Only for what snaps: text is resized freely, and stamps and callouts
    // are drawn freely.
    let created = matches!(ed.drag, Drag::Create { .. });
    let moved = matches!(ed.drag, Drag::Move { .. });
    let image = tab.doc.bounds();
    ed.guides = dragged
        .and_then(|id| tab.doc.get(id))
        .filter(|o| {
            let text = matches!(o.kind, ObjectKind::Text { .. });
            moved || snap_rect(o).is_some() || (created && text)
        })
        .and_then(align::outline)
        .map(|r| align::guides(r, &others, image))
        .unwrap_or_default();
}

/// The eraser brush a style describes (its width is the brush's diameter).
pub fn eraser_brush(s: &Style) -> ops::EraserBrush {
    ops::EraserBrush {
        radius: s.width * 0.5,
        opacity: s.opacity,
        antialias: s.antialias,
    }
}

/// A drag stores where a callout's mirrored pointer is
/// ([`Object::store_pointers`]). Let go where it began, the callout goes back
/// to what it was, or the drag was an undo step that changes nothing to see.
fn mirror_unmoved_pointers(ed: &mut Editor, before: &peekture_doc::Document, id: u64) {
    if let Some(was) = before.get(id)
        && let Some(o) = ed.tab_mut().and_then(|t| t.doc.get_mut(id))
        && !was.pointers().is_empty()
        && (o.frame(), o.pointers()) == (was.frame(), was.pointers())
    {
        o.kind = was.kind.clone();
    }
}

fn on_release(ed: &mut Editor, settings: &mut Settings) {
    match std::mem::replace(&mut ed.drag, Drag::None) {
        Drag::Create { before, id, start } => {
            let tool = ed.tool;
            let Some(tab) = ed.tab_mut() else { return };
            let Some(o) = tab.doc.get_mut(id) else { return };
            o.normalize();
            let mut needs_text = false;
            if o.is_degenerate()
                || match (&o.kind, o.frame()) {
                    (ObjectKind::Text { .. }, _) => o.bounds().width() < 12.0,
                    // One without a pointer may be drawn flat: no box to type in.
                    (ObjectKind::Callout { .. }, Some(r)) => r.width() < 12.0 || r.height() < 12.0,
                    _ => false,
                }
            {
                let style = o.style.clone();
                match &mut o.kind {
                    ObjectKind::Text { rect, .. } => {
                        *rect = default_rect(Tool::Text, start, &style)
                    }
                    ObjectKind::Callout { rect, tail, .. } => {
                        let kind = style.callout.tail();
                        let drawn = *rect;
                        *rect = default_rect(Tool::Callout, start, &style);
                        if matches!(kind, CalloutTail::None | CalloutTail::Direction) {
                            // Too flat or too narrow: the side long enough
                            // stays as drawn, and so does the way it points.
                            let left = kind == CalloutTail::Direction && tail.x < drawn.center().x;
                            let across = if left { rect.width() } else { 0.0 };
                            *rect = rect.translate(Pt::new(-across, start.y - rect.min.y));
                            if drawn.width() >= 12.0 {
                                (rect.min.x, rect.max.x) = (drawn.min.x, drawn.max.x);
                            }
                            if drawn.height() >= 12.0 {
                                (rect.min.y, rect.max.y) = (drawn.min.y, drawn.max.y);
                            }
                            *tail = if kind == CalloutTail::None {
                                Object::tail_below(rect)
                            } else {
                                callout_tip(*rect, Pt::new(if left { -1.0 } else { 1.0 }, 0.0))
                            };
                        } else {
                            *tail = start;
                        }
                    }
                    ObjectKind::Stamp { rect } => *rect = default_rect(Tool::Stamp, start, &style),
                    _ => {
                        tab.doc.remove(id);
                        tab.version += 1;
                        ed.clear_selection();
                        return;
                    }
                }
            }
            let image = before.bounds();
            if let Some(o) = tab.doc.get_mut(id) {
                needs_text = o.text().is_some();
                o.settle_lens(None, image);
            }
            tab.version += 1;
            if !ed.commit_drag(&format!("Add {}", tool.name()), before) {
                return;
            }
            if needs_text {
                ed.begin_text_edit(id);
            } else {
                // Tool Properties are for the next object now: a colour
                // picked for that one changed the one just drawn
                // (`a_colour_picked_after_drawing_is_for_the_next_object`).
                ed.clear_selection();
            }
        }
        Drag::Move {
            before,
            id,
            moved,
            deselect,
            only,
            ..
        } => {
            if deselect && !moved {
                ed.toggle_select(id);
            } else if only && !moved {
                ed.select_only(id);
            } else if moved {
                // A step just placed, as any object just drawn.
                let placed = before.get(id).is_none();
                let label = if placed { "Add Step" } else { "Move" };
                ed.commit_drag(label, before);
                if placed {
                    ed.clear_selection();
                }
            }
        }
        Drag::Handle {
            before, id, handle, ..
        } => {
            let mut label = "Resize";
            if let Some(o) = ed.tab_mut().and_then(|t| t.doc.get_mut(id)) {
                if handle == HandleId::Turn {
                    label = "Turn Step";
                } else if let Some(b) = o.badge() {
                    // The first one on another image covers as much.
                    let round = (b.half.x * b.half.y).sqrt() / b.half.x.max(b.half.y);
                    let tool = &mut settings.tool_styles;
                    tool.entry(Tool::Step)
                        .or_insert_with(|| Tool::Step.default_style())
                        .font_size = o.style.font_size * round;
                }
                o.drop_pointer_if_inside(handle);
                o.normalize();
                grow_text_box(o);
                // Resized to nothing it was still there, not to be seen
                // (`a_box_resized_to_nothing_stays_as_it_was`).
                if o.is_degenerate()
                    && let Some(was) = before.get(id)
                {
                    o.kind = was.kind.clone();
                }
            }
            mirror_unmoved_pointers(ed, &before, id);
            ed.commit_drag(label, before);
        }
        Drag::Stroke { before, id } => {
            let degenerate = ed
                .doc()
                .and_then(|d| d.get(id))
                .is_none_or(|o| o.is_degenerate());
            if degenerate {
                if let Some(t) = ed.tab_mut() {
                    t.doc.remove(id);
                    t.version += 1;
                }
            } else {
                ed.commit_drag(&format!("Draw {}", ed.tool.name()), before);
            }
        }
        Drag::Erase { before, .. } => ed.commit("Erase", before),
        Drag::BoxMove {
            before,
            id,
            start,
            last,
            deselect,
        } => {
            if deselect && start == last {
                ed.toggle_select(id);
                return;
            }
            mirror_unmoved_pointers(ed, &before, id);
            let lens = before
                .get(id)
                .is_some_and(|o| matches!(o.kind, ObjectKind::Magnify { .. }));
            let label = if lens {
                "Move Lens"
            } else {
                "Move Callout Box"
            };
            ed.commit_drag(label, before);
        }
        Drag::Crop { .. } | Drag::CropHandle { .. } => {
            if ed.crop.is_some_and(|r| r.width() < 2.0 || r.height() < 2.0) {
                ed.crop = None;
            }
        }
        Drag::CutOut { start, cur } => {
            let vertical = ed.cut_vertical;
            let seam = ed.cut_seam;
            let (a, b) = if vertical {
                (start.x, cur.x)
            } else {
                (start.y, cur.y)
            };
            // A plain click removes a single pixel row/column.
            let (a, b) = if (a - b).abs() < 1.0 {
                (a.floor(), a.floor() + 1.0)
            } else {
                (a, b)
            };
            let params = serde_json::json!({
                "vertical": vertical,
                "from": a,
                "to": b,
                "seam": seam.name(),
            });
            ed.run_asking("image.cutOut", &params);
        }
        Drag::Marquee { start, cur } => {
            // Click = whole image, drag = that area.
            let r = Rect::from_points(start, cur);
            let area = (r.width() >= 4.0 && r.height() >= 4.0).then_some(r);
            crate::ocr_ui::grab_text(ed, area);
        }
        drawn @ (Drag::Select { .. } | Drag::Lasso { .. }) => selecting::release(ed, drawn),
        Drag::SelectBox { start, cur } => {
            let r = Rect::from_points(start, cur);
            if r.width() >= 2.0 || r.height() >= 2.0 {
                let hits = ed
                    .doc()
                    .map(|d| ops::objects_overlapping(d, r))
                    .unwrap_or_default();
                for id in hits {
                    if !ed.is_selected(id) {
                        ed.toggle_select(id);
                    }
                }
            }
        }
        // A click.
        Drag::Whole { .. } => ed.clear_selection(),
        Drag::Border(_) | Drag::Pan | Drag::None | Drag::Pending { .. } => {}
    }
}

// ------------------------------------------------------------------ overlays

/// The outer edge of a line `width` wide around `image`, brought inside
/// `canvas` where the image reaches out of it: zoomed in, the line was off the
/// screen and nothing showed that Delete would empty the image. None when the
/// image is out of view.
fn outline_in_view(image: ERect, canvas: ERect, width: f32) -> Option<ERect> {
    image
        .intersects(canvas)
        .then(|| image.expand(width).intersect(canvas))
}

fn draw_overlays(
    painter: &egui::Painter,
    ed: &Editor,
    settings: &Settings,
    xf: Xf,
    pal: &Palette,
    ui: &Ui,
) {
    let accent = pal.accent;
    let doc_rect = ed.doc().map(|d| xf.rect_to_screen(d.bounds()));

    // Crop: dim everything outside the crop box, thirds grid inside, blue
    // corner brackets and edge bars as handles.
    if let (Some(r), Some(dr)) = (crop_rect(ed), doc_rect) {
        let cr = xf.rect_to_screen(r);
        let dim = Color32::from_black_alpha(130);
        for band in [
            ERect::from_min_max(dr.min, pos2(dr.max.x, cr.min.y)),
            ERect::from_min_max(pos2(dr.min.x, cr.max.y), dr.max),
            ERect::from_min_max(pos2(dr.min.x, cr.min.y), pos2(cr.min.x, cr.max.y)),
            ERect::from_min_max(pos2(cr.max.x, cr.min.y), pos2(dr.max.x, cr.max.y)),
        ] {
            if band.is_positive() {
                painter.rect_filled(band, 0, dim);
            }
        }
        let grid = Stroke::new(1.0, Color32::from_white_alpha(150));
        for k in [1.0 / 3.0, 2.0 / 3.0] {
            let x = cr.left() + cr.width() * k;
            let y = cr.top() + cr.height() * k;
            painter.line_segment([pos2(x, cr.top()), pos2(x, cr.bottom())], grid);
            painter.line_segment([pos2(cr.left(), y), pos2(cr.right(), y)], grid);
        }
        painter.rect_stroke(cr, 0, Stroke::new(1.0, accent), StrokeKind::Outside);
        for (h, hp) in r.handles() {
            crop_handle(painter, h, xf.to_screen(hp), accent);
        }
        if ed.crop.is_some() {
            let label = format!("{} × {}", r.width().round(), r.height().round());
            pill(painter, cr.center_top() - vec2(0.0, 16.0), &label);
        }
    }

    match &ed.drag {
        Drag::CutOut { start, cur } => {
            if let Some(dr) = doc_rect {
                let (a, b) = (xf.to_screen(*start), xf.to_screen(*cur));
                let band = if ed.cut_vertical {
                    ERect::from_min_max(pos2(a.x.min(b.x), dr.min.y), pos2(a.x.max(b.x), dr.max.y))
                } else {
                    ERect::from_min_max(pos2(dr.min.x, a.y.min(b.y)), pos2(dr.max.x, a.y.max(b.y)))
                };
                painter.rect_filled(band, 0, Color32::from_rgba_unmultiplied(226, 54, 45, 90));
                painter.rect_stroke(
                    band,
                    0,
                    Stroke::new(1.0, pal.capture_red),
                    StrokeKind::Inside,
                );
            }
        }
        Drag::Marquee { start, cur } => {
            let r = ERect::from_two_pos(xf.to_screen(*start), xf.to_screen(*cur));
            dashed_rect(painter, r, 1.0, Color32::WHITE, Color32::BLACK);
        }
        Drag::SelectBox { start, cur } => {
            let r = ERect::from_two_pos(xf.to_screen(*start), xf.to_screen(*cur));
            painter.rect_filled(r, 0, pal.accent.gamma_multiply(0.12));
            dashed_rect(painter, r, 1.0, pal.accent, Color32::WHITE);
        }
        Drag::None if ed.tool == Tool::CutOut => {
            // Show where the cut would start before the mouse is pressed.
            if let (Some(dr), Some(hp)) = (doc_rect, ui.ctx().pointer_hover_pos()) {
                // Beyond the image the cut starts at the border, as it will on press.
                let over_canvas = painter.clip_rect().contains(hp);
                let hp = match ed.doc() {
                    Some(d) => xf.to_screen(snap_cut(xf.to_doc(hp), d)),
                    None => hp,
                };
                if over_canvas {
                    // A fine dark wiggle across the image, as the reference app draws it
                    // whatever the seam style: a 6 px wave, 1 px either side.
                    let len = if ed.cut_vertical {
                        dr.height()
                    } else {
                        dr.width()
                    };
                    let steps = len.ceil().max(1.0) as usize;
                    let line: Vec<Pos2> = (0..=steps)
                        .map(|k| {
                            let along = len * k as f32 / steps as f32;
                            let off = (along * std::f32::consts::TAU / 6.0).sin();
                            if ed.cut_vertical {
                                pos2(hp.x + off, dr.min.y + along)
                            } else {
                                pos2(dr.min.x + along, hp.y + off)
                            }
                        })
                        .collect();
                    painter.add(Shape::line(line, Stroke::new(1.5, Color32::from_gray(64))));
                }
            }
        }
        _ => {}
    }

    selecting::draw(painter, ed, xf, pal, ui);

    // Where the dragged object lines up with others.
    if matches!(
        ed.drag,
        Drag::Create { .. } | Drag::Move { .. } | Drag::Handle { .. }
    ) {
        for g in &ed.guides {
            let at = |along| {
                xf.to_screen(if g.vertical {
                    Pt::new(g.at, along)
                } else {
                    Pt::new(along, g.at)
                })
            };
            painter.line_segment([at(g.from), at(g.to)], Stroke::new(1.0, pal.capture_red));
        }
    }

    // The whole image is selected: a line around it.
    if ed.everything_selected() {
        let [w, h] = ed.cache.size;
        let image = ERect::from_min_size(xf.img_min, vec2(w as f32, h as f32) * xf.scale);
        if let Some(r) = outline_in_view(image, painter.clip_rect(), selecting::LINE) {
            // Moving dashes, while the keys are for the image: Delete
            // empties it.
            let r = r.shrink(selecting::LINE / 2.0);
            let corners = [
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
                r.left_top(),
            ];
            selecting::moving_dashes(painter, &corners, ed, ui);
        }
    }

    // Secondary selected objects: outline only.
    if let Some(doc) = ed.doc() {
        for id in &ed.extra {
            if let Some(o) = doc.get(*id) {
                selection_boxes(painter, o, xf, accent);
            }
        }
    }

    // Selection outline + handles.
    if let Some(o) = ed.selected_object()
        && (ed.text_edit.is_none()
            || !(super::is_step(o) || matches!(o.kind, ObjectKind::Text { .. })))
        && !selecting::is_in_place(ed)
    {
        // Lines and callouts show only their handles, no selection border.
        let is_line = matches!(
            o.kind,
            ObjectKind::Arrow { .. } | ObjectKind::Line { .. } | ObjectKind::Callout { .. }
        );
        if !is_line {
            selection_boxes(painter, o, xf, accent);
        }
        for (h, hp) in o.handles() {
            let sp = handle_screen_pos(o, h, hp, xf);
            if matches!(h, HandleId::Tail | HandleId::TailN(_)) {
                painter.circle(
                    sp,
                    HANDLE_RADIUS,
                    Color32::from_rgb(255, 200, 0),
                    Stroke::new(1.0, Color32::BLACK),
                );
            } else if h == HandleId::Turn {
                let from = xf.to_screen(hp);
                let way = (sp - from).normalized() * HANDLE_RADIUS;
                painter.line_segment([from + way, sp], Stroke::new(1.0, accent));
                let green = Color32::from_rgb(60, 190, 80);
                painter.circle(sp, HANDLE_RADIUS, green, Stroke::new(1.0, Color32::WHITE));
            } else if h == HandleId::Fold {
                let d = HANDLE_RADIUS + 1.0;
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        sp - vec2(0.0, d),
                        sp + vec2(d, 0.0),
                        sp + vec2(0.0, d),
                        sp - vec2(d, 0.0),
                    ],
                    Color32::from_rgb(255, 200, 0),
                    Stroke::new(1.0, Color32::BLACK),
                ));
            } else if h == HandleId::AddTail {
                painter.circle(
                    sp,
                    HANDLE_RADIUS + 1.0,
                    accent,
                    Stroke::new(1.0, Color32::WHITE),
                );
                let ir = ERect::from_center_size(sp, vec2(9.0, 9.0));
                crate::icons::paint(painter, ir, crate::icons::Icon::Plus, Color32::WHITE);
            } else if h == HandleId::MoveBox && o.lens_apart().is_some() {
                move_arrows(painter, sp, accent);
            } else if h == HandleId::MoveBox {
                painter.circle(
                    sp,
                    HANDLE_RADIUS + 5.0,
                    Color32::WHITE,
                    Stroke::new(1.5, accent),
                );
                let ir = ERect::from_center_size(sp, vec2(14.0, 14.0));
                crate::icons::paint(painter, ir, crate::icons::Icon::Tool(Tool::Move), accent);
            } else {
                handle_square(painter, sp, accent);
            }
        }
    }

    // Eraser brush preview.
    if ed.tool == Tool::Eraser
        && let Some(hp) = ui.ctx().pointer_hover_pos()
    {
        let brush = eraser_brush(&settings.style_for(Tool::Eraser));
        let r = brush.radius * xf.scale;
        // The inside is shaded (more for a stronger brush), so the brush
        // reads as the area it erases, not as a ring.
        let shade = (brush.opacity.clamp(0.0, 1.0) * 110.0) as u8;
        if brush.one_pixel() {
            // The pixel it erases.
            let p = xf.to_doc(hp);
            let min = xf.to_screen(Pt::new(p.x.floor(), p.y.floor()));
            let pixel = ERect::from_min_size(min, vec2(xf.scale, xf.scale));
            painter.rect_filled(pixel, 0, Color32::from_white_alpha(shade));
            for (by, color) in [(0.0, Color32::BLACK), (1.0, Color32::WHITE)] {
                let line = Stroke::new(1.0, color);
                painter.rect_stroke(pixel.expand(by), 0, line, egui::StrokeKind::Outside);
            }
            return;
        }
        painter.circle_filled(hp, r, Color32::from_white_alpha(shade));
        painter.circle_stroke(hp, r, Stroke::new(1.0, Color32::BLACK));
        painter.circle_stroke(hp, r + 1.0, Stroke::new(1.0, Color32::WHITE));
    }
}

/// The dashed box around a selected object: one around each shape of a
/// magnifier with its lens apart.
fn selection_boxes(painter: &egui::Painter, o: &peekture_doc::Object, xf: Xf, accent: Color32) {
    if let Some(b) = o.badge() {
        // Turned with it.
        let outset = o.outline_outset() + 0.5 / xf.scale;
        let [a, b, c, d] = b.box_corners(outset).map(|p| xf.to_screen(p));
        dashed_line(painter, &[a, b, c, d, a], 1.0, accent, Color32::WHITE);
        return;
    }
    let boxes = match o.lens_apart() {
        Some(lens) => [o.frame(), Some(lens)],
        None => [Some(o.outer_bounds()), None],
    };
    for r in boxes.into_iter().flatten() {
        let b = xf.rect_to_screen(r).expand(0.5);
        dashed_rect(painter, b, 1.0, accent, Color32::WHITE);
    }
}

/// Four arrows from a middle: what lies here is moved. With a white edge, so
/// that they show on any image.
fn move_arrows(painter: &egui::Painter, at: Pos2, accent: Color32) {
    let ways = [
        vec2(1.0, 0.0),
        vec2(0.0, 1.0),
        vec2(-1.0, 0.0),
        vec2(0.0, -1.0),
    ];
    for (color, edge) in [(Color32::WHITE, 1.5), (accent, 0.0)] {
        for way in ways {
            let line = Stroke::new(2.0 + 2.0 * edge, color);
            painter.line_segment([at, at + way * 8.0], line);
            let head = vec![
                at + way * 12.0,
                at + way * 7.0 + way.rot90() * 4.0,
                at + way * 7.0 - way.rot90() * 4.0,
            ];
            let rim = Stroke::new(2.0 * edge, color);
            painter.add(egui::Shape::convex_polygon(head, color, rim));
        }
    }
}

/// A crop handle: an L-shaped bracket at a corner, a short bar on an edge,
/// drawn just outside the box with a white rim so it shows on any image.
fn crop_handle(painter: &egui::Painter, h: Handle, at: Pos2, accent: Color32) {
    const LEN: f32 = 16.0;
    const THICK: f32 = 4.0;
    // Which way the box lies from the handle (-1, 0, 1 per axis).
    let (sx, sy) = match h {
        Handle::TopLeft => (1.0, 1.0),
        Handle::Top => (0.0, 1.0),
        Handle::TopRight => (-1.0, 1.0),
        Handle::Right => (-1.0, 0.0),
        Handle::BottomRight => (-1.0, -1.0),
        Handle::Bottom => (0.0, -1.0),
        Handle::BottomLeft => (1.0, -1.0),
        Handle::Left => (1.0, 0.0),
    };
    let o = at - vec2(sx, sy) * (THICK / 2.0);
    let bars: Vec<ERect> = match (sx == 0.0, sy == 0.0) {
        // Edge bars along the edge.
        (true, _) => vec![ERect::from_center_size(o, vec2(LEN + 6.0, THICK))],
        (_, true) => vec![ERect::from_center_size(o, vec2(THICK, LEN + 6.0))],
        _ => vec![
            ERect::from_two_pos(
                o - vec2(sx, sy) * (THICK / 2.0),
                o + vec2(sx * LEN, sy * THICK / 2.0),
            ),
            ERect::from_two_pos(
                o - vec2(sx, sy) * (THICK / 2.0),
                o + vec2(sx * THICK / 2.0, sy * LEN),
            ),
        ],
    };
    for b in &bars {
        painter.rect_filled(b.expand(1.0), 1, Color32::WHITE);
    }
    for b in bars {
        painter.rect_filled(b, 0, accent);
    }
}

/// Crop and Cancel, centred under the image (inside the canvas when the
/// image reaches its bottom), while the Crop tool is active.
fn crop_buttons(ui: &mut Ui, ed: &mut Editor, xf: Xf, canvas: ERect, pal: &Palette) {
    let [crop, cancel] = crop_button_rects(ed, xf, canvas)[..] else {
        return;
    };
    let label = |t: &str, c: Color32| egui::RichText::new(t).strong().color(c);
    let crop_btn = egui::Button::new(label("Crop", pal.on_accent))
        .fill(pal.accent)
        .truncate();
    if ui
        .put(crop, crop_btn)
        .on_hover_text("Keep the area inside the box (Enter)")
        .clicked()
    {
        apply_crop(ed);
    }
    let cancel_btn = egui::Button::new(label("Cancel", pal.text))
        .fill(pal.panel)
        .stroke(Stroke::new(1.0, pal.border))
        .truncate();
    if ui
        .put(cancel, cancel_btn)
        .on_hover_text("Put the box back around the whole image (Esc)")
        .clicked()
    {
        ed.crop = None;
    }
}

/// Where Crop and Cancel go (screen), or nothing when they are not shown.
fn crop_button_rects(ed: &Editor, xf: Xf, canvas: ERect) -> Vec<ERect> {
    if ed.tool != Tool::Crop || !matches!(ed.drag, Drag::None) {
        return Vec::new();
    }
    let Some(doc) = ed.doc() else {
        return Vec::new();
    };
    // Under the crop box, as in the reference app (`the_crop_buttons_follow_the_crop_box`);
    // if there is no room, inside it above the bottom handle.
    let dr = xf.rect_to_screen(ed.crop.unwrap_or_else(|| doc.bounds()).normalized());
    // On a tiny canvas smaller, so both stay on it: past its edge they could
    // not be pressed (`the_crop_buttons_fit_a_tiny_canvas`).
    let gap = 8.0;
    let size = vec2(
        (canvas.width() / 2.0 - gap).clamp(0.0, 84.0),
        canvas.height().clamp(0.0, 30.0),
    );
    let below = dr.bottom() + 14.0;
    let y = if below + size.y + 10.0 <= canvas.bottom() {
        below
    } else {
        (dr.bottom() - size.y - 18.0).min(canvas.bottom() - size.y - 10.0)
    }
    .max(canvas.top() + 10.0)
    .min(canvas.bottom() - size.y);
    // Not `clamp`: rounding may cross its bounds, and it panics then.
    let x = dr
        .center()
        .x
        .min(canvas.right() - size.x - gap)
        .max(canvas.left() + size.x + gap);
    vec![
        ERect::from_min_size(pos2(x - size.x - gap / 2.0, y), size),
        ERect::from_min_size(pos2(x + gap / 2.0, y), size),
    ]
}

fn handle_square(painter: &egui::Painter, c: Pos2, accent: Color32) {
    let r = ERect::from_center_size(c, vec2(HANDLE_RADIUS * 2.0, HANDLE_RADIUS * 2.0));
    painter.rect_filled(r, 2, Color32::WHITE);
    painter.rect_stroke(r, 2, Stroke::new(1.5, accent), StrokeKind::Inside);
}

/// `px`: the line width; the dashes follow it.
fn dashed_rect(painter: &egui::Painter, r: ERect, px: f32, a: Color32, b: Color32) {
    let pts = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        r.left_top(),
    ];
    dashed_line(painter, &pts, px, a, b);
}

fn dashed_line(painter: &egui::Painter, pts: &[Pos2], px: f32, a: Color32, b: Color32) {
    painter.add(Shape::line(pts.to_vec(), Stroke::new(px, b)));
    let (dash, gap) = (5.0 * px, 4.0 * px);
    let seen = painter.clip_rect().expand(dash + gap);
    for (p, q) in pts.iter().zip(pts.iter().skip(1)) {
        // Only the dashes on screen: around a huge box there are billions
        // (`a_huge_dashed_box_has_only_the_dashes_on_screen`).
        let long = (*q - *p).length();
        if !seen.intersects(ERect::from_two_pos(*p, *q)) || !(long.is_finite() && long > 0.0) {
            continue;
        }
        let along = (*q - *p) / long;
        let at = |c: Pos2| (c - *p).dot(along);
        // All four corners: the line may be slanted
        // (`a_turned_box_has_dashes_along_its_sides`).
        let ends = [
            seen.left_top(),
            seen.right_top(),
            seen.right_bottom(),
            seen.left_bottom(),
        ]
        .map(at);
        let first = ends.into_iter().fold(f32::INFINITY, f32::min);
        let last = ends.into_iter().fold(f32::NEG_INFINITY, f32::max);
        // From a whole number of dashes, so they stay where they are.
        let from = (first.max(0.0) / (dash + gap)).floor() * (dash + gap);
        let to = last.min(long);
        if from >= to {
            continue;
        }
        painter.extend(Shape::dashed_line(
            &[*p + along * from, *p + along * to],
            Stroke::new(px, a),
            dash,
            gap,
        ));
    }
}

pub(super) fn pill(painter: &egui::Painter, at: Pos2, text: &str) {
    let galley =
        painter.layout_no_wrap(text.to_owned(), FontId::proportional(12.0), Color32::WHITE);
    let r = ERect::from_center_size(at, galley.size() + vec2(12.0, 6.0));
    painter.rect_filled(r, 8, Color32::from_black_alpha(190));
    painter.galley(r.min + vec2(6.0, 3.0), galley, Color32::WHITE);
}

// ---------------------------------------------------------------- text edit

/// The largest font the typing overlay asks egui for, in points: 512 px, less
/// where the font texture is small. A glyph can be many times wider than its
/// font size (some ligatures) and must still fit one row of that texture.
fn max_overlay_font(ctx: &egui::Context) -> f32 {
    let side = ctx.input(|i| i.max_texture_side) as f32;
    (side / 16.0).clamp(16.0, 512.0) / ctx.pixels_per_point()
}

/// `enter`: pressed in this frame, which ends the number of a step.
fn text_edit_area(ui: &mut Ui, ed: &mut Editor, xf: Xf, canvas: ERect, enter: bool) {
    let Some(id) = ed.text_edit.as_ref().map(|t| t.id) else {
        return;
    };
    let Some(mut obj) = ed.doc().and_then(|d| d.get(id)).cloned() else {
        ed.text_edit = None;
        return;
    };
    let step = super::is_step(&obj);
    if let (ObjectKind::Step { number, .. }, Some(te)) = (&obj.kind, &mut ed.text_edit) {
        // Another kind of label was picked meanwhile.
        let labels = obj.style.step_label;
        if te.labels != labels {
            te.labels = labels;
            te.buffer = labels.format(*number);
        }
    }
    let (r, centered) = match &obj.kind {
        ObjectKind::Step { .. } => {
            let (Some(badge), Some(te)) = (obj.badge(), &ed.text_edit) else {
                return;
            };
            let (center, style) = peekture_render::step_label(&badge, &te.buffer, &obj.style);
            obj.style = style;
            // As large as its label, see below.
            (Rect::from_center(center, 0.0, 0.0), true)
        }
        // The renderer's padding, so the text sits where it will be drawn.
        ObjectKind::Text { rect, .. } => (peekture_doc::Object::text_area(rect, &obj.style), false),
        ObjectKind::Callout {
            rect,
            tail,
            extra_tails,
            ..
        } => {
            let tails = peekture_doc::Object::callout_tails(rect, *tail, extra_tails, &obj.style);
            (
                peekture_doc::callout_text_rect(*rect, &tails, &obj.style),
                true,
            )
        }
        _ => return,
    };
    let size = (obj.style.font_size * xf.scale).max(6.0);
    // Glyphs over `max_overlay_font` are laid out at that size and the whole
    // layer is scaled up: egui panics on (or runs out of memory for) a glyph
    // that does not fit its font texture (`huge_text_can_be_typed`). From here
    // on everything is in the layer's own points.
    if !size.is_finite() {
        return;
    }
    let grow = (size / max_overlay_font(ui.ctx())).max(1.0);
    let to_screen = egui::emath::TSTransform::from_scaling(grow);
    let (sr, size) = (to_screen.inverse() * xf.rect_to_screen(r), size / grow);
    let font = FontId::new(size, document_font(ui.ctx(), &obj.style));
    // The renderer centres the font's own height in each line (half the
    // difference above, half below); egui starts the glyphs at the top of
    // the line: the box moves by that half.
    let natural = ui.ctx().fonts_mut(|f| f.row_height(&font));
    let line_height = obj.style.font_size.max(4.0) * peekture_render::LINE_HEIGHT * xf.scale / grow;
    let c = obj.style.text_color;
    let color = Color32::from_rgb(c.r, c.g, c.b);
    // Laid out as the renderer lays it out: its font and line height,
    // centred in a callout.
    // A number stays on one line, however the fonts round.
    let layout = move |text: &str, wrap: f32| {
        let wrap = if step { f32::INFINITY } else { wrap };
        let mut job = egui::text::LayoutJob::single_section(
            text.to_owned(),
            egui::TextFormat {
                font_id: font.clone(),
                color,
                line_height: Some(line_height),
                ..Default::default()
            },
        );
        job.wrap.max_width = wrap;
        if centered {
            job.halign = egui::Align::Center;
        }
        job
    };
    let Some(te) = ed.text_edit.as_mut() else {
        return;
    };
    let mut changed = false;
    let mut ends = false;
    let ctx = ui.ctx().clone();
    // A callout centres its text vertically (from the top once it overflows).
    let text = ctx
        .fonts_mut(|f| f.layout_job(layout(&te.buffer, sr.width())))
        .size();
    let lead = (line_height - natural) / 2.0;
    // No larger than the label and its cursor: a press beside a flat badge is
    // for the canvas (`a_press_beside_a_flat_step_ends_its_number`).
    let sr = if step {
        let room = vec2(text.x + size / 2.0, text.y + 2.0 * lead.abs());
        ERect::from_center_size(sr.center(), room)
    } else {
        sr
    };
    let drop = if centered {
        ((sr.height() - text.y) / 2.0).max(0.0)
    } else {
        0.0
    };
    let top = (sr.min.y + drop + lead).min(sr.max.y - 1.0);
    let sr_text = ERect::from_min_max(pos2(sr.min.x, top), sr.max);
    let area = Id::new(("peekture-text-edit", id));
    ctx.set_transform_layer(egui::LayerId::new(Order::Foreground, area), to_screen);
    let text_id = area.with("text");
    let was = (te.buffer.clone(), egui::TextEdit::load_state(&ctx, text_id));
    egui::Area::new(area)
        .order(Order::Foreground)
        .fixed_pos(sr_text.min)
        // Drawn on the canvas only, and not pushed into the window: text
        // zoomed in reaches past it (`zoomed_in_text_is_typed_in_its_place`).
        .constrain_to(to_screen.inverse() * canvas)
        .constrain(false)
        .show(&ctx, |ui| {
            ui.visuals_mut().text_cursor.stroke.width /= grow;
            if step {
                // The badge may have the colour of the cursor.
                ui.visuals_mut().text_cursor.stroke.color = color;
            }
            ui.set_min_size(sr_text.size());
            let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, wrap: f32| {
                ui.ctx()
                    .fonts_mut(|f| f.layout_job(layout(buf.as_str(), wrap)))
            };
            let mut edit = egui::TextEdit::multiline(&mut te.buffer)
                .id(text_id)
                .layouter(&mut layouter)
                .desired_width(sr.width())
                .desired_rows(1)
                .margin(egui::Margin::ZERO)
                .frame(egui::Frame::NONE);
            if centered {
                edit = edit.horizontal_align(egui::Align::Center);
            }
            if step {
                edit = edit.return_key(None);
            }
            // Callouts keep their size: the editor scrolls inside the box instead
            // of growing over the resize handles.
            let out = if centered {
                ui.set_max_size(sr_text.size());
                egui::ScrollArea::vertical()
                    .max_height(sr_text.height())
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| ui.add(edit))
                    .inner
            } else {
                ui.add(edit)
            };
            changed = out.changed();
            ends = step && enter && out.has_focus();
            // The badge is frame enough for its number.
            if !step {
                dashed_rect(
                    ui.painter(),
                    sr.expand(3.0 / grow),
                    1.0 / grow,
                    Color32::from_rgb(0, 112, 224),
                    Color32::WHITE,
                );
            }
            if !te.focus_requested {
                out.request_focus();
                te.focus_requested = true;
                if std::mem::take(&mut te.select_all) {
                    let mut state = egui::text_edit::TextEditState::default();
                    let end = egui::text::CCursor::new(te.buffer.chars().count());
                    let all = egui::text::CCursorRange::two(egui::text::CCursor::default(), end);
                    state.cursor.set_char_range(Some(all));
                    state.store(ui.ctx(), out.id);
                }
            }
        });
    // Grow the box live while typing (the renderer hides the edited text).
    if step {
        // What is no label of the step cannot be typed: the cursor stays too.
        if changed && !number_typed(ed, id) {
            if let Some(te) = &mut ed.text_edit {
                te.buffer = was.0;
            }
            if let Some(state) = was.1 {
                state.store(&ctx, text_id);
            }
        }
        if ends {
            ed.commit_text_edit();
        }
    } else if changed {
        let buffer = te.buffer.clone();
        if let Some(obj) = ed.tab_mut().and_then(|t| t.doc.get_mut(id)) {
            if let Some(t) = obj.text_mut() {
                *t = buffer;
            }
            super::grow_text_box(obj);
        }
        ed.touch();
    }
}

/// The label of step `id` was typed in: the step has that number at once, its
/// old one while there is none. False when it is no label.
fn number_typed(ed: &mut Editor, id: u64) -> bool {
    let (Some(te), Some(t)) = (
        &mut ed.text_edit,
        ed.active.and_then(|i| ed.tabs.get_mut(i)),
    ) else {
        return false;
    };
    te.buffer.retain(|c| !c.is_whitespace());
    let (Some(before), Some(now)) = (te.before.get(id), t.doc.get_mut(id)) else {
        return false;
    };
    let typed = match &before.kind {
        ObjectKind::Step { number, .. } if te.buffer.is_empty() => Some(*number),
        _ => now.style.step_label.parse(&te.buffer),
    };
    let (Some(n), ObjectKind::Step { number, .. }) = (typed, &mut now.kind) else {
        return false;
    };
    *number = n;
    // "c" shows as the C it will be.
    if te.buffer.starts_with(|c: char| !c.is_ascii_digit()) {
        te.buffer = now.style.step_label.format(n);
    }
    ed.touch();
    true
}

/// The egui font family for the document font of `style`: the face the
/// renderer uses, loaded once. Until it is ready (fonts change between
/// frames) or when none matches, the UI font stands in.
fn document_font(ctx: &egui::Context, style: &peekture_doc::Style) -> egui::FontFamily {
    let key = format!(
        "doc:{}:{}:{}",
        style.font_family, style.bold as u8, style.italic as u8
    );
    let family = egui::FontFamily::Name(key.as_str().into());
    if ctx.fonts(|f| f.definitions().families.contains_key(&family)) {
        return family;
    }
    let tried = Id::new(("peekture-doc-font", &key));
    if !ctx.data(|d| d.get_temp::<bool>(tried).unwrap_or(false)) {
        ctx.data_mut(|d| d.insert_temp(tried, true));
        if let Some((data, index)) = peekture_render::font_data(style) {
            let mut data = egui::FontData::from_owned(data);
            data.index = index;
            ctx.add_font(egui::epaint::text::FontInsert::new(
                &key,
                data,
                vec![egui::epaint::text::InsertFontFamily {
                    family: family.clone(),
                    priority: egui::epaint::text::FontPriority::Highest,
                }],
            ));
        }
    }
    egui::FontFamily::Proportional
}

// ------------------------------------------------------------- context menu

/// The least way (points) between the corner and the largest radius for the
/// diamond to stay on the corner.
const LEAST_WAY: f32 = 40.0;

fn diamond_id(ui: &Ui) -> egui::Id {
    ui.id().with("corner-radius")
}

/// The yellow diamond on the image's top-right corner: drag it inward along
/// the top edge to round the image's corners (the document's corner radius),
/// up to half the shorter side, like the reference app's.
fn corner_handle(ui: &mut Ui, ed: &mut Editor, xf: Xf, canvas: ERect) {
    if let Some(t) = ed.tab_mut() {
        t.view.diamond_shown = false;
    }
    // The crop box has its own handle on that corner, and a border drag
    // shows the image as it will be.
    if ed.tool == Tool::Crop || matches!(ed.drag, Drag::Border(_)) {
        return;
    }
    let Some(doc) = ed.doc() else { return };
    // The image's own corner: effects add to the picture around it.
    let (scale, corner) = (xf.scale, xf.rect_to_screen(doc.bounds()).right_top());
    let max = doc.width().min(doc.height()) as f32 / 2.0;
    let radius = doc.corner_radius;
    // On the top edge where the rounding starts: the radius is its distance
    // from the corner. Unrounded, it rests 3 % of the shorter side in from
    // the corner (the reference app does the same) only so it is easy to grab.
    // Dragged back to 0 it stays on the corner, unless the image is so small
    // on screen that it could hardly be dragged from there, or something else
    // often starts there: a selection, the handle of an object.
    let rest = (max * 0.06).max(10.0 / scale).min(max);
    let stays = max * scale >= LEAST_WAY
        && ed.tab().is_some_and(|t| t.view.diamond_on_corner)
        && border::places(ed.tool)
        && handle_at(ed, corner, xf).is_none();
    if let Some(t) = ed.tab_mut() {
        t.view.diamond_shown = stays;
    }
    let shown = if radius > 0.0 || stays {
        radius.min(max)
    } else {
        rest
    };
    let mut at = corner - vec2(shown * scale, 0.0);
    // Outside the image the squares around it go first: the diamond covers one
    // (`the_diamond_leaves_the_square_beside_it`).
    let pointer = ui.ctx().pointer_latest_pos();
    let mut sense = Sense::click_and_drag();
    let mut cursor = CursorIcon::ResizeHorizontal;
    // While dragged it follows the pointer between the corner and the
    // largest radius, and stops at either end.
    let id = diamond_id(ui);
    if ui.ctx().is_being_dragged(id) {
        if let Some(p) = ui.ctx().pointer_interact_pos() {
            at.x = p.x.clamp(corner.x - max * scale, corner.x);
        }
    } else if handle_at(ed, at, xf).is_some() {
        // The selected object's handle is there, and goes first.
        return;
    } else if let Some(h) = pointer.and_then(|p| border::handle_at(ed, xf, canvas, p)) {
        sense = Sense::empty();
        cursor = resize_cursor(HandleId::Rect(h));
    }
    let hit = ERect::from_center_size(at, vec2(16.0, 16.0));
    let resp = ui
        // Neither a click nor a press without a move is a drag: it rounded
        // the image a little (`the_corner_diamond_goes_out_of_the_way`).
        .interact(hit, id, sense)
        .on_hover_cursor(cursor);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, "Corner radius"));
    if resp.drag_started() {
        // A new drag, whatever an earlier one left. A text box open keeps the
        // keys: Ctrl+Z went to its text, not to the corners
        // (`rounding_the_corners_ends_typing`).
        ed.commit_text_edit();
        ed.end_style_edit();
        if let Some(t) = ed.tab_mut() {
            t.view.diamond_from = Some((t.history.state(), t.view.diamond_on_corner));
        }
    }
    let wanted = ((corner.x - at.x) / scale).round();
    if resp.dragged() && resp.drag_delta() != Vec2::ZERO && room_for_first_object(ed) {
        // On every move: undo in the middle of the drag ends the edit, and
        // what followed had no step.
        ed.begin_style_edit();
        if let Some(t) = ed.tab_mut() {
            t.view.diamond_on_corner = wanted == 0.0;
            if t.doc.corner_radius != wanted {
                t.doc.corner_radius = wanted;
                t.previewed();
            }
        }
    }
    let r = ed.doc().map_or(0.0, |d| d.corner_radius);
    if resp.drag_stopped() {
        ed.end_style_edit();
        if let Some(t) = ed.tab_mut() {
            t.keep_diamond_place();
            let from = t.view.diamond_from.take();
            // Not where it goes back to its resting place by itself.
            let moved = t.view.diamond_on_corner && max * scale >= LEAST_WAY;
            if moved && from == Some((t.history.state(), false)) {
                t.view.diamond_put = Some(t.history.state());
            }
        }
    }
    if sense != Sense::empty() && (resp.hovered() || resp.dragged()) {
        resp.show_tooltip_text(if r > 0.0 || resp.dragged() {
            format!("Radius: {r}")
        } else {
            "Drag to round the corners".to_owned()
        });
    }
    let s = 5.0;
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            at + vec2(0.0, -s),
            at + vec2(s, 0.0),
            at + vec2(0.0, s),
            at + vec2(-s, 0.0),
        ],
        Color32::from_rgb(255, 214, 0),
        Stroke::new(1.0, Color32::from_gray(60)),
    ));
}

fn context_menu(resp: &egui::Response, ed: &mut Editor, xf: Xf) {
    // Right-click selects what is under the cursor (unless it is already part
    // of the selection, so a multi-selection survives).
    if resp.secondary_clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        ed.commit_text_edit();
        let p = xf.to_doc(pos);
        let whole = ed.everything_selected() && ed.doc().is_some_and(|d| d.bounds().contains(p));
        match ed.doc().and_then(|d| d.hit_test(p, 4.0 / xf.scale)) {
            _ if whole => {}
            Some(id) if !ed.is_selected(id) => ed.select_only(id),
            Some(_) => {}
            None => ed.clear_selection(),
        }
    }
    crate::dropdown::context_menu(resp, |ui| {
        ui.set_min_width(230.0);
        let sel = ed.selection();
        let n = sel.len();
        let whole = ed.everything_selected();
        let has_objects = ed.doc().is_some_and(|d| !d.objects.is_empty());
        let item = |ui: &mut Ui, text: &str, enabled: bool| {
            ui.add_enabled(enabled, crate::theme::menu_item(text))
                .clicked()
        };
        if let [id] = sel[..]
            && let Some(o) = ed.doc().and_then(|d| d.get(id))
            && super::can_be_typed_in(o)
        {
            let step = super::is_step(o);
            if ui
                .button(if step { "Edit Number" } else { "Edit Text" })
                .clicked()
            {
                ed.open_text_edit(id);
            }
        }
        // The clipboard is the app's: these are its commands.
        if n > 0 || whole {
            if item(ui, "Cut\tCtrl+X", true) {
                ed.chosen = Some("edit.cut");
            }
            if item(ui, "Copy\tCtrl+C", true) {
                ed.chosen = Some("edit.copy");
            }
        }
        if !whole && item(ui, "Copy All\tCtrl+Shift+C", true) {
            ed.chosen = Some("edit.copyAll");
        }
        if item(ui, "Paste\tCtrl+V", true) {
            ed.chosen = Some("edit.paste");
        }
        if (n > 0 || whole) && item(ui, "Delete\tDel", true) {
            ed.delete_selected();
        }
        ui.separator();
        if ui.button("Grab Text").clicked() {
            select_tool(ed, Tool::GrabText);
        }
        ui.separator();
        if item(ui, "Select All\tCtrl+A", true) {
            ed.select_all();
        }
        if (n > 0 || whole) && item(ui, "Deselect All\tCtrl+D", true) {
            ed.clear_selection();
        }
        if n > 0 {
            ui.separator();
            ui.menu_button("Arrange", |ui| {
                if ui.button("Bring to Front").clicked() {
                    ed.invoke_with("object.bringToFront", serde_json::Value::Null);
                }
                if ui.button("Send to Back").clicked() {
                    ed.invoke_with("object.sendToBack", serde_json::Value::Null);
                }
            });
            crate::roadmap::SMART_TOOLS.menu_item(ui, "Group", "Ctrl+Shift+G");
            crate::roadmap::SMART_TOOLS.menu_item(ui, "Ungroup", "Ctrl+Shift+U");
            ui.separator();
            if item(ui, "Flatten\tCtrl+T", true) {
                ed.chosen = Some("image.flatten");
            }
        } else {
            ui.separator();
        }
        if item(ui, "Flatten All\tCtrl+Shift+T", has_objects) {
            ed.chosen = Some("image.flattenAll");
        }
        ui.separator();
        crate::roadmap::SMART_TOOLS.menu_item(ui, "Canvas Snapping", "Ctrl+;");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outline_of_the_whole_image_is_in_view() {
        let rect = |x0, y0, x1, y1| ERect::from_min_max(pos2(x0, y0), pos2(x1, y1));
        let canvas = rect(10.0, 20.0, 110.0, 120.0);
        let line = |image| outline_in_view(image, canvas, 2.0);
        // All in view: around it. Larger than the canvas, or as large: along
        // the canvas's edges. Partly: each side on its own.
        let inner = rect(30.0, 40.0, 90.0, 100.0);
        assert_eq!(line(inner), Some(rect(28.0, 38.0, 92.0, 102.0)));
        assert_eq!(line(rect(-500.0, -500.0, 900.0, 900.0)), Some(canvas));
        assert_eq!(line(canvas), Some(canvas));
        let partly = rect(50.0, -30.0, 300.0, 80.0);
        assert_eq!(line(partly), Some(rect(48.0, 20.0, 110.0, 82.0)));
        assert_eq!(line(rect(200.0, 40.0, 300.0, 80.0)), None);
    }

    /// On a canvas narrower than Crop and Cancel side by side (184 points),
    /// the buttons start at its left edge, in order and apart; the placement
    /// used to panic there.
    #[test]
    fn a_box_narrower_than_its_outline_keeps_a_side() {
        let at = |x: f32| without_outline(Pt::new(x, 200.0), Pt::new(100.0, 100.0), 10.0).x;
        assert_eq!(
            [150.0, 110.0, 103.0, 101.0, 90.0, 60.0].map(at),
            [140.0, 103.0, 103.0, 101.0, 97.0, 70.0]
        );
    }

    /// Around a huge box (text zoomed in far) the dashes off the screen are not
    /// made: they took all memory.
    #[test]
    fn a_huge_dashed_box_has_only_the_dashes_on_screen() {
        let ctx = egui::Context::default();
        let layer = egui::LayerId::background();
        let screen = ERect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let painter = egui::Painter::new(ctx.clone(), layer, screen);
        let huge = ERect::from_min_max(pos2(-1e6, -1e6), pos2(400.0, 300.0));
        dashed_rect(&painter, huge, 1.0, Color32::WHITE, Color32::BLACK);
        let shapes = ctx.graphics(|g| g.get(layer).map_or(0, |l| l.all_entries().len()));
        // Its right and bottom edges cross the screen: a dash every 9 points.
        assert!((70..100).contains(&shapes), "{shapes}");
    }

    /// Those of a step turned by 45° ran past its corners, or were missing.
    #[test]
    fn a_turned_box_has_dashes_along_its_sides() {
        let ctx = egui::Context::default();
        let layer = egui::LayerId::background();
        let screen = ERect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let painter = egui::Painter::new(ctx.clone(), layer, screen);
        let corners = [
            (700.0, 200.0),
            (790.0, 290.0),
            (700.0, 380.0),
            (610.0, 290.0),
        ];
        let [a, b, c, d] = corners.map(|(x, y)| pos2(x, y));
        dashed_line(
            &painter,
            &[a, b, c, d, a],
            1.0,
            Color32::WHITE,
            Color32::BLACK,
        );
        let dashes: Vec<[Pos2; 2]> = ctx.graphics(|g| {
            let all = g.get(layer).unwrap().all_entries();
            all.filter_map(|s| match s.shape {
                Shape::LineSegment { points, .. } => Some(points),
                _ => None,
            })
            .collect()
        });
        // 127 points a side, a dash every 9.
        assert!((56..=60).contains(&dashes.len()), "{}", dashes.len());
        let box_ = ERect::from_min_max(pos2(609.0, 199.0), pos2(791.0, 381.0));
        assert!(dashes.iter().flatten().all(|p| box_.contains(*p)));
    }

    #[test]
    fn the_crop_buttons_fit_a_tiny_canvas() {
        let mut ed = Editor::default();
        ed.open(
            peekture_doc::Document::new(image::RgbaImage::new(40, 30)),
            None,
        );
        ed.tool = Tool::Crop;
        let xf = Xf {
            img_min: pos2(10.0, 10.0),
            scale: 1.0,
            origin: Pt::new(0.0, 0.0),
        };
        let sizes = [(184.0, 200.0), (183.0, 49.0), (120.0, 35.0), (60.0, 20.0)];
        for (width, height) in sizes {
            let canvas = ERect::from_min_size(pos2(5.0, 0.0), vec2(width, height));
            let rects = crop_button_rects(&ed, xf, canvas);
            let [crop, cancel] = rects[..] else {
                panic!("two buttons at {width}: {rects:?}");
            };
            assert!(canvas.contains_rect(crop), "{width}: {crop:?}");
            assert!(canvas.contains_rect(cancel), "{width}: {cancel:?}");
            assert!(cancel.left() > crop.right(), "{width}: {crop:?} {cancel:?}");
        }
        // No canvas at all: nothing to show, and no panic.
        let none = ERect::from_min_size(pos2(5.0, 0.0), Vec2::ZERO);
        crop_button_rects(&ed, xf, none);
    }

    #[test]
    fn transparency_checks_grow_as_the_zoom_shrinks() {
        assert_eq!(checker_size(8.0), 1.0);
        assert_eq!(checker_size(16.0), 1.0);
        assert_eq!(checker_size(1.0), 8.0);
        assert_eq!(checker_size(0.25), 32.0);
        assert_eq!(checker_size(0.0), 1.0);
        assert_eq!(checker_size(f32::NAN), 1.0);
    }

    /// A part of the picture changed and sent to the tiles (halved again at
    /// a reduced level) leaves them as cutting the new picture would: odd
    /// sizes, parts on tile and block edges, the image's last pixels.
    #[test]
    fn patched_tiles_are_the_tiles_cut_anew() {
        let (w, h, side) = (301, 203, 64);
        let picture = |k: u32| -> Vec<u8> {
            (0..w * h)
                .flat_map(|i| {
                    let (x, y) = ((i % w) as u32, (i / w) as u32);
                    [(x * 7 + k) as u8, (y * 5) as u8, ((x ^ y) + k) as u8, 255]
                })
                .collect()
        };
        let levels = |data: &[u8], level: u32| {
            let (mut d, mut lw, mut lh) = (data.to_vec(), w, h);
            for _ in 0..level {
                (d, lw, lh) = halve(&d, lw, lh);
            }
            (d, lw, lh)
        };
        let cut = |(d, lw, lh): &(Vec<u8>, usize, usize)| {
            let mut tiles = std::collections::BTreeMap::new();
            for r in 0..lh.div_ceil(side) {
                for c in 0..lw.div_ceil(side) {
                    let (x0, y0) = (c * side, r * side);
                    let rect = [x0, y0, (x0 + side).min(*lw), (y0 + side).min(*lh)];
                    tiles.insert((c, r), cut_tile(d, *lw, *lh, rect).0);
                }
            }
            tiles
        };
        let old = picture(0);
        for level in 0..4 {
            for [x0, y0, x1, y1] in [
                [10, 20, 30, 40],
                [63, 63, 65, 65],
                [64, 0, 128, 1],
                [290, 190, 301, 203],
                [0, 0, 301, 203],
                [5, 100, 6, 101],
            ] {
                // `old` with the part [x0, y0, x1, y1] of the next picture.
                let new_full = picture(9);
                let mut now = old.clone();
                for y in y0..y1 {
                    let at = (y * w + x0) * 4..(y * w + x1) * 4;
                    now[at.clone()].copy_from_slice(&new_full[at]);
                }
                let mut level_image = levels(&old, level);
                let region = if level == 0 {
                    [x0, y0, x1, y1]
                } else {
                    patch_level(&now, w, h, level, &mut level_image, [x0, y0, x1, y1]).unwrap()
                };
                let want = levels(&now, level);
                assert!(level_image == want || level == 0, "level {level}");
                let src = if level == 0 { &now } else { &level_image.0 };
                let (lw, lh) = (want.1, want.2);
                let mut tiles = cut(&levels(&old, level));
                for (&key, tile) in &mut tiles {
                    if let Some(([px, py], part)) = tile_patch(src, lw, lh, side, key, region) {
                        for (y, row) in part.pixels.chunks_exact(part.size[0]).enumerate() {
                            let at = (py + y) * tile.size[0] + px;
                            tile.pixels[at..at + row.len()].copy_from_slice(row);
                        }
                    }
                }
                assert!(tiles == cut(&want), "level {level}: {:?}", [x0, y0, x1, y1]);
            }
        }
    }

    #[test]
    fn mip_level_keeps_the_shown_size_at_half_to_full() {
        assert_eq!(mip_level(1.0), 0);
        assert_eq!(mip_level(3.0), 0);
        assert_eq!(mip_level(0.6), 0);
        assert_eq!(mip_level(0.5), 1);
        assert_eq!(mip_level(0.3), 1);
        assert_eq!(mip_level(0.2), 2);
        assert_eq!(mip_level(0.05), 4);
        for z in [0.9f32, 0.45, 0.2, 0.11, 0.05] {
            let shown = z * (1u32 << mip_level(z)) as f32;
            assert!((0.5..=1.0).contains(&shown), "{z}: {shown}");
        }
    }

    #[test]
    fn halving_averages_2x2_blocks_and_keeps_odd_edges() {
        // 3x1: [0, 200, 100] -> [100, 100]
        let px = |v: u8| [v, v, v, 255];
        let data: Vec<u8> = [0u8, 200, 100].iter().flat_map(|&v| px(v)).collect();
        let (out, w, h) = halve(&data, 3, 1);
        assert_eq!((w, h), (2, 1));
        assert_eq!(&out[..4], &[100, 100, 100, 255]);
        assert_eq!(&out[4..], &[100, 100, 100, 255]);
    }

    /// A tile is its part of the image with a one-pixel apron of its
    /// neighbours (none at the image edge), and its UV picks the tile itself.
    #[test]
    fn a_tile_is_cut_with_an_apron_of_its_neighbours() {
        let (w, h) = (5usize, 4usize);
        let src: Vec<u8> = (0..h)
            .flat_map(|y| (0..w).flat_map(move |x| [x as u8 * 10, y as u8 * 10, 0, 255]))
            .collect();
        let at = |img: &egui::ColorImage, x: usize, y: usize| img.pixels[y * img.size[0] + x];
        let (inner, uv) = cut_tile(&src, w, h, [2, 1, 4, 3]);
        assert_eq!(inner.size, [4, 4]);
        assert_eq!(
            at(&inner, 0, 0),
            Color32::from_rgba_premultiplied(10, 0, 0, 255)
        );
        assert_eq!(
            at(&inner, 3, 3),
            Color32::from_rgba_premultiplied(40, 30, 0, 255)
        );
        assert_eq!(uv, ERect::from_min_max(pos2(0.25, 0.25), pos2(0.75, 0.75)));
        let (corner, uv) = cut_tile(&src, w, h, [0, 0, 2, 2]);
        assert_eq!(corner.size, [3, 3]);
        assert_eq!(
            at(&corner, 0, 0),
            Color32::from_rgba_premultiplied(0, 0, 0, 255)
        );
        assert!(
            (uv.max - pos2(2.0 / 3.0, 2.0 / 3.0)).length() < 1e-6,
            "{uv:?}"
        );
        assert_eq!(uv.min, pos2(0.0, 0.0));
    }

    /// A capture of 800×600 that sits 2 px inside an enlarged canvas.
    const AREA: Rect = Rect::new(Pt::new(2.0, 2.0), Pt::new(802.0, 602.0));

    #[test]
    fn points_stick_to_the_image_border_only_when_close() {
        // Within 5 px of an edge: onto the edge, from inside and from outside.
        assert_eq!(
            snap_to_border(Pt::new(5.6, 598.2), AREA, 5.0),
            Pt::new(2.0, 602.0)
        );
        assert_eq!(
            snap_to_border(Pt::new(-2.0, 606.9), AREA, 5.0),
            Pt::new(2.0, 602.0)
        );
        // The canvas edge 2 px further out is not a target.
        assert_eq!(snap_to_border(Pt::new(0.2, 300.0), AREA, 5.0).x, 2.0);
        // Further out the point is free (on whole pixels), also beyond the image.
        assert_eq!(
            snap_to_border(Pt::new(-30.4, 640.6), AREA, 5.0),
            Pt::new(-30.0, 641.0)
        );
        assert_eq!(
            snap_to_border(Pt::new(400.4, 300.5), AREA, 5.0),
            Pt::new(400.0, 301.0)
        );
        // Alt: no border snapping, still whole pixels.
        assert_eq!(
            snap_to_border(Pt::new(5.6, 598.2), AREA, 0.0),
            Pt::new(6.0, 598.0)
        );
    }

    /// A box a few pixels high, near an edge past its other side or on it:
    /// it used to turn over or shrink to nothing.
    #[test]
    fn a_thin_box_does_not_snap_onto_itself() {
        let y = |v: f32, fixed: f32, edge: f32| {
            let other = Rect::new(Pt::new(300.0, edge), Pt::new(400.0, edge + 90.0));
            let (p, fixed) = (Pt::new(200.0, v), Pt::new(100.0, fixed));
            snap_corner(p, fixed, AREA, &[other], 5.0).y
        };
        assert_eq!(y(108.0, 100.0, 105.0), 105.0);
        assert_eq!(y(103.0, 100.0, 98.0), 103.0, "past the other side");
        assert_eq!(y(105.0, 100.0, 101.0), 105.0, "on the other side");
        // The same at the image's border, at 2.
        assert_eq!(y(6.0, 12.0, 300.0), 2.0);
        assert_eq!(y(6.0, 2.0, 300.0), 6.0);
    }

    /// The image border wins over an object.
    #[test]
    fn a_corner_lands_on_an_edge_or_else_the_border() {
        let other = Rect::from_xywh(300.0, 100.0, 50.0, 504.0);
        let at = |p| snap_corner(p, Pt::new(200.0, 300.0), AREA, &[other], 5.0);
        assert_eq!(at(Pt::new(295.0, 101.0)), Pt::new(300.0, 100.0));
        assert_eq!(at(Pt::new(250.0, 601.0)).y, 602.0);
    }

    #[test]
    fn a_moved_shape_sticks_to_the_nearest_edge() {
        let r = Rect::from_xywh(5.0, 100.0, 200.0, 498.0);
        // Left edge 3 px inside, bottom edge 4 px short of the image border.
        assert_eq!(
            snap_rect_offset(r, Some(AREA), &[], 5.0),
            Pt::new(-3.0, 4.0)
        );
        // Not close to anything.
        let free = Rect::from_xywh(50.0, 50.0, 100.0, 100.0);
        assert_eq!(snap_rect_offset(free, Some(AREA), &[], 5.0), Pt::ZERO);
        // Well past the border: left alone, so shapes can extend beyond it.
        let beyond = Rect::from_xywh(700.0, 50.0, 200.0, 100.0);
        assert_eq!(snap_rect_offset(beyond, Some(AREA), &[], 5.0), Pt::ZERO);
    }

    #[test]
    fn a_cut_does_not_snap_but_stays_on_the_canvas() {
        let mut d = peekture_doc::Document::new(image::RgbaImage::new(804, 604));
        d.original = Some(AREA);
        // Beyond the canvas: held on its edge.
        assert_eq!(snap_cut(Pt::new(-50.0, 900.0), &d), Pt::new(0.0, 604.0));
        // Close to the capture's edge: not pulled onto it.
        assert_eq!(snap_cut(Pt::new(4.3, 598.8), &d), Pt::new(4.0, 599.0));
        // In the middle: whole pixels.
        assert_eq!(snap_cut(Pt::new(400.4, 300.6), &d), Pt::new(400.0, 301.0));
    }
}
