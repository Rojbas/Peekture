use crate::callout::{
    CalloutTail, callout_bounds, callout_fold, callout_hit, callout_tip, facing, fold_at,
};
use crate::style::{ArrowCap, ShapeKind, Style};
use image::RgbaImage;
use peekture_geom::{Handle, Pt, Rect, bounds_of, distance_to_polyline, distance_to_segment};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Object {
    pub id: u64,
    pub kind: ObjectKind,
    pub style: Style,
    /// Cut off at the edge of the image by a crop or a smaller canvas: the
    /// canvas does not grow around it (`ops::fit_canvas_growth` in
    /// `peekture-engine`), whatever else is edited, until it is moved or
    /// resized ([`crate::Document::uncut_moved`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

/// Geometry of an annotation. Visual properties live in [`Style`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ObjectKind {
    Arrow {
        a: Pt,
        b: Pt,
    },
    Line {
        a: Pt,
        b: Pt,
    },
    Shape {
        rect: Rect,
    },
    Text {
        rect: Rect,
        text: String,
    },
    Callout {
        rect: Rect,
        tail: Pt,
        text: String,
        /// Additional pointers (up to [`Object::MAX_POINTERS`] in total).
        #[serde(default)]
        extra_tails: Vec<Pt>,
    },
    Step {
        center: Pt,
        number: u32,
        /// Where the point of a [`ShapeKind::Drop`] is, in degrees clockwise
        /// from the right.
        #[serde(default = "step_turn")]
        turn: f32,
        /// The width and height, as parts of the size its style gives; the
        /// width is negative while the point is on the left of its box (read
        /// it with [`Object::badge`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stretch: Option<Pt>,
    },
    Stamp {
        rect: Rect,
    },
    Pen {
        points: Vec<Pt>,
    },
    /// A stroke of the highlighter.
    Highlight {
        points: Vec<Pt>,
    },
    /// A rectangle marked with the highlighter.
    HighlightArea {
        rect: Rect,
    },
    Blur {
        rect: Rect,
    },
    Spotlight {
        rect: Rect,
        /// Those of a [`ShapeKind::Polygon`], in parts of the box: 0, 0 is its
        /// top left and 1, 1 its bottom right.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        corners: Vec<Pt>,
    },
    Magnify {
        /// The lens.
        rect: Rect,
        /// What it enlarges, when the lens is apart from it (read it with
        /// [`Object::lens_source`]); otherwise that is under the lens.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<Rect>,
    },
    /// A floating raster (pasted image, moved selection).
    Image {
        rect: Rect,
        #[serde(skip)]
        pixels: Arc<RgbaImage>,
    },
}

/// A draggable control point on a selected object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HandleId {
    Rect(Handle),
    Start,
    End,
    Tail,
    /// Additional callout pointer `i` (index into `extra_tails`).
    TailN(u8),
    /// Blue dot that adds a new callout pointer.
    AddTail,
    /// Moves a callout's box while its tail tip stays put, or the lens of a
    /// magnifier while what it enlarges does.
    MoveBox,
    /// Sets how large the folded corner of a page callout is.
    Fold,
    /// Turns a step.
    Turn,
}

fn step_turn() -> f32 {
    Object::STEP_TURN
}

impl ObjectKind {
    pub fn name(&self) -> &'static str {
        match self {
            ObjectKind::Arrow { .. } => "Arrow",
            ObjectKind::Line { .. } => "Line",
            ObjectKind::Shape { .. } => "Shape",
            ObjectKind::Text { .. } => "Text",
            ObjectKind::Callout { .. } => "Callout",
            ObjectKind::Step { .. } => "Step",
            ObjectKind::Stamp { .. } => "Stamp",
            ObjectKind::Pen { .. } => "Pen",
            ObjectKind::Highlight { .. } | ObjectKind::HighlightArea { .. } => "Highlight",
            ObjectKind::Blur { .. } => "Blur",
            ObjectKind::Spotlight { .. } => "Spotlight",
            ObjectKind::Magnify { .. } => "Magnify",
            ObjectKind::Image { .. } => "Image",
        }
    }
}

/// The factor a size in pixels (a line width, a font size, a border, a
/// corner radius, a blur) changes by when the image is resized by `sx`
/// across and `sy` down: their geometric mean, so a resize and its inverse
/// cancel. The arithmetic mean made 1920 × 1080 → 1920 × 100 → back a line
/// 3.2 × wider (`a_resize_and_its_inverse_keep_the_width`,
/// `resizing_scales_effects_corners_and_blur`).
pub fn resize_factor(sx: f32, sy: f32) -> f32 {
    (sx * sy).abs().sqrt()
}

/// Where `v`, between the ends `from` of a stroke's points, comes to be in the
/// box side `to`, which may be turned over. The stroke is `half` wide on each
/// side of its points at every size: stretched along with them, it ended
/// beside the box (`a_stroke_fills_the_box_it_is_resized_to`).
fn stretched(v: f32, from: (f32, f32), to: (f32, f32), half: f32) -> f32 {
    let long = to.1 - to.0;
    // In a box narrower than the stroke a little of its form is left, to be
    // made larger again.
    let edge = half.min(long.abs() * 0.49).copysign(long);
    let len = from.1 - from.0;
    let t = if len > 0.0 { (v - from.0) / len } else { 0.5 };
    to.0 + edge + t * (long - 2.0 * edge)
}

impl Object {
    /// Most pointers a callout can have.
    pub const MAX_POINTERS: usize = 5;

    /// The pointer tips a callout shows: none for a shape that does not
    /// point (its `tail` is kept for when it gets another shape), one for an
    /// arrow. A style asking for two pointers on a
    /// callout without explicit extra ones gets a second tip mirrored across
    /// the box's vertical center line.
    pub fn callout_tails(rect: &Rect, tail: Pt, extra: &[Pt], style: &Style) -> Vec<Pt> {
        match style.callout.tail() {
            CalloutTail::None => return Vec::new(),
            CalloutTail::Direction => return vec![tail],
            _ => {}
        }
        let mut v = vec![tail];
        if extra.is_empty() && style.callout_tails >= 2 {
            let c = rect.normalized().center();
            v.push(Pt::new(2.0 * c.x - tail.x, tail.y));
        } else {
            v.extend(extra.iter().take(Self::MAX_POINTERS - 1).copied());
        }
        v
    }

    /// The pointer tips of this callout ([`Self::callout_tails`]); none for
    /// any other object.
    pub fn pointers(&self) -> Vec<Pt> {
        match &self.kind {
            ObjectKind::Callout {
                rect,
                tail,
                extra_tails,
                ..
            } => Self::callout_tails(rect, *tail, extra_tails, &self.style),
            _ => Vec::new(),
        }
    }

    /// Give the second pointer of a two-pointer style, until now a mirror
    /// image of the first, a place of its own, before the box or the first
    /// pointer changes without it: it followed them
    /// (`the_second_pointer_stays_where_it_points`).
    pub fn store_pointers(&mut self) {
        let all = self.pointers();
        if let ObjectKind::Callout { extra_tails, .. } = &mut self.kind
            && extra_tails.is_empty()
        {
            extra_tails.extend(all.into_iter().skip(1));
        }
    }

    /// Width of the line of an arrow pointer ([`crate::PointerStyle::Arrow`])
    /// of a callout with box `r`.
    pub fn callout_arrow_width(r: Rect) -> f32 {
        (r.width().min(r.height()) * 0.07).clamp(3.0, 12.0)
    }

