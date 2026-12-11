//! Text-line recognition with the PP-OCRv6 CTC recognizer.
//!
//! A detected box is cropped, scaled to height 48 (aspect kept) and read in
//! one pass. The output is one probability distribution per horizontal step;
//! greedy CTC decoding (argmax, collapse repeats, drop blanks) yields the
//! text, and each character's step gives its approximate x position, from
//! which word rectangles are derived.

use crate::{OcrError, Result, Word};
use image::RgbImage;
use peekture_geom::Rect;
use rten::Model;
use rten_tensor::prelude::*;
use rten_tensor::{NdTensor, Tensor};

const HEIGHT: u32 = 48;

pub struct LineText {
    pub text: String,
    /// Mean probability of the decoded characters (0..=1).
    pub score: f32,
    pub words: Vec<Word>,
}

pub fn recognize(
    model: &Model,
    alphabet: &[String],
    img: &RgbImage,
    rect: Rect,
) -> Result<LineText> {
    let (x0, y0) = (
        rect.min.x.max(0.0).floor() as u32,
        rect.min.y.max(0.0).floor() as u32,
    );
    let x1 = (rect.max.x.ceil() as u32).min(img.width());
    let y1 = (rect.max.y.ceil() as u32).min(img.height());
    if x1 <= x0 + 1 || y1 <= y0 + 1 {
        return Ok(LineText {
            text: String::new(),
            score: 0.0,
            words: Vec::new(),
        });
    }
    let crop = image::imageops::crop_imm(img, x0, y0, x1 - x0, y1 - y0).to_image();
    let width =
        ((crop.width() as f32 * HEIGHT as f32 / crop.height() as f32).ceil() as u32).max(16);
    let resized =
        image::imageops::resize(&crop, width, HEIGHT, image::imageops::FilterType::Triangle);
    let err = |e: &dyn std::fmt::Display| OcrError::Recognize(format!("text recognition: {e}"));
    // Planar BGR, scaled to [-1, 1].
    let plane = |ch: fn(&image::Rgb<u8>) -> u8| {
        resized
            .pixels()
            .map(move |px| (ch(px) as f32 / 255.0 - 0.5) / 0.5)
    };
    let data: Vec<f32> = plane(|p| p.0[2])
        .chain(plane(|p| p.0[1]))
        .chain(plane(|p| p.0[0]))
        .collect();
    let input = NdTensor::<f32, 4>::try_from_data([1, 3, HEIGHT as usize, width as usize], data)
        .map_err(|e| err(&e))?;
    let out = model
        .run_one(input.view().into(), None)
        .map_err(|e| err(&e))?;
    let out: Tensor<f32> = out.try_into().map_err(|e| err(&e))?;
    let (steps, classes) = match out.shape() {
        [_, s, c] if *s > 0 && *c > 0 => (*s, *c),
        s => return Err(err(&format!("unexpected output shape {s:?}"))),
    };
    let probs = out.to_vec();
    let Some(probs) = probs.get(..steps * classes) else {
        return Err(err(&"output smaller than its shape"));
    };
    let decoded = ctc_greedy(probs, classes, alphabet);
    let step_w = (x1 - x0) as f32 / steps as f32;
    // Words take their height from the rows holding the line's ink, not from
    // the detected box: the detector grows a line by about its own height
    // above and below (good for reading it), and boxes that tall covered
    // the lines around a redacted word (`a_word_box_covers_its_letters`).
    let (top, bottom) = ink_rows(&crop).unwrap_or((0, y1 - y0 - 1));
    let line_rect = Rect::from_xywh(
        x0 as f32,
        (y0 + top) as f32,
        (x1 - x0) as f32,
        (bottom + 1 - top) as f32,
    );
    let score = if decoded.is_empty() {
        0.0
    } else {
        decoded.iter().map(|d| d.prob).sum::<f32>() / decoded.len() as f32
    };
    let text: String = decoded.iter().map(|d| d.ch).collect();
    let words = words_from_chars(&decoded, line_rect, step_w);
    Ok(LineText {
        text: text.trim().to_owned(),
        score,
        words,
    })
}

/// One decoded character and the output step it came from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecodedChar {
    pub ch: char,
    pub step: usize,
    pub prob: f32,
}

