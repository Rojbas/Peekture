//! The Selection tool: a part of the image, of any shape, becomes a movable
//! Image object, and what is left behind is empty or filled from around it.
//!
//! The edge of a curved or slanted shape is soft: the piece takes of such a
//! pixel what the shape covers of it, and the image keeps the rest. Drawn
//! round a round object the shape thus takes its soft edge with it: an image
//! that kept those pixels whole showed a ring where the object had been
//! (`a_round_object_leaves_no_ring`). What it costs is a faint line where a
//! piece is put back exactly. Filled, all the shape touches is filled.

use crate::{autofill, ops};
use autofill::Shown;
use image::{Rgba, RgbaImage, imageops};
use peekture_doc::{Document, Object, Pt, Rect};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Shapes the Selection tool draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectShape {
    #[default]
    Rectangle,
    Ellipse,
    Polygon,
    Lasso,
}

impl SelectShape {
    pub const ALL: [Self; 4] = [Self::Rectangle, Self::Ellipse, Self::Polygon, Self::Lasso];

    pub fn name(self) -> &'static str {
        match self {
            Self::Rectangle => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Polygon => "Polygon",
            Self::Lasso => "Freehand",
        }
    }
}

/// What a selection leaves behind where it was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LiftFill {
    /// Nothing: the canvas colour, transparent unless one was set.
    #[default]
    Transparent,
    /// The surroundings, continued.
    AutoFill,
}

/// How the Selection tool selects, as set in its panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SelectionOptions {
    pub shape: SelectShape,
    /// The edges of a box go to clear edges in the picture.
    pub snap: bool,
    pub fill: LiftFill,
}

/// The most points of a polygon or a freehand outline.
pub const MAX_POINTS: usize = 10_000;

/// What to lift.
#[derive(Clone, Debug, PartialEq)]
pub enum LiftShape {
    /// On whole pixels: every pixel it touches.
    Rect(Rect),
    /// The ellipse in this box.
    Ellipse(Rect),
    /// Closed from the last point to the first.
    Polygon(Vec<Pt>),
}

impl LiftShape {
    /// The outline of a soft-edged shape; none for a rectangle.
    fn outline(&self) -> Option<Vec<Pt>> {
        match self {
            Self::Rect(_) => None,
            Self::Ellipse(r) => Some(ellipse(r.normalized(), 1024)),
            Self::Polygon(p) => Some(p.clone()),
        }
    }

    /// Whether `p` is inside, as [`lift`] takes it: a part the outline goes
    /// round twice is.
    pub fn holds(&self, p: Pt) -> bool {
        match self {
            Self::Rect(r) => r.normalized().contains(p),
            Self::Ellipse(r) => {
                let (r, c) = (r.normalized(), r.normalized().center());
                let across = (p.x - c.x) / (r.width() * 0.5);
                let down = (p.y - c.y) / (r.height() * 0.5);
                across * across + down * down <= 1.0
            }
            Self::Polygon(points) => {
                let ends = points.iter().zip(points.iter().cycle().skip(1));
                let turns = ends.map(|(a, b)| {
                    if (a.y <= p.y) == (b.y <= p.y) {
                        return 0;
                    }
                    let x = a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x);
                    match (x > p.x, a.y < b.y) {
                        (false, _) => 0,
                        (true, true) => 1,
                        (true, false) => -1,
                    }
                });
                turns.sum::<i32>() != 0
            }
        }
    }

    fn bounds(&self) -> Option<Rect> {
        let corners = |r: &Rect| vec![r.min, r.max];
        let points = match self {
            Self::Rect(r) | Self::Ellipse(r) => &corners(r),
            Self::Polygon(p) if (3..=MAX_POINTS).contains(&p.len()) => p,
            Self::Polygon(_) => return None,
        };
        if !points.iter().all(|p| p.x.is_finite() && p.y.is_finite()) {
            return None;
        }
        let boxes = points.iter().map(|p| Rect::new(*p, *p));
        boxes.reduce(|a, b| a.union(&b))
    }
}

