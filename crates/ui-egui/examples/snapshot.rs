//! Render the full Peekture UI offscreen (no window, no focus stealing) and save a PNG.
//!
//! ```sh
//! cargo run -p peekture-ui --example snapshot -- --out target/check/ui.png \
//!     --size 1360x860 --scale 1.5 --theme dark --tool callout --click-label File
//! ```
//!
//! * `--out FILE`          PNG to write (default `target/check/ui.png`)
//! * `--size WxH`          window size in points (default `1360x860`, the app's own)
//! * `--scale N`           pixels per point: 1 = 100 % display scaling, 1.5 = 150 %, …
//! * `--theme light|dark|system`
//! * `--tool NAME`         active tool, by its name in the toolbar (`arrow`, `cut out`, …)
//! * `--open FILE`         image or `.peekture` file to show instead of the demo document
//!   (repeat it to open several; the last one opened is the newest)
//! * `--empty`             start without a document
//! * `--crashed`           pretend the last session crashed (shows the Recover dialog)
//! * `--newer VERSION`     pretend that this version is out (shows the notice)
//! * `--capture-window`    open the Capture Window (drawn inside the main window)
//!
//! Interactions run in the order given, with a few frames in between:
//!
//! * `--click-label TEXT`  click the first widget labelled TEXT (a menu, button or tab)
//! * `--click X,Y`, `--right-click X,Y`, `--hover X,Y`   pointer input at a point
//! * `--double-click X,Y`  two clicks at a point (on a text or a step: type in it)
//! * `--ctrl-click X,Y`, `--shift-click X,Y`   a click holding Ctrl or Shift
//! * `--drag X1,Y1:X2,Y2`  press at the first point, move to the second, release
//! * `--hold X1,Y1:X2,Y2`  the same without releasing (the picture shows the drag)
//! * `--wheel X,Y:DY`      turn the mouse wheel over a point (negative DY scrolls down)
//! * `--key NAME`          press a key (`Tab`, `Enter`, `ArrowDown`, …)
//! * `--type TEXT`         type into the field that has the cursor
//! * `--close`           press the window's close button (shows Save Changes? if needed)
//!
//! * `--rects TEXT`        after the last frame, print role, label and rectangle (points)
//!   of every widget whose label contains TEXT (`--rects ""` lists all): measured
//!   positions and sizes to compare against a reference.
//!
//! * `--objects`           after the last frame, print the document size and its objects
//! * `--edit-text`         open the first text or callout for typing (after the steps)
//! * `--grab-text`         show the Grab Text result window with sample text
//! * `--redacting STEP`    show the card of a Smart Redact: `download`, `find`, `read`,
//!   `done` or `failed`, or its `panel` with made-up text found, or with `nothing` but
//!   the word Hello in the image. With `--tool blur` its panel is there too.
//!   Or the folder of the text recognition models: the panel with what they find
//!
//! Settings and the capture library live in a temporary folder, so the picture does not
//! depend on (or change) the user's own data.

