//! Headless Peekture.
//!
//! ```text
//! peekture-cli capture [--fullscreen|--monitor N|--region X,Y,W,H] [--delay SECS] -o out.png|out.peekture
//! peekture-cli scroll  [--region X,Y,W,H] [--horizontal] [--max PX] [--delay SECS] -o out.png
//! peekture-cli render  in.peekture -o out.png
//! peekture-cli info    in.peekture
//! peekture-cli run     in.png [--cmd ID[=JSON]]... [-o out.png|out.peekture]
//! peekture-cli commands
//! peekture-cli control [--info control.json] METHOD [JSON]   (needs `peekture --control 0`)
//! peekture-cli monitors | windows
//! ```

use anyhow::{Context, Result, bail};
use peekture_capture::PxRect;
use peekture_doc::Document;
use std::path::PathBuf;

fn usage() -> ! {
    eprintln!(
        "usage:\n  peekture-cli capture [--fullscreen|--monitor N|--region X,Y,W,H] [--delay SECS] -o FILE\n  \
         peekture-cli scroll [--region X,Y,W,H] [--horizontal] [--max PX] [--delay SECS] -o FILE\n  \
         peekture-cli render IN.peekture -o OUT.png\n  peekture-cli info IN.peekture\n  \
         peekture-cli run IN [--cmd ID[=JSON]]... [-o OUT]\n  peekture-cli commands\n  \
         peekture-cli control [--info FILE] METHOD [JSON]\n  \
         peekture-cli monitors\n  peekture-cli windows"
    );
    std::process::exit(2)
}

