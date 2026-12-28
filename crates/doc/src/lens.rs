//! Magnifiers: a lens that shows what lies under its middle enlarged in
//! place, or one apart from what it enlarges, with that outlined and joined
//! to it by a line.

use peekture_geom::{Pt, Rect, distance_to_segment};

use crate::{Object, ObjectKind, ShapeKind, Style, object::shape_distance};

/// Room between what is enlarged and a lens placed beside it, for a small
/// and a large source.
const GAP: (f32, f32) = (16.0, 80.0);

impl Object {
    /// The shape a magnifier is drawn in.
    pub fn lens_shape(&self) -> ShapeKind {
        shape_of(&self.style)
    }

    /// How much a magnifier enlarges.
    pub fn lens_zoom(&self) -> f32 {
        zoom_of(&self.style)
    }

    /// The part of the image a magnifier shows, when its lens is apart from
    /// it.
    pub fn lens_source(&self) -> Option<Rect> {
        self.source_at(self.lens_zoom())
    }

    /// The part of the image a magnifier shows, under its lens or apart.
    pub fn lens_part(&self) -> Option<Rect> {
        let ObjectKind::Magnify { rect, .. } = &self.kind else {
            return None;
        };
        let zoom = self.lens_zoom();
        Some(self.source_at(zoom).unwrap_or_else(|| shown(*rect, zoom)))
    }

    /// The source as stored, while the lens is `zoom` times as large but for
    /// its rounding to whole pixels. A lens resized since shows more or less
    /// around the same middle.
    fn source_at(&self, zoom: f32) -> Option<Rect> {
        let ObjectKind::Magnify {
            rect,
            source: Some(s),
        } = &self.kind
        else {
            return None;
        };
        let (s, size) = (s.normalized(), shown(*rect, zoom));
        let same = |a: f32, b: f32| (a - b).abs() <= 1.01;
        if same(s.width(), size.width()) && same(s.height(), size.height()) {
            return Some(s);
        }
        Some(size.translate(s.center() - size.center()))
    }

    /// The lens of a magnifier that has it apart from what it enlarges
    /// ([`Object::frame`] is the box around that).
    pub fn lens_apart(&self) -> Option<Rect> {
        match &self.kind {
            ObjectKind::Magnify {
                rect,
                source: Some(_),
            } => Some(rect.normalized()),
            _ => None,
        }
    }

    /// Whether a press at `p` is on a lens apart from what it enlarges: a drag
    /// there moves only the lens.
    pub fn on_lens_apart(&self, p: Pt, tol: f32) -> bool {
        self.lens_apart()
            .is_some_and(|r| shape_distance(r, self.lens_shape(), p) <= tol)
    }

    /// Whether a press at `p` is on a magnifier: anywhere in it
    /// (`a_magnifier_is_picked_anywhere_in_it`), in one apart from what it
    /// enlarges also in the shape around that or on the line between the two.
    pub(crate) fn lens_hit(&self, rect: Rect, p: Pt, tol: f32) -> bool {
        let shape = self.lens_shape();
        let lens = rect.normalized();
        if shape_distance(lens, shape, p) <= tol {
            return true;
        }
        self.lens_source().is_some_and(|s| {
            let reach = self.style.width / 2.0 + tol;
            shape_distance(s, shape, p) <= tol
                || self.style.width > 0.0
                    && lens_link(s, lens, shape)
                        .is_some_and(|(a, b)| distance_to_segment(p, a, b) <= reach)
        })
    }

    /// Resize what a magnifier with its lens apart enlarges; the lens follows.
    pub(crate) fn resize_source(&mut self, to: Rect) {
        let (Some(part), Some(lens)) = (self.lens_source(), self.lens_apart()) else {
            return;
        };
        let to = to.normalized();
        let shape = self.lens_shape();
        let now = follow((part, lens, shape), (to, self.lens_zoom(), shape));
        if let ObjectKind::Magnify { rect, source } = &mut self.kind {
            (*rect, *source) = (now, Some(to));
        }
    }

