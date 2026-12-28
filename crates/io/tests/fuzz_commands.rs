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
        5 => {
            json!({ "Step": { "center": pt(r), "number": r.num(0, 99), "turn": r.num(-400, 400),
                "stretch": { "x": r.num(-11, 11) as f32 / 10.0, "y": r.num(0, 11) as f32 / 10.0 } } })
        }
        6 if r.below(2) == 0 => json!({ "HighlightArea": { "rect": rect(r) } }),
        6 => json!({ "Pen": { "points": [pt(r), pt(r), pt(r)] } }),
        7 => json!({ "Blur": { "rect": rect(r) } }),
        8 => {
            let corners: Vec<Value> = (0..r.below(6))
                .map(
                    |_| json!({ "x": r.num(0, 11) as f32 / 10.0, "y": r.num(0, 11) as f32 / 10.0 }),
                )
                .collect();
            json!({ "Spotlight": { "rect": rect(r), "corners": corners } })
        }
        _ if r.below(2) == 0 => json!({ "Magnify": { "rect": rect(r) } }),
        _ => {
            json!({ "Magnify": { "rect": rect(r), "source": rect(r) } })
        }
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
        4 => {
            json!({ "Watermark": { "text": "draft", "opacity": 0.5, "diagonal": r.below(2) == 0 } })
        }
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
        "image.liftSelection" => {
            let points: Vec<Value> = (0..r.num(2, 9))
                .map(|_| json!([r.num(-40, 240), r.num(-40, 200)]))
                .collect();
            json!({
                "shape": r.pick(&["rectangle", "ellipse", "polygon", "star"]),
                "fill": r.pick(&["transparent", "auto"]),
                "x": r.num(-20, 150), "y": r.num(-20, 120),
                "width": r.num(-2, 200), "height": r.num(-2, 200), "points": points,
            })
        }
        "object.add" => json!({ "kind": kind(r) }),
        "object.setStyle" => json!({
            "ids": ids(r, doc),
            "style": {
                "width": r.num(0, 40), "opacity": 0.5,
                "callout": r.pick(&peekture_doc::CalloutShape::ALL), "callout_tails": r.num(1, 2),
                "pointer": r.pick(&["Wedge", "Arrow"]), "fold": 0.3, "freehand": r.below(2) == 0,
                "step_label": r.pick(&["Numbers", "UpperLetters", "LowerLetters", "UpperRoman", "LowerRoman"]),
                "step_shape": r.pick(&["Ellipse", "Rectangle", "RoundedRectangle", "Triangle", "Drop"]),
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

/// A starting image: flat (packs well), a photo-like noise (does not pack),
/// or both, so the history keeps old pixels packed and as they are.
fn start_image(r: &mut Rng) -> RgbaImage {
    let (w, h) = (r.num(1, 160) as u32, r.num(1, 120) as u32);
    let kind = r.below(3);
    let mut x = r.next() | 1;
    RgbaImage::from_fn(w, h, |_, y| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let noisy = kind == 1 || (kind == 2 && y % 3 == 0);
        if noisy {
            let [a, b, c, ..] = x.to_le_bytes();
            image::Rgba([a, b, c, 255])
        } else {
            image::Rgba([200, 220, (y % 7) as u8 * 30, 255])
        }
    })
}

/// Random command sequences, the old pixels of every step packed (no live
/// budget), with a budget that keeps everything or one that drops old steps.
/// Each state is remembered: every undo, redo and revert, then undoing and
/// redoing step by step at the end, must give back exactly the state it
/// names.
#[test]
fn random_command_sequences_keep_their_invariants() {
    let specs = commands::specs();
    for seed in 1..=12u64 {
        for budget in [peekture_engine::history::PIXEL_BUDGET, 40_000] {
            let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let mut doc = Document::new(start_image(&mut r));
            let mut history = History::with_budgets(10_000, budget, 0);
            let at = |step: &dyn std::fmt::Display| format!("seed {seed} budget {budget} {step}");
            // Every state the history can reach, and the one shown.
            let mut states = vec![fingerprint(&doc)];
            let mut pos = 0usize;
            let (mut selection, mut whole) = (Vec::new(), false);
            for step in 0..150 {
                let c = r.pick(specs);
                let p = params(&mut r, c.id, &doc);
                let mut s = Session::new(&mut doc, &mut history, selection.clone());
                s.whole = whole;
                let before = r.below(4) == 0;
                let out = commands::execute(&mut s, c, &p);
                if let Err(e) = &out {
                    assert!(
                        !e.0.contains("failed ("),
                        "{}: {} {p}: {e}",
                        at(&step),
                        c.id
                    );
                }
                let changed = s.changed;
                (selection, whole) = (s.selection, s.whole);
                check(&doc, seed, step, before);
                let now = fingerprint(&doc);
                let moved = |v: &str| out.as_ref().ok().and_then(|o| o.get(v).cloned());
                match c.id {
                    "edit.undo" | "edit.redo" | "edit.revert" => {
                        let n = match moved("undone").or_else(|| moved("redone")) {
                            Some(Value::String(_)) => 1,
                            Some(Value::Number(n)) => n.as_u64().unwrap() as usize,
                            _ => 0,
                        };
                        if c.id == "edit.redo" {
                            pos += n;
                        } else {
                            pos -= n;
                        }
                        assert!(
                            states[pos] == now,
                            "{}: {} gave another state",
                            at(&step),
                            c.id
                        );
                    }
                    _ if changed => {
                        states.truncate(pos + 1);
                        states.push(now);
                        pos += 1;
                    }
                    _ => assert!(
                        states[pos] == now,
                        "{}: {} changed it unrecorded",
                        at(&step),
                        c.id
                    ),
                }
            }

            // Undo step by step as far as kept, then redo all the way back.
            let mut s = Session::new(&mut doc, &mut history, Vec::new());
            let last = pos;
            while commands::execute_id(&mut s, "edit.undo", &json!({})).is_ok() {
                pos -= 1;
                assert!(
                    fingerprint(s.doc) == states[pos],
                    "{}: undo to {pos}",
                    at(&"end")
                );
            }
            if budget == peekture_engine::history::PIXEL_BUDGET {
                assert_eq!(pos, 0, "{}: every step is kept", at(&"end"));
            }
            while pos < last {
                commands::execute_id(&mut s, "edit.redo", &json!({})).unwrap();
                pos += 1;
                assert!(
                    fingerprint(s.doc) == states[pos],
                    "{}: redo to {pos}",
                    at(&"end")
                );
            }
        }
    }
}

/// A file whose objects are huge or far off (no command makes them, a
/// hostile file can) opens, renders and saves again: each of them aborted
/// or overflowed the render, sized by the object instead of the image.
#[test]
fn a_file_with_huge_objects_opens_and_renders() {
    use peekture_doc::{ObjectKind, Pt, Rect, StampKind, Style};
    let mut doc = Document::new(RgbaImage::new(60, 40));
    let big = Style {
        font_size: 1e6,
        zoom: 2.0,
        stamp: StampKind::Question,
        ..Style::default()
    };
    let huge = Rect::from_xywh(-5e5, -5e5, 1e6, 1e6);
    for kind in [
        ObjectKind::Arrow {
            a: Pt::new(-3e9, -3e9),
            b: Pt::new(-2.9e9, -2.9e9),
        },
        ObjectKind::Shape { rect: huge },
        ObjectKind::Magnify {
            rect: huge,
            source: None,
        },
        ObjectKind::Magnify {
            rect: Rect::from_xywh(-1e10, 0.0, 2e10, 30.0),
            source: None,
        },
        ObjectKind::Magnify {
            rect: huge,
            source: Some(huge),
        },
        ObjectKind::Magnify {
            rect: Rect::from_xywh(5.0, 5.0, 20.0, 20.0),
            source: Some(huge.translate(Pt::new(3e9, 3e9))),
        },
        ObjectKind::Stamp { rect: huge },
        ObjectKind::Text {
            rect: Rect::from_xywh(0.0, 0.0, 50.0, 30.0),
            text: "Hi".into(),
        },
        ObjectKind::Step {
            center: Pt::new(30.0, 20.0),
            number: 3,
            turn: peekture_doc::Object::STEP_TURN,
            stretch: None,
        },
    ] {
        doc.add(kind, big.clone());
    }
    let back = peekture_io::from_bytes(&peekture_io::to_bytes(&doc).unwrap()).unwrap();
    assert_eq!(back.objects.len(), doc.objects.len());
    let out = render(&back, &RenderOptions::default());
    assert_eq!(out.image.dimensions(), (60, 40));
    peekture_io::to_bytes(&back).unwrap();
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
        if let Ok(d) = peekture_io::from_bytes(&bad) {
            assert!(commands::size_allowed(d.width().into(), d.height().into()));
            peekture_io::to_bytes(&d).unwrap();
        }
    }
    assert!(
        peekture_io::from_bytes(b"PEEKTURE\x01\0\0\0\xff\xff\xff\xff\xff\xff\xff\xff").is_err()
    );
}

/// `file` with another `doc.json`, its first entry.
fn with_json(file: &[u8], json: &str) -> Vec<u8> {
    let at = b"PEEKTURE".len() + 4 + 4 + 4 + "doc.json".len();
    let (start, rest) = file.split_at(at);
    let (len, rest) = rest.split_at(8);
    let len = u64::from_le_bytes(len.try_into().unwrap()) as usize;
    let new = (json.len() as u64).to_le_bytes();
    [start, &new, json.as_bytes(), &rest[len..]].concat()
}

/// Every number of `v`.
fn numbers<'a>(v: &'a mut Value, out: &mut Vec<&'a mut Value>) {
    match v {
        Value::Number(_) => out.push(v),
        Value::Array(list) => list.iter_mut().for_each(|v| numbers(v, out)),
        Value::Object(map) => map.values_mut().for_each(|v| numbers(v, out)),
        _ => {}
    }
}

