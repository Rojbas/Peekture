//! End-to-end OCR on rendered text. Downloads the models (~31 MB) on first
//! run, so it is ignored by default:
//! `cargo test -p peekture-ocr --test recognize -- --ignored`

use image::{Rgba, RgbaImage};
use peekture_doc::{Color, Document, ObjectKind, Rect, Style};
use peekture_ocr::{OcrEngine, RedactOptions, find_redactions, lines_to_text};

fn models_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("ocr-models")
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
#[ignore = "downloads OCR models"]
fn a_word_box_covers_its_letters() {
    let engine = OcrEngine::load(&models_dir()).expect("load models");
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
                eprintln!(
                    "{size:>4} {x:>4} {word:<18} left short {left:>5.1} right short {right:>5.1}"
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
#[ignore = "downloads OCR models"]
fn recognizes_and_redacts() {
    let engine = OcrEngine::load(&models_dir()).expect("load models");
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