/// `n` points round the ellipse in `r`.
pub fn ellipse(r: Rect, n: usize) -> Vec<Pt> {
    let (c, a, b) = (r.center(), r.width() * 0.5, r.height() * 0.5);
    (0..n)
        .map(|i| {
            let (sin, cos) = (i as f32 / n as f32 * std::f32::consts::TAU).sin_cos();
            Pt::new(c.x + a * cos, c.y + b * sin)
        })
        .collect()
}

/// Bytes a lift takes on an image of `image` bytes: the changed copy of the
/// image and the piece; for a soft edge and for a fill also a byte a pixel,
/// and for a fill what shows of the image near it and what it is worked out
/// with.
pub fn room(image: u64, shape: &LiftShape, fill: LiftFill) -> u64 {
    let soft = !matches!(shape, LiftShape::Rect(_));
    let fills = u64::from(fill == LiftFill::AutoFill);
    let maps = (u64::from(soft) + fills) * (image / 4);
    let work = image.saturating_mul(8).min(autofill::GRID_BYTES);
    image
        .saturating_mul(2 + 2 * fills)
        .saturating_add(maps)
        .saturating_add(fills * work)
}

/// What is to be seen in `area`, or more, where objects lie over it; none
/// where the image itself is.
fn shown(doc: &Document, area: Rect) -> Option<Shown> {
    let size = (doc.width(), doc.height());
    let all = |o: &Object| peekture_render::drawn_bounds(o, size).all;
    if ops::drawn_in(doc, &area, all).is_empty() {
        return None;
    }
    let (x, y, w, h) = area.to_pixel_bounds(size.0, size.1)?;
    let mut cache = peekture_render::RenderCache::new();
    let part = cache.render_region(doc, (x, y, x + w, y + h), 0);
    let (x, y, pixels) = match part {
        Some(((x, y, ..), pm)) => (x, y, peekture_render::pixmap_into_image(pm)),
        None => (0, 0, peekture_render::flatten(doc)),
    };
    Some(Shown { x, y, pixels })
}

/// The whole image as it is to be seen, for [`crate::edges::snap_box`].
pub fn seen(doc: &Document) -> Arc<RgbaImage> {
    match shown(doc, doc.bounds()) {
        None => doc.base.clone(),
        Some(s) => Arc::new(s.pixels),
    }
}

/// Lift what shows inside `shape` into a movable Image object, and fill the
/// hole. `None`, with nothing changed, when it holds no whole pixel of the
/// image.
pub fn lift(doc: &mut Document, shape: &LiftShape, fill: LiftFill) -> Option<u64> {
    let (x, y, w, h) = shape.bounds()?.to_pixel_bounds(doc.width(), doc.height())?;
    let cover = shape.outline().map(|p| coverage(&p, (x, y, w, h)));
    if cover.as_ref().is_some_and(|c| !c.contains(&255)) {
        return None;
    }
    let r = Rect::from_xywh(x as f32, y as f32, w as f32, h as f32);
    // The selection takes everything visible inside it, objects included,
    // also a shadow or an outline of one beside it, and the dimming of a
    // spotlight anywhere: the piece was at full brightness once lifted.
    let size = (doc.width(), doc.height());
    let drawn = |o: &peekture_doc::Object| peekture_render::drawn_bounds(o, size).all;
    let mut hit = ops::drawn_in(doc, &r, drawn);
    if let Some(c) = &cover {
        // Not one that is only in a corner of the box around the shape.
        hit.retain(|id| {
            let o = doc.get(*id);
            o.is_some_and(|o| touches(c, (x, y, w, h), &drawn(o)))
        });
    }
    ops::flatten_objects(doc, &hit);
    let mut piece = imageops::crop_imm(&*doc.base, x, y, w, h).to_image();
    let empty = ops::rgba(doc.canvas_color);
    let near = (fill == LiftFill::AutoFill).then(|| shown(doc, r.expand(autofill::REACH as f32)));
    let base = doc.base_mut();
    match &cover {
        None => {
            let hole = RgbaImage::from_pixel(w, h, empty);
            imageops::replace(base, &hole, i64::from(x), i64::from(y));
        }
        Some(cover) => {
            let (wide, across) = (base.width() as usize * 4, w as usize);
            let left = base.par_chunks_exact_mut(wide).skip(y as usize);
            let rows = piece.par_chunks_exact_mut(across * 4).zip(left);
            rows.zip(cover.par_chunks_exact(across))
                .for_each(|((taken, left), cover)| {
                    let left = left.as_chunks_mut::<4>().0.iter_mut().skip(x as usize);
                    let taken = taken.as_chunks_mut::<4>().0.iter_mut();
                    for ((taken, left), c) in taken.zip(left).zip(cover) {
                        match *c {
                            0 => *taken = [0; 4],
                            255 => *left = empty.0,
                            c => {
                                let part = f32::from(c) / 255.0;
                                *left = autofill::mixed(Rgba(*taken), empty, part).0;
                                taken[3] = share(taken[3], c);
                            }
                        }
                    }
                });
        }
    }
    if let Some(near) = near {
        // With nothing around it the hole stays empty.
        autofill::fill(base, near.as_ref(), (x, y, w, h), cover.as_deref());
    }
    Some(ops::add_picture(doc, r, Arc::new(piece)))
}