fn main() -> Result<()> {
    peekture_capture::init_dpi_awareness();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else { usage() };
    let opt = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
    };
    let output = || opt("-o").map(PathBuf::from).context("missing -o FILE");

    match cmd.as_str() {
        "capture" => {
            if let Some(d) = opt("--delay") {
                let secs: f64 = d.parse().context("--delay expects seconds")?;
                std::thread::sleep(std::time::Duration::from_secs_f64(secs));
            }
            let shot = peekture_capture::capture_desktop(None)?;
            let img = if let Some(r) = opt("--region") {
                let v: Vec<i64> = r
                    .split(',')
                    .map(|s| s.trim().parse())
                    .collect::<Result<_, _>>()?;
                let [x, y, w, h] = v[..] else {
                    bail!("--region expects X,Y,W,H")
                };
                shot.crop(PxRect {
                    x: x as i32,
                    y: y as i32,
                    width: w as u32,
                    height: h as u32,
                })
                .context("region is outside the desktop")?
            } else if let Some(n) = opt("--monitor") {
                let n: usize = n.parse()?;
                let m = shot.monitors.get(n).context("no such monitor")?;
                shot.crop(m.rect).context("monitor outside desktop")?
            } else if args.iter().any(|a| a == "--all") {
                shot.image.clone()
            } else {
                // --fullscreen (default): the monitor under the cursor.
                let m = shot.active_monitor().context("no monitor")?;
                shot.crop(m.rect).context("monitor outside desktop")?
            };
            let out = output()?;
            if peekture_io::is_peekture(&out) {
                let mut doc = Document::new(img);
                doc.meta.captured_at = None;
                peekture_io::save(&doc, &out)?;
            } else {
                peekture_io::write_image(&img, &out)?;
            }
            println!("{}", out.display());
        }
        "scroll" => {
            // Automatic scrolling capture of a region (default: the window
            // under the cursor). The cursor is moved to the region centre.
            if let Some(d) = opt("--delay") {
                let secs: f64 = d.parse().context("--delay expects seconds")?;
                std::thread::sleep(std::time::Duration::from_secs_f64(secs));
            }
            let rect = if let Some(r) = opt("--region") {
                let v: Vec<i64> = r
                    .split(',')
                    .map(|s| s.trim().parse())
                    .collect::<Result<_, _>>()?;
                let [x, y, w, h] = v[..] else {
                    bail!("--region expects X,Y,W,H")
                };
                PxRect {
                    x: x as i32,
                    y: y as i32,
                    width: w as u32,
                    height: h as u32,
                }
            } else {
                let (cx, cy) = peekture_capture::cursor_position().context("no cursor position")?;
                let w = peekture_capture::windows(None)
                    .into_iter()
                    .find(|w| w.rect.contains(cx, cy));
                let w = w.context("no window under the cursor")?;
                eprintln!("window: {}", w.title);
                w.rect
            };
            let horizontal = args.iter().any(|a| a == "--horizontal");
            let mut opts = peekture_engine::stitch::AutoScrollOptions::default();
            if horizontal {
                opts.stitch.direction = peekture_engine::stitch::Direction::Horizontal;
            }
            if let Some(m) = opt("--max") {
                opts.stitch.max_length = m.parse().context("--max expects pixels")?;
            }
            // On the scrollbar strip, so hover effects stay out of the frames.
            let (cx, cy) = if horizontal {
                (
                    rect.x + rect.width as i32 / 2,
                    rect.y + rect.height as i32 - 12.min(rect.height as i32 / 2),
                )
            } else {
                (
                    rect.x + rect.width as i32 - 12.min(rect.width as i32 / 2),
                    rect.y + rect.height as i32 / 2,
                )
            };
            let restore = peekture_capture::cursor_position();
            let result = peekture_engine::stitch::auto_scroll(
                || peekture_capture::capture_region(rect),
                |n| {
                    if let Err(e) = peekture_capture::scroll_at(cx, cy, n, horizontal) {
                        eprintln!("scroll failed: {e}");
                    }
                },
                std::thread::sleep,
                |p| {
                    eprintln!("frames {} -> {}x{}", p.frames, p.width, p.height);
                    peekture_engine::stitch::Control::Continue
                },
                opts,
            );
            if let Some((x, y)) = restore {
                peekture_capture::set_cursor_position(x, y);
            }
            let (img, end) = result?.context("cancelled")?;
            eprintln!("ended: {end:?}");
            let out = output()?;
            peekture_io::write_image(&img, &out)?;
            println!("{} ({}x{})", out.display(), img.width(), img.height());
        }
        "render" => {
            let input = args.get(1).map(PathBuf::from).unwrap_or_else(|| usage());
            let doc = peekture_io::open(&input)?;
            let out = output()?;
            peekture_io::export(&doc, &out)?;
            println!("{}", out.display());
        }
        "commands" => {
            for c in peekture_engine::commands::specs() {
                let keys = c.keys.join(", ");
                println!("{:<22} {:<20} {:<14} {}", c.id, c.label, keys, c.params);
            }
        }
        "run" => {
            // run IN [--cmd ID[=JSON]]... [-o OUT]: each result is printed as one JSON line.
            let input = args.get(1).map(PathBuf::from).unwrap_or_else(|| usage());
            let mut doc = peekture_io::open(&input)?;
            let mut history = peekture_engine::History::default();
            let (mut selection, mut whole) = (Vec::new(), false);
            let cmds = args
                .iter()
                .zip(args.iter().skip(1))
                .filter(|(flag, _)| *flag == "--cmd")
                .map(|(_, c)| c);
            for c in cmds {
                let (id, params) = match c.split_once('=') {
                    Some((id, json)) => (
                        id,
                        serde_json::from_str(json).with_context(|| format!("{id}: bad JSON"))?,
                    ),
                    None => (c.as_str(), serde_json::Value::Null),
                };
                let mut s = peekture_engine::Session::new(&mut doc, &mut history, selection);
                s.whole = whole;
                let out = peekture_engine::commands::execute_id(&mut s, id, &params);
                (selection, whole) = (s.selection, s.whole);
                let out = out.map_err(|e| anyhow::anyhow!("{id}: {e}"))?;
                println!("{}", serde_json::json!({ "command": id, "result": out }));
            }
            if let Some(out) = opt("-o").map(PathBuf::from) {
                if peekture_io::is_peekture(&out) {
                    peekture_io::save(&doc, &out)?;
                } else {
                    peekture_io::export(&doc, &out)?;
                }
                eprintln!("{}", out.display());
            }
        }
        "control" => {
            // control [--info FILE] METHOD [JSON]: one request to the running app.
            let info = opt("--info")
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir().join("control.json"));
            let mut rest = Vec::new();
            let mut it = args.iter().skip(1);
            while let Some(a) = it.next() {
                if a == "--info" {
                    it.next();
                } else {
                    rest.push(a.as_str());
                }
            }
            let method = rest.first().copied().unwrap_or_else(|| usage());
            let params: serde_json::Value = match rest.get(1) {
                Some(json) => serde_json::from_str(json).context("bad JSON parameters")?,
                None => serde_json::Value::Null,
            };
            let reply = control_request(&info, method, params)?;
            if reply.get("ok") == Some(&serde_json::Value::Bool(true)) {
                let result = reply.get("result").unwrap_or(&serde_json::Value::Null);
                println!("{}", serde_json::to_string_pretty(result)?);
            } else {
                let error = reply.get("error").and_then(serde_json::Value::as_str);
                bail!("{}", error.unwrap_or("request failed"));
            }
        }
        "info" => {
            let input = args.get(1).map(PathBuf::from).unwrap_or_else(|| usage());
            let doc = peekture_io::open(&input)?;
            println!("size: {}x{}", doc.width(), doc.height());
            println!("objects: {}", doc.objects.len());
            for o in &doc.objects {
                println!("  #{} {}", o.id, o.kind.name());
            }
            println!(
                "effects: {:?}",
                doc.effects.iter().map(|e| e.name()).collect::<Vec<_>>()
            );
        }
        "icon" => {
            let out = output()?;
            let icon = if args.iter().any(|a| a == "--capture") {
                peekture_render::AppIcon::Capture
            } else {
                peekture_render::AppIcon::Editor
            };
            std::fs::write(&out, peekture_render::app_icon_ico(icon)?)?;
            println!("{}", out.display());
        }
        "installer-picture" => {
            use peekture_render::InstallerPicture;
            let out = output()?;
            let picture = match args.get(1).map(String::as_str) {
                Some("setup") => InstallerPicture::Setup,
                Some("page") => InstallerPicture::Page,
                Some("banner") => InstallerPicture::Banner,
                _ => usage(),
            };
            let picture = peekture_render::installer_picture(picture);
            if out.extension().is_some_and(|e| e == "jpg") {
                let file = std::fs::File::create(&out)?;
                image::codecs::jpeg::JpegEncoder::new_with_quality(file, 95)
                    .encode_image(&picture)?;
            } else {
                picture.save(&out)?;
            }
            println!("{}", out.display());
        }
        "quickstyles" => {
            // Contact sheet of the built-in Quick Styles (visual check).
            use peekture_doc::{ObjectKind as K, Pt, Rect};
            use peekture_engine::Tool as T;
            let tools = [T::Arrow, T::Shape, T::Callout, T::Step, T::Text];
            let (cw, ch, cols) = (120.0_f32, 80.0_f32, 4usize);
            let rows: usize = tools
                .iter()
                .map(|t| t.quick_styles().len().div_ceil(cols))
                .sum();
            let mut doc = Document::new(image::RgbaImage::from_pixel(
                (cw * cols as f32) as u32,
                (ch * rows as f32) as u32,
                image::Rgba([235, 236, 240, 255]),
            ));
            let mut row = 0usize;
            for t in tools {
                for (i, s) in t.quick_styles().into_iter().enumerate() {
                    let (x, y) = ((i % cols) as f32 * cw, (row + i / cols) as f32 * ch);
                    let r = Rect::from_xywh(x + 20.0, y + 14.0, cw - 40.0, ch - 34.0);
                    let kind = match t {
                        T::Arrow => K::Arrow {
                            a: Pt::new(x + 15.0, y + ch - 15.0),
                            b: Pt::new(x + cw - 15.0, y + 15.0),
                        },
                        T::Shape => K::Shape { rect: r },
                        T::Callout if s.callout.tail() == peekture_doc::CalloutTail::Direction => {
                            K::Callout {
                                rect: Rect::from_xywh(x + 12.0, y + 14.0, cw - 24.0, ch - 34.0),
                                tail: Pt::new(x + cw - 5.0, y + ch * 0.5),
                                text: "A".into(),
                                extra_tails: Vec::new(),
                            }
                        }
                        T::Callout => K::Callout {
                            rect: Rect::from_xywh(x + 20.0, y + 6.0, cw - 40.0, ch * 0.5),
                            tail: Pt::new(x + 28.0, y + ch - 6.0),
                            text: "A".into(),
                            extra_tails: Vec::new(),
                        },
                        T::Step => K::Step {
                            center: Pt::new(x + cw / 2.0, y + ch / 2.0),
                            number: i as u32 + 1,
                            turn: peekture_doc::Object::STEP_TURN,
                            stretch: None,
                        },
                        _ => K::Text {
                            rect: r,
                            text: "Text".into(),
                        },
                    };
                    doc.add(
                        kind,
                        peekture_doc::Style {
                            width: s.width.min(6.0),
                            font_size: s.font_size.min(20.0),
                            ..s
                        },
                    );
                }
                row += t.quick_styles().len().div_ceil(cols);
            }
            let out = output()?;
            peekture_io::export(&doc, &out)?;
            println!("{}", out.display());
        }
        "bench" => {
            // Interactive-render benchmark: many callouts/arrows, one being dragged.
            use peekture_doc::{ObjectKind as K, Pt, Rect};
            use peekture_engine::Tool as T;
            let mut doc = Document::new(image::RgbaImage::from_pixel(
                1920,
                1080,
                image::Rgba([240, 240, 240, 255]),
            ));
            for i in 0..30 {
                let (x, y) = (40.0 + (i % 6) as f32 * 300.0, 40.0 + (i / 6) as f32 * 200.0);
                doc.add(
                    K::Callout {
                        rect: Rect::from_xywh(x, y, 180.0, 70.0),
                        tail: Pt::new(x + 20.0, y + 140.0),
                        text: format!("Callout {i}"),
                        extra_tails: Vec::new(),
                    },
                    T::Callout.default_style(),
                );
                doc.add(
                    K::Arrow {
                        a: Pt::new(x, y + 180.0),
                        b: Pt::new(x + 200.0, y + 100.0),
                    },
                    T::Arrow.default_style(),
                );
            }
            let moving = doc.objects.first().context("bench document is empty")?.id;
            let opts = peekture_render::RenderOptions::default();
            let frames = 20;
            let t = std::time::Instant::now();
            for _ in 0..frames {
                if let Some(o) = doc.get_mut(moving) {
                    o.translate(Pt::new(1.0, 0.0));
                }
                let _ = peekture_render::render(&doc, &opts);
            }
            let uncached = t.elapsed().as_secs_f64() * 1000.0 / frames as f64;
            let mut cache = peekture_render::RenderCache::new();
            let _ = cache.render_display(&doc, &opts); // warm-up
            let t = std::time::Instant::now();
            for _ in 0..frames {
                if let Some(o) = doc.get_mut(moving) {
                    o.translate(Pt::new(1.0, 0.0));
                }
                let _ = cache.render_display(&doc, &opts);
            }
            let cached = t.elapsed().as_secs_f64() * 1000.0 / frames as f64;
            println!(
                "60 objects on 1920x1080, per frame: uncached {uncached:.1} ms, cached {cached:.1} ms"
            );
        }
        "demo" => {
            let doc = demo_document();
            let out = output()?;
            if peekture_io::is_peekture(&out) {
                peekture_io::save(&doc, &out)?;
            } else {
                peekture_io::export(&doc, &out)?;
            }
            println!("{}", out.display());
        }
        "monitors" => {
            for (i, m) in peekture_capture::monitors()?.iter().enumerate() {
                println!(
                    "{i}: {} {}x{} at {},{} scale {}{}",
                    m.name,
                    m.rect.width,
                    m.rect.height,
                    m.rect.x,
                    m.rect.y,
                    m.scale,
                    if m.primary { " (primary)" } else { "" }
                );
            }
        }
        "windows" => {
            for w in peekture_capture::windows(None) {
                println!(
                    "{:>5},{:<5} {:>5}x{:<5} [{}] {}",
                    w.rect.x, w.rect.y, w.rect.width, w.rect.height, w.app, w.title
                );
            }
        }
        _ => usage(),
    }
    Ok(())
}

