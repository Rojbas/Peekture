//! Whole-image effects: color filters, rounded corners, torn edges,
//! capture info, watermark, border and drop shadow.

use crate::objects::{paint, rounded_rect_path};
use crate::pixels::{
    as_pixels, box_blur_rgba, draw_over, image_into_pixmap, image_to_pixmap, in_shares,
    pixmap_into_image, stretched,
};
use crate::text::{TextAlign, draw_text_color, measure_text};
use image::RgbaImage;
use peekture_doc::{Color, Effect, Pt, Rect, Style};
use rayon::prelude::*;
use tiny_skia::{FillRule, Mask, Pixmap, PixmapPaint, Transform};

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
pub fn apply_effects(img: RgbaImage, corner_radius: f32, effects: &[Effect]) -> (RgbaImage, Pt) {
    apply_effects_kept(img, corner_radius, effects, &mut None)
}

/// [`apply_effects`], keeping the watermark's letters in `mark` for the next
/// time: they are the slow part, and its opacity does not change them.
pub(crate) fn apply_effects_kept(
    mut img: RgbaImage,
    corner_radius: f32,
    effects: &[Effect],
    mark: &mut Option<Mark>,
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
            } => watermark(&mut img, text, *opacity, *diagonal, mark),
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
    match *e {
        Effect::Grayscale => recolour(img, |[r, g, b]| {
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            [l, l, l]
        }),
        Effect::Sepia => recolour(img, |[r, g, b]| {
            [
                0.393 * r + 0.769 * g + 0.189 * b,
                0.349 * r + 0.686 * g + 0.168 * b,
                0.272 * r + 0.534 * g + 0.131 * b,
            ]
        }),
        Effect::Invert => recolour(img, |[r, g, b]| [255.0 - r, 255.0 - g, 255.0 - b]),
        Effect::ColorAdjust {
            brightness,
            contrast,
            saturation,
        } => recolour(img, move |[r, g, b]| {
            let l = 0.299 * r + 0.587 * g + 0.114 * b;
            let s = 1.0 + saturation;
            let c = 1.0 + contrast;
            let adj = |v: f32| {
                let v = l + (v - l) * s;
                (v - 128.0) * c + 128.0 + brightness * 255.0
            };
            [adj(r), adj(g), adj(b)]
        }),
        _ => {}
    }
}

/// Each colour replaced by `f` of it (0 to 255 a channel); alpha stays.
fn recolour(img: &mut RgbaImage, f: impl Fn([f32; 3]) -> [f32; 3] + Sync) {
    in_shares(img.as_mut(), |share| {
        for p in share {
            let [r, g, b, a] = *p;
            let [r, g, b] = f([r as f32, g as f32, b as f32]).map(|v| v.clamp(0.0, 255.0) as u8);
            *p = [r, g, b, a];
        }
    });
}

/// The width and height of a smaller picture that has the corners of a
/// `w` × `h` one, rounded by `radius`, whole.
fn corners_size(radius: f32, w: u32, h: u32) -> (u32, u32) {
    let side = (radius.ceil() as u32).saturating_add(2).saturating_mul(2);
    (side.min(w), side.min(h))
}

/// Where the pixel at `v` along a side lies on the whole one: `left_out`
/// pixels after the one at `at` are left out.
fn whole_at(v: u32, at: u32, left_out: u32) -> u32 {
    if v <= at { v } else { v + left_out }
}

/// Only the corners are drawn: all between them stays as it is
/// (`effects_are_drawn_as_they_were_on_the_whole_image`).
fn round_corners(mut img: RgbaImage, radius: f32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let radius = radius.min(w.min(h) as f32 / 2.0);
    let (sw, sh) = corners_size(radius, w, h);
    let at = |x, y| (whole_at(x, sw / 2, w - sw), whole_at(y, sh / 2, h - sh));
    let corners = RgbaImage::from_fn(sw, sh, |x, y| {
        let (x, y) = at(x, y);
        *img.get_pixel(x, y)
    });
    for (x, y, p) in round_whole(corners, radius).enumerate_pixels() {
        let (x, y) = at(x, y);
        img.put_pixel(x, y, *p);
    }
    img
}

