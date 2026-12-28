//! Numbered steps: the badge, which can be stretched and turned, and the box
//! around it.

use std::f32::consts::PI;

use peekture_geom::{Pt, Rect, bounds_of};

use crate::object::{polygon_distance, shape_distance};
use crate::{Object, ObjectKind, ShapeKind, Style};

/// How far the point of a raindrop is from the middle of its round part, in
/// radii of that.
const REACH: f32 = 1.6;
/// Radius over font size.
const RADIUS: f32 = 0.9;
/// Half the smallest and the largest side a badge is dragged to. The largest
/// is that of the largest font a command sets
/// (`the_largest_step_has_a_size_a_command_may_set`).
const HALF: (f32, f32) = (4.0, 900.0);

/// The badge of a step. Its box is not turned: [`Badge::turned`] brings a
/// point of it to where it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Badge {
    /// Where the number is.
    pub center: Pt,
    /// Half the width and height of the circle, or of the round part of a
    /// raindrop.
    pub half: Pt,
    /// How far the box is turned, clockwise in radians.
    pub angle: f32,
    /// The point of a raindrop is on the left of the box.
    pub left: bool,
    pub shape: ShapeKind,
}

impl Badge {
    /// `p`, of the box, where it shows.
    pub fn turned(&self, p: Pt) -> Pt {
        rotate(p, self.center, self.angle)
    }

    /// Where `p`, on the image, is on the box.
    pub fn unturned(&self, p: Pt) -> Pt {
        rotate(p, self.center, -self.angle)
    }

    /// From the centre to the left, right and top (or bottom) edge, in halves.
    fn reach(&self) -> (f32, f32, f32) {
        match self.shape {
            // A little inside the circle's box: they look the same size.
            ShapeKind::Rectangle | ShapeKind::RoundedRectangle => (0.9, 0.9, 0.9),
            ShapeKind::Drop if self.left => (REACH, 1.0, 1.0),
            ShapeKind::Drop => (1.0, REACH, 1.0),
            _ => (1.0, 1.0, 1.0),
        }
    }

    /// The box around it.
    pub fn frame(&self) -> Rect {
        let (left, right, up) = self.reach();
        let (c, h) = (self.center, self.half);
        Rect::new(
            Pt::new(c.x - left * h.x, c.y - up * h.y),
            Pt::new(c.x + right * h.x, c.y + up * h.y),
        )
    }

    /// The point of a raindrop, and where its straight sides meet the round
    /// part: from the first of the angles, clockwise through the second.
    pub fn drop(&self) -> (Pt, f32, f32) {
        let ahead = if self.left { PI } else { 0.0 };
        let tip = self.center + Pt::new(REACH * self.half.x * ahead.cos(), 0.0);
        let side = REACH.recip().acos();
        (tip, ahead + side, 2.0 * (PI - side))
    }

    /// The point of the round part at `angle` of the circle it is stretched
    /// from.
    pub fn round(&self, angle: f32) -> Pt {
        self.center + Pt::new(self.half.x * angle.cos(), self.half.y * angle.sin())
    }

    fn drop_corners(&self) -> [Pt; 3] {
        let (tip, from, span) = self.drop();
        [tip, self.round(from), self.round(from + span)]
    }

    /// How far it reaches across and down from its centre along the image,
    /// in the round part.
    pub fn chord(&self) -> Pt {
        let (sin, cos) = self.angle.sin_cos();
        let to = |x: f32, y: f32| Pt::new(x / self.half.x, y / self.half.y).length().recip();
        Pt::new(to(cos, sin), to(sin, cos))
    }

    pub(crate) fn bounds(&self) -> Rect {
        let (sin, cos) = self.angle.sin_cos();
        let (w, h) = (self.half.x, self.half.y);
        match self.shape {
            ShapeKind::Rectangle | ShapeKind::RoundedRectangle => bounds_of(&self.box_corners(0.0)),
            shape => {
                let round = Rect::from_center(
                    self.center,
                    Pt::new(w * cos, h * sin).length(),
                    Pt::new(w * sin, h * cos).length(),
                );
                if shape == ShapeKind::Drop {
                    round.union(&bounds_of(&self.drop_corners().map(|p| self.turned(p))))
                } else {
                    round
                }
            }
        }
    }