use egui::{Event, Modifiers, PointerButton, Pos2, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use peekture_doc::{Document, ObjectKind, Pt, Rect};
use peekture_engine::Tool;
use peekture_ui::theme::ThemeChoice;
use peekture_ui::{Paths, PeektureApp};
use std::path::PathBuf;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Frames to run after startup and after each interaction, so layouts settle
/// and lazily built textures (Quick Style tiles) are in.
const SETTLE_FRAMES: usize = 6;

enum Step {
    ClickLabel(String),
    Click(Pos2),
    RightClick(Pos2),
    DoubleClick(Pos2),
    /// A click holding Ctrl or Shift.
    ModClick(Pos2, Modifiers),
    Hover(Pos2),
    /// From, to, and whether the button is released at the end.
    Drag(Pos2, Pos2, bool),
    Wheel(Pos2, f32),
    Key(egui::Key),
    Type(String),
    Close,
}

struct Args {
    out: PathBuf,
    size: Vec2,
    scale: f32,
    theme: ThemeChoice,
    tool: Option<Tool>,
    open: Vec<PathBuf>,
    empty: bool,
    crashed: bool,
    newer: Option<String>,
    capture_window: bool,
    steps: Vec<Step>,
    rects: Option<String>,
    objects: bool,
    edit_text: bool,
    grab_text: bool,
    redacting: Option<String>,
}

fn parse_pair(s: &str, sep: char) -> Result<(f32, f32)> {
    let (a, b) = s
        .split_once(sep)
        .ok_or_else(|| format!("expected A{sep}B, got `{s}`"))?;
    Ok((a.trim().parse()?, b.trim().parse()?))
}

fn parse_tool(name: &str) -> Result<Tool> {
    let key = |s: &str| s.to_lowercase().replace([' ', '-', '_'], "");
    Tool::ALL
        .into_iter()
        .find(|t| key(t.name()) == key(name))
        .ok_or_else(|| {
            let names: Vec<_> = Tool::ALL.iter().map(Tool::name).collect();
            format!("unknown tool `{name}`; one of: {}", names.join(", ")).into()
        })
}

fn parse_args() -> Result<Args> {
    let mut a = Args {
        out: PathBuf::from("target/check/ui.png"),
        size: Vec2::new(1360.0, 860.0),
        scale: 1.0,
        theme: ThemeChoice::Light,
        tool: None,
        open: Vec::new(),
        empty: false,
        crashed: false,
        newer: None,
        capture_window: false,
        steps: Vec::new(),
        rects: None,
        objects: false,
        edit_text: false,
        grab_text: false,
        redacting: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        if flag == "--empty" {
            a.empty = true;
            continue;
        }
        if flag == "--crashed" {
            a.crashed = true;
            continue;
        }
        if flag == "--capture-window" {
            a.capture_window = true;
            continue;
        }
        if flag == "--close" {
            a.steps.push(Step::Close);
            continue;
        }
        if flag == "--edit-text" {
            a.edit_text = true;
            continue;
        }
        if flag == "--grab-text" {
            a.grab_text = true;
            continue;
        }
        if flag == "--objects" {
            a.objects = true;
            continue;
        }
        let value = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let point = |v: &str| parse_pair(v, ',').map(|(x, y)| Pos2::new(x, y));
        match flag.as_str() {
            "--out" => a.out = PathBuf::from(value),
            "--size" => {
                let (w, h) = parse_pair(&value, 'x')?;
                a.size = Vec2::new(w, h);
            }
            "--scale" => a.scale = value.parse()?,
            "--newer" => a.newer = Some(value),
            "--theme" => {
                a.theme = match value.as_str() {
                    "light" => ThemeChoice::Light,
                    "dark" => ThemeChoice::Dark,
                    "system" => ThemeChoice::System,
                    _ => return Err(format!("unknown theme `{value}`").into()),
                }
            }
            "--tool" => a.tool = Some(parse_tool(&value)?),
            "--open" => a.open.push(PathBuf::from(value)),
            "--wheel" => {
                let (at, dy) = value
                    .split_once(':')
                    .ok_or_else(|| format!("expected X,Y:DY, got `{value}`"))?;
                let dy = dy.parse().map_err(|_| format!("bad wheel amount `{dy}`"))?;
                a.steps.push(Step::Wheel(point(at)?, dy));
            }
            "--click-label" => a.steps.push(Step::ClickLabel(value)),
            "--click" => a.steps.push(Step::Click(point(&value)?)),
            "--double-click" => a.steps.push(Step::DoubleClick(point(&value)?)),
            "--ctrl-click" => a
                .steps
                .push(Step::ModClick(point(&value)?, Modifiers::COMMAND)),
            "--shift-click" => a
                .steps
                .push(Step::ModClick(point(&value)?, Modifiers::SHIFT)),
            "--key" => {
                let key = egui::Key::from_name(&value);
                a.steps.push(Step::Key(
                    key.ok_or_else(|| format!("unknown key `{value}`"))?,
                ));
            }
            "--type" => a.steps.push(Step::Type(value)),
            "--right-click" => a.steps.push(Step::RightClick(point(&value)?)),
            "--hover" => a.steps.push(Step::Hover(point(&value)?)),
            "--drag" | "--hold" => {
                let (from, to) = value
                    .split_once(':')
                    .ok_or_else(|| format!("expected X1,Y1:X2,Y2, got `{value}`"))?;
                let release = flag == "--drag";
                a.steps.push(Step::Drag(point(from)?, point(to)?, release));
            }
            "--rects" => a.rects = Some(value),
            "--redacting" => a.redacting = Some(value),
            _ => {
                return Err(format!("unknown option `{flag}` (see the top of snapshot.rs)").into());
            }
        }
    }
    Ok(a)
}

/// A neutral stand-in for a screen capture, with one of the common annotations each.
fn demo_document() -> Document {
    let base = image::RgbaImage::from_fn(900, 560, |x, y| {
        let stripe = ((x / 40 + y / 40) % 2) as u8;
        image::Rgba([232 - stripe * 26, 237 - stripe * 18, 245 - stripe * 10, 255])
    });
    let mut d = Document::new(base);
    d.add(
        ObjectKind::Arrow {
            a: Pt::new(80.0, 90.0),
            b: Pt::new(300.0, 200.0),
        },
        Tool::Arrow.default_style(),
    );
    d.add(
        ObjectKind::Shape {
            rect: Rect::from_xywh(360.0, 70.0, 200.0, 120.0),
        },
        Tool::Shape.default_style(),
    );
    d.add(
        ObjectKind::Callout {
            rect: Rect::from_xywh(520.0, 280.0, 240.0, 100.0),
            tail: Pt::new(460.0, 440.0),
            text: "Click here".into(),
            extra_tails: Vec::new(),
        },
        Tool::Callout.default_style(),
    );
    d.add(
        ObjectKind::Text {
            rect: Rect::from_xywh(80.0, 300.0, 280.0, 80.0),
            text: "Hello Peekture".into(),
        },
        Tool::Text.default_style(),
    );
    for (i, x) in [100.0, 170.0, 240.0].into_iter().enumerate() {
        d.add(
            ObjectKind::Step {
                center: Pt::new(x, 470.0),
                number: i as u32 + 1,
                turn: peekture_doc::Object::STEP_TURN,
                stretch: None,
            },
            Tool::Step.default_style(),
        );
    }
    d
}

/// The text in `image`, read with the models in the folder `dir`.
fn read_text(dir: &str, image: &image::RgbaImage) -> Result<Vec<peekture_ocr::TextLine>> {
    let models = peekture_ocr::ModelDirs {
        shipped: None,
        downloaded: dir.into(),
    };
    if !models.present() {
        return Err(format!("no text recognition models in {dir}").into());
    }
    let engine = peekture_ocr::OcrEngine::load(&models)?;
    let lines = peekture_ocr::Lines::All;
    let go_on = &mut |_| std::ops::ControlFlow::Continue(());
    Ok(engine.recognize_watched(image, lines, go_on)?)
}

/// Lines of text for Smart Redact, as if they stood on the demo document.
fn sample_text() -> Vec<peekture_ocr::TextLine> {
    let line = |text: &str, x: f32, y: f32| {
        let rect = Rect::from_xywh(x, y, 9.0 * text.len() as f32, 18.0);
        peekture_ocr::TextLine {
            text: text.into(),
            rect,
            words: vec![peekture_ocr::Word {
                text: text.into(),
                rect,
            }],
        }
    };
    vec![
        line("jane@example.org", 600.0, 60.0),
        line("555-123-4567", 600.0, 100.0),
        line("555-987-6543", 600.0, 140.0),
        line("Hauptstraße 5", 600.0, 180.0),
        line("www.example.com", 100.0, 400.0),
        line("Hello", 90.0, 310.0),
    ]
}

fn click(harness: &Harness<'_, PeektureApp>, pos: Pos2, button: PointerButton) {
    click_with(harness, pos, button, Modifiers::NONE);
}

fn click_with(
    harness: &Harness<'_, PeektureApp>,
    pos: Pos2,
    button: PointerButton,
    modifiers: Modifiers,
) {
    harness.hover_at(pos);
    for pressed in [true, false] {
        harness.event(Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        });
    }
}

