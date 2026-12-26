//! Whole-image effects: color filters, rounded corners, torn edges,
//! capture info, watermark, border and drop shadow.

use crate::objects::{paint, rounded_rect_path};
use crate::pixels::{as_pixels, box_blur_rgba, image_to_pixmap, pixmap_into_image};
use crate::text::{TextAlign, draw_text_color, measure_text};
use image::RgbaImage;
use peekture_doc::{Color, Effect, Pt, Rect, Style};
use rayon::prelude::*;
use tiny_skia::{FillRule, FilterQuality, Mask, Pixmap, PixmapPaint, Transform};

/// How much `e` adds to the width and the height of a `w` × `h` image, as
/// [`apply_effects`] makes it (saturating: a huge setting is a huge size).
fn growth(e: &Effect, w: u64, h: u64) -> (u64, u64) {
    match *e {
        Effect::Border { width, .. } => {
            let b = width.max(0.0).round() as u64;
            (b.saturating_mul(2), b.saturating_mul(2))
        }
        Effect::Shadow { offset, blur, .. } => {
            let pad = (blur.clamp(0.0, 200.0) * 2.0).ceil() as u64;
            let off = offset.max(0.0).round() as u64;
            let d = pad.saturating_mul(2).saturating_add(off);
            (d, d)
        }
        Effect::CaptureInfo { .. } => (0, capture_info_strip(w, h) as u64),
        _ => (0, 0),
    }
}

/// The size of a `w` × `h` canvas once `effects` are applied.
pub fn effects_size(w: u64, h: u64, effects: &[Effect]) -> (u64, u64) {
    let grow = |(w, h): (u64, u64), e: &Effect| {
        let (dw, dh) = growth(e, w, h);
        (w.saturating_add(dw), h.saturating_add(dh))
    };
    let info = effects
        .iter()
        .filter(|e| matches!(e, Effect::CaptureInfo { .. }));
    let frame = effects
        .iter()
        .filter(|e| matches!(e, Effect::Border { .. } | Effect::Shadow { .. }));
    frame.fold(info.fold((w, h), grow), grow)
}

/// Whether `img` with `e` applied stays within the size Peekture allows. One
/// that would not is left out: a border a million pixels wide (in a file, or
/// before commands checked it) asked for terabytes, and running out of
/// memory ends the program (`an_effect_too_large_is_left_out_not_drawn`).
fn fits(img: &RgbaImage, e: &Effect) -> bool {
    let (w, h) = (u64::from(img.width()), u64::from(img.height()));
    let (dw, dh) = growth(e, w, h);
    peekture_doc::size_allowed(w.saturating_add(dw), h.saturating_add(dh))
}

/// The effects [`apply_effects`] draws on a `w` × `h` canvas, in their
/// order: those it leaves out for making the image too large ([`fits`]) are
/// not in it. A smaller copy (a thumbnail) drawn with these looks like the
/// export: the same border, scaled down, fits a small image and would show
/// a frame the export leaves out (`a_thumbnail_leaves_out_what_the_export_does`
/// in `peekture-engine`).
pub fn effects_drawn(w: u64, h: u64, effects: &[Effect]) -> Vec<Effect> {
    let mut size = (w, h);
    let mut fit = |e: &Effect| {
        let (dw, dh) = growth(e, size.0, size.1);
        let next = (size.0.saturating_add(dw), size.1.saturating_add(dh));
        let ok = peekture_doc::size_allowed(next.0, next.1);
        if ok {
            size = next;
        }
        ok
    };
    let frame = |e: &Effect| matches!(e, Effect::Border { .. } | Effect::Shadow { .. });
    // The same passes as `apply_effects`: Capture Info first, then the frame.
    let info: Vec<bool> = effects
        .iter()
        .map(|e| !matches!(e, Effect::CaptureInfo { .. }) || fit(e))
        .collect();
    let keep: Vec<bool> = effects
        .iter()
        .zip(info)
        .map(|(e, ok)| ok && (!frame(e) || fit(e)))
        .collect();
    effects
        .iter()
        .zip(keep)
        .filter(|&(_, k)| k)
        .map(|(e, _)| e.clone())
        .collect()
}

