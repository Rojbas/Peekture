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
    let rows = ink_rows(&crop);
    let (top, bottom) = rows.unwrap_or((0, y1 - y0 - 1));
    // Without the line's own rows, the columns would count a neighbouring
    // line's ink: the words keep their padded width then.
    let ink = rows.map(|(t, b)| ink_columns(&crop, t, b));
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
    let words = words_from_chars(&decoded, line_rect, step_w, ink.as_deref());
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
    let bg = background(crop)?;
    let inked: Vec<bool> = (0..h)
        .map(|y| (0..w).any(|x| differs(crop.get_pixel(x, y), bg)))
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

/// What `crop` shows where it has no text: per colour channel, the median
/// of its top and bottom rows.
fn background(crop: &RgbImage) -> Option<[u8; 3]> {
    let (w, h) = crop.dimensions();
    let edge = |c: usize| {
        let mut v: Vec<u8> = (0..w)
            .flat_map(|x| [(x, 0), (x, h.saturating_sub(1))])
            .filter_map(|(x, y)| crop.get_pixel_checked(x, y)?.0.get(c).copied())
            .collect();
        v.sort_unstable();
        v.get(v.len() / 2).copied()
    };
    Some([edge(0)?, edge(1)?, edge(2)?])
}

/// A pixel is ink when a colour channel differs clearly from the background.
fn differs(p: &image::Rgb<u8>, bg: [u8; 3]) -> bool {
    p.0.iter().zip(bg).any(|(&c, b)| c.abs_diff(b) > 40)
}

/// For each column of `crop`, how many of the rows `top..=bottom` (the
/// line's, from [`ink_rows`]) hold ink.
pub fn ink_columns(crop: &RgbImage, top: u32, bottom: u32) -> Vec<u32> {
    let Some(bg) = background(crop) else {
        return Vec::new();
    };
    let rows = top..=bottom.min(crop.height().saturating_sub(1));
    (0..crop.width())
        .map(|x| {
            rows.clone()
                .filter(|&y| crop.get_pixel_checked(x, y).is_some_and(|p| differs(p, bg)))
                .count() as u32
        })
        .collect()
}

/// A word of a line: its text, the steps of its first and last character,
/// and the step of the space before it.
struct Span {
    text: String,
    first: usize,
    last: usize,
    space_before: Option<usize>,
}

/// Split decoded characters into words with rectangles inside `line`.
///
/// A character spans a few steps and its step can fall anywhere in it, so a
/// word is first padded two steps before its first character and three past
/// its last: one step left up to 1.8 px of the first letter and 5.5 px of the
/// last uncovered, more than Smart Redact's 2 px margin
/// (`a_word_box_covers_its_letters`, tests/recognize.rs). That padding
/// reached a space's width into the words beside it
/// (`a_word_box_stays_clear_of_its_neighbours`), so with the line's ink
/// columns (`ink`, from [`ink_columns`]) each side is then trimmed to the ink
/// ([`trim`]). The padding stays the outer bound, and nothing between a
/// word's first and last step (its core) is ever cut.
pub fn words_from_chars(
    chars: &[DecodedChar],
    line: Rect,
    step_w: f32,
    ink: Option<&[u32]>,
) -> Vec<Word> {
    let mut spans: Vec<Span> = Vec::new();
    let mut space = None;
    let mut cur: Option<Span> = None;
    for c in chars {
        if c.ch.is_whitespace() {
            spans.extend(cur.take());
            space = Some(c.step);
        } else if let Some(s) = &mut cur {
            s.text.push(c.ch);
            s.last = c.step;
        } else {
            cur = Some(Span {
                text: c.ch.to_string(),
                first: c.step,
                last: c.step,
                space_before: space.take(),
            });
        }
    }
    spans.extend(cur);
    let w = line.width().max(0.0);
    let col = |steps: f32| (steps * step_w).clamp(0.0, w);
    let padded: Vec<(f32, f32)> = spans
        .iter()
        .map(|s| (col(s.first as f32 - 2.0), col(s.last as f32 + 3.0)))
        .collect();
    let cores: Vec<(f32, f32)> = spans
        .iter()
        .map(|s| (col(s.first as f32), col(s.last as f32 + 1.0)))
        .collect();
    let spaces: Vec<Option<f32>> = spans
        .iter()
        .map(|s| s.space_before.map(|st| col(st as f32 + 0.5)))
        .collect();
    let edges = match ink {
        Some(ink) => trim(ink, &padded, &cores, &spaces, line.height()),
        None => padded,
    };
    spans
        .into_iter()
        .zip(edges)
        .map(|(s, (x0, x1))| Word {
            text: s.text,
            rect: Rect::from_xywh(
                line.min.x + x0,
                line.min.y,
                (x1 - x0).max(1.0),
                line.height(),
            ),
        })
        .collect()
}