    /// Give the object `style`. A callout that becomes an arrow points right,
    /// as the list of shapes shows it; one that was an arrow points where it
    /// did before that, unless the box covers it now, or else at what is below
    /// it (`an_arrow_callout_remembers_where_it_pointed`). From a style of
    /// two pointers to one of a single pointer, only the first stays, also
    /// when the others were moved
    /// (`a_one_pointer_style_removes_a_moved_second_pointer`).
    pub fn set_style(&mut self, style: Style) {
        let was = self.style.callout.tail();
        let now = style.callout.tail();
        if now == CalloutTail::Direction && was != now {
            self.store_pointers();
        }
        let fewer = style.callout_tails < 2 && self.style.callout_tails >= 2;
        self.style = style;
        if let ObjectKind::Callout { extra_tails, .. } = &mut self.kind
            && fewer
        {
            // An arrow keeps its first pointer as a bubble there, see below.
            extra_tails.truncate(usize::from(was == CalloutTail::Direction));
        }
        if let ObjectKind::Callout {
            rect,
            tail,
            extra_tails,
            ..
        } = &mut self.kind
            && was != now
        {
            if now == CalloutTail::Direction {
                // Kept with the further pointers, which an arrow does not
                // show: they move with the box.
                extra_tails.insert(0, *tail);
                *tail = callout_tip(*rect, Pt::new(1.0, 0.0));
            } else if was == CalloutTail::Direction {
                let before = (!extra_tails.is_empty()).then(|| extra_tails.remove(0));
                *tail = before
                    .filter(|t| !rect.normalized().contains(*t))
                    .unwrap_or_else(|| Self::tail_below(rect));
            }
        }
    }

    /// Where the pointer of a callout with box `rect` points until it is moved.
    pub fn tail_below(rect: &Rect) -> Pt {
        let r = rect.normalized();
        Pt::new(r.min.x + r.width() * 0.25, r.max.y + r.height() * 0.5)
    }

    /// Where the move-box handle of a callout sits (centered above the box).
    pub fn move_box_handle(rect: &Rect) -> Pt {
        let r = rect.normalized();
        Pt::new(r.center().x, r.min.y - 16.0)
    }

    /// Corner radius of a rounded-rectangle shape drawn in `r`: shared by
    /// the renderer and the hit test, so the outline you click is the one
    /// you see.
    pub fn rounded_corner_radius(r: Rect) -> f32 {
        let r = r.normalized();
        (r.width().min(r.height()) * 0.15)
            .clamp(4.0, 24.0)
            .min(r.width() * 0.5)
            .min(r.height() * 0.5)
            .max(0.0)
    }

    /// The corners of a polygon in the box `r`, given in parts of it.
    pub fn polygon_corners(r: Rect, corners: &[Pt]) -> Vec<Pt> {
        const HEXAGON: [Pt; 6] = [
            Pt::new(0.25, 0.0),
            Pt::new(0.75, 0.0),
            Pt::new(1.0, 0.5),
            Pt::new(0.75, 1.0),
            Pt::new(0.25, 1.0),
            Pt::new(0.0, 0.5),
        ];
        let r = r.normalized();
        let corners = if corners.len() < 3 { &HEXAGON } else { corners };
        // A file may hold any number: outside the box nothing is drawn.
        let part = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let at = |c: &Pt| Pt::new(r.width() * part(c.x), r.height() * part(c.y)) + r.min;
        corners.iter().map(at).collect()
    }

    /// A spotlight on the polygon with these corners, its box on whole pixels.
    pub fn polygon_spotlight(points: &[Pt]) -> ObjectKind {
        let b = bounds_of(points);
        let rect = Rect::new(
            Pt::new(b.min.x.floor(), b.min.y.floor()),
            Pt::new(b.max.x.ceil(), b.max.y.ceil()),
        );
        let (w, h) = (rect.width().max(1.0), rect.height().max(1.0));
        let part = |p: &Pt| Pt::new((p.x - rect.min.x) / w, (p.y - rect.min.y) / h);
        let corners = points.iter().map(part).collect();
        ObjectKind::Spotlight { rect, corners }
    }

    /// Put a box-shaped object's edges on whole pixels. Shapes and the blur,
    /// highlight, spotlight and magnify boxes never sit between pixels: their
    /// straight edges would otherwise blend with the image below.
    pub fn align_to_pixels(&mut self) {
        if let ObjectKind::Shape { rect }
        | ObjectKind::HighlightArea { rect }
        | ObjectKind::Blur { rect }
        | ObjectKind::Spotlight { rect, .. }
        | ObjectKind::Magnify { rect, .. } = &mut self.kind
        {
            for p in [&mut rect.min, &mut rect.max] {
                *p = Pt::new(p.x.round(), p.y.round());
            }
        }
    }

    /// After the image was resized: keep what a blur (of any kind, solid
    /// too) hides under it. Its edges go outwards to whole pixels, as rounded
    /// to the nearest one they gave up to a pixel of the text free, and by
    /// `spread`, how far the resampling carried the text past them. Not
    /// past the border of the `canvas`, or the canvas would grow
    /// (`a_redaction_still_covers_its_text_after_resizing`).
    pub fn cover_resampled(&mut self, spread: Pt, canvas: Rect) {
        let ObjectKind::Blur { rect } = &mut self.kind else {
            return;
        };
        let r = rect.normalized();
        let low = |v: f32, by: f32, border: f32| (v - by).floor().max(border.min(v.floor()));
        let high = |v: f32, by: f32, border: f32| (v + by).ceil().min(border.max(v.ceil()));
        *rect = Rect::new(
            Pt::new(
                low(r.min.x, spread.x, canvas.min.x),
                low(r.min.y, spread.y, canvas.min.y),
            ),
            Pt::new(
                high(r.max.x, spread.x, canvas.max.x),
                high(r.max.y, spread.y, canvas.max.y),
            ),
        );
    }

    /// How far an outline reaches outside the object's rectangle. That of a
    /// shape, spotlight, magnifier or text box lies inside it: a thicker one
    /// grows inwards and the object stays where it was placed
    /// (`a_thicker_outline_grows_inwards`). A callout's is all outside, off
    /// its text.
    pub fn outline_outset(&self) -> f32 {
        let visible = self.style.stroke.a > 0 && self.style.width > 0.0;
        match self.kind {
            ObjectKind::Callout { .. } if visible => self.style.width,
            // Drawn at half the width, on a filled badge only.
            ObjectKind::Step { .. } if visible && self.style.fill.a > 0 => {
                (self.style.width * 0.5).max(1.0) / 2.0
            }
            _ => 0.0,
        }
    }

    /// Room between the edge of a text box and its text, on each side.
    pub fn text_padding(style: &Style) -> f32 {
        4.0 + if style.stroke.a > 0 { style.width } else { 0.0 }
    }

    /// Where the text of a text box goes: for the renderer, typing and
    /// `grow_text_box` alike. In a box too small for the padding and a line
    /// of text, the text comes first, up to half the box.
    pub fn text_area(rect: &Rect, style: &Style) -> Rect {
        let r = rect.normalized();
        let pad = |side: f32| {
            let line = (style.font_size * 1.25).min(side * 0.5);
            Self::text_padding(style).min((side - line) * 0.5).max(0.0)
        };
        let (x, y) = (pad(r.width()), pad(r.height()));
        Rect::new(
            Pt::new(r.min.x + x, r.min.y + y),
            Pt::new(r.max.x - x, r.max.y - y),
        )
    }

