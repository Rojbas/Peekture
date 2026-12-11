//! End-to-end OCR on rendered text, with the real models (~31 MB). They run
//! whenever the models are in `<target>/tmp/ocr-models` and pass with a note
//! otherwise, so CI checks that Smart Redact boxes cover their text on any
//! machine that has fetched them once:
//! `cargo test-all --target-dir <dir> -- --ignored fetch_ocr_models`

use image::{Rgba, RgbaImage};
use peekture_doc::{Color, Document, ObjectKind, Rect, Style};
use peekture_ocr::{OcrEngine, RedactOptions, find_redactions, lines_to_text, models_present};

fn models_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("ocr-models")
}

/// The engine, or `None` (with a note) when the models were never fetched.
#[allow(clippy::expect_used)] // test helper: models on disk must load
fn engine() -> Option<OcrEngine> {
    if !models_present(&models_dir()) {
        eprintln!(
            "OCR models missing in {}: model tests skipped",
            models_dir().display()
        );
        return None;
    }
    Some(OcrEngine::load(&models_dir()).expect("load models"))
}

/// Downloads the models the tests above use (once per target dir).
#[test]
#[ignore = "downloads OCR models"]
fn fetch_ocr_models() {
    OcrEngine::load(&models_dir()).expect("load models");
}

/// Two lines at an ordinary line spacing: a word's box stays on its line.
#[test]
fn a_word_box_stays_on_its_line() {
    let Some(engine) = engine() else { return };
    let img = render(
        400,
        110,
        &[
            (30.0, 20.0, "Hunter2 alpha"),
            (30.0, 46.0, "jane@example.com beta"),
        ],
    );
    let lines = engine.recognize(&img).expect("recognize");
    let words = |l: usize| lines.get(l).map(|l| l.words.clone()).unwrap_or_default();
    let (first, second) = (words(0), words(1));
    assert!(!first.is_empty() && !second.is_empty(), "{lines:?}");
    let first_bottom = first.iter().map(|w| w.rect.max.y).fold(f32::MIN, f32::max);
    let second_top = second.iter().map(|w| w.rect.min.y).fold(f32::MAX, f32::min);
    // Smart Redact adds 2 px to each box: they still leave the other alone.
    assert!(
        first_bottom + 2.0 <= second_top - 2.0 + 1.0,
        "line 1 ends at {first_bottom}, line 2 starts at {second_top}"
    );
}

fn render(w: u32, h: u32, texts: &[(f32, f32, &str)]) -> RgbaImage {
    let mut doc = Document::new(RgbaImage::from_pixel(w, h, Rgba([255, 255, 255, 255])));
    let style = Style {
        text_color: Color::BLACK,
        stroke: Color::TRANSPARENT,
        font_size: 20.0,
        shadow: false,
        width: 0.0,
        ..Style::default()
    };
    for (x, y, t) in texts {
        doc.add(
            ObjectKind::Text {
                rect: Rect::from_xywh(*x, *y, 700.0, 36.0),
                text: t.to_string(),
            },
            style.clone(),
        );
    }
    peekture_render::flatten(&doc)
}

/// Columns holding ink (any pixel darker than mid-grey), first and last.
fn ink_columns(img: &RgbaImage) -> Option<(u32, u32)> {
    let inked = |x: u32| (0..img.height()).any(|y| img.get_pixel(x, y).0[0] < 128);
    let first = (0..img.width()).find(|&x| inked(x))?;
    let last = (0..img.width()).rev().find(|&x| inked(x))?;
    Some((first, last))
}