    /// The corners of its box, `outset` outside it, where they show.
    pub fn box_corners(&self, outset: f32) -> [Pt; 4] {
        let r = self.frame().expand(outset);
        [
            r.min,
            Pt::new(r.max.x, r.min.y),
            r.max,
            Pt::new(r.min.x, r.max.y),
        ]
        .map(|p| self.turned(p))
    }

    pub(crate) fn hit(&self, p: Pt, outer: f32) -> bool {
        let p = self.unturned(p);
        match self.shape {
            ShapeKind::Rectangle | ShapeKind::RoundedRectangle => {
                self.frame().expand(outer).contains(p)
            }
            shape => {
                let round = Rect::from_center(self.center, self.half.x, self.half.y);
                shape_distance(round, ShapeKind::Ellipse, p) <= outer
                    || shape == ShapeKind::Drop
                        && polygon_distance(&self.drop_corners(), p) <= outer
            }
        }
    }

    /// The badge that fills the box `to`, given as [`Badge::frame`] is: with
    /// its sides crossed the point changes sides.
    fn resized(&self, to: Rect) -> Badge {
        let was = self.frame();
        let (left, right, up) = self.reach();
        let (across, down) = (left + right, 2.0 * up);
        let (x0, x1) = sized((to.min.x, to.max.x), (was.min.x, was.max.x), across);
        let (y0, y1) = sized((to.min.y, to.max.y), (was.min.y, was.max.y), down);
        let mut b = Badge {
            left: self.left != (x1 < x0),
            half: Pt::new((x1 - x0).abs() / across, (y1 - y0).abs() / down),
            ..*self
        };
        let (left, ..) = b.reach();
        let center = Pt::new(x0.min(x1) + left * b.half.x, (y0 + y1) * 0.5);
        b.center = self.turned(center);
        b
    }

    /// Turned about the middle of its box, which then faces `p` with its top.
    fn facing(&self, p: Pt) -> Badge {
        let from = self.frame().center();
        let middle = self.turned(from);
        let way = p - middle;
        if way.length() <= 0.0 {
            return *self;
        }
        // In tenths of degrees, or upright came back as 0.00001.
        let tenths = (way.y.atan2(way.x).to_degrees() + 90.0) * 10.0;
        let angle = (tenths.round() / 10.0).to_radians();
        Badge {
            angle,
            center: rotate(middle + (self.center - from), middle, angle),
            ..*self
        }
    }
}

fn rotate(p: Pt, about: Pt, angle: f32) -> Pt {
    let (sin, cos) = angle.sin_cos();
    let d = p - about;
    about + Pt::new(d.x * cos - d.y * sin, d.x * sin + d.y * cos)
}

/// The side from `a` to `b`, no shorter or longer than allowed: the end that
/// was not moved stays, or the middle when both were. One that is not changed
/// may be shorter already, from an image made smaller.
fn sized((a, b): (f32, f32), was: (f32, f32), halves: f32) -> (f32, f32) {
    if (a, b) == was {
        return was;
    }
    let len = (b - a).abs().clamp(HALF.0 * halves, HALF.1 * halves);
    let len = if b < a { -len } else { len };
    if a == was.0 {
        (a, a + len)
    } else if b == was.1 {
        (b - len, b)
    } else {
        let middle = (a + b) * 0.5;
        (middle - len * 0.5, middle + len * 0.5)
    }
}

impl Object {
    /// Radius of a Step badge for a given style.
    pub fn step_radius(style: &Style) -> f32 {
        (style.font_size * RADIUS).max(8.0)
    }

    /// Where a step's point is when it was never turned: on the left.
    pub const STEP_TURN: f32 = 180.0;

    /// The smallest part of its size a step is stretched to on one side.
    pub const STEP_STRETCH: f32 = 0.004;