    /// Files once had these outlines centred on the edge of the rectangle:
    /// grown by the outer half, the object looks as it did. A spotlight or
    /// magnifier up to the border of the `canvas` had its outline cut off
    /// there; it stays on it, or the canvas would grow.
    pub(crate) fn take_outline_inside(&mut self, canvas: Rect) {
        if self.style.stroke.a == 0 || self.style.width <= 0.0 {
            return;
        }
        let half = self.style.width.max(0.5) / 2.0;
        let cut = matches!(
            self.kind,
            ObjectKind::Spotlight { .. } | ObjectKind::Magnify { .. }
        );
        let (rect, by) = match &mut self.kind {
            ObjectKind::Shape { rect }
            | ObjectKind::Spotlight { rect, .. }
            | ObjectKind::Magnify { rect, .. } => (rect, half.floor()),
            ObjectKind::Text { rect, .. } => (rect, half),
            _ => return,
        };
        let old = rect.normalized();
        *rect = old.expand(by);
        if cut {
            let keep = |new: f32, old: f32, border: f32, way: f32| {
                let inside = (border - old) * way >= 0.0;
                if inside && (new - border) * way > 0.0 {
                    border
                } else {
                    new
                }
            };
            rect.min.x = keep(rect.min.x, old.min.x, canvas.min.x, -1.0);
            rect.min.y = keep(rect.min.y, old.min.y, canvas.min.y, -1.0);
            rect.max.x = keep(rect.max.x, old.max.x, canvas.max.x, 1.0);
            rect.max.y = keep(rect.max.y, old.max.y, canvas.max.y, 1.0);
        }
    }

    /// Bounding box in document coordinates (geometry only, without shadow).
    pub fn bounds(&self) -> Rect {
        let half = self.style.width * 0.5;
        match &self.kind {
            ObjectKind::Arrow { a, b } | ObjectKind::Line { a, b } => {
                arrow_bounds(*a, *b, &self.style)
            }
            ObjectKind::Shape { rect }
            | ObjectKind::Text { rect, .. }
            | ObjectKind::Stamp { rect }
            | ObjectKind::HighlightArea { rect }
            | ObjectKind::Blur { rect }
            | ObjectKind::Spotlight { rect, .. }
            | ObjectKind::Image { rect, .. } => rect.normalized(),
            ObjectKind::Magnify { rect, .. } => {
                let r = rect.normalized();
                // The outline around the source is on its edge.
                self.lens_source()
                    .map_or(r, |s| r.union(&s.expand(half.max(0.5))))
            }
            ObjectKind::Callout {
                rect,
                tail,
                extra_tails,
                ..
            } => {
                let tails = Object::callout_tails(rect, *tail, extra_tails, &self.style);
                callout_bounds(*rect, &tails, &self.style)
            }
            ObjectKind::Step { center, .. } => self
                .badge()
                .map_or(Rect::new(*center, *center), |b| b.bounds()),
            ObjectKind::Pen { points } | ObjectKind::Highlight { points } => {
                bounds_of(points).expand(half)
            }
        }
    }

    pub fn hit_test(&self, p: Pt, tol: f32) -> bool {
        let half = self.style.width * 0.5 + tol;
        // With the outline outside a box or badge.
        let outer = self.outline_outset() + tol;
        match &self.kind {
            ObjectKind::Arrow { a, b } | ObjectKind::Line { a, b } => {
                distance_to_segment(p, *a, *b) <= half.max(tol * 2.0)
            }
            ObjectKind::Pen { points } | ObjectKind::Highlight { points } => {
                distance_to_polyline(p, points) <= half
            }
            ObjectKind::Step { .. } => self.badge().is_some_and(|b| b.hit(p, outer)),
            ObjectKind::Spotlight { rect, corners } if self.style.shape == ShapeKind::Polygon => {
                // As drawn: the outline runs along the corners of a box that
                // is smaller by half its width.
                let r = rect.normalized();
                let line = if self.style.stroke.a > 0 {
                    self.style.width
                } else {
                    0.0
                };
                let half = line.min(r.width().min(r.height()) / 2.0) / 2.0;
                let around = Self::polygon_corners(r.expand(-half), corners);
                polygon_distance(&around, p).abs() <= half + tol
            }
            ObjectKind::Spotlight { rect, .. } => {
                // Only the outline is grabbable, the inside stays clickable.
                let shape = match self.style.shape {
                    ShapeKind::Ellipse => ShapeKind::Ellipse,
                    _ => ShapeKind::Rectangle,
                };
                let d = shape_distance(rect.normalized(), shape, p);
                d <= tol && d >= -(self.style.width + tol).max(tol * 2.0)
            }
            ObjectKind::Callout {
                rect,
                tail,
                extra_tails,
                ..
            } => {
                let tails = Self::callout_tails(rect, *tail, extra_tails, &self.style);
                callout_hit(*rect, &tails, &self.style, p, tol)
            }
            ObjectKind::Shape { rect } => {
                // A filled shape is picked anywhere on it; an outline only on
                // its line, so another shape can be drawn inside it
                // (`an_outline_is_picked_on_its_line_and_a_filled_shape_anywhere`).
                let d = shape_distance(rect.normalized(), self.style.shape, p);
                d <= tol && (self.style.fill.a > 0 || d >= -(self.style.width + tol))
            }
            ObjectKind::Magnify { rect, .. } => self.lens_hit(*rect, p, tol),
            _ => self.bounds().expand(outer).contains(p),
        }
    }

    /// Every point of the geometry (a rectangle's two corners), each in turn.
    pub fn for_each_point_mut(&mut self, mut f: impl FnMut(&mut Pt)) {
        match &mut self.kind {
            ObjectKind::Arrow { a, b } | ObjectKind::Line { a, b } => {
                f(a);
                f(b);
            }
            ObjectKind::Shape { rect }
            | ObjectKind::Text { rect, .. }
            | ObjectKind::Stamp { rect }
            | ObjectKind::HighlightArea { rect }
            | ObjectKind::Blur { rect }
            | ObjectKind::Spotlight { rect, .. }
            | ObjectKind::Image { rect, .. } => {
                f(&mut rect.min);
                f(&mut rect.max);
            }
            ObjectKind::Magnify { rect, source } => {
                f(&mut rect.min);
                f(&mut rect.max);
                if let Some(s) = source {
                    f(&mut s.min);
                    f(&mut s.max);
                }
            }
            ObjectKind::Callout {
                rect,
                tail,
                extra_tails,
                ..
            } => {
                f(&mut rect.min);
                f(&mut rect.max);
                f(tail);
                extra_tails.iter_mut().for_each(f);
            }
            ObjectKind::Step { center, .. } => f(center),
            ObjectKind::Pen { points } | ObjectKind::Highlight { points } => {
                points.iter_mut().for_each(f);
            }
        }
    }

    pub fn translate(&mut self, d: Pt) {
        match &mut self.kind {
            ObjectKind::Arrow { a, b } | ObjectKind::Line { a, b } => {
                *a = *a + d;
                *b = *b + d;
            }
            ObjectKind::Shape { rect }
            | ObjectKind::Text { rect, .. }
            | ObjectKind::Stamp { rect }
            | ObjectKind::HighlightArea { rect }
            | ObjectKind::Blur { rect }
            | ObjectKind::Spotlight { rect, .. }
            | ObjectKind::Image { rect, .. } => *rect = rect.translate(d),
            ObjectKind::Magnify { rect, source } => {
                *rect = rect.translate(d);
                *source = source.map(|s| s.translate(d));
            }
            ObjectKind::Callout {
                rect,
                tail,
                extra_tails,
                ..
            } => {
                *rect = rect.translate(d);
                *tail = *tail + d;
                extra_tails.iter_mut().for_each(|t| *t = *t + d);
            }
            ObjectKind::Step { center, .. } => *center = *center + d,
            ObjectKind::Pen { points } | ObjectKind::Highlight { points } => {
                points.iter_mut().for_each(|p| *p = *p + d);
            }
        }
    }

