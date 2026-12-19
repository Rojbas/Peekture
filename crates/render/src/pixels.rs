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

/// [`pixmap_to_image`] taking the pixmap: converted in place, so the pixels
/// are never held twice (an export of a large image held two full copies).
pub fn pixmap_into_image(pm: Pixmap) -> RgbaImage {
    let (w, h) = (pm.width(), pm.height());
    let mut data = pm.take();
    unpremultiply(&mut data);
    RgbaImage::from_raw(w, h, data).unwrap_or_default()
}

/// Premultiplied RGBA bytes → straight, in place.
fn unpremultiply(data: &mut [u8]) {
    as_pixels(data).par_iter_mut().for_each(|p| {
        let [r, g, b, alpha] = *p;
        if alpha != 0 && alpha != 255 {
            let a = alpha as u32;
            let div = |c: u8| ((c as u32 * 255 + a / 2) / a).min(255) as u8;
            *p = [div(r), div(g), div(b), alpha];
        }
    });
}

/// Premultiplied pixmap → straight RGBA image.
pub fn pixmap_to_image(pm: &Pixmap) -> RgbaImage {
    let mut data = pm.data().to_vec();
    unpremultiply(&mut data);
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
    box_blur(&mut buf, w as usize, h as usize, radius as usize);
    for (row, src) in region_rows(stride_w, region).zip(buf.chunks_exact(w as usize)) {
        if let Some(dst) = pixels.get_mut(row) {
            dst.copy_from_slice(src);
        }
    }
}

/// [`box_blur_rgba`] of a `w` × `h` buffer of `C`-channel pixels, in place.
/// Each pass reads a copy and writes rows (in parallel) from running sums
/// over contiguous memory, so it is cheap however tall the buffer; the sums
/// are those of a pass along a line, so the result is the same.
pub(crate) fn box_blur<const C: usize>(buf: &mut [[u8; C]], w: usize, h: usize, r: usize) {
    if r == 0 || w == 0 || h == 0 || buf.len() != w * h {
        return;
    }
    let r = r.min(MAX_RADIUS);
    let mut src = buf.to_vec();
    for _ in 0..3 {
        src.copy_from_slice(buf);
        blur_rows(&src, buf, w, r);
        src.copy_from_slice(buf);
        blur_columns(&src, buf, w, h, r);
    }
}

/// Largest blur radius: the sum of a window of 255s, `255 × (2r + 1)`, and
/// one more value added before one is taken away, still fit a `u32`. A
/// larger one (a blur intensity of a billion, from a file or a script)
/// overflowed the sums. Far beyond a line's length, a larger radius
/// changes only how much its two end pixels weigh
/// (`a_huge_radius_blurs_at_once_without_overflow`).
const MAX_RADIUS: usize = (u32::MAX / 255 / 2 - 1) as usize;

/// The window of radius `r` around `c` on a line of `n` values with its
/// edges clamped (`n` > 0): how many times the first value counts (the part
/// before the line), the values inside the line, and how many times the
/// last one counts (the part after it). Found at once rather than step by
/// step, which took as long as the radius however short the line.
fn window_at(c: usize, r: usize, n: usize) -> (usize, std::ops::RangeInclusive<usize>, usize) {
    let last = n.saturating_sub(1);
    let before = r.saturating_sub(c);
    let after = c.saturating_add(r).saturating_sub(last);
    (
        before,
        c.saturating_sub(r).min(last)..=c.saturating_add(r).min(last),
        after,
    )
}

/// One horizontal pass: each row of `out` is the box average of the same
/// row of `src`, edges clamped.
fn blur_rows<const C: usize>(src: &[[u8; C]], out: &mut [[u8; C]], w: usize, r: usize) {
    let window = (2 * r + 1) as u32;
    out.par_chunks_mut(w)
        .zip(src.par_chunks(w))
        .for_each(|(out, line)| {
            let at = |i: usize| line.get(i).copied().unwrap_or([0; C]);
            let mut sum = [0u32; C];
            let (before, inside, after) = window_at(0, r, w);
            for (k, n) in [(0, before), (w - 1, after)] {
                for (s, v) in sum.iter_mut().zip(at(k)) {
                    *s = s.saturating_add((v as u32).saturating_mul(n as u32));
                }
            }
            for v in line.get(inside).unwrap_or_default() {
                for (s, v) in sum.iter_mut().zip(v) {
                    *s += *v as u32;
                }
            }
            for (i, o) in out.iter_mut().enumerate() {
                *o = sum.map(|s| (s / window) as u8);
                let (add, sub) = (at((i + r + 1).min(w - 1)), at(i.saturating_sub(r)));
                for ((s, a), b) in sum.iter_mut().zip(add).zip(sub) {
                    *s = *s + a as u32 - b as u32;
                }
            }
        });
}

/// Rows per band of a vertical pass: each band primes its own column sums.
const BAND: usize = 64;