    /// The badge of a step.
    pub fn badge(&self) -> Option<Badge> {
        let ObjectKind::Step {
            center,
            turn,
            stretch,
            ..
        } = self.kind
        else {
            return None;
        };
        // One without it was never stretched, and is upright where it can be.
        let stretch = stretch.unwrap_or_else(|| {
            let left = turn.to_radians().cos() < -1e-3;
            Pt::new(if left { -1.0 } else { 1.0 }, 1.0)
        });
        let r = Self::step_radius(&self.style);
        let side = |v: f32| r * v.abs().clamp(Self::STEP_STRETCH, 1.0);
        let left = stretch.x < 0.0;
        let turn = if left { turn - 180.0 } else { turn };
        Some(Badge {
            center,
            half: Pt::new(side(stretch.x), side(stretch.y)),
            angle: turn.rem_euclid(360.0).to_radians(),
            left,
            shape: self.style.step_shape,
        })
    }

    fn set_badge(&mut self, b: Badge) {
        let ObjectKind::Step {
            center,
            turn,
            stretch,
            ..
        } = &mut self.kind
        else {
            return;
        };
        let r = b.half.x.max(b.half.y).max(8.0);
        *center = b.center;
        let ahead = if b.left { 180.0 } else { 0.0 };
        // As it was in tenths.
        let tenths = (b.angle.to_degrees() + ahead) * 10.0;
        *turn = tenths.round().rem_euclid(3600.0) / 10.0;
        let across = if b.left { -b.half.x } else { b.half.x };
        *stretch = Some(Pt::new(across / r, b.half.y / r));
        self.style.font_size = r / RADIUS;
    }

    /// Resize a step to the box `to`, not turned, as [`Object::frame`].
    pub(crate) fn resize_step(&mut self, to: Rect) {
        if let Some(b) = self.badge() {
            self.set_badge(b.resized(to));
        }
    }

    /// Turn a step so that the top of its box faces `p`.
    pub(crate) fn turn_step(&mut self, p: Pt) {
        if let Some(b) = self.badge() {
            self.set_badge(b.facing(p));
        }
    }

