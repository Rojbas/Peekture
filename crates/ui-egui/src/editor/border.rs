//! The border: squares around the image that make the canvas larger, or cut
//! it smaller, by dragging. What is added has the canvas colour (Effects ▸
//! canvas colour, transparent unless set). On release it is one Canvas Size.

use super::canvas::{VIEW_MARGIN, Xf, checks};
use super::{Drag, Editor};
use crate::theme::Palette;
use egui::{Color32, Pos2, Rect as ERect, Stroke, StrokeKind, Vec2, pos2, vec2};
use peekture_doc::{Handle, MAX_PIXELS, MAX_SIDE};
use peekture_engine::Tool;

/// Half a square's side. The squares lie against the image from outside.
const HALF: f32 = 4.0;
/// How far from a square's middle a press still takes it, outside the image:
/// inside, the tool draws up to the edge
/// (`a_drawing_starts_on_the_edge_of_the_image`).
const REACH: f32 = 7.0;
/// Smaller on screen than this, the image shows no squares: they would touch.
const LEAST: f32 = 12.0;
/// The pointer moves this far before a press becomes a drag.
const START: f32 = 3.0;
/// How near the edge of the canvas a side follows the pointer; past that it
/// runs on by itself. Nearer than the room around a fitted image, so that a
/// small drag adds a little and not hundreds of pixels
/// (`a_small_border_drag_on_a_fitted_image_adds_a_little`).
const EDGE: f32 = 14.0;
/// How fast it runs on: this times the way past the edge, per second, and the
/// longest way that counts.
const RUN_ON: f32 = 20.0;
const RUN_ON_MOST: f32 = 15.0;

/// A border drag, with its own view: the image moves and shrinks to keep the
/// side being dragged in sight.
#[derive(Clone)]
pub struct Border {
    handle: Handle,
    pressed: Pos2,
    moved: bool,
    /// Ctrl: the opposite side moves the same way.
    both: bool,
    /// From the side to the pointer.
    grab: Vec2,
    /// Where the pointer wanted the side in the last frame.
    last: Pos2,
    /// How far a locked corner went in past the smallest size, as a part of
    /// the image: the way back out uses it up first
    /// (`a_locked_corner_comes_back_from_the_smallest_size`).
    past: f32,
    /// The image's size when the drag began.
    size: Vec2,
    /// Added to the left, top, right and bottom (less than 0: cut off).
    add: [f32; 4],
    /// Where the image's top left corner is on screen, and points per pixel.
    min: Pos2,
    scale: f32,
    /// What effects add around the image, in pixels: left, top, right, bottom.
    around: [f32; 4],
    /// All of it was in view, effects included: it stays so.
    whole: bool,
    /// As far as a side goes before it runs on.
    limit: ERect,
}

/// -1, 0 or 1 per axis: the sides `h` moves.
fn sides(h: Handle) -> (i8, i8) {
    match h {
        Handle::TopLeft => (-1, -1),
        Handle::Top => (0, -1),
        Handle::TopRight => (1, -1),
        Handle::Right => (1, 0),
        Handle::BottomRight => (1, 1),
        Handle::Bottom => (0, 1),
        Handle::BottomLeft => (-1, 1),
        Handle::Left => (-1, 0),
    }
}

/// One axis of [`Border::follow`]: the new addition at the side that moves.
/// `at` is where the pointer wants the side, `limit` the furthest it is shown.
fn wanted(at: f32, limit: f32, outward: f32, share: f32) -> f32 {
    let past = (at - limit) * outward;
    if past > 0.0 {
        limit + past.min(RUN_ON_MOST) * share * outward
    } else {
        at
    }
}

impl Border {
    /// The image with what the drag adds, on screen.
    pub fn target(&self) -> ERect {
        let [l, t, r, b] = self.add;
        ERect::from_min_max(
            self.min - vec2(l, t) * self.scale,
            self.min + (self.size + vec2(r, b)) * self.scale,
        )
    }

