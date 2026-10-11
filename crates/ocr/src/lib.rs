//! Text recognition for Grab Text and Smart Redact.
//!
//! Wraps the pure-Rust [`ocrs`] engine (running on the `rten` runtime). The
//! two models are not shipped with SnapCraft: [`OcrEngine::load`] downloads
//! them on first use into a directory chosen by the caller.
//!
//! The text detection model works on a fixed-size input and scales larger
//! images down, which loses the small text typical of screenshots. Large
//! images are therefore detected tile by tile at 1:1 scale.

pub mod redact;

use image::RgbaImage;
use ocrs::{ImageSource, OcrEngineParams, TextItem};
use rten::Model;
use rten_imageproc::{BoundingRect, RotatedRect};
use snapcraft_geom::Rect;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use redact::{MatchKind, RedactOptions, find_redactions};

/// Model files published by the ocrs project.
pub const MODELS: [(&str, &str); 2] = [
    (
        "text-detection.rten",
        "https://ocrs-models.s3-accelerate.amazonaws.com/text-detection.rten",
    ),
    (
        "text-recognition.rten",
        "https://ocrs-models.s3-accelerate.amazonaws.com/text-recognition.rten",
    ),
];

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

/// Whether both model files are already present.
pub fn models_present(models_dir: &Path) -> bool {
    MODELS.iter().all(|(f, _)| models_dir.join(f).is_file())
}

/// Download any missing model file into `models_dir`. `progress` receives
/// human-readable status messages.
pub fn ensure_models(models_dir: &Path, progress: &mut dyn FnMut(&str)) -> Result<()> {
    std::fs::create_dir_all(models_dir)?;
    let mut agent: Option<ureq::Agent> = None;
    for (file, url) in MODELS {
        let dest = models_dir.join(file);
        if dest.is_file() {
            continue;
        }
        progress(&format!("Downloading OCR model {file}…"));
        log::info!("downloading {url}");
        let agent = agent.get_or_insert_with(http_agent);
        download(agent, url, &dest).map_err(|msg| OcrError::Download {
            file: file.into(),
            msg,
        })?;
    }
    Ok(())
}

fn http_agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    // Use the OS certificate store so corporate TLS proxies work too.
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into()
}

fn download(agent: &ureq::Agent, url: &str, dest: &Path) -> std::result::Result<(), String> {
    let res = agent.get(url).call().map_err(|e| e.to_string())?;
    let mut reader = res.into_body().into_reader();
    // Write to a temporary file and rename, so an interrupted download is
    // never mistaken for a model.
    let part = dest.with_extension("part");
    let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0usize;
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        total += n;
    }
    out.flush().map_err(|e| e.to_string())?;
    drop(out);
    if total < 1024 {
        let _ = std::fs::remove_file(&part);
        return Err(format!("unexpectedly small response ({total} bytes)"));
    }
    std::fs::rename(&part, dest).map_err(|e| e.to_string())
}

/// A loaded OCR engine. Loading takes a moment; keep one around.
pub struct OcrEngine {
    engine: ocrs::OcrEngine,
    /// Detection model input size (width, height); larger images are tiled.
    tile: (u32, u32),
}

impl OcrEngine {
    /// Load the models from `models_dir`, downloading them first if needed.
    pub fn load(models_dir: &Path) -> Result<Self> {
        Self::load_with_progress(models_dir, &mut |_| {})
    }

    pub fn load_with_progress(models_dir: &Path, progress: &mut dyn FnMut(&str)) -> Result<Self> {
        ensure_models(models_dir, progress)?;
        progress("Loading OCR models…");
        let load = |file: &str| -> Result<Model> {
            let path: PathBuf = models_dir.join(file);
            Model::load_file(&path).map_err(|e| {
                // A corrupt file would fail forever; remove it so the next
                // attempt downloads it again.
                let _ = std::fs::remove_file(&path);
                OcrError::Model {
                    file: file.into(),
                    msg: e.to_string(),
                }
            })
        };
        let detection = load(MODELS[0].0)?;
        let recognition = load(MODELS[1].0)?;
        let tile = detection_input_size(&detection).unwrap_or((600, 600));
        let engine = ocrs::OcrEngine::new(OcrEngineParams {
            detection_model: Some(detection),
            recognition_model: Some(recognition),
            ..Default::default()
        })
        .map_err(|e| OcrError::Model {
            file: "engine".into(),
            msg: e.to_string(),
        })?;
        Ok(Self { engine, tile })
    }