    /// Make a magnifier fit its style: call it once it is drawn (`was` is
    /// `None`: `rect` is what was drawn), and after each change of its style
    /// from `was`. `area` is the image, which a lens put beside its source
    /// stays on where it can.
    ///
    /// Drawn with [`Style::lens_apart`], the box is what is enlarged and the
    /// lens is put beside it; one changed to that keeps showing the same
    /// part, and so does one changed back. With another zoom or shape the
    /// source stays and the lens changes, as far from it as before
    /// (`a_lens_apart_keeps_its_source`).
    pub fn settle_lens(&mut self, was: Option<&Style>, area: Rect) {
        let zoom = self.lens_zoom();
        let old = was.map_or(zoom, zoom_of);
        let part = self.source_at(old);
        let (apart, shape) = (self.style.lens_apart, self.lens_shape());
        let old_shape = was.map_or(shape, shape_of);
        let ObjectKind::Magnify { rect, source } = &mut self.kind else {
            return;
        };
        let r = rect.normalized();
        match part {
            Some(part) if !apart => {
                *rect = enlarged(part, zoom, part.center());
                *source = None;
            }
            Some(part) if old != zoom || old_shape != shape => {
                *rect = moved_into(
                    area,
                    part,
                    follow((part, r, old_shape), (part, zoom, shape)),
                    shape,
                );
                *source = Some(part);
                // Whole pixels when the edit ends: rounded at each step of a
                // slider, the lens drifted
                // (`zooming_in_small_steps_ends_where_one_step_does`).
                return;
            }
            None if apart => {
                let part = if was.is_some() { shown(r, old) } else { r };
                *source = Some(part);
                *rect = beside(part, zoom, shape, area);
            }
            _ => return,
        }
        self.align_to_pixels();
    }
}

/// What a lens in `rect` shows of what lies under its middle.
fn shown(rect: Rect, zoom: f32) -> Rect {
    let r = rect.normalized();
    let (w, h) = (r.width() / zoom, r.height() / zoom);
    Rect::from_center(r.center(), w / 2.0, h / 2.0)
}

fn shape_of(s: &Style) -> ShapeKind {
    match s.shape {
        ShapeKind::Rectangle => ShapeKind::Rectangle,
        _ => ShapeKind::Ellipse,
    }
}

fn zoom_of(s: &Style) -> f32 {
    s.zoom.clamp(1.0, 8.0)
}

/// The lens that shows `part`, with its middle at `c`.
fn enlarged(part: Rect, zoom: f32, c: Pt) -> Rect {
    Rect::from_center(c, part.width() * zoom / 2.0, part.height() * zoom / 2.0)
}

/// How far the edge of the shape in `r` is from its middle, in the direction
/// `way` (of length 1).
fn reach(r: Rect, shape: ShapeKind, way: Pt) -> f32 {
    let (x, y) = (r.width() / 2.0, r.height() / 2.0);
    if x <= 0.0 || y <= 0.0 {
        return 0.0;
    }
    let (x, y) = (way.x.abs() / x, way.y.abs() / y);
    let across = if shape == ShapeKind::Rectangle {
        x.max(y)
    } else {
        Pt::new(x, y).length()
    };
    if across > 0.0 { 1.0 / across } else { 0.0 }
}

/// The lens for `part` at `zoom`, `gap` away from it in the direction `way`.
fn placed(part: Rect, zoom: f32, shape: ShapeKind, way: Pt, gap: f32) -> Rect {
    let from = reach(part, shape, way);
    enlarged(
        part,
        zoom,
        part.center() + way * (from * (1.0 + zoom) + gap).max(0.0),
    )
}

/// The lens `was` of `part`, both in the shape `old`, once that is `now` in
/// `shape`, enlarged `zoom` times: in the same direction and as far away. One
/// that lies over its source keeps its middle.
fn follow(
    (part, was, old): (Rect, Rect, ShapeKind),
    (now, zoom, shape): (Rect, f32, ShapeKind),
) -> Rect {
    let d = was.center() - part.center();
    let far = d.length();
    let way = if far > 0.0 { d * (1.0 / far) } else { Pt::ZERO };
    let gap = far - reach(part, old, way) - reach(was, old, way);
    if far <= 0.0 || gap < 0.0 {
        return enlarged(now, zoom, now.center() + d);
    }
    placed(now, zoom, shape, way, gap)
}

/// `lens` moved onto `area`, when it fits there without touching `part`:
/// pushed over the edge by a higher zoom, it made the image grow.
fn moved_into(area: Rect, part: Rect, lens: Rect, shape: ShapeKind) -> Rect {
    let axis = |lo: f32, hi: f32, from: f32, to: f32| (from - lo).max(0.0) - (hi - to).max(0.0);
    let by = Pt::new(
        axis(lens.min.x, lens.max.x, area.min.x, area.max.x),
        axis(lens.min.y, lens.max.y, area.min.y, area.max.y),
    );
    let moved = lens.translate(by);
    let fits = lens.width() <= area.width() && lens.height() <= area.height();
    if fits && lens_link(part, moved, shape).is_some() {
        moved
    } else {
        lens
    }
}

