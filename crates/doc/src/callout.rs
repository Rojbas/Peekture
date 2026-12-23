//! What a callout is made of: its box, its pointers and where its text goes.
//! The renderer draws these parts and the hit test picks them, so what you
//! click is what you see.

use crate::object::{Object, in_polygon, rounded_box_distance, shape_distance};
use crate::style::{CalloutShape, ShapeKind, Style};
use peekture_geom::{Pt, Rect, bounds_of, distance_to_segment};
use std::f32::consts::TAU;

/// How a callout shape points at something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalloutTail {
    /// Pointers from the middle of the box, as [`crate::PointerStyle`] says.
    Wedge,
    /// Wedges from the corner nearest to their tips.
    Corner,
    /// Rows of shrinking bubbles.
    Bubbles,
    /// The box itself is an arrow towards the tip.
    Direction,
    /// It does not point.
    None,
}

/// A piece of a callout. The pieces overlap and show as one shape.
#[derive(Clone, Debug, PartialEq)]
pub enum CalloutPart {
    /// A box with corners of this radius (0: square ones).
    Box(Rect, f32),
    Oval(Rect),
    Polygon(Vec<Pt>),
}

impl CalloutShape {
    /// Every shape, in the order the Shape list shows them, four in a row.
    pub const ALL: [CalloutShape; 23] = [
        CalloutShape::Pill,
        CalloutShape::Corner,
        CalloutShape::Cloud,
        CalloutShape::CloudThought,
        CalloutShape::ArrowPointer,
        CalloutShape::RoundArrow,
        CalloutShape::SoftArrow,
        CalloutShape::TaperedNotchedArrow,
        CalloutShape::TaperedArrow,
        CalloutShape::DoubleArrow,
        CalloutShape::NotchedArrow,
        CalloutShape::Arrow,
        CalloutShape::Rectangle,
        CalloutShape::Rounded,
        CalloutShape::Oval,
        CalloutShape::RoundedBox,
        CalloutShape::RectangleBox,
        CalloutShape::OvalBox,
        CalloutShape::CloudBox,
        CalloutShape::Page,
        CalloutShape::Burst,
        CalloutShape::OvalThought,
        CalloutShape::Whisper,
    ];

    pub fn name(self) -> &'static str {
        match self {
            CalloutShape::Rounded => "Rounded Bubble",
            CalloutShape::Rectangle => "Square Bubble",
            CalloutShape::Oval => "Oval Bubble",
            CalloutShape::Pill => "Pill Bubble",
            CalloutShape::Corner => "Corner Pointer",
            CalloutShape::ArrowPointer => "Box with Arrow",
            CalloutShape::Whisper => "Whisper",
            CalloutShape::Cloud => "Cloud Bubble",
            CalloutShape::CloudThought => "Thought Cloud",
            CalloutShape::OvalThought => "Thought Oval",
            CalloutShape::Arrow => "Arrow",
            CalloutShape::NotchedArrow => "Notched Arrow",
            CalloutShape::TaperedArrow => "Tapered Arrow",
            CalloutShape::TaperedNotchedArrow => "Tapered Notched Arrow",
            CalloutShape::SoftArrow => "Soft Arrow",
            CalloutShape::RoundArrow => "Round-Ended Arrow",
            CalloutShape::DoubleArrow => "Double Arrow",
            CalloutShape::RoundedBox => "Rounded Rectangle",
            CalloutShape::RectangleBox => "Rectangle",
            CalloutShape::OvalBox => "Ellipse",
            CalloutShape::CloudBox => "Cloud",
            CalloutShape::Page => "Folded Page",
            CalloutShape::Burst => "Burst",
        }
    }

    pub fn tail(self) -> CalloutTail {
        match self {
            CalloutShape::Rounded
            | CalloutShape::Rectangle
            | CalloutShape::Oval
            | CalloutShape::Pill
            | CalloutShape::ArrowPointer
            | CalloutShape::Whisper
            | CalloutShape::Cloud => CalloutTail::Wedge,
            CalloutShape::Corner => CalloutTail::Corner,
            CalloutShape::CloudThought | CalloutShape::OvalThought => CalloutTail::Bubbles,
            CalloutShape::Arrow
            | CalloutShape::NotchedArrow
            | CalloutShape::TaperedArrow
            | CalloutShape::TaperedNotchedArrow
            | CalloutShape::SoftArrow
            | CalloutShape::RoundArrow
            | CalloutShape::DoubleArrow => CalloutTail::Direction,
            CalloutShape::RoundedBox
            | CalloutShape::RectangleBox
            | CalloutShape::OvalBox
            | CalloutShape::CloudBox
            | CalloutShape::Page
            | CalloutShape::Burst => CalloutTail::None,
        }
    }

    /// Whether its box is drawn as an oval.
    fn is_round(self) -> bool {
        matches!(
            self,
            CalloutShape::Oval
                | CalloutShape::Whisper
                | CalloutShape::OvalThought
                | CalloutShape::OvalBox
        )
    }
}

