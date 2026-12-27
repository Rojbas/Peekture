//! How long the editor takes for a frame after each kind of change, by image
//! size: what a slider, a drag or typing feels like.
//!
//! ```sh
//! target/debug/examples/speed.exe            # Full HD and 4K
//! target/debug/examples/speed.exe 8k shadow  # one size, some of the changes
//! ```
//!
//! Prints the median of a few frames in milliseconds, for the image fitted into
//! the window and at 100 %. Sending pixels to the graphics card is not in it;
//! making them ready for that is.

use egui_kittest::Harness;
use peekture_doc::{BlurMode, Color, Document, Effect, ObjectKind, Pt, Rect, Style};
use peekture_engine::Tool;
use peekture_ui::{Paths, PeektureApp};
use std::time::Instant;

const SIZES: [(&str, u32, u32); 3] = [("hd", 1920, 1080), ("4k", 3840, 2160), ("8k", 7680, 4320)];

/// What a frame changes, by its number.
type Change = Box<dyn Fn(&mut Document, f32)>;

/// A stand-in for a capture (areas, lines and some noise) with an arrow, a
/// shape and a text.
fn document(w: u32, h: u32) -> Document {
    let mut d = Document::new(image::RgbaImage::from_fn(w, h, |x, y| {
        let line = y % 24 < 9 && (x * 7 + y / 24) % 13 < 6;
        let v = 245 - ((x / 300 + y / 200) % 3) as u8 * 30 - if line { 90 } else { 0 };
        image::Rgba([v, v - (x % 7) as u8, v - 5, 255])
    }));
    let s = h as f32 / 1080.0;
    let rect = |x: f32, y: f32, w: f32, h: f32| Rect::from_xywh(x * s, y * s, w * s, h * s);
    let (a, b) = (Pt::new(200.0 * s, 200.0 * s), Pt::new(700.0 * s, 500.0 * s));
    d.add(ObjectKind::Arrow { a, b }, Tool::Arrow.default_style());
    let shape = rect(800.0, 150.0, 600.0, 400.0);
    d.add(
        ObjectKind::Shape { rect: shape },
        Tool::Shape.default_style(),
    );
    let text = ObjectKind::Text {
        rect: rect(200.0, 700.0, 500.0, 120.0),
        text: "Hello Peekture".into(),
    };
    d.add(text, Tool::Text.default_style());
    d
}

fn watermark(text: String, opacity: f32) -> Effect {
    Effect::Watermark {
        text,
        opacity,
        diagonal: true,
    }
}

fn mark(n: f32) -> Effect {
    watermark("CONFIDENTIAL".into(), 0.2 + n * 0.01)
}

fn border(n: f32) -> Effect {
    Effect::Border {
        width: 10.0 + n,
        color: Color::BLACK,
    }
}

fn shadow(n: f32) -> Effect {
    Effect::Shadow {
        offset: 8.0,
        blur: 20.0 + n,
        color: Color::rgba(0, 0, 0, 120),
    }
}

fn edges(n: f32) -> Effect {
    Effect::TornEdge {
        size: 12.0 + n,
        top: true,
        right: true,
        bottom: true,
        left: true,
    }
}

fn adjust(n: f32) -> Effect {
    Effect::ColorAdjust {
        brightness: n * 0.01,
        contrast: 0.1,
        saturation: 0.1,
    }
}

/// The only effect is `f`.
fn effect(f: fn(f32) -> Effect) -> Change {
    Box::new(move |d, n| d.effects = vec![f(n)])
}

/// Object `k` changes its style: 0 to 2 are those of [`document`], 3 the one
/// [`area`] adds.
fn style(k: usize, f: fn(&mut Style, f32)) -> Change {
    Box::new(move |d, n| {
        if let Some(o) = d.objects.get_mut(k) {
            f(&mut o.style, n);
        }
    })
}

/// One more object, on a sixth of the image.
fn area(kind: fn(Rect) -> ObjectKind, tool: Tool, blur: BlurMode) -> Change {
    Box::new(move |d, _| {
        let (w, h) = (d.width() as f32, d.height() as f32);
        let mut style = tool.default_style();
        style.blur = blur;
        let rect = Rect::from_xywh(w * 0.2, h * 0.2, w * 0.4, h * 0.4);
        d.add(kind(rect), style);
    })
}

