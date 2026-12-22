//! Whole-image effects: color filters, rounded corners, torn edges,
//! capture info, watermark, border and drop shadow.

use crate::objects::{paint, rounded_rect_path};
use crate::pixels::{as_pixels, box_blur_rgba, image_to_pixmap, pixmap_into_image};
use crate::text::{TextAlign, draw_text_color};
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
            Effect::Watermark { text, opacity } => img = watermark(img, text, *opacity),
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

fn watermark(img: RgbaImage, text: &str, opacity: f32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let mut pm = image_to_pixmap(&img);
    let style = Style {
        font_size: (w.min(h) as f32 / 7.0).max(12.0),
        bold: true,
        ..Style::default()
    };
    let r = Rect::from_xywh(0.0, 0.0, w as f32, h as f32);
    // Text takes only its colour's alpha: the watermark's opacity goes there.
    let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    draw_text_color(
        &mut pm,
        text,
        r,
        &style,
        TextAlign::Center,
        Color::rgba(128, 128, 128, alpha),
        Transform::identity(),
    );
    pixmap_into_image(pm)
}

#[cfg(test)]
mod tests {
    use super::*;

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
