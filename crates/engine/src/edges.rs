//! Snap to object: the edges of a box go to clear edges in the picture (a
//! button, a panel, a window) close to them.
//!
//! Only the pixels close to each side are looked at, a bounded number of
//! them, so nothing is worked out for the whole image or kept between frames.

use image::RgbaImage;
use peekture_doc::Rect;

/// A step in one channel this large is an edge.
const STEP: i16 = 8;
/// This much of a side has to lie along an edge.
const ALONG: f32 = 0.7;
/// Of the outermost pixels of a round object: they are few.
const ROUND_RIM: f32 = 0.25;
/// Pixels looked at along a side, and lines tried on either side of it.
const MAX_SAMPLES: usize = 400;
const MAX_REACH: f32 = 128.0;

/// `r` with each side that has a clear edge of the picture, of one of the
/// boxes in `others` or of the image within `reach` moved onto it, the nearest
/// one. Of a soft edge, several steps the same way next to each other, it goes
/// to the outer one: a fill would continue what was left of it
/// (`the_soft_edge_of_a_button_is_taken_with_it`). The others stay where they
/// are.
/// For the box of an ellipse (`round`) a round object counts too.
pub fn snap_box(img: &RgbaImage, others: &[Rect], r: Rect, reach: f32, round: bool) -> Rect {
    let r = r.normalized();
    let sides = |vertical: bool| {
        let (across, along) = ((r.min.x, r.max.x), (r.min.y, r.max.y));
        let ((lo, hi), (from, to)) = if vertical {
            (across, along)
        } else {
            (along, across)
        };
        // The two sides never meet or change places.
        let reach = reach.min(MAX_REACH).min((hi - lo) * 0.5 - 1.0);
        // The middle half: round corners, and what the box takes in beside
        // the object, do not count.
        let long = to - from;
        let mut half = long * 0.25;
        if round {
            // As much as leaves its tangent by less than a pixel; a little
            // less, as the box is not yet in place.
            half = half.min(long / (hi - lo).max(1.0).sqrt() * 0.6);
        }
        let middle = (from + to) * 0.5;
        let span = (middle - half, middle + half);
        [(lo, -1), (hi, 1)].map(|(at, out)| {
            let line = nearest(img, others, vertical, at, span, reach);
            line.map_or(at, |line| {
                outermost(img, vertical, line, out, span, round) as f32
            })
        })
    };
    let mut out = r;
    [out.min.x, out.max.x] = sides(true);
    [out.min.y, out.max.y] = sides(false);
    out
}

fn nearest(
    img: &RgbaImage,
    others: &[Rect],
    vertical: bool,
    at: f32,
    span: (f32, f32),
    reach: f32,
) -> Option<i64> {
    if reach <= 0.0 {
        return None;
    }
    let (first, last) = ((at - reach).ceil() as i64, (at + reach).floor() as i64);
    let size = i64::from(if vertical { img.width() } else { img.height() });
    let mut lines: Vec<i64> = (first.max(0)..=last.min(size)).collect();
    let off = |line: &i64| (*line as f32 - at).abs();
    lines.sort_by(|a, b| off(a).total_cmp(&off(b)));
    lines.into_iter().find(|line| {
        *line == 0
            || *line == size
            || of_a_box(others, vertical, *line as f32, span)
            || steps(img, vertical, *line, span, ALONG) != 0
    })
}

/// `line`, or up to two pixels further `out` where the same step goes on.
fn outermost(
    img: &RgbaImage,
    vertical: bool,
    line: i64,
    out: i64,
    span: (f32, f32),
    round: bool,
) -> i64 {
    let way = steps(img, vertical, line, span, ALONG);
    let along = if round { ROUND_RIM } else { ALONG };
    let goes_on = |k: &i64| steps(img, vertical, line + out * k, span, along) & way != 0;
    line + out * (1..=2).take_while(goes_on).count() as i64
}

/// Whether one of `others` has a side on the line, along most of `span`.
fn of_a_box(others: &[Rect], vertical: bool, line: f32, span: (f32, f32)) -> bool {
    others.iter().any(|o| {
        let (sides, (from, to)) = if vertical {
            ([o.min.x, o.max.x], (o.min.y, o.max.y))
        } else {
            ([o.min.y, o.max.y], (o.min.x, o.max.x))
        };
        let shared = to.min(span.1) - from.max(span.0);
        sides.iter().any(|s| s.round() == line) && shared >= (span.1 - span.0) * ALONG
    })
}