    /// Where `p` is on [`Object::frame`], which is not turned with a step.
    pub fn on_frame(&self, p: Pt) -> Pt {
        self.badge().map_or(p, |b| b.unturned(p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Handle, HandleId};

    fn step(shape: ShapeKind, turn: f32) -> Object {
        Object {
            id: 1,
            kind: ObjectKind::Step {
                center: Pt::new(100.0, 100.0),
                number: 1,
                turn,
                stretch: None,
            },
            style: Style {
                step_shape: shape,
                font_size: 20.0 / RADIUS,
                ..Style::default()
            },
            cut: false,
        }
    }

    fn near(a: Rect, b: [f32; 4]) {
        let a = [a.min.x, a.min.y, a.max.x, a.max.y];
        let close = a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.02);
        assert!(close, "{a:?}, not {b:?}");
    }

    #[test]
    fn a_step_is_stretched_by_its_sides() {
        let mut o = step(ShapeKind::Drop, 180.0);
        near(o.bounds(), [68.0, 80.0, 120.0, 120.0]);
        o.drag_handle(HandleId::Rect(Handle::Bottom), Pt::new(0.0, 180.0));
        near(o.bounds(), [68.0, 80.0, 120.0, 180.0]);
        // The number stays in the round part.
        let b = o.badge().unwrap();
        assert!((b.center.distance(Pt::new(100.0, 130.0))) < 0.01);
        assert!((b.half.distance(Pt::new(20.0, 50.0))) < 0.01);
        // As large as the taller side.
        assert!((o.style.font_size - 50.0 / RADIUS).abs() < 0.01);
        assert!(o.hit_test(Pt::new(100.0, 178.0), 0.0));
        assert!(!o.hit_test(Pt::new(70.0, 170.0), 0.0));
    }

    #[test]
    fn a_side_dragged_past_the_other_turns_a_step_round() {
        let mut o = step(ShapeKind::Drop, 180.0);
        o.drag_handle(HandleId::Rect(Handle::Left), Pt::new(172.0, 100.0));
        near(o.bounds(), [120.0, 80.0, 172.0, 120.0]);
        let b = o.badge().unwrap();
        assert!(!b.left && b.angle == 0.0, "upright, its point on the right");
        assert!(b.center.distance(Pt::new(140.0, 100.0)) < 0.01);
    }

    #[test]
    fn a_step_turns_about_the_middle_of_its_box() {
        for shape in [ShapeKind::Drop, ShapeKind::Rectangle] {
            let mut o = step(shape, 180.0);
            o.drag_handle(HandleId::Rect(Handle::Bottom), Pt::new(0.0, 180.0));
            let was = o.bounds();
            let (c, size) = (was.center(), was);
            o.drag_handle(HandleId::Turn, c + Pt::new(50.0, 0.0));
            let (w, h) = (size.height() / 2.0, size.width() / 2.0);
            near(o.bounds(), [c.x - w, c.y - h, c.x + w, c.y + h]);
            // All the way round, it is where it was.
            for p in [Pt::new(0.0, 9.0), Pt::new(-9.0, 0.0), Pt::new(0.0, -9.0)] {
                o.drag_handle(HandleId::Turn, c + p);
            }
            near(o.bounds(), [was.min.x, was.min.y, was.max.x, was.max.y]);
            assert_eq!(o.badge().unwrap().angle, 0.0);
        }
    }

    /// The edge across stays where it is, also of a turned one.
    #[test]
    fn a_turned_step_is_resized_along_its_own_sides() {
        let mut o = step(ShapeKind::Drop, 180.0);
        o.drag_handle(HandleId::Turn, Pt::new(140.0, 60.0));
        let b = o.badge().unwrap();
        let r = b.frame();
        let fixed = b.turned(Pt::new(r.max.x, r.max.y));
        let to = b.turned(Pt::new(r.min.x - 30.0, r.min.y - 10.0));
        o.drag_handle(HandleId::Rect(Handle::TopLeft), to);
        let now = o.badge().unwrap();
        let r = now.frame();
        assert!(now.turned(r.max).distance(fixed) < 0.05);
        assert!(now.turned(r.min).distance(to) < 0.05);
        assert!((now.angle - b.angle).abs() < 1e-4);
    }

    #[test]
    fn a_step_keeps_a_smallest_size() {
        let mut o = step(ShapeKind::Ellipse, 180.0);
        o.drag_handle(HandleId::Rect(Handle::Right), Pt::new(80.0, 100.0));
        near(o.bounds(), [80.0, 80.0, 88.0, 120.0]);
        let mut o = step(ShapeKind::Ellipse, 180.0);
        o.drag_handle(HandleId::Rect(Handle::TopLeft), Pt::new(119.0, 119.0));
        near(o.bounds(), [112.0, 112.0, 120.0, 120.0]);
    }

    #[test]
    fn the_largest_step_has_a_size_a_command_may_set() {
        let mut o = step(ShapeKind::Drop, 180.0);
        o.drag_handle(HandleId::Rect(Handle::BottomLeft), Pt::new(-1e7, 1e7));
        assert!((o.style.font_size - 1000.0).abs() < 0.01);
        assert!((o.bounds().max.x - 120.0).abs() < 0.1);
        assert!((o.bounds().min.y - 80.0).abs() < 0.1);
    }

    /// Its height jumped to the smallest a drag gives.
    #[test]
    fn a_flat_step_stays_flat_when_it_is_made_wider() {
        let mut o = step(ShapeKind::Drop, 180.0);
        o.drag_handle(HandleId::Rect(Handle::Bottom), Pt::new(0.0, 88.0));
        o.scale(0.5, 0.5);
        near(o.bounds(), [34.0, 40.0, 60.0, 44.0]);
        o.drag_handle(HandleId::Rect(Handle::Right), Pt::new(86.0, 0.0));
        near(o.bounds(), [34.0, 40.0, 86.0, 44.0]);
    }

    /// Files from before steps could be stretched.
    #[test]
    fn a_step_without_a_stretch_loads_as_it_was() {
        let old = r#"{"Step":{"center":{"x":100.0,"y":100.0},"number":1}}"#;
        let mut o = step(ShapeKind::Ellipse, 0.0);
        o.kind = serde_json::from_str(old).unwrap();
        near(o.bounds(), [80.0, 80.0, 120.0, 120.0]);
        assert!(!serde_json::to_string(&o.kind).unwrap().contains("stretch"));
    }
}