/// A cloud with a flat bottom, clockwise from its lower left: points, and how
/// far the outline bulges on its way to the next one, as a part of the way.
const CLOUD: [(f32, f32, f32); 5] = [
    (0.18, 1.0, 0.42),
    (0.17, 0.46, 0.62),
    (0.58, 0.3, 0.42),
    (0.82, 0.5, 0.45),
    (0.82, 1.0, 0.0),
];
/// A cloud with bumps all round.
const LOOSE_CLOUD: [(f32, f32, f32); 9] = [
    (0.08, 0.58, 0.45),
    (0.13, 0.24, 0.42),
    (0.38, 0.1, 0.35),
    (0.68, 0.14, 0.42),
    (0.9, 0.36, 0.4),
    (0.91, 0.66, 0.42),
    (0.72, 0.9, 0.35),
    (0.44, 0.88, 0.4),
    (0.19, 0.84, 0.42),
];
/// The points of a burst, each this far out, with `BURST_INNER` between.
const BURST: [f32; 13] = [
    1.0, 0.8, 0.93, 0.82, 1.0, 0.78, 0.96, 0.84, 0.99, 0.8, 0.9, 0.82, 0.94,
];
const BURST_INNER: f32 = 0.64;

/// Everything a callout with box `rect` and pointer tips `tails` is made of,
/// except line-and-arrowhead pointers ([`crate::PointerStyle::Arrow`]).
pub fn callout_parts(rect: Rect, tails: &[Pt], s: &Style) -> Vec<CalloutPart> {
    let r = rect.normalized();
    let mut parts = vec![body(r, tails, s)];
    parts.extend(pointers(r, tails, s));
    parts
}

fn body(r: Rect, tails: &[Pt], s: &Style) -> CalloutPart {
    let short = r.width().min(r.height());
    match s.callout {
        CalloutShape::Rounded | CalloutShape::ArrowPointer | CalloutShape::RoundedBox => {
            CalloutPart::Box(r, (short * 0.2).min(18.0))
        }
        CalloutShape::Rectangle | CalloutShape::RectangleBox => CalloutPart::Box(r, 0.0),
        CalloutShape::Corner => {
            // Narrower at the bottom, with soft corners.
            let slant = short * 0.05;
            let corners = [
                r.min,
                Pt::new(r.max.x, r.min.y),
                Pt::new(r.max.x - slant, r.max.y),
                Pt::new(r.min.x + slant, r.max.y),
            ];
            CalloutPart::Polygon(soften(&corners, short * 0.08))
        }
        CalloutShape::Pill => CalloutPart::Box(r, short * 0.5),
        CalloutShape::Oval
        | CalloutShape::Whisper
        | CalloutShape::OvalThought
        | CalloutShape::OvalBox => CalloutPart::Oval(r),
        CalloutShape::Cloud | CalloutShape::CloudThought => {
            CalloutPart::Polygon(stretch(puffs(&CLOUD), r))
        }
        CalloutShape::CloudBox => CalloutPart::Polygon(stretch(puffs(&LOOSE_CLOUD), r)),
        CalloutShape::Burst => {
            let steps = BURST.len() as f32 * 2.0;
            let star = BURST.iter().enumerate();
            let points = star.flat_map(|(i, out)| {
                [(0.0, *out), (1.0, BURST_INNER)].map(|(k, reach)| {
                    let (sin, cos) = ((i as f32 * 2.0 + k) / steps * TAU).sin_cos();
                    Pt::new(sin * reach, -cos * reach)
                })
            });
            CalloutPart::Polygon(stretch(points.collect(), r))
        }
        CalloutShape::Page => {
            let f = fold_size(r, s);
            CalloutPart::Polygon(vec![
                Pt::new(r.min.x + f, r.min.y),
                Pt::new(r.max.x, r.min.y),
                r.max,
                Pt::new(r.min.x, r.max.y),
                Pt::new(r.min.x, r.min.y + f),
            ])
        }
        CalloutShape::Arrow
        | CalloutShape::NotchedArrow
        | CalloutShape::TaperedArrow
        | CalloutShape::TaperedNotchedArrow
        | CalloutShape::SoftArrow
        | CalloutShape::RoundArrow
        | CalloutShape::DoubleArrow => CalloutPart::Polygon(arrow(r, tails, s.callout)),
    }
}

