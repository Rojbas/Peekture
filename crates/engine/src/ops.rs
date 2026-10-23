//! Image operations on a [`Document`]. Each function mutates the document in
//! place; callers record history before calling.

use image::{Rgba, RgbaImage, imageops};
use snapcraft_doc::{Color, Document, ObjectKind, Pt, Rect, Style};
use std::collections::VecDeque;
use std::sync::Arc;

fn rgba(c: Color) -> Rgba<u8> {
    Rgba(c.to_array())
}

/// Crop the canvas to `rect`; annotations keep their place on the image.
pub fn crop(doc: &mut Document, rect: Rect) -> bool {
    doc.original = None;
    let Some((x, y, w, h)) = rect.to_pixel_bounds(doc.width(), doc.height()) else {
        return false;
    };
    let cropped = imageops::crop_imm(&*doc.base, x, y, w, h).to_image();
    doc.base = Arc::new(cropped);
    doc.translate_objects(Pt::new(-(x as f32), -(y as f32)));
    true
}

/// Resample the image to `w`×`h`, scaling annotations to match.
pub fn resize(doc: &mut Document, w: u32, h: u32) {
    doc.original = None;
    if w == 0 || h == 0 || (w, h) == (doc.width(), doc.height()) {
        return;
    }
    let sx = w as f32 / doc.width() as f32;
    let sy = h as f32 / doc.height() as f32;
    let img = imageops::resize(&*doc.base, w, h, imageops::FilterType::Lanczos3);
    doc.base = Arc::new(img);
    for o in &mut doc.objects {
        o.scale(sx, sy);
    }
}

/// Grow (positive) or shrink (negative) each canvas side, filling new area
/// with `fill`. Objects keep their place on the image.
fn resize_canvas(
    doc: &mut Document,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    fill: Color,
) -> bool {
    let nw = doc.width() as i32 + left + right;
    let nh = doc.height() as i32 + top + bottom;
    if nw <= 0 || nh <= 0 {
        return false;
    }
    let mut img = RgbaImage::from_pixel(nw as u32, nh as u32, rgba(fill));
    imageops::replace(&mut img, &*doc.base, left as i64, top as i64);
    doc.base = Arc::new(img);
    doc.translate_objects(Pt::new(left as f32, top as f32));
    true
}

/// Image ▸ Canvas Size: grow or shrink each side with the canvas color.
/// The result becomes the new "original" area.
pub fn expand_canvas(doc: &mut Document, left: i32, top: i32, right: i32, bottom: i32) {
    let fill = doc.canvas_color;
    if resize_canvas(doc, left, top, right, bottom, fill) {
        doc.original = None;
    }
}

/// Reference-style auto-fit: the canvas grows (with transparent pixels) so every
/// annotation fits, and shrinks back when they move inwards again — but never
/// below the original capture area. Returns the (left, top, right, bottom)
/// change in pixels (negative = shrunk) if anything changed.
pub fn fit_canvas_to_objects(doc: &mut Document) -> Option<(i32, i32, i32, i32)> {
    let original = doc.original.unwrap_or_else(|| doc.bounds());
    let content = doc
        .objects
        .iter()
        .map(|o| {
            // Exactly what is visible: the object with its outline, plus
            // its drop shadow on the sides the shadow falls towards. No
            // spare margin, so an object on the border leaves the canvas alone.
            let mut r = o.bounds().expand(o.outline_outset());
            if o.style.shadow {
                let [dx, dy] = o.style.shadow_dir;
                let reach = snapcraft_render::SHADOW_REACH;
                match dx.signum() {
                    1 => r.max.x += reach,
                    -1 => r.min.x -= reach,
                    _ => {}
                }
                match dy.signum() {
                    1 => r.max.y += reach,
                    -1 => r.min.y -= reach,
                    _ => {}
                }
            }
            r
        })
        .fold(original, |a, b| a.union(&b));
    let b = doc.bounds();
    let left = (b.min.x - content.min.x.floor()) as i32;
    let top = (b.min.y - content.min.y.floor()) as i32;
    let right = (content.max.x.ceil() - b.max.x) as i32;
    let bottom = (content.max.y.ceil() - b.max.y) as i32;
    if (left, top, right, bottom) == (0, 0, 0, 0) {
        return None;
    }
    if !resize_canvas(doc, left, top, right, bottom, Color::TRANSPARENT) {
        return None;
    }
    let moved = original.translate(Pt::new(left as f32, top as f32));
    doc.original = (moved != doc.bounds()).then_some(moved);
    Some((left, top, right, bottom))
}

