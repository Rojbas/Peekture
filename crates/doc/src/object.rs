use crate::style::Style;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use snapcraft_geom::{Handle, Pt, Rect, bounds_of, distance_to_polyline, distance_to_segment};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Object {
    pub id: u64,
    pub kind: ObjectKind,
    pub style: Style,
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
    },
    Stamp {
        rect: Rect,
    },
    Pen {
        points: Vec<Pt>,
    },
    Highlight {
        points: Vec<Pt>,
    },
    Blur {
        rect: Rect,
    },
    Spotlight {
        rect: Rect,
    },
    Magnify {
        rect: Rect,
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
    /// Moves a callout's box while its tail tip stays put.
    MoveBox,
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
            ObjectKind::Highlight { .. } => "Highlight",
            ObjectKind::Blur { .. } => "Blur",
            ObjectKind::Spotlight { .. } => "Spotlight",
            ObjectKind::Magnify { .. } => "Magnify",
            ObjectKind::Image { .. } => "Image",
        }
    }
}

impl Object {
    /// Most pointers a callout can have.
    pub const MAX_POINTERS: usize = 5;

    /// All pointer tips of a callout. A style asking for two pointers on a
    /// callout without explicit extra ones gets a second tip mirrored across
    /// the box's vertical center line.
    pub fn callout_tails(rect: &Rect, tail: Pt, extra: &[Pt], style: &Style) -> Vec<Pt> {
        let mut v = vec![tail];
        if extra.is_empty() && style.callout_tails >= 2 {
            let c = rect.normalized().center();
            v.push(Pt::new(2.0 * c.x - tail.x, tail.y));
        } else {
            v.extend(extra.iter().take(Self::MAX_POINTERS - 1).copied());
        }
        v
    }

    /// Where the move-box handle of a callout sits (centered above the box).
    pub fn move_box_handle(rect: &Rect) -> Pt {
        let r = rect.normalized();
        Pt::new(r.center().x, r.min.y - 16.0)
    }

    /// Radius of a Step badge for a given style.
    pub fn step_radius(style: &Style) -> f32 {
        (style.font_size * 0.9).max(8.0)
    }

    /// Bounding box in document coordinates (geometry only, without shadow).
    pub fn bounds(&self) -> Rect {
        let half = self.style.width * 0.5;
        match &self.kind {
            ObjectKind::Arrow { a, b } | ObjectKind::Line { a, b } => {
                Rect::from_points(*a, *b).expand(half.max(self.style.width * 2.0))
            }
            ObjectKind::Shape { rect }
            | ObjectKind::Text { rect, .. }
            | ObjectKind::Stamp { rect }
            | ObjectKind::Blur { rect }
            | ObjectKind::Spotlight { rect }
            | ObjectKind::Magnify { rect }
            | ObjectKind::Image { rect, .. } => rect.normalized(),
            ObjectKind::Callout {
                rect,
                tail,
                extra_tails,
                ..
            } => Object::callout_tails(rect, *tail, extra_tails, &self.style)
                .iter()
                .fold(rect.normalized(), |b, t| b.union(&Rect::new(*t, *t))),
            ObjectKind::Step { center, .. } => {
                let r = Self::step_radius(&self.style);
                Rect::from_center(*center, r, r)
            }
            ObjectKind::Pen { points } | ObjectKind::Highlight { points } => {
                bounds_of(points).expand(half)
            }
        }
    }

    pub fn hit_test(&self, p: Pt, tol: f32) -> bool {
        let half = self.style.width * 0.5 + tol;
        match &self.kind {
            ObjectKind::Arrow { a, b } | ObjectKind::Line { a, b } => {
                distance_to_segment(p, *a, *b) <= half.max(tol * 2.0)
            }
            ObjectKind::Pen { points } | ObjectKind::Highlight { points } => {
                distance_to_polyline(p, points) <= half
            }
            ObjectKind::Step { center, .. } => {
                center.distance(p) <= Self::step_radius(&self.style) + tol
            }
            ObjectKind::Spotlight { rect } => {
                // Only the outline is grabbable, the inside stays clickable.
                let r = rect.normalized();
                r.expand(tol).contains(p) && !r.expand(-tol * 2.0).contains(p)
            }
            _ => self.bounds().expand(tol).contains(p),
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
            | ObjectKind::Blur { rect }
            | ObjectKind::Spotlight { rect }
            | ObjectKind::Magnify { rect }
            | ObjectKind::Image { rect, .. } => *rect = rect.translate(d),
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

    /// Scale geometry about the origin (used when the image is resized).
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
            | ObjectKind::Blur { rect }
            | ObjectKind::Spotlight { rect }
            | ObjectKind::Magnify { rect }
            | ObjectKind::Image { rect, .. } => *rect = rect.scale(sx, sy),
            ObjectKind::Callout {
                rect,
                tail,
                extra_tails,
                ..
            } => {
                *rect = rect.scale(sx, sy);
                sp(tail);
                extra_tails.iter_mut().for_each(sp);
            }
            ObjectKind::Step { center, .. } => sp(center),
            ObjectKind::Pen { points } | ObjectKind::Highlight { points } => {
                points.iter_mut().for_each(sp);
            }
        }
        let s = (sx + sy) * 0.5;
        self.style.width *= s;
        self.style.font_size *= s;
    }