/// Half the height of an arrow's shaft at its back and at its head, as
/// parts of the box's height.
fn shaft(shape: CalloutShape) -> (f32, f32) {
    match shape {
        CalloutShape::TaperedArrow | CalloutShape::TaperedNotchedArrow => (0.4, 0.28),
        CalloutShape::SoftArrow => (0.34, 0.29),
        _ => (0.32, 0.32),
    }
}

/// The outline of an arrow shape: all of it is in the box.
fn arrow(r: Rect, tails: &[Pt], shape: CalloutShape) -> Vec<Pt> {
    let a = Along::new(r, tails);
    let h = a.head(shape);
    let e = 1.0 - h;
    let (back, neck) = shaft(shape);
    let head = [(e, -neck), (e, -0.5), (1.0, 0.0), (e, 0.5), (e, neck)];
    let mut points: Vec<(f32, f32)> = Vec::new();
    match shape {
        CalloutShape::DoubleArrow => {
            points.extend([(0.0, 0.0), (h, -0.5), (h, -back)]);
            points.extend(head);
            points.extend([(h, back), (h, 0.5)]);
        }
        CalloutShape::RoundArrow => {
            // The round end, from below up to the top, then the head.
            const STEPS: usize = 10;
            let long = a.round_end(back);
            points.extend((0..=STEPS).map(|i| {
                let (sin, cos) = (i as f32 / STEPS as f32 * TAU / 2.0).sin_cos();
                (long * (1.0 - sin), cos * back)
            }));
            points.extend(head);
        }
        _ => {
            points.push((0.0, -back));
            points.extend(head);
            points.push((0.0, back));
            if matches!(
                shape,
                CalloutShape::NotchedArrow | CalloutShape::TaperedNotchedArrow
            ) {
                points.push((a.notch(), 0.0));
            }
        }
    }
    let points: Vec<Pt> = points.iter().map(|&(x, y)| a.at(x, y)).collect();
    match shape {
        CalloutShape::SoftArrow | CalloutShape::RoundArrow => {
            soften(&points, r.width().min(r.height()) * 0.05)
        }
        _ => points,
    }
}

/// `points` with every corner rounded, at most `radius` along its edges.
fn soften(points: &[Pt], radius: f32) -> Vec<Pt> {
    let next = points.iter().cycle().skip(1);
    let before = points.iter().cycle().skip(points.len().saturating_sub(1));
    let mut out = Vec::with_capacity(points.len() * 5);
    for ((p, q), o) in points.iter().zip(next).zip(before) {
        let toward = |to: Pt| {
            let d = to - *p;
            *p + d.normalized() * radius.min(d.length() * 0.5)
        };
        let (from, to) = (toward(*o), toward(*q));
        out.extend([0.0, 0.25, 0.5, 0.75, 1.0].map(|k| from.lerp(*p, k).lerp(p.lerp(to, k), k)));
    }
    out
}

/// The outline through `points` (see [`CLOUD`]).
fn puffs(points: &[(f32, f32, f32)]) -> Vec<Pt> {
    const STEPS: usize = 10;
    let next = points.iter().cycle().skip(1);
    points
        .iter()
        .zip(next)
        .flat_map(|(&(x, y, bulge), &(to_x, to_y, _))| {
            let p = Pt::new(x, y);
            let d = Pt::new(to_x, to_y) - p;
            let out = Pt::new(d.y, -d.x) * bulge;
            (0..STEPS).map(move |i| {
                let (sin, cos) = (i as f32 / STEPS as f32 * TAU / 2.0).sin_cos();
                p + d * ((1.0 - cos) * 0.5) + out * sin
            })
        })
        .collect()
}

