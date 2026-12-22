//! What a callout is made of: its box, its pointers and where its text goes.
//! The renderer draws these parts and the hit test picks them, so what you
//! click is what you see.

use crate::object::{Object, in_polygon, rounded_box_distance, shape_distance};
use crate::style::{CalloutShape, PointerStyle, ShapeKind, Style};
use peekture_geom::{Pt, Rect, bounds_of, distance_to_segment};
use std::f32::consts::TAU;

/// How a callout shape points at something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalloutTail {
    /// Pointers from the middle of the box, as [`PointerStyle`] says.
    Wedge,
    /// Curved wedges.
    Bent,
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
        CalloutShape::Rounded,
        CalloutShape::Rectangle,
        CalloutShape::Oval,
        CalloutShape::Pill,
        CalloutShape::RoundedBent,
        CalloutShape::RectangleBent,
        CalloutShape::Corner,
        CalloutShape::Whisper,
        CalloutShape::Cloud,
        CalloutShape::CloudThought,
        CalloutShape::OvalThought,
        CalloutShape::RoundedThought,
        CalloutShape::Arrow,
        CalloutShape::PointedBox,
        CalloutShape::NotchedArrow,
        CalloutShape::DoubleArrow,
        CalloutShape::RoundedBox,
        CalloutShape::RectangleBox,
        CalloutShape::OvalBox,
        CalloutShape::CloudBox,
        CalloutShape::Page,
        CalloutShape::Burst,
        CalloutShape::Shout,
    ];

    pub fn name(self) -> &'static str {
        match self {
            CalloutShape::Rounded => "Rounded Bubble",
            CalloutShape::Rectangle => "Square Bubble",
            CalloutShape::Oval => "Oval Bubble",
            CalloutShape::Pill => "Pill Bubble",
            CalloutShape::RoundedBent => "Rounded Bubble, Curved Pointer",
            CalloutShape::RectangleBent => "Square Bubble, Curved Pointer",
            CalloutShape::Corner => "Corner Pointer",
            CalloutShape::Whisper => "Whisper",
            CalloutShape::Cloud => "Cloud Bubble",
            CalloutShape::CloudThought => "Thought Cloud",
            CalloutShape::OvalThought => "Thought Oval",
            CalloutShape::RoundedThought => "Thought Box",
            CalloutShape::Arrow => "Arrow",
            CalloutShape::PointedBox => "Pointed Box",
            CalloutShape::NotchedArrow => "Notched Arrow",
            CalloutShape::DoubleArrow => "Double Arrow",
            CalloutShape::RoundedBox => "Rounded Rectangle",
            CalloutShape::RectangleBox => "Rectangle",
            CalloutShape::OvalBox => "Ellipse",
            CalloutShape::CloudBox => "Cloud",
            CalloutShape::Page => "Folded Page",
            CalloutShape::Burst => "Burst",
            CalloutShape::Shout => "Shout",
        }
    }

    pub fn tail(self) -> CalloutTail {
        match self {
            CalloutShape::Rounded
            | CalloutShape::Rectangle
            | CalloutShape::Oval
            | CalloutShape::Pill
            | CalloutShape::Whisper
            | CalloutShape::Cloud
            | CalloutShape::Shout => CalloutTail::Wedge,
            CalloutShape::RoundedBent | CalloutShape::RectangleBent => CalloutTail::Bent,
            CalloutShape::Corner => CalloutTail::Corner,
            CalloutShape::CloudThought
            | CalloutShape::OvalThought
            | CalloutShape::RoundedThought => CalloutTail::Bubbles,
            CalloutShape::Arrow
            | CalloutShape::PointedBox
            | CalloutShape::NotchedArrow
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

/// How far the bumps of a cloud and the points of a burst reach in, as a
/// part of the way to the middle.
const CLOUD_DEPTH: f32 = 0.12;
const BURST_DEPTH: f32 = 0.28;

/// Everything a callout with box `rect` and pointer tips `tails` is made of,
/// except line-and-arrowhead pointers ([`PointerStyle::Arrow`]).
pub fn callout_parts(rect: Rect, tails: &[Pt], s: &Style) -> Vec<CalloutPart> {
    let r = rect.normalized();
    let mut parts = vec![body(r, tails, s)];
    parts.extend(pointers(r, tails, s));
    parts
}

fn body(r: Rect, tails: &[Pt], s: &Style) -> CalloutPart {
    let short = r.width().min(r.height());
    match s.callout {
        CalloutShape::Rounded
        | CalloutShape::RoundedBent
        | CalloutShape::RoundedThought
        | CalloutShape::RoundedBox => CalloutPart::Box(r, (short * 0.2).min(18.0)),
        CalloutShape::Rectangle
        | CalloutShape::RectangleBent
        | CalloutShape::Corner
        | CalloutShape::RectangleBox
        | CalloutShape::Arrow => CalloutPart::Box(r, 0.0),
        CalloutShape::Pill => CalloutPart::Box(r, short * 0.5),
        CalloutShape::Oval
        | CalloutShape::Whisper
        | CalloutShape::OvalThought
        | CalloutShape::OvalBox => CalloutPart::Oval(r),
        CalloutShape::Cloud | CalloutShape::CloudThought | CalloutShape::CloudBox => {
            const BUMPS: usize = 10;
            const STEPS: usize = BUMPS * 8;
            CalloutPart::Polygon(around(r, STEPS, |i| {
                let bump = (i as f32 / STEPS as f32 * TAU * BUMPS as f32 / 2.0).sin();
                1.0 - CLOUD_DEPTH + CLOUD_DEPTH * bump.abs()
            }))
        }
        CalloutShape::Burst | CalloutShape::Shout => {
            // Long and shorter points in turn, so it does not look like a cog.
            CalloutPart::Polygon(around(r, 32, |i| match i % 4 {
                0 => 1.0,
                2 => 0.88,
                _ => 1.0 - BURST_DEPTH,
            }))
        }
        CalloutShape::Page => {
            let f = fold_size(r, s);
            CalloutPart::Polygon(vec![
                r.min,
                Pt::new(r.max.x, r.min.y),
                Pt::new(r.max.x, r.max.y - f),
                Pt::new(r.max.x - f, r.max.y),
                Pt::new(r.min.x, r.max.y),
            ])
        }
        CalloutShape::PointedBox | CalloutShape::NotchedArrow | CalloutShape::DoubleArrow => {
            let a = Along::new(r, tails);
            let h = a.head();
            let at = |points: &[(f32, f32)]| {
                CalloutPart::Polygon(points.iter().map(|&(x, y)| a.at(x, y)).collect())
            };
            let e = 1.0 - h;
            match s.callout {
                CalloutShape::PointedBox => {
                    at(&[(0.0, -0.5), (e, -0.5), (1.0, 0.0), (e, 0.5), (0.0, 0.5)])
                }
                CalloutShape::NotchedArrow => at(&[
                    (0.0, -0.5),
                    (e, -0.5),
                    (1.0, 0.0),
                    (e, 0.5),
                    (0.0, 0.5),
                    (h, 0.0),
                ]),
                _ => at(&[
                    (0.0, 0.0),
                    (h, -0.5),
                    (h, -SHAFT),
                    (e, -SHAFT),
                    (e, -0.5),
                    (1.0, 0.0),
                    (e, 0.5),
                    (e, SHAFT),
                    (h, SHAFT),
                    (h, 0.5),
                ]),
            }
        }
    }
}

/// Half the height of a double arrow's shaft, as a part of the box's.
const SHAFT: f32 = 0.34;

/// `n` points round the ellipse in `r`, each `reach(i)` of the way out.
fn around(r: Rect, n: usize, reach: impl Fn(usize) -> f32) -> Vec<Pt> {
    let c = r.center();
    (0..n)
        .map(|i| {
            // From the top, clockwise.
            let (sin, cos) = (i as f32 / n as f32 * TAU).sin_cos();
            let k = reach(i) * 0.5;
            Pt::new(c.x + sin * r.width() * k, c.y - cos * r.height() * k)
        })
        .collect()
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

    /// How long an arrow point is, as a part of the length.
    fn head(&self) -> f32 {
        let (long, across) = if self.level {
            (self.r.width(), self.r.height())
        } else {
            (self.r.height(), self.r.width())
        };
        (across * 0.5 / long.max(1.0)).min(0.3)
    }
}

fn pointers(r: Rect, tails: &[Pt], s: &Style) -> Vec<CalloutPart> {
    let c = r.center();
    let short = r.width().min(r.height());
    let half = (short * 0.18).max(6.0);
    let outside = tails.iter().copied().filter(|t| !r.contains(*t));
    match s.callout.tail() {
        CalloutTail::Wedge if s.pointer == PointerStyle::Wedge => outside
            .map(|t| {
                let n = (t - c).normalized().perp() * half;
                CalloutPart::Polygon(vec![c + n, t, c - n])
            })
            .collect(),
        CalloutTail::Bent => outside
            .map(|t| {
                let d = t - c;
                let side = d.normalized().perp();
                // Bends down like a hanging tail, whichever side it is on.
                let bow = side * (d.length() * if d.x >= 0.0 { -0.22 } else { 0.22 });
                let control = c + d * 0.55 + bow;
                const STEPS: usize = 12;
                let edge = |sign: f32| {
                    (0..STEPS).map(move |i| {
                        let k = i as f32 / STEPS as f32;
                        let on = c.lerp(control, k).lerp(control.lerp(t, k), k);
                        on + side * (half * (1.0 - k) * sign)
                    })
                };
                let mut points: Vec<Pt> = edge(1.0).collect();
                points.push(t);
                let mut back: Vec<Pt> = edge(-1.0).collect();
                back.reverse();
                points.extend(back);
                CalloutPart::Polygon(points)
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
                let (w, h) = ((half * 2.0).min(r.width()), (half * 2.0).min(r.height()));
                let on_top = Pt::new(corner.x + if right { -w } else { w }, corner.y);
                let on_side = Pt::new(corner.x, corner.y + if below { -h } else { h });
                CalloutPart::Polygon(vec![on_top, t, on_side])
            })
            .collect(),
        CalloutTail::Bubbles => outside
            .flat_map(|t| {
                let d = t - c;
                let (hx, hy) = (r.width() * 0.5, r.height() * 0.5);
                // Where the way to the tip leaves the box (an oval or a
                // cloud, or a rectangle), as a part of that way.
                let out = if s.callout == CalloutShape::RoundedThought {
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
        CalloutTail::Direction if s.callout == CalloutShape::Arrow => {
            // The box carries an arrow point on the side facing the tip.
            let a = Along::new(r, tails);
            let (long, wing) = if a.level {
                (r.height() * 0.55 / r.width().max(1.0), 0.62)
            } else {
                let long = r.width().min(r.height() * 1.5) * 0.45;
                (long / r.height().max(1.0), 0.56)
            };
            vec![CalloutPart::Polygon(vec![
                a.at(1.0, -wing),
                a.at(1.0 + long, 0.0),
                a.at(1.0, wing),
            ])]
        }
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
    // A curved pointer bows out, and an arrow's point is past its box.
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
        CalloutShape::Cloud | CalloutShape::CloudThought | CalloutShape::CloudBox => {
            middle(0.7 * (1.0 - CLOUD_DEPTH))
        }
        CalloutShape::Burst | CalloutShape::Shout => middle(0.75 * (1.0 - BURST_DEPTH)),
        CalloutShape::PointedBox | CalloutShape::NotchedArrow | CalloutShape::DoubleArrow => {
            let a = Along::new(r, tails);
            let h = a.head();
            let (from, across) = match s.callout {
                CalloutShape::PointedBox => (0.0, SHAFT),
                CalloutShape::NotchedArrow => (h * 0.8, SHAFT),
                _ => (h * 2.0 * SHAFT, SHAFT),
            };
            // As far into the point as it is that wide.
            let to = 1.0 - h * 2.0 * SHAFT;
            inset(
                Rect::from_points(a.at(from, -across), a.at(to, across)),
                pad,
            )
        }
        CalloutShape::Page => {
            let bottom = r.max.y - fold_size(r, s);
            inset(Rect::new(r.min, Pt::new(r.max.x, bottom)), pad)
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
        Pt::new(r.max.x, r.max.y - f),
        Pt::new(r.max.x - f, r.max.y - f),
        Pt::new(r.max.x - f, r.max.y),
    ])
}

/// The fold setting that puts the fold's end on the bottom edge under `p`.
pub(crate) fn fold_at(rect: Rect, p: Pt) -> f32 {
    let r = rect.normalized();
    let short = r.width().min(r.height()).max(1.0);
    ((r.max.x - p.x) / short).clamp(MIN_FOLD, MAX_FOLD)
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
    let reach = tol + s.width * 0.5;
    if callout_parts(r, tails, s).iter().any(|c| c.hit(p, reach)) {
        return true;
    }
    if s.callout.tail() != CalloutTail::Wedge || s.pointer != PointerStyle::Arrow {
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
        // `Shout` is the last one declared.
        assert_eq!(names.len(), CalloutShape::Shout as usize + 1);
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
        assert!(callout_text_rect(r, &[], &s).max.y <= side.y);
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