/// Greedy CTC decoding of `probs` (`steps × classes`, row-major).
pub fn ctc_greedy(probs: &[f32], classes: usize, alphabet: &[String]) -> Vec<DecodedChar> {
    let mut out = Vec::new();
    let mut prev = 0usize;
    for (step, row) in probs.chunks_exact(classes).enumerate() {
        let (idx, p) =
            row.iter().enumerate().fold(
                (0usize, f32::MIN),
                |best, (i, &v)| if v > best.1 { (i, v) } else { best },
            );
        if idx != 0 && idx != prev {
            // Class i maps to alphabet[i - 1]; the class after the alphabet is a space.
            let s = alphabet.get(idx - 1).map_or(" ", String::as_str);
            for ch in s.chars() {
                out.push(DecodedChar { ch, step, prob: p });
            }
        }
        prev = idx;
    }
    out
}

/// The first and last row of the text line in `crop` (a detected box, the
/// line in its middle and margins around it). A row holds ink when a pixel
/// differs clearly in any colour channel from the background, taken per
/// channel as the median of the top and bottom rows: light text on dark,
/// grey on white and blue on black count. From the ink row nearest the
/// middle, rows are taken up and down across gaps of up to an eighth of the
/// box height (an i's dot, an accent, a thin letter part); a wider gap ends
/// the line, and what lies beyond is the line above or below.
///
/// `None`, and the caller keeps the whole box, when the rows found do not
/// reach the middle: the line's own ink was too faint to see, and what was
/// found is a sliver of a neighbouring line. A box placed on that sliver
/// left the faint text itself readable
/// (`ink_rows_leave_faint_text_to_the_whole_box`).
pub fn ink_rows(crop: &RgbImage) -> Option<(u32, u32)> {
    let (w, h) = crop.dimensions();
    let edge = |c: usize| {
        let mut v: Vec<u8> = (0..w)
            .flat_map(|x| [(x, 0), (x, h.saturating_sub(1))])
            .filter_map(|(x, y)| crop.get_pixel(x, y).0.get(c).copied())
            .collect();
        v.sort_unstable();
        v.get(v.len() / 2).copied()
    };
    let bg = [edge(0)?, edge(1)?, edge(2)?];
    let differs = |p: &image::Rgb<u8>| p.0.iter().zip(bg).any(|(&c, b)| c.abs_diff(b) > 40);
    let inked: Vec<bool> = (0..h)
        .map(|y| (0..w).any(|x| differs(crop.get_pixel(x, y))))
        .collect();
    let mid = h / 2;
    let start = (0..h)
        .filter(|&y| inked.get(y as usize) == Some(&true))
        .min_by_key(|&y| y.abs_diff(mid))?;
    let max_gap = (h / 8).max(1);
    let grow = |rows: &mut dyn Iterator<Item = u32>| {
        let (mut last, mut gap) = (start, 0);
        for y in rows {
            if inked.get(y as usize) == Some(&true) {
                (last, gap) = (y, 0);
            } else {
                gap += 1;
                if gap > max_gap {
                    break;
                }
            }
        }
        last
    };
    let top = grow(&mut (0..start).rev());
    let bottom = grow(&mut (start + 1..h));
    (top <= mid && mid <= bottom).then_some((top, bottom))
}