/// Flatten annotations into the pixels.
pub fn flatten(doc: &mut Document) {
    if doc.objects.is_empty() {
        return;
    }
    let img = snapcraft_render::flatten(doc);
    doc.base = Arc::new(img);
    doc.objects.clear();
    // Everything flattened is now image: the whole canvas becomes original.
    doc.original = None;
}

/// Flatten only the objects in `ids` into the pixels (keeping their stacking
/// order among themselves); all other objects stay editable.
pub fn flatten_objects(doc: &mut Document, ids: &[u64]) {
    if ids.is_empty() {
        return;
    }
    let mut only = doc.clone();
    only.objects.retain(|o| ids.contains(&o.id));
    if only.objects.is_empty() {
        return;
    }
    doc.base = Arc::new(snapcraft_render::flatten(&only));
    doc.objects.retain(|o| !ids.contains(&o.id));
    doc.original = None;
}

/// Ids of objects whose bounds overlap `r`.
pub fn objects_overlapping(doc: &Document, r: Rect) -> Vec<u64> {
    let r = r.normalized();
    doc.objects
        .iter()
        .filter(|o| !o.bounds().intersect(&r).is_empty())
        .map(|o| o.id)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Cw90,
    Ccw90,
    Half,
}

pub fn rotate(doc: &mut Document, r: Rotation) {
    doc.original = None;
    flatten(doc);
    let img = match r {
        Rotation::Cw90 => imageops::rotate90(&*doc.base),
        Rotation::Ccw90 => imageops::rotate270(&*doc.base),
        Rotation::Half => imageops::rotate180(&*doc.base),
    };
    doc.base = Arc::new(img);
}

pub fn flip(doc: &mut Document, horizontal: bool) {
    doc.original = None;
    flatten(doc);
    let img = if horizontal {
        imageops::flip_horizontal(&*doc.base)
    } else {
        imageops::flip_vertical(&*doc.base)
    };
    doc.base = Arc::new(img);
}

fn close(a: Rgba<u8>, b: Rgba<u8>, tol: i32) -> bool {
    (0..4).all(|i| (a.0[i] as i32 - b.0[i] as i32).abs() <= tol)
}

/// Bounding box of pixels that differ from the top-left corner color.
pub fn content_bounds(img: &RgbaImage, tol: i32) -> Option<Rect> {
    let bg = *img.get_pixel(0, 0);
    let (w, h) = img.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if !close(*p, bg, tol) {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    (x1 > x0 && y1 > y0)
        .then(|| Rect::from_xywh(x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32))
}

/// Remove uniform borders around the content (Image ▸ Trim).
pub fn trim(doc: &mut Document) -> bool {
    match content_bounds(&doc.base, 8) {
        Some(r) if r != doc.bounds() => crop(doc, r),
        _ => false,
    }
}

/// How Cut Out joins the two parts: edge to edge, or with a narrow see-through
/// gap shaped like a wave or saw teeth, so the cut stays visible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Seam {
    #[default]
    Straight,
    Wave,
    Saw,
}

impl Seam {
    pub const ALL: [Seam; 3] = [Seam::Straight, Seam::Wave, Seam::Saw];
    /// How far the seam swings to either side of the cut line, in pixels.
    pub const AMPLITUDE: f32 = 5.0;
    /// Length of one wave or tooth along the cut, in pixels.
    pub const PERIOD: f32 = 28.0;
    /// Width of the see-through gap, in pixels.
    pub const GAP: f32 = 6.0;