    /// Scale geometry about the origin (used when the image is resized),
    /// and the sizes in pixels (width, font size, a blur's strength) by
    /// [`resize_factor`].
    pub fn scale(&mut self, sx: f32, sy: f32) {
        let sp = |p: &mut Pt| *p = Pt::new(p.x * sx, p.y * sy);
        match &mut self.kind {
            ObjectKind::Arrow { a, b } | ObjectKind::Line { a, b } => {
                sp(a);
                sp(b);
            }
            ObjectKind::Shape { rect }
            | ObjectKind::Text { rect, .. }
            | ObjectKind::Stamp { rect }
            | ObjectKind::HighlightArea { rect }
            | ObjectKind::Blur { rect }
            | ObjectKind::Spotlight { rect, .. }
            | ObjectKind::Image { rect, .. } => *rect = rect.scale(sx, sy),
            ObjectKind::Magnify { rect, source } => {
                *rect = rect.scale(sx, sy);
                *source = source.map(|s| s.scale(sx, sy));
            }
            ObjectKind::Callout {
                rect,
                tail,
                extra_tails,
                ..
            } => {
                // An arrow keeps its direction when the image is stretched.
                let way = facing(*rect, *tail);
                *rect = rect.scale(sx, sy);
                if self.style.callout.tail() == CalloutTail::Direction {
                    *tail = callout_tip(*rect, way);
                } else {
                    sp(tail);
                }
                extra_tails.iter_mut().for_each(sp);
            }
            ObjectKind::Step { center, .. } => sp(center),
            ObjectKind::Pen { points } | ObjectKind::Highlight { points } => {
                points.iter_mut().for_each(sp);
            }
        }
        let s = resize_factor(sx, sy);
        self.style.width *= s;
        self.style.font_size *= s;
        if matches!(self.kind, ObjectKind::Blur { .. }) {
            // The blur radius or pixel block. Only a blur's: other tools
            // keep other things in `intensity` (the Fill tolerance).
            self.style.intensity *= s;
        }
    }

    /// [`Object::bounds`] with the outline: what the frame of a selected
    /// object runs along.
    pub fn outer_bounds(&self) -> Rect {
        self.bounds().expand(self.outline_outset())
    }

    /// Control points shown when the object is selected. Those that resize it
    /// are on the outer side of its outline.
    pub fn handles(&self) -> Vec<(HandleId, Pt)> {
        match &self.kind {
            ObjectKind::Arrow { a, b } | ObjectKind::Line { a, b } => {
                vec![(HandleId::Start, *a), (HandleId::End, *b)]
            }
            ObjectKind::Callout {
                rect,
                tail,
                extra_tails,
                ..
            } => {
                let mut v: Vec<_> = rect
                    .normalized()
                    .expand(self.outline_outset())
                    .handles()
                    .iter()
                    .map(|(h, p)| (HandleId::Rect(*h), *p))
                    .collect();
                let tails = Object::callout_tails(rect, *tail, extra_tails, &self.style);
                v.extend(
                    callout_fold(*rect, &self.style).map(|[_, corner, _]| (HandleId::Fold, corner)),
                );
                if tails.is_empty() {
                    return v;
                }
                if self.style.callout.tail() == CalloutTail::Direction {
                    // The handle that turns it; a drag anywhere on it moves it.
                    v.push((HandleId::Tail, callout_tip(*rect, facing(*rect, *tail))));
                    return v;
                }
                v.push((HandleId::Tail, *tail));
                for (i, t) in tails.iter().enumerate().skip(1) {
                    v.push((HandleId::TailN(i as u8 - 1), *t));
                }
                if tails.len() < Self::MAX_POINTERS {
                    // The canvas places this dot next to the last pointer on screen.
                    let last = *tails.last().unwrap_or(tail);
                    v.push((HandleId::AddTail, last + Pt::new(14.0, 0.0)));
                }
                v.push((HandleId::MoveBox, Object::move_box_handle(rect)));
                v
            }
            ObjectKind::Step { .. } => {
                let Some(b) = self.badge() else {
                    return Vec::new();
                };
                let r = b.frame().expand(self.outline_outset());
                let mut v: Vec<_> = r
                    .handles()
                    .iter()
                    .map(|(h, p)| (HandleId::Rect(*h), b.turned(*p)))
                    .collect();
                // The canvas places this one further out.
                v.push((HandleId::Turn, b.turned(Pt::new(r.center().x, r.min.y))));
                v
            }
            ObjectKind::Magnify {
                rect,
                source: Some(part),
            } => {
                // What is enlarged is resized, and the lens follows it.
                let mut v: Vec<_> = part
                    .normalized()
                    .handles()
                    .iter()
                    .map(|(h, p)| (HandleId::Rect(*h), *p))
                    .collect();
                v.push((HandleId::MoveBox, rect.center()));
                v
            }
            _ => self
                .outer_bounds()
                .handles()
                .iter()
                .map(|(h, p)| (HandleId::Rect(*h), *p))
                .collect(),
        }
    }

    /// After dragging pointer `id`: a pointer dropped inside the box is
    /// removed (the first one simply stops drawing). Returns true if removed.
    pub fn drop_pointer_if_inside(&mut self, id: HandleId) -> bool {
        let ObjectKind::Callout {
            rect, extra_tails, ..
        } = &mut self.kind
        else {
            return false;
        };
        let HandleId::TailN(i) = id else { return false };
        let r = rect.normalized();
        match extra_tails.get(i as usize) {
            Some(t) if r.contains(*t) => {
                extra_tails.remove(i as usize);
                // With none left, a style of two pointers mirrors the first:
                // the one just removed came back.
                if extra_tails.is_empty() {
                    self.style.callout_tails = 1;
                }
                true
            }
            _ => false,
        }
    }

    /// The box that is resized: a callout's without its pointers, and of a
    /// magnifier with its lens apart what it enlarges. The handles are on the
    /// outer side of the outline around it. A step's is not turned with it
    /// ([`Object::on_frame`]).
    pub fn frame(&self) -> Option<Rect> {
        if let Some(source) = self.lens_source() {
            return Some(source);
        }
        match &self.kind {
            ObjectKind::Shape { rect }
            | ObjectKind::Text { rect, .. }
            | ObjectKind::Callout { rect, .. }
            | ObjectKind::Stamp { rect }
            | ObjectKind::HighlightArea { rect }
            | ObjectKind::Blur { rect }
            | ObjectKind::Spotlight { rect, .. }
            | ObjectKind::Magnify { rect, .. }
            | ObjectKind::Image { rect, .. } => Some(rect.normalized()),
            ObjectKind::Pen { .. } | ObjectKind::Highlight { .. } => Some(self.bounds()),
            ObjectKind::Step { .. } => self.badge().map(|b| b.frame()),
            ObjectKind::Arrow { .. } | ObjectKind::Line { .. } => None,
        }
    }

    /// Resize the object to the box `to`, which may be turned over (max
    /// before min): a stroke is then mirrored.
    pub fn set_frame(&mut self, to: Rect) {
        if self.lens_source().is_some() {
            self.resize_source(to);
            return;
        }
        self.store_pointers();
        match &mut self.kind {
            ObjectKind::Callout { rect, tail, .. }
                if self.style.callout.tail() == CalloutTail::Direction =>
            {
                // An arrow keeps its direction, however far it grows.
                let way = facing(*rect, *tail);
                *rect = to;
                *tail = callout_tip(to, way);
            }
            ObjectKind::Spotlight { rect, corners } => {
                for c in corners.iter_mut() {
                    if to.max.x < to.min.x {
                        c.x = 1.0 - c.x;
                    }
                    if to.max.y < to.min.y {
                        c.y = 1.0 - c.y;
                    }
                }
                *rect = to.normalized();
            }
            ObjectKind::Shape { rect }
            | ObjectKind::Text { rect, .. }
            | ObjectKind::Callout { rect, .. }
            | ObjectKind::Stamp { rect }
            | ObjectKind::HighlightArea { rect }
            | ObjectKind::Blur { rect }
            | ObjectKind::Magnify { rect, .. }
            | ObjectKind::Image { rect, .. } => *rect = to,
            ObjectKind::Pen { points } | ObjectKind::Highlight { points } => {
                let from = bounds_of(points);
                let half = self.style.width * 0.5;
                for q in points.iter_mut() {
                    *q = Pt::new(
                        stretched(q.x, (from.min.x, from.max.x), (to.min.x, to.max.x), half),
                        stretched(q.y, (from.min.y, from.max.y), (to.min.y, to.max.y), half),
                    );
                }
            }
            ObjectKind::Step { .. } => self.resize_step(to),
            ObjectKind::Arrow { .. } | ObjectKind::Line { .. } => {}
        }
    }

