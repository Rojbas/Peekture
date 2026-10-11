//! Pixel-buffer helpers: premultiplication, blur, pixelate.

use image::RgbaImage;
use rayon::prelude::*;
use tiny_skia::{IntSize, Pixmap};

/// Straight RGBA image → premultiplied tiny-skia pixmap.
pub fn image_to_pixmap(img: &RgbaImage) -> Pixmap {
    let (w, h) = img.dimensions();
    let mut data = img.as_raw().clone();
    data.par_chunks_exact_mut(4).for_each(|p| {
        let a = p[3] as u32;
        if a != 255 {
            p[0] = ((p[0] as u32 * a + 127) / 255) as u8;
            p[1] = ((p[1] as u32 * a + 127) / 255) as u8;
            p[2] = ((p[2] as u32 * a + 127) / 255) as u8;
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
    data.par_chunks_exact_mut(4).for_each(|p| {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            p[0] = ((p[0] as u32 * 255 + a / 2) / a).min(255) as u8;
            p[1] = ((p[1] as u32 * 255 + a / 2) / a).min(255) as u8;
            p[2] = ((p[2] as u32 * 255 + a / 2) / a).min(255) as u8;
        }
    });
    RgbaImage::from_raw(pm.width(), pm.height(), data).unwrap_or_default()
}

/// Three-pass box blur (≈ gaussian) of a sub-rectangle of an RGBA buffer
/// (premultiplied or straight — the math is the same per channel).
pub fn box_blur_rgba(
    data: &mut [u8],
    stride_w: u32,
    (x0, y0, w, h): (u32, u32, u32, u32),
    radius: u32,
) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let (w, h) = (w as usize, h as usize);
    let mut buf = vec![[0u8; 4]; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = ((y0 as usize + y) * stride_w as usize + x0 as usize + x) * 4;
            buf[y * w + x] = [data[i], data[i + 1], data[i + 2], data[i + 3]];
        }
    }
    let r = radius as usize;
    for _ in 0..3 {
        blur_pass(&mut buf, w, h, r, true);
        blur_pass(&mut buf, w, h, r, false);
    }
    for y in 0..h {
        for x in 0..w {
            let i = ((y0 as usize + y) * stride_w as usize + x0 as usize + x) * 4;
            data[i..i + 4].copy_from_slice(&buf[y * w + x]);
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
    let window = (2 * r + 1) as u32;
    for line in 0..lines {
        let mut sum = [0u32; 4];
        // Prime the window with clamped edge samples.
        for k in 0..=2 * r {
            let i = (k as isize - r as isize).clamp(0, len as isize - 1) as usize;
            let p = src[idx(line, i)];
            for c in 0..4 {
                sum[c] += p[c] as u32;
            }
        }
        for i in 0..len {
            let out = &mut buf[idx(line, i)];
            for c in 0..4 {
                out[c] = (sum[c] / window) as u8;
            }
            let add = (i + r + 1).min(len - 1);
            let sub = (i as isize - r as isize).max(0) as usize;
            let pa = src[idx(line, add)];
            let ps = src[idx(line, sub)];
            for c in 0..4 {
                sum[c] = sum[c] + pa[c] as u32 - ps[c] as u32;
            }
        }
    }
}

/// Replace each `block`×`block` cell of the region with its average color.
pub fn pixelate_rgba(
    data: &mut [u8],
    stride_w: u32,
    (x0, y0, w, h): (u32, u32, u32, u32),
    block: u32,
) {
    let block = block.max(2);
    let stride = stride_w as usize;
    let mut by = 0;
    while by < h {
        let bh = block.min(h - by);
        let mut bx = 0;
        while bx < w {
            let bw = block.min(w - bx);
            let mut sum = [0u64; 4];
            for y in 0..bh {
                for x in 0..bw {
                    let i = ((y0 + by + y) as usize * stride + (x0 + bx + x) as usize) * 4;
                    for c in 0..4 {
                        sum[c] += data[i + c] as u64;
                    }
                }
            }
            let n = (bw * bh) as u64;
            let avg = sum.map(|s| (s / n) as u8);
            for y in 0..bh {
                for x in 0..bw {
                    let i = ((y0 + by + y) as usize * stride + (x0 + bx + x) as usize) * 4;
                    data[i..i + 4].copy_from_slice(&avg);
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
pub(crate) fn blend_premul(dst: &mut [u8], color: [u8; 4], cov: u8) {
    let a = color[3] as u32 * cov as u32 / 255;
    if a == 0 {
        return;
    }
    let inv = 255 - a;
    for c in 0..3 {
        dst[c] = ((color[c] as u32 * a + dst[c] as u32 * inv) / 255) as u8;
    }
    dst[3] = (a + dst[3] as u32 * inv / 255).min(255) as u8;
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