/// A word's box covers its first and last letter: it started a pixel or two
/// right of the first letter's left edge, which Smart Redact left visible.
#[test]
fn a_word_box_covers_its_letters() {
    let Some(engine) = engine() else { return };
    let mut worst = (0.0f32, 0.0f32);
    for size in [12.0, 16.0, 20.0, 28.0] {
        for x in [30.0, 33.0, 37.0] {
            for word in ["Hunter2", "dlbWM", "jane@example.com"] {
                let mut doc =
                    Document::new(RgbaImage::from_pixel(400, 80, Rgba([255, 255, 255, 255])));
                let style = Style {
                    text_color: Color::BLACK,
                    stroke: Color::TRANSPARENT,
                    font_size: size,
                    shadow: false,
                    width: 0.0,
                    ..Style::default()
                };
                let rect = Rect::from_xywh(x, 20.0, 360.0, size * 2.0);
                doc.add(
                    ObjectKind::Text {
                        rect,
                        text: word.to_string(),
                    },
                    style,
                );
                let img = peekture_render::flatten(&doc);
                let (first, last) = ink_columns(&img).expect("ink");
                let lines = engine.recognize(&img).expect("recognize");
                let words: Vec<_> = lines.iter().flat_map(|l| &l.words).collect();
                let [w] = words.as_slice() else {
                    panic!("{size} {x} {word}: words {words:?}");
                };
                let left = w.rect.min.x - first as f32;
                let right = (last + 1) as f32 - w.rect.max.x;
                let inked = |y: u32| (0..img.width()).any(|x| img.get_pixel(x, y).0[0] < 128);
                let top = (0..img.height()).find(|&y| inked(y)).expect("ink");
                let bottom = (0..img.height()).rev().find(|&y| inked(y)).expect("ink");
                let above = top as f32 - w.rect.min.y;
                let below = w.rect.max.y - (bottom + 1) as f32;
                eprintln!(
                    "{size:>4} {x:>4} {word:<18} left short {left:>5.1} right short {right:>5.1} \
                     above {above:>5.1} below {below:>5.1}"
                );
                // Its height follows the letters: it reached 3-4 px above
                // them and 7-10 px below, into the lines around (Smart
                // Redact adds 2 px on top).
                assert!(
                    (-0.5..=1.5).contains(&above) && (-0.5..=1.5).contains(&below),
                    "{size} {x} {word}: {above} above the ink, {below} below"
                );
                worst = (worst.0.max(left), worst.1.max(right));
                // Not much wider either: at most half a letter height past
                // the ink on a side, so a redaction stays on its word.
                assert!(
                    -left <= size * 0.5 && -right <= size * 0.5,
                    "{size} {x} {word}: box too wide, by {} left, {} right",
                    -left,
                    -right
                );
            }
        }
    }
    // Within a pixel: the detector's line box, which bounds the word, can
    // stop a fraction short of the last letter, and Smart Redact adds 2 px.
    // Before the wider padding it was short by up to 1.8 px left, 5.5 right.
    assert!(
        worst.0 <= 1.0 && worst.1 <= 1.0,
        "short by (left, right) {worst:?}"
    );
}

#[test]
fn recognizes_and_redacts() {
    let Some(engine) = engine() else { return };
    // Larger than one detection tile, with text near the far corner.
    let img = render(
        1600,
        1000,
        &[
            (40.0, 40.0, "Contact: jane.doe@example.com"),
            (40.0, 120.0, "Server 192.168.10.20"),
            (850.0, 900.0, "Hello World"),
            (40.0, 300.0, "Größe ändern für Übersicht: Straße"),
        ],
    );
    let lines = engine.recognize(&img).expect("recognize");
    let text = lines_to_text(&lines);
    eprintln!("{text}");
    assert!(text.contains("example.com"), "{text}");
    assert!(text.contains("192.168.10.20"), "{text}");
    assert!(text.contains("World"), "{text}");
    // Accented letters are recognized (the reason for PaddleOCR).
    assert!(
        text.contains("Größe ändern für Übersicht: Straße"),
        "{text}"
    );

    let opts = RedactOptions {
        emails: true,
        ips: true,
        ..Default::default()
    };
    let rects = find_redactions(&lines, &opts);
    assert_eq!(rects.len(), 2, "{rects:?}");
    // The e-mail rect is on the first line, right of "Contact:".
    assert!(
        rects.iter().any(|r| r.min.y < 80.0 && r.min.x > 100.0),
        "{rects:?}"
    );
}
