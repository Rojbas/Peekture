//! Pixel-buffer helpers: premultiplication, blur, pixelate.

use image::RgbaImage;
use rayon::prelude::*;
use tiny_skia::{IntSize, Pixmap};

/// An RGBA byte buffer as pixels (a trailing partial pixel is ignored).
pub(crate) fn as_pixels(data: &mut [u8]) -> &mut [[u8; 4]] {
    data.as_chunks_mut::<4>().0
}

/// Straight RGBA image → premultiplied tiny-skia pixmap.
pub fn image_to_pixmap(img: &RgbaImage) -> Pixmap {
    let (w, h) = img.dimensions();
    let mut data = img.as_raw().clone();
    as_pixels(&mut data).par_iter_mut().for_each(|p| {
        let [r, g, b, a] = *p;
        if a != 255 {
            let mul = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
            *p = [mul(r), mul(g), mul(b), a];
        }
    });
    let Some(size) = IntSize::from_wh(w, h) else {
        return new_pixmap(1, 1);
    };
    Pixmap::from_vec(data, size).unwrap_or_else(|| new_pixmap(w, h))
}

/// A transparent pixmap of at least 1×1. A size tiny-skia cannot allocate
/// falls back to a single pixel instead of failing.
#[allow(clippy::expect_used)]
pub(crate) fn new_pixmap(w: u32, h: u32) -> Pixmap {
    Pixmap::new(w.max(1), h.max(1))
        .or_else(|| Pixmap::new(1, 1))
        .expect("1x1 pixmap")
}

/// Premultiplied pixmap → straight RGBA image.
pub fn pixmap_to_image(pm: &Pixmap) -> RgbaImage {
    let mut data = pm.data().to_vec();
    as_pixels(&mut data).par_iter_mut().for_each(|p| {
        let [r, g, b, alpha] = *p;
        if alpha != 0 && alpha != 255 {
            let a = alpha as u32;
            let div = |c: u8| ((c as u32 * 255 + a / 2) / a).min(255) as u8;
            *p = [div(r), div(g), div(b), alpha];
        }
    });
    RgbaImage::from_raw(pm.width(), pm.height(), data).unwrap_or_default()
}

/// Pixel index ranges of the rows of region `(x0, y0, w, h)` in a buffer
/// `stride` pixels wide.
fn region_rows(
    stride: u32,
    (x0, y0, w, h): (u32, u32, u32, u32),
) -> impl Iterator<Item = std::ops::Range<usize>> {
    let (stride, x0, w) = (stride as usize, x0 as usize, w as usize);
    (y0 as usize..y0 as usize + h as usize).map(move |y| {
        let start = y * stride + x0;
        start..start + w
    })
}

/// Three-pass box blur (≈ gaussian) of a sub-rectangle of an RGBA buffer
/// (premultiplied or straight — the math is the same per channel). A region
/// that does not fit the buffer is left alone.
pub fn box_blur_rgba(data: &mut [u8], stride_w: u32, region: (u32, u32, u32, u32), radius: u32) {
    let (x0, _, w, h) = region;
    if radius == 0 || w == 0 || h == 0 || x0.saturating_add(w) > stride_w {
        return;
    }
    let pixels = as_pixels(data);
    let mut buf = Vec::with_capacity(w as usize * h as usize);
    for row in region_rows(stride_w, region) {
        let Some(row) = pixels.get(row) else {
            return;
        };
        buf.extend_from_slice(row);
    }
    let (w, h, r) = (w as usize, h as usize, radius as usize);
    for _ in 0..3 {
        blur_pass(&mut buf, w, h, r, true);
        blur_pass(&mut buf, w, h, r, false);
    }
    for (row, src) in region_rows(stride_w, region).zip(buf.chunks_exact(w)) {
        if let Some(dst) = pixels.get_mut(row) {
            dst.copy_from_slice(src);
        }
    }
}

fn blur_pass(buf: &mut [[u8; 4]], w: usize, h: usize, r: usize, horizontal: bool) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let idx = |line: usize, i: usize| {
        if horizontal {
            line * w + i
        } else {
            i * w + line
        }
    };
    let src = buf.to_vec();
    let at = |line: usize, i: usize| src.get(idx(line, i)).copied().unwrap_or_default();
    let window = (2 * r + 1) as u32;
    for line in 0..lines {
        let mut sum = [0u32; 4];
        // Prime the window with clamped edge samples.
        for k in 0..=2 * r {
            let i = (k as isize - r as isize).clamp(0, len as isize - 1) as usize;
            for (s, v) in sum.iter_mut().zip(at(line, i)) {
                *s += v as u32;
            }
        }
        for i in 0..len {
            if let Some(out) = buf.get_mut(idx(line, i)) {
                *out = sum.map(|s| (s / window) as u8);
            }
            let add = (i + r + 1).min(len - 1);
            let sub = (i as isize - r as isize).max(0) as usize;
            for ((s, a), b) in sum.iter_mut().zip(at(line, add)).zip(at(line, sub)) {
                *s = *s + a as u32 - b as u32;
            }
        }
    }
}

/// Replace each `block`×`block` cell of the region with its average color.
/// Rows of the region outside the buffer are skipped.
pub fn pixelate_rgba(
    data: &mut [u8],
    stride_w: u32,
    (x0, y0, w, h): (u32, u32, u32, u32),
    block: u32,
) {
    if x0.saturating_add(w) > stride_w {
        return;
    }
    let pixels = as_pixels(data);
    let block = block.max(2);
    let mut by = 0;
    while by < h {
        let bh = block.min(h - by);
        let mut bx = 0;
        while bx < w {
            let bw = block.min(w - bx);
            let cell = (x0 + bx, y0 + by, bw, bh);
            let (mut sum, mut n) = ([0u64; 4], 0u64);
            for row in region_rows(stride_w, cell) {
                for p in pixels.get(row).unwrap_or_default() {
                    for (s, v) in sum.iter_mut().zip(p) {
                        *s += *v as u64;
                    }
                    n += 1;
                }
            }
            if n > 0 {
                let avg = sum.map(|s| (s / n) as u8);
                for row in region_rows(stride_w, cell) {
                    if let Some(row) = pixels.get_mut(row) {
                        row.fill(avg);
                    }
                }
            }
            bx += block;
        }
        by += block;
    }
}

/// Source-over blend of a straight color with coverage `cov` (0..=255)
/// into a premultiplied pixel.
#[inline]
pub(crate) fn blend_premul(dst: &mut [u8; 4], color: [u8; 4], cov: u8) {
    let a = color[3] as u32 * cov as u32 / 255;
    if a == 0 {
        return;
    }
    let inv = 255 - a;
    let mix = |c: u8, d: u8| ((c as u32 * a + d as u32 * inv) / 255) as u8;
    *dst = [
        mix(color[0], dst[0]),
        mix(color[1], dst[1]),
        mix(color[2], dst[2]),
        (a + dst[3] as u32 * inv / 255).min(255) as u8,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiply_round_trip_opaque() {
        let img = RgbaImage::from_pixel(3, 2, image::Rgba([10, 200, 30, 255]));
        assert_eq!(pixmap_to_image(&image_to_pixmap(&img)), img);
    }

    #[test]
    fn blur_of_flat_region_is_identity() {
        let mut data = vec![100u8; 10 * 10 * 4];
        box_blur_rgba(&mut data, 10, (0, 0, 10, 10), 3);
        assert!(data.iter().all(|&v| v == 100));
    }
}