/// `points` stretched to fill `r`.
fn stretch(mut points: Vec<Pt>, r: Rect) -> Vec<Pt> {
    let b = bounds_of(&points);
    let (kx, ky) = (r.width() / b.width(), r.height() / b.height());
    for p in &mut points {
        *p = Pt::new(
            r.min.x + (p.x - b.min.x) * kx,
            r.min.y + (p.y - b.min.y) * ky,
        );
    }
    points
}

/// The box of an arrow shape along the way it points: to the side facing
/// the first tip.
struct Along {
    r: Rect,
    level: bool,
    sign: f32,
}

impl Along {
    fn new(r: Rect, tails: &[Pt]) -> Self {
        let d = tails.first().map_or(Pt::ZERO, |t| *t - r.center());
        let level = d.x.abs() >= d.y.abs();
        let forward = if level { d.x >= 0.0 } else { d.y >= 0.0 };
        Self {
            r,
            level,
            sign: if forward { 1.0 } else { -1.0 },
        }
    }

    /// `x` from 0 at the back to 1 at the front, `y` from -0.5 to 0.5 across.
    fn at(&self, x: f32, y: f32) -> Pt {
        let c = self.r.center();
        let x = (x - 0.5) * self.sign;
        if self.level {
            Pt::new(c.x + x * self.r.width(), c.y + y * self.r.height())
        } else {
            Pt::new(c.x + y * self.r.width(), c.y + x * self.r.height())
        }
    }

    /// The length and the height of the arrow.
    fn size(&self) -> (f32, f32) {
        if self.level {
            (self.r.width(), self.r.height())
        } else {
            (self.r.height(), self.r.width())
        }
    }

    /// How long the head is, as a part of the length.
    fn head(&self, shape: CalloutShape) -> f32 {
        let (long, across) = self.size();
        // Two heads leave some of the shaft between them.
        let most = if shape == CalloutShape::DoubleArrow {
            0.34
        } else {
            0.42
        };
        (across * 0.55 / long.max(1.0)).min(most)
    }

    /// How deep the notch in the back is, as a part of the length.
    fn notch(&self) -> f32 {
        self.head(CalloutShape::NotchedArrow) * 0.3
    }

    /// How long a round back end is, on a shaft `half` high.
    fn round_end(&self, half: f32) -> f32 {
        let (long, across) = self.size();
        (across * half / long.max(1.0)).min(0.3)
    }
}

/// The way an arrow shape with box `rect` points: right, left, down or up,
/// as a vector one long.
pub(crate) fn facing(rect: Rect, tail: Pt) -> Pt {
    let a = Along::new(rect.normalized(), &[tail]);
    if a.level {
        Pt::new(a.sign, 0.0)
    } else {
        Pt::new(0.0, a.sign)
    }
}

/// How far ahead of an arrow's point its tip is.
pub const TIP_AHEAD: f32 = 18.0;

/// The tip that makes an arrow shape with box `rect` point `way`. The handle
/// that turns it is there, a little ahead of its point.
pub fn callout_tip(rect: Rect, way: Pt) -> Pt {
    let r = rect.normalized();
    let ahead = Pt::new(r.width() * 0.5 + TIP_AHEAD, r.height() * 0.5 + TIP_AHEAD);
    r.center() + Pt::new(way.x * ahead.x, way.y * ahead.y)
}