/// Apply `effects` to a flattened canvas. Returns the new image and where
/// the original canvas origin ended up.
pub fn apply_effects(
    mut img: RgbaImage,
    corner_radius: f32,
    effects: &[Effect],
) -> (RgbaImage, Pt) {
    let mut origin = Pt::ZERO;

    for e in effects.iter().filter(|e| e.is_color_filter()) {
        color_filter(&mut img, e);
    }
    if corner_radius > 0.5 {
        img = round_corners(img, corner_radius);
    }
    for e in effects {
        match e {
            Effect::TornEdge {
                size,
                top,
                right,
                bottom,
                left,
            } => {
                torn_edge(&mut img, *size, [*top, *right, *bottom, *left]);
            }
            Effect::Watermark {
                text,
                opacity,
                diagonal,
            } => img = watermark(img, text, *opacity, *diagonal),
            Effect::CaptureInfo { text } if fits(&img, e) => img = capture_info(img, text),
            _ => {}
        }
    }
    for e in effects {
        match e {
            Effect::Border { width, color } if fits(&img, e) => {
                let b = width.max(0.0).round();
                img = border(img, b, *color, corner_radius);
                origin = origin + Pt::new(b, b);
            }
            Effect::Shadow {
                offset,
                blur,
                color,
            } if fits(&img, e) => {
                let (out, d) = shadow(img, *offset, *blur, *color);
                img = out;
                origin = origin + d;
            }
            _ => {}
        }
    }
    (img, origin)
}

fn color_filter(img: &mut RgbaImage, e: &Effect) {
    let f: Box<dyn Fn([f32; 3]) -> [f32; 3] + Sync> = match *e {
        Effect::Grayscale => Box::new(|[r, g, b]| {
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            [l, l, l]
        }),
        Effect::Sepia => Box::new(|[r, g, b]| {
            [
                0.393 * r + 0.769 * g + 0.189 * b,
                0.349 * r + 0.686 * g + 0.168 * b,
                0.272 * r + 0.534 * g + 0.131 * b,
            ]
        }),
        Effect::Invert => Box::new(|[r, g, b]| [255.0 - r, 255.0 - g, 255.0 - b]),
        Effect::ColorAdjust {
            brightness,
            contrast,
            saturation,
        } => Box::new(move |[r, g, b]| {
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            let s = 1.0 + saturation;
            let c = 1.0 + contrast;
            let adj = |v: f32| {
                let v = l + (v - l) * s;
                (v - 128.0) * c + 128.0 + brightness * 255.0
            };
            [adj(r), adj(g), adj(b)]
        }),
        _ => return,
    };
    as_pixels(img.as_mut()).par_iter_mut().for_each(|p| {
        let [r, g, b, a] = *p;
        let [r, g, b] = f([r as f32, g as f32, b as f32]).map(|v| v.clamp(0.0, 255.0) as u8);
        *p = [r, g, b, a];
    });
}

fn round_corners(img: RgbaImage, radius: f32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let Some(mut mask) = Mask::new(w, h) else {
        return img;
    };
    let Some(path) = rounded_rect_path(Rect::from_xywh(0.0, 0.0, w as f32, h as f32), radius)
    else {
        return img;
    };
    mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
    let Some(mut out) = Pixmap::new(w, h) else {
        return img;
    };
    let src = image_to_pixmap(&img);
    out.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        Some(&mask),
    );
    pixmap_into_image(out)
}

/// Deterministic pseudo-random sequence so edges don't flicker between renders.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as f32) / (u32::MAX >> 1) as f32
    }
}

/// Offsets (0..=size) along an edge of `len` pixels, linearly interpolated
/// between random teeth.
fn jagged(len: u32, size: f32, seed: u64) -> Vec<f32> {
    let mut rng = Lcg(seed);
    let step = (size * 0.8).max(3.0);
    let n = (len as f32 / step).ceil() as usize + 2;
    let teeth: Vec<f32> = (0..n).map(|_| size * (0.15 + 0.85 * rng.next())).collect();
    (0..len)
        .map(|i| {
            let t = i as f32 / step;
            let k = t.floor() as usize;
            let f = t - k as f32;
            match (teeth.get(k), teeth.get(k + 1)) {
                (Some(a), Some(b)) => a * (1.0 - f) + b * f,
                _ => 0.0,
            }
        })
        .collect()
}