/// Split decoded characters into words with rectangles inside `line`.
pub fn words_from_chars(chars: &[DecodedChar], line: Rect, step_w: f32) -> Vec<Word> {
    let mut words = Vec::new();
    let mut cur: Vec<DecodedChar> = Vec::new();
    let flush = |cur: &mut Vec<DecodedChar>, words: &mut Vec<Word>| {
        if let (Some(first), Some(last)) = (cur.first(), cur.last()) {
            // A character spans a few steps and its step can fall anywhere in
            // it, so pad two steps before the first and past the last. One
            // step left up to 1.8 px of the first letter and 5.5 px of the last
            // uncovered, more than Smart Redact's 2 px margin
            // (`a_word_box_covers_its_letters`, tests/recognize.rs, ignored:
            // it needs the models).
            let x0 = (line.min.x + (first.step as f32 - 2.0) * step_w).max(line.min.x);
            let x1 = (line.min.x + (last.step as f32 + 3.0) * step_w).min(line.max.x);
            words.push(Word {
                text: cur.iter().map(|c| c.ch).collect(),
                rect: Rect::from_xywh(x0, line.min.y, (x1 - x0).max(1.0), line.height()),
            });
        }
        cur.clear();
    };
    for c in chars {
        if c.ch.is_whitespace() {
            flush(&mut cur, &mut words);
        } else {
            cur.push(*c);
        }
    }
    flush(&mut cur, &mut words);
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alphabet() -> Vec<String> {
        ["a", "b", "ä"].iter().map(|s| s.to_string()).collect()
    }

    /// One-hot rows: class per step.
    fn rows(classes: &[usize], n: usize) -> Vec<f32> {
        classes
            .iter()
            .flat_map(|&c| (0..n).map(move |i| if i == c { 0.9 } else { 0.01 }))
            .collect()
    }

    #[test]
    fn greedy_ctc_collapses_repeats_and_blanks() {
        // classes: 0 blank, 1 a, 2 b, 3 ä, 4 space
        let p = rows(&[1, 1, 0, 1, 2, 4, 3, 3, 0], 5);
        let text: String = ctc_greedy(&p, 5, &alphabet())
            .iter()
            .map(|d| d.ch)
            .collect();
        assert_eq!(text, "aab ä");
    }

    /// A 60 × 40 crop of `bg`, with each `(colour, first row, end row)`
    /// band painted across the middle columns.
    fn crop(bg: [u8; 3], bands: &[([u8; 3], u32, u32)]) -> RgbImage {
        RgbImage::from_fn(60, 40, |x, y| {
            let band = bands.iter().find(|(_, a, b)| (*a..*b).contains(&y));
            match band {
                Some((c, _, _)) if (10..50).contains(&x) => image::Rgb(*c),
                _ => image::Rgb(bg),
            }
        })
    }

    const WHITE: [u8; 3] = [255; 3];
    const BLACK: [u8; 3] = [0; 3];

    #[test]
    fn ink_rows_find_the_line_in_the_middle() {
        // The line (rows 15..25), an i's dot two rows above it, and the
        // descenders of the line above reaching into the top rows.
        let c = crop(WHITE, &[(BLACK, 1, 4), (BLACK, 12, 13), (BLACK, 15, 25)]);
        assert_eq!(ink_rows(&c), Some((12, 24)));
        // Light text on dark, grey on white, blue on black.
        let c = crop([20; 3], &[([230; 3], 15, 25)]);
        assert_eq!(ink_rows(&c), Some((15, 24)));
        let c = crop(WHITE, &[([200; 3], 15, 25)]);
        assert_eq!(ink_rows(&c), Some((15, 24)));
        let c = crop(BLACK, &[([0, 0, 255], 15, 25)]);
        assert_eq!(ink_rows(&c), Some((15, 24)));
        // Nothing to read.
        assert_eq!(ink_rows(&crop(WHITE, &[(WHITE, 15, 25)])), None);
    }

    /// Text too faint to count as ink, with a neighbouring line's edge in
    /// the box: the rows found are that edge, away from the middle, and
    /// a box placed there left the faint text readable. The caller keeps the
    /// whole box instead.
    #[test]
    fn ink_rows_leave_faint_text_to_the_whole_box() {
        let c = crop(WHITE, &[(BLACK, 0, 3), ([235; 3], 15, 25)]);
        assert_eq!(ink_rows(&c), None);
    }

    #[test]
    fn words_get_rects_in_order() {
        let p = rows(&[1, 2, 0, 4, 0, 3, 3, 0], 5);
        let chars = ctc_greedy(&p, 5, &alphabet());
        let words = words_from_chars(&chars, Rect::from_xywh(100.0, 10.0, 80.0, 20.0), 10.0);
        assert_eq!(
            words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(),
            ["ab", "ä"]
        );
        assert!(words[0].rect.max.x <= words[1].rect.max.x);
        assert!(
            words
                .iter()
                .all(|w| w.rect.min.x >= 100.0 && w.rect.max.x <= 180.0)
        );
        assert_eq!(words[0].rect.min.y, 10.0);
    }
}