    pub fn name(self) -> &'static str {
        match self {
            Seam::Straight => "Straight",
            Seam::Wave => "Wave",
            Seam::Saw => "Saw",
        }
    }

    /// Offset of the seam from the cut line at `along` pixels along it.
    pub fn offset(self, along: f32) -> f32 {
        let t = along / Self::PERIOD;
        let f = match self {
            Seam::Straight => 0.0,
            Seam::Wave => (t * std::f32::consts::TAU).sin(),
            // Triangle wave: up and down in straight lines.
            Seam::Saw => 1.0 - 4.0 * ((t + 0.25).rem_euclid(1.0) - 0.5).abs(),
        };
        f * Self::AMPLITUDE
    }
}

/// Cut Out: remove the horizontal (`vertical == false`) or vertical band
/// `[from, to)` and join the remaining parts along `seam`.
pub fn cut_out(doc: &mut Document, vertical: bool, from: f32, to: f32, seam: Seam) -> bool {
    doc.original = None;
    let (w, h) = (doc.width(), doc.height());
    let limit = if vertical { w } else { h };
    let a = from.min(to).round().clamp(0.0, limit as f32) as u32;
    let b = from.max(to).round().clamp(0.0, limit as f32) as u32;
    // A band across the whole image leaves its first row or column: an
    // image cannot be empty.
    let a = if a == 0 && b >= limit { 1.min(b) } else { a };
    let band = b - a;
    if band == 0 || limit <= 1 {
        return false;
    }
    // Objects overlapping the band are cut too: flatten them first.
    let band_rect = if vertical {
        Rect::from_xywh(a as f32, 0.0, band as f32, h as f32)
    } else {
        Rect::from_xywh(0.0, a as f32, w as f32, band as f32)
    };
    let hit = objects_overlapping(doc, band_rect);
    flatten_objects(doc, &hit);
    let src = &*doc.base;
    let mut img = if vertical {
        let mut out = RgbaImage::new(w - band, h);
        imageops::replace(
            &mut out,
            &imageops::crop_imm(src, 0, 0, a, h).to_image(),
            0,
            0,
        );
        imageops::replace(
            &mut out,
            &imageops::crop_imm(src, b, 0, w - b, h).to_image(),
            a as i64,
            0,
        );
        out
    } else {
        let mut out = RgbaImage::new(w, h - band);
        imageops::replace(
            &mut out,
            &imageops::crop_imm(src, 0, 0, w, a).to_image(),
            0,
            0,
        );
        imageops::replace(
            &mut out,
            &imageops::crop_imm(src, 0, b, w, h - b).to_image(),
            0,
            a as i64,
        );
        out
    };
    if seam != Seam::Straight {
        cut_seam_gap(&mut img, vertical, a as f32, seam);
    }
    doc.base = Arc::new(img);
    let shift = if vertical {
        Pt::new(-(band as f32), 0.0)
    } else {
        Pt::new(0.0, -(band as f32))
    };
    for o in &mut doc.objects {
        let c = o.bounds().center();
        let pos = if vertical { c.x } else { c.y };
        if pos >= b as f32 {
            o.translate(shift);
        }
    }
    true
}

/// Make the pixels along a Cut Out seam at `at` see-through: a band [`Seam::GAP`]
/// wide that follows `seam`, with soft (anti-aliased) edges.
fn cut_seam_gap(img: &mut RgbaImage, vertical: bool, at: f32, seam: Seam) {
    let (w, h) = img.dimensions();
    let (along_len, across_len) = if vertical { (h, w) } else { (w, h) };
    let half = Seam::GAP / 2.0;
    let reach = (Seam::AMPLITUDE + half + 1.0).ceil();
    let lo = (at - reach).max(0.0) as u32;
    let hi = ((at + reach).ceil() as u32).min(across_len);
    for along in 0..along_len {
        let centre = at + seam.offset(along as f32 + 0.5);
        for across in lo..hi {
            let d = (across as f32 + 0.5 - centre).abs() - half;
            if d >= 1.0 {
                continue;
            }
            let keep = d.max(0.0);
            let (x, y) = if vertical {
                (across, along)
            } else {
                (along, across)
            };
            let p = img.get_pixel_mut(x, y);
            p.0[3] = (p.0[3] as f32 * keep).round() as u8;
        }
    }
}