    /// Recognize the text in `img`, in reading order.
    pub fn recognize(&self, img: &RgbaImage) -> Result<Vec<TextLine>> {
        let err = |e: &dyn std::fmt::Display| OcrError::Recognize(e.to_string());
        if img.width() < 4 || img.height() < 4 {
            return Ok(Vec::new());
        }
        let src = ImageSource::from_bytes(img.as_raw(), img.dimensions()).map_err(|e| err(&e))?;
        let input = self.engine.prepare_input(src).map_err(|e| err(&e))?;

        let (tw, th) = self.tile;
        let words = if img.width() <= tw && img.height() <= th {
            self.engine.detect_words(&input).map_err(|e| err(&e))?
        } else {
            let mut all = Vec::new();
            for t in tiles(img.width(), img.height(), tw, th) {
                let sub = image::imageops::crop_imm(img, t.x, t.y, t.w, t.h).to_image();
                let src =
                    ImageSource::from_bytes(sub.as_raw(), sub.dimensions()).map_err(|e| err(&e))?;
                let tile_input = self.engine.prepare_input(src).map_err(|e| err(&e))?;
                for w in self.engine.detect_words(&tile_input).map_err(|e| err(&e))? {
                    if !t.keeps(&to_rect_f(&w.bounding_rect())) {
                        continue;
                    }
                    let c = w.center().translate(t.y as f32, t.x as f32);
                    all.push(RotatedRect::new(c, w.up_axis(), w.width(), w.height()));
                }
            }
            dedupe_words(all)
        };
        let line_rects = self.engine.find_text_lines(&input, &words);
        let lines = self
            .engine
            .recognize_text(&input, &line_rects)
            .map_err(|e| err(&e))?;
        let lines: Vec<TextLine> = lines
            .into_iter()
            .flatten()
            .filter_map(|l| convert_line(&l))
            .collect();
        Ok(reading_order(lines))
    }
}

/// Sort lines top-to-bottom, and left-to-right within a visual row (lines
/// whose vertical extents overlap by more than half belong to one row).
pub fn reading_order(mut lines: Vec<TextLine>) -> Vec<TextLine> {
    lines.sort_by(|a, b| a.rect.min.y.total_cmp(&b.rect.min.y));
    let mut rows: Vec<Vec<TextLine>> = Vec::new();
    for l in lines {
        let same_row = |row: &[TextLine]| {
            row.first().is_some_and(|first| {
                let r = first.rect;
                let overlap = r.max.y.min(l.rect.max.y) - r.min.y.max(l.rect.min.y);
                overlap > 0.5 * r.height().min(l.rect.height())
            })
        };
        match rows.last_mut() {
            Some(row) if same_row(row) => row.push(l),
            _ => rows.push(vec![l]),
        }
    }
    rows.into_iter()
        .flat_map(|mut row| {
            row.sort_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x));
            row
        })
        .collect()
}

fn detection_input_size(model: &Model) -> Option<(u32, u32)> {
    let id = *model.input_ids().first()?;
    let shape = model.node_info(id)?.shape()?;
    match shape.as_slice() {
        [.., rten::Dimension::Fixed(h), rten::Dimension::Fixed(w)] => Some((*w as u32, *h as u32)),
        _ => None,
    }
}

fn to_rect(r: &rten_imageproc::Rect<i32>) -> Rect {
    Rect::from_xywh(
        r.left() as f32,
        r.top() as f32,
        r.width() as f32,
        r.height() as f32,
    )
}

fn to_rect_f(r: &rten_imageproc::Rect<f32>) -> Rect {
    Rect::from_xywh(r.left(), r.top(), r.width(), r.height())
}

fn convert_line(line: &ocrs::TextLine) -> Option<TextLine> {
    let words: Vec<Word> = line
        .words()
        .map(|w| Word {
            text: w.to_string(),
            rect: to_rect(&w.bounding_rect()),
        })
        .collect();
    let text = line.to_string().trim().to_string();
    if words.is_empty() || text.is_empty() {
        return None;
    }
    Some(TextLine {
        text,
        rect: to_rect(&line.bounding_rect()),
        words,
    })
}

/// One detection tile and the part of it whose words it is responsible for.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tile {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    /// Tile edges that are interior (another tile overlaps beyond them).
    interior: [bool; 4], // left, top, right, bottom
}

/// How close (px) to an interior tile edge a word may get before it is
/// considered cut off (the neighbouring tile sees it whole).
const EDGE: f32 = 3.0;