    /// [`Self::limit`] for the image without its effects.
    fn inner_limit(&self) -> ERect {
        let [l, t, r, b] = self.around.map(|v| v * self.scale);
        ERect::from_min_max(self.limit.min + vec2(l, t), self.limit.max - vec2(r, b))
    }

    /// As with an object: Shift keeps the proportions at a corner, and with
    /// Ctrl the opposite side does the same.
    fn follow(&mut self, pointer: Pos2, seconds: f32, mods: egui::Modifiers) {
        self.moved |= pointer.distance(self.pressed) >= START;
        if !self.moved {
            return;
        }
        let (x, y) = sides(self.handle);
        self.both = mods.command;
        let locked = mods.shift && x != 0 && y != 0;
        let at = pointer - self.grab;
        let share = (seconds * RUN_ON).clamp(0.0, 1.0);
        let limit = self.inner_limit();
        let (w, h) = (self.size.x, self.size.y);
        // What the pointer adds at the side that moves.
        let added = |at: f32, (lo, hi): (f32, f32), side: i8, min: f32, size: f32| {
            let limit = if side < 0 { lo } else { hi };
            let to = (wanted(at, limit, f32::from(side), share) - min) / self.scale;
            match side {
                1 => to - size,
                -1 => -to,
                _ => 0.0,
            }
        };
        // Never past what Canvas Size allows, and never less than a pixel.
        let times = if self.both { 2.0 } else { 1.0 };
        let (side, pixels) = (MAX_SIDE as f32, MAX_PIXELS as f32);
        let last = std::mem::replace(&mut self.last, at);
        let (mut dx, mut dy);
        if locked {
            // By the way of the pointer since the last frame, not by where it
            // is: the other side can leave the view with the pointer still in
            // it, the view zooms out, and under the pointer would be more
            // image on every frame (`a_locked_corner_waits_with_the_pointer`).
            let way = |at: f32, last: f32, (lo, hi): (f32, f32), side: i8, add: [f32; 2]| {
                let outward = f32::from(side);
                let (limit, add) = if side < 0 { (lo, add[0]) } else { (hi, add[1]) };
                let within = |v: f32| ((v - limit) * outward).min(0.0);
                let past = ((at - limit) * outward).clamp(0.0, RUN_ON_MOST);
                add + (within(at) - within(last) + past * share) / self.scale
            };
            let [l, t, r, b] = self.add;
            dx = way(at.x, last.x, (limit.left(), limit.right()), x, [l, r]);
            dy = way(at.y, last.y, (limit.top(), limit.bottom()), y, [t, b]);
            let least = (1.0 / w).max(1.0 / h);
            let most = (side / w).min(side / h).min((pixels / (w * h)).sqrt());
            // The point of the diagonal nearest to the pointer.
            let by = (dx * w + dy * h) / (w * w + h * h);
            let to = 1.0 + times * (by + self.past);
            self.past = (to - least).min(0.0) / times;
            let by = (to.clamp(least, most.max(least)) - 1.0) / times;
            (dx, dy) = (by * w, by * h);
        } else {
            self.past = 0.0;
            dx = added(at.x, (limit.left(), limit.right()), x, self.min.x, w);
            dy = added(at.y, (limit.top(), limit.bottom()), y, self.min.y, h);
            let keep = |v: f32, size: f32, other: f32| {
                let most = side.min((pixels / other.max(1.0)).floor());
                let least = (1.0 - size) / times;
                v.clamp(least, ((most - size) / times).max(least))
            };
            let [_, t, _, b] = self.add;
            if x != 0 {
                dx = keep(dx, w, h + t + b);
            }
            if y != 0 {
                dy = keep(dy, h, w + times * dx);
            }
        }
        // To the side that moves, or to it and the opposite one.
        let split = |side: i8, d: f32| match side {
            0 => (0.0, 0.0),
            _ if self.both => (d, d),
            1 => (0.0, d),
            _ => (d, 0.0),
        };
        let ((l, r), (t, b)) = (split(x, dx), split(y, dy));
        self.add = [l, t, r, b];
        self.show(x, y);
    }