/// Numbers no Peekture writes, and objects there twice, in a file with one of
/// everything: it is refused, or opens with an id for each object and one free
/// for the next, and what is saved from it opens as it was.
#[test]
fn extreme_values_in_a_file_are_refused_or_repaired() {
    let good = include_bytes!("files/v1.peekture");
    let text = serde_json::to_string(&peekture_io::from_bytes(good).unwrap()).unwrap();
    let json: Value = serde_json::from_str(&text).unwrap();
    let mut r = Rng(11);
    let (mut opened, mut refused) = (0, 0);
    for round in 0..300 {
        let mut json = json.clone();
        if r.below(2) == 0 {
            let objects = json["objects"].as_array_mut().unwrap();
            let twice = r.pick(objects).clone();
            objects.push(twice);
        }
        let mut all = Vec::new();
        numbers(&mut json, &mut all);
        // Marked, then replaced in the text: a `Value` does not hold 1e39 as
        // it is written.
        let mut tokens = Vec::new();
        for _ in 0..=r.below(3) {
            let i = r.below(all.len() as u64) as usize;
            *all[i] = json!(format!("#{}#", tokens.len()));
            tokens.push(*r.pick(&["18446744073709551615", "-1", "1e39", "-0", "null"]));
        }
        let mut text = json.to_string();
        for (i, token) in tokens.iter().enumerate() {
            text = text.replace(&format!("\"#{i}#\""), token);
        }
        let Ok(mut doc) = peekture_io::from_bytes(&with_json(good, &text)) else {
            refused += 1;
            continue;
        };
        opened += 1;
        let at = format!("round {round} {tokens:?}");
        check(&doc, 11, round, false);
        let pen = peekture_doc::ObjectKind::Pen { points: Vec::new() };
        doc.add(pen, Default::default());
        let ids: std::collections::HashSet<u64> = doc.objects.iter().map(|o| o.id).collect();
        assert_eq!(ids.len(), doc.objects.len(), "{at}: an id twice");
    }
    assert!(opened > 50 && refused > 50, "{opened} {refused}");
}