    /// Move a handle to `p`. One that resizes puts the edge itself there, not
    /// the outer side of the outline.
    pub fn drag_handle(&mut self, id: HandleId, p: Pt) {
        if let HandleId::Rect(h) = id {
            if let Some(r) = self.frame() {
                self.set_frame(r.drag_handle(h, self.on_frame(p)));
            }
            return;
        }
        // Those that move a pointer, or the box from under the pointers.
        if !matches!(id, HandleId::Fold) {
            self.store_pointers();
        }
        match (&mut self.kind, id) {
            (ObjectKind::Arrow { a, .. } | ObjectKind::Line { a, .. }, HandleId::Start) => *a = p,
            (ObjectKind::Arrow { b, .. } | ObjectKind::Line { b, .. }, HandleId::End) => *b = p,
            (ObjectKind::Callout { rect, tail, .. }, HandleId::Tail) => {
                *tail = if self.style.callout.tail() == CalloutTail::Direction {
                    callout_tip(*rect, facing(*rect, p))
                } else {
                    p
                };
            }
            (ObjectKind::Step { .. }, HandleId::Turn) => self.turn_step(p),
            (ObjectKind::Callout { extra_tails, .. }, HandleId::TailN(i)) => {
                if let Some(t) = extra_tails.get_mut(i as usize) {
                    *t = p;
                }
            }
            (ObjectKind::Callout { extra_tails, .. }, HandleId::AddTail) => {
                if extra_tails.len() + 1 < Self::MAX_POINTERS {
                    extra_tails.push(p);
                }
            }
            (ObjectKind::Callout { rect, .. }, HandleId::Fold) => {
                self.style.fold = fold_at(*rect, p);
            }
            (ObjectKind::Magnify { rect, .. }, HandleId::MoveBox) => {
                *rect = rect.translate(p - rect.center());
            }
            (ObjectKind::Callout { rect, .. }, HandleId::MoveBox) => {
                let r = rect.normalized();
                *rect = r.translate(p - Object::move_box_handle(&r));
            }
            _ => {}
        }
    }

    /// Normalize rects after an interactive edit (so min < max).
    pub fn normalize(&mut self) {
        match &mut self.kind {
            ObjectKind::Shape { rect }
            | ObjectKind::Text { rect, .. }
            | ObjectKind::Callout { rect, .. }
            | ObjectKind::Stamp { rect }
            | ObjectKind::HighlightArea { rect }
            | ObjectKind::Blur { rect }
            | ObjectKind::Spotlight { rect, .. }
            | ObjectKind::Magnify { rect, .. }
            | ObjectKind::Image { rect, .. } => *rect = rect.normalized(),
            _ => {}
        }
    }

    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            ObjectKind::Text { text, .. } | ObjectKind::Callout { text, .. } => Some(text),
            _ => None,
        }
    }

    pub fn text_mut(&mut self) -> Option<&mut String> {
        match &mut self.kind {
            ObjectKind::Text { text, .. } | ObjectKind::Callout { text, .. } => Some(text),
            _ => None,
        }
    }

    /// True when the object is too small to be meaningful (accidental click).
    pub fn is_degenerate(&self) -> bool {
        match &self.kind {
            ObjectKind::Arrow { a, b } | ObjectKind::Line { a, b } => a.distance(*b) < 3.0,
            ObjectKind::Pen { points } | ObjectKind::Highlight { points } => points.len() < 2,
            ObjectKind::Step { .. } | ObjectKind::Text { .. } | ObjectKind::Callout { .. } => false,
            // Each of the two: between them they always have a size.
            ObjectKind::Magnify {
                rect,
                source: Some(part),
            } => rect.is_tiny() || part.is_tiny(),
            _ => self.bounds().is_tiny(),
        }
    }
}

/// What an arrow or line covers: the line with its width, and each end's
/// head or end shape. Mirrors the renderer's `draw_arrow`.
fn arrow_bounds(a: Pt, b: Pt, s: &Style) -> Rect {
    let half = s.width.max(0.5) * 0.5;
    let dir = (b - a).normalized();
    if dir == Pt::ZERO {
        return Rect::from_points(a, b).expand(half);
    }
    let w = s.width.max(1.0);
    let len = a.distance(b);
    let head_len = |size: f32| (w * size.max(0.5) * 1.07).max(8.0);
    let head_half = |size: f32| (w * size.max(0.5) * 0.6).max(4.0);
    // The line stops short of an arrowhead's tip.
    let trim = |cap: ArrowCap, size: f32| match cap {
        ArrowCap::Arrow => (head_len(size) * 0.8).min(len * 0.5),
        _ => 0.0,
    };
    let la = a + dir * trim(s.start_cap, s.start_size);
    let lb = b - dir * trim(s.end_cap, s.end_size);
    let mut r = Rect::from_points(la, lb).expand(half);
    let ends = [
        (b, dir, s.end_cap, s.end_size),
        (a, dir * -1.0, s.start_cap, s.start_size),
    ];
    for (tip, d, cap, size) in ends {
        let end = match cap {
            ArrowCap::None => continue,
            ArrowCap::Arrow => {
                let base = tip - d * head_len(size).min(len * 0.6);
                let n = d.perp() * head_half(size);
                bounds_of(&[tip, base + n, base - n])
            }
            ArrowCap::Circle | ArrowCap::Square => {
                Rect::from_center(tip, w * size * 0.53, w * size * 0.53)
            }
        };
        r = r.union(&end);
    }
    r
}

/// Signed distance from `p` to a box whose corners are rounded by `rad`.
pub(crate) fn rounded_box_distance(r: Rect, rad: f32, p: Pt) -> f32 {
    let c = r.center();
    let qx = (p.x - c.x).abs() - (r.width() * 0.5 - rad);
    let qy = (p.y - c.y).abs() - (r.height() * 0.5 - rad);
    Pt::new(qx.max(0.0), qy.max(0.0)).length() + qx.max(qy).min(0.0) - rad
}

/// Signed distance from `p` to the outline of a shape drawn in `r`: negative
/// inside, positive outside. Mirrors the renderer's `shape_path`.
pub(crate) fn shape_distance(r: Rect, kind: ShapeKind, p: Pt) -> f32 {
    let c = r.center();
    let (hx, hy) = (r.width() * 0.5, r.height() * 0.5);
    let (dx, dy) = ((p.x - c.x).abs(), (p.y - c.y).abs());
    match kind {
        ShapeKind::Rectangle => rounded_box_distance(r, 0.0, p),
        ShapeKind::RoundedRectangle => rounded_box_distance(r, Object::rounded_corner_radius(r), p),
        ShapeKind::Ellipse | ShapeKind::Drop => {
            // The usual first-order estimate (the implicit function over its
            // gradient): exact on the outline and close within a few pixels
            // of it, which is all a hit test asks.
            let (a, b) = (hx.max(0.5), hy.max(0.5));
            let k0 = Pt::new(dx / a, dy / b).length();
            let k1 = Pt::new(dx / (a * a), dy / (b * b)).length();
            if k1 <= f32::EPSILON {
                -a.min(b)
            } else {
                k0 * (k0 - 1.0) / k1
            }
        }
        ShapeKind::Triangle => {
            let t = [
                Pt::new(c.x, r.min.y),
                Pt::new(r.max.x, r.max.y),
                Pt::new(r.min.x, r.max.y),
            ];
            polygon_distance(&t, p)
        }
        ShapeKind::Polygon => polygon_distance(&Object::polygon_corners(r, &[]), p),
    }
}