    /// Move the view, and zoom out where all of the image was in view, so
    /// that the side being dragged stays in sight. It never zooms back in
    /// during the drag: the side would run from the pointer.
    fn show(&mut self, x: i8, y: i8) {
        let was = self.target();
        if self.whole {
            let [l, t, r, b] = self.around.map(|v| v * self.scale);
            let around = was.size() + vec2(l + r, t + b);
            let zoom = (self.limit.width() / around.x)
                .min(self.limit.height() / around.y)
                .min(1.0);
            if zoom < 1.0 {
                // About the side that stays.
                let still = |side: i8, min: f32, max: f32| match side {
                    1 if !self.both => min,
                    -1 if !self.both => max,
                    _ => (min + max) / 2.0,
                };
                let c = pos2(
                    still(x, was.left(), was.right()),
                    still(y, was.top(), was.bottom()),
                );
                self.min = c + (self.min - c) * zoom;
                self.scale *= zoom;
            }
        }
        let now = self.target();
        // How far to move so that `lo..hi` lies within the limit; of an image
        // larger than the view, only the side that moves.
        let shift = |side: i8, lo: f32, hi: f32, from: f32, to: f32| {
            if hi > to && (self.whole || side == 1) {
                to - hi
            } else if lo < from && (self.whole || side == -1) {
                from - lo
            } else {
                0.0
            }
        };
        let limit = self.inner_limit();
        self.min += vec2(
            shift(x, now.left(), now.right(), limit.left(), limit.right()),
            shift(y, now.top(), now.bottom(), limit.top(), limit.bottom()),
        );
    }

    /// Whole pixels to add: left, top, right, bottom.
    fn pixels(&self) -> [i32; 4] {
        let [mut l, mut t, mut r, mut b] = self.add.map(|v| v.round() as i32);
        let sum = |side: f32, a: i32, b: i32| side as i64 + i64::from(a) + i64::from(b);
        // Rounded up, a corner can be a row or column over the megapixels
        // allowed.
        let over = |side: i64, other: i64| {
            let most = (MAX_PIXELS as i64 / other.max(1)).min(i64::from(MAX_SIDE));
            (side - most).clamp(0, (side - 1).max(0)) as i32
        };
        let (w, h) = (self.size.x, self.size.y);
        let (x, y) = sides(self.handle);
        if self.both {
            // The same on both sides, so by two pixels.
            let even = |a: i32, size: f32, other: i64| {
                let a = a - (over(sum(size, a, a), other) + 1) / 2;
                if sum(size, a, a) < 1 { a + 1 } else { a }
            };
            if x != 0 {
                r = even(r, w, sum(h, t, b));
            }
            if y != 0 {
                b = even(b, h, sum(w, r, r));
            }
            return [r, b, r, b];
        }
        match (x, y) {
            (_, 1) => b -= over(sum(h, t, b), sum(w, l, r)),
            (_, -1) => t -= over(sum(h, t, b), sum(w, l, r)),
            (1, _) => r -= over(sum(w, l, r), sum(h, t, b)),
            _ => l -= over(sum(w, l, r), sum(h, t, b)),
        }
        [l, t, r, b]
    }

    /// The view for this frame: where the rendered image, whose document
    /// starts at `origin` in it, is drawn, and points per pixel.
    pub fn view(&self, origin: Vec2) -> (Pos2, f32) {
        (self.min - origin * self.scale, self.scale)
    }
}

/// Whether the squares are shown: with the Move tool and those that place an
/// object, not with those that change the image. Not with Selection: a
/// selection is often started just outside a corner, and the square there cut
/// the image instead (`a_selection_starts_just_outside_a_corner`).
fn shown(ed: &Editor) -> bool {
    places(ed.tool) && !ed.everything_selected() && ed.text_edit.is_none()
}

/// Whether `tool` moves or places objects, and leaves the image as it is.
pub fn places(tool: Tool) -> bool {
    match tool {
        Tool::Move
        | Tool::Arrow
        | Tool::Text
        | Tool::Callout
        | Tool::Shape
        | Tool::Stamp
        | Tool::Blur
        | Tool::Step
        | Tool::Magnify
        | Tool::Spotlight
        | Tool::Pen
        | Tool::Highlight
        | Tool::Line => true,
        Tool::Selection
        | Tool::Fill
        | Tool::Crop
        | Tool::CutOut
        | Tool::Eraser
        | Tool::MagicWand
        | Tool::GrabText
        | Tool::Simplify
        | Tool::SmartMove => false,
    }
}