/// Peekture's data folder, found as the app finds it
/// (`peekture_ui::Paths::detect`): `data` next to the program in portable
/// mode, else the user's application data.
fn data_dir() -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
    if let Some(dir) = exe_dir.filter(|d| d.join("portable.txt").exists()) {
        return dir.join("data");
    }
    directories::ProjectDirs::from("app", "Peekture", "Peekture")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("peekture-data"))
}

/// Send one request over the control channel described by `info`
/// (`control.json`, written by `peekture --control PORT`).
fn control_request(
    info: &std::path::Path,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value> {
    use std::io::{BufRead, BufReader, Write};
    let text = std::fs::read_to_string(info).with_context(|| {
        format!(
            "{} not found: start Peekture with --control 0",
            info.display()
        )
    })?;
    let info: serde_json::Value = serde_json::from_str(&text)?;
    let port = info
        .get("port")
        .and_then(serde_json::Value::as_u64)
        .context("control.json has no port")?;
    let token = info
        .get("token")
        .and_then(serde_json::Value::as_str)
        .context("control.json has no token")?;
    let port = u16::try_from(port)?;
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))
        .context("Peekture is not listening (did it exit?)")?;
    let mut lines = BufReader::new(stream.try_clone()?);
    let mut exchange = |req: serde_json::Value| -> Result<serde_json::Value> {
        writeln!(stream, "{req}")?;
        let mut line = String::new();
        if lines.read_line(&mut line)? == 0 {
            bail!("Peekture closed the connection");
        }
        Ok(serde_json::from_str(&line)?)
    };
    let auth = exchange(serde_json::json!({
        "id": 0, "method": "auth", "params": { "token": token }
    }))?;
    if auth.get("ok") != Some(&serde_json::Value::Bool(true)) {
        bail!("authentication failed: control.json is stale?");
    }
    exchange(serde_json::json!({ "id": 1, "method": method, "params": params }))
}