fn run_step(harness: &mut Harness<'_, PeektureApp>, step: &Step) -> Result<()> {
    match step {
        Step::ClickLabel(label) => {
            let node = harness
                .query_all_by_label(label)
                .next()
                .ok_or_else(|| format!("no widget labelled `{label}` (try --rects \"\")"))?;
            node.click();
        }
        Step::Click(p) => click(harness, *p, PointerButton::Primary),
        Step::RightClick(p) => click(harness, *p, PointerButton::Secondary),
        Step::DoubleClick(pos) => {
            let pos = *pos;
            harness.event(Event::PointerMoved(pos));
            harness.step();
            for pressed in [true, false, true, false] {
                harness.input_mut().events.push(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
            }
        }
        Step::ModClick(p, m) => click_with(harness, *p, PointerButton::Primary, *m),
        Step::Key(key) => harness.key_press(*key),
        Step::Type(text) => harness.event(Event::Text(text.clone())),
        Step::Hover(p) => harness.hover_at(*p),
        Step::Wheel(p, dy) => {
            harness.hover_at(*p);
            harness.event(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, *dy),
                phase: egui::TouchPhase::Move,
                modifiers: Modifiers::NONE,
            });
        }
        Step::Close => {
            let events = &mut harness
                .input_mut()
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .events;
            events.push(egui::ViewportEvent::Close);
            harness.step();
            harness
                .input_mut()
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .events
                .clear();
        }
        Step::Drag(from, to, release) => {
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            harness.hover_at(*from);
            harness.run_steps(1);
            harness.event(button(*from, true));
            harness.run_steps(1);
            // Through the midpoint, as a real drag arrives in several moves.
            for pos in [from.lerp(*to, 0.5), *to] {
                harness.hover_at(pos);
                harness.run_steps(1);
            }
            if *release {
                harness.event(button(*to, false));
            }
        }
    }
    harness.run_steps(SETTLE_FRAMES);
    Ok(())
}

