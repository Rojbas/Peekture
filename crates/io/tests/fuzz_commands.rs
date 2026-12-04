// Test code: unwrap and panic are how a test fails.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! Random command sequences: whatever a script throws at the editor, the
//! document survives a save and reload unchanged, renders, stays within the
//! size limit, and undo/redo walk back and forth through the same states.
//! Corrupt `.peekture` files are errors, never crashes.

use peekture_doc::{Document, RgbaImage};
use peekture_engine::History;
use peekture_engine::commands::{self, Session};
use peekture_render::{RenderOptions, render};
use serde_json::{Value, json};

/// xorshift64*: deterministic, so a failure names a seed that reproduces it.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn num(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as u64) as i64
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

fn pt(r: &mut Rng) -> Value {
    json!({ "x": r.num(-40, 240), "y": r.num(-40, 200) })
}

fn rect(r: &mut Rng) -> Value {
    json!({ "min": pt(r), "max": pt(r) })
}

fn kind(r: &mut Rng) -> Value {
    match r.below(10) {
        0 => json!({ "Arrow": { "a": pt(r), "b": pt(r) } }),
        1 => json!({ "Line": { "a": pt(r), "b": pt(r) } }),
        2 => json!({ "Shape": { "rect": rect(r) } }),
        3 => json!({ "Text": { "rect": rect(r), "text": "Grüße ✓" } }),
        4 => json!({ "Callout": { "rect": rect(r), "tail": pt(r), "text": "hi" } }),
        5 => json!({ "Step": { "center": pt(r), "number": r.num(0, 99) } }),
        6 => json!({ "Pen": { "points": [pt(r), pt(r), pt(r)] } }),
        7 => json!({ "Blur": { "rect": rect(r) } }),
        8 => json!({ "Spotlight": { "rect": rect(r) } }),
        _ => json!({ "Magnify": { "rect": rect(r) } }),
    }
}

fn effect(r: &mut Rng) -> Value {
    match r.below(6) {
        0 => {
            json!({ "Border": { "width": if r.below(8) == 0 { 1_000_000 } else { r.num(0, 30) }, "color": { "r": 255, "g": 0, "b": 0, "a": 255 } } })
        }
        1 => {
            json!({ "Shadow": { "offset": if r.below(8) == 0 { 1_000_000 } else { r.num(0, 20) }, "blur": r.num(0, 20), "color": { "r": 0, "g": 0, "b": 0, "a": 128 } } })
        }
        2 => {
            json!({ "TornEdge": { "size": r.num(0, 30), "top": true, "right": false, "bottom": true, "left": false } })
        }
        3 => json!("Grayscale"),
        4 => json!({ "Watermark": { "text": "draft", "opacity": 0.5 } }),
        _ => json!("Invert"),
    }
}

/// Some object ids: live ones mostly, sometimes ones that never existed.
fn ids(r: &mut Rng, doc: &Document) -> Value {
    let mut out: Vec<u64> = doc
        .objects
        .iter()
        .map(|o| o.id)
        .filter(|_| r.below(2) == 0)
        .collect();
    if r.below(8) == 0 {
        out.push(r.below(1000));
    }
    json!(out)
}

/// Parameters for `id`: plausible most of the time, junk now and then.
fn params(r: &mut Rng, id: &str, doc: &Document) -> Value {
    if r.below(12) == 0 {
        return r
            .pick(&[
                json!(null),
                json!({ "width": "x" }),
                json!({ "ids": 7 }),
                json!([1]),
            ])
            .clone();
    }
    match id {
        "edit.select" | "edit.delete" | "edit.duplicate" | "image.flatten" => {
            json!({ "ids": ids(r, doc) })
        }
        "object.bringToFront" | "object.sendToBack" => json!({ "ids": ids(r, doc) }),
        "image.crop" => json!({
            "x": r.num(-10, 150), "y": r.num(-10, 120),
            "width": r.num(-5, 200), "height": r.num(-5, 200),
        }),
        "image.resize" => match r.below(3) {
            0 => json!({ "width": r.num(1, 400) }),
            1 => json!({ "height": r.num(1, 400) }),
            _ => json!({ "width": r.num(1, 400), "height": r.num(1, 400) }),
        },
        "image.canvasSize" => json!({
            "left": r.num(-60, 60), "top": r.num(-60, 60),
            "right": r.num(-60, 60), "bottom": r.num(-60, 60),
        }),
        "image.rotate" => json!({ "direction": r.pick(&["right", "left", "180", "up"]) }),
        "image.cutOut" => json!({
            "vertical": r.below(2) == 0, "from": r.num(-20, 200), "to": r.num(-20, 200),
            "seam": r.pick(&["straight", "fade", "tear", "sharktooth", "wave", "saw", "zigzag"]), "seed": r.num(-5, 99),
        }),
        "object.add" => json!({ "kind": kind(r) }),
        "object.setStyle" => json!({
            "ids": ids(r, doc),
            "style": {
                "width": r.num(0, 40), "opacity": 0.5,
                "step_label": r.pick(&["Numbers", "UpperLetters", "LowerLetters", "UpperRoman", "LowerRoman"]),
                "step_shape": r.pick(&["Ellipse", "Rectangle", "RoundedRectangle", "Triangle"]),
            },
        }),
        "object.move" => {
            json!({ "ids": ids(r, doc), "dx": r.num(-300, 300), "dy": r.num(-300, 300) })
        }
        "effects.add" => json!({ "effect": effect(r) }),
        "effects.remove" => json!({ "index": r.num(-1, 4) }),
        _ => json!({}),
    }
}