fn torn_edge(img: &mut RgbaImage, size: f32, sides: [bool; 4]) {
    let (w, h) = img.dimensions();
    // Not `clamp`: on a side under 8 px the most is less than the least, and
    // `clamp` panics (`a_tiny_image_can_have_torn_edges`).
    let size = size.max(2.0).min(w.min(h) as f32 * 0.25);
    let [top, right, bottom, left] = sides;
    let cut = |img: &mut RgbaImage, x: u32, y: u32, depth: f32, dist: f32| {
        // Soft 1px anti-aliased transition.
        let a = (dist - depth + 1.0).clamp(0.0, 1.0);
        let p = img.get_pixel_mut(x, y);
        p.0[3] = (p.0[3] as f32 * a) as u8;
    };
    if top || bottom {
        let jt = jagged(w, size, 11);
        let jb = jagged(w, size, 23);
        for (x, (&dt, &db)) in (0..w).zip(jt.iter().zip(&jb)) {
            for y in 0..h {
                if top && (y as f32) < dt + 1.0 {
                    cut(img, x, y, dt, y as f32);
                }
                let from_bottom = (h - 1 - y) as f32;
                if bottom && from_bottom < db + 1.0 {
                    cut(img, x, y, db, from_bottom);
                }
            }
        }
    }
    if left || right {
        let jl = jagged(h, size, 37);
        let jr = jagged(h, size, 41);
        for (y, (&dl, &dr)) in (0..h).zip(jl.iter().zip(&jr)) {
            for x in 0..w {
                if left && (x as f32) < dl + 1.0 {
                    cut(img, x, y, dl, x as f32);
                }
                let from_right = (w - 1 - x) as f32;
                if right && from_right < dr + 1.0 {
                    cut(img, x, y, dr, from_right);
                }
            }
        }
    }
}