/// A document exercising every annotation type and a few effects
/// (used for visual regression checks).
fn demo_document() -> Document {
    use peekture_doc::{
        BlurMode, Color, Effect, ObjectKind as K, Pt, Rect, ShapeKind, StampKind, Style,
    };
    let base = image::RgbaImage::from_fn(900, 600, |x, y| {
        let stripe = ((x / 40 + y / 40) % 2) as u8;
        image::Rgba([230 - stripe * 30, 236 - stripe * 20, 245 - stripe * 10, 255])
    });
    let mut d = Document::new(base);
    let tool = peekture_engine::Tool::default_style;
    use peekture_engine::Tool as T;
    d.add(
        K::Arrow {
            a: Pt::new(40.0, 40.0),
            b: Pt::new(260.0, 160.0),
        },
        tool(&T::Arrow),
    );
    d.add(
        K::Line {
            a: Pt::new(40.0, 200.0),
            b: Pt::new(260.0, 200.0),
        },
        Style {
            dashed: true,
            ..tool(&T::Line)
        },
    );
    d.add(
        K::Shape {
            rect: Rect::from_xywh(300.0, 30.0, 180.0, 110.0),
        },
        tool(&T::Shape),
    );
    d.add(
        K::Shape {
            rect: Rect::from_xywh(520.0, 30.0, 150.0, 110.0),
        },
        Style {
            shape: ShapeKind::Ellipse,
            fill: Color::BLUE.with_alpha(90),
            stroke: Color::BLUE,
            ..tool(&T::Shape)
        },
    );
    d.add(
        K::Text {
            rect: Rect::from_xywh(40.0, 230.0, 260.0, 80.0),
            text: "Hello Peekture".into(),
        },
        tool(&T::Text),
    );
    d.add(
        K::Callout {
            rect: Rect::from_xywh(330.0, 200.0, 220.0, 90.0),
            tail: Pt::new(300.0, 340.0),
            text: "Click here".into(),
            extra_tails: vec![Pt::new(470.0, 360.0), Pt::new(590.0, 300.0)],
        },
        Style {
            pointer: peekture_doc::PointerStyle::Arrow,
            ..tool(&T::Callout)
        },
    );
    for (i, x) in [600.0, 660.0, 720.0].iter().enumerate() {
        d.add(
            K::Step {
                center: Pt::new(*x, 230.0),
                number: i as u32 + 1,
                turn: peekture_doc::Object::STEP_TURN,
                stretch: None,
            },
            tool(&T::Step),
        );
    }
    for (i, k) in StampKind::ALL.iter().enumerate() {
        let r = Rect::from_xywh(40.0 + i as f32 * 70.0, 360.0, 56.0, 56.0);
        d.add(
            K::Stamp { rect: r },
            Style {
                stamp: *k,
                ..tool(&T::Stamp)
            },
        );
    }
    d.add(
        K::Pen {
            points: (0..30)
                .map(|i| {
                    Pt::new(
                        600.0 + i as f32 * 8.0,
                        330.0 + (i as f32 * 0.6).sin() * 30.0,
                    )
                })
                .collect(),
        },
        tool(&T::Pen),
    );
    d.add(
        K::Highlight {
            points: vec![Pt::new(40.0, 460.0), Pt::new(400.0, 460.0)],
        },
        tool(&T::Highlight),
    );
    d.add(
        K::Blur {
            rect: Rect::from_xywh(440.0, 430.0, 120.0, 70.0),
        },
        Style {
            blur: BlurMode::Pixelate,
            ..tool(&T::Blur)
        },
    );
    d.add(
        K::Magnify {
            rect: Rect::from_xywh(600.0, 420.0, 140.0, 140.0),
            source: None,
        },
        tool(&T::Magnify),
    );
    d.add(
        K::Spotlight {
            rect: Rect::from_xywh(20.0, 20.0, 860.0, 560.0),
            corners: Vec::new(),
        },
        Style {
            dim: 0.25,
            ..tool(&T::Spotlight)
        },
    );
    d.corner_radius = 16.0;
    d.effects.push(Effect::Border {
        width: 4.0,
        color: Color::rgb(60, 60, 60),
    });
    d.effects.push(Effect::Shadow {
        offset: 8.0,
        blur: 14.0,
        color: Color::rgba(0, 0, 0, 140),
    });
    d
}
