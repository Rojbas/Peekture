//! Pixel-buffer helpers: premultiplication, blur, pixelate.

use image::RgbaImage;
use rayon::prelude::*;
use tiny_skia::{IntSize, Paint, Pixmap, PixmapMut, PixmapPaint, Transform};

/// An RGBA byte buffer as pixels (a trailing partial pixel is ignored).
pub(crate) fn as_pixels(data: &mut [u8]) -> &mut [[u8; 4]] {
    data.as_chunks_mut::<4>().0
}

/// `f` on the pixels of `data`, a share at a time, on all cores: handed out one
/// by one, they took up to twice as long.
pub(crate) fn in_shares(data: &mut [u8], f: impl Fn(&mut [[u8; 4]]) + Send + Sync) {
    as_pixels(data).par_chunks_mut(1 << 14).for_each(f);
}

/// A pixmap of these premultiplied bytes, copied by all cores.
pub(crate) fn pixmap_of(data: &[u8], w: u32, h: u32) -> Pixmap {
    let mut pm = new_pixmap(w, h);
    let parts = pm.data_mut().par_chunks_mut(1 << 16);
    parts.zip(data.par_chunks(1 << 16)).for_each(|(to, from)| {
        if let Some(to) = to.get_mut(..from.len()) {
            to.copy_from_slice(from);
        }
    });
    pm
}

/// Whether [`image_to_pixmap`] can draw `img`: it has pixels, and no more in a
/// row than tiny-skia takes.
pub(crate) fn drawable(img: &RgbaImage) -> bool {
    let (w, h) = img.dimensions();
    h > 0 && (1..=i32::MAX as u32 / 4).contains(&w)
}

/// Straight RGBA image → premultiplied tiny-skia pixmap; a blank one for an
/// image that cannot be drawn ([`crate::undrawable`] tells).
pub fn image_to_pixmap(img: &RgbaImage) -> Pixmap {
    image_into_pixmap(img.clone())
}