/// Signed distance from `p` to the edges of a polygon: negative inside.
pub(crate) fn polygon_distance(points: &[Pt], p: Pt) -> f32 {
    let ends = points.iter().skip(1).chain(points.first());
    let edges = points.iter().zip(ends);
    let edge = edges
        .map(|(a, b)| distance_to_segment(p, *a, *b))
        .fold(f32::INFINITY, f32::min);
    if in_polygon(p, points, 0.0) {
        -edge
    } else {
        edge
    }
}

/// Whether `p` is inside the closed polygon, or within `tol` of its edges.
pub(crate) fn in_polygon(p: Pt, points: &[Pt], tol: f32) -> bool {
    let ends = points.iter().skip(1).chain(points.first());
    let mut inside = false;
    for (a, b) in points.iter().zip(ends) {
        if distance_to_segment(p, *a, *b) <= tol {
            return true;
        }
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (b.x - a.x) * (p.y - a.y) / (b.y - a.y) {
            inside = !inside;
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{CalloutShape, PointerStyle};

    /// The room for its width was stretched with it: the box of a wide one
    /// ended pixels away from the pointer.
    #[test]
    fn a_stroke_fills_the_box_it_is_resized_to() {
        let mut o = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Pen {
                points: vec![Pt::new(20.0, 30.0), Pt::new(60.0, 50.0)],
            },
            style: Style {
                width: 20.0,
                ..Style::default()
            },
        };
        let was = o.clone();
        let drawn = o.bounds();
        let boxes = [
            Rect::from_xywh(10.0, 20.0, 160.0, 140.0),
            Rect::from_xywh(10.0, 20.0, 30.0, 25.0),
            // Turned over.
            Rect {
                min: Pt::new(10.0, 20.0),
                max: Pt::new(-90.0, 80.0),
            },
        ];
        for to in boxes {
            o.set_frame(to);
            let (got, want) = (o.bounds(), to.normalized());
            assert!(got.min.distance(want.min) < 0.01, "{got:?} for {want:?}");
            assert!(got.max.distance(want.max) < 0.01, "{got:?} for {want:?}");
        }
        // Narrower than it is wide, and back.
        let mut o = was.clone();
        o.set_frame(Rect::from_xywh(10.0, 20.0, 5.0, 0.5));
        o.set_frame(drawn);
        let (ObjectKind::Pen { points }, ObjectKind::Pen { points: first }) = (&o.kind, &was.kind)
        else {
            panic!("{:?}", o.kind);
        };
        for (p, q) in points.iter().zip(first) {
            assert!(p.distance(*q) < 0.1, "{points:?}");
        }
        // A level line has no height to stretch.
        o.kind = ObjectKind::Pen {
            points: vec![Pt::new(20.0, 30.0), Pt::new(60.0, 30.0)],
        };
        o.set_frame(Rect::from_xywh(10.0, 20.0, 100.0, 20.0));
        assert_eq!(o.bounds(), Rect::from_xywh(10.0, 20.0, 100.0, 20.0));
    }

    /// Its box was, so a press off the curve in a corner took hold of it.
    #[test]
    fn an_ellipse_spotlight_is_picked_on_its_curve() {
        let mut o = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Spotlight {
                rect: Rect::from_xywh(0.0, 0.0, 200.0, 200.0),
                corners: Vec::new(),
            },
            style: Style {
                shape: ShapeKind::Ellipse,
                ..Style::default()
            },
        };
        let (corner, curve) = (Pt::new(2.0, 2.0), Pt::new(29.3, 29.3));
        let picked = |o: &Object| [corner, curve].map(|p| o.hit_test(p, 4.0));
        assert_eq!(picked(&o), [false, true]);
        assert!(!o.hit_test(Pt::new(100.0, 100.0), 4.0));
        o.style.shape = ShapeKind::Rectangle;
        assert_eq!(picked(&o), [true, false]);
    }

    #[test]
    fn an_outline_is_picked_on_its_line_and_a_filled_shape_anywhere() {
        use crate::style::Color;
        let rect = Rect::from_xywh(100.0, 100.0, 200.0, 120.0);
        let shape = |kind: ShapeKind, fill: Color| Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Shape { rect },
            style: Style {
                shape: kind,
                fill,
                width: 6.0,
                ..Style::default()
            },
        };
        let tol = 4.0;
        let middle = Pt::new(200.0, 160.0);
        for kind in [
            ShapeKind::Rectangle,
            ShapeKind::RoundedRectangle,
            ShapeKind::Ellipse,
            ShapeKind::Triangle,
        ] {
            let outline = shape(kind, Color::TRANSPARENT);
            let filled = shape(kind, Color::BLUE);
            assert!(!outline.hit_test(middle, tol), "{kind:?}: the middle");
            assert!(filled.hit_test(middle, tol), "{kind:?}: filled middle");
            // The bottom edge is on every shape's outline: the line inside
            // it, plus the tolerance either side.
            for y in [220.0, 211.0, 223.0] {
                assert!(outline.hit_test(Pt::new(200.0, y), tol), "{kind:?} at {y}");
            }
            assert!(
                !outline.hit_test(Pt::new(200.0, 232.0), tol),
                "{kind:?} below"
            );
            assert!(
                !filled.hit_test(Pt::new(200.0, 232.0), tol),
                "{kind:?} below"
            );
        }
        // The corners of the box are outside an ellipse and a triangle.
        let corner = Pt::new(103.0, 103.0);
        assert!(shape(ShapeKind::Rectangle, Color::TRANSPARENT).hit_test(corner, tol));
        for kind in [ShapeKind::Ellipse, ShapeKind::Triangle] {
            assert!(!shape(kind, Color::BLUE).hit_test(corner, tol), "{kind:?}");
        }
        // The sides of an ellipse and the slopes of a triangle are on them.
        assert!(shape(ShapeKind::Ellipse, Color::TRANSPARENT).hit_test(Pt::new(100.0, 160.0), tol));
        let slope = Pt::new(250.0, 160.0); // halfway down the right side
        assert!(shape(ShapeKind::Triangle, Color::TRANSPARENT).hit_test(slope, tol));
        // A shape too small to have an inside is picked anywhere on it.
        let tiny = Object {
            kind: ObjectKind::Shape {
                rect: Rect::from_xywh(10.0, 10.0, 6.0, 6.0),
            },
            ..shape(ShapeKind::Rectangle, Color::TRANSPARENT)
        };
        assert!(tiny.hit_test(Pt::new(13.0, 13.0), tol));
    }

    #[test]
    fn boxes_go_to_whole_pixels_and_other_objects_stay() {
        let mut shape = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Shape {
                rect: Rect::from_xywh(10.4, 12.6, 50.3, 40.7),
            },
            style: Style::default(),
        };
        shape.align_to_pixels();
        let ObjectKind::Shape { rect } = shape.kind else {
            panic!("not a shape")
        };
        assert_eq!(rect, Rect::new(Pt::new(10.0, 13.0), Pt::new(61.0, 53.0)));

        shape.kind = ObjectKind::HighlightArea {
            rect: Rect::from_xywh(10.4, 12.6, 50.3, 40.7),
        };
        shape.align_to_pixels();
        assert_eq!(shape.bounds(), rect);

        let mut arrow = Object {
            id: 2,
            cut: false,
            kind: ObjectKind::Arrow {
                a: Pt::new(0.5, 0.5),
                b: Pt::new(9.5, 9.5),
            },
            style: Style::default(),
        };
        let before = arrow.clone();
        arrow.align_to_pixels();
        assert_eq!(arrow, before);
    }

    #[test]
    fn a_resize_and_its_inverse_keep_the_width() {
        let mut line = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Line {
                a: Pt::new(10.0, 10.0),
                b: Pt::new(500.0, 300.0),
            },
            style: Style {
                width: 6.0,
                font_size: 24.0,
                ..Style::default()
            },
        };
        // 1920 × 1080 → 1920 × 100, then back, five times.
        for _ in 0..5 {
            line.scale(1.0, 100.0 / 1080.0);
            line.scale(1.0, 1080.0 / 100.0);
        }
        assert!(
            (line.style.width - 6.0).abs() < 1e-3,
            "{}",
            line.style.width
        );
        assert!(
            (line.style.font_size - 24.0).abs() < 1e-2,
            "{}",
            line.style.font_size
        );
        // An even resize still scales by its factor.
        line.scale(2.0, 2.0);
        assert!((line.style.width - 12.0).abs() < 1e-3);
    }

    #[test]
    fn arrow_bounds_fit_the_arrow() {
        // Horizontal, 6 px wide, head at the right end (size 3): the head is
        // 10.8 px to each side and ends exactly at the tip.
        let style = Style {
            width: 6.0,
            start_cap: ArrowCap::None,
            end_cap: ArrowCap::Arrow,
            end_size: 3.0,
            ..Style::default()
        };
        let o = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Arrow {
                a: Pt::new(100.0, 50.0),
                b: Pt::new(300.0, 50.0),
            },
            style: style.clone(),
        };
        let b = o.bounds();
        assert_eq!((b.min.x, b.max.x), (97.0, 300.0));
        assert!(
            (b.min.y - 39.2).abs() < 0.01 && (b.max.y - 60.8).abs() < 0.01,
            "{b:?}"
        );
        // A plain line is as wide as its stroke.
        let line = Object {
            id: 2,
            cut: false,
            kind: ObjectKind::Line {
                a: Pt::new(100.0, 50.0),
                b: Pt::new(300.0, 50.0),
            },
            style: Style {
                end_cap: ArrowCap::None,
                ..style
            },
        };
        assert_eq!(
            line.bounds(),
            Rect::new(Pt::new(97.0, 47.0), Pt::new(303.0, 53.0))
        );
    }

    /// An object from before outlines lay inside covers what it did.
    #[test]
    fn an_old_outline_is_taken_inside_once() {
        let rect = Rect::from_xywh(40.0, 40.0, 60.0, 40.0);
        let mut doc = crate::Document::default();
        let style = Style {
            width: 7.0,
            ..Style::default()
        };
        doc.add(ObjectKind::Shape { rect }, style.clone());
        doc.add(ObjectKind::Blur { rect }, style);
        doc.outlines_inside = false;
        for _ in 0..2 {
            doc.take_outlines_inside();
            assert_eq!(doc.objects[0].bounds(), rect.expand(3.0));
            assert_eq!(doc.objects[1].bounds(), rect);
        }
        // Up to the border, or past it.
        let size = doc.bounds();
        let style = doc.objects[0].style.clone();
        doc.objects.clear();
        let past = Rect::new(Pt::new(-9.0, 1.0), size.max);
        doc.add(
            ObjectKind::Spotlight {
                rect: size,
                corners: Vec::new(),
            },
            style.clone(),
        );
        doc.add(
            ObjectKind::Magnify {
                rect: past,
                source: None,
            },
            style,
        );
        doc.outlines_inside = false;
        doc.take_outlines_inside();
        assert_eq!(doc.objects[0].bounds(), size);
        let grown = Rect::new(Pt::new(-12.0, 0.0), size.max);
        assert_eq!(doc.objects[1].bounds(), grown);
    }

    /// An arrow callout is turned by its handle and by nothing else, and the
    /// bubble it becomes again points below its box. A box with a line arrow
    /// is picked on that arrow.
    #[test]
    fn an_arrow_callout_keeps_its_direction() {
        let shape = |callout| Style {
            callout,
            ..Style::default()
        };
        let mut o = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Callout {
                rect: Rect::from_xywh(100.0, 100.0, 200.0, 80.0),
                tail: Pt::new(20.0, 400.0),
                text: String::new(),
                extra_tails: Vec::new(),
            },
            style: shape(CalloutShape::ArrowPointer),
        };
        assert!(o.hit_test(Pt::new(47.0, 340.0), 2.0));
        let tip = |o: &Object| match &o.kind {
            ObjectKind::Callout { tail, .. } => *tail,
            _ => panic!("no callout"),
        };
        o.set_style(shape(CalloutShape::Arrow));
        assert_eq!(tip(&o), Pt::new(318.0, 140.0));
        // Dragged somewhere to the lower left, it points left.
        o.drag_handle(HandleId::Tail, Pt::new(0.0, 230.0));
        assert_eq!(tip(&o), Pt::new(82.0, 140.0));
        o.drag_handle(HandleId::Rect(Handle::Left), Pt::new(20.0, 140.0));
        assert_eq!(tip(&o), Pt::new(2.0, 140.0));
        o.scale(0.1, 1.0);
        assert_eq!(tip(&o), Pt::new(-16.0, 140.0));
        o.set_style(shape(CalloutShape::Rounded));
        assert!(tip(&o).y > 180.0);
    }

    fn callout(style: Style) -> Object {
        Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Callout {
                rect: Rect::from_xywh(0.0, 0.0, 200.0, 100.0),
                tail: Pt::new(300.0, 250.0),
                text: String::new(),
                extra_tails: Vec::new(),
            },
            style,
        }
    }

    fn pointers(o: &Object) -> Vec<Pt> {
        o.pointers()
    }

    /// A callout drawn with `tails` pointers: at 300, 250 and, mirrored, at
    /// -100, 250.
    fn pointing(callout_shape: CalloutShape, tails: u8) -> Style {
        Style {
            callout: callout_shape,
            callout_tails: tails,
            ..Style::default()
        }
    }

    /// The second pointer of a two-pointer style was mirrored from the first
    /// each time it was drawn: it moved with the box and with the first one.
    #[test]
    fn the_second_pointer_stays_where_it_points() {
        let two = pointing(CalloutShape::Rounded, 2);
        let (first, second) = (Pt::new(300.0, 250.0), Pt::new(-100.0, 250.0));
        let mut o = callout(two.clone());
        assert_eq!(pointers(&o), [first, second]);
        o.drag_handle(HandleId::Rect(Handle::Right), Pt::new(260.0, 50.0));
        assert_eq!(pointers(&o), [first, second], "resized");
        let mut o = callout(two.clone());
        o.drag_handle(HandleId::Tail, Pt::new(320.0, 200.0));
        assert_eq!(pointers(&o), [Pt::new(320.0, 200.0), second], "pointed");
        let mut o = callout(two.clone());
        o.drag_handle(HandleId::MoveBox, Pt::new(150.0, 30.0));
        assert_eq!(pointers(&o), [first, second], "box moved");
        // The whole callout takes both along, stored or not.
        let d = Pt::new(15.0, -5.0);
        for mut o in [o, callout(two.clone())] {
            o.translate(d);
            assert_eq!(pointers(&o), [first + d, second + d], "moved");
        }
        // Made an arrow, resized and made a bubble again.
        let mut o = callout(two.clone());
        o.set_style(pointing(CalloutShape::Arrow, 2));
        o.drag_handle(HandleId::Rect(Handle::Right), Pt::new(260.0, 50.0));
        o.set_style(two);
        assert_eq!(pointers(&o), [first, second], "an arrow in between");
    }

    #[test]
    fn a_one_pointer_style_removes_a_moved_second_pointer() {
        let two = pointing(CalloutShape::Rounded, 2);
        let one = pointing(CalloutShape::Pill, 1);
        let first = Pt::new(300.0, 250.0);
        let mut moved = callout(two.clone());
        moved.drag_handle(HandleId::TailN(0), Pt::new(-20.0, 180.0));
        let mut o = moved.clone();
        o.set_style(one.clone());
        assert_eq!(pointers(&o), [first]);
        // By way of an arrow, which keeps the pointers it does not show.
        for tails in [1, 2] {
            let mut o = moved.clone();
            o.set_style(pointing(CalloutShape::Arrow, tails));
            o.set_style(one.clone());
            assert_eq!(pointers(&o), [first], "arrow of {tails}");
        }
        // Another style of two leaves it; so does one of a single pointer on
        // a callout that had a single one and was given more.
        moved.set_style(Style {
            shadow: true,
            ..two.clone()
        });
        assert_eq!(pointers(&moved), [first, Pt::new(-20.0, 180.0)]);
        let mut o = callout(pointing(CalloutShape::Rounded, 1));
        o.drag_handle(HandleId::AddTail, Pt::new(-20.0, 180.0));
        o.set_style(one.clone());
        assert_eq!(pointers(&o), [first, Pt::new(-20.0, 180.0)]);
        // One of three dropped into the box: the two left are still those of
        // a style of two.
        let mut o = callout(two);
        o.drag_handle(HandleId::AddTail, Pt::new(100.0, 50.0));
        assert!(o.drop_pointer_if_inside(HandleId::TailN(1)));
        assert_eq!(pointers(&o).len(), 2);
        o.set_style(one);
        assert_eq!(pointers(&o), [first]);
    }

    #[test]
    fn a_removed_second_pointer_stays_away() {
        let mut o = callout(Style {
            callout_tails: 2,
            ..Style::default()
        });
        assert_eq!(pointers(&o).len(), 2);
        o.drag_handle(HandleId::TailN(0), Pt::new(100.0, 50.0));
        assert!(o.drop_pointer_if_inside(HandleId::TailN(0)));
        assert_eq!(pointers(&o), [Pt::new(300.0, 250.0)]);
    }

    #[test]
    fn an_arrow_callout_remembers_where_it_pointed() {
        let as_shape = |callout, tails| Style {
            callout,
            callout_tails: tails,
            ..Style::default()
        };
        for tails in [1, 2] {
            let bubble = as_shape(CalloutShape::Rounded, tails);
            let mut o = callout(bubble.clone());
            let before = pointers(&o);
            o.set_style(as_shape(CalloutShape::Arrow, tails));
            assert_eq!(pointers(&o).len(), 1);
            o.translate(Pt::new(10.0, 5.0));
            o.set_style(bubble);
            let moved: Vec<_> = before.iter().map(|p| *p + Pt::new(10.0, 5.0)).collect();
            assert_eq!(pointers(&o), moved);
        }
        // With further pointers of its own; then with the arrow drawn out
        // over the old tip, which would not show inside the box.
        let bubble = as_shape(CalloutShape::Rounded, 1);
        let mut o = callout(bubble.clone());
        if let ObjectKind::Callout { extra_tails, .. } = &mut o.kind {
            extra_tails.push(Pt::new(-50.0, -60.0));
        }
        let before = pointers(&o);
        o.set_style(as_shape(CalloutShape::Arrow, 1));
        o.set_style(bubble.clone());
        assert_eq!(pointers(&o), before);
        let mut o = callout(bubble.clone());
        o.set_style(as_shape(CalloutShape::Arrow, 1));
        if let ObjectKind::Callout { rect, .. } = &mut o.kind {
            *rect = Rect::from_xywh(0.0, 0.0, 400.0, 300.0);
        }
        o.set_style(bubble);
        assert_eq!(pointers(&o).len(), 1);
        assert!(pointers(&o)[0].y > 300.0);
    }

    #[test]
    fn a_callout_is_hit_on_its_box_and_pointer_only() {
        // Box at the top left, pointer down to the right.
        let o = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Callout {
                rect: Rect::from_xywh(0.0, 0.0, 200.0, 100.0),
                tail: Pt::new(300.0, 250.0),
                text: String::new(),
                extra_tails: Vec::new(),
            },
            style: Style {
                callout: CalloutShape::Rounded,
                pointer: PointerStyle::Wedge,
                callout_tails: 1,
                ..Style::default()
            },
        };
        assert!(o.hit_test(Pt::new(100.0, 50.0), 2.0), "box");
        assert!(o.hit_test(Pt::new(200.0, 150.0), 2.0), "pointer");
        assert!(o.hit_test(Pt::new(299.0, 249.0), 2.0), "tip");
        // Inside the bounding box but beside the pointer.
        assert!(o.bounds().contains(Pt::new(60.0, 220.0)));
        assert!(!o.hit_test(Pt::new(60.0, 220.0), 2.0), "below the box");
        assert!(!o.hit_test(Pt::new(280.0, 60.0), 2.0), "right of the box");
    }

    #[test]
    fn pen_resize_scales_points() {
        let mut o = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Pen {
                points: vec![Pt::new(0.0, 0.0), Pt::new(10.0, 10.0)],
            },
            style: Style {
                width: 0.0,
                ..Style::default()
            },
        };
        o.drag_handle(HandleId::Rect(Handle::BottomRight), Pt::new(20.0, 20.0));
        let ObjectKind::Pen { points } = &o.kind else {
            panic!("not a pen")
        };
        assert_eq!(points[1], Pt::new(20.0, 20.0));
    }

    #[test]
    fn a_polygon_spotlight_is_picked_on_its_outline_and_turns_over() {
        let corners = [
            Pt::new(100.0, 100.0),
            Pt::new(300.0, 100.0),
            Pt::new(100.0, 300.0),
        ];
        let mut o = Object {
            id: 1,
            cut: false,
            kind: Object::polygon_spotlight(&corners),
            style: Style {
                shape: ShapeKind::Polygon,
                width: 0.0,
                ..Default::default()
            },
        };
        assert!(o.hit_test(Pt::new(200.0, 200.0), 4.0), "on the slope");
        assert!(!o.hit_test(Pt::new(150.0, 150.0), 4.0), "inside");
        assert!(
            !o.hit_test(Pt::new(300.0, 300.0), 4.0),
            "beside it, in its box"
        );
        // A thick outline is picked on all of it.
        o.style.width = 40.0;
        o.style.stroke = crate::style::Color::RED;
        assert!(o.hit_test(Pt::new(208.0, 208.0), 1.0), "its outer side");
        assert!(o.hit_test(Pt::new(130.0, 200.0), 1.0), "its inner side");
        assert!(!o.hit_test(Pt::new(150.0, 170.0), 1.0), "inside it");
        // The right side dragged past the left one.
        o.set_frame(Rect::new(Pt::new(100.0, 100.0), Pt::new(0.0, 300.0)));
        let ObjectKind::Spotlight { rect, corners } = &o.kind else {
            panic!("{:?}", o.kind);
        };
        let turned = [
            Pt::new(100.0, 100.0),
            Pt::new(0.0, 100.0),
            Pt::new(100.0, 300.0),
        ];
        assert_eq!(Object::polygon_corners(*rect, corners), turned);
    }
}