impl Tile {
    /// Keep a word (tile-local rect) unless it touches an interior edge.
    fn keeps(&self, r: &Rect) -> bool {
        let [l, t, rt, b] = self.interior;
        !((l && r.min.x <= EDGE)
            || (t && r.min.y <= EDGE)
            || (rt && r.max.x >= self.w as f32 - EDGE)
            || (b && r.max.y >= self.h as f32 - EDGE))
    }
}

/// Overlapping tiles of at most `tw`×`th` covering a `w`×`h` image. The
/// overlap is a quarter of the tile, so any word up to that size is seen
/// whole by at least one tile.
fn tiles(w: u32, h: u32, tw: u32, th: u32) -> Vec<Tile> {
    fn starts(len: u32, tile: u32) -> Vec<u32> {
        if len <= tile {
            return vec![0];
        }
        let step = (tile - tile / 4).max(1);
        let mut v: Vec<u32> = (0..)
            .map(|i| i * step)
            .take_while(|s| s + tile < len)
            .collect();
        v.push(len - tile);
        v
    }
    let xs = starts(w, tw);
    let ys = starts(h, th);
    let mut out = Vec::new();
    for &y in &ys {
        for &x in &xs {
            let (cw, ch) = (tw.min(w), th.min(h));
            out.push(Tile {
                x,
                y,
                w: cw,
                h: ch,
                interior: [x > 0, y > 0, x + cw < w, y + ch < h],
            });
        }
    }
    out
}

/// Drop words detected twice in overlapping tiles (keep the larger box).
fn dedupe_words(mut words: Vec<RotatedRect>) -> Vec<RotatedRect> {
    words.sort_by(|a, b| b.area().total_cmp(&a.area()));
    let mut kept: Vec<(RotatedRect, Rect)> = Vec::new();
    for w in words {
        let wr = to_rect_f(&w.bounding_rect());
        if !kept.iter().any(|(_, kr)| overlap_ratio(&wr, kr) > 0.5) {
            kept.push((w, wr));
        }
    }
    kept.into_iter().map(|(w, _)| w).collect()
}

/// Intersection area over the smaller rect's area.
fn overlap_ratio(a: &Rect, b: &Rect) -> f32 {
    let i = a.intersect(b);
    if i.is_empty() {
        return 0.0;
    }
    let ia = i.width() * i.height();
    let small = (a.width() * a.height())
        .min(b.width() * b.height())
        .max(1e-3);
    ia / small
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_image_is_one_tile() {
        let t = tiles(300, 200, 600, 800);
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].w, t[0].h), (300, 200));
        assert_eq!(t[0].interior, [false; 4]);
    }

    #[test]
    fn tiles_cover_image_with_overlap() {
        let (w, h) = (1920, 1080);
        let t = tiles(w, h, 600, 800);
        // Every pixel column/row is covered, and tiles stay inside the image.
        for tile in &t {
            assert!(tile.x + tile.w <= w && tile.y + tile.h <= h);
        }
        for x in (0..w).step_by(7) {
            assert!(t.iter().any(|tl| x >= tl.x && x < tl.x + tl.w));
        }
        for y in (0..h).step_by(7) {
            assert!(t.iter().any(|tl| y >= tl.y && y < tl.y + tl.h));
        }
        // The last tile is flush with the right/bottom edge.
        assert!(t.iter().any(|tl| tl.x + tl.w == w && tl.y + tl.h == h));
    }

    #[test]
    fn words_cut_by_interior_edges_are_dropped() {
        let t = Tile {
            x: 0,
            y: 0,
            w: 600,
            h: 800,
            interior: [false, false, true, true],
        };
        assert!(t.keeps(&Rect::from_xywh(0.0, 0.0, 50.0, 12.0)));
        assert!(!t.keeps(&Rect::from_xywh(560.0, 10.0, 40.0, 12.0)));
        assert!(!t.keeps(&Rect::from_xywh(10.0, 790.0, 40.0, 10.0)));
    }

    #[test]
    fn overlap_ratio_basics() {
        let a = Rect::from_xywh(0.0, 0.0, 10.0, 10.0);
        assert_eq!(overlap_ratio(&a, &a), 1.0);
        assert_eq!(
            overlap_ratio(&a, &Rect::from_xywh(20.0, 0.0, 5.0, 5.0)),
            0.0
        );
        assert!((overlap_ratio(&a, &Rect::from_xywh(5.0, 0.0, 10.0, 10.0)) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn joins_lines() {
        let l = |t: &str| TextLine {
            text: t.into(),
            rect: Rect::from_xywh(0.0, 0.0, 1.0, 1.0),
            words: vec![],
        };
        assert_eq!(lines_to_text(&[l("a b"), l("c")]), "a b\nc");
    }
}