/// The alpha of the piece where it covers `c` of a pixel with alpha `whole`.
fn share(whole: u8, c: u8) -> u8 {
    ((u32::from(whole) * u32::from(c) + 127) / 255) as u8
}

/// Whether the shape covering `cover` of the box `(x, y, w, h)` has a pixel
/// in `area`.
fn touches(cover: &[u8], (x, y, w, h): (u32, u32, u32, u32), area: &Rect) -> bool {
    let at = area.translate(Pt::new(-(x as f32), -(y as f32)));
    let Some((x, y, aw, ah)) = at.to_pixel_bounds(w, h) else {
        return false;
    };
    let rows = cover.chunks_exact(w as usize);
    let mut rows = rows.skip(y as usize).take(ah as usize);
    rows.any(|row| {
        let mut part = row.iter().skip(x as usize).take(aw as usize);
        part.any(|c| *c > 0)
    })
}

/// An edge of an outline, from its upper end down.
struct Edge {
    top: f32,
    bottom: f32,
    /// x at `top`, and its change per row.
    x: f32,
    slope: f32,
    /// 1 when the outline goes down along it, -1 when up.
    way: f32,
}

/// How much of each pixel of the box `(x, y, w, h)` the closed outline
/// covers, 0 to 255: the exact area, each row summed up from the edges that
/// cross it. A part the outline goes round twice is inside.
fn coverage(points: &[Pt], (x, y, w, h): (u32, u32, u32, u32)) -> Vec<u8> {
    let at = Pt::new(x as f32, y as f32);
    let ends = points.iter().zip(points.iter().cycle().skip(1));
    let mut edges: Vec<Edge> = ends
        .map(|(a, b)| (*a - at, *b - at))
        .filter(|(a, b)| a.y != b.y)
        .map(|(a, b)| {
            let (way, a, b) = if a.y < b.y { (1.0, a, b) } else { (-1.0, b, a) };
            Edge {
                top: a.y,
                bottom: b.y,
                x: a.x,
                slope: (b.x - a.x) / (b.y - a.y),
                way,
            }
        })
        .collect();
    edges.sort_by(|a, b| a.top.total_cmp(&b.top));
    let width = w as usize;
    let mut out = vec![0u8; width * h as usize];
    const BAND: usize = 64;
    let bands = out.par_chunks_mut(width * BAND).enumerate();
    bands.for_each(|(i, out)| cover_rows(&edges, i * BAND, width, out));
    out
}

