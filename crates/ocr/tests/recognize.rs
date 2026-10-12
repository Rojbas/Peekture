//! End-to-end OCR on rendered text. Downloads the models (~31 MB) on first
//! run, so it is ignored by default:
//! `cargo test -p snapcraft-ocr --test recognize -- --ignored`

use image::{Rgba, RgbaImage};
use snapcraft_doc::{Color, Document, ObjectKind, Rect, Style};
use snapcraft_ocr::{OcrEngine, RedactOptions, find_redactions, lines_to_text};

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
    snapcraft_render::flatten(&doc)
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
