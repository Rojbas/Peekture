//! Text recognition for Grab Text and Smart Redact.
//!
//! Runs the official PaddleOCR PP-OCRv6 *small* models (Apache-2.0) on the
//! pure-Rust `rten` runtime: no C/C++ or Python, same behaviour on every
//! platform. The recognizer's alphabet (~18,700 characters) covers accented
//! Latin letters (ä ö ü ß é ñ ø …) as well as Greek, Cyrillic, Chinese and
//! Japanese.
//!
//! Pipeline: [`det`] finds text regions at native resolution, [`rec`] reads
//! each one, lines with low confidence (icons mistaken for text) are dropped,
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

/// Lines whose mean character confidence is below this are dropped. Measured
/// on screenshots: real text scores ≥ 0.96, icons misread as text ≤ 0.71.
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

    /// Recognize the text in `img`, in reading order.
    pub fn recognize(&self, img: &RgbaImage) -> Result<Vec<TextLine>> {
        let rgb = on_white(img);
        let mut lines = Vec::new();
        for b in det::detect(&self.detection, &rgb)? {
            let r = rec::recognize(&self.recognition, &self.alphabet, &rgb, b.rect)?;
            if r.text.is_empty() || r.score < MIN_LINE_CONFIDENCE {
                continue;
            }
            lines.push(TextLine {
                text: r.text,
                rect: b.rect,
                words: r.words,
            });
        }
        Ok(reading_order(lines))
    }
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

    #[test]
    fn transparency_becomes_white() {
        let mut img = RgbaImage::new(2, 1);
        img.put_pixel(1, 0, image::Rgba([0, 0, 0, 255]));
        let rgb = on_white(&img);
        assert_eq!(rgb.get_pixel(0, 0).0, [255, 255, 255]);
        assert_eq!(rgb.get_pixel(1, 0).0, [0, 0, 0]);
    }
}
