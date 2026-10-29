//! Text detection with the PP-OCRv6 DB (differentiable binarization) model.
//!
//! The model outputs a per-pixel "text" probability map. Regions above
//! [`THRESH`] become boxes; boxes with a low mean probability are dropped and
//! the rest are grown back ("unclip"), because DB learns slightly shrunken
//! text regions. Settings are the ones in the official `inference.yml`.

use crate::{OcrError, Result};
use image::RgbImage;
use rten::Model;
use rten_tensor::prelude::*;
use rten_tensor::{NdTensor, Tensor};
use snapcraft_geom::Rect;

/// Probability above which a pixel counts as text.
const THRESH: f32 = 0.2;
/// Minimum mean probability of a box.
const BOX_THRESH: f32 = 0.45;
/// How far boxes are grown back.
const UNCLIP_RATIO: f32 = 1.4;
/// Boxes thinner than this (map pixels) are noise.
const MIN_SIDE: f32 = 3.0;
/// ImageNet normalization, in the model's BGR channel order.
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

/// A detected text region in image pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextBox {
    pub rect: Rect,
    pub score: f32,
}

/// Model input size for an image: native resolution (small UI text must not
/// be shrunk), short side at least 64, long side at most 4000, both rounded
/// to a multiple of 32 as the network requires.
pub fn input_size(w: u32, h: u32) -> (u32, u32) {
    let (short, long) = (w.min(h).max(1) as f32, w.max(h).max(1) as f32);
    let mut ratio = 1.0f32;
    if short * ratio < 64.0 {
        ratio = 64.0 / short;
    }
    if long * ratio > 4000.0 {
        ratio = 4000.0 / long;
    }
    let round = |v: f32| (((v / 32.0).round() as u32) * 32).max(32);
    (round(w as f32 * ratio), round(h as f32 * ratio))
}

pub fn detect(model: &Model, img: &RgbImage) -> Result<Vec<TextBox>> {
    let (w, h) = img.dimensions();
    if w < 4 || h < 4 {
        return Ok(Vec::new());
    }
    let (dw, dh) = input_size(w, h);
    let resized = image::imageops::resize(img, dw, dh, image::imageops::FilterType::Triangle);
    let err = |e: &dyn std::fmt::Display| OcrError::Recognize(format!("text detection: {e}"));
    // Planar BGR, normalised per channel.
    let plane = |ch: fn(&image::Rgb<u8>) -> u8, mean: f32, std: f32| {
        resized
            .pixels()
            .map(move |px| (ch(px) as f32 / 255.0 - mean) / std)
    };
    let ([m0, m1, m2], [s0, s1, s2]) = (MEAN, STD);
    let data: Vec<f32> = plane(|p| p.0[2], m0, s0)
        .chain(plane(|p| p.0[1], m1, s1))
        .chain(plane(|p| p.0[0], m2, s2))
        .collect();
    let input = NdTensor::<f32, 4>::try_from_data([1, 3, dh as usize, dw as usize], data)
        .map_err(|e| err(&e))?;
    let out = model
        .run_one(input.view().into(), None)
        .map_err(|e| err(&e))?;
    let out: Tensor<f32> = out.try_into().map_err(|e| err(&e))?;
    let shape = out.shape();
    let (mh, mw) = match shape {
        [.., mh, mw] if *mh > 0 && *mw > 0 => (*mh, *mw),
        _ => return Err(err(&format!("unexpected output shape {shape:?}"))),
    };
    let prob = out.to_vec();
    let Some(prob) = prob.get(..mw * mh) else {
        return Err(err(&"output smaller than its shape"));
    };
    let (sx, sy) = (w as f32 / mw as f32, h as f32 / mh as f32);
    // Map boxes back to image pixels, clamped to the image.
    let bounds = Rect::from_xywh(0.0, 0.0, w as f32, h as f32);
    Ok(boxes_from_map(prob, mw, mh)
        .into_iter()
        .map(|(r, score)| TextBox {
            rect: r.scale(sx, sy).intersect(&bounds),
            score,
        })
        .filter(|b| b.rect.width() >= 2.0 && b.rect.height() >= 2.0)
        .collect())
}

/// Boxes (in map coordinates) of the connected text regions in a
/// probability map, with their scores. Pure function: unit-tested.
pub fn boxes_from_map(prob: &[f32], mw: usize, mh: usize) -> Vec<(Rect, f32)> {
    let mut seen = vec![false; mw * mh];
    // Marks cell `i` as part of a region if it is new and above the threshold.
    let mut claim = |i: usize| match (seen.get_mut(i), prob.get(i)) {
        (Some(s), Some(&p)) if !*s && p > THRESH => {
            *s = true;
            true
        }
        _ => false,
    };
    let mut stack = Vec::new();
    let mut out = Vec::new();
    for start in 0..mw * mh {
        if !claim(start) {
            continue;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        stack.push(start);
        // Flood fill one region (8-connected).
        while let Some(i) = stack.pop() {
            let (x, y) = (i % mw, i / mw);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
            for ny in y.saturating_sub(1)..=(y + 1).min(mh - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(mw - 1) {
                    let j = ny * mw + nx;
                    if claim(j) {
                        stack.push(j);
                    }
                }
            }
        }
        let (bw, bh) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
        if bw.min(bh) < MIN_SIDE {
            continue;
        }
        let mut sum = 0.0;
        for y in y0..=y1 {
            let row = prob.get(y * mw + x0..=y * mw + x1).unwrap_or_default();
            sum += row.iter().sum::<f32>();
        }
        let score = sum / (bw * bh);
        if score < BOX_THRESH {
            continue;
        }
        // Unclip by the DB offset distance: area * ratio / perimeter.
        let d = bw * bh * UNCLIP_RATIO / (2.0 * (bw + bh));
        let r = Rect::from_xywh(x0 as f32 - d, y0 as f32 - d, bw + 2.0 * d, bh + 2.0 * d);
        if r.width().min(r.height()) < MIN_SIDE + 2.0 {
            continue;
        }
        out.push((r, score));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_size_keeps_native_resolution() {
        assert_eq!(input_size(1920, 1080), (1920, 1088));
        assert_eq!(input_size(520, 142), (512, 128));
        // Tiny images are scaled up so the short side reaches 64.
        let (w, h) = input_size(100, 20);
        assert!(h >= 64 && w % 32 == 0 && h % 32 == 0);
        // Huge ones are capped at 4000 on the long side.
        let (w, _) = input_size(10000, 500);
        assert!(w <= 4000);
    }

    #[test]
    fn regions_become_unclipped_boxes() {
        let (mw, mh) = (40, 20);
        let mut prob = vec![0.0f32; mw * mh];
        // A 20x6 text region and a 1-pixel speck.
        for y in 5..11 {
            for x in 5..25 {
                prob[y * mw + x] = 0.9;
            }
        }
        prob[18 * mw + 35] = 0.9;
        let boxes = boxes_from_map(&prob, mw, mh);
        assert_eq!(boxes.len(), 1, "speck is dropped");
        let (r, score) = boxes[0];
        assert!(score > 0.8);
        assert!(
            r.min.x < 5.0 && r.max.x > 25.0 && r.min.y < 5.0 && r.max.y > 11.0,
            "grown back: {r:?}"
        );
    }

    #[test]
    fn weak_regions_are_dropped() {
        let (mw, mh) = (20, 10);
        let prob = vec![0.3f32; mw * mh]; // above THRESH, below BOX_THRESH
        assert!(boxes_from_map(&prob, mw, mh).is_empty());
    }
}