/// The steps between the pixels before and after `line` that `share` of
/// `span` has the same way (in a texture they go both ways): two bits a channel, up
/// and down; 0 where there is no edge.
fn steps(img: &RgbaImage, vertical: bool, line: i64, span: (f32, f32), share: f32) -> u8 {
    let long = if vertical { img.height() } else { img.width() } as f32;
    let from = span.0.floor().clamp(0.0, long) as u32;
    let to = span.1.ceil().clamp(0.0, long) as u32;
    let Some((before, line)) = u32::try_from(line)
        .ok()
        .and_then(|line| Some((line.checked_sub(1)?, line)))
    else {
        return 0;
    };
    let every = (to.saturating_sub(from) as usize).div_ceil(MAX_SAMPLES);
    let pixel = |across: u32, along: u32| {
        let (x, y) = if vertical {
            (across, along)
        } else {
            (along, across)
        };
        img.get_pixel_checked(x, y)
    };
    // Up and down, in each channel.
    let mut counts = [[0usize; 2]; 4];
    let mut seen = 0;
    for along in (from..to).step_by(every.max(1)) {
        seen += 1;
        let (Some(a), Some(b)) = (pixel(before, along), pixel(line, along)) else {
            continue;
        };
        if a.0[3] == 0 && b.0[3] == 0 {
            continue;
        }
        for ([up, down], (a, b)) in counts.iter_mut().zip(a.0.into_iter().zip(b.0)) {
            let d = i16::from(b) - i16::from(a);
            *up += usize::from(d >= STEP);
            *down += usize::from(d <= -STEP);
        }
    }
    let most = |n: usize| seen > 0 && n as f32 >= seen as f32 * share;
    let bits = counts.into_iter().flatten().enumerate();
    bits.fold(0, |all, (i, n)| all | u8::from(most(n)) << i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use peekture_doc::Pt;

    /// A light window with a button (round corners) and its label.
    fn window() -> RgbaImage {
        RgbaImage::from_fn(300, 200, |x, y| {
            let button = (100..180).contains(&x) && (80..110).contains(&y);
            let corner = |x: u32, y: u32| x.min(79 - x) + y.min(29 - y) < 5;
            let c = if button && !corner(x - 100, y - 80) {
                if (120..160).contains(&x) && (90..100).contains(&y) && x % 4 < 2 {
                    255
                } else {
                    228
                }
            } else {
                245
            };
            Rgba([c, c, c, 255])
        })
    }

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::new(Pt::new(x0, y0), Pt::new(x1, y1))
    }

    #[test]
    fn a_box_snaps_to_what_it_is_drawn_around() {
        let img = window();
        let button = rect(100.0, 80.0, 180.0, 110.0);
        for r in [
            rect(95.6, 76.3, 184.9, 114.0),
            rect(103.0, 84.0, 176.0, 107.0),
            rect(184.0, 114.0, 97.0, 77.0),
        ] {
            assert_eq!(snap_box(&img, &[], r, 6.0, false), button, "{r:?}");
            assert_eq!(snap_box(&img, &[], r, 0.0, false), r.normalized(), "off");
        }
        // Too far off: left alone, side by side.
        let r = rect(90.0, 77.0, 183.0, 120.0);
        assert_eq!(
            snap_box(&img, &[], r, 6.0, false),
            rect(90.0, 80.0, 180.0, 120.0)
        );
        // The image's own edges, from outside too.
        let r = rect(-3.0, 4.0, 297.0, 205.0);
        assert_eq!(
            snap_box(&img, &[], r, 6.0, false),
            rect(0.0, 0.0, 300.0, 200.0)
        );
    }

    /// Drawn by a browser between pixels: the outermost pixels are a mix.
    #[test]
    fn the_soft_edge_of_a_button_is_taken_with_it() {
        let img = RgbaImage::from_fn(300, 200, |x, y| {
            let part = |v: u32, lo: f32, hi: f32| ((v + 1) as f32).min(hi) - (v as f32).max(lo);
            let on = part(x, 100.5, 180.5).clamp(0.0, 1.0) * part(y, 80.5, 110.5).clamp(0.0, 1.0);
            let c = |c: f32| (255.0 + (c - 255.0) * on) as u8;
            Rgba([c(26.0), c(115.0), c(232.0), 255])
        });
        let all = rect(100.0, 80.0, 181.0, 111.0);
        for off in [-4.0, -1.0, -0.4, 0.4, 1.0, 1.4, 2.0, 4.0] {
            let r = rect(100.0 + off, 80.0 + off, 181.0 - off, 111.0 - off);
            assert_eq!(snap_box(&img, &[], r, 6.0, false), all, "{off}");
        }
    }

    #[test]
    fn an_ellipse_snaps_to_a_round_object() {
        // With and without a faint outermost pixel at each side.
        for (size, rim) in [
            (24.0f32, 0.0),
            (40.0, 0.0),
            (160.0, 0.0),
            (80.0, 0.5),
            (40.0, 0.5),
        ] {
            let img = RgbaImage::from_fn(300, 300, |x, y| {
                let far = (x as f32 - 149.5).hypot(y as f32 - 149.5);
                let on = (size / 2.0 + 0.5 + rim - far).clamp(0.0, 1.0);
                Rgba([(255.0 - 229.0 * on) as u8, 200, 240, 255])
            });
            let (a, b) = (150.0 - size / 2.0, 150.0 + size / 2.0);
            for (dx, dy) in [(-3.4, 2.0), (3.0, 3.0), (-1.0, -3.0), (0.5, -0.5)] {
                let r = rect(a + dx, a + dy, b - dy, b + dx);
                let s = snap_box(&img, &[], r, 6.0, true);
                for (at, edge) in [(s.min.x, a), (s.min.y, a), (s.max.x, b), (s.max.y, b)] {
                    let out = if edge == a { edge - at } else { at - edge };
                    let least = if rim > 0.0 { 1.0 } else { -1.0 };
                    assert!((least..=1.0).contains(&out), "{size}: {r:?} to {s:?}");
                }
            }
        }
    }

    /// Both sides are near the button's left side; only one goes there.
    #[test]
    fn a_narrow_box_does_not_collapse() {
        let r = rect(97.0, 85.0, 102.0, 105.0);
        let snapped = snap_box(&window(), &[], r, 6.0, false);
        assert!(snapped.max.x - snapped.min.x >= 2.0, "{snapped:?}");
    }

    #[test]
    fn a_box_snaps_to_drawn_objects_beside_it() {
        let img = RgbaImage::from_pixel(300, 200, Rgba([255; 4]));
        let object = rect(50.0, 50.0, 90.0, 90.0);
        let near = |y0, y1| {
            let r = rect(47.0, y0, 150.0, y1);
            snap_box(&img, &[object], r, 6.0, false).min.x
        };
        assert_eq!(near(48.0, 93.0), 50.0);
        assert_eq!(near(120.0, 160.0), 47.0, "not beside it");
    }

    #[test]
    fn a_texture_has_no_edges() {
        let img = RgbaImage::from_fn(300, 200, |x, y| {
            let mut v = x * 300 + y + 1;
            for _ in 0..3 {
                v = (v ^ (v >> 15)).wrapping_mul(0x2C1B_3C6D);
            }
            let v = v >> 25;
            Rgba([v as u8, v as u8, v as u8, 255])
        });
        // Between pixels: on one, it would snap to where it is.
        let r = rect(50.5, 50.5, 149.5, 149.5);
        assert_eq!(snap_box(&img, &[], r, 10.0, false), r);
    }

    #[test]
    fn hostile_boxes_do_not_panic() {
        let img = window();
        let odd = [f32::NAN, f32::INFINITY, -1e9, -5.0, 0.0, 3.0, 299.5, 1e9];
        for a in odd {
            for b in odd {
                for reach in [f32::NAN, -1.0, 0.0, 6.0, f32::INFINITY] {
                    let r = snap_box(&img, &[rect(a, b, b, a)], rect(a, b, b, a), reach, a > b);
                    assert!(!(r.min.x > r.max.x || r.min.y > r.max.y));
                    snap_box(&RgbaImage::new(1, 1), &[], rect(a, a, b, b), reach, true);
                }
            }
        }
    }
}