fn border(img: RgbaImage, b: f32, color: Color, radius: f32) -> RgbaImage {
    if b < 0.5 {
        return img;
    }
    let (w, h) = img.dimensions();
    let bi = b as u32;
    let Some(mut out) = Pixmap::new(w + 2 * bi, h + 2 * bi) else {
        return img;
    };
    let outer = Rect::from_xywh(0.0, 0.0, out.width() as f32, out.height() as f32);
    let r = if radius > 0.5 { radius + b } else { 0.0 };
    if let Some(path) = rounded_rect_path(outer, r) {
        out.fill_path(
            &path,
            &paint(color),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    // The inner image replaces the border pixels underneath it (including
    // transparent pixels, so torn edges show the border color only outside).
    let src = image_to_pixmap(&img);
    out.draw_pixmap(
        bi as i32,
        bi as i32,
        src.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    pixmap_into_image(out)
}

fn shadow(img: RgbaImage, offset: f32, blur: f32, color: Color) -> (RgbaImage, Pt) {
    let (w, h) = img.dimensions();
    let blur = blur.clamp(0.0, 200.0);
    let pad = (blur * 2.0).ceil() as u32;
    let off = offset.max(0.0).round() as u32;
    let (ow, oh) = (w + pad * 2 + off, h + pad * 2 + off);
    let Some(mut out) = Pixmap::new(ow, oh) else {
        return (img, Pt::ZERO);
    };
    // Shadow silhouette from the image alpha.
    let mut sh = vec![0u8; (ow * oh * 4) as usize];
    let sh_px = as_pixels(&mut sh);
    for (x, y, p) in img.enumerate_pixels() {
        let a = p.0[3] as u32 * color.a as u32 / 255;
        let i = ((y + pad + off) * ow + x + pad + off) as usize;
        if let Some(px) = sh_px.get_mut(i) {
            let mul = |c: u8| (c as u32 * a / 255) as u8;
            *px = [mul(color.r), mul(color.g), mul(color.b), a as u8];
        }
    }
    box_blur_rgba(&mut sh, ow, (0, 0, ow, oh), (blur * 0.5).round() as u32);
    out.data_mut().copy_from_slice(&sh);
    let src = image_to_pixmap(&img);
    out.draw_pixmap(
        pad as i32,
        pad as i32,
        src.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    (pixmap_into_image(out), Pt::new(pad as f32, pad as f32))
}

/// The font size of the Capture Info strip under a `w` × `h` image.
fn capture_info_font(w: u64, h: u64) -> f32 {
    14.0_f32.max(w.min(h) as f32 / 60.0)
}

/// The height of the Capture Info strip under a `w` × `h` image.
fn capture_info_strip(w: u64, h: u64) -> u32 {
    (capture_info_font(w, h) * 2.2).ceil() as u32
}

fn capture_info(img: RgbaImage, text: &str) -> RgbaImage {
    let (w, h) = img.dimensions();
    let fs = capture_info_font(u64::from(w), u64::from(h));
    let strip = capture_info_strip(u64::from(w), u64::from(h));
    let Some(mut out) = Pixmap::new(w, h + strip) else {
        return img;
    };
    out.fill(tiny_skia::Color::from_rgba8(245, 245, 245, 255));
    let src = image_to_pixmap(&img);
    out.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    let style = Style {
        font_size: fs,
        opacity: 1.0,
        ..Style::default()
    };
    let r = Rect::from_xywh(fs * 0.6, h as f32, w as f32 - fs * 1.2, strip as f32);
    draw_text_color(
        &mut out,
        text,
        r,
        &style,
        TextAlign::Center,
        Color::rgb(60, 60, 60),
        Transform::identity(),
    );
    pixmap_into_image(out)
}

/// The font size of a watermark on one line, and the size of that line: as
/// large as fits `w` × `h` turned by `angle`, up to a share of the shorter side.
fn watermark_font(text: &str, style: &mut Style, (w, h): (f32, f32), angle: f32) -> (f32, f32) {
    let share = if angle == 0.0 { 7.0 } else { 2.5 };
    style.font_size = (w.min(h) / share).clamp(12.0, 4096.0);
    let (tw, th) = measure_text(text, style, None);
    let (sin, cos) = angle.sin_cos();
    let across = tw * cos + th * sin;
    let down = tw * sin + th * cos;
    let fits = (0.92 * w / across.max(1.0)).min(0.92 * h / down.max(1.0));
    if fits < 1.0 {
        style.font_size *= fits;
    }
    measure_text(text, style, None)
}

fn watermark(img: RgbaImage, text: &str, opacity: f32, diagonal: bool) -> RgbaImage {
    // The layout breaks lines at all of these.
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    let words = text.split(breaks).map(str::trim).filter(|s| !s.is_empty());
    let text = words.collect::<Vec<_>>().join(" ");
    // Text takes only its colour's alpha: the watermark's opacity goes there.
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    if text.is_empty() || alpha == 0 {
        return img;
    }
    let (w, h) = (img.width() as f32, img.height() as f32);
    let angle = if diagonal { h.atan2(w) } else { 0.0 };
    let mut style = Style {
        bold: true,
        ..Style::default()
    };
    let (tw, th) = watermark_font(&text, &mut style, (w, h), angle);
    // Drawn flat first, then turned. A text too long for any size is cut off
    // at both ends. Larger than measured: rounding would break the line, and
    // letters reach out of it (`the_letters_of_a_watermark_are_whole`).
    let edge = (style.font_size * 0.5).ceil();
    let (long, high) = (tw.ceil() + 2.0 * edge, th.ceil() + 2.0 * edge);
    let seen = long.min(w.hypot(h).ceil());
    let Some(mut flat) = Pixmap::new(seen as u32, high as u32) else {
        return img;
    };
    draw_text_color(
        &mut flat,
        &text,
        Rect::from_xywh(((seen - long) / 2.0).round(), 0.0, long, high),
        &style,
        TextAlign::Center,
        Color::rgba(128, 128, 128, alpha),
        Transform::identity(),
    );
    let mut pm = image_to_pixmap(&img);
    let (x, y) = ((w - seen) / 2.0, (h - high) / 2.0);
    let (ts, quality) = if diagonal {
        let turned = Transform::from_rotate_at(-angle.to_degrees(), w / 2.0, h / 2.0);
        (turned.pre_translate(x, y), FilterQuality::Bilinear)
    } else {
        let placed = Transform::from_translate(x.round(), y.round());
        (placed, FilterQuality::Nearest)
    };
    let paint = PixmapPaint {
        quality,
        ..PixmapPaint::default()
    };
    pm.draw_pixmap(0, 0, flat.as_ref(), &paint, ts, None);
    pixmap_into_image(pm)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where the watermark shows, as (x, y) in shares of the image.
    fn marked(text: &str, (w, h): (u32, u32), diagonal: bool) -> Vec<(f32, f32)> {
        let img = RgbaImage::from_pixel(w, h, image::Rgba([255; 4]));
        let mark = Effect::Watermark {
            text: text.into(),
            opacity: 1.0,
            diagonal,
        };
        let (out, _) = apply_effects(img, 0.0, &[mark]);
        assert_eq!(out.dimensions(), (w, h));
        let on = out.enumerate_pixels().filter(|(_, _, p)| p.0[0] < 200);
        on.map(|(x, y, _)| (x as f32 / w as f32, y as f32 / h as f32))
            .collect()
    }

    fn span(v: impl Iterator<Item = f32>) -> (f32, f32) {
        v.fold((1.0, 0.0), |(a, b), x| (a.min(x), b.max(x)))
    }

    /// It broke into lines on a narrow image.
    #[test]
    fn a_watermark_stays_on_one_line() {
        for (w, h) in [(900, 560), (300, 900), (200, 200)] {
            for text in ["CONFIDENTIAL", "NOT FOR\nPUBLICATION\r YET"] {
                let on = marked(text, (w, h), false);
                let (x0, x1) = span(on.iter().map(|p| p.0));
                let (y0, y1) = span(on.iter().map(|p| p.1));
                assert!(x0 > 0.02 && x1 < 0.98 && x1 - x0 > 0.5, "{w}: {x0} {x1}");
                let lines = (y1 - y0) * h as f32 / (w.min(h) as f32 / 7.0);
                assert!(lines > 0.1 && lines < 1.2, "{w} x {h}: {lines}");
                assert!((y0 + y1 - 1.0).abs() < 0.1, "{y0} {y1}");
            }
        }
    }

    /// From the bottom left to the top right, whole, on any shape of image.
    #[test]
    fn a_diagonal_watermark_goes_up_to_the_right() {
        for size in [(900, 560), (300, 900), (1200, 200)] {
            let on = marked("CONFIDENTIAL", size, true);
            let (x0, x1) = span(on.iter().map(|p| p.0));
            let (y0, y1) = span(on.iter().map(|p| p.1));
            assert!(x0 > 0.0 && x1 < 0.99 && y0 > 0.0 && y1 < 0.99, "{size:?}");
            assert!(x1 - x0 > 0.4 && y1 - y0 > 0.4, "{size:?}");
            let (mut up, mut down) = (0, 0);
            for (x, y) in on.iter().map(|(x, y)| (x - 0.5, y - 0.5)) {
                if x.abs() > 0.15 && y.abs() > 0.15 {
                    *(if x * y < 0.0 { &mut up } else { &mut down }) += 1;
                }
            }
            assert!(up > 100 && down == 0, "{size:?}: {up} {down}");
        }
    }

    /// The bottom of a "g" and the accents over a capital were cut off at the
    /// edge of the line: their last row is a round end, not a cut.
    #[test]
    fn the_letters_of_a_watermark_are_whole() {
        for (text, bottom) in [("g", true), ("\u{1ea4}", false)] {
            let on = marked(text, (1400, 800), false);
            let (y0, y1) = span(on.iter().map(|p| p.1));
            let end = if bottom { y1 } else { y0 };
            let width = |y: f32| on.iter().filter(|p| p.1 == y).count();
            let widest = on.iter().map(|p| width(p.1)).max().unwrap();
            assert!(
                width(end) * 2 < widest,
                "{text}: {} of {widest}",
                width(end)
            );
        }
    }

    #[test]
    fn odd_watermarks_do_not_panic() {
        let long = "word ".repeat(3000);
        for size in [(1, 1), (1, 3000), (3000, 1), (40, 30)] {
            for text in ["", " ", "\n", "x", &long] {
                for diagonal in [false, true] {
                    marked(text, size, diagonal);
                }
            }
        }
    }

    #[test]
    fn a_tiny_image_can_have_torn_edges() {
        let edges = Effect::TornEdge {
            size: 10.0,
            top: true,
            right: true,
            bottom: true,
            left: true,
        };
        for (w, h) in [(1, 1), (7, 7), (300, 3), (8, 8)] {
            let img = RgbaImage::from_pixel(w, h, image::Rgba([9, 9, 9, 255]));
            let (out, _) = apply_effects(img, 0.0, std::slice::from_ref(&edges));
            assert_eq!(out.dimensions(), (w, h));
            assert!(out.pixels().any(|p| p.0[3] > 0), "{w} x {h} is all gone");
        }
    }
}