/// A lens for `part` at 45° to its bottom right, or where that has no room in
/// `area` to another corner: the one where it reaches out least.
fn beside(part: Rect, zoom: f32, shape: ShapeKind, area: Rect) -> Rect {
    let gap = (part.width().min(part.height()) / 2.0).clamp(GAP.0, GAP.1);
    let outside = |r: &Rect| {
        let over = |lo: f32, hi: f32, from: f32, to: f32| (from - lo).max(0.0) + (hi - to).max(0.0);
        over(r.min.x, r.max.x, area.min.x, area.max.x)
            + over(r.min.y, r.max.y, area.min.y, area.max.y)
    };
    let to = |x: f32, y: f32| placed(part, zoom, shape, Pt::new(x, y).normalized(), gap);
    [to(1.0, -1.0), to(-1.0, 1.0), to(-1.0, -1.0)]
        .into_iter()
        .fold(to(1.0, 1.0), |best, r| {
            if outside(&r) < outside(&best) {
                r
            } else {
                best
            }
        })
}

/// The line that joins `source` to its `lens`, from edge to edge on the way
/// between their middles. None when they touch.
pub fn lens_link(source: Rect, lens: Rect, shape: ShapeKind) -> Option<(Pt, Pt)> {
    let (from, to) = (source.center(), lens.center());
    let far = (to - from).length();
    if far <= 0.0 {
        return None;
    }
    let way = (to - from) * (1.0 / far);
    let (a, b) = (reach(source, shape, way), reach(lens, shape, way));
    (far > a + b).then(|| (from + way * a, to - way * b))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const AREA: Rect = Rect {
        min: Pt { x: 0.0, y: 0.0 },
        max: Pt {
            x: 1000.0,
            y: 600.0,
        },
    };

    fn drawn(rect: Rect, zoom: f32, shape: ShapeKind) -> Object {
        let mut o = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Magnify { rect, source: None },
            style: Style {
                lens_apart: true,
                zoom,
                shape,
                width: 4.0,
                ..Style::default()
            },
        };
        o.settle_lens(None, AREA);
        o
    }

    fn restyle(o: &mut Object, change: impl FnOnce(&mut Style)) {
        let was = o.style.clone();
        let mut style = was.clone();
        change(&mut style);
        o.set_style(style);
        o.settle_lens(Some(&was), AREA);
    }

    #[test]
    fn a_magnifier_is_picked_anywhere_in_it() {
        for (shape, corner) in [(ShapeKind::Ellipse, false), (ShapeKind::Rectangle, true)] {
            let o = Object {
                id: 1,
                cut: false,
                kind: ObjectKind::Magnify {
                    rect: Rect::from_xywh(0.0, 0.0, 200.0, 200.0),
                    source: None,
                },
                style: Style {
                    shape,
                    ..Style::default()
                },
            };
            for (p, on) in [
                (Pt::new(0.0, 100.0), true),
                (Pt::new(100.0, 100.0), true),
                (Pt::new(30.0, 100.0), true),
                (Pt::new(5.0, 5.0), corner),
                (Pt::new(-10.0, 100.0), false),
            ] {
                assert_eq!(o.hit_test(p, 4.0), on, "{shape:?} {p:?}");
            }
        }
    }

    /// The box that is drawn is what is enlarged, and the lens goes to its
    /// bottom right at 45°, or to another corner where there is room for it.
    #[test]
    fn a_lens_is_put_at_45_degrees_beside_what_was_drawn() {
        for shape in [ShapeKind::Rectangle, ShapeKind::Ellipse] {
            for (at, way) in [
                (Pt::new(100.0, 100.0), Pt::new(1.0, 1.0)),
                (Pt::new(100.0, 500.0), Pt::new(1.0, -1.0)),
                (Pt::new(850.0, 100.0), Pt::new(-1.0, 1.0)),
                (Pt::new(850.0, 500.0), Pt::new(-1.0, -1.0)),
            ] {
                let part = Rect::from_xywh(at.x, at.y, 80.0, 60.0);
                let o = drawn(part, 3.0, shape);
                assert_eq!(o.lens_source(), Some(part));
                assert_eq!(o.frame(), Some(part));
                let lens = o.lens_apart().unwrap();
                assert_eq!((lens.width(), lens.height()), (240.0, 180.0));
                assert_eq!(lens.intersect(&AREA), lens);
                let d = lens.center() - part.center();
                assert!(d.x * way.x > 0.0 && d.y * way.y > 0.0, "{at:?}: {d:?}");
                assert!((d.x.abs() - d.y.abs()).abs() <= 1.0, "{d:?}");
                assert!(lens_link(part, lens, shape).is_some());
            }
        }
    }

    #[test]
    fn a_lens_apart_keeps_its_source() {
        let part = Rect::from_xywh(100.0, 250.0, 80.0, 60.0);
        let mut o = drawn(part, 2.0, ShapeKind::Ellipse);
        let link = |o: &Object| {
            let lens = o.lens_apart().unwrap();
            let (a, b) = lens_link(part, lens, ShapeKind::Ellipse).unwrap();
            b - a
        };
        let before = link(&o);
        restyle(&mut o, |s| s.zoom = 4.0);
        assert_eq!(o.lens_source(), Some(part));
        let lens = o.lens_apart().unwrap();
        assert_eq!((lens.width(), lens.height()), (320.0, 240.0));
        let moved = (link(&o) - before).length();
        assert!(moved < 1.5, "as far away, in the same direction: {moved}");
        // In another shape, whose corners reach further.
        let gap = |o: &Object| {
            let lens = o.lens_apart().unwrap();
            let (a, b) = lens_link(part, lens, o.lens_shape()).unwrap();
            (b - a).length()
        };
        let before = gap(&o);
        for shape in [ShapeKind::Rectangle, ShapeKind::Ellipse] {
            restyle(&mut o, |s| s.shape = shape);
            assert!((gap(&o) - before).abs() < 0.1, "{shape:?}");
        }
        // In place over it, and beside it again.
        restyle(&mut o, |s| s.lens_apart = false);
        assert_eq!(o.lens_source(), None);
        assert_eq!(o.frame().unwrap().center(), part.center());
        restyle(&mut o, |s| s.lens_apart = true);
        assert_eq!(o.lens_source(), Some(part));
        assert!(link(&o).length() > 1.0, "apart from it");
        // Another property leaves both where they are.
        let before = o.kind.clone();
        restyle(&mut o, |s| s.width = 9.0);
        assert_eq!(o.kind, before);
    }

    /// As a slider or its arrow keys do: rounded to whole pixels at each step,
    /// the source shrank to a quarter.
    #[test]
    fn zooming_in_small_steps_ends_where_one_step_does() {
        for size in [Pt::new(41.0, 41.0), Pt::new(60.0, 17.0)] {
            let part = Rect::from_xywh(100.0, 250.0, size.x, size.y);
            let (mut slow, mut fast) = (
                drawn(part, 2.0, ShapeKind::Ellipse),
                drawn(part, 2.0, ShapeKind::Ellipse),
            );
            for percent in 201..=800 {
                restyle(&mut slow, |s| s.zoom = percent as f32 / 100.0);
            }
            restyle(&mut fast, |s| s.zoom = 8.0);
            let (a, b) = (slow.lens_apart().unwrap(), fast.lens_apart().unwrap());
            assert!((a.min - b.min).length() < 1.0, "{a:?} {b:?}");
            assert!((a.max - b.max).length() < 1.0, "{a:?} {b:?}");
            // An undo step for each, which rounds the lens.
            for percent in (200..800).rev() {
                restyle(&mut slow, |s| s.zoom = percent as f32 / 100.0);
                slow.align_to_pixels();
            }
            assert_eq!(slow.lens_source(), Some(part));
        }
    }

    /// Its bounds cover both, so without a size it counted as something.
    #[test]
    fn a_magnifier_of_no_size_is_nothing() {
        let part = Rect::from_xywh(100.0, 100.0, 60.0, 60.0);
        let mut o = drawn(part, 2.0, ShapeKind::Ellipse);
        assert!(!o.is_degenerate());
        if let ObjectKind::Magnify { source, .. } = &mut o.kind {
            *source = Some(Rect::from_xywh(100.0, 100.0, 0.0, 60.0));
        }
        assert!(o.is_degenerate());
    }

    /// Its far edge went over the image's, and the image grew.
    #[test]
    fn a_higher_zoom_keeps_the_lens_on_the_image() {
        let part = Rect::from_xywh(AREA.max.x - 400.0, 300.0, 60.0, 60.0);
        let mut o = drawn(part, 2.0, ShapeKind::Ellipse);
        restyle(&mut o, |s| s.zoom = 5.0);
        let lens = o.lens_apart().unwrap();
        assert_eq!((o.lens_source(), lens.width()), (Some(part), 300.0));
        assert!(
            AREA.contains(lens.min) && AREA.contains(lens.max),
            "{lens:?}"
        );
        assert!(lens_link(part, lens, ShapeKind::Ellipse).is_some());
        // Where it would lie over its source instead, it keeps its place.
        restyle(&mut o, |s| s.zoom = 8.0);
        let lens = o.lens_apart().unwrap();
        assert!(
            lens_link(part, lens, ShapeKind::Ellipse).is_some(),
            "{lens:?}"
        );
    }

    /// A Quick Style changes both at once.
    #[test]
    fn another_kind_and_zoom_at_once_show_the_same_part() {
        let part = Rect::from_xywh(100.0, 250.0, 80.0, 60.0);
        let mut o = drawn(part, 4.0, ShapeKind::Ellipse);
        for (apart, zoom) in [(false, 2.0), (true, 5.0), (false, 4.0), (true, 2.0)] {
            restyle(&mut o, |s| (s.lens_apart, s.zoom) = (apart, zoom));
            assert_eq!(o.lens_part(), Some(part), "{apart} {zoom}");
            let lens = o.lens_apart().or(o.frame()).unwrap();
            assert_eq!(lens.width(), 80.0 * zoom);
        }
    }

    /// Its middle was pushed away, or lost, as the zoom changed.
    #[test]
    fn a_lens_over_its_source_stays_there() {
        let part = Rect::from_xywh(400.0, 300.0, 60.0, 60.0);
        let mut o = drawn(part, 2.0, ShapeKind::Ellipse);
        if let ObjectKind::Magnify { rect, .. } = &mut o.kind {
            *rect = Rect::from_center(part.center() + Pt::new(1.0, 0.0), 60.0, 60.0);
        }
        for zoom in [3.0, 1.0, 8.0] {
            restyle(&mut o, |s| s.zoom = zoom);
            let d = o.lens_apart().unwrap().center() - part.center();
            assert!((d - Pt::new(1.0, 0.0)).length() < 0.1, "{zoom}: {d:?}");
        }
    }

    #[test]
    fn the_line_runs_from_edge_to_edge() {
        let source = Rect::from_xywh(100.0, 100.0, 60.0, 60.0);
        let lens = Rect::from_xywh(200.0, 200.0, 120.0, 120.0);
        let near = |a: Pt, b: Pt| (a - b).length() < 0.1;
        let (a, b) = lens_link(source, lens, ShapeKind::Rectangle).unwrap();
        assert!(near(a, source.max) && near(b, lens.min), "{a:?} {b:?}");
        let (a, b) = lens_link(source, lens, ShapeKind::Ellipse).unwrap();
        assert!((a.distance(source.center()) - 30.0).abs() < 0.1);
        assert!((b.distance(lens.center()) - 60.0).abs() < 0.1);
        // Touching, or one over the other: nothing to join.
        for by in [41.0, 100.0, 130.0] {
            let lens = lens.translate(Pt::new(-by, -by));
            assert!(lens_link(source, lens, ShapeKind::Rectangle).is_none());
        }
    }

    /// Its two shapes, anywhere in them, and the line between them.
    #[test]
    fn a_lens_apart_is_picked_in_both_shapes_and_on_the_line() {
        let part = Rect::from_xywh(100.0, 100.0, 80.0, 60.0);
        let mut o = drawn(part, 3.0, ShapeKind::Rectangle);
        let lens = o.lens_apart().unwrap();
        let (a, b) = lens_link(part, lens, ShapeKind::Rectangle).unwrap();
        for (p, on, on_lens) in [
            (part.center(), true, false),
            (part.min, true, false),
            ((a + b) * 0.5, true, false),
            (lens.center(), true, true),
            (lens.max, true, true),
            (Pt::new(20.0, 20.0), false, false),
            (Pt::new(lens.max.x, part.min.y), false, false),
        ] {
            assert_eq!(o.hit_test(p, 4.0), on, "{p:?}");
            assert_eq!(o.on_lens_apart(p, 4.0), on_lens, "{p:?}");
        }
        let all = o.bounds();
        assert!(all.contains(part.min) && all.contains(lens.max));
        let gap = b - a;
        // The source is resized, turned over too, and the lens follows.
        let to = Rect::new(Pt::new(100.0, 190.0), Pt::new(60.0, 100.0));
        o.set_frame(to);
        assert_eq!(o.lens_source(), Some(to.normalized()));
        let lens = o.lens_apart().unwrap();
        assert!((lens.width() - 120.0).abs() < 0.1 && (lens.height() - 270.0).abs() < 0.1);
        let (a, b) = lens_link(to.normalized(), lens, ShapeKind::Rectangle).unwrap();
        assert!((b - a - gap).length() < 1.5, "{gap:?} {a:?} {b:?}");
        // Moved, both go along.
        o.translate(Pt::new(5.0, 7.0));
        assert_eq!(o.lens_apart(), Some(lens.translate(Pt::new(5.0, 7.0))));
        assert_eq!(o.frame().unwrap().min, Pt::new(65.0, 107.0));
    }
}