/// The rows of `out`, `width` wide, from row `first` on. `edges` by their top.
fn cover_rows(edges: &[Edge], first: usize, width: usize, out: &mut [u8]) {
    let mut edges = edges.iter().peekable();
    let mut crossing: Vec<&Edge> = Vec::new();
    // What each pixel adds to the sum along the row.
    let mut steps = vec![0f32; width + 2];
    for (row, out) in (first..).zip(out.chunks_exact_mut(width)) {
        let (top, bottom) = (row as f32, row as f32 + 1.0);
        while let Some(e) = edges.next_if(|e| e.top < bottom) {
            crossing.push(e);
        }
        crossing.retain(|e| e.bottom > top);
        steps.fill(0.0);
        for e in &crossing {
            let (from, to) = (e.top.max(top), e.bottom.min(bottom));
            let x_at = |y: f32| (e.x + (y - e.top) * e.slope).clamp(0.0, width as f32);
            add_edge(&mut steps, x_at(from), x_at(to), (to - from) * e.way);
        }
        let mut sum = 0.0;
        for (c, step) in out.iter_mut().zip(&steps) {
            sum += step;
            *c = (sum.abs().min(1.0) * 255.0 + 0.5) as u8;
        }
    }
}

/// Add an edge from `a` to `b` (x) that crosses `height` of a row: what is
/// right of it is inside.
fn add_edge(steps: &mut [f32], a: f32, b: f32, height: f32) {
    let (lo, hi) = (a.min(b), a.max(b));
    let first = lo.floor() as usize;
    let last = (hi.ceil() as usize).max(first + 1);
    let mut before = 0.0;
    // The area right of the edge within each pixel it crosses; past the last
    // one, all of the height.
    for (i, step) in (first..=last).zip(steps.iter_mut().skip(first)) {
        let area = if i == last {
            height
        } else {
            height * right_of(lo - i as f32, hi - i as f32)
        };
        *step += area - before;
        before = area;
    }
}