/// [`image_to_pixmap`] taking the image: converted in place.
pub(crate) fn image_into_pixmap(img: RgbaImage) -> Pixmap {
    let (w, h) = img.dimensions();
    let mut data = img.into_raw();
    // An image may hold more bytes than its size takes (one from the clipboard
    // is made of what is there); a pixmap may not, and it came out blank
    // (`an_image_with_bytes_to_spare_is_drawn`).
    data.truncate(w as usize * h as usize * 4);
    in_shares(&mut data, |share| {
        for p in share {
            let [r, g, b, a] = *p;
            if a != 255 {
                let mul = |c: u8| ((c as u32 * a as u32 + 127) / 255) as u8;
                *p = [mul(r), mul(g), mul(b), a];
            }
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
    in_shares(data, |share| {
        for p in share {
            let [r, g, b, alpha] = *p;
            if alpha != 0 && alpha != 255 {
                let a = alpha as u32;
                let div = |c: u8| ((c as u32 * 255 + a / 2) / a).min(255) as u8;
                *p = [div(r), div(g), div(b), alpha];
            }
        }
    });
}

/// Rows one task of a parallel drawing loop draws.
const STRIP: usize = 64;

/// `draw` called, on all cores, for strips of the `w` pixels wide `pixels`:
/// with the row each starts at.
pub(crate) fn in_strips(pixels: &mut [u8], w: u32, draw: impl Fn(u32, PixmapMut) + Sync) {
    let strips = pixels.par_chunks_mut(w as usize * 4 * STRIP).enumerate();
    strips.for_each(|(i, strip)| {
        let rows = (strip.len() / 4) as u32 / w;
        if let Some(strip) = PixmapMut::from_bytes(strip, w, rows) {
            draw((i * STRIP) as u32, strip);
        }
    });
}

/// `src` drawn over `out` with its corner at `x`, `y`: the pixels tiny-skia
/// draws (`drawn_over_as_tiny_skia_draws_it`), on all cores and, at full
/// opacity, without its general machinery, ten times as fast. But tiny-skia
/// draws the last row and column of a picture moved up or left once more;
/// those of a layer are transparent.
pub(crate) fn draw_over(out: &mut Pixmap, x: i32, y: i32, src: &Pixmap, opacity: f32) {
    let (ow, oh) = (out.width() as usize, out.height() as usize);
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    // The columns or rows (start, end) of `src` that lie on `out`, and where.
    let part = |at: i32, side: usize, whole: usize| {
        let at = i64::from(at);
        let from = (-at).clamp(0, side as i64);
        let to = (whole as i64 - at).clamp(from, side as i64);
        (from as usize, to as usize, (at + from).max(0) as usize)
    };
    let (x0, x1, left) = part(x, sw, ow);
    let (y0, y1, top) = part(y, sh, oh);
    let below = as_pixels(out.data_mut()).get_mut(top * ow..(top + y1 - y0) * ow);
    let below = below.unwrap_or_default();
    if opacity < 1.0 {
        let paint = PixmapPaint {
            opacity,
            ..PixmapPaint::default()
        };
        in_strips(below.as_flattened_mut(), ow as u32, |row, mut strip| {
            let y = y.saturating_sub_unsigned(top as u32 + row);
            strip.draw_pixmap(x, y, src.as_ref(), &paint, Transform::identity(), None);
        });
        return;
    }
    let above = src.data().as_chunks::<4>().0;
    below
        .par_chunks_mut(ow)
        .with_min_len(STRIP)
        .zip(above.par_chunks(sw).skip(y0))
        .for_each(|(below, above)| {
            let below = below.get_mut(left..left + x1 - x0);
            if let (Some(below), Some(above)) = (below, above.get(x0..x1)) {
                row_over(below, above);
            }
        });
}

/// Premultiplied `above` over `below`, each channel to the nearest value.
fn row_over(below: &mut [[u8; 4]], above: &[[u8; 4]]) {
    const FEW: usize = 8;
    for (below, above) in below.chunks_mut(FEW).zip(above.chunks(FEW)) {
        if above.iter().all(|p| p[3] == 255) {
            below.copy_from_slice(above);
        } else if above.iter().any(|p| *p != [0; 4]) {
            for (b, a) in below.iter_mut().zip(above) {
                let through = 255 - a[3] as u32;
                for (b, a) in b.iter_mut().zip(a) {
                    // `v / 255`, rounded.
                    let v = *b as u32 * through + 128;
                    *b = (*a as u32 + ((v + (v >> 8)) >> 8)).min(255) as u8;
                }
            }
        }
    }
}

/// The rectangle (x0, y0, x1, y1 pixels, inside `pm`) filled with `paint`, a
/// plain colour drawn over what is there. What a channel becomes depends only
/// on what it was: tiny-skia fills one pixel of each value, and the rest is
/// looked up (`a_large_fill_is_that_of_tiny_skia`).
pub(crate) fn fill_over(pm: &mut Pixmap, (x0, y0, x1, y1): (u32, u32, u32, u32), paint: &Paint) {
    let (Some(mut filled), Some(all)) = (
        Pixmap::new(256, 1),
        tiny_skia::Rect::from_xywh(0.0, 0.0, 256.0, 1.0),
    ) else {
        return;
    };
    for (v, p) in as_pixels(filled.data_mut()).iter_mut().enumerate() {
        *p = [v as u8; 4];
    }
    filled.fill_rect(all, paint, Transform::identity(), None);
    let Ok(filled) = <&[[u8; 4]; 256]>::try_from(filled.data().as_chunks::<4>().0) else {
        return;
    };
    let was = |v: u8| filled.get(v as usize).copied().unwrap_or_default();
    let w = pm.width() as usize;
    as_pixels(pm.data_mut())
        .par_chunks_mut(w)
        .with_min_len(STRIP)
        .skip(y0 as usize)
        .take(y1.saturating_sub(y0) as usize)
        .for_each(|row| {
            for p in row.get_mut(x0 as usize..x1 as usize).unwrap_or_default() {
                let [r, g, b, a] = *p;
                *p = [was(r)[0], was(g)[1], was(b)[2], was(a)[3]];
            }
        });
}

/// `small` made `more` columns and rows larger by repeating its column and
/// row `at`: the picture of something alike all along its middle.
pub(crate) fn stretched(small: &Pixmap, at: (u32, u32), more: (u32, u32)) -> Option<Pixmap> {
    let (sw, more_x, more_y) = (small.width() as usize, more.0 as usize, more.1 as usize);
    let (cx, cy) = ((at.0 as usize).min(sw - 1), at.1 as usize);
    let mut out = Pixmap::new(small.width() + more.0, small.height() + more.1)?;
    let w = out.width() as usize;
    let src = small.data().as_chunks::<4>().0;
    as_pixels(out.data_mut())
        .par_chunks_mut(w)
        .enumerate()
        .for_each(|(y, out)| {
            let y = y.min(y.saturating_sub(more_y).max(cy));
            let row = src.get(y * sw..(y + 1) * sw).unwrap_or_default();
            if let (Some((left, right)), Some(&middle)) = (row.split_at_checked(cx), row.get(cx)) {
                let (start, rest) = out.split_at_mut(cx);
                let (between, end) = rest.split_at_mut(more_x);
                start.copy_from_slice(left);
                between.fill(middle);
                end.copy_from_slice(right);
            }
        });
    Some(out)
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
/// Each pass reads one buffer and writes rows of the other (in parallel)
/// from running sums over contiguous memory, so it is cheap however tall the
/// buffer; the sums are those of a pass along a line, so the result is the same.
pub(crate) fn box_blur<const C: usize>(buf: &mut [[u8; C]], w: usize, h: usize, r: usize) {
    if r == 0 || w == 0 || h == 0 || buf.len() != w * h {
        return;
    }
    let r = r.min(MAX_RADIUS);
    let window = (2 * r + 1) as u32;
    if window <= MULTIPLIED {
        let factor = mean_factor(window);
        blur_passes(buf, w, h, r, |sum| ((sum * factor) >> 24) as u8);
    } else {
        blur_passes(buf, w, h, r, |sum| (sum / window) as u8);
    }
}

/// Up to this many values, their mean is their sum times [`mean_factor`]:
/// dividing was much of a blur's time (`a_mean_is_the_division`).
const MULTIPLIED: u32 = 255;

fn mean_factor(window: u32) -> u32 {
    (1 << 24) / window + 1
}

/// `mean` makes a pixel's channel from the sum of its window.
fn blur_passes<const C: usize>(
    buf: &mut [[u8; C]],
    w: usize,
    h: usize,
    r: usize,
    mean: impl Fn(u32) -> u8 + Sync,
) {
    let mut other = vec![[0; C]; buf.len()];
    for _ in 0..3 {
        blur_rows(buf, &mut other, w, r, &mean);
        blur_columns(&other, buf, w, h, r, &mean);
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
fn blur_rows<const C: usize>(
    src: &[[u8; C]],
    out: &mut [[u8; C]],
    w: usize,
    r: usize,
    mean: &(impl Fn(u32) -> u8 + Sync),
) {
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
            let mut step = |o: &mut [u8; C], add: &[u8; C], sub: &[u8; C]| {
                *o = sum.map(mean);
                for ((s, a), b) in sum.iter_mut().zip(add).zip(sub) {
                    *s = *s + *a as u32 - *b as u32;
                }
            };
            // Where the window lies wholly in the line, both ends slide along
            // it: that loop alone is twice as fast as one that clamps them.
            let (first, last) = (at(0), at(w - 1));
            let (head, body) = (r.min(w), w.saturating_sub(2 * r + 1));
            let (start, rest) = out.split_at_mut(head);
            let (middle, end) = rest.split_at_mut(body);
            for (i, o) in start.iter_mut().enumerate() {
                step(o, &at((i + r + 1).min(w - 1)), &first);
            }
            let ahead = line.get(2 * r + 1..).unwrap_or_default();
            for ((o, add), sub) in middle.iter_mut().zip(ahead).zip(line) {
                step(o, add, sub);
            }
            for (i, o) in (head + body..).zip(end) {
                step(o, &last, &at(i.saturating_sub(r)));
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
    mean: &(impl Fn(u32) -> u8 + Sync),
) {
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
                    *o = s.map(mean);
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
    if w == 0 || x0.saturating_add(w) > stride_w {
        return;
    }
    let block = block.max(2);
    let stride = stride_w as usize;
    let pixels = as_pixels(data);
    let end = pixels.len().min((y0 as usize + h as usize) * stride);
    let rows = pixels.get_mut(y0 as usize * stride..end);
    // A band is one row of cells.
    let bands = rows
        .unwrap_or_default()
        .par_chunks_mut(stride.saturating_mul(block as usize));
    bands.for_each(|band| {
        let bh = (band.len() / stride) as u32;
        for bx in (0..w).step_by(block as usize) {
            let cell = (x0 + bx, 0, block.min(w - bx), bh);
            let (mut sum, mut n) = ([0u64; 4], 0u64);
            for row in region_rows(stride_w, cell) {
                for p in band.get(row).unwrap_or_default() {
                    for (s, v) in sum.iter_mut().zip(p) {
                        *s += *v as u64;
                    }
                    n += 1;
                }
            }
            if n > 0 {
                let avg = sum.map(|s| (s / n) as u8);
                for row in region_rows(stride_w, cell) {
                    if let Some(row) = band.get_mut(row) {
                        row.fill(avg);
                    }
                }
            }
        }
    });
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

    /// Each cell is the mean of its pixels, cut off at the region's edges,
    /// and nothing around the region changes.
    #[test]
    fn a_pixelated_cell_is_the_mean_of_its_pixels() {
        let (w, h) = (50u32, 41u32);
        let src: Vec<u8> = (0..w * h * 4).map(|i| (i * i / 7 + i) as u8).collect();
        // To the image's bottom edge, with a rest in both directions.
        let (x0, y0, rw, rh, block) = (7, 5, 38, 36, 8);
        let mut out = src.clone();
        pixelate_rgba(&mut out, w, (x0, y0, rw, rh), block);
        let index = |x: u32, y: u32, c: u32| ((y * w + x) * 4 + c) as usize;
        for (y, x, c) in (0..h).flat_map(|y| (0..w * 4).map(move |i| (y, i / 4, i % 4))) {
            let inside = (x0..x0 + rw).contains(&x) && (y0..y0 + rh).contains(&y);
            let want = if inside {
                let cell = |v: u32, from: u32, side: u32| {
                    let start = from + (v - from) / block * block;
                    start..(start + block).min(from + side)
                };
                let all: Vec<u32> = cell(y, y0, rh)
                    .flat_map(|y| cell(x, x0, rw).map(move |x| (x, y)))
                    .map(|(x, y)| src[index(x, y, c)] as u32)
                    .collect();
                (all.iter().sum::<u32>() / all.len() as u32) as u8
            } else {
                src[index(x, y, c)]
            };
            assert_eq!(out[index(x, y, c)], want, "{x} {y} {c}");
        }
    }

    /// Every mix of a channel above, its alpha and the channel below.
    #[test]
    fn drawn_over_as_tiny_skia_draws_it() {
        let mut above = Pixmap::new(256, 256 * 8).unwrap();
        let mut below = above.clone();
        let pixels = as_pixels(above.data_mut()).iter_mut();
        for (i, (a, b)) in pixels.zip(as_pixels(below.data_mut())).enumerate() {
            let (x, y) = (i % 256, i / 256);
            // Transparent in the last column and row, as a layer is.
            let alpha = if y == 256 * 8 - 1 { 0 } else { 255 - x as u32 };
            let share = |n: usize| (alpha * n as u32 / 15) as u8;
            let k = y / 256 * 2;
            *a = [share(k), share(k + 1), 0, alpha as u8];
            *b = [y as u8, y as u8 / 2, y as u8, y as u8];
        }
        for (x, y) in [(0, 0), (-7, 5), (90, -300), (300, 0), (i32::MIN, i32::MAX)] {
            for opacity in [1.0, 0.37] {
                let (mut ours, mut theirs) = (below.clone(), below.clone());
                draw_over(&mut ours, x, y, &above, opacity);
                let paint = PixmapPaint {
                    opacity,
                    ..PixmapPaint::default()
                };
                if x > i32::MIN {
                    theirs.draw_pixmap(x, y, above.as_ref(), &paint, Transform::identity(), None);
                }
                assert!(ours == theirs, "{x} {y} {opacity}");
            }
        }
    }

    #[test]
    fn a_large_fill_is_that_of_tiny_skia() {
        let mut pm = Pixmap::new(300, 200).unwrap();
        for (i, p) in as_pixels(pm.data_mut()).iter_mut().enumerate() {
            let a = (i / 300 + 55) as u8;
            *p = [(i % 256) as u8, i as u8 / 2, 3, a].map(|v| v.min(a));
        }
        for color in [[0, 0, 0, 120], [200, 30, 9, 77], [1, 2, 3, 255], [0; 4]] {
            let mut paint = Paint::default();
            paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
            paint.anti_alias = false;
            let (mut ours, mut theirs) = (pm.clone(), pm.clone());
            fill_over(&mut ours, (10, 20, 290, 199), &paint);
            let area = tiny_skia::Rect::from_ltrb(10.0, 20.0, 290.0, 199.0).unwrap();
            theirs.fill_rect(area, &paint, Transform::identity(), None);
            assert!(ours == theirs, "{color:?}");
        }
    }

    #[test]
    fn a_mean_is_the_division() {
        for window in (1..=MULTIPLIED).step_by(2) {
            let factor = mean_factor(window);
            for sum in 0..=255 * window {
                assert_eq!((sum * factor) >> 24, sum / window);
            }
        }
    }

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