fn round_whole(img: RgbaImage, radius: f32) -> RgbaImage {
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
    // The pixels from an edge that a tooth of this depth reaches.
    let deep = |depth: f32, side: u32| 0..((depth + 1.0).ceil() as u32).min(side);
    if top || bottom {
        let jt = jagged(w, size, 11);
        let jb = jagged(w, size, 23);
        for (x, (&dt, &db)) in (0..w).zip(jt.iter().zip(&jb)) {
            if top {
                for y in deep(dt, h) {
                    cut(img, x, y, dt, y as f32);
                }
            }
            if bottom {
                for d in deep(db, h) {
                    cut(img, x, h - 1 - d, db, d as f32);
                }
            }
        }
    }
    if left || right {
        let jl = jagged(h, size, 37);
        let jr = jagged(h, size, 41);
        for (y, (&dl, &dr)) in (0..h).zip(jl.iter().zip(&jr)) {
            if left {
                for x in deep(dl, w) {
                    cut(img, x, y, dl, x as f32);
                }
            }
            if right {
                for d in deep(dr, w) {
                    cut(img, w - 1 - d, y, dr, d as f32);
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
    let (ow, oh) = (w + 2 * bi, h + 2 * bi);
    let r = if radius > 0.5 {
        (radius + b).min(ow.min(oh) as f32 / 2.0)
    } else {
        0.0
    };
    // Alike all along its sides: drawn small, then made longer.
    let (sw, sh) = corners_size(r, ow, oh);
    let Some(mut small) = Pixmap::new(sw, sh) else {
        return img;
    };
    if let Some(path) = rounded_rect_path(Rect::from_xywh(0.0, 0.0, sw as f32, sh as f32), r) {
        small.fill_path(
            &path,
            &paint(color),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    let Some(mut out) = stretched(&small, (sw / 2, sh / 2), (ow - sw, oh - sh)) else {
        return img;
    };
    // The inner image replaces the border pixels underneath it (including
    // transparent pixels, so torn edges show the border color only outside).
    draw_over(&mut out, bi as i32, bi as i32, &image_into_pixmap(img), 1.0);
    pixmap_into_image(out)
}

/// The run (start, end) of the places round the middle of `0..n` that are
/// `alike`.
fn run(n: usize, alike: impl Fn(usize) -> bool) -> (usize, usize) {
    let from = (0..n / 2).rev().find(|&i| !alike(i)).map_or(0, |i| i + 1);
    let to = (n / 2..n).find(|&i| !alike(i)).unwrap_or(n);
    (from, to)
}

/// The columns and the rows (start, end) round the middle of `img` whose
/// alpha is the same all along: of a plain image all of them, of one with
/// round corners those between the corners.
fn alike(img: &RgbaImage) -> [(usize, usize); 2] {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let pixels = img.as_raw().as_chunks::<4>().0;
    let middle = pixels.get(h / 2 * w..(h / 2 + 1) * w).unwrap_or_default();
    // Of each row: its columns like its middle one, and whether it is the
    // middle row again.
    let rows: Vec<((usize, usize), bool)> = pixels
        .par_chunks(w.max(1))
        .map(|row| {
            let alpha = |x: usize| row.get(x).map(|p| p[3]);
            let columns = run(w, |x| alpha(x) == alpha(w / 2));
            (columns, row.iter().zip(middle).all(|(p, m)| p[3] == m[3]))
        })
        .collect();
    let columns = rows.iter().fold((0, w), |(from, to), (columns, _)| {
        (from.max(columns.0), to.min(columns.1))
    });
    [columns, run(h, |y| rows.get(y).is_some_and(|r| r.1))]
}

fn shadow(img: RgbaImage, offset: f32, blur: f32, color: Color) -> (RgbaImage, Pt) {
    let (w, h) = img.dimensions();
    let blur = blur.clamp(0.0, 200.0);
    let pad = (blur * 2.0).ceil() as u32;
    let off = offset.max(0.0).round() as u32;
    let radius = (blur * 0.5).round() as u32;
    // The blur reads 3 × its radius around a pixel, so all rows further than
    // that inside rows alike come out alike, and so do columns: only as many
    // as that takes are blurred, and one of them is repeated.
    let [(at_x, less_w), (at_y, less_h)] = alike(&img).map(|(from, to)| {
        let left_out = (to - from).saturating_sub(6 * radius as usize + 2);
        (from as u32 + 3 * radius, left_out as u32)
    });
    let (used_w, used_h) = (w - less_w, h - less_h);
    let sw = used_w + pad * 2 + off;
    let sh = used_h + pad * 2 + off;
    let Some(mut small) = Pixmap::new(sw, sh) else {
        return (img, Pt::ZERO);
    };
    // Shadow silhouette from the image alpha.
    let start = pad + off;
    let source = img.as_raw().as_chunks::<4>().0;
    as_pixels(small.data_mut())
        .par_chunks_mut(sw as usize)
        .skip(start as usize)
        .zip(0..used_h)
        .for_each(|(out, y)| {
            let row = whole_at(y, at_y, less_h) as usize * w as usize;
            let row = source.get(row..row + w as usize).unwrap_or_default();
            for (px, x) in out.iter_mut().skip(start as usize).zip(0..used_w) {
                let alpha = row
                    .get(whole_at(x, at_x, less_w) as usize)
                    .map_or(0, |p| p[3]);
                let a = alpha as u32 * color.a as u32 / 255;
                let mul = |c: u8| (c as u32 * a / 255) as u8;
                *px = [mul(color.r), mul(color.g), mul(color.b), a as u8];
            }
        });
    box_blur_rgba(small.data_mut(), sw, (0, 0, sw, sh), radius);
    let at = (start + at_x, start + at_y);
    let Some(mut out) = stretched(&small, at, (less_w, less_h)) else {
        return (img, Pt::ZERO);
    };
    let at = pad as i32;
    draw_over(&mut out, at, at, &image_into_pixmap(img), 1.0);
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
    draw_over(&mut out, 0, 0, &image_into_pixmap(img), 1.0);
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

/// The gray of a watermark's letters.
const GRAY: u8 = 128;

/// The letters of a watermark as they lie on an image: how much of each
/// pixel they cover, in the rows from `top` on.
pub(crate) struct Mark {
    text: String,
    size: (u32, u32),
    diagonal: bool,
    top: usize,
    cover: Vec<[u8; 1]>,
    /// Their premultiplied colours, when not all are gray: an emoji.
    colors: Vec<[u8; 3]>,
}

impl Mark {
    /// `None` when there is nothing to draw.
    fn new(text: &str, size: (u32, u32), diagonal: bool) -> Option<Self> {
        // The layout breaks lines at all of these.
        let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
        let words = text.split(breaks).map(str::trim).filter(|s| !s.is_empty());
        let line = words.collect::<Vec<_>>().join(" ");
        if line.is_empty() || size.0 == 0 || size.1 == 0 {
            return None;
        }
        let (w, h) = (size.0 as f32, size.1 as f32);
        let angle = if diagonal { h.atan2(w) } else { 0.0 };
        let mut style = Style {
            bold: true,
            ..Style::default()
        };
        let (tw, th) = watermark_font(&line, &mut style, (w, h), angle);
        // Drawn flat first, then turned. A text too long for any size is cut
        // off at both ends. Larger than measured: rounding would break the
        // line, and letters reach out of it
        // (`the_letters_of_a_watermark_are_whole`).
        let edge = (style.font_size * 0.5).ceil();
        let (long, high) = (tw.ceil() + 2.0 * edge, th.ceil() + 2.0 * edge);
        let seen = long.min(w.hypot(h).ceil());
        let mut flat = Pixmap::new(seen as u32, high as u32)?;
        draw_text_color(
            &mut flat,
            &line,
            Rect::from_xywh(((seen - long) / 2.0).round(), 0.0, long, high),
            &style,
            TextAlign::Center,
            Color::rgb(GRAY, GRAY, GRAY),
            Transform::identity(),
        );
        // Where the middle of the image lies on the flat letters: without a
        // turn, a whole number of pixels from their corner.
        let (mut x, mut y) = ((w - seen) / 2.0, (h - high) / 2.0);
        if !diagonal {
            (x, y) = (x.round(), y.round());
        }
        let (mid_x, mid_y) = (w / 2.0 - x - 0.5, h / 2.0 - y - 0.5);
        let (sin, cos) = angle.sin_cos();
        // The rows it reaches.
        let reach = (seen * sin + high * cos) / 2.0 + 2.0;
        let top = (h / 2.0 - reach).floor().max(0.0) as usize;
        let end = (h / 2.0 + reach).ceil().min(h) as usize;
        let turn = Turn {
            angle: (sin, cos),
            // The middle of the first pixel of the first row.
            from: (0.5 - w / 2.0, top as f32 + 0.5 - h / 2.0),
            mid: (mid_x, mid_y),
            size: (size.0 as usize, end.saturating_sub(top)),
        };
        let gray = |p: &[u8; 4]| {
            let gray = u32::from(p[3]) * u32::from(GRAY) / 255;
            p[..3].iter().all(|&c| u32::from(c).abs_diff(gray) <= 2)
        };
        let cover = turn.of(&flat, |p| [p[3]]);
        let colors = if flat.data().as_chunks::<4>().0.iter().all(gray) {
            Vec::new()
        } else {
            turn.of(&flat, |[r, g, b, _]| [r, g, b])
        };
        Some(Self {
            text: text.into(),
            size,
            diagonal,
            top,
            cover,
            colors,
        })
    }

    /// Drawn on `img` (of its size).
    fn draw(&self, img: &mut RgbaImage, alpha: u8) {
        let wide = self.size.0 as usize;
        let rows = as_pixels(img.as_mut()).par_chunks_mut(wide).skip(self.top);
        rows.zip(self.cover.par_chunks(wide))
            .enumerate()
            .for_each(|(y, (row, cover))| {
                let colors = self.colors.get(y * wide..).unwrap_or_default();
                for (x, (p, &[c])) in row.iter_mut().zip(cover).enumerate() {
                    let s = (c as u32 * alpha as u32 + 127) / 255;
                    if s == 0 {
                        continue;
                    }
                    let [r, g, b, a] = *p;
                    // Shares, of 255 × 255, of the letters and of what was there.
                    let (new, old) = (s * 255, a as u32 * (255 - s));
                    let sum = new + old;
                    let color = colors.get(x);
                    let color = color.map_or([GRAY as u32 * new; 3], |c| {
                        c.map(|v| v as u32 * alpha as u32 * 255)
                    });
                    let mix = |c: u32, v: u8| ((c + v as u32 * old + sum / 2) / sum).min(255) as u8;
                    let [red, green, blue] = color;
                    let a = ((sum + 127) / 255) as u8;
                    *p = [mix(red, r), mix(green, g), mix(blue, b), a];
                }
            });
    }
}

/// How the flat letters of a watermark are turned onto the image.
struct Turn {
    /// Sine and cosine.
    angle: (f32, f32),
    /// The first pixel made, from the middle of the image.
    from: (f32, f32),
    /// The middle of the image on the letters.
    mid: (f32, f32),
    /// Pixels a row, and rows.
    size: (usize, usize),
}

impl Turn {
    /// The values `pick` takes of the pixels of `flat`, turned.
    fn of<const N: usize>(
        &self,
        flat: &Pixmap,
        pick: impl Fn([u8; 4]) -> [u8; N] + Sync,
    ) -> Vec<[u8; N]> {
        let ((sin, cos), (dx, from_y)) = (self.angle, self.from);
        let (wide, letters) = (flat.width() as usize, flat.data().as_chunks::<4>().0);
        let at = |x: i64, y: i64| {
            if y < 0 || !(0..wide as i64).contains(&x) {
                return [0; N];
            }
            let pixel = letters.get(y as usize * wide + x as usize);
            pixel.map_or([0; N], |p| pick(*p))
        };
        // In whole numbers, of 2^-32 of a pixel: rounding floats down took
        // most of the time.
        let fixed = |v: f32| (f64::from(v) * 2.0f64.powi(32)) as i64;
        let (step_x, step_y) = (fixed(cos), fixed(sin));
        let (across, rows) = self.size;
        let mut out = vec![[0; N]; across * rows];
        let rows = out.par_chunks_mut(across).enumerate();
        rows.for_each(|(row, out)| {
            let dy = from_y + row as f32;
            let mut x = fixed(cos * dx - sin * dy + self.mid.0);
            let mut y = fixed(sin * dx + cos * dy + self.mid.1);
            for o in out {
                // The letters' pixels round this one, by how near they are.
                let (i, j) = (x >> 32, y >> 32);
                if i >= -1 && j >= -1 && i < wide as i64 && j < flat.height() as i64 {
                    let (right, below) = ((x >> 24) & 255, (y >> 24) & 255);
                    let (left, above) = (256 - right, 256 - below);
                    let mut sum = [1 << 15; N];
                    for (four, share) in [
                        (at(i, j), left * above),
                        (at(i + 1, j), right * above),
                        (at(i, j + 1), left * below),
                        (at(i + 1, j + 1), right * below),
                    ] {
                        for (s, v) in sum.iter_mut().zip(four) {
                            *s += i64::from(v) * share;
                        }
                    }
                    *o = sum.map(|s| (s >> 16) as u8);
                }
                x += step_x;
                y += step_y;
            }
        });
        out
    }
}

/// The largest watermark that is kept, in bytes.
const MARK_LIMIT: usize = 128 << 20;

fn watermark(
    img: &mut RgbaImage,
    text: &str,
    opacity: f32,
    diagonal: bool,
    kept: &mut Option<Mark>,
) {
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    if alpha == 0 {
        return;
    }
    let size = img.dimensions();
    let same = |m: &Mark| m.text == text && m.size == size && m.diagonal == diagonal;
    if !kept.as_ref().is_some_and(same) {
        // The old one goes before the new one is made.
        *kept = None;
        *kept = Mark::new(text, size, diagonal);
    }
    if let Some(mark) = kept {
        mark.draw(img, alpha);
        if mark.cover.len() + 3 * mark.colors.len() > MARK_LIMIT {
            *kept = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `img` drawn on `out`, `at` pixels from its corner.
    fn placed(mut out: Pixmap, at: u32, img: &RgbaImage) -> RgbaImage {
        let (at, src, paint) = (at as i32, image_to_pixmap(img), PixmapPaint::default());
        out.draw_pixmap(at, at, src.as_ref(), &paint, Transform::identity(), None);
        pixmap_into_image(out)
    }

    /// The effects drawn on the whole image, to check that those that draw
    /// only what differs match them. [`round_whole`] is that of the corners.
    fn torn_whole(img: &mut RgbaImage, size: f32, [top, right, bottom, left]: [bool; 4]) {
        let (w, h) = img.dimensions();
        let size = size.max(2.0).min(w.min(h) as f32 * 0.25);
        let (above, below) = (jagged(w, size, 11), jagged(w, size, 23));
        let (before, after) = (jagged(h, size, 37), jagged(h, size, 41));
        for (x, y, p) in img.enumerate_pixels_mut() {
            for (on, depth, dist) in [
                (top, above[x as usize], y),
                (bottom, below[x as usize], h - 1 - y),
                (left, before[y as usize], x),
                (right, after[y as usize], w - 1 - x),
            ] {
                if on {
                    let share = (dist as f32 - depth + 1.0).clamp(0.0, 1.0);
                    p.0[3] = (p.0[3] as f32 * share) as u8;
                }
            }
        }
    }

    fn border_whole(img: &RgbaImage, b: u32, color: Color, radius: f32) -> RgbaImage {
        let mut out = Pixmap::new(img.width() + 2 * b, img.height() + 2 * b).unwrap();
        let outer = Rect::from_xywh(0.0, 0.0, out.width() as f32, out.height() as f32);
        let r = if radius > 0.5 { radius + b as f32 } else { 0.0 };
        let (path, paint) = (rounded_rect_path(outer, r).unwrap(), paint(color));
        out.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        placed(out, b, img)
    }

    fn shadow_whole(img: &RgbaImage, off: u32, blur: f32, color: Color) -> RgbaImage {
        let (w, h) = img.dimensions();
        let pad = (blur * 2.0).ceil() as u32;
        let (ow, oh) = (w + pad * 2 + off, h + pad * 2 + off);
        let mut out = Pixmap::new(ow, oh).unwrap();
        let pixels = as_pixels(out.data_mut());
        for (x, y, p) in img.enumerate_pixels() {
            let a = p.0[3] as u32 * color.a as u32 / 255;
            let mul = |c: u8| (c as u32 * a / 255) as u8;
            pixels[((y + pad + off) * ow + x + pad + off) as usize] =
                [mul(color.r), mul(color.g), mul(color.b), a as u8];
        }
        let radius = (blur * 0.5).round() as u32;
        box_blur_rgba(out.data_mut(), ow, (0, 0, ow, oh), radius);
        placed(out, pad, img)
    }

    /// Plain images, ones with a see-through part and with cut edges.
    fn samples() -> Vec<RgbaImage> {
        let mut all = Vec::new();
        for (w, h) in [(180, 130), (131, 260), (40, 9), (1, 1), (1, 60)] {
            let plain = RgbaImage::from_fn(w, h, |x, y| {
                image::Rgba([(x * 7) as u8, (y * 5) as u8, 90, 255])
            });
            let mut hole = plain.clone();
            for (x, y) in (h / 4..h / 2).flat_map(|y| (w / 3..w / 2).map(move |x| (x, y))) {
                hole.get_pixel_mut(x, y).0[3] = 0;
            }
            let (mut torn, mut top) = (plain.clone(), plain.clone());
            torn_edge(&mut torn, 9.0, [true, false, true, true]);
            torn_edge(&mut top, 9.0, [true, false, false, false]);
            let round = round_corners(plain.clone(), 12.0);
            all.extend([plain, hole, torn, top, round]);
        }
        all
    }

    /// The export must not change by drawing less.
    #[test]
    fn effects_are_drawn_as_they_were_on_the_whole_image() {
        // The colour of a see-through pixel does not count.
        let shown = |img: RgbaImage| image_into_pixmap(img).take();
        for (i, img) in samples().into_iter().enumerate() {
            for v in [0.0, 1.0, 7.3, 21.0, 400.0] {
                let ours = shown(round_corners(img.clone(), v));
                assert!(
                    ours == shown(round_whole(img.clone(), v)),
                    "corners {v}, {i}"
                );
                for sides in [[true; 4], [false, true, false, false]] {
                    let (mut ours, mut whole) = (img.clone(), img.clone());
                    torn_edge(&mut ours, v, sides);
                    torn_whole(&mut whole, v, sides);
                    assert!(ours == whole, "edges {v}, {i}");
                }
                for color in [Color::rgba(200, 30, 60, 160), Color::BLACK] {
                    for width in [1, 14] {
                        let ours = border(img.clone(), width as f32, color, v);
                        assert!(
                            ours == border_whole(&img, width, color, v),
                            "border {v}, {i}"
                        );
                    }
                    let blur = v.min(30.0);
                    for offset in [0, 9] {
                        let (ours, _) = shadow(img.clone(), offset as f32, blur, color);
                        assert!(
                            ours == shadow_whole(&img, offset, blur, color),
                            "shadow {v} {offset}, {i}"
                        );
                    }
                }
            }
        }
    }

    /// The part that is blurred does not grow with the image.
    #[test]
    fn only_the_corners_and_edges_differ_along_an_image() {
        let plain = RgbaImage::from_pixel(300, 200, image::Rgba([255; 4]));
        assert_eq!(alike(&plain), [(0, 300), (0, 200)]);
        let [x, y] = alike(&round_corners(plain, 20.0));
        assert!(x.0 <= 22 && x.1 >= 278, "{x:?}");
        assert!(y.0 <= 22 && y.1 >= 178, "{y:?}");
    }

    /// The letters are drawn once, not at every step of the opacity.
    #[test]
    fn a_watermark_is_kept_for_the_next_opacity() {
        let mut kept = None;
        let mut letters = None;
        for (text, opacity, side, diagonal, same) in [
            ("A", 0.2, 300, true, false),
            ("A", 0.9, 300, true, true),
            ("B", 0.9, 300, true, false),
            ("B", 0.9, 300, false, false),
            ("B", 0.9, 200, false, false),
        ] {
            // As many pixels, of another shape.
            let img = RgbaImage::from_pixel(side, 60_000 / side, image::Rgba([255; 4]));
            let mark = [Effect::Watermark {
                text: text.into(),
                opacity,
                diagonal,
            }];
            let now = apply_effects_kept(img.clone(), 0.0, &mark, &mut kept);
            assert!(
                now == apply_effects(img.clone(), 0.0, &mark),
                "{text} {opacity}"
            );
            let old = std::mem::replace(&mut letters, kept.as_ref().map(|m| m.cover.as_ptr()));
            assert!(
                !same || (letters.is_some() && letters == old),
                "{text} {opacity}"
            );
        }
    }

    /// An emoji keeps its colours, where the system has one in colour.
    #[test]
    fn an_emoji_in_a_watermark_keeps_its_colours() {
        let colourful = |img: &RgbaImage| {
            let far = |p: &&image::Rgba<u8>| p.0[0].abs_diff(p.0[2]) > 90;
            img.pixels().filter(far).count()
        };
        let mut alone = Pixmap::new(200, 200).unwrap();
        let style = Style {
            font_size: 80.0,
            ..Style::default()
        };
        let rect = Rect::from_xywh(0.0, 0.0, 200.0, 200.0);
        let (center, gray) = (TextAlign::Center, Color::rgb(GRAY, GRAY, GRAY));
        let still = Transform::identity();
        draw_text_color(&mut alone, "😀", rect, &style, center, gray, still);
        if colourful(&pixmap_into_image(alone)) == 0 {
            return;
        }
        for diagonal in [false, true] {
            let mark = |text: &str| Effect::Watermark {
                text: text.into(),
                opacity: 1.0,
                diagonal,
            };
            let img = RgbaImage::from_pixel(300, 200, image::Rgba([255; 4]));
            let (with, _) = apply_effects(img.clone(), 0.0, &[mark("A😀")]);
            assert!(colourful(&with) > 100, "{diagonal}");
            // The letter beside it is as gray as ever.
            assert!(with.pixels().any(|p| p.0 == [GRAY, GRAY, GRAY, 255]));
            let (without, _) = apply_effects(img, 0.0, &[mark("A")]);
            assert_eq!(colourful(&without), 0);
        }
    }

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
