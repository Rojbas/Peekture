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
//! and [`layout`] puts the rest into reading order. The models come with the
//! program; without them [`OcrEngine::load`] downloads them (see [`models`]).

mod address;
pub mod det;
pub mod layout;
pub mod models;
pub mod rec;
pub mod redact;

use image::{RgbImage, RgbaImage};
use peekture_geom::Rect;
use rten::Model;
use std::ops::ControlFlow;

pub use layout::reading_order;
pub use models::{ModelDirs, ensure_models};
pub use redact::{
    HIDING_STRENGTH, MatchKind, RedactOptions, Redaction, cover, find_matches, find_redactions,
};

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
    #[error("cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, OcrError>;

/// What a run is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The models, in bytes.
    Downloading {
        done: u64,
        total: u64,
    },
    Loading,
    /// Finding the lines of text in the image.
    Finding,
    /// Reading the `line`th of them, from 1.
    Reading {
        line: usize,
        lines: usize,
    },
}

/// Told each step of a run as it begins, and again while a download goes on.
/// Its `Break` ends the run with [`OcrError::Cancelled`].
pub type Watch<'a> = dyn FnMut(Step) -> ControlFlow<()> + 'a;

fn tell(watch: &mut Watch, step: Step) -> Result<()> {
    match watch(step) {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(()) => Err(OcrError::Cancelled),
    }
}

/// A [`Watch`] for those who only want the result.
fn unwatched(_: Step) -> ControlFlow<()> {
    ControlFlow::Continue(())
}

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
    /// Load the models, downloading them first if none of `dirs` has them.
    pub fn load(dirs: &ModelDirs) -> Result<Self> {
        Self::load_watched(dirs, &mut unwatched)
    }

    pub fn load_watched(dirs: &ModelDirs, watch: &mut Watch) -> Result<Self> {
        let dir = dirs.locate(watch)?;
        tell(watch, Step::Loading)?;
        let load = |f: &models::ModelFile| {
            Model::load_file(dir.join(f.dest)).map_err(|e| OcrError::Model {
                file: f.dest.into(),
                msg: e.to_string(),
            })
        };
        let detection = load(&models::DETECTION)?;
        let recognition = load(&models::RECOGNITION)?;
        let alphabet = models::load_alphabet(&dir.join(models::RECOGNITION_CONFIG.dest))?;
        Ok(Self {
            detection,
            recognition,
            alphabet,
        })
    }

    /// Recognize the text in `img` that is surely text, in reading order.
    pub fn recognize(&self, img: &RgbaImage) -> Result<Vec<TextLine>> {
        self.recognize_watched(img, Lines::Certain, &mut unwatched)
    }

    /// Recognize the text in `img`, in reading order. `watch` is asked before
    /// each line whether to go on; finding the lines cannot be interrupted.
    pub fn recognize_watched(
        &self,
        img: &RgbaImage,
        which: Lines,
        watch: &mut Watch,
    ) -> Result<Vec<TextLine>> {
        Ok(pick(self.read(img, watch)?, which))
    }

    /// The lines in `img` as they are detected, each with its confidence.
    fn read(&self, img: &RgbaImage, watch: &mut Watch) -> Result<Vec<(TextLine, f32)>> {
        tell(watch, Step::Finding)?;
        let rgb = on_white(img);
        let mut lines = Vec::new();
        let boxes = det::detect(&self.detection, &rgb)?;
        for (i, b) in boxes.iter().enumerate() {
            let step = Step::Reading {
                line: i + 1,
                lines: boxes.len(),
            };
            tell(watch, step)?;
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
