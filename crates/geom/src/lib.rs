//! Geometry primitives shared by every Peekture crate.
//!
//! All coordinates are in document pixels (f32), origin top-left, y down.

use serde::{Deserialize, Serialize};
use std::ops::{Add, Mul, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

impl Pt {
    pub const ZERO: Pt = Pt { x: 0.0, y: 0.0 };

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn length(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }

    pub fn distance(self, o: Pt) -> f32 {
        (self - o).length()
    }

    pub fn normalized(self) -> Pt {
        let l = self.length();
        if l <= f32::EPSILON {
            Pt::ZERO
        } else {
            Pt::new(self.x / l, self.y / l)
        }
    }

    /// Perpendicular vector (rotated 90°).
    pub fn perp(self) -> Pt {
        Pt::new(-self.y, self.x)
    }

    pub fn lerp(self, o: Pt, t: f32) -> Pt {
        Pt::new(self.x + (o.x - self.x) * t, self.y + (o.y - self.y) * t)
    }
}

impl Add for Pt {
    type Output = Pt;
    fn add(self, o: Pt) -> Pt {
        Pt::new(self.x + o.x, self.y + o.y)
    }
}

impl Sub for Pt {
    type Output = Pt;
    fn sub(self, o: Pt) -> Pt {
        Pt::new(self.x - o.x, self.y - o.y)
    }
}

impl Mul<f32> for Pt {
    type Output = Pt;
    fn mul(self, s: f32) -> Pt {
        Pt::new(self.x * s, self.y * s)
    }
}

/// Axis-aligned rectangle. `min` is the top-left after [`Rect::normalized`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub min: Pt,
    pub max: Pt,
}

impl Rect {
    pub const fn new(min: Pt, max: Pt) -> Self {
        Self { min, max }
    }

    pub fn from_xywh(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self::new(Pt::new(x, y), Pt::new(x + w, y + h))
    }

    /// Rectangle spanned by two arbitrary corner points.
    pub fn from_points(a: Pt, b: Pt) -> Self {
        Self::new(
            Pt::new(a.x.min(b.x), a.y.min(b.y)),
            Pt::new(a.x.max(b.x), a.y.max(b.y)),
        )
    }

    pub fn from_center(c: Pt, half_w: f32, half_h: f32) -> Self {
        Self::new(
            Pt::new(c.x - half_w, c.y - half_h),
            Pt::new(c.x + half_w, c.y + half_h),
        )
    }

    pub fn normalized(self) -> Self {
        Self::from_points(self.min, self.max)
    }

    pub fn width(&self) -> f32 {
        self.max.x - self.min.x
    }

    pub fn height(&self) -> f32 {
        self.max.y - self.min.y
    }

    pub fn center(&self) -> Pt {
        self.min.lerp(self.max, 0.5)
    }

    pub fn is_empty(&self) -> bool {
        self.width() <= 0.0 || self.height() <= 0.0
    }

    /// Whether a drawing of this size is taken for a click.
    pub fn is_tiny(&self) -> bool {
        self.width().abs() < 3.0 || self.height().abs() < 3.0
    }

    pub fn contains(&self, p: Pt) -> bool {
        p.x >= self.min.x && p.x <= self.max.x && p.y >= self.min.y && p.y <= self.max.y
    }

    pub fn expand(&self, d: f32) -> Rect {
        Rect::new(
            Pt::new(self.min.x - d, self.min.y - d),
            Pt::new(self.max.x + d, self.max.y + d),
        )
    }

    pub fn translate(&self, d: Pt) -> Rect {
        Rect::new(self.min + d, self.max + d)
    }

    pub fn union(&self, o: &Rect) -> Rect {
        Rect::new(
            Pt::new(self.min.x.min(o.min.x), self.min.y.min(o.min.y)),
            Pt::new(self.max.x.max(o.max.x), self.max.y.max(o.max.y)),
        )
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        Rect::new(
            Pt::new(self.min.x.max(o.min.x), self.min.y.max(o.min.y)),
            Pt::new(self.max.x.min(o.max.x), self.max.y.min(o.max.y)),
        )
    }