    /// Control points shown when the object is selected.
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
                    .handles()
                    .iter()
                    .map(|(h, p)| (HandleId::Rect(*h), *p))
                    .collect();
                let tails = Object::callout_tails(rect, *tail, extra_tails, &self.style);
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
            ObjectKind::Step { .. } => Vec::new(),
            _ => self
                .bounds()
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
                true
            }
            _ => false,
        }
    }

    pub fn drag_handle(&mut self, id: HandleId, p: Pt) {
        let old_bounds = self.bounds();
        match (&mut self.kind, id) {
            (ObjectKind::Arrow { a, .. } | ObjectKind::Line { a, .. }, HandleId::Start) => *a = p,
            (ObjectKind::Arrow { b, .. } | ObjectKind::Line { b, .. }, HandleId::End) => *b = p,
            (ObjectKind::Callout { tail, .. }, HandleId::Tail) => *tail = p,
            (
                ObjectKind::Callout {
                    rect,
                    tail,
                    extra_tails,
                    ..
                },
                HandleId::TailN(i),
            ) => {
                // Turn an implicit (style) pointer into explicit ones first.
                if extra_tails.is_empty() {
                    let all = Object::callout_tails(rect, *tail, extra_tails, &self.style);
                    extra_tails.extend(all.into_iter().skip(1));
                }
                if let Some(t) = extra_tails.get_mut(i as usize) {
                    *t = p;
                }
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
                if extra_tails.is_empty() {
                    let all = Object::callout_tails(rect, *tail, extra_tails, &self.style);
                    extra_tails.extend(all.into_iter().skip(1));
                }
                if extra_tails.len() + 1 < Self::MAX_POINTERS {
                    extra_tails.push(p);
                }
            }
            (ObjectKind::Callout { rect, .. }, HandleId::MoveBox) => {
                let r = rect.normalized();
                *rect = r.translate(p - Object::move_box_handle(&r));
            }
            (ObjectKind::Callout { rect, .. }, HandleId::Rect(h)) => {
                *rect = rect.normalized().drag_handle(h, p);
            }
            (
                ObjectKind::Shape { rect }
                | ObjectKind::Text { rect, .. }
                | ObjectKind::Stamp { rect }
                | ObjectKind::Blur { rect }
                | ObjectKind::Spotlight { rect }
                | ObjectKind::Magnify { rect }
                | ObjectKind::Image { rect, .. },
                HandleId::Rect(h),
            ) => *rect = rect.normalized().drag_handle(h, p),
            (ObjectKind::Pen { points } | ObjectKind::Highlight { points }, HandleId::Rect(h)) => {
                let new_bounds = old_bounds.drag_handle(h, p);
                let (ow, oh) = (old_bounds.width().max(1.0), old_bounds.height().max(1.0));
                for q in points.iter_mut() {
                    let tx = (q.x - old_bounds.min.x) / ow;
                    let ty = (q.y - old_bounds.min.y) / oh;
                    *q = Pt::new(
                        new_bounds.min.x + tx * new_bounds.width(),
                        new_bounds.min.y + ty * new_bounds.height(),
                    );
                }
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
            | ObjectKind::Blur { rect }
            | ObjectKind::Spotlight { rect }
            | ObjectKind::Magnify { rect }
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
            _ => {
                let b = self.bounds();
                b.width() < 3.0 || b.height() < 3.0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pen_resize_scales_points() {
        let mut o = Object {
            id: 1,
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
}