/// Flood fill on the base pixels starting at `p` (Fill tool).
pub fn flood_fill(doc: &mut Document, p: Pt, color: Color, tolerance: i32) -> bool {
    let (w, h) = (doc.width(), doc.height());
    if p.x < 0.0 || p.y < 0.0 || p.x >= w as f32 || p.y >= h as f32 {
        return false;
    }
    let (sx, sy) = (p.x as u32, p.y as u32);
    let target = *doc.base.get_pixel(sx, sy);
    let fill = rgba(color);
    if close(target, fill, 0) {
        return false;
    }
    let img = doc.base_mut();
    let mut seen = vec![false; (w * h) as usize];
    let mut q = VecDeque::from([(sx, sy)]);
    seen[(sy * w + sx) as usize] = true;
    while let Some((x, y)) = q.pop_front() {
        img.put_pixel(x, y, fill);
        let neighbors = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        for (nx, ny) in neighbors {
            if nx < w && ny < h {
                let i = (ny * w + nx) as usize;
                if !seen[i] && close(*img.get_pixel(nx, ny), target, tolerance) {
                    seen[i] = true;
                    q.push_back((nx, ny));
                }
            }
        }
    }
    true
}

/// Eraser: paint the canvas color along a segment with a round brush.
///
/// Returns the pixel rectangle (x, y, width, height) that may have changed,
/// so the display can refresh just that part.
pub fn erase_segment(
    doc: &mut Document,
    a: Pt,
    b: Pt,
    radius: f32,
) -> Option<(u32, u32, u32, u32)> {
    let color = rgba(doc.canvas_color);
    let (w, h) = (doc.width() as i32, doc.height() as i32);
    let img = doc.base_mut();
    let r = radius.max(1.0);
    let bb = Rect::from_points(a, b).expand(r + 1.0);
    let x0 = (bb.min.x.floor() as i32).max(0);
    let y0 = (bb.min.y.floor() as i32).max(0);
    let x1 = (bb.max.x.ceil() as i32).min(w);
    let y1 = (bb.max.y.ceil() as i32).min(h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    for y in y0..y1 {
        for x in x0..x1 {
            let p = Pt::new(x as f32 + 0.5, y as f32 + 0.5);
            if snapcraft_doc::Pt::distance(p, nearest(p, a, b)) <= r {
                img.put_pixel(x as u32, y as u32, color);
            }
        }
    }
    Some((x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}

fn nearest(p: Pt, a: Pt, b: Pt) -> Pt {
    let ab = b - a;
    let len2 = ab.x * ab.x + ab.y * ab.y;
    if len2 <= f32::EPSILON {
        return a;
    }
    let t = (((p.x - a.x) * ab.x + (p.y - a.y) * ab.y) / len2).clamp(0.0, 1.0);
    a + ab * t
}

/// Lift the pixels under `rect` into a movable Image object (Selection tool).
/// The hole is filled with the canvas color.
pub fn lift_selection(doc: &mut Document, rect: Rect) -> Option<u64> {
    let (x, y, w, h) = rect.to_pixel_bounds(doc.width(), doc.height())?;
    // The selection takes everything visible inside it, objects included.
    let hit = objects_overlapping(doc, rect);
    flatten_objects(doc, &hit);
    let pixels = imageops::crop_imm(&*doc.base, x, y, w, h).to_image();
    let hole = RgbaImage::from_pixel(w, h, rgba(doc.canvas_color));
    imageops::replace(doc.base_mut(), &hole, x as i64, y as i64);
    let r = Rect::from_xywh(x as f32, y as f32, w as f32, h as f32);
    let style = Style {
        shadow: false,
        ..Style::default()
    };
    Some(doc.add(
        ObjectKind::Image {
            rect: r,
            pixels: Arc::new(pixels),
        },
        style,
    ))
}

/// Copy the flattened pixels under `rect`.
pub fn copy_region(doc: &Document, rect: Rect) -> Option<RgbaImage> {
    let flat = snapcraft_render::flatten(doc);
    let (x, y, w, h) = rect.to_pixel_bounds(flat.width(), flat.height())?;
    Some(imageops::crop_imm(&flat, x, y, w, h).to_image())
}

/// Paste an image as a floating object, centered at `at` (or the canvas).
pub fn paste_image(doc: &mut Document, img: RgbaImage, at: Option<Pt>) -> u64 {
    let c = at.unwrap_or_else(|| doc.bounds().center());
    let (w, h) = (img.width() as f32, img.height() as f32);
    let r = Rect::from_center(c, w * 0.5, h * 0.5);
    let style = Style {
        shadow: false,
        ..Style::default()
    };
    doc.add(
        ObjectKind::Image {
            rect: r,
            pixels: Arc::new(img),
        },
        style,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(w: u32, h: u32) -> Document {
        Document::new(RgbaImage::from_pixel(w, h, Rgba([255, 255, 255, 255])))
    }

    #[test]
    fn the_canvas_grows_by_what_is_visible_and_no_more() {
        let rect = Rect::from_xywh(40.0, 40.0, 60.0, 60.0);
        let plain = Style {
            shadow: false,
            width: 0.0,
            ..Style::default()
        };

        // No shadow, exactly in the bottom right corner: nothing changes.
        let mut d = doc(100, 100);
        let id = d.add(ObjectKind::Shape { rect }, plain.clone());
        assert_eq!(fit_canvas_to_objects(&mut d), None);
        // Three pixels past the right border: three pixels more, on that side only.
        if let Some(o) = d.get_mut(id) {
            o.translate(Pt::new(3.0, 0.0));
        }
        assert_eq!(fit_canvas_to_objects(&mut d), Some((0, 0, 3, 0)));

        // A shadow adds its reach on the sides it falls towards.
        let reach = snapcraft_render::SHADOW_REACH as i32;
        for (dir, grow) in [
            ([1, 1], (0, 0, reach, reach)),
            ([1, 0], (0, 0, reach, 0)),
            ([0, 1], (0, 0, 0, reach)),
            ([-1, -1], (0, 0, 0, 0)),
        ] {
            let mut d = doc(100, 100);
            let style = Style {
                shadow: true,
                shadow_dir: dir,
                ..plain.clone()
            };
            d.add(ObjectKind::Shape { rect }, style);
            let expected = (grow != (0, 0, 0, 0)).then_some(grow);
            assert_eq!(fit_canvas_to_objects(&mut d), expected, "shadow {dir:?}");
        }

        // An outline reaches outside the rectangle, so the rectangle stops short.
        let mut d = doc(100, 100);
        let outlined = Style {
            width: 6.0,
            ..plain
        };
        d.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(3.0, 3.0, 94.0, 94.0),
            },
            outlined,
        );
        assert_eq!(fit_canvas_to_objects(&mut d), None);
    }

    #[test]
    fn crop_moves_objects() {
        let mut d = doc(100, 100);
        let id = d.add(
            ObjectKind::Step {
                center: Pt::new(50.0, 50.0),
                number: 1,
            },
            Style::default(),
        );
        assert!(crop(&mut d, Rect::from_xywh(10.0, 20.0, 50.0, 50.0)));
        assert_eq!((d.width(), d.height()), (50, 50));
        let ObjectKind::Step { center, .. } = d.get(id).unwrap().kind else {
            panic!("not a step")
        };
        assert_eq!(center, Pt::new(40.0, 30.0));
    }

    #[test]
    fn cutting_from_side_to_side_leaves_one_row() {
        let mut d = doc(100, 60);
        assert!(cut_out(&mut d, false, 0.0, 60.0, Seam::Straight));
        assert_eq!((d.width(), d.height()), (100, 1));
        // Nothing is left to cut after that.
        assert!(!cut_out(&mut d, false, 0.0, 1.0, Seam::Straight));
        let mut d = doc(100, 60);
        assert!(cut_out(&mut d, true, 100.0, 0.0, Seam::Straight));
        assert_eq!((d.width(), d.height()), (1, 60));
    }

    #[test]
    fn cut_out_removes_band() {
        let mut d = doc(100, 80);
        assert!(cut_out(&mut d, false, 10.0, 30.0, Seam::Straight));
        assert_eq!((d.width(), d.height()), (100, 60));
        assert!(cut_out(&mut d, true, 0.0, 50.0, Seam::Straight));
        assert_eq!((d.width(), d.height()), (50, 60));
    }

    #[test]
    fn cut_out_seams_leave_a_shaped_gap() {
        for seam in [Seam::Wave, Seam::Saw] {
            let mut d = doc(112, 80);
            assert!(cut_out(&mut d, false, 30.0, 40.0, seam));
            assert_eq!((d.width(), d.height()), (112, 70));
            let alpha = |x: u32, y: u32| d.base.get_pixel(x, y).0[3];
            // See-through on the seam, untouched away from it.
            assert_eq!(alpha(0, 30), 0, "{seam:?}");
            assert_eq!(alpha(0, 10), 255, "{seam:?}");
            assert_eq!(alpha(0, 60), 255, "{seam:?}");
            // The gap moves with the wave: a quarter period on, it sits
            // AMPLITUDE pixels off the cut line.
            let q = (Seam::PERIOD / 4.0) as u32;
            assert_eq!(alpha(q, 35), 0, "{seam:?}");
            assert_eq!(alpha(q, 26), 255, "{seam:?}");
        }
        assert_eq!(Seam::Saw.offset(Seam::PERIOD / 4.0), Seam::AMPLITUDE);
        assert_eq!(Seam::Straight.offset(3.0), 0.0);
    }

    #[test]
    fn trim_finds_content() {
        let mut d = doc(50, 50);
        d.base_mut().put_pixel(20, 30, Rgba([0, 0, 0, 255]));
        assert!(trim(&mut d));
        assert_eq!((d.width(), d.height()), (1, 1));
    }

    #[test]
    fn flood_fill_bounded() {
        let mut d = doc(10, 10);
        for y in 0..10 {
            d.base_mut().put_pixel(5, y, Rgba([0, 0, 0, 255]));
        }
        assert!(flood_fill(&mut d, Pt::new(1.0, 1.0), Color::RED, 10));
        assert_eq!(d.base.get_pixel(0, 9).0, Color::RED.to_array());
        assert_eq!(d.base.get_pixel(8, 8).0, [255, 255, 255, 255]);
    }

    #[test]
    fn expand_and_resize() {
        let mut d = doc(10, 10);
        expand_canvas(&mut d, 5, 5, 5, 5);
        assert_eq!((d.width(), d.height()), (20, 20));
        resize(&mut d, 40, 10);
        assert_eq!((d.width(), d.height()), (40, 10));
    }

    #[test]
    fn cut_out_cuts_through_overlapping_objects_only() {
        let mut d = doc(100, 100);
        let plain = Style {
            shadow: false,
            fill: Color::RED,
            ..Style::default()
        };
        let crossing = d.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(10.0, 10.0, 20.0, 50.0),
            },
            plain.clone(),
        );
        let below = d.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(10.0, 80.0, 10.0, 10.0),
            },
            plain,
        );
        assert!(cut_out(&mut d, false, 30.0, 40.0, Seam::Straight));
        assert!(d.get(crossing).is_none(), "crossing object was flattened");
        assert_eq!(d.base.get_pixel(15, 15).0, Color::RED.to_array());
        let b = d
            .get(below)
            .expect("object outside the band stays editable")
            .bounds();
        assert_eq!(b.min.y, 70.0);
    }

    #[test]
    fn canvas_shrinks_back_but_not_below_original() {
        let mut d = doc(100, 100);
        let id = d.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(80.0, 80.0, 60.0, 60.0),
            },
            Style {
                shadow: false,
                ..Style::default()
            },
        );
        fit_canvas_to_objects(&mut d);
        assert!(d.width() > 100 && d.height() > 100);
        assert_eq!(
            d.base.get_pixel(d.width() - 1, d.height() - 1).0[3],
            0,
            "extension is transparent"
        );
        // Move the object back inside the original area: canvas returns to 100x100.
        d.get_mut(id).unwrap().translate(Pt::new(-60.0, -60.0));
        fit_canvas_to_objects(&mut d);
        assert_eq!((d.width(), d.height()), (100, 100));
        assert_eq!(d.original, None);
        // Extend to the top-left, then back: the original pixels end up at (0,0) again.
        d.base_mut().put_pixel(0, 0, Rgba([1, 2, 3, 255]));
        d.get_mut(id).unwrap().translate(Pt::new(-80.0, -80.0));
        fit_canvas_to_objects(&mut d);
        assert!(d.width() > 100);
        d.get_mut(id).unwrap().translate(Pt::new(80.0, 80.0));
        fit_canvas_to_objects(&mut d);
        assert_eq!((d.width(), d.height()), (100, 100));
        assert_eq!(d.base.get_pixel(0, 0).0, [1, 2, 3, 255]);
    }

    #[test]
    fn flatten_keeps_extended_area() {
        // 1×1 canvas, a pasted 50×40 image extends it; flattening must keep it.
        let mut d = doc(1, 1);
        paste_image(
            &mut d,
            RgbaImage::from_pixel(50, 40, Rgba([9, 9, 9, 255])),
            Some(Pt::new(0.0, 0.0)),
        );
        fit_canvas_to_objects(&mut d);
        assert!(d.width() >= 50 && d.height() >= 40);
        let size = (d.width(), d.height());
        flatten(&mut d);
        assert_eq!(fit_canvas_to_objects(&mut d), None);
        assert_eq!((d.width(), d.height()), size);
    }

    #[test]
    fn callout_pointers_add_and_remove() {
        use snapcraft_doc::{HandleId, Object};
        let mut d = doc(300, 300);
        let id = d.add(
            ObjectKind::Callout {
                rect: Rect::from_xywh(100.0, 100.0, 100.0, 50.0),
                tail: Pt::new(80.0, 220.0),
                text: String::new(),
                extra_tails: Vec::new(),
            },
            Style::default(),
        );
        let o = d.get_mut(id).unwrap();
        for i in 0..10 {
            o.drag_handle(HandleId::AddTail, Pt::new(250.0, 200.0 + i as f32));
        }
        let ObjectKind::Callout { extra_tails, .. } = &o.kind else {
            panic!("not a callout")
        };
        assert_eq!(
            extra_tails.len(),
            Object::MAX_POINTERS - 1,
            "capped at 5 pointers"
        );
        // Drop the second pointer inside the box: it disappears.
        o.drag_handle(HandleId::TailN(1), Pt::new(150.0, 120.0));
        assert!(o.drop_pointer_if_inside(HandleId::TailN(1)));
        let ObjectKind::Callout { extra_tails, .. } = &o.kind else {
            panic!("not a callout")
        };
        assert_eq!(extra_tails.len(), Object::MAX_POINTERS - 2);
    }

    #[test]
    fn canvas_grows_to_fit_objects() {
        let mut d = doc(100, 100);
        let id = d.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(-30.0, 50.0, 40.0, 80.0),
            },
            Style {
                shadow: false,
                ..Style::default()
            },
        );
        assert!(fit_canvas_to_objects(&mut d).is_some());
        let b = d.get(id).unwrap().bounds();
        assert!(d.bounds().contains(b.min) && d.bounds().contains(b.max));
        assert!(
            fit_canvas_to_objects(&mut d).is_none(),
            "second call is a no-op"
        );
    }

    #[test]
    fn lift_selection_creates_image_object() {
        let mut d = doc(20, 20);
        let id = lift_selection(&mut d, Rect::from_xywh(5.0, 5.0, 5.0, 5.0)).unwrap();
        assert!(matches!(d.get(id).unwrap().kind, ObjectKind::Image { .. }));
        assert_eq!(d.base.get_pixel(6, 6).0, [0, 0, 0, 0]);
    }
}