fn pointers(r: Rect, tails: &[Pt], s: &Style) -> Vec<CalloutPart> {
    let c = r.center();
    let short = r.width().min(r.height());
    let half = (short * 0.18).max(6.0);
    let outside = tails.iter().copied().filter(|t| !r.contains(*t));
    match s.callout.tail() {
        CalloutTail::Wedge if !s.has_arrow_pointer() => outside
            .map(|t| {
                let n = (t - c).normalized().perp() * half;
                CalloutPart::Polygon(vec![c + n, t, c - n])
            })
            .collect(),
        CalloutTail::Corner => outside
            .map(|t| {
                let right = t.x >= c.x;
                let below = t.y >= c.y;
                let corner = Pt::new(
                    if right { r.max.x } else { r.min.x },
                    if below { r.max.y } else { r.min.y },
                );
                // From the edge above or below, close to the corner.
                let inward = if right { -r.width() } else { r.width() };
                let from = corner + Pt::new(inward * 0.16, 0.0);
                let wide = (half * 2.0).min(r.width() * 0.3) * inward.signum();
                CalloutPart::Polygon(vec![from, t, from + Pt::new(wide, 0.0)])
            })
            .collect(),
        CalloutTail::Bubbles => outside
            .flat_map(|t| {
                let d = t - c;
                let (hx, hy) = (r.width() * 0.5, r.height() * 0.5);
                // Where the way to the tip leaves the box (a cloud is flat
                // below) or the oval, as a part of that way.
                let out = if s.callout == CalloutShape::CloudThought && d.y > 0.0 {
                    (hx / d.x.abs()).min(hy / d.y.abs())
                } else {
                    1.0 / Pt::new(d.x / hx.max(0.5), d.y / hy.max(0.5)).length()
                };
                let edge = c + d * out.min(1.0);
                let size = short * 0.11;
                [(0.22, 1.0), (0.62, 0.65), (1.0, 0.4)].map(|(k, part)| {
                    let radius = (size * part).max(2.0);
                    CalloutPart::Oval(Rect::from_center(edge.lerp(t, k), radius, radius))
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// What the box and the pointers of a callout cover.
pub(crate) fn callout_bounds(rect: Rect, tails: &[Pt], s: &Style) -> Rect {
    let r = rect.normalized();
    // Nothing is drawn at the tip an arrow shape is turned towards.
    let shown = if s.callout.tail() == CalloutTail::Direction {
        &[]
    } else {
        tails
    };
    let b = shown.iter().fold(r, |b, t| b.union(&Rect::new(*t, *t)));
    // The bubbles at a tip reach round it.
    pointers(r, tails, s)
        .iter()
        .fold(b, |b, part| b.union(&part.bounds()))
}

/// `r` less `pad` on each side, but never less than half of it: a flat box
/// has no room for the padding and still shows its text.
fn inset(r: Rect, pad: f32) -> Rect {
    let (x, y) = (pad.min(r.width() * 0.25), pad.min(r.height() * 0.25));
    Rect::new(
        Pt::new(r.min.x + x, r.min.y + y),
        Pt::new(r.max.x - x, r.max.y - y),
    )
}

/// Where a callout's text goes: never over a fold or past a slanted edge.
pub fn callout_text_rect(rect: Rect, tails: &[Pt], s: &Style) -> Rect {
    let r = rect.normalized();
    let c = r.center();
    // The part of the half sides a box in the middle may take.
    let middle = |k: f32| Rect::from_center(c, r.width() * 0.5 * k, r.height() * 0.5 * k);
    let pad = 8.0 + s.width * 0.5;
    match s.callout {
        shape if shape.is_round() => middle(0.7),
        CalloutShape::Cloud | CalloutShape::CloudThought => Rect::from_xywh(
            r.min.x + r.width() * 0.2,
            r.min.y + r.height() * 0.34,
            r.width() * 0.54,
            r.height() * 0.62,
        ),
        CalloutShape::CloudBox => middle(0.7),
        CalloutShape::Burst => middle(0.5),
        shape if shape.tail() == CalloutTail::Direction => {
            let a = Along::new(r, tails);
            let h = a.head(shape);
            let (back, across) = shaft(shape);
            // As far into a point as it is that wide.
            let into = h * 2.0 * across;
            let from = match shape {
                CalloutShape::DoubleArrow => into,
                CalloutShape::RoundArrow => a.round_end(back),
                CalloutShape::NotchedArrow | CalloutShape::TaperedNotchedArrow => a.notch(),
                _ => 0.0,
            };
            let room = Rect::from_points(a.at(from, -across), a.at(1.0 - into, across));
            // The shaft is low already: less padding.
            inset(room, 3.0 + s.width * 0.5)
        }
        CalloutShape::Page => {
            // Below the fold, which is padding enough above the text.
            let mut room = inset(r, pad);
            room.min.y = room.min.y.max(r.min.y + fold_size(r, s));
            room
        }
        _ => inset(r, pad),
    }
}

/// How large the folded corner of a [`CalloutShape::Page`] is.
fn fold_size(r: Rect, s: &Style) -> f32 {
    r.width().min(r.height()) * s.fold.clamp(MIN_FOLD, MAX_FOLD)
}

/// The range of [`Style::fold`].
pub const MIN_FOLD: f32 = 0.1;
pub const MAX_FOLD: f32 = 0.45;

/// The turned-over corner of a folded page: its two ends on the page's
/// edges, with the corner it now lies on between them.
pub fn callout_fold(rect: Rect, s: &Style) -> Option<[Pt; 3]> {
    if s.callout != CalloutShape::Page {
        return None;
    }
    let r = rect.normalized();
    let f = fold_size(r, s);
    Some([
        Pt::new(r.min.x, r.min.y + f),
        Pt::new(r.min.x + f, r.min.y + f),
        Pt::new(r.min.x + f, r.min.y),
    ])
}

/// The fold setting that brings the page's corner down to `p`.
pub(crate) fn fold_at(rect: Rect, p: Pt) -> f32 {
    let r = rect.normalized();
    let short = r.width().min(r.height()).max(1.0);
    let d = p - r.min;
    ((d.x + d.y) * 0.5 / short).clamp(MIN_FOLD, MAX_FOLD)
}

impl CalloutPart {
    fn bounds(&self) -> Rect {
        match self {
            CalloutPart::Box(r, _) | CalloutPart::Oval(r) => *r,
            CalloutPart::Polygon(points) => bounds_of(points),
        }
    }

    fn hit(&self, p: Pt, tol: f32) -> bool {
        match self {
            CalloutPart::Box(r, radius) => rounded_box_distance(*r, *radius, p) <= tol,
            CalloutPart::Oval(r) => shape_distance(*r, ShapeKind::Ellipse, p) <= tol,
            CalloutPart::Polygon(points) => in_polygon(p, points, tol),
        }
    }
}

/// Whether `p` is on a callout: its box or one of its pointers, not the
/// empty corners of the bounding box around them.
pub(crate) fn callout_hit(rect: Rect, tails: &[Pt], s: &Style, p: Pt, tol: f32) -> bool {
    let r = rect.normalized();
    // The outline is outside the parts.
    let reach = tol + if s.stroke.a > 0 { s.width } else { 0.0 };
    if callout_parts(r, tails, s).iter().any(|c| c.hit(p, reach)) {
        return true;
    }
    if !s.has_arrow_pointer() {
        return false;
    }
    // A thin arrow from the box to the tip, three line widths across at its head.
    let half = Object::callout_arrow_width(r) * 1.8 + tol;
    tails
        .iter()
        .filter(|t| !r.contains(**t))
        .any(|t| distance_to_segment(p, r.center(), *t) <= half)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(callout: CalloutShape) -> Style {
        Style {
            callout,
            width: 4.0,
            ..Style::default()
        }
    }

    #[test]
    fn every_shape_is_listed_once() {
        let mut names: Vec<_> = CalloutShape::ALL.iter().map(|k| k.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), CalloutShape::ALL.len());
        // `Burst` is the last one declared.
        assert_eq!(names.len(), CalloutShape::Burst as usize + 1);
    }

    /// Whichever way it points: the text's box is on the shape, the bounds
    /// hold every part, and the box of a shape that does not point is all
    /// there is of it.
    #[test]
    fn text_is_inside_every_shape_and_the_bounds_hold_it() {
        let r = Rect::from_xywh(200.0, 200.0, 240.0, 120.0);
        for k in CalloutShape::ALL {
            let s = style(k);
            for tail in [(40.0, 260.0), (900.0, 280.0), (300.0, 20.0), (210.0, 900.0)] {
                let tail = Pt::new(tail.0, tail.1);
                let tails = Object::callout_tails(&r, tail, &[], &s);
                let t = callout_text_rect(r, &tails, &s);
                assert!(t.width() > 60.0 && t.height() > 30.0, "{k:?}: {t:?}");
                // A pill's text may run into its round ends, as it always has.
                let corners = t.handles().into_iter().filter(|_| k != CalloutShape::Pill);
                for (_, p) in corners {
                    assert!(callout_hit(r, &tails, &s, p, 0.0), "{k:?} {tail:?}: {p:?}");
                }
                let b = callout_bounds(r, &tails, &s).expand(0.01);
                for part in callout_parts(r, &tails, &s) {
                    let q = part.bounds();
                    assert!(b.contains(q.min) && b.contains(q.max), "{k:?} {tail:?}");
                }
                let points = !matches!(k.tail(), CalloutTail::None | CalloutTail::Direction);
                assert_eq!(b.contains(tail), points, "{k:?} {tail:?}");
            }
        }
    }

    /// A box too flat for the padding has room for text all the same, and
    /// the largest fold is kept clear of it.
    #[test]
    fn a_flat_or_folded_box_keeps_its_text_in_place() {
        for k in CalloutShape::ALL {
            for (w, h) in [(200.0, 3.0), (3.0, 200.0), (0.0, 0.0), (30.0, 18.0)] {
                let r = Rect::from_xywh(10.0, 10.0, w, h);
                let t = callout_text_rect(r, &[Pt::new(90.0, 11.0)], &style(k));
                assert!(t.width() >= 0.0 && t.height() >= 0.0, "{k:?}: {t:?}");
            }
        }
        let s = Style {
            fold: MAX_FOLD,
            ..style(CalloutShape::Page)
        };
        let r = Rect::from_xywh(0.0, 0.0, 200.0, 100.0);
        let [side, _, _] = callout_fold(r, &s).unwrap();
        assert!(callout_text_rect(r, &[], &s).min.y >= side.y);
        // A small page has room for a line below its fold.
        let small = Rect::from_xywh(0.0, 0.0, 86.0, 50.0);
        let t = callout_text_rect(small, &[], &style(CalloutShape::Page));
        assert!(t.height() >= 26.0, "{t:?}");
    }

    /// An arrow fills its box and points to the side its tip is on, and files
    /// with a shape there no longer is still open.
    #[test]
    fn an_arrow_points_where_it_faces() {
        let r = Rect::from_xywh(100.0, 100.0, 200.0, 80.0);
        for k in CalloutShape::ALL {
            if k.tail() != CalloutTail::Direction {
                continue;
            }
            for way in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                let way = Pt::new(way.0, way.1);
                let tip = callout_tip(r, way);
                assert_eq!(facing(r, tip), way);
                let parts = callout_parts(r, &[tip], &style(k));
                let [CalloutPart::Polygon(points)] = &parts[..] else {
                    panic!("{k:?}: {parts:?}");
                };
                let b = bounds_of(points);
                assert!((b.width() - 200.0).abs() < 8.0 && (b.height() - 80.0).abs() < 8.0);
                // Only the point itself reaches the side it faces.
                let c = r.center();
                let half = (way.x * 100.0 + way.y * 40.0).abs();
                let far = |p: &&Pt| (p.x - c.x) * way.x + (p.y - c.y) * way.y > half - 6.0;
                let off = |p: &Pt| ((p.x - c.x) * way.y + (p.y - c.y) * way.x).abs();
                assert!(points.iter().filter(far).count() > 0, "{k:?} {way:?}");
                assert!(
                    points.iter().filter(far).all(|p| off(p) < 12.0),
                    "{k:?} {way:?}"
                );
            }
        }
        for (old, new) in [
            ("RoundedBent", CalloutShape::Rounded),
            ("RectangleBent", CalloutShape::Rectangle),
            ("RoundedThought", CalloutShape::OvalThought),
            ("PointedBox", CalloutShape::Arrow),
            ("Shout", CalloutShape::Burst),
        ] {
            let read: Result<CalloutShape, _> = serde_json::from_str(&format!("\"{old}\""));
            assert_eq!(read.ok(), Some(new), "{old}");
        }
    }

    /// The empty corners round an oval, a cloud or a burst belong to what
    /// is under the callout.
    #[test]
    fn a_round_callout_is_not_hit_in_its_empty_corners() {
        let r = Rect::from_xywh(0.0, 0.0, 200.0, 100.0);
        for (k, hit) in [
            (CalloutShape::RectangleBox, true),
            (CalloutShape::OvalBox, false),
            (CalloutShape::CloudBox, false),
            (CalloutShape::Burst, false),
        ] {
            assert_eq!(
                callout_hit(r, &[], &style(k), Pt::new(4.0, 4.0), 2.0),
                hit,
                "{k:?}"
            );
        }
    }
}