/// One vertical pass: each column of `out` is the box average of the same
/// column of `src`, edges clamped. Bands of rows run in parallel, each
/// sliding one sum per column down its rows.
fn blur_columns<const C: usize>(
    src: &[[u8; C]],
    out: &mut [[u8; C]],
    w: usize,
    h: usize,
    r: usize,
) {
    let window = (2 * r + 1) as u32;
    let row = |y: usize| src.get(y * w..(y + 1) * w).unwrap_or(&[]);
    out.par_chunks_mut(w * BAND)
        .enumerate()
        .for_each(|(band, out)| {
            let y0 = band * BAND;
            let mut sums = vec![[0u32; C]; w];
            let (before, inside, after) = window_at(y0, r, h);
            for (y, n) in [(0, before), (h - 1, after)] {
                for (s, p) in sums.iter_mut().zip(row(y)) {
                    for (s, v) in s.iter_mut().zip(p) {
                        *s = s.saturating_add((*v as u32).saturating_mul(n as u32));
                    }
                }
            }
            for y in inside {
                for (s, p) in sums.iter_mut().zip(row(y)) {
                    for (s, v) in s.iter_mut().zip(p) {
                        *s += *v as u32;
                    }
                }
            }
            for (dy, out) in out.chunks_mut(w).enumerate() {
                let y = y0 + dy;
                for (o, s) in out.iter_mut().zip(&sums) {
                    *o = s.map(|s| (s / window) as u8);
                }
                let (add, sub) = (row((y + r + 1).min(h - 1)), row(y.saturating_sub(r)));
                for ((s, a), b) in sums.iter_mut().zip(add).zip(sub) {
                    for ((s, a), b) in s.iter_mut().zip(a).zip(b) {
                        *s = *s + *a as u32 - *b as u32;
                    }
                }
            }
        });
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

    /// The blur as it was first written (one line at a time, columns read
    /// down the buffer), kept to check that the fast one matches it.
    fn reference_blur(buf: &mut [[u8; 4]], w: usize, h: usize, r: usize) {
        for _ in 0..3 {
            for horizontal in [true, false] {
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
                    for k in 0..=2 * r {
                        let i = (k as isize - r as isize).clamp(0, len as isize - 1) as usize;
                        for (s, v) in sum.iter_mut().zip(src[idx(line, i)]) {
                            *s += v as u32;
                        }
                    }
                    for i in 0..len {
                        buf[idx(line, i)] = sum.map(|s| (s / window) as u8);
                        let add = src[idx(line, (i + r + 1).min(len - 1))];
                        let sub = src[idx(line, (i as isize - r as isize).max(0) as usize)];
                        for ((s, a), b) in sum.iter_mut().zip(add).zip(sub) {
                            *s = *s + a as u32 - b as u32;
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_blur_matches_the_line_by_line_one_exactly() {
        let mut seed = 0x2545_f491_u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        };
        for (w, h) in [
            (1, 1),
            (1, 9),
            (9, 1),
            (3, 200),
            (200, 3),
            (70, 150),
            (257, 131),
        ] {
            // Radii longer than a side: the window is found at once there.
            for r in [1, 2, 4, 6, 140, 300] {
                let px: Vec<[u8; 4]> = (0..w * h)
                    .map(|_| [next(), next(), next(), next()])
                    .collect();
                let mut want = px.clone();
                reference_blur(&mut want, w, h, r);
                let mut got = px.clone();
                box_blur(&mut got, w, h, r);
                assert_eq!(got, want, "{w}×{h}, radius {r}");
                // One channel alone (the drop shadow) blurs as that channel.
                let mut alpha: Vec<[u8; 1]> = px.iter().map(|p| [p[3]]).collect();
                box_blur(&mut alpha, w, h, r);
                assert!(
                    alpha.iter().zip(&want).all(|(a, p)| a[0] == p[3]),
                    "{w}×{h}, radius {r}, alpha"
                );
                // A region of a larger buffer.
                let mut data: Vec<u8> = (0..(w + 5) * (h + 2) * 4).map(|_| next()).collect();
                let mut region: Vec<[u8; 4]> = (0..h)
                    .flat_map(|y| {
                        let at = ((y + 1) * (w + 5) + 2) * 4;
                        data[at..at + w * 4].as_chunks::<4>().0.to_vec()
                    })
                    .collect();
                reference_blur(&mut region, w, h, r);
                box_blur_rgba(
                    &mut data,
                    (w + 5) as u32,
                    (2, 1, w as u32, h as u32),
                    r as u32,
                );
                for y in 0..h {
                    let at = ((y + 1) * (w + 5) + 2) * 4;
                    assert_eq!(
                        data[at..at + w * 4].as_chunks::<4>().0,
                        &region[y * w..(y + 1) * w]
                    );
                }
            }
        }
    }

    /// A radius of a billion (a blur intensity from a file or a script)
    /// took as long as the radius on every line, and overflowed the sums
    /// beyond 8.4 million. It blurs at once: a flat region stays flat, and
    /// any radius beyond `MAX_RADIUS` blurs as that one.
    #[test]
    fn a_huge_radius_blurs_at_once_without_overflow() {
        let (w, h) = (300, 200);
        let all = (0, 0, w, h);
        let start = std::time::Instant::now();
        let mut flat = vec![255u8; (w * h * 4) as usize];
        box_blur_rgba(&mut flat, w, all, 1_000_000_000);
        assert!(flat.iter().all(|&v| v == 255));
        let mut seed = 0x2545_f491_u32;
        let noise: Vec<u8> = (0..w * h * 4)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect();
        let mut huge = noise.clone();
        box_blur_rgba(&mut huge, w, all, u32::MAX);
        let mut largest = noise.clone();
        box_blur_rgba(&mut largest, w, all, MAX_RADIUS as u32);
        assert_eq!(huge, largest);
        assert_ne!(huge, noise);
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(5), "{took:?}");
    }

    #[test]
    fn blur_of_flat_region_is_identity() {
        let mut data = vec![100u8; 10 * 10 * 4];
        box_blur_rgba(&mut data, 10, (0, 0, 10, 10), 3);
        assert!(data.iter().all(|&v| v == 100));
    }
}