/// Name, what is there before, and the change of each frame.
fn changes() -> Vec<(&'static str, Change, Change)> {
    let none = || -> Change { Box::new(|_, _| {}) };
    let blur = |mode| area(|rect| ObjectKind::Blur { rect }, Tool::Blur, mode);
    let gaussian = BlurMode::Gaussian;
    let spotlight = area(
        |rect| ObjectKind::Spotlight {
            rect,
            corners: Vec::new(),
        },
        Tool::Spotlight,
        gaussian,
    );
    let magnify = area(
        |rect| ObjectKind::Magnify { rect, source: None },
        Tool::Magnify,
        gaussian,
    );
    let text = effect(|n| watermark(format!("DRAFT {n}"), 0.25));
    let radius: Change = Box::new(|d, n| d.corner_radius = 20.0 + n);
    let all: Change = Box::new(|d, n| {
        d.corner_radius = 20.0;
        d.effects = vec![adjust(0.0), mark(n), border(0.0), shadow(0.0)];
    });
    let width = || style(0, |s, n| s.width = 8.0 + n);
    let colour = style(1, |s, n| s.fill = Color::rgb(n as u8, 90, 200));
    let intensity = || style(3, |s, n| s.intensity = 10.0 + n);
    vec![
        // What the window itself costs.
        ("nothing", none(), none()),
        ("watermark opacity", none(), effect(mark)),
        ("watermark text", none(), text),
        ("border width", none(), effect(border)),
        ("shadow blur", none(), effect(shadow)),
        ("edges size", none(), effect(edges)),
        ("brightness", none(), effect(adjust)),
        ("corner radius", none(), radius),
        ("all effects, opacity", none(), all),
        ("arrow width", none(), width()),
        ("shape colour", none(), colour),
        ("font size", none(), style(2, |s, n| s.font_size = 40.0 + n)),
        ("arrow width + watermark", effect(mark), width()),
        ("blur strength", blur(gaussian), intensity()),
        ("pixelate size", blur(BlurMode::Pixelate), intensity()),
        (
            "spotlight",
            spotlight,
            style(3, |s, n| s.opacity = 0.5 + n * 0.01),
        ),
        ("magnify", magnify, style(3, |s, n| s.width = 2.0 + n)),
    ]
}

fn main() {
    let args = std::env::args().skip(1).map(|a| a.to_lowercase());
    let (mut sizes, words): (Vec<String>, Vec<String>) =
        args.partition(|a| SIZES.iter().any(|s| s.0 == a));
    if sizes.is_empty() {
        sizes = vec!["hd".into(), "4k".into()];
    }
    let data = std::env::temp_dir().join(format!("peekture-speed-{}", std::process::id()));
    std::fs::create_dir_all(&data).ok();
    let paths = Paths {
        root: data.clone(),
        portable: true,
    };
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1920.0, 1080.0))
        .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths));
    harness.state_mut().disable_native_ui();
    for (name, w, h) in SIZES {
        if !sizes.iter().any(|s| s == name) {
            continue;
        }
        println!("{name} ({w} x {h}), ms a frame      fitted    100 %");
        for (what, before, change) in changes() {
            if !words.is_empty() && !words.iter().any(|w| what.contains(w.as_str())) {
                continue;
            }
            let mut doc = document(w, h);
            before(&mut doc, 0.0);
            harness.state_mut().editor_mut().open(doc, None);
            // Fits the image into the window.
            harness.run_steps(3);
            let [fitted, full] = [false, true].map(|full| {
                if full && let Some(t) = harness.state_mut().editor_mut().tab_mut() {
                    t.view.zoom = 1.0;
                }
                harness.run_steps(8);
                let mut ms = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0].map(|n| {
                    if let Some(t) = harness.state_mut().editor_mut().tab_mut() {
                        change(&mut t.doc, n);
                        t.previewed();
                    }
                    let start = Instant::now();
                    harness.step();
                    start.elapsed().as_secs_f64() * 1000.0
                });
                ms.sort_by(f64::total_cmp);
                ms[3]
            });
            println!("  {what:<28}{fitted:>9.1}{full:>9.1}");
            let ed = harness.state_mut().editor_mut();
            if let Some(i) = ed.active {
                ed.close(i);
            }
        }
    }
    std::fs::remove_dir_all(&data).ok();
}
