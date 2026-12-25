//! End-to-end OCR on rendered text, with the real models (~31 MB). They run
//! whenever the models are in `<target>/tmp/ocr-models` and pass with a note
//! otherwise, so CI checks that Smart Redact boxes cover their text on any
//! machine that has fetched them once:
//! `cargo test-all --target-dir <dir> -- --ignored fetch_ocr_models`

use image::{Rgba, RgbaImage};
use peekture_doc::{BlurMode, Color, Document, ObjectKind, Rect, Style};
use peekture_ocr::{
    HIDING_STRENGTH, Lines, ModelDirs, OcrEngine, OcrError, RedactOptions, Step, find_redactions,
    lines_to_text,
};
use std::ops::ControlFlow;

fn models() -> ModelDirs {
    ModelDirs {
        shipped: None,
        downloaded: std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("ocr-models"),
    }
}

/// The engine, or `None` (with a note) when the models were never fetched.
#[allow(clippy::expect_used)] // test helper: models on disk must load
fn engine() -> Option<OcrEngine> {
    if !models().present() {
        eprintln!(
            "OCR models missing in {}: model tests skipped",
            models().downloaded.display()
        );
        return None;
    }
    Some(OcrEngine::load(&models()).expect("load models"))
}

/// Downloads the models the tests above use (once per target dir).
#[test]
#[ignore = "downloads OCR models"]
fn fetch_ocr_models() {
    OcrEngine::load(&models()).expect("load models");
}

/// The models beside the program are all it takes: nothing is written, and no
/// data folder is needed (none can be made below a file).
#[test]
fn shipped_models_load_without_a_data_folder() {
    if engine().is_none() {
        return;
    }
    let dirs = ModelDirs {
        shipped: Some(models().downloaded),
        downloaded: std::env::current_exe().expect("exe").join("models"),
    };
    assert!(dirs.present());
    OcrEngine::load(&dirs).expect("load the shipped models");
}