fn print_rects(harness: &Harness<'_, PeektureApp>, contains: &str, scale: f32) {
    // Plain labels expose their text as the value, so match on either.
    for node in harness.query_all_by_label_contains("") {
        let n = node.accesskit_node();
        let text = n
            .label()
            .filter(|l| !l.is_empty())
            .or_else(|| n.value())
            .unwrap_or_default();
        let Some(b) = n.bounding_box().filter(|_| text.contains(contains)) else {
            continue;
        };
        let s = f64::from(scale);
        println!(
            "{:?}\t{text:?}\tx={:.1} y={:.1} w={:.1} h={:.1}",
            n.role(),
            b.x0 / s,
            b.y0 / s,
            (b.x1 - b.x0) / s,
            (b.y1 - b.y0) / s,
        );
    }
}

fn run(args: &Args) -> Result<()> {
    let data = std::env::temp_dir().join(format!("peekture-snapshot-{}", std::process::id()));
    std::fs::create_dir_all(&data)?;
    let paths = Paths {
        root: data.clone(),
        portable: true,
    };
    if args.crashed {
        plant_crashed_session(&data)?;
    }
    let open = args.open.clone();

    let mut harness = Harness::builder()
        .with_size(args.size)
        .with_pixels_per_point(args.scale)
        .wgpu()
        .build_eframe(|cc| PeektureApp::with_paths(cc, None, open, paths));
    {
        let app = harness.state_mut();
        app.disable_native_ui();
        if args.newer.is_some() {
            app.show_as_updatable();
        }
        let settings = app.settings_mut();
        settings.theme = args.theme;
        settings.newest_version = args.newer.clone();
        if args.capture_window {
            app.show_capture_window();
        }
        let editor = app.editor_mut();
        if args.open.is_empty() && !args.empty {
            editor.open(demo_document(), None);
            if let Some(t) = editor.tab_mut() {
                t.mark_saved();
            }
        }
        if let Some(tool) = args.tool {
            editor.tool = tool;
        }
        if let Some(at) = &args.redacting {
            use peekture_ocr::Step;
            let (done, total) = (12_400_000, 31_190_469);
            match at.as_str() {
                "download" => editor.show_redact_at(Step::Downloading { done, total }, true),
                "find" => editor.show_redact_at(Step::Finding, true),
                "read" => editor.show_redact_at(
                    Step::Reading {
                        line: 12,
                        lines: 40,
                    },
                    true,
                ),
                "done" => editor.show_redact_result("3 items redacted"),
                "failed" => editor.show_redact_result(
                    "Could not download the text recognition. Check the internet connection.",
                ),
                "panel" => editor.redact_lines(sample_text(), "Hello, a long custom word"),
                "nothing" => editor.redact_lines(sample_text().split_off(5), ""),
                dir if std::path::Path::new(dir).is_dir() => {
                    let image = editor.doc().map(|d| (*d.base).clone());
                    let lines = read_text(dir, &image.ok_or("no image is open")?)?;
                    editor.redact_lines(lines, "");
                }
                _ => return Err(format!("unknown step `{at}`").into()),
            }
        }
        if args.grab_text {
            editor.show_grab_text_result(
                "Invoice 2026-104\nTotal: 128.40 EUR\nThank you for your order.",
            );
        }
    }
    harness.run_steps(SETTLE_FRAMES);
    for step in &args.steps {
        run_step(&mut harness, step)?;
    }
    if args.edit_text {
        let editor = harness.state_mut().editor_mut();
        let id = editor
            .doc()
            .and_then(|d| d.objects.iter().find(|o| o.text().is_some()).map(|o| o.id));
        if let Some(id) = id {
            editor.begin_text_edit(id);
        }
        harness.run_steps(SETTLE_FRAMES);
    }
    // Thumbnails are made on a worker thread: shown once it is done.
    if let Some(t) = harness.state().editor().started_thumbnailer() {
        t.wait_idle(std::time::Duration::from_secs(30));
        harness.run_steps(SETTLE_FRAMES);
    }

    let image = harness.render()?;
    if let Some(dir) = args.out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    image.save(&args.out)?;
    eprintln!(
        "{} ({}x{} px)",
        args.out.display(),
        image.width(),
        image.height()
    );
    if let Some(contains) = &args.rects {
        print_rects(&harness, contains, args.scale);
    }
    if args.objects
        && let Some(doc) = harness.state_mut().editor_mut().doc()
    {
        println!("document {}x{}", doc.width(), doc.height());
        for o in &doc.objects {
            println!("{:?}", o.kind);
        }
    }
    drop(harness);
    let _ = std::fs::remove_dir_all(&data);
    Ok(())
}

fn main() {
    if let Err(e) = parse_args().and_then(|args| run(&args)) {
        eprintln!("snapshot: {e}");
        std::process::exit(1);
    }
}

/// A session folder as a crash leaves it: two captures with unsaved changes.
fn plant_crashed_session(data: &std::path::Path) -> Result<()> {
    let dir = data.join("recovery").join("1-1");
    std::fs::create_dir_all(&dir)?;
    let rows = [
        (1, "Login screen", "null"),
        (2, "Invoice", r#""C:/Users/me/Pictures/Invoice.png""#),
    ];
    for (id, title, path) in rows {
        let doc = Document::new(image::RgbaImage::from_pixel(
            320,
            200,
            image::Rgba([90, 140, 200, 255]),
        ));
        peekture_io::save(&doc, &dir.join(format!("{id}.peekture")))?;
        std::fs::write(
            dir.join(format!("{id}.json")),
            format!(r#"{{"title":"{title}","path":{path},"saved":"2026-10-23 14:0{id}"}}"#),
        )?;
    }
    Ok(())
}