/// Everything that makes two documents the same to a user.
fn fingerprint(doc: &Document) -> Vec<u8> {
    peekture_io::to_bytes(doc).unwrap()
}

fn check(doc: &Document, seed: u64, step: usize, render_it: bool) {
    let at = format!("seed {seed} step {step}");
    assert!(
        commands::size_allowed(doc.width().into(), doc.height().into()),
        "{at}: too large"
    );
    let bytes = fingerprint(doc);
    let back = peekture_io::from_bytes(&bytes).unwrap_or_else(|e| panic!("{at}: reload: {e}"));
    assert!(
        fingerprint(&back) == bytes,
        "{at}: save and reload changed the document"
    );
    if render_it {
        let out = render(doc, &RenderOptions::default());
        assert!(out.image.width() > 0, "{at}: empty render");
    }
}

#[test]
fn random_command_sequences_keep_their_invariants() {
    let specs = commands::specs();
    for seed in 1..=12u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut doc = Document::new(RgbaImage::from_pixel(
            r.num(1, 160) as u32,
            r.num(1, 120) as u32,
            image::Rgba([200, 220, 240, 255]),
        ));
        let initial = fingerprint(&doc);
        let mut history = History::new(10_000);
        let mut selection = Vec::new();
        for step in 0..150 {
            let c = r.pick(specs);
            let p = params(&mut r, c.id, &doc);
            let mut s = Session::new(&mut doc, &mut history, selection.clone());
            let before = r.below(4) == 0;
            let out = commands::execute(&mut s, c, &p);
            if let Err(e) = &out {
                assert!(
                    !e.0.contains("failed ("),
                    "seed {seed} step {step}: {} {p}: {e}",
                    c.id
                );
            }
            selection = s.selection;
            check(&doc, seed, step, before);
        }

        // Undo everything: back to the start; redo everything: back here.
        let last = fingerprint(&doc);
        let mut s = Session::new(&mut doc, &mut history, Vec::new());
        let mut undone = 0;
        while commands::execute_id(&mut s, "edit.undo", &json!({})).is_ok() {
            undone += 1;
        }
        assert!(fingerprint(s.doc) == initial, "seed {seed}: undo all");
        for _ in 0..undone {
            commands::execute_id(&mut s, "edit.redo", &json!({})).unwrap();
        }
        assert!(fingerprint(s.doc) == last, "seed {seed}: redo all");
    }
}

#[test]
fn corrupt_files_are_errors() {
    let mut doc = Document::new(RgbaImage::new(30, 20));
    let mut history = History::default();
    let mut s = Session::new(&mut doc, &mut history, Vec::new());
    let arrow =
        json!({ "kind": { "Arrow": { "a": { "x": 1, "y": 1 }, "b": { "x": 20, "y": 15 } } } });
    commands::execute_id(&mut s, "object.add", &arrow).unwrap();
    let good = peekture_io::to_bytes(&doc).unwrap();

    for n in 0..good.len().min(400) {
        peekture_io::from_bytes(&good[..n]).ok();
    }
    let mut r = Rng(7);
    for _ in 0..2000 {
        let mut bad = good.clone();
        for _ in 0..=r.below(4) {
            let i = r.below(bad.len() as u64) as usize;
            bad[i] = r.next() as u8;
        }
        // Whatever loads must still save.
        if let Ok(d) = peekture_io::from_bytes(&bad)
            && commands::size_allowed(d.width().into(), d.height().into())
        {
            peekture_io::to_bytes(&d).unwrap();
        }
    }
    assert!(
        peekture_io::from_bytes(b"PEEKTURE\x01\0\0\0\xff\xff\xff\xff\xff\xff\xff\xff").is_err()
    );
}