    /// Integer pixel bounds clamped to `[0,w) x [0,h)`. Returns `(x, y, w, h)`.
    pub fn to_pixel_bounds(&self, w: u32, h: u32) -> Option<(u32, u32, u32, u32)> {
        let r = self.normalized();
        let x0 = r.min.x.floor().clamp(0.0, w as f32) as u32;
        let y0 = r.min.y.floor().clamp(0.0, h as f32) as u32;
        let x1 = r.max.x.ceil().clamp(0.0, w as f32) as u32;
        let y1 = r.max.y.ceil().clamp(0.0, h as f32) as u32;
        (x1 > x0 && y1 > y0).then(|| (x0, y0, x1 - x0, y1 - y0))
    }

    /// The eight resize handles.
    pub fn handles(&self) -> [(Handle, Pt); 8] {
        let c = self.center();
        [
            (Handle::TopLeft, self.min),
            (Handle::Top, Pt::new(c.x, self.min.y)),
            (Handle::TopRight, Pt::new(self.max.x, self.min.y)),
            (Handle::Right, Pt::new(self.max.x, c.y)),
            (Handle::BottomRight, self.max),
            (Handle::Bottom, Pt::new(c.x, self.max.y)),
            (Handle::BottomLeft, Pt::new(self.min.x, self.max.y)),
            (Handle::Left, Pt::new(self.min.x, c.y)),
        ]
    }

    /// Move the edge(s) that `handle` controls to `p`.
    pub fn drag_handle(&self, handle: Handle, p: Pt) -> Rect {
        let mut r = *self;
        match handle {
            Handle::TopLeft => r.min = p,
            Handle::Top => r.min.y = p.y,
            Handle::TopRight => {
                r.max.x = p.x;
                r.min.y = p.y;
            }
            Handle::Right => r.max.x = p.x,
            Handle::BottomRight => r.max = p,
            Handle::Bottom => r.max.y = p.y,
            Handle::BottomLeft => {
                r.min.x = p.x;
                r.max.y = p.y;
            }
            Handle::Left => r.min.x = p.x,
        }
        r
    }

    pub fn scale(&self, sx: f32, sy: f32) -> Rect {
        Rect::new(
            Pt::new(self.min.x * sx, self.min.y * sy),
            Pt::new(self.max.x * sx, self.max.y * sy),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

/// Shortest distance from `p` to segment `a`–`b`.
pub fn distance_to_segment(p: Pt, a: Pt, b: Pt) -> f32 {
    let ab = b - a;
    let len2 = ab.x * ab.x + ab.y * ab.y;
    if len2 <= f32::EPSILON {
        return p.distance(a);
    }
    let t = (((p.x - a.x) * ab.x + (p.y - a.y) * ab.y) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Shortest distance from `p` to a polyline.
pub fn distance_to_polyline(p: Pt, pts: &[Pt]) -> f32 {
    match pts {
        [] => f32::INFINITY,
        [a] => p.distance(*a),
        _ => pts
            .iter()
            .zip(pts.iter().skip(1))
            .map(|(a, b)| distance_to_segment(p, *a, *b))
            .fold(f32::INFINITY, f32::min),
    }
}

/// Bounding rect of a set of points.
pub fn bounds_of(pts: &[Pt]) -> Rect {
    let mut it = pts.iter();
    let Some(first) = it.next() else {
        return Rect::default();
    };
    it.fold(Rect::new(*first, *first), |r, p| {
        r.union(&Rect::new(*p, *p))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_from_points_normalizes() {
        let r = Rect::from_points(Pt::new(10.0, 20.0), Pt::new(0.0, 5.0));
        assert_eq!(r.min, Pt::new(0.0, 5.0));
        assert_eq!(r.max, Pt::new(10.0, 20.0));
    }

    #[test]
    fn segment_distance() {
        let d = distance_to_segment(Pt::new(5.0, 5.0), Pt::new(0.0, 0.0), Pt::new(10.0, 0.0));
        assert!((d - 5.0).abs() < 1e-5);
    }

    #[test]
    fn pixel_bounds_clamped() {
        let r = Rect::from_xywh(-5.0, -5.0, 20.0, 20.0);
        assert_eq!(r.to_pixel_bounds(10, 10), Some((0, 0, 10, 10)));
        assert_eq!(
            Rect::from_xywh(20.0, 20.0, 5.0, 5.0).to_pixel_bounds(10, 10),
            None
        );
    }

    #[test]
    fn drag_handle_moves_edge() {
        let r = Rect::from_xywh(0.0, 0.0, 10.0, 10.0);
        let r2 = r.drag_handle(Handle::Right, Pt::new(30.0, 99.0));
        assert_eq!(r2.max.x, 30.0);
        assert_eq!(r2.max.y, 10.0);
    }
}