/// How much of a pixel (0 to 1 across) lies right of an edge that goes evenly
/// from `lo` to `hi` over its height.
fn right_of(lo: f32, hi: f32) -> f32 {
    if hi - lo < 1e-6 {
        return (1.0 - lo).clamp(0.0, 1.0);
    }
    // The mean of (1 - x) held within 0 and 1, over x from lo to hi.
    let (a, b) = (lo.clamp(0.0, 1.0), hi.clamp(0.0, 1.0));
    let left = (hi.min(0.0) - lo).max(0.0);
    let within = (b - a) * (1.0 - (a + b) * 0.5);
    (left + within) / (hi - lo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use peekture_doc::{Color, ObjectKind, Style};

    fn photo(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            Rgba([(x * 5) as u8, (y * 7) as u8, (x * y) as u8, 255])
        })
    }

    fn pts<const N: usize>(p: [(f32, f32); N]) -> Vec<Pt> {
        p.map(|(x, y)| Pt::new(x, y)).to_vec()
    }

    fn shapes() -> [(&'static str, LiftShape); 4] {
        // The last one goes out over the edges of the image and crosses itself.
        let odd = [(-20.0, 10.0), (70.0, 12.0), (30.0, -9.0), (25.0, 60.0)];
        [
            (
                "rectangle",
                LiftShape::Rect(Rect::from_xywh(10.0, 8.0, 30.0, 20.0)),
            ),
            (
                "ellipse",
                LiftShape::Ellipse(Rect::from_xywh(10.3, 8.0, 30.0, 21.5)),
            ),
            (
                "polygon",
                LiftShape::Polygon(pts([(5.0, 5.0), (50.5, 12.0), (20.0, 38.0)])),
            ),
            ("freehand", LiftShape::Polygon(pts(odd))),
        ]
    }

    /// `holds` agrees with what is lifted, at the middle of every pixel that
    /// is wholly in or out.
    #[test]
    fn a_shape_holds_what_is_lifted() {
        for (name, shape) in shapes() {
            let mut d = Document::new(photo(60, 40));
            let id = lift(&mut d, &shape, LiftFill::Transparent).expect(name);
            let (area, pixels) = piece(&d, id);
            for (x, y, p) in pixels.enumerate_pixels() {
                let middle = Pt::new(x as f32 + 0.5, y as f32 + 0.5) + area.min;
                if matches!(p.0[3], 0 | 255) {
                    assert_eq!(shape.holds(middle), p.0[3] == 255, "{name} {x},{y}");
                }
            }
        }
    }

    fn piece(d: &Document, id: u64) -> (Rect, &RgbaImage) {
        match d.get(id).map(|o| &o.kind) {
            Some(ObjectKind::Image { rect, pixels }) => (*rect, pixels),
            _ => panic!("no image"),
        }
    }

    /// Exactly for a rectangle; along a soft edge up to a quarter of the
    /// light comes through, or of the fill.
    #[test]
    fn a_piece_put_back_leaves_no_seam() {
        for (name, shape) in shapes() {
            for fill in [LiftFill::Transparent, LiftFill::AutoFill] {
                let mut d = Document::new(photo(60, 40));
                let was = d.base.clone();
                let id = lift(&mut d, &shape, fill).expect(name);
                assert!(d.base != was, "{name}: a hole");
                let (area, soft) = {
                    let (area, pixels) = piece(&d, id);
                    (area, pixels.clone())
                };
                let now = peekture_render::flatten(&d);
                for (x, y, p) in now.enumerate_pixels() {
                    let at = (
                        x.wrapping_sub(area.min.x as u32),
                        y.wrapping_sub(area.min.y as u32),
                    );
                    let a = soft.get_pixel_checked(at.0, at.1).map_or(0, |p| p.0[3]);
                    let was = was.get_pixel(x, y);
                    let off = p.0.iter().zip(was.0).map(|(a, b)| a.abs_diff(b)).max();
                    if matches!(a, 0 | 255) {
                        assert!(off <= Some(1), "{name} {fill:?} {x},{y}: {p:?} was {was:?}");
                    } else if fill == LiftFill::Transparent {
                        assert!(p.0[3] >= 190, "{name} {x},{y}: {p:?}");
                    }
                }
            }
        }
    }

    /// A round picture with a soft edge, as every avatar has.
    fn avatar() -> RgbaImage {
        RgbaImage::from_fn(120, 100, |x, y| {
            let far = (x as f32 + 0.5 - 60.0).hypot(y as f32 + 0.5 - 50.0);
            let on = (30.5 - far).clamp(0.0, 1.0);
            let c = |back: f32, c: f32| (back + (c - back) * on).round() as u8;
            Rgba([c(255.0, 26.0), c(255.0, 115.0), c(255.0, 232.0), 255])
        })
    }

    #[test]
    fn a_round_object_leaves_no_ring() {
        let ring = ellipse(Rect::from_xywh(29.5, 19.5, 61.0, 61.0), 90);
        for (name, shape) in [
            (
                "exact",
                LiftShape::Ellipse(Rect::from_xywh(29.5, 19.5, 61.0, 61.0)),
            ),
            (
                "a little large",
                LiftShape::Ellipse(Rect::from_xywh(29.0, 19.0, 62.0, 62.0)),
            ),
            (
                "a little small",
                LiftShape::Ellipse(Rect::from_xywh(30.0, 20.0, 60.0, 60.0)),
            ),
            ("freehand", LiftShape::Polygon(ring)),
        ] {
            let mut d = Document::new(avatar());
            let id = lift(&mut d, &shape, LiftFill::AutoFill).unwrap();
            d.objects.retain(|o| o.id != id);
            let blue = d.base.pixels().map(|p| 255 - p.0[0]).max().unwrap();
            // What a shape drawn too small does not touch stays.
            let most = if name == "a little small" { 60 } else { 12 };
            assert!(blue <= most, "{name}: {blue}");
            assert_eq!(d.base.get_pixel(60, 50).0, [255; 4], "{name}");

            let mut d = Document::new(avatar());
            lift(&mut d, &shape, LiftFill::Transparent).unwrap();
            // No more of the object than half a pixel's worth is left, and
            // that in its own colour.
            for p in d.base.pixels().filter(|p| p.0[0] < 200) {
                let left = (255.0 - f32::from(p.0[0])) / 229.0 * f32::from(p.0[3]) / 255.0;
                let most = if name == "a little small" { 0.7 } else { 0.3 };
                assert!(left <= most, "{name}: {p:?}");
            }
            assert_eq!(d.base.get_pixel(60, 50).0, [0; 4]);
        }
    }

    /// The image is still red beneath the black bars beside the hole.
    #[test]
    fn what_a_redaction_hides_does_not_show_in_the_fill() {
        let secret = RgbaImage::from_fn(300, 200, |x, y| {
            let red =
                (100..160).contains(&y) && ((25..109).contains(&x) || (191..275).contains(&x));
            Rgba(if red { [220, 20, 60, 255] } else { [255; 4] })
        });
        let bar = |x: f32| ObjectKind::Shape {
            rect: Rect::from_xywh(x, 95.0, 90.0, 70.0),
        };
        let style = Style {
            shadow: false,
            width: 0.0,
            stroke: Color::BLACK,
            fill: Color::BLACK,
            ..Style::default()
        };
        for round in [false, true] {
            let mut d = Document::new(secret.clone());
            d.add(bar(20.0), style.clone());
            d.add(bar(190.0), style.clone());
            let area = Rect::from_xywh(110.0, 90.0, 80.0, 80.0);
            let shape = if round {
                LiftShape::Ellipse(area)
            } else {
                LiftShape::Rect(area)
            };
            lift(&mut d, &shape, LiftFill::AutoFill).unwrap();
            assert_eq!(d.objects.len(), 3, "the bars stay objects");
            let (x, y, w, h) = area.to_pixel_bounds(300, 200).unwrap();
            let hole = imageops::crop_imm(&*d.base, x, y, w, h).to_image();
            let (_, taken) = piece(&d, d.objects.last().unwrap().id);
            for (p, t) in hole.pixels().zip(taken.pixels()) {
                if t.0[3] > 0 {
                    assert!(p.0[0].abs_diff(p.0[2]) < 9, "{round}: {p:?}");
                }
            }
        }
    }

    #[test]
    fn the_edge_of_a_shape_is_soft_and_its_corners_stay() {
        let mut d = Document::new(photo(60, 40));
        let was = d.base.clone();
        let area = Rect::from_xywh(10.0, 5.0, 40.0, 30.0);
        let id = lift(&mut d, &LiftShape::Ellipse(area), LiftFill::Transparent).unwrap();
        let (rect, pixels) = piece(&d, id);
        assert_eq!(rect, area);
        assert_eq!(pixels.get_pixel(0, 0).0[3], 0);
        assert_eq!(pixels.get_pixel(20, 15), was.get_pixel(30, 20));
        let soft = pixels.pixels().filter(|p| !matches!(p.0[3], 0 | 255));
        assert!(soft.count() > 40);
        let covered: f32 = pixels.pixels().map(|p| f32::from(p.0[3]) / 255.0).sum();
        let exact = std::f32::consts::PI * 20.0 * 15.0;
        assert!((covered - exact).abs() < 1.0, "{covered}, not {exact}");
        assert_eq!(d.base.get_pixel(10, 5), was.get_pixel(10, 5));
        assert_eq!(d.base.get_pixel(30, 20).0, [0; 4]);
    }

    #[test]
    fn the_covered_area_is_exact() {
        let square = pts([(0.5, 0.5), (2.0, 0.5), (2.0, 2.0), (0.5, 2.0)]);
        assert_eq!(coverage(&square, (0, 0, 2, 2)), [64, 128, 128, 255]);
        let mut slope = pts([(0.0, 0.0), (4.0, 0.0), (0.0, 1.0)]);
        assert_eq!(coverage(&slope, (0, 0, 4, 1)), [223, 159, 96, 32]);
        // Drawn the other way round, the same.
        slope.reverse();
        assert_eq!(coverage(&slope, (0, 0, 4, 1)), [223, 159, 96, 32]);
    }

    /// The canvas colour, where one was set, is what a selection leaves.
    #[test]
    fn the_hole_is_the_canvas_colour() {
        for color in [Color::TRANSPARENT, Color::RED] {
            for (name, shape) in shapes() {
                let mut d = Document::new(photo(60, 40));
                d.canvas_color = color;
                lift(&mut d, &shape, LiftFill::Transparent).unwrap();
                assert_eq!(d.base.get_pixel(24, 16).0, color.to_array(), "{name}");
            }
        }
    }

    /// An object beside the ellipse, but in the box around it, stays an object.
    #[test]
    fn an_object_in_a_corner_of_the_box_stays_editable() {
        let mut d = Document::new(photo(100, 100));
        let style = Style {
            shadow: false,
            width: 1.0,
            ..Style::default()
        };
        let mut add = |at: f32| {
            let rect = Rect::from_xywh(at, at, 6.0, 6.0);
            d.add(ObjectKind::Shape { rect }, style.clone())
        };
        let (corner, middle) = (add(3.0), add(50.0));
        let all = LiftShape::Ellipse(d.bounds());
        lift(&mut d, &all, LiftFill::Transparent).unwrap();
        assert!(d.get(corner).is_some());
        assert!(d.get(middle).is_none());
    }

    #[test]
    fn what_holds_no_pixel_changes_nothing() {
        let far = Rect::from_xywh(500.0, 500.0, 20.0, 20.0);
        for shape in [
            LiftShape::Rect(far),
            LiftShape::Ellipse(far),
            LiftShape::Ellipse(Rect::from_xywh(5.0, 5.0, 0.0, 0.0)),
            LiftShape::Ellipse(Rect::from_xywh(f32::NAN, 5.0, 9.0, 9.0)),
            LiftShape::Rect(Rect::from_xywh(0.0, 5.0, f32::INFINITY, 9.0)),
            LiftShape::Polygon(vec![]),
            LiftShape::Polygon(pts([(1.0, 1.0), (30.0, 30.0)])),
            LiftShape::Polygon(pts([(1.0, 1.0), (30.0, 30.0), (20.0, 20.0)])),
            LiftShape::Polygon(pts([(f32::NAN, 1.0), (30.0, 0.0), (20.0, 20.0)])),
            LiftShape::Polygon(vec![Pt::new(1.0, 1.0); MAX_POINTS + 1]),
        ] {
            let mut d = Document::new(photo(60, 40));
            let was = d.clone();
            assert_eq!(lift(&mut d, &shape, LiftFill::AutoFill), None);
            assert!(d.same_as(&was));
        }
    }

    /// Nothing is around it to continue: it leaves an empty image either way.
    #[test]
    fn a_shape_far_larger_than_the_image_takes_all_of_it() {
        let r = Rect::from_xywh(-1e6, -1e6, 2e6, 2e6);
        let corners = pts([(-1e6, -1e6), (1e6, -1e6), (1e6, 1e6), (-1e6, 1e6)]);
        for shape in [
            LiftShape::Rect(r),
            LiftShape::Ellipse(r),
            LiftShape::Polygon(corners),
        ] {
            for fill in [LiftFill::Transparent, LiftFill::AutoFill] {
                let mut d = Document::new(photo(60, 40));
                let was = d.base.clone();
                let id = lift(&mut d, &shape, fill).unwrap();
                assert!(*piece(&d, id).1 == *was);
                assert!(d.base.pixels().all(|p| p.0 == [0; 4]));
            }
        }
    }
}