/// The squares around `image` in `canvas` (both on screen). Zoomed in, those
/// in the middle of a side are in the middle of what shows of it.
fn squares(image: ERect, canvas: ERect) -> Vec<(Handle, Pos2)> {
    if image.width() < LEAST || image.height() < LEAST || !image.intersects(canvas) {
        return Vec::new();
    }
    let f = image.expand(HALF);
    let c = image.intersect(canvas).center();
    [
        (Handle::TopLeft, f.left_top()),
        (Handle::Top, pos2(c.x, f.top())),
        (Handle::TopRight, f.right_top()),
        (Handle::Right, pos2(f.right(), c.y)),
        (Handle::BottomRight, f.right_bottom()),
        (Handle::Bottom, pos2(c.x, f.bottom())),
        (Handle::BottomLeft, f.left_bottom()),
        (Handle::Left, pos2(f.left(), c.y)),
    ]
    .into_iter()
    .filter(|(_, at)| canvas.contains(*at))
    .collect()
}

/// The square under the pointer. The handles of the selected object go first,
/// unless the square is nearer: a pasted picture as large as the image has one
/// beside every square (`a_square_beside_an_object_handle_is_taken`).
pub fn handle_at(ed: &Editor, xf: Xf, canvas: ERect, pos: Pos2) -> Option<Handle> {
    if !shown(ed) || !matches!(ed.drag, Drag::None) {
        return None;
    }
    let image = xf.rect_to_screen(ed.doc()?.bounds());
    if image.contains(pos) {
        return None;
    }
    squares(image, canvas)
        .into_iter()
        .filter(|(_, at)| (*at - pos).abs().max_elem() <= REACH)
        .map(|(h, at)| (at.distance(pos), h))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .filter(|(d, _)| {
            super::canvas::near_handle(ed, pos, xf).is_none_or(|(near, ..)| d + 1.0 < near)
        })
        .map(|(_, h)| h)
}

/// Start a drag when the press is on a square; false when it is not.
pub fn press(ed: &mut Editor, xf: Xf, canvas: ERect, pos: Pos2) -> bool {
    let Some(handle) = handle_at(ed, xf, canvas, pos) else {
        return false;
    };
    let Some(d) = ed.doc() else { return false };
    let image = xf.rect_to_screen(d.bounds());
    let size = vec2(d.width() as f32, d.height() as f32);
    let least = canvas.size().min_elem() / 4.0;
    let view = canvas.shrink(EDGE.min(least));
    let [full_w, full_h] = ed.cache.size;
    let origin = ed.cache.origin;
    let around = [
        origin.x,
        origin.y,
        full_w as f32 - origin.x - size.x,
        full_h as f32 - origin.y - size.y,
    ]
    .map(|v| v.max(0.0));
    let [l, t, r, b] = around.map(|v| v * xf.scale);
    let full = ERect::from_min_max(image.min - vec2(l, t), image.max + vec2(r, b));
    let (x, y) = sides(handle);
    let side = |s: i8, lo: f32, hi: f32| if s < 0 { lo } else { hi };
    let edge = pos2(
        side(x, image.left(), image.right()),
        side(y, image.top(), image.bottom()),
    );
    let far = pos2(
        side(x, full.left(), full.right()),
        side(y, full.top(), full.bottom()),
    );
    ed.drag = Drag::Border(Border {
        handle,
        pressed: pos,
        moved: false,
        both: false,
        grab: pos - edge,
        last: edge,
        past: 0.0,
        size,
        add: [0.0; 4],
        min: image.min,
        scale: xf.scale,
        around,
        whole: canvas
            .shrink(VIEW_MARGIN.min(least) - 1.0)
            .contains_rect(full),
        // A side that is further out already does not run on by itself.
        limit: view.union(ERect::from_min_max(far, far)),
    });
    true
}

