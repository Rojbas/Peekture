//! Lining objects up with each other while they are drawn, moved or
//! resized: which edges attract, and the guide lines that show it.

use peekture_doc::{Object, ObjectKind, Rect};

/// A line along edges that lie on one line, in document coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guide {
    pub vertical: bool,
    /// Where the line is: its x when vertical, else its y.
    pub at: f32,
    pub from: f32,
    pub to: f32,
}

/// The box an object is lined up by, its outline included. Lines, arrows and
/// freehand strokes have no edges to line up.
pub fn outline(o: &Object) -> Option<Rect> {
    match &o.kind {
        ObjectKind::Shape { rect }
        | ObjectKind::Text { rect, .. }
        | ObjectKind::Callout { rect, .. }
        | ObjectKind::Spotlight { rect, .. } => Some(rect.normalized().expand(o.outline_outset())),
        ObjectKind::Magnify { .. } => o.frame(),
        ObjectKind::Blur { rect }
        | ObjectKind::HighlightArea { rect }
        | ObjectKind::Stamp { rect }
        | ObjectKind::Image { rect, .. } => Some(rect.normalized()),
        ObjectKind::Step { .. } => Some(o.outer_bounds()),
        ObjectKind::Arrow { .. }
        | ObjectKind::Line { .. }
        | ObjectKind::Pen { .. }
        | ObjectKind::Highlight { .. } => None,
    }
}

/// The boxes others line up with: [`outline`], and a magnifier's lens where
/// that is apart.
pub fn outlines(o: &Object) -> impl Iterator<Item = Rect> {
    outline(o).into_iter().chain(o.lens_apart())
}

/// The left and right (or top and bottom) edges of `rects`, on whole pixels.
pub fn edges(rects: &[Rect], vertical: bool) -> impl Iterator<Item = f32> {
    rects.iter().flat_map(move |r| {
        let (a, b) = span(r, vertical);
        [a.round(), b.round()]
    })
}

/// The offset within `tol` that is closest to none; none with `tol` 0.
pub fn closest(offsets: impl Iterator<Item = f32>, tol: f32) -> Option<f32> {
    offsets
        .filter(|d| tol > 0.0 && d.abs() <= tol)
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
}

/// A guide for every edge of `r` that one of `others` shares: through all of
/// `image`, and over those that share it where they reach out of it.
pub fn guides(r: Rect, others: &[Rect], image: Rect) -> Vec<Guide> {
    let mut out = Vec::new();
    for vertical in [true, false] {
        let (a, b) = span(&r, vertical);
        for at in [a, b] {
            let sharing = others.iter().filter(|o| {
                let (c, d) = span(o, vertical);
                (c - at).abs() <= 0.5 || (d - at).abs() <= 0.5
            });
            let reach = sharing.map(|o| span(o, !vertical)).reduce(join);
            if let Some(reach) = reach {
                let along = join(reach, span(&r, !vertical));
                let (from, to) = join(along, span(&image, !vertical));
                out.push(Guide {
                    vertical,
                    at,
                    from,
                    to,
                });
            }
        }
    }
    out
}

fn span(r: &Rect, vertical: bool) -> (f32, f32) {
    if vertical {
        (r.min.x, r.max.x)
    } else {
        (r.min.y, r.max.y)
    }
}

fn join(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    (a.0.min(b.0), a.1.max(b.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guide_runs_through_the_image_and_over_all_that_share_the_edge() {
        let image = Rect::from_xywh(0.0, 0.0, 300.0, 250.0);
        let small = Rect::from_xywh(30.0, 0.0, 50.0, 50.0);
        let r = Rect::from_xywh(100.0, 50.0, 40.0, 20.0);
        let same_top = Rect::from_xywh(10.0, 50.0, 30.0, 35.0);
        let elsewhere = Rect::from_xywh(200.0, 200.0, 5.0, 5.0);
        let top = |from, to| Guide {
            vertical: false,
            at: 50.0,
            from,
            to,
        };
        let others = [same_top, elsewhere];
        assert_eq!(guides(r, &others, image), [top(0.0, 300.0)]);
        assert_eq!(guides(r, &others, small), [top(10.0, 140.0)]);
        assert_eq!(guides(r, &[elsewhere], image), []);
    }

    #[test]
    fn the_closest_edge_wins() {
        assert_eq!(closest([5.0, -2.0, 3.0].into_iter(), 6.0), Some(-2.0));
        assert_eq!(closest([7.0].into_iter(), 6.0), None);
        assert_eq!(closest([0.0].into_iter(), 0.0), None);
    }
}