/// The words' sides (columns of the line, start inclusive, end exclusive),
/// trimmed to their ink. `ink[c]` is how many of the line's rows hold ink in
/// column `c`; `padded`, `cores` and `spaces` are per word, `spaces` the
/// column of the space step before it.
///
/// Between two words the side is the widest blank run between their cores,
/// the one nearest the space step on a tie: gaps are compared with each
/// other, not with a fixed size, which left a tabular "1" or a monospace "."
/// past the core visible (gaps there are as wide as a space elsewhere). The
/// line's outer sides follow the ink outward from the core across
/// gaps up to half the line's height, else stop at the core's own ink.
/// Wherever that cannot be told for sure, the side keeps its padding.
fn trim(
    ink: &[u32],
    padded: &[(f32, f32)],
    cores: &[(f32, f32)],
    spaces: &[Option<f32>],
    height: f32,
) -> Vec<(f32, f32)> {
    let inked = |c: usize| ink.get(c).is_some_and(|&n| n > 0);
    let mut out = padded.to_vec();
    // Between neighbours.
    for k in 1..cores.len() {
        let (Some(&(_, left_end)), Some(&(right_start, _))) = (cores.get(k - 1), cores.get(k))
        else {
            continue;
        };
        let (lo, hi) = (left_end.ceil() as usize, right_start.floor() as usize);
        let space = spaces
            .get(k)
            .copied()
            .flatten()
            .unwrap_or((lo + hi) as f32 / 2.0);
        let near = |a: usize, b: usize| ((a + b) as f32 / 2.0 - space).abs();
        // Cores touching (tiny text), or no blank column between them (an
        // underline, italics): no place to cut that is sure to lie between
        // the letters, so both keep their padding. A cut at the faintest
        // column, or at the cores, went through a letter
        // (`words_with_no_gap_between_them_keep_their_padding`).
        let Some((end, start)) = widest_blank(ink, lo, hi, near) else {
            continue;
        };
        if let (Some(o), Some(&(_, pad))) = (out.get_mut(k - 1), padded.get(k - 1)) {
            o.1 = (end as f32).clamp(left_end, pad.max(left_end));
        }
        if let (Some(o), Some(&(pad, _))) = (out.get_mut(k), padded.get(k)) {
            o.0 = (start as f32).clamp(pad.min(right_start), right_start);
        }
    }
    // The line's outer sides.
    let gap = (height * 0.5).max(1.0) as usize;
    if let (Some(&(a, _)), Some(&(c0, c1)), Some(o)) =
        (padded.first(), cores.first(), out.first_mut())
    {
        let from = c0.floor() as usize;
        let outward = (a.floor() as usize..from).rev();
        let core_ink = (from..c1.ceil() as usize).find(|&c| inked(c));
        o.0 = match follow(outward, gap, inked).or(core_ink) {
            Some(c) => c as f32,
            None => a,
        };
    }
    if let (Some(&(_, b)), Some(&(c0, c1)), Some(o)) = (padded.last(), cores.last(), out.last_mut())
    {
        let from = c1.ceil() as usize;
        let outward = from..b.ceil() as usize;
        let core_ink = (c0.floor() as usize..from).rev().find(|&c| inked(c));
        o.1 = match follow(outward, gap, inked).or(core_ink) {
            Some(c) => (c + 1) as f32,
            None => b,
        };
    }
    // A word with no ink in its core (too faint to count) keeps its padding:
    // trimmed, the rest of its letters stayed readable. Judged on the core,
    // not the padding, which reaches a dark neighbour's ink
    // (`a_word_without_ink_keeps_its_padding`).
    for ((o, &pad), &(c0, c1)) in out.iter_mut().zip(padded).zip(cores) {
        if !(c0.floor() as usize..c1.ceil() as usize).any(inked) {
            *o = pad;
        }
    }
    out
}