/// A run says that it looks for lines, then which of how many it reads, and
/// ends where it is told to.
#[test]
fn a_run_tells_its_steps_and_stops_between_lines() {
    let Some(engine) = engine() else { return };
    let texts = [
        (30.0, 20.0, "Hunter2 alpha"),
        (30.0, 60.0, "second line"),
        (30.0, 100.0, "the third one"),
    ];
    let img = render(400, 150, &texts);
    let run = |last: Option<usize>| {
        let mut steps = Vec::new();
        let read = engine.recognize_watched(&img, Lines::All, &mut |s| {
            steps.push(s);
            match s {
                Step::Reading { line, .. } if Some(line) == last => ControlFlow::Break(()),
                _ => ControlFlow::Continue(()),
            }
        });
        (steps, read)
    };
    let (steps, read) = run(None);
    assert_eq!(read.expect("read").len(), 3);
    let reading = |line| Step::Reading { line, lines: 3 };
    assert_eq!(steps, [Step::Finding, reading(1), reading(2), reading(3)]);
    let (steps, read) = run(Some(2));
    assert!(matches!(read, Err(OcrError::Cancelled)));
    assert_eq!(steps.len(), 3);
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

/// Two lines at a normal and at a tight spacing are two lines of Grab Text,
/// the upper one first, wherever the lower one starts. The boxes of some
/// overlap, which made one line of them.
#[test]
fn close_lines_are_read_as_two() {
    let Some(engine) = engine() else { return };
    let mut overlapping = 0;
    for pitch in [23.0, 25.0, 27.0, 30.0] {
        for x in [22.0, 30.0, 70.0] {
            let texts = [
                (30.0, 20.0, "all about the first Project"),
                (x, 20.0 + pitch, "Blue Sky and more of it"),
            ];
            let img = render(400, 110, &texts);
            let lines = engine.recognize(&img).expect("recognize");
            let [first, second] = lines.as_slice() else {
                panic!("{pitch} {x}: {lines:?}");
            };
            assert_eq!([&first.text, &second.text], [texts[0].2, texts[1].2]);
            overlapping += usize::from(first.rect.max.y > second.rect.min.y);
        }
    }
    assert!(overlapping > 0, "no boxes that overlap were looked at");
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

/// One line of black text at `x`, in a 700 × 90 image.
fn render_line(size: f32, x: f32, text: &str) -> RgbaImage {
    render_line_in("Segoe UI", size, x, text)
}

fn render_line_in(font: &str, size: f32, x: f32, text: &str) -> RgbaImage {
    let mut doc = Document::new(RgbaImage::from_pixel(700, 90, Rgba([255, 255, 255, 255])));
    let style = Style {
        text_color: Color::BLACK,
        stroke: Color::TRANSPARENT,
        font_size: size,
        font_family: font.to_owned(),
        shadow: false,
        width: 0.0,
        ..Style::default()
    };
    doc.add(
        ObjectKind::Text {
            rect: Rect::from_xywh(x, 20.0, 660.0, size * 2.0),
            text: text.to_string(),
        },
        style,
    );
    peekture_render::flatten(&doc)
}

/// A word's box, with Smart Redact's 2 px around it, stays clear of the
/// words beside it: padded by a few output steps a side to be sure of its
/// first and last letter, it reached 4-9 px past them, into the neighbours.
#[test]
fn a_word_box_stays_clear_of_its_neighbours() {
    let Some(engine) = engine() else { return };
    let mut worst = (f32::MAX, f32::MAX);
    for size in [12.0, 16.0, 20.0, 28.0] {
        for x in [30.0, 33.0, 37.0] {
            // Where each word's ink lies, from the line's beginnings drawn
            // alone (at 12 px a space is barely wider than a letter gap).
            let ink = |text: &str| ink_columns(&render_line(size, x, text)).expect("ink");
            let alpha = ink("alpha");
            let with_mail = ink("alpha jane@example.com");
            let img = render_line(size, x, "alpha jane@example.com beta");
            let inked = |c: u32| (0..img.height()).any(|y| img.get_pixel(c, y).0[0] < 128);
            let mail_start = (alpha.1 + 1..img.width()).find(|&c| inked(c)).expect("j");
            let mail = (mail_start, with_mail.1);
            let beta_start = (mail.1 + 1..img.width()).find(|&c| inked(c)).expect("b");
            let (before, after) = (alpha, (beta_start, 0));
            let lines = engine.recognize(&img).expect("recognize");
            let words: Vec<_> = lines.iter().flat_map(|l| &l.words).collect();
            let Some(w) = words.iter().find(|w| w.text.contains('@')) else {
                panic!("{size} {x}: words {words:?}");
            };
            // Room left between the box (with its 2 px) and each neighbour.
            let left = w.rect.min.x - 2.0 - (before.1 + 1) as f32;
            let right = after.0 as f32 - (w.rect.max.x + 2.0);
            eprintln!("{size:>4} {x:>4} room left {left:>5.1} right {right:>5.1}");
            worst = (worst.0.min(left), worst.1.min(right));
            assert!(
                left >= 0.0 && right >= 0.0,
                "{size} {x}: the box reaches {} px into the word before, {} into the one after",
                -left,
                -right
            );
            // And still covers its own word, within a pixel.
            assert!(
                w.rect.min.x <= (mail.0 + 1) as f32 && w.rect.max.x >= mail.1 as f32,
                "{size} {x}: box {:?} leaves ink {mail:?} uncovered",
                w.rect
            );
        }
    }
    eprintln!("least room (left, right): {worst:?}");
}

/// Smart Redact's box (with its 2 px) over a card number and an IP address
/// covers all of their ink and none of the words beside them, with digits
/// as wide apart as a space ("1 1" in tabular figures) and in a monospace
/// font, where a fixed gap size would have ended the box early.
#[test]
fn a_redaction_covers_digits_and_leaves_the_words_beside_them() {
    let Some(engine) = engine() else { return };
    let card = RedactOptions {
        cards: true,
        ..Default::default()
    };
    let ip = RedactOptions {
        ips: true,
        ..Default::default()
    };
    let cases = [
        ("card", "4111 1111 1111 1111", "ok", &card),
        ("host", "10.11.1.1", "up", &ip),
    ];
    for font in ["Segoe UI", "Consolas"] {
        for size in [12.0, 16.0, 20.0] {
            for (before, target, after, opts) in cases {
                let line = |t: &str| render_line_in(font, size, 30.0, t);
                let lead = ink_columns(&line(before)).expect("ink");
                let upto = ink_columns(&line(&format!("{before} {target}"))).expect("ink");
                let img = line(&format!("{before} {target} {after}"));
                let inked = |c: u32| (0..img.height()).any(|y| img.get_pixel(c, y).0[0] < 128);
                let start = (lead.1 + 1..img.width()).find(|&c| inked(c)).expect("ink");
                let next = (upto.1 + 1..img.width()).find(|&c| inked(c)).expect("ink");
                let lines = engine.recognize(&img).expect("recognize");
                let rects = find_redactions(&lines, opts);
                let what = format!("{font} {size} {target}: {:?}", lines_to_text(&lines));
                let [r] = rects.as_slice() else {
                    panic!("{what}: rects {rects:?}");
                };
                let r = r.expand(2.0);
                eprintln!(
                    "{font:<9} {size:>4} {target:<20} ink {start}..={} box {:.1}..{:.1}",
                    upto.1, r.min.x, r.max.x
                );
                assert!(
                    r.min.x <= start as f32 && r.max.x >= (upto.1 + 1) as f32,
                    "{what}: box {r:?} leaves ink {start}..={} uncovered",
                    upto.1
                );
                assert!(
                    r.min.x >= (lead.1 + 1) as f32 && r.max.x <= next as f32,
                    "{what}: box {r:?} reaches the words beside, ink ends {} and starts {next}",
                    lead.1
                );
            }
        }
    }
}

/// Text under a blur or pixels of the least strength Smart Redact uses is
/// not read back, at any size; at a fifth of it, pixelated text is.
#[test]
fn the_least_strength_hides_text() {
    let Some(engine) = engine() else { return };
    for text in ["4929 1538 2047 6618", "jane.doe@example.com"] {
        for size in [12.0, 20.0, 36.0] {
            let clear = render_line(size, 30.0, text);
            let (left, right) = ink_columns(&clear).expect("ink");
            let inked = |y: &u32| (left..=right).any(|x| clear.get_pixel(x, *y).0[0] < 128);
            let top = (0..clear.height()).find(inked).expect("ink");
            let bottom = (0..clear.height()).rev().find(inked).expect("ink");
            let rect = Rect::from_xywh(
                left as f32,
                top as f32,
                (right + 1 - left) as f32,
                (bottom + 1 - top) as f32,
            )
            .expand(2.0);
            let read = |blur, part: f32| {
                let mut doc = Document::new(clear.clone());
                let style = Style {
                    blur,
                    intensity: (rect.height() * part).ceil(),
                    ..Style::default()
                };
                doc.add(ObjectKind::Blur { rect }, style);
                let lines = engine.recognize(&peekture_render::flatten(&doc));
                lines_to_text(&lines.expect("recognize"))
            };
            for blur in [BlurMode::Gaussian, BlurMode::Pixelate] {
                let left = read(blur, HIDING_STRENGTH);
                assert!(left.trim().is_empty(), "{blur:?} {size}: read {left:?}");
            }
            let weak = read(BlurMode::Pixelate, HIDING_STRENGTH / 5.0);
            assert!(!weak.trim().is_empty(), "{size}: the check reads nothing");
        }
    }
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

/// A custom phrase that goes on in the next line, at an ordinary line
/// spacing, wherever that starts.
#[test]
fn a_phrase_over_two_lines_is_redacted() {
    let Some(engine) = engine() else { return };
    let opts = RedactOptions {
        keywords: "project blue sky".into(),
        ..Default::default()
    };
    for x in [24.0, 30.0, 36.0] {
        let texts = [
            (30.0, 20.0, "all about the Project"),
            (x, 46.0, "Blue Sky and more"),
        ];
        let lines = engine.recognize(&render(400, 110, &texts));
        let lines = lines.expect("recognize");
        let rects = find_redactions(&lines, &opts);
        assert_eq!(rects.len(), 2, "{x}: {lines:?}");
    }
}

/// Text too blurred to be sure of, which a person still makes out: not for
/// Grab Text, but Smart Redact covers it.
#[test]
fn uncertain_text_is_redacted() {
    let Some(engine) = engine() else { return };
    let opts = RedactOptions {
        phones: true,
        ..Default::default()
    };
    let clear = render_line(14.0, 30.0, "call 555-123-4567 now");
    let img = image::imageops::blur(&clear, 2.3);
    let shown = engine.recognize(&img).expect("recognize");
    assert!(shown.is_empty(), "{shown:?}");
    let all = engine
        .recognize_watched(&img, Lines::All, &mut |_| ControlFlow::Continue(()))
        .expect("recognize");
    assert_eq!(find_redactions(&all, &opts).len(), 1, "{all:?}");
}
