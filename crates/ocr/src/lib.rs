//! Text recognition for Grab Text and Smart Redact.
//!
//! Runs the official PaddleOCR PP-OCRv6 *small* models (Apache-2.0) on the
//! pure-Rust `rten` runtime: no C/C++ or Python, same behaviour on every
//! platform. The recognizer's alphabet (~18,700 characters) covers accented
//! Latin letters (ä ö ü ß é ñ ø …) as well as Greek, Cyrillic, Chinese and
//! Japanese.
//!
//! Pipeline: [`det`] finds text regions at native resolution, [`rec`] reads
//! each one, lines with low confidence (icons mistaken for text) are dropped
//! (Smart Redact looks through them too, [`Lines::All`]),
//! and [`layout`] puts the rest into reading order. The models are not
//! shipped with Peekture; [`OcrEngine::load`] downloads and verifies them on
//! first use (see [`models`]).

mod address;
pub mod det;
pub mod layout;
pub mod models;
pub mod rec;
pub mod redact;

use image::{RgbImage, RgbaImage};
use peekture_geom::Rect;
use rten::Model;
use std::path::Path;

pub use layout::reading_order;
pub use models::{ensure_models, models_present};
pub use redact::{HIDING_STRENGTH, MatchKind, RedactOptions, find_redactions};

/// Lines whose mean character confidence is below this are no text to show.
/// Measured on screenshots: real text scores ≥ 0.96, icons misread as text ≤ 0.71.
pub const MIN_LINE_CONFIDENCE: f32 = 0.8;

#[derive(Debug, thiserror::Error)]
pub enum OcrError {
    #[error("could not download {file}: {msg}")]
    Download { file: String, msg: String },
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not load OCR model {file}: {msg}")]
    Model { file: String, msg: String },
    #[error("text recognition failed: {0}")]
    Recognize(String),
}

pub type Result<T> = std::result::Result<T, OcrError>;

/// A recognized word, in pixel coordinates of the image passed to
/// [`OcrEngine::recognize`].
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub rect: Rect,
}

/// A line of recognized text, in reading order.
#[derive(Clone, Debug, PartialEq)]
pub struct TextLine {
    pub text: String,
    pub rect: Rect,
    pub words: Vec<Word>,
}

/// Which lines to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lines {
    /// Those that are surely text, to show.
    Certain,
    /// After them those too uncertain for that, for Smart Redact: faint or
    /// blurred text may still be read by a person. An icon read as text
    /// hardly looks like a phone number, and a box too many can be undone.
    All,
}