/// The widest run of blank columns in `lo..hi` (start, end exclusive),
/// ties to the smallest `near`.
fn widest_blank(
    ink: &[u32],
    lo: usize,
    hi: usize,
    near: impl Fn(usize, usize) -> f32,
) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;
    let mut c = lo;
    while c < hi {
        if ink.get(c).is_some_and(|&n| n > 0) {
            c += 1;
            continue;
        }
        let r0 = c;
        while c < hi && ink.get(c).is_none_or(|&n| n == 0) {
            c += 1;
        }
        let better = best.is_none_or(|(b0, b1)| {
            let (len, blen) = (c - r0, b1 - b0);
            len > blen || (len == blen && near(r0, c) < near(b0, b1))
        });
        if better {
            best = Some((r0, c));
        }
    }
    best
}

/// The last inked column reached going through `cols` from the core, across
/// blank gaps of up to `gap` columns.
fn follow(
    cols: impl Iterator<Item = usize>,
    gap: usize,
    inked: impl Fn(usize) -> bool,
) -> Option<usize> {
    let (mut last, mut blank) = (None, 0);
    for c in cols {
        if inked(c) {
            (last, blank) = (Some(c), 0);
        } else {
            blank += 1;
            if blank > gap {
                break;
            }
        }
    }
    last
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
        let words = words_from_chars(&chars, Rect::from_xywh(100.0, 10.0, 80.0, 20.0), 10.0, None);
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

    /// Ink columns: 3 inked rows in each of `runs` (start, end exclusive).
    fn columns(width: usize, runs: &[(usize, usize)]) -> Vec<u32> {
        (0..width)
            .map(|c| {
                if runs.iter().any(|&(a, b)| (a..b).contains(&c)) {
                    3
                } else {
                    0
                }
            })
            .collect()
    }

    /// Two words a space apart: each side ends at its ink, the space split
    /// between them, and the outer sides end at the line's ink.
    #[test]
    fn a_word_side_ends_at_its_ink() {
        // "ab" at 5..13 (a letter gap at 8), a space 13..17, "cd" at 17..26.
        let ink = columns(40, &[(5, 8), (9, 13), (17, 20), (21, 26)]);
        let padded = [(1.0, 16.0), (14.0, 30.0)];
        let cores = [(6.0, 10.0), (18.0, 22.0)];
        let sides = trim(&ink, &padded, &cores, &[None, Some(15.0)], 12.0);
        assert_eq!(sides, [(5.0, 13.0), (17.0, 26.0)]);
        // The last step on the first letter: the letter gap after the core
        // is narrower than the space, and "b" stays with its word.
        let sides = trim(
            &ink,
            &padded,
            &[(6.0, 8.0), (18.0, 22.0)],
            &[None, Some(15.0)],
            12.0,
        );
        assert_eq!(sides, [(5.0, 13.0), (17.0, 26.0)]);
    }

    /// Gaps are compared with each other between the cores: a gap inside a
    /// word as wide as a space (tabular "1 1", monospace ".") stays covered.
    #[test]
    fn a_gap_inside_a_word_as_wide_as_a_space_is_kept() {
        // "1_1" at 5..14 with a 5-column gap, a space 14..19, then "1".
        let ink = columns(40, &[(5, 7), (12, 14), (19, 21)]);
        let padded = [(1.0, 17.0), (16.0, 26.0)];
        let cores = [(5.0, 13.0), (19.0, 21.0)];
        let sides = trim(&ink, &padded, &cores, &[None, Some(16.0)], 12.0);
        assert_eq!(sides, [(5.0, 14.0), (19.0, 21.0)]);
        // The last letter's ink past the core's end, across its own gap: the
        // outer side follows it (up to half the line height of blank).
        let ink = columns(40, &[(5, 9), (13, 15)]);
        let sides = trim(&ink, &[(1.0, 20.0)], &[(5.0, 9.0)], &[None], 12.0);
        assert_eq!(sides, [(5.0, 15.0)]);
    }

    /// Between underlined words the cut takes a blank column if there is
    /// one; with none, or with the cores touching, both keep their padding.
    #[test]
    fn words_with_no_gap_between_them_keep_their_padding() {
        let mut ink = vec![1; 40];
        for (c, n) in ink.iter_mut().enumerate() {
            if (5..13).contains(&c) || (17..26).contains(&c) {
                *n = 4;
            }
        }
        if let Some(n) = ink.get_mut(14) {
            *n = 0;
        }
        let padded = [(1.0, 16.0), (14.0, 30.0)];
        let cores = [(6.0, 10.0), (18.0, 22.0)];
        // Column 14 is blank: the widest blank run, one column.
        let sides = trim(&ink, &padded, &cores, &[None, Some(15.0)], 12.0);
        assert_eq!((sides[0].1, sides[1].0), (14.0, 15.0));
        // Underlined all through: no sure place to cut, both keep their
        // padding (a cut at the faintest column went through a letter).
        if let Some(n) = ink.get_mut(14) {
            *n = 1;
        }
        let sides = trim(&ink, &padded, &cores, &[None, Some(15.5)], 12.0);
        assert_eq!((sides[0].1, sides[1].0), (16.0, 14.0));
        // Cores touching (tiny text): the padding too.
        let ink = columns(40, &[(5, 13), (17, 26)]);
        let cores = [(6.0, 15.0), (15.0, 22.0)];
        let sides = trim(&ink, &padded, &cores, &[None, Some(15.0)], 12.0);
        assert_eq!((sides[0].1, sides[1].0), (16.0, 14.0));
    }

    /// A word whose ink is too faint to count keeps its padded box on both
    /// sides: trimmed to its core, the rest of its letters stayed readable.
    #[test]
    fn a_word_without_ink_keeps_its_padding() {
        let ink = columns(40, &[(17, 26)]);
        let padded = [(1.0, 16.0), (14.0, 30.0)];
        let cores = [(6.0, 10.0), (18.0, 22.0)];
        let sides = trim(&ink, &padded, &cores, &[None, Some(15.0)], 12.0);
        assert_eq!(sides[0], (1.0, 16.0));
        // Its padding reaching the dark neighbour's ink does not count as
        // its own: it still keeps the padding.
        let padded = [(1.0, 19.0), (14.0, 30.0)];
        let sides = trim(&ink, &padded, &cores, &[None, Some(15.0)], 12.0);
        assert_eq!(sides[0], (1.0, 19.0));
        // No ink at all on the line's outer side either: the padding.
        let sides = trim(&[0; 40], &[(1.0, 16.0)], &[(6.0, 10.0)], &[None], 12.0);
        assert_eq!(sides, [(1.0, 16.0)]);
    }

    /// A core that starts in the space (the step fell before the letter)
    /// keeps its start: never cut, at worst a little wide.
    #[test]
    fn a_core_is_never_cut() {
        let ink = columns(40, &[(5, 13), (17, 26)]);
        let padded = [(1.0, 16.0), (11.0, 30.0)];
        let cores = [(6.0, 10.0), (15.0, 22.0)];
        let sides = trim(&ink, &padded, &cores, &[None, Some(14.0)], 12.0);
        assert_eq!(sides, [(5.0, 13.0), (15.0, 26.0)]);
    }

    /// The columns count the line's ink rows, light text on dark included.
    #[test]
    fn ink_columns_count_the_lines_rows() {
        let c = crop([20; 3], &[([230; 3], 15, 25)]);
        let cols = ink_columns(&c, 15, 24);
        assert_eq!((cols[9], cols[10], cols[49], cols[50]), (0, 10, 10, 0));
        // Rows outside the line do not count.
        let c = crop(WHITE, &[(BLACK, 1, 4), (BLACK, 15, 25)]);
        assert_eq!(ink_columns(&c, 15, 24)[20], 10);
        // An empty crop has no ink and does not panic.
        assert!(
            ink_columns(&RgbImage::new(10, 0), 0, 0)
                .iter()
                .all(|&n| n == 0)
        );
    }
}