/// The pointer moved, or is held past the view: the side runs on.
pub fn drag(b: &mut Border, ctx: &egui::Context, pos: Pos2) {
    let (seconds, mods) = ctx.input(|i| (i.stable_dt.min(0.1), i.modifiers));
    b.follow(pos, seconds, mods);
    if !b.inner_limit().contains(pos - b.grab) {
        ctx.request_repaint();
    }
}

/// Let go: one Canvas Size, shown where it was drawn.
pub fn release(ed: &mut Editor, b: &Border, canvas: ERect) {
    let [left, top, right, bottom] = b.pixels();
    if !b.moved || [left, top, right, bottom] == [0; 4] {
        return;
    }
    let [w, h] = ed.cache.size;
    let origin = vec2(ed.cache.origin.x, ed.cache.origin.y);
    let ppp = ed.ppp.max(0.1);
    let b = &Border {
        add: [left, top, right, bottom].map(|v| v as f32),
        ..b.clone()
    };
    let sides = serde_json::json!({
        "left": left, "top": top, "right": right, "bottom": bottom,
    });
    ed.run_asking("image.canvasSize", &sides);
    // The effects around the image are drawn too, and count for the middle.
    let off = vec2(w as f32, h as f32) / 2.0 - origin - b.size / 2.0;
    if let Some(t) = ed.tab_mut()
        // Not when it was refused, or stopped to ask first.
        && t.view.fit_pending
    {
        t.view.fit_pending = false;
        t.view.zoom = b.scale * ppp;
        t.view.pan = b.target().center() + off * b.scale - canvas.center();
    }
}

/// Under the frame: what a drag adds, in the canvas colour, and what it cuts
/// off, faded.
pub fn paint(p: &egui::Painter, ed: &Editor, xf: Xf, canvas: ERect, pal: &Palette) {
    let Some(d) = ed.doc() else { return };
    let image = xf.rect_to_screen(d.bounds());
    let frame = match &ed.drag {
        Drag::Border(b) => {
            let new = b.target();
            let c = d.canvas_color;
            let fill = Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a);
            for part in outside(new, image) {
                checks(p, new, part.intersect(canvas), xf.scale);
                p.rect_filled(part, 0, fill);
            }
            for part in outside(image, new) {
                p.rect_filled(part, 0, pal.canvas_bg.gamma_multiply(0.8));
            }
            p.rect_stroke(new, 0, Stroke::new(1.0, pal.accent), StrokeKind::Outside);
            new
        }
        _ if shown(ed) => image,
        _ => return,
    };
    for (_, at) in squares(frame, canvas) {
        let r = ERect::from_center_size(at, Vec2::splat(2.0 * HALF));
        p.rect_filled(r, 1, Color32::WHITE);
        p.rect_stroke(
            r,
            1,
            Stroke::new(1.0, Color32::from_gray(60)),
            StrokeKind::Inside,
        );
    }
    if let Drag::Border(b) = &ed.drag {
        let [l, t, r, bottom] = b.pixels();
        let (w, h) = (
            i64::from(d.width()) + i64::from(l) + i64::from(r),
            i64::from(d.height()) + i64::from(t) + i64::from(bottom),
        );
        let at = frame.intersect(canvas).center();
        super::canvas::pill(p, at, &format!("{w} × {h}"));
    }
}

/// The parts of `a` outside `b`, at most four.
fn outside(a: ERect, b: ERect) -> Vec<ERect> {
    let y = (a.top().max(b.top()), a.bottom().min(b.bottom()));
    [
        ERect::from_min_max(a.min, pos2(a.right(), b.top().min(a.bottom()))),
        ERect::from_min_max(pos2(a.left(), b.bottom().max(a.top())), a.max),
        ERect::from_min_max(pos2(a.left(), y.0), pos2(b.left().min(a.right()), y.1)),
        ERect::from_min_max(pos2(b.right().max(a.left()), y.0), pos2(a.right(), y.1)),
    ]
    .into_iter()
    .filter(ERect::is_positive)
    .collect()
}