/// Lines joined with newlines (what Grab Text shows).
pub fn lines_to_text(lines: &[TextLine]) -> String {
    lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A loaded OCR engine. Loading takes a moment; keep one around.
pub struct OcrEngine {
    detection: Model,
    recognition: Model,
    alphabet: Vec<String>,
}

impl OcrEngine {
    /// Load the models from `models_dir`, downloading them first if needed.
    pub fn load(models_dir: &Path) -> Result<Self> {
        Self::load_with_progress(models_dir, &mut |_| {})
    }

    pub fn load_with_progress(models_dir: &Path, progress: &mut dyn FnMut(&str)) -> Result<Self> {
        ensure_models(models_dir, progress)?;
        progress("Loading OCR models…");
        // A file that fails to load would fail forever; remove it so the next
        // attempt downloads it again.
        let discard_on_error = |file: &str, e: String| {
            let _ = std::fs::remove_file(models_dir.join(file));
            OcrError::Model {
                file: file.into(),
                msg: e,
            }
        };
        let load = |f: &models::ModelFile| {
            Model::load_file(models_dir.join(f.dest))
                .map_err(|e| discard_on_error(f.dest, e.to_string()))
        };
        let detection = load(&models::DETECTION)?;
        let recognition = load(&models::RECOGNITION)?;
        let alphabet = models::load_alphabet(&models_dir.join(models::RECOGNITION_CONFIG.dest))
            .map_err(|e| discard_on_error(models::RECOGNITION_CONFIG.dest, e.to_string()))?;
        Ok(Self {
            detection,
            recognition,
            alphabet,
        })
    }

    /// Recognize the text in `img` that is surely text, in reading order.
    pub fn recognize(&self, img: &RgbaImage) -> Result<Vec<TextLine>> {
        self.recognize_lines(img, Lines::Certain)
    }

    /// Recognize the text in `img`, in reading order.
    pub fn recognize_lines(&self, img: &RgbaImage, which: Lines) -> Result<Vec<TextLine>> {
        Ok(pick(self.read(img)?, which))
    }

    /// The lines in `img` as they are detected, each with its confidence.
    fn read(&self, img: &RgbaImage) -> Result<Vec<(TextLine, f32)>> {
        let rgb = on_white(img);
        let mut lines = Vec::new();
        for b in det::detect(&self.detection, &rgb)? {
            let r = rec::recognize(&self.recognition, &self.alphabet, &rgb, b.rect)?;
            if r.text.is_empty() {
                continue;
            }
            let line = TextLine {
                text: r.text,
                rect: b.rect,
                words: r.words,
            };
            lines.push((line, r.score));
        }
        Ok(lines)
    }
}

/// The certain lines and the uncertain ones, each in reading order by
/// themselves: an icon read as "0" beside a card number would otherwise be on
/// its line, and the card no longer be found.
fn by_confidence(read: Vec<(TextLine, f32)>) -> (Vec<TextLine>, Vec<TextLine>) {
    let (sure, uncertain): (Vec<_>, Vec<_>) = read
        .into_iter()
        .partition(|(_, score)| *score >= MIN_LINE_CONFIDENCE);
    let ordered = |l: Vec<(TextLine, f32)>| reading_order(l.into_iter().map(|(l, _)| l).collect());
    (ordered(sure), ordered(uncertain))
}

/// The certain lines, as they would be alone, and then the others if asked for.
fn pick(read: Vec<(TextLine, f32)>, which: Lines) -> Vec<TextLine> {
    let (mut lines, uncertain) = by_confidence(read);
    if which == Lines::All {
        lines.extend(uncertain);
    }
    lines
}

/// Flatten transparency onto white (the models expect opaque pixels; a
/// transparent canvas would otherwise read as black).
fn on_white(img: &RgbaImage) -> RgbImage {
    RgbImage::from_fn(img.width(), img.height(), |x, y| {
        let [r, g, b, a] = img.get_pixel(x, y).0;
        let a = a as u32;
        let mix = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
        image::Rgb([mix(r), mix(g), mix(b)])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_lines() {
        let l = |t: &str| TextLine {
            text: t.into(),
            rect: Rect::from_xywh(0.0, 0.0, 1.0, 1.0),
            words: vec![],
        };
        assert_eq!(lines_to_text(&[l("a b"), l("c")]), "a b\nc");
    }

    /// The uncertain lines change nothing about the certain ones.
    #[test]
    fn uncertain_lines_are_kept_apart() {
        let l = |t: &str, x: f32, score: f32| {
            let line = TextLine {
                text: t.into(),
                rect: Rect::from_xywh(x, 0.0, 50.0, 16.0),
                words: vec![],
            };
            (line, score)
        };
        let read = vec![
            l("1111", 60.0, 0.97),
            l("0", 0.0, 0.7),
            l("4111", 10.0, 0.8),
        ];
        let text = |which| lines_to_text(&pick(read.clone(), which));
        assert_eq!(text(Lines::All), "4111 1111\n0");
        assert_eq!(text(Lines::Certain), "4111 1111");
    }

    #[test]
    fn transparency_becomes_white() {
        let mut img = RgbaImage::new(2, 1);
        img.put_pixel(1, 0, image::Rgba([0, 0, 0, 255]));
        let rgb = on_white(&img);
        assert_eq!(rgb.get_pixel(0, 0).0, [255, 255, 255]);
        assert_eq!(rgb.get_pixel(1, 0).0, [0, 0, 0]);
    }
}
