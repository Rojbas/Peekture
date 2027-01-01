// Test code: unwrap and panic are how a test fails.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The whole window, frame by frame: every menu, every tool's properties and
//! every dialog draws in both themes at 100 % and 150 % without a caught
//! panic ("… failed (…)" in the status bar) or an escaped one.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use peekture_engine::Tool;
use peekture_ui::theme::ThemeChoice;
use peekture_ui::{Paths, PeektureApp, catalogue};
use serde_json::json;
use std::path::PathBuf;

struct Rig {
    harness: Harness<'static, PeektureApp>,
    data: PathBuf,
}

impl Rig {
    fn new(name: &str, dark: bool, scale: f32) -> Self {
        let data =
            std::env::temp_dir().join(format!("peekture-smoke-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let paths = Paths {
            root: data.clone(),
            portable: true,
        };
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1360.0, 860.0))
            .with_pixels_per_point(scale)
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths));
        // No file pickers or Explorer windows on the desktop running the tests.
        harness.state_mut().disable_native_ui();
        // Memory unknown: what is free on this machine decides nothing here.
        harness.state_mut().editor_mut().memory = || None;
        let s = harness.state_mut().settings_mut();
        s.theme = if dark {
            ThemeChoice::Dark
        } else {
            ThemeChoice::Light
        };
        harness.run();
        let ctx = harness.ctx.clone();
        harness
            .state_mut()
            .run(
                &ctx,
                "file.newImage",
                &json!({ "width": 400, "height": 300 }),
            )
            .unwrap();
        harness.run();
        Rig { harness, data }
    }

    fn frames(&mut self, what: &str) {
        for _ in 0..3 {
            self.harness.step();
        }
        let status = self
            .harness
            .state_mut()
            .editor_mut()
            .status
            .as_ref()
            .map(|(s, _)| s.clone())
            .unwrap_or_default();
        assert!(!status.contains("failed ("), "{what}: {status}");
    }

    fn escape(&mut self) {
        self.harness.key_press(egui::Key::Escape);
        self.harness.step();
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.data).ok();
    }
}

fn each_look(f: impl Fn(&mut Rig)) {
    for (n, (dark, scale)) in [(false, 1.0), (true, 1.0), (false, 1.5), (true, 1.5)]
        .into_iter()
        .enumerate()
    {
        let mut rig = Rig::new(&format!("look{n}"), dark, scale);
        f(&mut rig);
    }
}

#[test]
fn every_menu_opens() {
    each_look(|rig| {
        for menu in ["File", "Edit", "Image", "Share", "View", "Help"] {
            rig.harness.get_by_label(menu).click();
            rig.frames(menu);
            rig.escape();
        }
    });
}

#[test]
fn every_tool_shows_its_properties_and_effects() {
    each_look(|rig| {
        let ctx = rig.harness.ctx.clone();
        for t in Tool::ALL.iter().filter(|t| t.implemented()) {
            let p = json!({ "tool": format!("{t:?}") });
            rig.harness
                .state_mut()
                .run(&ctx, "tool.select", &p)
                .unwrap_or_else(|e| panic!("{p}: {e}"));
            rig.frames(t.name());
        }
        for id in ["view.effects", "view.properties"] {
            rig.harness.state_mut().run(&ctx, id, &json!({})).unwrap();
            rig.frames(id);
        }
    });
}

#[test]
fn every_dialog_opens() {
    each_look(|rig| {
        let ctx = rig.harness.ctx.clone();
        for e in catalogue().iter().filter(|e| e.dialog) {
            rig.harness.state_mut().invoke(&ctx, e.id);
            rig.frames(e.id);
            rig.escape();
        }
    });
}

/// Bounding box (x0, x1, y0, y1) of the first widget whose label contains `text`.
fn span(rig: &Rig, text: &str) -> Option<(f64, f64, f64, f64)> {
    rig.harness
        .query_all_by_label_contains(text)
        .next()
        .and_then(|n| n.accesskit_node().bounding_box())
        .map(|b| (b.x0, b.x1, b.y0, b.y1))
}

#[test]
fn small_windows_keep_tool_properties_and_a_tidy_status_bar() {
    for scale in [1.0, 1.25, 1.5, 1.75] {
        let mut rig = Rig::new(&format!("small-{scale}"), false, scale);
        // Short: Quick Styles shrink, Tool Properties stays.
        rig.harness.set_size(egui::vec2(1200.0, 640.0));
        rig.frames("short window");
        assert!(span(&rig, "Select All (Arrow)").is_some(), "{scale}");
        // Narrow: Tag and the zoom control do not overlap.
        rig.harness.set_size(egui::vec2(820.0, 640.0));
        rig.frames("narrow window");
        let tag = span(&rig, "Tag").unwrap();
        let zoom = span(&rig, "%").unwrap();
        assert!(
            tag.1 <= zoom.0,
            "{scale}: Tag {tag:?} runs into zoom {zoom:?}"
        );
    }
}

#[test]
fn the_tray_shows_the_newest_capture_first_and_the_wheel_scrolls_it() {
    let mut rig = Rig::new("tray", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    // 400 × 300 is already open; twelve more overflow the tray.
    for i in 1..=12 {
        rig.harness
            .state_mut()
            .run(
                &ctx,
                "file.newImage",
                &json!({ "width": 400 + i, "height": 300 }),
            )
            .unwrap();
    }
    rig.frames("twelve captures");
    let cell = |rig: &Rig, w: u32| span(rig, &format!("({w} × 300)"));
    let newest = cell(&rig, 412).unwrap();
    let older = cell(&rig, 411).unwrap();
    assert!(newest.0 < older.0, "newest {newest:?} right of {older:?}");
    let tray_y = (newest.2 + newest.3) / 2.0;

    // The wheel (no Shift) scrolls the strip sideways.
    rig.harness.hover_at(egui::pos2(600.0, tray_y as f32));
    rig.harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -400.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    rig.frames("wheel over the tray");
    for _ in 0..30 {
        rig.harness.step();
    }
    let moved = cell(&rig, 412).unwrap();
    assert!(
        moved.0 < newest.0 - 100.0,
        "tray did not scroll: {newest:?} → {moved:?}"
    );
}

#[test]
fn the_corner_diamond_measures_the_radius_from_the_corner() {
    let mut rig = Rig::new("diamond", false, 1.0);
    rig.frames("open");
    let d = span(&rig, "Corner radius").unwrap();
    let start = egui::pos2(((d.0 + d.1) / 2.0) as f32, ((d.2 + d.3) / 2.0) as f32);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let radius = |rig: &mut Rig| {
        rig.harness
            .state_mut()
            .editor_mut()
            .doc()
            .unwrap()
            .corner_radius
    };
    let diamond_x = |rig: &Rig| {
        let d = span(rig, "Corner radius").unwrap();
        ((d.0 + d.1) / 2.0) as f32
    };
    rig.harness.hover_at(start);
    rig.harness.step();
    rig.harness.event(button(start, true));
    rig.harness.step();
    // Out past the image's right edge: it stops on the corner, unrounded.
    for dx in [20.0, 60.0, 100.0] {
        rig.harness.hover_at(start + egui::vec2(dx, 0.0));
        rig.harness.step();
    }
    let corner = diamond_x(&rig);
    assert!(
        corner > start.x + 5.0 && corner < start.x + 30.0,
        "diamond at {corner}, rest at {}",
        start.x
    );
    assert_eq!(radius(&mut rig), 0.0);
    // Back inward: the radius is the distance from the corner.
    let zoom = rig
        .harness
        .state_mut()
        .editor_mut()
        .tab()
        .unwrap()
        .view
        .zoom;
    let to = egui::pos2(corner - 40.0, start.y);
    rig.harness.hover_at(to);
    rig.harness.step();
    assert!(
        (diamond_x(&rig) - to.x).abs() < 1.0,
        "not under the pointer"
    );
    rig.harness.event(button(to, false));
    rig.frames("released");
    let r = radius(&mut rig);
    assert!((r - 40.0 / zoom).abs() <= 1.0, "radius {r} at zoom {zoom}");
    // Dragged back past the corner it stays there, at 0.
    let at = diamond_x(&rig);
    rig.harness.hover_at(egui::pos2(at, start.y));
    rig.harness.step();
    rig.harness.event(button(egui::pos2(at, start.y), true));
    rig.harness.step();
    rig.harness.hover_at(egui::pos2(corner + 50.0, start.y));
    rig.harness.step();
    rig.harness
        .event(button(egui::pos2(corner + 50.0, start.y), false));
    rig.frames("back on the corner");
    assert_eq!(radius(&mut rig), 0.0);
    assert!((diamond_x(&rig) - corner).abs() < 1.0, "it jumped back");

    // Each drag is one "Round Corners" step (the side panel, which sees the
    // release first, named it "Change Style"), and a drag that leaves the
    // radius as it was adds none (`the_corner_diamond_measures_the_radius_from_the_corner`).
    let undo_label = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        ed.tab()
            .and_then(|t| t.history.undo_label().map(str::to_owned))
    };
    assert_eq!(undo_label(&mut rig).as_deref(), Some("Round Corners"));
    let on_corner = egui::pos2(corner, start.y);
    rig.harness.hover_at(on_corner);
    rig.harness.step();
    rig.harness.event(button(on_corner, true));
    rig.harness.step();
    rig.harness.hover_at(on_corner + egui::vec2(60.0, 0.0));
    rig.harness.step();
    rig.harness
        .event(button(on_corner + egui::vec2(60.0, 0.0), false));
    rig.frames("a drag that changes nothing");
    assert_eq!(radius(&mut rig), 0.0);
    rig.harness.state_mut().editor_mut().undo();
    rig.frames("undo");
    assert!(
        (radius(&mut rig) - r).abs() < 0.5,
        "undo took back a step that changed nothing"
    );
    assert_eq!(undo_label(&mut rig).as_deref(), Some("Round Corners"));

    // So small on screen that it could hardly be dragged from the corner, it
    // rests in from it again, at 0 all the same.
    let ed = rig.harness.state_mut().editor_mut();
    ed.tab_mut().unwrap().view.zoom = 0.2;
    rig.frames("small");
    let at = egui::pos2(diamond_x(&rig), 0.0);
    let right = screen_at(&mut rig, 400.0, 0.0);
    let at = egui::pos2(at.x, right.y);
    drag_screen(&mut rig, at, right + egui::vec2(40.0, 0.0), 0);
    assert_eq!(radius(&mut rig), 0.0);
    assert!((right.x - diamond_x(&rig) - 10.0).abs() < 1.0);
}

/// The diamond let go on the corner leaves what else starts there alone: the
/// handle of a selected object, a selection. It is on the image's corner, not
/// that of a border around it, and a click on it changes nothing.
#[test]
fn the_corner_diamond_goes_out_of_the_way() {
    use egui::vec2;
    let mut rig = Rig::new("diamond-way", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let radius = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        ed.doc().unwrap().corner_radius
    };
    let diamond_x = |rig: &Rig| span(rig, "Corner radius").map(|d| ((d.0 + d.1) / 2.0) as f32);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Shape);
    rig.frames("tool");
    let corner = screen_at(&mut rig, 400.0, 0.0);
    let rest = egui::pos2(diamond_x(&rig).unwrap(), corner.y);
    drag_screen(&mut rig, rest, rest, 2);
    assert_eq!(radius(&mut rig), 0.0, "a click");
    drag_screen(&mut rig, rest, corner + vec2(30.0, 0.0), 0);
    assert!((diamond_x(&rig).unwrap() - corner.x).abs() < 1.0);

    // An object that ends in that corner is resized by its handle there.
    let ed = rig.harness.state_mut().editor_mut();
    let rect = peekture_doc::Rect::from_xywh(300.0, 0.0, 100.0, 80.0);
    let shape = peekture_doc::ObjectKind::Shape { rect };
    let style = Tool::Shape.default_style();
    let id = ed.tab_mut().unwrap().doc.add(shape, style);
    ed.select_only(id);
    ed.touch();
    rig.frames("a shape");
    drag_screen(&mut rig, corner, corner + vec2(-40.0, 30.0), 0);
    let ed = rig.harness.state_mut().editor_mut();
    let now = ed.doc().unwrap().get(id).unwrap().bounds();
    assert!(now.max.x < 380.0 && now.min.y > 10.0, "{now:?}");
    assert_eq!(radius(&mut rig), 0.0);

    // Selection: at rest, so that a selection can start on the corner.
    rig.harness
        .state_mut()
        .editor_mut()
        .set_tool(Tool::Selection);
    rig.frames("selection");
    assert!((diamond_x(&rig).unwrap() - rest.x).abs() < 1.0);

    // With a border and a shadow around the image.
    let app = rig.harness.state_mut();
    app.editor_mut().set_tool(Tool::Move);
    let shadow = json!({ "effect": { "Shadow": {
        "offset": 8.0, "blur": 20.0, "color": { "r": 0, "g": 0, "b": 0, "a": 120 },
    } } });
    app.run(&ctx, "effects.add", &shadow).unwrap();
    rig.frames("shadow");
    let corner = screen_at(&mut rig, 400.0, 0.0);
    assert!((diamond_x(&rig).unwrap() - corner.x).abs() < 1.0);
}

/// Click the lowest widget labelled exactly `text` (the Capture Window sits
/// below the menu bar, whose "Image" menu shares a name with its tab).
fn click_lowest(rig: &mut Rig, text: &str) {
    let b = rig
        .harness
        .query_all_by_label(text)
        .filter_map(|n| n.accesskit_node().bounding_box())
        .max_by(|a, b| a.y0.total_cmp(&b.y0))
        .unwrap_or_else(|| panic!("no widget labelled {text}"));
    // Accessibility bounds are in pixels.
    let ppp = rig.harness.ctx.pixels_per_point();
    let at = egui::pos2((b.x0 + b.x1) as f32, (b.y0 + b.y1) as f32) / (2.0 * ppp);
    rig.harness.hover_at(at);
    rig.harness.step();
    rig.harness.event(egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    rig.harness.step();
    rig.harness.event(egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    rig.frames(text);
}

#[test]
fn the_capture_window_switches_tabs_resets_and_shows_its_popups() {
    use peekture_ui::settings::{CaptureMode, CaptureOptions, ShareTarget};
    for (dark, scale) in [(false, 1.0), (true, 1.5)] {
        let mut rig = Rig::new(&format!("cw-{dark}"), dark, scale);
        rig.harness.state_mut().show_capture_window();
        rig.frames("Capture Window");
        let mode = |rig: &mut Rig| rig.harness.state_mut().settings_mut().capture.mode;
        assert_eq!(mode(&mut rig), CaptureMode::AllInOne);

        // Image picks a selection; All-in-One and back keeps it.
        click_lowest(&mut rig, "Image");
        assert_eq!(mode(&mut rig), CaptureMode::Region);
        assert!(span(&rig, "Effects").is_some(), "Effects shown on Image");
        rig.harness.state_mut().settings_mut().capture.mode = CaptureMode::Window;
        click_lowest(&mut rig, "All-in-One");
        assert_eq!(mode(&mut rig), CaptureMode::AllInOne);
        click_lowest(&mut rig, "Image");
        assert_eq!(mode(&mut rig), CaptureMode::Window);

        // Reset puts everything back, keeping the Image tab.
        {
            let c = &mut rig.harness.state_mut().settings_mut().capture;
            c.share = ShareTarget::File;
            c.delay_secs = 9;
            c.copy_to_clipboard = true;
        }
        click_lowest(&mut rig, "Reset");
        let c = rig.harness.state_mut().settings_mut().capture;
        assert_eq!(
            c,
            CaptureOptions {
                mode: CaptureMode::Region,
                ..CaptureOptions::default()
            }
        );

        // Time Delay and Selection options open their popups.
        click_lowest(&mut rig, "Time Delay settings");
        assert!(span(&rig, "Schedule (Milestone 7)").is_some());
        rig.escape();
        click_lowest(&mut rig, "Selection options");
        assert!(span(&rig, "Show Magnifier").is_some());
        rig.escape();
    }
}

#[test]
fn the_crop_buttons_take_clicks_instead_of_starting_a_new_box() {
    for (button, width) in [("Crop", 200), ("Cancel", 400)] {
        let mut rig = Rig::new(&format!("crop-{button}"), false, 1.0);
        {
            let ed = rig.harness.state_mut().editor_mut();
            ed.tool = Tool::Crop;
            ed.crop = Some(peekture_doc::Rect::from_xywh(50.0, 40.0, 200.0, 150.0));
        }
        rig.frames("crop box");
        click_lowest(&mut rig, button);
        rig.frames(button);
        let w = rig.harness.state_mut().editor_mut().doc().unwrap().width();
        assert_eq!(w, width, "{button}");
        if button == "Cancel" {
            assert!(rig.harness.state_mut().editor_mut().crop.is_none());
        }
    }
}

/// Cropping, the side panel is gone (no hint, no Auto-trim: that is in the
/// Image menu) and the canvas takes its width; Effects / Properties are
/// greyed out, as in the reference app.
#[test]
fn cropping_hides_the_side_panel() {
    let mut rig = Rig::new("crop-panel", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let tool = |rig: &mut Rig, t: &str| {
        rig.harness
            .state_mut()
            .run(&ctx, "tool.select", &json!({ "tool": t }))
            .unwrap();
        rig.frames(t);
    };
    let greyed = |rig: &Rig, label: &str| {
        rig.harness
            .get_by_label(label)
            .accesskit_node()
            .is_disabled()
    };
    let canvas_width = |rig: &Rig| {
        rig.harness
            .query_all_by_label("Canvas")
            .find_map(|n| n.accesskit_node().bounding_box())
            .map(|b| b.x1 - b.x0)
            .unwrap()
    };
    tool(&mut rig, "Arrow");
    let beside_panel = canvas_width(&rig);
    tool(&mut rig, "Crop");
    let gap = canvas_width(&rig) - beside_panel;
    assert!(
        (gap - f64::from(peekture_ui::editor::panels::PANEL_WIDTH)).abs() < 1.0,
        "{gap}"
    );
    // Not the old controls, nor the description a tool without them shows.
    for text in [
        "Auto-trim",
        "Drag the blue handles",
        "Remove unwanted areas",
    ] {
        assert!(span(&rig, text).is_none(), "{text}");
    }
    for label in ["Effects", "Properties"] {
        assert!(greyed(&rig, label), "{label}");
    }
    for id in ["view.effects", "view.properties"] {
        assert!(
            rig.harness.state_mut().run(&ctx, id, &json!({})).is_err(),
            "{id}"
        );
    }
    tool(&mut rig, "Arrow");
    for label in ["Effects", "Properties"] {
        assert!(!greyed(&rig, label), "{label}");
    }
    for id in ["view.effects", "view.properties"] {
        rig.harness.state_mut().run(&ctx, id, &json!({})).unwrap();
    }
}

/// Crop and Cancel float just under the crop box, not under the image.
#[test]
fn the_crop_buttons_follow_the_crop_box() {
    let mut rig = Rig::new("crop-follow", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Crop;
    let mut at = |x: f32, y: f32, w: f32, h: f32| {
        rig.harness.state_mut().editor_mut().crop = Some(peekture_doc::Rect::from_xywh(x, y, w, h));
        rig.frames("crop box");
        rig.harness
            .query_all_by_label("Crop")
            .filter_map(|n| n.accesskit_node().bounding_box())
            .max_by(|a, b| a.y0.total_cmp(&b.y0))
            .map(|b| ((b.x0 + b.x1) / 2.0, b.y0))
            .expect("a Crop button")
    };
    let tall = at(50.0, 40.0, 200.0, 150.0);
    let short = at(50.0, 40.0, 200.0, 100.0);
    let right = at(150.0, 40.0, 200.0, 100.0);
    assert!(short.1 < tall.1, "{short:?} {tall:?}");
    assert!(right.0 > short.0, "{right:?} {short:?}");
}

/// Wherever between two pixels the pointer is, at any zoom, the crop box
/// drawn or resized runs along whole pixels, and the image gets its size: a
/// box of 250 × 200 gave 250 × 201. Past the border it stops there, and it is
/// never empty while it is held.
#[test]
fn the_crop_box_lies_on_whole_pixels() {
    for zoom in [0.7, 1.0, 1.37] {
        let mut rig = Rig::new("crop-pixels", false, 1.0);
        let ed = rig.harness.state_mut().editor_mut();
        ed.tool = Tool::Crop;
        let view = &mut ed.tab_mut().unwrap().view;
        view.fit_pending = false;
        view.zoom = zoom;
        rig.frames("zoomed");
        let crop = |rig: &mut Rig| {
            let r = rig.harness.state_mut().editor_mut().crop.unwrap();
            [r.min.x, r.min.y, r.max.x, r.max.y]
        };
        // Upwards and to the left.
        drag_doc(&mut rig, (300.4, 200.6), (100.3, 50.45));
        assert_eq!(crop(&mut rig), [100.0, 50.0, 300.0, 201.0], "{zoom}");
        // Its right side; then the top left corner.
        drag_doc(&mut rig, (300.0, 125.5), (250.3, 125.5));
        assert_eq!(crop(&mut rig), [100.0, 50.0, 250.0, 201.0], "{zoom}");
        drag_doc(&mut rig, (100.0, 50.0), (-7.3, 60.8));
        assert_eq!(crop(&mut rig), [0.0, 61.0, 250.0, 201.0], "{zoom}");
        // The right side held over the left one, at the image's border.
        let (from, to) = (
            screen_at(&mut rig, 250.0, 131.0),
            screen_at(&mut rig, 0.2, 131.0),
        );
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        rig.harness.hover_at(from);
        rig.harness.step();
        rig.harness.event(button(from, true));
        rig.harness.step();
        rig.harness.hover_at(to);
        rig.harness.step();
        assert_eq!(crop(&mut rig), [0.0, 61.0, 1.0, 201.0], "{zoom}");
        let back = screen_at(&mut rig, 180.4, 131.0);
        rig.harness.hover_at(back);
        rig.harness.step();
        rig.harness.event(button(back, false));
        rig.frames("let go");
        assert_eq!(crop(&mut rig), [0.0, 61.0, 180.0, 201.0], "{zoom}");
        rig.harness.key_press(egui::Key::Enter);
        rig.frames("cropped");
        let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
        assert_eq!((doc.width(), doc.height()), (180, 140), "{zoom}");
    }
}

/// A crop by Enter or the Crop button that may slow the computer down asks
/// first, as the `image.crop` command does: the image and its box stay until
/// Continue, which crops. Refused after all, as the memory went meanwhile,
/// the crop leaves the box and the Crop tool to try again.
#[test]
fn cropping_on_the_canvas_asks_before_slow_work() {
    fn slow() -> Option<peekture_engine::memory::MemoryStatus> {
        Some(peekture_engine::memory::MemoryStatus {
            available: 32 << 30,
            physical: 512 << 20,
            total: 8 << 30,
        })
    }
    fn low() -> Option<peekture_engine::memory::MemoryStatus> {
        slow().map(|s| peekture_engine::memory::MemoryStatus {
            available: 1 << 20,
            ..s
        })
    }
    for (how, refused) in [("Enter", false), ("Crop", false), ("Enter", true)] {
        let mut rig = Rig::new(&format!("crop-slow-{how}-{refused}"), false, 1.0);
        let ctx = rig.harness.ctx.clone();
        rig.harness
            .state_mut()
            .run(
                &ctx,
                "file.newImage",
                &json!({ "width": 4000, "height": 2500 }),
            )
            .unwrap();
        // 3600 × 2500 pixels: about 72 MB to crop, past what always goes ahead.
        let bx = peekture_doc::Rect::from_xywh(0.0, 0.0, 3600.0, 2500.0);
        {
            let ed = rig.harness.state_mut().editor_mut();
            ed.memory = slow;
            ed.tool = Tool::Crop;
            ed.crop = Some(bx);
        }
        rig.frames("crop box");
        if how == "Enter" {
            rig.harness.key_press(egui::Key::Enter);
        } else {
            click_lowest(&mut rig, "Crop");
        }
        rig.frames(how);
        let size = |rig: &mut Rig| {
            let d = rig.harness.state_mut().editor_mut().doc().unwrap();
            (d.width(), d.height())
        };
        assert_eq!(size(&mut rig), (4000, 2500), "{how}: cropped before asking");
        // The question, not only the status bar's warning.
        assert!(
            span(&rig, "Continue").is_some() && span(&rig, "may slow down").is_some(),
            "{how}: not asked"
        );
        let box_and_tool = |rig: &mut Rig| {
            let ed = rig.harness.state_mut().editor_mut();
            (ed.crop, ed.tool)
        };
        assert_eq!(box_and_tool(&mut rig), (Some(bx), Tool::Crop), "{how}");
        // No: nothing happened. Asked again, yes.
        let no = button_beside(&rig, "Cancel", "Continue");
        click_at(&mut rig, no);
        rig.frames("no");
        assert!(span(&rig, "Continue").is_none(), "{how}: still asking");
        assert_eq!(size(&mut rig), (4000, 2500), "{how}");
        assert_eq!(box_and_tool(&mut rig), (Some(bx), Tool::Crop), "{how}");
        rig.harness.key_press(egui::Key::Enter);
        rig.frames("again");
        if refused {
            rig.harness.state_mut().editor_mut().memory = low;
        }
        click_lowest(&mut rig, "Continue");
        rig.frames("Continue");
        assert!(span(&rig, "Continue").is_none(), "{how}: asked again");
        if refused {
            assert_eq!(size(&mut rig), (4000, 2500), "refused");
            assert_eq!(box_and_tool(&mut rig), (Some(bx), Tool::Crop), "refused");
            continue;
        }
        assert_eq!(
            size(&mut rig),
            (3600, 2500),
            "{how}: not cropped once confirmed"
        );
        assert_eq!(box_and_tool(&mut rig), (None, Tool::Move), "{how}");
    }
}

/// Types `text` over what the field at `at` holds.
fn type_over(rig: &mut Rig, at: egui::Pos2, text: &str) {
    click_at(rig, at);
    rig.harness
        .key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    rig.harness.event(egui::Event::Text(text.to_owned()));
    rig.frames("typed");
}

/// Types a width into the Resize Image dialog, the upper of its two fields.
fn type_width(rig: &mut Rig, text: &str) {
    let keep = span(rig, "Keep aspect ratio").unwrap();
    let field = rig
        .harness
        .query_all_by_role(egui::accesskit::Role::SpinButton)
        .filter_map(|n| n.accesskit_node().bounding_box())
        .filter(|b| b.y1 < keep.2 && (keep.0..keep.0 + 250.0).contains(&b.x0))
        .min_by(|a, b| a.y0.total_cmp(&b.y0))
        .unwrap();
    let at = egui::pos2(field.x0 as f32 + 8.0, ((field.y0 + field.y1) / 2.0) as f32);
    type_over(rig, at, text);
}

/// Resize, Canvas Size and Rename are about the capture they were opened for,
/// though another one opened beneath them; that one closed, nothing happens.
#[test]
fn a_dialog_stays_with_its_capture() {
    let dialogs = [
        ("image.resize", "Resize"),
        ("image.canvasSize", "Apply"),
        ("file.rename", "Rename"),
    ];
    for (id, button) in dialogs {
        for closed in [false, true] {
            let mut rig = Rig::new(&format!("dialog-{id}-{closed}"), false, 1.0);
            let ctx = rig.harness.ctx.clone();
            rig.harness.state_mut().invoke(&ctx, id);
            rig.frames("dialog");
            let state = |rig: &mut Rig, i: usize| {
                let t = &rig.harness.state_mut().editor_mut().tabs[i];
                (t.doc.width(), t.doc.height(), t.title(), t.version)
            };
            let first = rig.harness.state_mut().editor_mut().active.unwrap();
            let was = state(&mut rig, first);
            let new = json!({ "width": 90, "height": 80 });
            rig.harness
                .state_mut()
                .run(&ctx, "file.newImage", &new)
                .unwrap();
            let ed = rig.harness.state_mut().editor_mut();
            let mut second = ed.active.unwrap();
            assert_ne!(first, second);
            if closed {
                ed.close(first);
                second -= 1;
            }
            let other = state(&mut rig, second);
            rig.frames("another capture");
            if id == "file.rename" {
                rig.harness.event(egui::Event::Text(" new name".to_owned()));
                rig.frames("typed");
            } else if id == "image.resize" {
                type_width(&mut rig, "200");
            }
            click_lowest(&mut rig, button);
            rig.frames("confirmed");
            assert_eq!(state(&mut rig, second), other, "{id}: the other one");
            let ed = rig.harness.state_mut().editor_mut();
            if closed {
                let (said, _) = ed.status.as_ref().unwrap();
                assert!(said.contains("closed"), "{id}: {said}");
                continue;
            }
            assert_eq!(ed.active, Some(first), "{id}");
            let now = state(&mut rig, first);
            match id {
                "image.canvasSize" => assert_eq!(now.0, was.0 + 40),
                "file.rename" => assert_ne!(now.2, was.2),
                _ => assert_eq!((now.0, now.1), (200, 150)),
            }
        }
    }
}

/// A capture that opens while the Image Size popover is open closes it: Apply
/// would have resized that one.
#[test]
fn the_size_popover_closes_with_its_capture() {
    let mut rig = Rig::new("size-popover-capture", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.frames("open");
    rig.harness.get_by_label("400 x 300px").click();
    rig.frames("popover");
    assert!(span(&rig, "Apply").is_some());
    let size = json!({ "width": 90, "height": 80 });
    let app = rig.harness.state_mut();
    app.run(&ctx, "file.newImage", &size).unwrap();
    rig.frames("another capture");
    assert!(span(&rig, "Apply").is_none(), "still open");
    rig.harness.get_by_label("90 x 80px").click();
    rig.frames("popover");
    assert!(span(&rig, "Apply").is_some(), "opens for the new one");
}

/// Resize, Canvas Size, the size popover, Flatten and Flatten All in the canvas's menu and
/// a drag with the Cut Out tool ask before work that may slow the computer
/// down, as their commands do, and do it once confirmed.
#[test]
fn every_way_to_start_slow_work_asks_first() {
    fn slow() -> Option<peekture_engine::memory::MemoryStatus> {
        Some(peekture_engine::memory::MemoryStatus {
            available: 32 << 30,
            physical: 512 << 20,
            total: 8 << 30,
        })
    }
    let ways = [
        "Resize",
        "Canvas Size",
        "popover",
        "Flatten",
        "Flatten All",
        "Cut Out",
    ];
    for how in ways {
        let mut rig = Rig::new(&format!("asks-{how}"), false, 1.0);
        let ctx = rig.harness.ctx.clone();
        let app = rig.harness.state_mut();
        let size = json!({ "width": 5000, "height": 4000 });
        app.run(&ctx, "file.newImage", &size).unwrap();
        let line = json!({
            "kind": { "Line": { "a": { "x": 40, "y": 60 }, "b": { "x": 900, "y": 60 } } },
        });
        app.run(&ctx, "object.add", &line).unwrap();
        app.editor_mut().memory = slow;
        rig.frames("open");
        let version = |rig: &mut Rig| {
            let t = rig.harness.state_mut().editor_mut().tab().unwrap();
            (
                t.version,
                t.doc.width(),
                t.doc.height(),
                t.doc.objects.len(),
            )
        };
        let was = version(&mut rig);
        match how {
            "Resize" => {
                rig.harness.state_mut().invoke(&ctx, "image.resize");
                rig.frames(how);
                type_width(&mut rig, "4000");
                click_lowest(&mut rig, "Resize");
            }
            "Canvas Size" => {
                rig.harness.state_mut().invoke(&ctx, "image.canvasSize");
                rig.frames(how);
                click_lowest(&mut rig, "Apply");
            }
            "popover" => {
                rig.harness.get_by_label("5000 x 4000px").click();
                rig.frames(how);
                let units = span(&rig, "Pixels").unwrap();
                let width = egui::pos2(units.1 as f32 - 40.0, units.2 as f32 + 38.0);
                type_over(&mut rig, width, "4000");
                rig.harness.get_by_label("Apply").click();
            }
            "Flatten" | "Flatten All" => {
                // Flatten is about the line, selected by the right click.
                let y = if how == "Flatten" { 60.0 } else { 2000.0 };
                let at = screen_at(&mut rig, 470.0, y);
                rig.harness.hover_at(at);
                for pressed in [true, false] {
                    rig.harness.event(egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                rig.frames(how);
                let keys = if how == "Flatten" {
                    "Ctrl+T"
                } else {
                    "Ctrl+Shift+T"
                };
                rig.harness.get_by_label(&format!("{how} {keys}")).click();
            }
            _ => {
                rig.harness.state_mut().editor_mut().set_tool(Tool::CutOut);
                rig.frames(how);
                drag_doc(&mut rig, (2000.0, 1000.0), (2000.0, 2000.0));
            }
        }
        rig.frames("started");
        let zoom = |rig: &mut Rig| {
            let t = rig.harness.state_mut().editor_mut().tab().unwrap();
            t.view.zoom
        };
        let zoomed = zoom(&mut rig);
        assert!(span(&rig, "may slow down").is_some(), "{how}: not asked");
        assert_eq!(version(&mut rig), was, "{how}: done before asking");
        click_lowest(&mut rig, "Continue");
        rig.frames("Continue");
        assert!(span(&rig, "Continue").is_none(), "{how}: asked again");
        let now = version(&mut rig);
        match how {
            "Canvas Size" => assert_eq!((now.1, now.2), (5040, 4040)),
            "Flatten" | "Flatten All" => assert_eq!(now.3, 0),
            "Cut Out" => {
                assert!(now.2 < 3500, "{now:?}");
                assert_eq!(zoom(&mut rig), zoomed, "the cut changed the zoom");
            }
            _ => assert_eq!((now.1, now.2), (4000, 3200), "{how}"),
        }
    }
}

/// The middle of the button `label` in one row with the widget `beside`.
fn button_beside(rig: &Rig, label: &str, beside: &str) -> egui::Pos2 {
    let ppp = rig.harness.ctx.pixels_per_point();
    let boxes = |label: &str| -> Vec<_> {
        let nodes = rig.harness.query_all_by_label(label);
        nodes
            .filter_map(|n| n.accesskit_node().bounding_box())
            .collect()
    };
    let row = boxes(beside).first().copied().unwrap();
    let found = boxes(label);
    let b = found.iter().find(|b| b.y0 == row.y0).unwrap();
    egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32) / ppp
}

/// Enter or the Crop button ends with the Move tool, also when the box is
/// the whole image and there is nothing to crop. Escape, Cancel and a crop
/// that fails leave the Crop tool. So does the `image.crop` command run by a
/// script: the tool the user has stays.
#[test]
fn a_confirmed_crop_ends_with_the_move_tool() {
    fn low() -> Option<peekture_engine::memory::MemoryStatus> {
        Some(peekture_engine::memory::MemoryStatus {
            available: 1 << 20,
            physical: 1 << 20,
            total: 8 << 30,
        })
    }
    let bx = peekture_doc::Rect::from_xywh(50.0, 40.0, 200.0, 150.0);
    let state = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        (ed.tool, ed.doc().unwrap().width())
    };
    let mut rig = Rig::new("crop-then-move", false, 1.0);
    for (how, crop, after) in [
        ("Enter", Some(bx), (Tool::Move, 200)),
        ("Crop", Some(bx), (Tool::Move, 200)),
        ("Enter", None, (Tool::Move, 400)),
        ("Crop", None, (Tool::Move, 400)),
        ("Escape", Some(bx), (Tool::Crop, 400)),
        ("Cancel", Some(bx), (Tool::Crop, 400)),
    ] {
        let ed = rig.harness.state_mut().editor_mut();
        ed.tool = Tool::Crop;
        ed.crop = crop;
        rig.frames("crop box");
        match how {
            "Enter" => rig.harness.key_press(egui::Key::Enter),
            "Escape" => rig.harness.key_press(egui::Key::Escape),
            button => click_lowest(&mut rig, button),
        }
        rig.frames(how);
        assert_eq!(state(&mut rig), after, "{how} {crop:?}");
        let ed = rig.harness.state_mut().editor_mut();
        assert_eq!(ed.crop, None, "{how} {crop:?}");
        if after.1 == 200 {
            ed.undo();
        }
    }
    let ctx = rig.harness.ctx.clone();
    let area = json!({ "x": 0, "y": 0, "width": 390, "height": 300 });
    for tool in [Tool::Arrow, Tool::Crop] {
        rig.harness.state_mut().editor_mut().tool = tool;
        rig.harness
            .state_mut()
            .run(&ctx, "image.crop", &area)
            .unwrap();
        assert_eq!(state(&mut rig), (tool, 390), "by command");
        rig.harness.state_mut().editor_mut().undo();
    }
    rig.harness
        .state_mut()
        .run(
            &ctx,
            "file.newImage",
            &json!({ "width": 5000, "height": 4000 }),
        )
        .unwrap();
    let large = peekture_doc::Rect::from_xywh(0.0, 0.0, 4000.0, 4000.0);
    let ed = rig.harness.state_mut().editor_mut();
    ed.memory = low;
    ed.tool = Tool::Crop;
    ed.crop = Some(large);
    rig.frames("large");
    rig.harness.key_press(egui::Key::Enter);
    rig.frames("refused");
    assert_eq!(state(&mut rig), (Tool::Crop, 5000));
    assert_eq!(
        rig.harness.state_mut().editor_mut().crop,
        Some(large),
        "refused"
    );
}

#[test]
fn an_arrow_drawn_past_the_edge_shows_before_the_button_is_released() {
    let mut rig = Rig::new("past-edge", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Arrow;
    rig.frames("arrow tool");
    let canvas = rig
        .harness
        .query_all_by_label("Canvas")
        .find_map(|n| n.accesskit_node().bounding_box())
        .unwrap();
    let ppp = rig.harness.ctx.pixels_per_point();
    let view = rig
        .harness
        .state_mut()
        .editor_mut()
        .tab()
        .unwrap()
        .view
        .visible
        .unwrap();
    // Document pixel → screen point.
    let at = |x: f32, y: f32| {
        let min = egui::pos2(canvas.x0 as f32, canvas.y0 as f32) / ppp;
        let size = egui::vec2(
            (canvas.x1 - canvas.x0) as f32,
            (canvas.y1 - canvas.y0) as f32,
        ) / ppp;
        min + egui::vec2(
            (x - view.min.x) / view.width() * size.x,
            (y - view.min.y) / view.height() * size.y,
        )
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let shown = |rig: &mut Rig| rig.harness.state_mut().editor_mut().cache.size;
    assert_eq!(shown(&mut rig), [400, 300]);
    rig.harness.hover_at(at(200.0, 150.0));
    rig.harness.step();
    rig.harness.event(button(at(200.0, 150.0), true));
    rig.harness.step();
    for x in [300.0, 420.0, 480.0] {
        rig.harness.hover_at(at(x, 150.0));
        rig.harness.step();
    }
    // The canvas renders before it reads the pointer: one more frame.
    rig.harness.step();
    // Still held: the canvas is unchanged and the arrow, drawn above it,
    // already reaches past the edge to its head.
    assert_eq!(shown(&mut rig), [400, 300]);
    let over = rig
        .harness
        .state_mut()
        .editor_mut()
        .cache
        .overlay
        .as_ref()
        .map(|o| o.1);
    assert!(over.is_some_and(|r| r.max.x >= 480.0), "overlay {over:?}");
    assert_eq!(
        rig.harness.state_mut().editor_mut().doc().unwrap().width(),
        400
    );
    let still = rig
        .harness
        .state_mut()
        .editor_mut()
        .tab()
        .unwrap()
        .view
        .visible
        .unwrap();
    assert!(
        (still.min.x - view.min.x).abs() < 0.5,
        "{still:?} vs {view:?}"
    );
    rig.harness.event(button(at(480.0, 150.0), false));
    rig.frames("released");
    // Released: the canvas grew to hold it and is one image again.
    let ed = rig.harness.state_mut().editor_mut();
    assert!(ed.cache.overlay.is_none());
    let w = ed.doc().unwrap().width() as usize;
    assert!(w >= 480, "width {w}");
    assert_eq!(ed.cache.size, [w, 300]);
}

#[test]
fn the_tool_properties_header_drags_all_the_way_up_and_down() {
    let mut rig = Rig::new("splitter", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Arrow;
    rig.frames("arrow tool");
    let header = |rig: &Rig| {
        let ppp = rig.harness.ctx.pixels_per_point() as f64;
        rig.harness
            .query_all_by_label("Tool Properties")
            .find_map(|n| n.accesskit_node().bounding_box())
            .map(|b| (b.y0 / ppp, b.y1 / ppp, (b.x0 + b.x1) / 2.0 / ppp))
            .unwrap()
    };
    let drag = |rig: &mut Rig, dy: f32| {
        let (y0, y1, x) = header(rig);
        let from = egui::pos2(x as f32, ((y0 + y1) / 2.0) as f32);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        rig.harness.hover_at(from);
        rig.harness.step();
        rig.harness.event(button(from, true));
        rig.harness.step();
        for i in 1..=10 {
            rig.harness
                .hover_at(from + egui::vec2(0.0, dy * i as f32 / 10.0));
            rig.harness.step();
        }
        rig.harness.event(button(from + egui::vec2(0.0, dy), false));
        rig.frames("dragged");
    };
    let start = header(&rig);
    assert!(span(&rig, "Select All (Arrow)").is_some());
    // All the way up: right under the Quick Styles header, no Theme row.
    drag(&mut rig, -800.0);
    let up = header(&rig);
    assert!(up.0 < start.0 - 200.0, "{start:?} → {up:?}");
    assert!(rig.harness.query_by_label("Theme:").is_none());
    assert!(span(&rig, "Select All (Arrow)").is_some());
    // All the way down: at the bottom of the panel, no properties.
    drag(&mut rig, 1200.0);
    let down = header(&rig);
    let toggle = span(&rig, "Effects").unwrap();
    assert!(
        down.1 > toggle.2 - 60.0,
        "{down:?} vs status bar at {toggle:?}"
    );
    assert!(span(&rig, "Select All (Arrow)").is_none());
    assert!(rig.harness.query_by_label("Theme:").is_some());
}

#[test]
fn the_eraser_offers_sizes_and_no_theme() {
    let mut rig = Rig::new("eraser-panel", false, 1.0);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Arrow);
    rig.frames("arrow");
    assert!(rig.harness.query_by_label("Theme:").is_some());
    rig.harness.state_mut().editor_mut().set_tool(Tool::Eraser);
    rig.frames("eraser");
    assert!(rig.harness.query_by_label("Theme:").is_none());
    // It leaves no objects to select.
    let all = "Select All (Eraser)";
    assert!(rig.harness.query_by_label(all).is_none());
    for size in [1.0, 5.0, 10.0, 25.0, 50.0, 100.0, 150.0, 200.0] {
        rig.harness.get_by_label(&format!("{size} px")).click();
        rig.frames("a size");
        let style = rig
            .harness
            .state_mut()
            .settings_mut()
            .style_for(Tool::Eraser);
        assert_eq!(style.width, size);
    }
}

/// The panel once told the canvas the brush: with the panel closed, a stroke
/// began with the size chosen and went on with another.
#[test]
fn an_eraser_stroke_keeps_its_size_with_the_panel_closed() {
    let mut rig = Rig::new("eraser-stroke", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let app = rig.harness.state_mut();
    app.run(
        &ctx,
        "file.newImage",
        &json!({ "width": 400, "height": 300 }),
    )
    .unwrap();
    app.editor_mut().edit("Fill", |d| {
        d.canvas_color = peekture_doc::Color::RED;
    });
    app.settings_mut().show_side_panel = false;
    app.editor_mut().set_tool(Tool::Eraser);
    rig.frames("eraser");
    drag_doc(&mut rig, (100.0, 150.0), (300.0, 150.0));
    let ed = rig.harness.state_mut().editor_mut();
    let base = ed.doc().unwrap().base.clone();
    let erased = |x: u32| {
        (0..300)
            .filter(|y| base.get_pixel(x, *y).0 == [232, 52, 44, 255])
            .count()
    };
    let (first, later) = (erased(100), erased(200));
    assert!(first >= 23, "{first}");
    assert_eq!(first, later);
}

#[test]
fn objects_copied_from_another_image_paste_in_the_middle_of_the_view() {
    let mut rig = Rig::new("paste", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let mut id = 0;
    rig.harness.state_mut().editor_mut().edit("Add", |d| {
        id = peekture_engine::ops::paste_image(
            d,
            image::RgbaImage::new(20, 10),
            Some(peekture_doc::Pt::new(30.0, 20.0)),
        )
    });
    {
        let ed = rig.harness.state_mut().editor_mut();
        ed.select_only(id);
        assert!(ed.copy_selected());
    }
    rig.harness
        .state_mut()
        .run(
            &ctx,
            "file.newImage",
            &json!({ "width": 1600, "height": 1200 }),
        )
        .unwrap();
    rig.frames("big image");
    // Scrolled to the lower right, far from where the copy sat.
    rig.harness
        .state_mut()
        .editor_mut()
        .tab_mut()
        .unwrap()
        .view
        .pan = egui::vec2(-150.0, -100.0);
    rig.frames("panned");
    rig.harness
        .state_mut()
        .run(&ctx, "edit.paste", &json!({}))
        .unwrap();
    rig.frames("pasted");
    let ed = rig.harness.state_mut().editor_mut();
    let view = ed.tab().unwrap().view.visible.unwrap();
    let pasted = ed.selected_object().unwrap().bounds();
    let (c, v) = (pasted.center(), view.center());
    assert!(
        (c.x - v.x).abs() <= 1.0 && (c.y - v.y).abs() <= 1.0,
        "pasted at {c:?}, view centre {v:?}"
    );
}

/// With the keys and the mouse: Ctrl+A, Ctrl+C, Ctrl+V pastes the capture
/// with its objects, a click on one of them selects it alone, so that it is
/// moved without the others. A click ends Select All too, a right click on
/// the image does not: its menu has Copy.
#[test]
fn everything_is_selected_copied_and_pasted_and_one_object_moved() {
    use egui::{Event, Key, Modifiers};
    let mut rig = Rig::new("select-everything", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let everything = |rig: &mut Rig| rig.harness.state_mut().editor_mut().everything_selected();
    let count = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        ed.doc().unwrap().objects.len()
    };
    let select_all = |rig: &mut Rig| {
        rig.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
        rig.frames("Ctrl+A");
    };
    // Without objects: only the picture. The Fill tool selects nothing itself.
    for tool in ["Arrow", "Eraser"] {
        rig.harness
            .state_mut()
            .run(&ctx, "tool.select", &json!({ "tool": tool }))
            .unwrap();
        select_all(&mut rig);
        assert!(everything(&mut rig));
        let at = screen_at(&mut rig, 300.0, 250.0);
        click_at(&mut rig, at);
        assert!(!everything(&mut rig), "a click with {tool}");
    }
    select_all(&mut rig);
    rig.escape();
    assert!(!everything(&mut rig), "Escape");

    for y in [40, 100] {
        let line = json!({
            "kind": { "Line": { "a": { "x": 20, "y": y }, "b": { "x": 200, "y": y } } },
        });
        rig.harness
            .state_mut()
            .run(&ctx, "object.add", &line)
            .unwrap();
    }
    select_all(&mut rig);
    let at = screen_at(&mut rig, 300.0, 250.0);
    for pressed in [true, false] {
        rig.harness.hover_at(at);
        rig.harness.event(Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    rig.frames("context menu");
    assert!(everything(&mut rig), "a right click on the image");
    rig.harness.get_by_label("Copy Ctrl+C").click();
    rig.frames("Copy");
    let copied = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        ed.clipboard_whole.take().map(|d| d.objects.len())
    };
    assert_eq!(copied(&mut rig), Some(2), "copied from the menu");
    assert!(everything(&mut rig));
    rig.harness.event(Event::Copy);
    rig.frames("Ctrl+C");
    rig.harness.event(Event::Paste(String::new()));
    rig.frames("Ctrl+V");
    assert_eq!(count(&mut rig), 5);

    let ed = rig.harness.state_mut().editor_mut();
    assert_eq!(ed.selection().len(), 3);
    let objects = ed.doc().unwrap().objects.clone();
    let line = objects[3].bounds().center();
    let at = screen_at(&mut rig, line.x, line.y);
    click_at(&mut rig, at);
    let ed = rig.harness.state_mut().editor_mut();
    assert_eq!(ed.selection(), [objects[3].id]);
    drag_doc(&mut rig, (line.x, line.y), (line.x + 30.0, line.y + 20.0));
    let now = rig.harness.state_mut().editor_mut().doc().unwrap();
    let moved: Vec<bool> = objects
        .iter()
        .map(|o| now.get(o.id).unwrap().kind != o.kind)
        .collect();
    assert_eq!(moved, [false, false, false, true, false]);
}

/// With the whole image selected, a drag with the Selection tool moves the
/// picture and its objects in one undo step; with another tool it does what
/// that tool does. Delete empties the image.
#[test]
fn the_whole_image_is_moved_by_the_selection_tool_and_deleted() {
    use egui::{Key, Modifiers};
    let mut rig = Rig::new("whole-image", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let line = json!({
        "kind": { "Line": { "a": { "x": 40, "y": 60 }, "b": { "x": 200, "y": 60 } } },
    });
    rig.harness
        .state_mut()
        .run(&ctx, "object.add", &line)
        .unwrap();
    let doc = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        ed.doc().unwrap().clone()
    };
    let was = doc(&mut rig);
    let kinds = |d: &peekture_doc::Document| -> Vec<&str> {
        d.objects.iter().map(|o| o.kind.name()).collect()
    };
    for (tool, over) in [
        ("Selection", false),
        ("Selection", true),
        ("Move", true),
        ("Arrow", false),
    ] {
        rig.harness
            .state_mut()
            .run(&ctx, "tool.select", &json!({ "tool": tool }))
            .unwrap();
        rig.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
        rig.frames("Ctrl+A");
        let from = if over { (100.0, 60.0) } else { (100.0, 200.0) };
        drag_doc(&mut rig, from, (from.0 + 30.0, from.1 + 20.0));
        let now = doc(&mut rig);
        let at = |i: usize| now.objects[i].bounds().min - was.objects[0].bounds().min;
        let by = peekture_doc::Pt::new(30.0, 20.0);
        match tool {
            "Selection" => {
                assert_eq!(kinds(&now), ["Image", "Line"]);
                assert_eq!(now.objects[0].bounds().min, by);
                assert_eq!(at(1), by);
            }
            "Move" => {
                assert_eq!(kinds(&now), ["Line"]);
                assert_eq!(at(0), by);
            }
            _ => {
                assert_eq!(kinds(&now), ["Line", "Arrow"]);
                assert_eq!(at(0), peekture_doc::Pt::ZERO);
            }
        }
        let ed = rig.harness.state_mut().editor_mut();
        assert!(!ed.everything_selected(), "{tool}");
        ed.undo();
        assert!(doc(&mut rig).same_as(&was), "{tool}: one step");
        rig.escape();
    }

    // A click with the Selection tool only ends it.
    rig.harness
        .state_mut()
        .run(&ctx, "tool.select", &json!({ "tool": "Selection" }))
        .unwrap();
    rig.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    rig.frames("Ctrl+A");
    let at = screen_at(&mut rig, 100.0, 200.0);
    click_at(&mut rig, at);
    assert!(!rig.harness.state_mut().editor_mut().everything_selected());
    assert!(doc(&mut rig).same_as(&was));

    rig.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    rig.frames("Ctrl+A");
    rig.harness.key_press(Key::Delete);
    rig.frames("Delete");
    let now = doc(&mut rig);
    assert_eq!((now.width(), now.height()), (was.width(), was.height()));
    assert!(now.objects.is_empty());
    assert!(now.base.pixels().all(|p| p.0[3] == 0));
    rig.harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    rig.frames("Ctrl+Z");
    assert!(doc(&mut rig).same_as(&was));
}

#[test]
fn the_splitter_keeps_the_panel_width_and_meets_both_ends() {
    let mut rig = Rig::new("splitter-ends", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Shape;
    rig.frames("shape tool");
    let rect = |rig: &Rig, label: &str| {
        let ppp = rig.harness.ctx.pixels_per_point() as f64;
        rig.harness
            .query_all_by_label(label)
            .find_map(|n| n.accesskit_node().bounding_box())
            .map(|b| [b.x0 / ppp, b.y0 / ppp, b.x1 / ppp, b.y1 / ppp])
    };
    let header = |rig: &Rig| rect(rig, "Tool Properties").unwrap();
    let [x0, y0, x1, y1] = header(&rig);
    let from = egui::pos2(((x0 + x1) / 2.0) as f32, ((y0 + y1) / 2.0) as f32);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    rig.harness.hover_at(from);
    rig.harness.step();
    rig.harness.event(button(from, true));
    rig.harness.step();
    let qs = rect(&rig, "Quick Styles").unwrap();
    let mut top = f64::MAX;
    let mut bottom = f64::MIN;
    for dy in (-500..600).step_by(7) {
        rig.harness.hover_at(from + egui::vec2(0.0, dy as f32));
        rig.harness.step();
        rig.harness.step();
        let h = header(&rig);
        // The panel never changes width while the header moves.
        assert_eq!((h[0], h[2]), (x0, x1), "at {dy}");
        top = top.min(h[1]);
        bottom = bottom.max(h[3]);
    }
    rig.harness
        .event(button(from + egui::vec2(0.0, 600.0), false));
    rig.frames("released");
    // All the way up, it touches the Quick Styles header.
    assert!(
        (top - qs[3]).abs() < 0.5,
        "top {top} vs Quick Styles {qs:?}"
    );
    // All the way down, it reaches the status bar, over the Select All band.
    let status = span(&rig, "Hide Recent").unwrap();
    assert!(
        bottom <= status.2 && bottom > status.2 - 10.0,
        "bottom {bottom} vs {status:?}"
    );
    assert!(span(&rig, "Select All (Shape)").is_none());
}

#[test]
fn the_splitter_follows_the_pointer_and_pushes_select_all() {
    let mut rig = Rig::new("splitter-follow", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Callout;
    rig.frames("callout");
    let rect = |rig: &Rig, label: &str| {
        rig.harness
            .query_all_by_label(label)
            .find_map(|n| n.accesskit_node().bounding_box())
            .map(|b| [b.x0, b.y0, b.x1, b.y1])
    };
    let [x0, y0, x1, y1] = rect(&rig, "Tool Properties").unwrap();
    let from = egui::pos2(((x0 + x1) / 2.0) as f32, ((y0 + y1) / 2.0) as f32);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    rig.harness.hover_at(from);
    rig.harness.step();
    rig.harness.event(button(from, true));
    rig.harness.step();
    let qs = rect(&rig, "Quick Styles").unwrap();
    let status = span(&rig, "Hide Recent").unwrap();
    let top = qs[3];
    let mut dys: Vec<i32> = (0..300).step_by(5).collect();
    dys.extend((-400..300).rev().step_by(5));
    dys.extend((-400..0).step_by(5));
    for dy in dys {
        let y = from.y as f64 + dy as f64;
        rig.harness.hover_at(egui::pos2(from.x, y as f32));
        rig.harness.step();
        rig.harness.step();
        let h = rect(&rig, "Tool Properties").unwrap();
        // The grabbed point stays under the pointer, up to either end.
        // At the bottom it stops on the status bar.
        let want = (y - (from.y as f64 - y0)).max(top);
        let at_bottom = h[1] < want && h[3] <= status.2 && h[3] > status.2 - 10.0;
        assert!(
            (h[1] - want).abs() < 1.5 || at_bottom,
            "at {dy}: header {} want {want}",
            h[1]
        );
        // Select All is never covered: the header pushes it down.
        if let Some(sa) = rect(&rig, "Select All (Callout)") {
            assert!(
                sa[1] >= h[3],
                "at {dy}: Select All {sa:?} under header {h:?}"
            );
        }
    }
}

#[test]
fn opening_advanced_keeps_the_panel_width() {
    let mut rig = Rig::new("advanced-width", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Callout;
    rig.frames("callout");
    let before = span(&rig, "Tool Properties").unwrap();
    rig.harness.get_by_label("Advanced").click();
    rig.frames("advanced");
    assert_eq!(span(&rig, "Tool Properties").unwrap(), before);
}

/// In a window narrower than a popover's card, placing it panicked.
#[test]
fn the_status_popovers_open_in_a_tiny_window() {
    for button in ["100%", "400 x 300px"] {
        let mut rig = Rig::new("tiny-popovers", false, 1.0);
        rig.frames("open");
        rig.harness.get_by_label(button).click();
        rig.frames("popover");
        for width in [250.0, 120.0, 30.0] {
            rig.harness.set_size(egui::vec2(width, 300.0));
            rig.frames("tiny window");
        }
        rig.harness.set_size(egui::vec2(1360.0, 860.0));
        rig.frames("large again");
        let row = if button == "100%" {
            "Zoom to Fit"
        } else {
            "Apply"
        };
        assert!(span(&rig, row).is_some(), "{button}: closed");
    }
}

#[test]
fn the_zoom_and_size_popovers_open_above_their_buttons() {
    let mut rig = Rig::new("popovers", false, 1.0);
    rig.frames("open");
    let zoom = |rig: &mut Rig| {
        rig.harness
            .state_mut()
            .editor_mut()
            .tab()
            .unwrap()
            .view
            .zoom
    };
    assert_eq!(zoom(&mut rig), 1.0);

    // Zoom: its card sits above the button, centred on it.
    rig.harness.get_by_label("100%").click();
    rig.frames("zoom popover");
    let seg = span(&rig, "100%").unwrap();
    let fit = span(&rig, "Zoom to Fit").unwrap();
    let actual = span(&rig, "Actual Size").unwrap();
    assert!(actual.3 < seg.2, "card {actual:?} not above {seg:?}");
    let centre = |s: (f64, f64, f64, f64)| (s.0 + s.1) / 2.0;
    assert!(
        ((fit.0 + actual.1) / 2.0 - centre(seg)).abs() <= 2.0,
        "card {fit:?}..{actual:?} not centred on {seg:?}"
    );
    rig.harness
        .state_mut()
        .editor_mut()
        .tab_mut()
        .unwrap()
        .view
        .zoom = 2.0;
    rig.frames("zoomed in");
    rig.harness.get_by_label("Actual Size").click();
    rig.frames("actual size");
    assert_eq!(zoom(&mut rig), 1.0);
    rig.escape();
    rig.frames("closed");
    assert!(
        span(&rig, "Actual Size").is_none(),
        "Escape keeps the popover"
    );

    // Image size: type a width, the lock keeps the ratio, Apply resizes.
    rig.harness.get_by_label("400 x 300px").click();
    rig.frames("size popover");
    let units = span(&rig, "Pixels").unwrap();
    let seg = span(&rig, "400 x 300px").unwrap();
    assert!(units.3 < seg.2, "card {units:?} not above {seg:?}");
    let width = egui::pos2(units.1 as f32 - 40.0, units.2 as f32 + 38.0);
    rig.harness.hover_at(width);
    for pressed in [true, false] {
        rig.harness.event(egui::Event::PointerButton {
            pos: width,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        rig.harness.step();
    }
    rig.harness
        .key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    rig.harness.event(egui::Event::Text("200".into()));
    rig.frames("typed");
    rig.harness.get_by_label("Apply").click();
    rig.frames("applied");
    let doc = rig.harness.state_mut().editor_mut().doc().unwrap().clone();
    assert_eq!((doc.width(), doc.height()), (200, 150));
    assert!(span(&rig, "Apply").is_none(), "Apply keeps the popover");
}

/// The Image Size fields take as many digits as their largest value: they
/// stopped at five, so "100000" became 10000.
#[test]
fn a_size_field_takes_six_digits() {
    let mut rig = Rig::new("size-digits", false, 1.0);
    rig.frames("open");
    rig.harness.get_by_label("400 x 300px").click();
    rig.frames("size popover");
    let units = span(&rig, "Pixels").unwrap();
    let width = egui::pos2(units.1 as f32 - 40.0, units.2 as f32 + 38.0);
    rig.harness.hover_at(width);
    for pressed in [true, false] {
        rig.harness.event(egui::Event::PointerButton {
            pos: width,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        rig.harness.step();
    }
    rig.harness
        .key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    rig.harness.event(egui::Event::Text("100000".into()));
    rig.frames("typed");
    // The locked height follows the whole width: 100000 × 3 / 4.
    // (A field and its text are two nodes with the value.)
    assert!(rig.harness.query_all_by_value("100000").next().is_some());
    assert!(rig.harness.query_all_by_value("75000").next().is_some());
}

/// The Image Size popover's aspect-ratio lock stays as the user left it:
/// it was locked again every time the popover opened.
#[test]
fn the_aspect_ratio_lock_is_remembered() {
    let mut rig = Rig::new("size-lock", false, 1.0);
    rig.frames("open");
    rig.harness.get_by_label("400 x 300px").click();
    rig.frames("size popover");
    rig.harness.get_by_label("Keep aspect ratio").click();
    rig.frames("unlocked");
    assert!(!rig.harness.state_mut().settings_mut().keep_aspect_ratio);
    // For this session only: a restart begins locked.
    let mut reread = rig.harness.state_mut().settings_mut().clone();
    let saved = serde_json::to_string(&reread).unwrap();
    reread = serde_json::from_str(&saved).unwrap();
    assert!(reread.keep_aspect_ratio, "the unlocked state was saved");
    rig.escape();
    rig.frames("closed");

    // Open again: still unlocked, so a new width leaves the height alone.
    rig.harness.get_by_label("400 x 300px").click();
    rig.frames("size popover again");
    let units = span(&rig, "Pixels").unwrap();
    let width = egui::pos2(units.1 as f32 - 40.0, units.2 as f32 + 38.0);
    rig.harness.hover_at(width);
    for pressed in [true, false] {
        rig.harness.event(egui::Event::PointerButton {
            pos: width,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        rig.harness.step();
    }
    rig.harness
        .key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    rig.harness.event(egui::Event::Text("200".into()));
    rig.frames("typed");
    rig.harness.get_by_label("Apply").click();
    rig.frames("applied");
    let doc = rig.harness.state_mut().editor_mut().doc().unwrap().clone();
    assert_eq!((doc.width(), doc.height()), (200, 300));
}

#[test]
fn always_shrink_to_fit_decides_how_big_images_open() {
    let mut rig = Rig::new("shrink", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    for shrink in [true, false] {
        rig.harness.state_mut().settings_mut().shrink_to_fit = shrink;
        rig.harness
            .state_mut()
            .run(
                &ctx,
                "file.newImage",
                &json!({ "width": 4000, "height": 3000 }),
            )
            .unwrap();
        rig.frames("big image");
        let zoom = rig
            .harness
            .state_mut()
            .editor_mut()
            .tab()
            .unwrap()
            .view
            .zoom;
        assert_eq!(zoom < 1.0, shrink, "shrink {shrink}: zoom {zoom}");
    }
    // On: a fitted image shrinks with the window.
    rig.harness.state_mut().settings_mut().shrink_to_fit = true;
    rig.harness.state_mut().invoke(&ctx, "view.zoomToFit");
    rig.frames("fitted");
    let before = rig
        .harness
        .state_mut()
        .editor_mut()
        .tab()
        .unwrap()
        .view
        .zoom;
    rig.harness.set_size(egui::vec2(1000.0, 700.0));
    rig.frames("smaller window");
    let after = rig
        .harness
        .state_mut()
        .editor_mut()
        .tab()
        .unwrap()
        .view
        .zoom;
    assert!(after < before, "{before} -> {after}");
}

#[test]
fn the_splitter_never_twitches_near_the_last_row() {
    for scale in [1.0, 1.25, 1.5, 1.75] {
        let mut rig = Rig::new("splitter-twitch", false, scale);
        rig.harness.state_mut().editor_mut().tool = Tool::Arrow;
        rig.frames("arrow");
        let rect = |rig: &Rig, label: &str| {
            rig.harness
                .query_all_by_label(label)
                .find_map(|n| n.accesskit_node().bounding_box())
                .map(|b| [b.x0, b.y0, b.x1, b.y1].map(|v| v / scale as f64))
        };
        let [x0, y0, x1, y1] = rect(&rig, "Tool Properties").unwrap();
        let from = egui::pos2(((x0 + x1) / 2.0) as f32, ((y0 + y1) / 2.0) as f32);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        rig.harness.hover_at(from);
        rig.harness.step();
        rig.harness.event(button(from, true));
        rig.harness.step();
        // Past the drag threshold first.
        rig.harness.hover_at(egui::pos2(from.x, from.y - 20.0));
        rig.harness.step();
        rig.harness.step();
        let mut dys: Vec<f32> = (-60..360).map(|d| d as f32 / 3.0).collect();
        dys.extend((-60..360).rev().map(|d| d as f32 / 3.0));
        for dy in dys {
            let y = from.y + dy;
            rig.harness.hover_at(egui::pos2(from.x, y));
            rig.harness.step();
            let h = rect(&rig, "Tool Properties").unwrap();
            let want = y0 + dy as f64;
            assert!(
                (h[1] - want).abs() < 1.0,
                "scale {scale} at {dy}: header {} want {want}",
                h[1]
            );
        }
        rig.harness.event(button(egui::pos2(from.x, from.y), false));
        rig.harness.step();
    }
}

#[test]
fn the_splitter_stays_put_under_a_hovering_pointer() {
    for scale in [1.0, 1.25, 1.5, 1.75] {
        let mut rig = Rig::new("splitter-hover", false, scale);
        rig.harness.state_mut().editor_mut().tool = Tool::Arrow;
        rig.frames("arrow");
        let rect = |rig: &Rig| {
            rig.harness
                .query_all_by_label("Tool Properties")
                .find_map(|n| n.accesskit_node().bounding_box())
                .map(|b| [b.x0, b.y0, b.x1, b.y1].map(|v| v / scale as f64))
        };
        let [x0, y0, x1, _] = rect(&rig).unwrap();
        let x = ((x0 + x1) / 2.0) as f32;
        for d in -180..180 {
            let y = y0 as f32 + d as f32 / 3.0;
            rig.harness.hover_at(egui::pos2(x, y));
            rig.harness.step();
            let h = rect(&rig).unwrap();
            assert!(
                (h[1] - y0).abs() < 0.5,
                "scale {scale}, pointer at {y}: header {} was {y0}",
                h[1]
            );
        }
    }
}

#[test]
fn the_colour_popup_sets_saves_and_picks_from_the_image() {
    use peekture_doc::Color;
    for scale in [1.0, 1.5] {
        let mut rig = Rig::new("colours", false, scale);
        rig.harness.state_mut().editor_mut().tool = Tool::Shape;
        rig.frames("shape");
        let fill = |rig: &mut Rig| {
            rig.harness
                .state_mut()
                .settings_mut()
                .style_for(Tool::Shape)
                .fill
        };
        // The Fill tile opens the popup; a swatch sets the colour.
        click_lowest(&mut rig, "Fill");
        click_lowest(&mut rig, &Color::BLUE.to_hex());
        assert_eq!(fill(&mut rig).with_alpha(255), Color::BLUE);
        // "+" keeps it in My Colors (the settings), where it shows as a tile.
        click_lowest(&mut rig, "Add to My Colors");
        let blue = fill(&mut rig);
        assert_eq!(rig.harness.state_mut().settings_mut().my_colors, [blue]);
        assert!(
            rig.harness
                .query_all_by_label(&format!("My colour {}", blue.to_hex()))
                .next()
                .is_some()
        );
        // The eyedropper closes the popup; a click on the canvas picks the
        // new image's white instead of drawing a shape.
        click_lowest(&mut rig, "Eyedropper");
        assert!(
            rig.harness
                .query_all_by_label("Eyedropper")
                .next()
                .is_none()
        );
        click_lowest(&mut rig, "Canvas");
        rig.frames("picked");
        assert_eq!(fill(&mut rig), Color::WHITE.with_alpha(blue.a));
        let ed = rig.harness.state_mut().editor_mut();
        assert!(ed.doc().unwrap().objects.is_empty(), "the click drew");
        // Esc cancels the eyedropper and keeps the colour.
        click_lowest(&mut rig, "Fill");
        click_lowest(&mut rig, "Eyedropper");
        rig.escape();
        click_lowest(&mut rig, "Canvas");
        assert_eq!(fill(&mut rig), Color::WHITE.with_alpha(blue.a));
    }
}

/// Several arrows selected, a new colour picked in the panel: each arrow
/// takes the colour and keeps its own width (it once took the first arrow's
/// whole style).
#[test]
fn a_property_changes_only_that_property_on_every_selected_object() {
    use peekture_doc::Color;
    let mut rig = Rig::new("multi-style", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    for (y, width) in [(40, 4), (120, 16)] {
        let arrow = json!({
            "kind": { "Arrow": { "a": { "x": 20, "y": y }, "b": { "x": 200, "y": y } } },
            "style": { "width": width },
        });
        rig.harness
            .state_mut()
            .run(&ctx, "object.add", &arrow)
            .unwrap();
    }
    select_objects(rig.harness.state_mut());
    rig.harness.state_mut().editor_mut().tool = Tool::Arrow;
    rig.frames("two arrows selected");
    let arrows = |rig: &mut Rig| -> Vec<(Color, f32)> {
        let ed = rig.harness.state_mut().editor_mut();
        ed.doc()
            .unwrap()
            .objects
            .iter()
            .map(|o| (o.style.stroke, o.style.width))
            .collect()
    };
    assert_eq!(arrows(&mut rig).len(), 2);
    assert_ne!(arrows(&mut rig)[0].0.with_alpha(255), Color::BLUE);

    click_lowest(&mut rig, "Color");
    click_lowest(&mut rig, &Color::BLUE.to_hex());
    let got = arrows(&mut rig);
    assert!(
        got.iter().all(|(c, _)| c.with_alpha(255) == Color::BLUE),
        "not all blue: {got:?}"
    );
    let widths: Vec<f32> = got.iter().map(|(_, w)| *w).collect();
    assert_eq!(widths, [4.0, 16.0], "the widths changed");
}

/// Selecting an object whose numbers lie outside the panel's ranges (as
/// resizing the image leaves them) shows them without rewriting them: the
/// width box once clamped a 60 px arrow to 40 px every frame.
#[test]
fn selecting_an_object_leaves_its_style_alone() {
    let mut rig = Rig::new("select-keeps-style", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    // An opacity that shown as a percentage and read back is not itself.
    let opacity = (500..1000)
        .map(|i| i as f32 / 1000.0)
        .find(|x| x * 100.0 / 100.0 != *x)
        .unwrap();
    let arrow = json!({
        "kind": { "Arrow": { "a": { "x": 20, "y": 40 }, "b": { "x": 200, "y": 40 } } },
        "style": { "width": 60, "opacity": opacity },
    });
    rig.harness
        .state_mut()
        .run(&ctx, "object.add", &arrow)
        .unwrap();
    select_objects(rig.harness.state_mut());
    let style = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        let objects = &ed.doc().unwrap().objects;
        assert_eq!(objects.len(), 1);
        objects[0].style.clone()
    };
    let before = style(&mut rig);
    rig.harness.state_mut().editor_mut().tool = Tool::Arrow;
    rig.frames("the arrow selected");
    let after = style(&mut rig);
    assert_eq!(after.width, 60.0, "the width was rewritten");
    assert_eq!(
        after.opacity.to_bits(),
        before.opacity.to_bits(),
        "the opacity was rewritten"
    );
    assert_eq!(after, before);
}

/// The Effects panel shows settings outside its sliders' ranges (as a resize
/// or a crop leaves them) without rewriting them: a slider pulled them into
/// its range as soon as it was shown, and a watermark opacity read back from
/// its percentage changed in the last bit, a change every frame.
#[test]
fn the_effects_panel_leaves_the_settings_it_shows_alone() {
    use peekture_doc::{Color, Effect};
    let mut rig = Rig::new("effects-keep", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let opacity = (500..1000)
        .map(|i| i as f32 / 1000.0)
        .find(|x| x * 100.0 / 100.0 != *x)
        .unwrap();
    rig.harness.state_mut().editor_mut().edit("Effects", |d| {
        d.corner_radius = 400.0;
        d.effects = vec![
            Effect::Border {
                width: 120.0,
                color: Color::rgb(0, 0, 0),
            },
            Effect::Shadow {
                offset: 90.0,
                blur: 100.0,
                color: Color::rgba(0, 0, 0, 5),
            },
            Effect::TornEdge {
                size: 2.0,
                top: true,
                right: false,
                bottom: false,
                left: false,
            },
            Effect::Watermark {
                text: "x".into(),
                opacity,
                diagonal: true,
            },
        ];
    });
    let doc = |rig: &mut Rig| {
        let d = rig.harness.state_mut().editor_mut().doc().unwrap().clone();
        (d.corner_radius, d.effects)
    };
    let before = doc(&mut rig);
    rig.harness
        .state_mut()
        .run(&ctx, "view.effects", &json!({}))
        .unwrap();
    rig.frames("effects");
    // One row open at a time, so each fits in the panel.
    for (row, setting) in [
        ("Border", "Width"),
        ("Shadow", "Offset"),
        ("Edges", "Size"),
        ("Watermark", "Opacity"),
    ] {
        click_lowest(&mut rig, row);
        assert!(
            rig.harness.query_all_by_label(setting).next().is_some(),
            "{row}: {setting} shown"
        );
        assert_eq!(doc(&mut rig), before, "{row}");
        click_lowest(&mut rig, row);
    }
    let ed = rig.harness.state_mut().editor_mut();
    assert_eq!(
        ed.tab().unwrap().history.undo_label(),
        Some("Effects"),
        "no step of its own"
    );
}

/// A colour change on an object that resizing made wider than the panel
/// allows changes the object's colour, and the arrow tool remembers the
/// style only within the ranges a command may set: the object's 600 px
/// width would have become every new arrow's.
#[test]
fn a_resized_objects_style_is_kept_in_range_for_the_tool() {
    use peekture_doc::Color;
    let mut rig = Rig::new("resized-style-tool", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let arrow = json!({
        "kind": { "Arrow": { "a": { "x": 20, "y": 40 }, "b": { "x": 200, "y": 40 } } },
        "style": { "width": 60 },
    });
    let app = rig.harness.state_mut();
    app.run(&ctx, "object.add", &arrow).unwrap();
    let (w, h) = {
        let d = app.editor_mut().doc().unwrap();
        (d.width(), d.height())
    };
    app.run(
        &ctx,
        "image.resize",
        &json!({ "width": w * 10, "height": h * 10 }),
    )
    .unwrap();
    select_objects(app);
    app.editor_mut().tool = Tool::Arrow;
    rig.frames("the resized arrow selected");
    let object = |rig: &mut Rig| {
        let objects = &rig.harness.state_mut().editor_mut().doc().unwrap().objects;
        assert_eq!(objects.len(), 1);
        objects[0].style.clone()
    };
    assert!((object(&mut rig).width - 600.0).abs() < 0.01);
    click_lowest(&mut rig, "Color");
    click_lowest(&mut rig, &Color::BLUE.to_hex());
    let got = object(&mut rig);
    assert_eq!(got.stroke.with_alpha(255), Color::BLUE);
    assert!((got.width - 600.0).abs() < 0.01, "{}", got.width);
    let tool = rig.harness.state_mut().settings_mut().tool_styles[&Tool::Arrow].clone();
    assert_eq!(tool.stroke.with_alpha(255), Color::BLUE);
    assert!(tool.width <= 400.0, "the tool took width {}", tool.width);
}

/// A selected object whose style is in no Quick Style shows it as a new
/// swatch with a "+": an arrow that resizing the image made 200 px wide
/// was never edited in the panel, and had no swatch to add.
#[test]
fn a_selected_objects_new_style_can_be_added() {
    const ADD: &str = "Add this style to Quick Styles";
    let mut rig = Rig::new("selected-style-plus", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let arrow = json!({
        "kind": { "Arrow": { "a": { "x": 20, "y": 40 }, "b": { "x": 200, "y": 40 } } },
    });
    let app = rig.harness.state_mut();
    app.run(&ctx, "object.add", &arrow).unwrap();
    select_objects(app);
    app.editor_mut().tool = Tool::Arrow;
    rig.frames("a default arrow selected");
    assert_eq!(
        rig.harness.query_all_by_label(ADD).count(),
        0,
        "a built-in style offered as new"
    );

    let app = rig.harness.state_mut();
    app.run(
        &ctx,
        "image.resize",
        &json!({ "width": 4000, "height": 3000 }),
    )
    .unwrap();
    select_objects(app);
    rig.frames("the resized arrow selected");
    let style = rig.harness.state_mut().editor_mut().doc().unwrap().objects[0]
        .style
        .clone();
    assert!(style.width > 40.0, "width {}", style.width);
    rig.harness.get_by_label(ADD).click();
    rig.frames("added");
    let custom = rig.harness.state_mut().settings_mut().custom_quick_styles[&Tool::Arrow].clone();
    assert_eq!(custom, [style]);
    assert_eq!(rig.harness.query_all_by_label(ADD).count(), 0);

    // An image layer's tool has no Quick Styles: no blank swatch to add.
    let ed = rig.harness.state_mut().editor_mut();
    let layer = peekture_doc::ObjectKind::Image {
        rect: peekture_doc::Rect::from_xywh(10.0, 10.0, 50.0, 50.0),
        pixels: std::sync::Arc::new(peekture_doc::RgbaImage::new(50, 50)),
    };
    let style = peekture_doc::Style {
        width: 7.0,
        ..Default::default()
    };
    let id = ed.tab_mut().unwrap().doc.add(layer, style);
    ed.selected = Some(id);
    ed.extra.clear();
    ed.tool = Tool::Move;
    rig.frames("an image layer selected");
    assert_eq!(rig.harness.state_mut().editor_mut().selected, Some(id));
    assert_eq!(
        rig.harness.query_all_by_label(ADD).count(),
        0,
        "an image layer offered a style"
    );
}

/// A drag inside an outlined shape draws a new shape there instead of
/// grabbing the one around it (it once moved the outer shape).
#[test]
fn a_shape_is_drawn_inside_an_outlined_shape() {
    let mut rig = Rig::new("shape-in-shape", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let outer = json!({
        "kind": { "Shape": { "rect": { "min": { "x": 40, "y": 40 }, "max": { "x": 360, "y": 260 } } } },
        "style": { "fill": { "r": 0, "g": 0, "b": 0, "a": 0 } },
    });
    rig.harness
        .state_mut()
        .run(&ctx, "object.add", &outer)
        .unwrap();
    rig.harness
        .state_mut()
        .run(&ctx, "edit.deselectAll", &json!({}))
        .unwrap();
    rig.harness.state_mut().editor_mut().tool = Tool::Shape;
    rig.harness.state_mut().settings_mut().tool_styles.insert(
        Tool::Shape,
        peekture_doc::Style {
            fill: peekture_doc::Color::TRANSPARENT,
            ..Tool::Shape.default_style()
        },
    );
    rig.frames("shape tool");
    let canvas = rig
        .harness
        .query_all_by_label("Canvas")
        .find_map(|n| n.accesskit_node().bounding_box())
        .unwrap();
    let ppp = rig.harness.ctx.pixels_per_point();
    let view = rig
        .harness
        .state_mut()
        .editor_mut()
        .tab()
        .unwrap()
        .view
        .visible
        .unwrap();
    // Document pixel → screen point.
    let at = |x: f32, y: f32| {
        let min = egui::pos2(canvas.x0 as f32, canvas.y0 as f32) / ppp;
        let size = egui::vec2(
            (canvas.x1 - canvas.x0) as f32,
            (canvas.y1 - canvas.y0) as f32,
        ) / ppp;
        min + egui::vec2(
            (x - view.min.x) / view.width() * size.x,
            (y - view.min.y) / view.height() * size.y,
        )
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    rig.harness.hover_at(at(120.0, 100.0));
    rig.harness.step();
    rig.harness.event(button(at(120.0, 100.0), true));
    rig.harness.step();
    for x in [160.0, 220.0, 260.0] {
        rig.harness.hover_at(at(x, x - 20.0));
        rig.harness.step();
    }
    rig.harness.event(button(at(260.0, 240.0), false));
    rig.frames("drawn");
    let ed = rig.harness.state_mut().editor_mut();
    let rects: Vec<peekture_doc::Rect> = ed
        .doc()
        .unwrap()
        .objects
        .iter()
        .map(|o| o.bounds())
        .collect();
    assert_eq!(rects.len(), 2, "no second shape: {rects:?}");
    assert_eq!(
        rects[0],
        peekture_doc::Rect::from_xywh(40.0, 40.0, 320.0, 220.0),
        "the outer shape moved"
    );
    let inner = rects[1];
    assert!(
        (inner.min.x - 120.0).abs() < 2.0 && (inner.max.y - 240.0).abs() < 2.0,
        "{inner:?}"
    );
}

/// The wheel and the middle button move the image only along an axis where
/// it is larger than the canvas, and only until its edge shows (an image
/// that fitted could be pushed anywhere, even off screen).
#[test]
fn the_image_moves_only_along_an_axis_it_overflows() {
    let mut rig = Rig::new("pan", false, 1.0);
    rig.frames("opened");
    let canvas = rig
        .harness
        .query_all_by_label("Canvas")
        .find_map(|n| n.accesskit_node().bounding_box())
        .unwrap();
    let size = egui::vec2(
        (canvas.x1 - canvas.x0) as f32,
        (canvas.y1 - canvas.y0) as f32,
    );
    let middle = egui::pos2(
        (canvas.x0 + canvas.x1) as f32 / 2.0,
        (canvas.y0 + canvas.y1) as f32 / 2.0,
    );
    let pan = |rig: &mut Rig| rig.harness.state_mut().editor_mut().tab().unwrap().view.pan;
    let wheel = |rig: &mut Rig, delta: egui::Vec2| {
        rig.harness.hover_at(middle);
        rig.harness.step();
        for _ in 0..4 {
            rig.harness.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta,
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            });
            rig.harness.step();
        }
        rig.frames("wheel");
        // The wheel's smoothing runs out over a few more frames.
        for _ in 0..30 {
            rig.harness.step();
        }
    };
    let middle_drag = |rig: &mut Rig, by: egui::Vec2| {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Middle,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        rig.harness.hover_at(middle);
        rig.harness.step();
        rig.harness.event(button(middle, true));
        rig.harness.step();
        for i in 1..=5 {
            rig.harness.hover_at(middle + by * (i as f32 / 5.0));
            rig.harness.step();
        }
        rig.harness.event(button(middle + by, false));
        rig.frames("middle drag");
    };

    // 400 × 300 at 100 %: the whole image is in view, nothing moves it.
    assert_eq!(pan(&mut rig), egui::Vec2::ZERO);
    wheel(&mut rig, egui::vec2(300.0, -300.0));
    assert_eq!(pan(&mut rig), egui::Vec2::ZERO, "the wheel moved it");
    middle_drag(&mut rig, egui::vec2(150.0, 120.0));
    assert_eq!(
        pan(&mut rig),
        egui::Vec2::ZERO,
        "the middle button moved it"
    );

    // Zoomed until it is taller than the canvas but still narrower: up and
    // down only, and only until its edge (plus the margin) shows.
    let zoom = (size.y + 100.0) / 300.0;
    assert!(400.0 * zoom + 48.0 < size.x, "canvas {size:?} too narrow");
    rig.harness
        .state_mut()
        .editor_mut()
        .tab_mut()
        .unwrap()
        .view
        .zoom = zoom;
    rig.frames("zoomed");
    let room_y = (300.0 * zoom + 48.0 - size.y) / 2.0;
    wheel(&mut rig, egui::vec2(400.0, -400.0));
    let p = pan(&mut rig);
    assert_eq!(p.x, 0.0, "moved sideways: {p:?}");
    assert!((p.y + room_y).abs() < 0.5, "{p:?}, room {room_y}");
    middle_drag(&mut rig, egui::vec2(-200.0, 2.0 * room_y + 300.0));
    let p = pan(&mut rig);
    assert_eq!(p.x, 0.0, "moved sideways: {p:?}");
    assert!((p.y - room_y).abs() < 0.5, "{p:?}, room {room_y}");
}

/// Undoing a Cut Out (or any edit that changed the image size) keeps the
/// zoom the user chose; an image that was all in view stays all in view.
/// Undo once re-fitted the image to the window every time.
#[test]
fn undo_keeps_the_zoom_when_the_image_changes_size() {
    use peekture_engine::ops;
    let mut rig = Rig::new("undo-zoom", false, 1.0);
    rig.frames("opened");
    let canvas = rig
        .harness
        .query_all_by_label("Canvas")
        .find_map(|n| n.accesskit_node().bounding_box())
        .unwrap();
    let height = (canvas.y1 - canvas.y0) as f32;
    let ctx = rig.harness.ctx.clone();
    let zoom = |rig: &mut Rig| {
        rig.harness
            .state_mut()
            .editor_mut()
            .tab()
            .unwrap()
            .view
            .zoom
    };
    // Zoom to `z`, take 100 rows out of the 300 as the Cut Out tool does,
    // then undo it.
    let cut_and_undo = |rig: &mut Rig, z: f32| {
        let ed = rig.harness.state_mut().editor_mut();
        ed.tab_mut().unwrap().view.zoom = z;
        rig.frames("zoomed");
        let ed = rig.harness.state_mut().editor_mut();
        ed.edit("Cut Out", |d| {
            ops::cut_out(d, false, 100.0, 200.0, ops::Seam::Straight, 1);
        });
        rig.frames("cut");
        assert_eq!(
            rig.harness.state_mut().editor_mut().doc().unwrap().height(),
            200
        );
        assert_eq!(zoom(rig), z, "the cut changed the zoom");
        rig.harness
            .state_mut()
            .run(&ctx, "edit.undo", &json!({}))
            .unwrap();
        rig.frames("undone");
        assert_eq!(
            rig.harness.state_mut().editor_mut().doc().unwrap().height(),
            300
        );
        zoom(rig)
    };

    // Zoomed in past the window: undo keeps the zoom.
    assert_eq!(cut_and_undo(&mut rig, 3.0), 3.0, "zoomed in");
    // All in view before and after: undo keeps the zoom.
    assert_eq!(cut_and_undo(&mut rig, 1.0), 1.0, "all in view");
    // All in view only while cut: undo zooms out just enough to show it
    // whole (the fitted zoom), not back to some other zoom.
    let z = (height - 48.0) / 250.0;
    let got = cut_and_undo(&mut rig, z);
    let fit = (height - 48.0) / 300.0;
    assert!(
        got < z && (got - fit).abs() < 0.01,
        "{got} (fit {fit}, was {z})"
    );
}

/// Screen point of document pixel (`x`, `y`) in the current view.
fn screen_at(rig: &mut Rig, x: f32, y: f32) -> egui::Pos2 {
    let canvas = rig
        .harness
        .query_all_by_label("Canvas")
        .find_map(|n| n.accesskit_node().bounding_box())
        .unwrap();
    let ppp = rig.harness.ctx.pixels_per_point();
    let view = rig
        .harness
        .state_mut()
        .editor_mut()
        .tab()
        .unwrap()
        .view
        .visible
        .unwrap();
    let min = egui::pos2(canvas.x0 as f32, canvas.y0 as f32) / ppp;
    let size = egui::vec2(
        (canvas.x1 - canvas.x0) as f32,
        (canvas.y1 - canvas.y0) as f32,
    ) / ppp;
    min + egui::vec2(
        (x - view.min.x) / view.width() * size.x,
        (y - view.min.y) / view.height() * size.y,
    )
}

/// Presses at document point `from`, drags to `to` and lets go.
fn drag_doc(rig: &mut Rig, from: (f32, f32), to: (f32, f32)) {
    let (a, b) = (screen_at(rig, from.0, from.1), screen_at(rig, to.0, to.1));
    rig.harness.hover_at(a);
    rig.harness.step();
    // The keys held, as a window sends them.
    let modifiers = rig.harness.ctx.input(|i| i.modifiers);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    rig.harness.event(button(a, true));
    rig.harness.step();
    for i in 1..=6 {
        rig.harness.hover_at(a + (b - a) * (i as f32 / 6.0));
        rig.harness.step();
    }
    rig.harness.event(button(b, false));
    rig.frames("dragged");
}

/// A dragged object is drawn only as large as it shows: zoomed out, at
/// screen resolution, inside the image as far past it. It was drawn at
/// full resolution inside the third past the image, so dragging back in
/// while zoomed out lagged, and an arrow across a 9000 px image was a
/// picture wider than the graphics card's texture limit.
#[test]
fn a_dragged_object_costs_only_its_part_on_screen() {
    let held = |rig: &mut Rig, from: (f32, f32), to: (f32, f32)| {
        let start = screen_at(rig, from.0, from.1);
        rig.harness.hover_at(start);
        rig.harness.step();
        rig.harness.event(egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        rig.harness.step();
        for i in 1..=4 {
            let at = screen_at(rig, from.0 + (to.0 - from.0) * i as f32 / 4.0, to.1);
            rig.harness.hover_at(at);
            rig.harness.step();
        }
        rig.harness.step();
        let size = rig
            .harness
            .state_mut()
            .editor_mut()
            .cache
            .overlay
            .as_ref()
            .map(|(tex, _)| tex.size());
        rig.escape();
        size
    };
    let zoom = |rig: &mut Rig, z: f32| {
        rig.harness
            .state_mut()
            .editor_mut()
            .tab_mut()
            .unwrap()
            .view
            .zoom = z;
        rig.frames("zoomed");
    };
    let mut rig = Rig::new("on-screen", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Arrow;
    zoom(&mut rig, 0.25);
    // 450 image pixels at 25 %: about 115 on screen, with head and shadow
    // room. At full resolution: about 530.
    let near = held(&mut rig, (50.0, 150.0), (500.0, 150.0));
    assert!(near.is_some_and(|[w, _]| w > 100 && w < 200), "{near:?}");

    let ctx = rig.harness.ctx.clone();
    rig.harness
        .state_mut()
        .run(
            &ctx,
            "file.newImage",
            &json!({ "width": 9000, "height": 300 }),
        )
        .unwrap();
    rig.frames("wide image");
    zoom(&mut rig, 0.1);
    let max = ctx.input(|i| i.max_texture_side);
    let across = held(&mut rig, (100.0, 150.0), (8900.0, 150.0));
    assert!(
        across.is_some_and(|[w, h]| w <= max && h <= max && w < 1200),
        "{across:?}, texture limit {max}"
    );
}

/// Closing the last capture frees its picture: the canvas kept it, its
/// tiles and its cached base for good, so closing captures to make room
/// freed nothing.
#[test]
fn closing_a_capture_frees_its_picture() {
    let mut rig = Rig::new("close-frees", false, 1.0);
    rig.frames("shown");
    assert!(!rig.harness.state_mut().editor_mut().cache.pixels.is_empty());
    let ctx = rig.harness.ctx.clone();
    while !rig.harness.state_mut().editor_mut().tabs.is_empty() {
        rig.harness
            .state_mut()
            .run(&ctx, "file.close", &json!({ "discard": true }))
            .unwrap();
    }
    rig.frames("closed");
    let ed = rig.harness.state_mut().editor_mut();
    assert!(ed.cache.pixels.is_empty(), "the picture is kept");
    assert!(ed.cache.tiles.is_empty() && ed.cache.level_image.is_none());
}

/// With too little memory free, the first arrow on a large capture with
/// nothing drawn on it is not drawn: it needs a rendered copy of the image.
#[test]
fn the_first_object_on_a_large_capture_needs_room() {
    fn low() -> Option<peekture_engine::memory::MemoryStatus> {
        Some(peekture_engine::memory::MemoryStatus {
            available: 1 << 20,
            physical: 1 << 20,
            total: 8 << 30,
        })
    }
    let mut rig = Rig::new("first-object", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness
        .state_mut()
        .run(
            &ctx,
            "file.newImage",
            &json!({ "width": 5000, "height": 4000 }),
        )
        .unwrap();
    rig.frames("large image");
    let ed = rig.harness.state_mut().editor_mut();
    ed.memory = low;
    ed.tool = Tool::Arrow;
    rig.frames("arrow tool");
    drag_doc(&mut rig, (500.0, 500.0), (2000.0, 1500.0));
    let ed = rig.harness.state_mut().editor_mut();
    assert!(ed.doc().unwrap().objects.is_empty(), "drawn anyway");
    let status = ed
        .status
        .as_ref()
        .map(|(s, _)| s.clone())
        .unwrap_or_default();
    assert!(status.contains("memory"), "{status}");
}

/// At 100 % only the part of a long capture on screen (and a ring around
/// it) is on the graphics card, wherever it is scrolled to. The whole image
/// was uploaded at once: a large capture then took about three more copies
/// of itself.
#[test]
fn only_the_tiles_on_screen_are_uploaded() {
    let mut rig = Rig::new("tiles", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness
        .state_mut()
        .run(
            &ctx,
            "file.newImage",
            &json!({ "width": 2000, "height": 20000 }),
        )
        .unwrap();
    rig.frames("long image");
    let canvas_texels = |rig: &mut Rig| -> usize {
        let ctx = rig.harness.ctx.clone();
        let tm = ctx.tex_manager();
        let tm = tm.read();
        tm.allocated()
            .filter(|(_, m)| m.name.starts_with("canvas-") && m.name != "canvas-live")
            .map(|(_, m)| m.size[0] * m.size[1])
            .sum()
    };
    let at = |rig: &mut Rig, y: f32| {
        let t = rig.harness.state_mut().editor_mut().tab_mut().unwrap();
        t.view.zoom = 1.0;
        t.view.pan = egui::vec2(0.0, y);
        for _ in 0..10 {
            rig.harness.step();
        }
    };
    // The image is 40 M pixels. The canvas (about 1360 × 860) shows up to 2
    // rows of the 2 columns of 1024 px tiles; one more row is loaded on each
    // side and two are kept: at most 6 × 2 tiles, about 12.6 M.
    for y in [10_000.0, 0.0, -10_000.0] {
        at(&mut rig, y);
        let texels = canvas_texels(&mut rig);
        assert!(
            texels > 0 && texels <= 13_000_000,
            "at {y}: {texels} texels"
        );
    }
}

/// A capture with nothing drawn on it (opaque, no objects or effects) is
/// shown from the document's own pixels: a large one was in memory three
/// times (the document, the renderer's copy, the canvas picture). With an
/// object on it the canvas shows a rendered picture again.
#[test]
fn a_plain_capture_is_shown_without_a_copy() {
    use peekture_ui::editor::CanvasPixels;
    let mut rig = Rig::new("plain", false, 1.0);
    rig.frames("shown");
    let shared = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        let base = std::sync::Arc::as_ptr(&ed.doc().unwrap().base);
        match &ed.cache.pixels {
            CanvasPixels::Shared(img) => std::sync::Arc::as_ptr(img) == base,
            CanvasPixels::Owned(_) => false,
        }
    };
    assert!(shared(&mut rig), "the plain capture is copied");
    rig.harness.state_mut().editor_mut().tool = Tool::Arrow;
    rig.frames("arrow tool");
    drag_doc(&mut rig, (50.0, 50.0), (200.0, 150.0));
    assert!(!shared(&mut rig), "the arrow is not drawn");
}

/// An object only moved is drawn once when the move starts; after that
/// its picture just follows the pointer. A large one was drawn and sent to
/// the graphics card again every frame of the move.
#[test]
fn a_moved_object_is_not_drawn_again() {
    let mut rig = Rig::new("move-once", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Arrow;
    rig.frames("arrow tool");
    drag_doc(&mut rig, (50.0, 50.0), (350.0, 250.0));
    rig.harness.state_mut().editor_mut().set_tool(Tool::Move);
    rig.frames("move tool");
    let start = screen_at(&mut rig, 200.0, 150.0);
    rig.harness.hover_at(start);
    rig.harness.step();
    rig.harness.event(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    rig.harness.step();
    let state = |rig: &mut Rig| {
        let c = &rig.harness.state_mut().editor_mut().cache;
        (c.overlay_renders, c.overlay.as_ref().map(|(_, r)| r.min))
    };
    let mut seen = Vec::new();
    for i in 1..=5 {
        let at = screen_at(&mut rig, 200.0 + 10.0 * i as f32, 150.0);
        rig.harness.hover_at(at);
        rig.harness.step();
        seen.push(state(&mut rig));
    }
    // The move starts once the pointer has gone a few pixels.
    let moving: Vec<_> = seen.iter().filter(|(_, at)| at.is_some()).collect();
    assert!(moving.len() >= 3, "{seen:?}");
    assert!(
        moving.iter().all(|(n, _)| *n == moving[0].0),
        "drawn again: {seen:?}"
    );
    let xs: Vec<f32> = moving.iter().map(|(_, at)| at.unwrap().x).collect();
    assert!(
        xs.windows(2).all(|w| w[1] - w[0] > 5.0),
        "picture stays: {xs:?}"
    );
    rig.escape();
}

/// Drawing or dragging an object drawn from the pixels below it (a blur, a
/// spotlight, the highlighter) draws only the part of the picture that
/// changed, frame by frame, at full size and zoomed out, and the picture is
/// every frame what a full render of the document shows. Every frame was a
/// full render of the image and its upload: on a long capture, a stutter.
#[test]
fn dragging_a_blur_draws_only_what_changed() {
    let mut rig = Rig::new("region", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness
        .state_mut()
        .run(
            &ctx,
            "file.newImage",
            &json!({ "width": 1600, "height": 3000 }),
        )
        .unwrap();
    if let Some(t) = rig.harness.state_mut().editor_mut().tab_mut() {
        t.doc.base = std::sync::Arc::new(image::RgbaImage::from_fn(1600, 3000, |x, y| {
            image::Rgba([
                (x * 7 % 256) as u8,
                (y * 5 % 256) as u8,
                ((x ^ y) % 256) as u8,
                255,
            ])
        }));
        t.version += 1;
    }
    rig.frames("pattern");
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for (tool, zoom) in [
        (Tool::Blur, 1.0),
        (Tool::Spotlight, 1.0),
        (Tool::Highlight, 1.0),
        (Tool::Highlight, 0.3),
        (Tool::Blur, 0.3),
        (Tool::Magnify, 0.3),
    ] {
        // The highlighter: a rectangle at 100 %, a stroke zoomed out.
        set_freehand(&mut rig, zoom < 1.0);
        let ed = rig.harness.state_mut().editor_mut();
        ed.tool = tool;
        // A fresh object each time, not a handle of the last one.
        ed.selected = None;
        ed.extra.clear();
        let tab = ed.tab_mut().unwrap();
        tab.doc.objects.clear();
        tab.version += 1;
        ed.tab_mut().unwrap().view.zoom = zoom;
        rig.frames("tool");
        // Around the middle of the image, on screen at 100 %.
        let (from, to) = ((600.0, 1350.0), (950.0, 1650.0));
        let a = screen_at(&mut rig, from.0, from.1);
        rig.harness.hover_at(a);
        rig.harness.step();
        rig.harness.event(button(a, true));
        rig.harness.step();
        let mut regions = Vec::new();
        for i in 1..=6 {
            let t = i as f32 / 6.0;
            let p = screen_at(
                &mut rig,
                from.0 + (to.0 - from.0) * t,
                from.1 + (to.1 - from.1) * t * t,
            );
            rig.harness.hover_at(p);
            rig.harness.step();
            // Drawn at the start of a frame: the next one shows this move.
            rig.harness.step();
            let ed = rig.harness.state_mut().editor_mut();
            regions.push(ed.cache.region_renders);
            // The picture is the document's, every pixel.
            let doc = ed.doc().unwrap().clone();
            let want = peekture_render::RenderCache::new()
                .render_display(&doc, &peekture_render::RenderOptions::default());
            assert!(
                ed.cache.pixels.bytes() == want.data.as_slice(),
                "{tool:?} at {zoom}: frame {i} differs"
            );
            if let Some((level, (data, lw, lh))) = ed.cache.level.zip(ed.cache.level_image.as_ref())
            {
                let (mut d, mut w, mut h) = (want.data.clone(), 1600, 3000);
                for _ in 0..level {
                    (d, w, h) = peekture_ui::editor::canvas::halve(&d, w, h);
                }
                assert!(
                    (w, h) == (*lw, *lh) && &d == data,
                    "{tool:?}: level {level} differs"
                );
            }
        }
        let objects = rig
            .harness
            .state_mut()
            .editor_mut()
            .doc()
            .unwrap()
            .objects
            .clone();
        assert!(
            matches!(&objects[..], [o] if !peekture_render::is_layered(o)),
            "{tool:?}: {objects:?}"
        );
        if tool == Tool::Spotlight {
            // Restyled while held: its dimming changes everywhere, not only
            // where it is.
            let ed = rig.harness.state_mut().editor_mut();
            let tab = ed.tab_mut().unwrap();
            for o in &mut tab.doc.objects {
                o.style.dim = 0.9;
            }
            tab.version += 1;
            rig.harness.step();
            rig.harness.step();
            let ed = rig.harness.state_mut().editor_mut();
            let doc = ed.doc().unwrap().clone();
            assert!(matches!(
                doc.objects[..],
                [peekture_doc::Object {
                    kind: peekture_doc::ObjectKind::Spotlight { .. },
                    ..
                }]
            ));
            let want = peekture_render::RenderCache::new()
                .render_display(&doc, &peekture_render::RenderOptions::default());
            assert!(
                ed.cache.pixels.bytes() == want.data.as_slice(),
                "restyled spotlight"
            );
        }
        let end = screen_at(&mut rig, to.0, to.1);
        rig.harness.event(button(end, false));
        rig.frames("placed");
        // Drawn in part from the second move on (the first adds the object).
        let parts = regions.windows(2).filter(|w| w[1] > w[0]).count();
        assert!(parts >= 4, "{tool:?} at {zoom}: drawn in part {regions:?}");
    }
}

/// A step of a style slider draws only the object: each was
/// a full render of the image and its upload, 0.1 s on a 4K one.
#[test]
fn a_step_of_a_style_draws_only_the_object() {
    let mut rig = Rig::new("style-step", false, 1.0);
    let ed = rig.harness.state_mut().editor_mut();
    let tab = ed.tab_mut().unwrap();
    let line = |y: f32| peekture_doc::ObjectKind::Line {
        a: peekture_doc::Pt::new(20.0, y),
        b: peekture_doc::Pt::new(60.0, y),
    };
    tab.doc.add(line(20.0), Tool::Line.default_style());
    tab.doc.add(line(200.0), Tool::Line.default_style());
    tab.version += 1;
    // The picture is the document's, every pixel; and how often a part was drawn.
    let shown = |rig: &mut Rig, what: &str| {
        rig.frames("changed");
        let ed = rig.harness.state_mut().editor_mut();
        let want = peekture_render::RenderCache::new().render_display(
            ed.doc().unwrap(),
            &peekture_render::RenderOptions::default(),
        );
        assert!(ed.cache.pixels.bytes() == want.data.as_slice(), "{what}");
        ed.cache.region_renders
    };
    let mut parts = shown(&mut rig, "lines");
    for width in [3.0, 5.0, 2.0] {
        let ed = rig.harness.state_mut().editor_mut();
        ed.edit("Change Style", |d| d.objects[0].style.width = width);
        parts += 1;
        assert_eq!(shown(&mut rig, "width"), parts, "{width}");
    }
    // An object fewer: all of it is drawn.
    let ed = rig.harness.state_mut().editor_mut();
    ed.edit("Delete", |d| {
        d.objects.pop();
    });
    assert_eq!(shown(&mut rig, "deleted"), parts);
}

/// Each pixel is the mean of the up to four it stands for.
#[test]
fn halving_takes_the_mean_of_four() {
    for (w, h) in [(1usize, 1usize), (1, 5), (6, 1), (7, 5), (64, 40)] {
        let data: Vec<u8> = (0..w * h * 4).map(|i| (i * 37 % 251) as u8).collect();
        let (out, w2, h2) = peekture_ui::editor::canvas::halve(&data, w, h);
        assert_eq!(
            (w2, h2, out.len()),
            (w.div_ceil(2), h.div_ceil(2), w2 * h2 * 4)
        );
        for (i, v) in out.iter().enumerate() {
            let (x, y, c) = (i / 4 % w2 * 2, i / 4 / w2 * 2, i % 4);
            let at =
                |x: usize, y: usize| u32::from(data[(y.min(h - 1) * w + x.min(w - 1)) * 4 + c]);
            let sum = at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1);
            assert_eq!(u32::from(*v), (sum + 2) / 4, "{w} x {h} at {i}");
        }
    }
}

/// A box resized past its other edge turns over: that edge stays where it
/// was and the box grows the other way, for a blur (by a side and by a
/// corner) and for the crop box. Past it, the edge being dragged became the
/// fixed one and the box jumped to wherever the pointer went.
#[test]
fn a_box_resized_past_its_other_edge_turns_over() {
    let mut rig = Rig::new("turn-over", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Blur;
    rig.frames("blur tool");
    drag_doc(&mut rig, (100.0, 100.0), (300.0, 200.0));
    let rect = |rig: &mut Rig| {
        let objects = &rig.harness.state_mut().editor_mut().doc().unwrap().objects;
        match &objects[..] {
            [o] => match o.kind {
                peekture_doc::ObjectKind::Blur { rect } => {
                    [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(f32::round)
                }
                ref k => panic!("not a blur: {k:?}"),
            },
            _ => panic!("{objects:?}"),
        }
    };
    assert_eq!(rect(&mut rig), [100.0, 100.0, 300.0, 200.0]);
    select_last(&mut rig);
    // The right side, past the left one.
    drag_doc(&mut rig, (300.0, 150.0), (40.0, 150.0));
    assert_eq!(rect(&mut rig), [40.0, 100.0, 100.0, 200.0]);
    // The top left corner, past the bottom right one.
    drag_doc(&mut rig, (40.0, 100.0), (160.0, 260.0));
    assert_eq!(rect(&mut rig), [100.0, 200.0, 160.0, 260.0]);

    // A pointer added with the callout's dot is dragged as it was added,
    // not reset to the callout as the drag began (it had no such pointer).
    {
        let ed = rig.harness.state_mut().editor_mut();
        ed.selected = None;
        let tab = ed.tab_mut().unwrap();
        tab.doc.objects.clear();
        tab.version += 1;
        ed.tool = Tool::Callout;
    }
    rig.frames("callout tool");
    drag_doc(&mut rig, (120.0, 120.0), (300.0, 220.0));
    // A new callout is typed in first: done typing, it stays selected.
    {
        let ed = rig.harness.state_mut().editor_mut();
        ed.text_edit = None;
        ed.tool = Tool::Move;
        let id = ed.doc().unwrap().objects.first().map(|o| o.id);
        ed.selected = id;
    }
    rig.frames("callout selected");
    // The dot is drawn 20 screen points beside the only pointer, away from
    // the box (left of it here).
    let tail = {
        let objects = &rig.harness.state_mut().editor_mut().doc().unwrap().objects;
        match &objects[..] {
            [o] => match o.kind {
                peekture_doc::ObjectKind::Callout { tail, rect, .. } => {
                    assert!(tail.x < rect.normalized().center().x, "{tail:?} {rect:?}");
                    tail
                }
                ref k => panic!("not a callout: {k:?}"),
            },
            _ => panic!("{objects:?}"),
        }
    };
    let per_point = screen_at(&mut rig, 101.0, 0.0).x - screen_at(&mut rig, 100.0, 0.0).x;
    let dot = (tail.x - 20.0 / per_point, tail.y);
    drag_doc(&mut rig, dot, (60.0, 260.0));
    let tails = match &rig.harness.state_mut().editor_mut().doc().unwrap().objects[..] {
        [o] => match &o.kind {
            peekture_doc::ObjectKind::Callout { extra_tails, .. } => extra_tails.clone(),
            k => panic!("not a callout: {k:?}"),
        },
        objects => panic!("{objects:?}"),
    };
    assert!(
        tails
            .iter()
            .any(|t| t.distance(peekture_doc::Pt::new(60.0, 260.0)) < 1.0),
        "{tails:?}"
    );

    rig.harness.state_mut().editor_mut().tool = Tool::Crop;
    rig.frames("crop tool");
    let crop = |rig: &mut Rig| {
        let r = rig.harness.state_mut().editor_mut().crop.unwrap();
        [r.min.x, r.min.y, r.max.x, r.max.y].map(f32::round)
    };
    drag_doc(&mut rig, (400.0, 150.0), (200.0, 150.0));
    assert_eq!(crop(&mut rig), [0.0, 0.0, 200.0, 300.0]);
    // The left side, past the right one.
    drag_doc(&mut rig, (0.0, 150.0), (300.0, 150.0));
    assert_eq!(crop(&mut rig), [200.0, 0.0, 300.0, 300.0]);
    rig.escape();
}

/// The status bar's message, empty when there is none.
fn status(rig: &mut Rig) -> String {
    let status = &rig.harness.state_mut().editor_mut().status;
    status.as_ref().map(|(s, _)| s.clone()).unwrap_or_default()
}

/// Puts the canvas at `zoom`, to reach far outside the image.
fn zoom_to(rig: &mut Rig, zoom: f32) {
    let ed = rig.harness.state_mut().editor_mut();
    ed.tab_mut().unwrap().view.zoom = zoom;
    rig.frames("zoomed");
}

/// A new object starts on the image or at most a third of it (at least
/// 100 px) outside; from there it is drawn, and later moved and resized, as
/// far as the user likes: the canvas grows to hold it, in the same undo step.
/// An arrow drawn far out, or an object moved there, was not placed.
#[test]
fn only_the_start_of_an_object_must_be_near_the_image() {
    let mut rig = Rig::new("reach", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness.state_mut().editor_mut().tool = Tool::Arrow;
    zoom_to(&mut rig, 0.1);
    let size = |rig: &mut Rig| {
        let d = rig.harness.state_mut().editor_mut().doc().unwrap();
        (d.width() as f32, d.height() as f32)
    };
    let objects = |rig: &mut Rig| object_boxes(rig).len();
    // An outline and a shadow reach a little past the object.
    let near = |got: f32, want: f32| got >= want && got <= want + 60.0;

    // Held, the arrow is drawn as it would be placed, near or far. Far out
    // its picture is made at screen resolution, the part on screen only: at
    // full resolution it grew with the distance and dragging lagged.
    let held = |rig: &mut Rig, x: f32| {
        let at = screen_at(rig, x, 150.0);
        rig.harness.hover_at(at);
        rig.harness.step();
        rig.harness.step();
        let ed = rig.harness.state_mut().editor_mut();
        ed.cache.overlay.as_ref().map(|(tex, _)| tex.size())
    };
    let start = screen_at(&mut rig, 200.0, 150.0);
    rig.harness.hover_at(start);
    rig.harness.step();
    rig.harness.event(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    rig.harness.step();
    assert!(held(&mut rig, 450.0).is_some(), "near: not drawn");
    // 3800 image pixels at 10 %: about 380 on screen.
    let far = held(&mut rig, 4000.0);
    assert!(far.is_some_and(|[w, _]| w > 300 && w < 600), "far: {far:?}");
    assert!(held(&mut rig, 450.0).is_some(), "near again: not drawn");
    rig.escape();
    assert_eq!(objects(&mut rig), 0);
    let release = screen_at(&mut rig, 450.0, 150.0);
    rig.harness.event(egui::Event::PointerButton {
        pos: release,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    rig.frames("let go");
    assert_eq!(objects(&mut rig), 0, "Escape cancelled the arrow");

    // Three times the width outside.
    drag_doc(&mut rig, (200.0, 150.0), (1600.0, 150.0));
    let (w, _) = size(&mut rig);
    assert!(objects(&mut rig) == 1 && near(w, 1600.0), "{w}");
    assert_eq!(undo_steps(&mut rig), 1);
    let app = rig.harness.state_mut();
    app.run(&ctx, "edit.undo", &json!({})).unwrap();
    rig.frames("undone");
    assert_eq!((objects(&mut rig), size(&mut rig)), (0, (400.0, 300.0)));

    // 400 wide: a third is 133 px. Started past it, nothing is placed.
    for tool in [
        Tool::Arrow,
        Tool::Line,
        Tool::Shape,
        Tool::Pen,
        Tool::Highlight,
        Tool::Blur,
        Tool::Spotlight,
        Tool::Magnify,
        Tool::Stamp,
        Tool::Step,
        Tool::Text,
        Tool::Callout,
    ] {
        let ed = rig.harness.state_mut().editor_mut();
        ed.status = None;
        ed.set_tool(tool);
        rig.frames("tool");
        drag_doc(&mut rig, (700.0, 150.0), (200.0, 200.0));
        let got = status(&mut rig);
        assert!(got.contains("not placed"), "{tool:?}: {got}");
        assert_eq!(objects(&mut rig), 0, "{tool:?}");
        assert_eq!(undo_steps(&mut rig), 0, "{tool:?}");
        assert!(rig.harness.state().editor().text_edit.is_none(), "{tool:?}");
    }

    // Started outside, but near, and not on a square that enlarges the image:
    // placed.
    rig.harness.state_mut().editor_mut().set_tool(Tool::Shape);
    rig.frames("shape tool");
    drag_doc(&mut rig, (520.0, 295.0), (200.0, 120.0));
    assert_eq!(objects(&mut rig), 1);

    // Moved and resized far out, each in one step.
    rig.harness.state_mut().editor_mut().set_tool(Tool::Move);
    rig.frames("move tool");
    let [x0, y0, x1, y1] = object_boxes(&mut rig)[0];
    let middle = (x0 + x1) / 2.0;
    drag_doc(&mut rig, (middle, y0), (middle, y0 + 1500.0));
    let (_, h) = size(&mut rig);
    assert!(near(h, y1 + 1500.0), "moved: {h}");
    assert_eq!(undo_steps(&mut rig), 2);
    let [_, _, x1, y1] = object_boxes(&mut rig)[0];
    drag_doc(&mut rig, (x1, y1), (x1 + 1500.0, y1 + 100.0));
    let (w, _) = size(&mut rig);
    assert!(near(w, x1 + 1500.0), "resized: {w}");
    assert_eq!(undo_steps(&mut rig), 3);
}

/// What the canvas has no memory to grow around is not placed, moved or
/// resized: the drag is undone and the status bar says why. The canvas stayed
/// as it was, with the object out of sight.
#[test]
fn a_drag_without_memory_to_grow_changes_nothing() {
    fn low() -> Option<peekture_engine::memory::MemoryStatus> {
        Some(peekture_engine::memory::MemoryStatus {
            available: 1 << 20,
            physical: 1 << 20,
            total: 8 << 30,
        })
    }
    let mut rig = Rig::new("no-room-to-grow", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let large = json!({ "width": 3000, "height": 300 });
    let app = rig.harness.state_mut();
    app.run(&ctx, "file.newImage", &large).unwrap();
    app.editor_mut().memory = low;
    rig.frames("large");
    zoom_to(&mut rig, 0.1);
    let refused = |rig: &mut Rig, what: &str, from: (f32, f32), to: (f32, f32)| {
        let ed = rig.harness.state_mut().editor_mut();
        ed.status = None;
        let (doc, selection) = (ed.doc().unwrap().clone(), ed.selection());
        let steps = undo_steps(rig);
        drag_doc(rig, from, to);
        let got = status(rig);
        assert!(got.contains("GB of memory"), "{what}: {got}");
        assert_eq!(undo_steps(rig), steps, "{what}");
        let ed = rig.harness.state_mut().editor_mut();
        assert!(ed.doc().unwrap().same_as(&doc), "{what}");
        assert_eq!(ed.selection(), selection, "{what}");
    };
    for tool in [Tool::Arrow, Tool::Pen, Tool::Text, Tool::Step] {
        rig.harness.state_mut().editor_mut().set_tool(tool);
        rig.frames("tool");
        refused(&mut rig, "drawn", (1500.0, 100.0), (1600.0, 3600.0));
        assert!(rig.harness.state().editor().text_edit.is_none());
    }
    rig.harness.state_mut().editor_mut().set_tool(Tool::Shape);
    rig.frames("shape tool");
    drag_doc(&mut rig, (1000.0, 50.0), (1800.0, 250.0));
    select_last(&mut rig);
    // Its edges snapped to the image's; grabbed between two handles.
    let [_, top, right, bottom] = object_boxes(&mut rig)[0];
    refused(&mut rig, "resized", (right, bottom), (1900.0, 3600.0));
    refused(&mut rig, "moved", (1600.0, top), (1600.0, 3600.0));
}

/// Clicks the widget whose label contains `text`, holding `mods`.
fn click_with(rig: &mut Rig, text: &str, mods: egui::Modifiers, button: egui::PointerButton) {
    rig.harness
        .get_by_label_contains(text)
        .click_button_modifiers(button, mods);
    rig.frames(text);
}

#[test]
fn several_captures_are_picked_in_the_tray_and_closed_together() {
    use egui::{Modifiers, PointerButton};
    let mut rig = Rig::new("tray-pick", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    for i in 1..=4 {
        rig.harness
            .state_mut()
            .run(
                &ctx,
                "file.newImage",
                &json!({ "width": 400 + i, "height": 300 }),
            )
            .unwrap();
    }
    rig.frames("five captures");
    let picked = |rig: &Rig| {
        let mut v: Vec<u32> = rig
            .harness
            .state()
            .editor()
            .tray_selection
            .items()
            .iter()
            .filter_map(|id| {
                let ed = rig.harness.state().editor();
                ed.tabs.iter().find(|t| t.id == *id).map(|t| t.doc.width())
            })
            .collect();
        v.sort_unstable();
        v
    };
    // The newest (404) is active and picked; Ctrl+click adds 402, Shift+
    // click picks the run from 402 down to 400 (the strip runs newest first).
    assert_eq!(picked(&rig), [404]);
    click_with(
        &mut rig,
        "(402 × 300)",
        Modifiers::COMMAND,
        PointerButton::Primary,
    );
    assert_eq!(picked(&rig), [402, 404]);
    // The shown capture stays the newest, and stays picked.
    click_with(
        &mut rig,
        "(400 × 300)",
        Modifiers::SHIFT,
        PointerButton::Primary,
    );
    let active = |rig: &Rig| {
        let ed = rig.harness.state().editor();
        ed.active
            .and_then(|i| ed.tabs.get(i))
            .map(|t| t.doc.width())
    };
    assert_eq!(active(&rig), Some(404));
    assert_eq!(picked(&rig), [400, 401, 402, 404]);
    // A right-click on a picked capture offers to close all of them.
    click_with(
        &mut rig,
        "(401 × 300)",
        Modifiers::NONE,
        PointerButton::Secondary,
    );
    rig.harness.get_by_label("Close 4 Captures").click();
    rig.frames("close four");
    let left: Vec<u32> = rig
        .harness
        .state()
        .editor()
        .tabs
        .iter()
        .map(|t| t.doc.width())
        .collect();
    assert_eq!(left, [403]);
    // A plain click picks just that one again.
    assert_eq!(picked(&rig), [403]);
}

/// A right-click on a capture other than the shown one picks that one alone:
/// the shown one was added back a frame later, and the menu offered "Close 2
/// Captures".
#[test]
fn a_right_click_on_another_capture_acts_on_that_one_alone() {
    use egui::{Modifiers, PointerButton};
    let mut rig = Rig::new("tray-right-click", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    for i in 1..=2 {
        rig.harness
            .state_mut()
            .run(
                &ctx,
                "file.newImage",
                &json!({ "width": 400 + i, "height": 300 }),
            )
            .unwrap();
    }
    rig.frames("three captures");
    click_with(
        &mut rig,
        "(401 × 300)",
        Modifiers::NONE,
        PointerButton::Secondary,
    );
    let ed = rig.harness.state().editor();
    let picked: Vec<u32> = ed
        .tray_selection
        .items()
        .iter()
        .filter_map(|id| ed.tabs.iter().find(|t| t.id == *id))
        .map(|t| t.doc.width())
        .collect();
    assert_eq!(picked, [401]);
    let shown = ed
        .active
        .and_then(|i| ed.tabs.get(i))
        .map(|t| t.doc.width());
    assert_eq!(shown, Some(402), "the shown capture stays shown");
    assert!(
        rig.harness.query_by_label("Close All").is_some(),
        "menu open"
    );
    assert!(rig.harness.query_by_label("Close 2 Captures").is_none());
    // The one picked closed, nothing is picked: the shown one is again.
    rig.escape();
    let i = rig
        .harness
        .state()
        .editor()
        .tabs
        .iter()
        .position(|t| t.doc.width() == 401)
        .unwrap();
    rig.harness
        .state_mut()
        .run(&ctx, "file.close", &json!({ "index": i, "discard": true }))
        .unwrap();
    rig.frames("closed 401");
    let ed = rig.harness.state().editor();
    let picked: Vec<u32> = ed
        .tray_selection
        .items()
        .iter()
        .filter_map(|id| ed.tabs.iter().find(|t| t.id == *id))
        .map(|t| t.doc.width())
        .collect();
    assert_eq!(picked, [402]);
}

#[test]
fn library_captures_are_picked_and_deleted_together() {
    use egui::{Modifiers, PointerButton};
    let mut rig = Rig::new("library-pick", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let files: Vec<String> = (0..4)
        .map(|i| {
            let p = rig.data.join(format!("import{i}.png"));
            image::RgbaImage::from_pixel(20 + i, 20, image::Rgba([0, 0, 255, 255]))
                .save(&p)
                .unwrap();
            p.display().to_string()
        })
        .collect();
    rig.harness
        .state_mut()
        .run(&ctx, "file.importToLibrary", &json!({ "paths": files }))
        .unwrap();
    rig.harness
        .state_mut()
        .run(&ctx, "view.library", &json!({}))
        .unwrap();
    rig.frames("library");
    let cards = |rig: &Rig| rig.harness.query_all_by_label_contains("Capture ").count();
    // How many cards show as selected.
    let header = |rig: &Rig| {
        rig.harness
            .query_all_by_label_contains("Capture ")
            .filter(|n| n.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True))
            .count()
    };
    let n = cards(&rig);
    assert!(n >= 4, "{n} cards");
    // Pick one, Ctrl+click another, Ctrl+A all; Esc lets go.
    let first = rig
        .harness
        .query_all_by_label_contains("Capture ")
        .filter_map(|n| n.accesskit_node().label())
        .collect::<Vec<_>>();
    click_with(&mut rig, &first[0], Modifiers::NONE, PointerButton::Primary);
    click_with(
        &mut rig,
        &first[2],
        Modifiers::COMMAND,
        PointerButton::Primary,
    );
    assert_eq!(header(&rig), 2);
    rig.harness
        .key_press_modifiers(Modifiers::COMMAND, egui::Key::A);
    rig.frames("select all");
    assert_eq!(header(&rig), n);
    rig.escape();
    assert_eq!(header(&rig), 0);
    // Two picked and Delete: asked first, then both go.
    click_with(&mut rig, &first[1], Modifiers::NONE, PointerButton::Primary);
    click_with(
        &mut rig,
        &first[3],
        Modifiers::COMMAND,
        PointerButton::Primary,
    );
    rig.harness.key_press(egui::Key::Delete);
    rig.frames("delete key");
    rig.harness.get_by_label("Delete").click();
    rig.frames("confirm delete");
    assert_eq!(cards(&rig), n - 2);
    let gone = [&first[1], &first[3]];
    for label in rig
        .harness
        .query_all_by_label_contains("Capture ")
        .filter_map(|n| n.accesskit_node().label())
    {
        assert!(!gone.contains(&&label), "{label} is still there");
    }
}

/// Keys go to what is on top: Delete under a dialog or an open menu leaves the
/// selected object alone, and the Escape that closes them keeps the selection.
#[test]
fn keys_under_a_dialog_or_a_menu_leave_the_canvas_alone() {
    let mut rig = Rig::new("covered", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let mut id = 0;
    rig.harness.state_mut().editor_mut().edit("Add", |d| {
        id = peekture_engine::ops::paste_image(
            d,
            image::RgbaImage::new(20, 10),
            Some(peekture_doc::Pt::new(30.0, 20.0)),
        )
    });
    rig.harness.state_mut().editor_mut().select_only(id);
    rig.frames("selected");
    let alive = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        ed.doc().is_some_and(|d| d.get(id).is_some())
    };
    let selected = |rig: &mut Rig| rig.harness.state_mut().editor_mut().selected;

    rig.harness.state_mut().invoke(&ctx, "help.about");
    rig.frames("About");
    rig.harness.key_press(egui::Key::Delete);
    rig.frames("Delete under About");
    assert!(
        alive(&mut rig),
        "Delete under About deleted the selected object"
    );
    rig.escape();
    rig.frames("About closed");
    assert_eq!(
        selected(&mut rig),
        Some(id),
        "the Escape closing About deselected"
    );

    rig.harness.get_by_label("Edit").click();
    rig.frames("Edit menu");
    rig.harness.key_press(egui::Key::Delete);
    rig.frames("Delete under the menu");
    assert!(
        alive(&mut rig),
        "Delete under the Edit menu deleted the selected object"
    );
    rig.escape();
    rig.frames("menu closed");
    assert_eq!(
        selected(&mut rig),
        Some(id),
        "the Escape closing the menu deselected"
    );

    // With nothing over it, the canvas takes the keys again.
    rig.harness.key_press(egui::Key::Delete);
    rig.frames("Delete");
    assert!(!alive(&mut rig), "Delete on the bare canvas did nothing");
}

/// Smart Redact's custom text takes one entry per line, and its box grows
/// downward a line at a time as entries are added.
#[test]
fn smart_redact_custom_text_grows_a_line_per_entry() {
    // The usual window, where the section sits at the panel's bottom edge,
    // and a tall one with room to spare below it: eight lines either way.
    for (scale, height) in [(1.0, 860.0), (1.5, 860.0), (1.0, 1800.0)] {
        custom_text_grows_at(scale, height);
    }
}

/// The Blur panel's Smart Redact button runs the `image.smartRedact` command: a
/// bug in it is reported under the command's name, not the side panel's. The
/// bug stands in for the run, which would download the recognition models.
#[test]
fn the_redact_button_is_the_redact_command() {
    let mut rig = Rig::new("redact-button", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness
        .state_mut()
        .run(&ctx, "tool.select", &json!({ "tool": "Blur" }))
        .unwrap();
    rig.frames("blur tool");
    // Smart Redact asks how much memory is free first.
    rig.harness.state_mut().editor_mut().memory = || panic!("memory (test)");
    click_smart_redact(&mut rig);
    let status = rig
        .harness
        .state_mut()
        .editor_mut()
        .status
        .as_ref()
        .map(|(s, _)| s.clone())
        .unwrap_or_default();
    assert!(status.starts_with("Smart Redact failed"), "{status}");
    // Run once, not every frame.
    let editor = rig.harness.state_mut().editor_mut();
    editor.status = None;
    editor.memory = || None;
    rig.frames("no more clicks");
    let editor = rig.harness.state_mut().editor_mut();
    assert!(editor.status.is_none() && !editor.ocr.is_busy());
}

/// The card of a Smart Redact lies over the canvas: said there only, with the
/// button in the side panel disabled and saying why. Drawing goes on beside it,
/// not under it, and Escape does not cancel.
#[test]
fn the_text_recognition_card_leaves_the_canvas_usable() {
    use egui::accesskit::Role;
    use peekture_ocr::Step;
    const TEXT: &str = "Reading text: 12 of 40 lines";
    for (n, scale) in [1.0, 1.5].into_iter().enumerate() {
        let mut rig = Rig::new(&format!("redact-card-{n}"), n == 1, scale);
        let ctx = rig.harness.ctx.clone();
        let run = |rig: &mut Rig, id: &str, p: serde_json::Value| {
            rig.harness.state_mut().run(&ctx, id, &p).unwrap();
            rig.frames(id);
        };
        // Large enough to lie under the card.
        run(
            &mut rig,
            "file.newImage",
            json!({ "width": 2000, "height": 1500 }),
        );
        run(&mut rig, "tool.select", json!({ "tool": "Blur" }));
        let editor = rig.harness.state_mut().editor_mut();
        let step = Step::Reading {
            line: 12,
            lines: 40,
        };
        editor.show_redact_at(step, false);
        rig.frames("card");
        assert_eq!(rig.harness.query_all_by_label(TEXT).count(), 1);
        let button = "Smart Redact is running";
        let button = rig.harness.get_by_role_and_label(Role::Button, button);
        assert!(button.accesskit_node().is_disabled());
        let objects = |rig: &mut Rig| {
            let editor = rig.harness.state_mut().editor_mut();
            editor.doc().unwrap().objects.len()
        };
        let drag = |rig: &mut Rig, from: egui::Pos2| {
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            rig.harness.hover_at(from);
            rig.harness.step();
            rig.harness.event(button(from, true));
            rig.harness.step();
            let to = from + egui::vec2(40.0, -30.0);
            rig.harness.hover_at(to);
            rig.harness.step();
            rig.harness.event(button(to, false));
            rig.frames("drag");
        };
        let card = rig.harness.get_by_label(TEXT).rect();
        drag(&mut rig, card.left_center() + egui::vec2(5.0, 0.0));
        assert_eq!(objects(&mut rig), 0, "under the card");
        drag(&mut rig, card.center_top() - egui::vec2(0.0, 30.0));
        assert_eq!(objects(&mut rig), 1, "beside it");
        rig.escape();
        rig.frames("Escape");
        assert!(rig.harness.query_by_label(TEXT).is_some(), "Escape");

        // Not over the Library, and back afterwards.
        run(&mut rig, "view.library", json!({}));
        assert!(rig.harness.query_by_label(TEXT).is_none(), "Library");
        run(&mut rig, "view.editor", json!({}));
        // A small window: whole, on the canvas.
        rig.harness.set_size(egui::vec2(560.0, 420.0));
        rig.frames("small window");
        let canvas = rig.harness.get_by_label("Canvas").rect();
        for label in [TEXT, "Cancel"] {
            let r = rig.harness.get_by_role_and_label(
                if label == TEXT {
                    Role::Label
                } else {
                    Role::Button
                },
                label,
            );
            assert!(canvas.contains_rect(r.rect()), "{label} {canvas:?}");
        }
        rig.harness
            .get_by_role_and_label(Role::Button, "Cancel")
            .click();
        rig.frames("Cancel");
        assert!(rig.harness.query_by_label(TEXT).is_none());
        assert!(!rig.harness.state_mut().editor_mut().ocr.is_busy());
    }
}

/// What Smart Redact found takes the place of the tool's properties: a switch
/// for each kind, by mouse and keyboard, Remove, and Done or Escape. In a small
/// window the rows scroll and the buttons stay.
#[test]
fn the_smart_redact_panel_switches_kinds_off_and_on() {
    use egui::accesskit::Role;
    use peekture_ocr::{TextLine, Word};
    let lines = || -> Vec<TextLine> {
        let texts = ["jane@example.org", "555-123-4567", "555-987-6543"];
        (0u8..)
            .zip(texts)
            .map(|(i, text)| {
                let y = 20.0 + 40.0 * f32::from(i);
                let rect = peekture_doc::Rect::from_xywh(20.0, y, 120.0, 12.0);
                let text = String::from(text);
                let words = vec![Word {
                    text: text.clone(),
                    rect,
                }];
                TextLine { text, rect, words }
            })
            .collect()
    };
    const TITLE: &str = "What is switched on is redacted.";
    for (n, scale) in [1.0, 1.5].into_iter().enumerate() {
        let mut rig = Rig::new(&format!("redact-panel-{n}"), n == 1, scale);
        let ctx = rig.harness.ctx.clone();
        let run = |rig: &mut Rig, id: &str, p: serde_json::Value| {
            rig.harness.state_mut().run(&ctx, id, &p).unwrap();
            rig.frames(id);
        };
        let find = |rig: &mut Rig| {
            let editor = rig.harness.state_mut().editor_mut();
            editor.redact_lines(lines(), "");
            rig.frames("found");
        };
        let objects = |rig: &mut Rig| {
            let editor = rig.harness.state_mut().editor_mut();
            editor.doc().unwrap().objects.len()
        };
        let open = |rig: &Rig| rig.harness.query_by_label(TITLE).is_some();
        let click = |rig: &mut Rig, role: Role, label: &str| {
            rig.harness.get_by_role_and_label(role, label).click();
            rig.frames(label);
        };
        let phones = "Phone numbers (2)";
        run(&mut rig, "tool.select", json!({ "tool": "Blur" }));
        // Out of the Effects too.
        run(&mut rig, "view.effects", json!({}));
        find(&mut rig);
        assert!(open(&rig));
        assert!(rig.harness.query_by_label("Quick Styles").is_none());
        assert_eq!(objects(&mut rig), 3);
        let none = rig
            .harness
            .get_by_role_and_label(Role::CheckBox, "IP addresses (0)");
        assert!(none.accesskit_node().is_disabled());
        click(&mut rig, Role::CheckBox, phones);
        assert_eq!(objects(&mut rig), 1);
        click(&mut rig, Role::Label, phones);
        assert_eq!(objects(&mut rig), 3, "the name does too");

        // Tab goes from one kind found to the next, Space switches it.
        let email = "Email addresses (1)";
        rig.harness
            .get_by_role_and_label(Role::CheckBox, email)
            .focus();
        rig.frames("focus");
        rig.harness.key_press(egui::Key::Tab);
        rig.frames("Tab");
        rig.harness.key_press(egui::Key::Space);
        rig.frames("Space");
        assert_eq!(objects(&mut rig), 1, "the phones");

        // The Effects button hides it, the Properties button shows it again.
        run(&mut rig, "view.effects", json!({}));
        assert!(!open(&rig));
        run(&mut rig, "view.properties", json!({}));
        assert!(open(&rig));

        // Escape closes the list of types first, then the panel.
        types(&rig).click();
        rig.frames("types");
        rig.escape();
        rig.frames("Escape");
        assert!(open(&rig), "the list only");
        rig.escape();
        rig.frames("Escape");
        assert!(!open(&rig));
        assert_eq!(objects(&mut rig), 1);
        run(&mut rig, "edit.undo", json!({}));
        assert_eq!(objects(&mut rig), 0);

        find(&mut rig);
        click(&mut rig, Role::Button, "Remove");
        assert!(!open(&rig));
        assert_eq!(objects(&mut rig), 0);

        find(&mut rig);
        rig.harness.set_size(egui::vec2(560.0, 420.0));
        rig.frames("small window");
        let canvas = rig.harness.get_by_label("Canvas").rect();
        let done = rig.harness.get_by_role_and_label(Role::Button, "Done");
        assert!(done.rect().bottom() <= canvas.bottom(), "{canvas:?}");
        click(&mut rig, Role::Button, "Done");
        assert!(!open(&rig));
        assert_eq!(objects(&mut rig), 3);

        // The panel of a new run takes its place.
        find(&mut rig);
        rig.harness.set_size(egui::vec2(1360.0, 860.0));
        run(&mut rig, "image.smartRedact", json!({}));
        assert!(!open(&rig));
        assert!(
            rig.harness
                .query_by_label("Looking for text to redact")
                .is_some()
        );
        assert_eq!(objects(&mut rig), 6, "what the last ones found stays");

        // No panel to show it in: on the card.
        run(&mut rig, "view.sideBar", json!({}));
        find(&mut rig);
        assert!(rig.harness.query_by_label("3 items redacted").is_some());
        run(&mut rig, "view.sideBar", json!({}));
        assert!(!open(&rig));
    }
}

/// With the Crop tool the card moves out of the way of Crop and Cancel (its own
/// Cancel was the only one in sight) and of the handles, wherever the crop box
/// is, and in small windows of the buttons at least and the top handle. It
/// stays put while the box is dragged, and goes back with another tool.
#[test]
fn the_card_leaves_the_crop_buttons_and_handles_free() {
    let mut rig = Rig::new("card-crop", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let p = json!({ "width": 900, "height": 560 });
    let app = rig.harness.state_mut();
    app.run(&ctx, "file.newImage", &p).unwrap();
    let step = peekture_ocr::Step::Reading { line: 1, lines: 9 };
    app.editor_mut().show_redact_at(step, false);
    let card = |rig: &Rig| {
        let id = egui::Id::new("text-recognition-card");
        rig.harness.ctx.memory(|m| m.area_rect(id)).unwrap()
    };
    rig.frames("card");
    let home = card(&rig);
    let canvas = rig.harness.get_by_label("Canvas").rect();
    assert!(home.top() > canvas.center().y, "{home:?}");
    for size in [(1360.0, 860.0), (700.0, 480.0), (560.0, 420.0)] {
        rig.harness.set_size(size.into());
        for (x, y, w, h) in [
            (0.0, 0.0, 900.0, 560.0),
            (0.0, 0.0, 900.0, 120.0),
            (300.0, 20.0, 300.0, 60.0),
            (300.0, 200.0, 300.0, 200.0),
            (0.0, 400.0, 900.0, 160.0),
        ] {
            let at = format!("{size:?} {x} {y} {w} {h}");
            let ed = rig.harness.state_mut().editor_mut();
            ed.tool = Tool::Crop;
            ed.crop = Some(peekture_doc::Rect::from_xywh(x, y, w, h));
            rig.frames("crop box");
            rig.frames("crop box");
            let card = card(&rig);
            let buttons: Vec<egui::Rect> = ["Crop", "Cancel"]
                .into_iter()
                .flat_map(|l| rig.harness.query_all_by_label(l))
                .map(|n| n.rect())
                .filter(|r| (r.width() - 84.0).abs() < 0.5)
                .collect();
            assert_eq!(buttons.len(), 2, "{at}");
            for b in buttons {
                assert!(!card.intersects(b), "{at}: {card:?} over {b:?}");
            }
            let top = screen_at(&mut rig, x + w / 2.0, y);
            assert!(!card.expand(6.0).contains(top), "{at}: {card:?} {top:?}");
        }
    }
    rig.harness.set_size(egui::vec2(1360.0, 860.0));
    rig.harness.state_mut().editor_mut().crop = None;
    rig.frames("the whole image");
    rig.frames("the whole image");
    let aside = card(&rig);
    assert_ne!(aside, home);
    let from = screen_at(&mut rig, 900.0, 280.0);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    rig.harness.hover_at(from);
    rig.harness.step();
    rig.harness.event(button(from, true));
    rig.harness.step();
    let to = from - egui::vec2(100.0, 0.0);
    rig.harness.hover_at(to);
    rig.frames("dragging");
    assert_eq!(card(&rig), aside, "while dragged");
    rig.harness.event(button(to, false));
    rig.frames("released");
    rig.harness.state_mut().editor_mut().tool = Tool::Blur;
    rig.harness.state_mut().editor_mut().crop = None;
    rig.frames("another tool");
    rig.frames("another tool");
    assert_eq!(card(&rig), home);
}

/// The Type of the redactions: the drop-down in the side panel, not those in the
/// status bar.
fn types(rig: &Rig) -> egui_kittest::Node<'_> {
    let mut all = rig
        .harness
        .query_all_by_role(egui::accesskit::Role::ComboBox);
    all.find(|n| n.rect().left() > 1100.0).unwrap()
}

/// A line of text with one word in it.
fn one_word(text: &str) -> peekture_ocr::TextLine {
    let rect = peekture_doc::Rect::from_xywh(20.0, 20.0, 60.0, 12.0);
    let word = peekture_ocr::Word {
        text: text.into(),
        rect,
    };
    peekture_ocr::TextLine {
        text: text.into(),
        rect,
        words: vec![word],
    }
}

/// Clicks the Blur panel's Smart Redact button; one frame.
fn click_smart_redact(rig: &mut Rig) {
    use egui::accesskit::Role;
    rig.harness
        .get_by_role_and_label(Role::Button, "Smart Redact")
        .click();
    rig.harness.step();
}

/// One click on Smart Redact, and its panel is there while the text is read,
/// disabled but for the own words. Nothing in it moves when the result comes,
/// and typing goes on. Another tool's properties are shown all the same.
#[test]
fn smart_redact_starts_at_the_click() {
    use egui::accesskit::Role;
    const WORDS: &str = "Custom text (whole words, one per line or comma-separated):";
    for scale in [1.0, 1.5] {
        let mut rig = Rig::new(&format!("redact-reading-{scale}"), false, scale);
        let ctx = rig.harness.ctx.clone();
        let select = |rig: &mut Rig, tool: &str| {
            let p = json!({ "tool": tool });
            rig.harness
                .state_mut()
                .run(&ctx, "tool.select", &p)
                .unwrap();
            rig.frames(tool);
        };
        select(&mut rig, "Blur");
        click_smart_redact(&mut rig);
        rig.frames("reading");
        assert!(rig.harness.state_mut().editor_mut().ocr.is_busy());
        let rects = |rig: &Rig, counts: [&str; 2]| {
            let mut all = vec![types(rig).rect()];
            for name in counts {
                all.push(
                    rig.harness
                        .get_by_role_and_label(Role::CheckBox, name)
                        .rect(),
                );
            }
            all.push(rig.harness.get_by_role(Role::MultilineTextInput).rect());
            for name in ["Remove", "Done"] {
                all.push(rig.harness.get_by_role_and_label(Role::Button, name).rect());
            }
            all
        };
        let before = rects(&rig, ["Email addresses", "Custom text"]);
        let still = |rig: &Rig, names: [&str; 2]| {
            let now = rects(rig, names);
            let mut both = now.iter().zip(&before);
            both.all(|(a, b)| (a.min - b.min).length() < 0.5 && (a.max - b.max).length() < 0.5)
        };
        let off = |rig: &Rig, role: Role, label: &str| {
            let node = rig.harness.get_by_role_and_label(role, label);
            node.accesskit_node().is_disabled()
        };
        assert!(off(&rig, Role::CheckBox, "Email addresses"));
        assert!(off(&rig, Role::Button, "Remove") && off(&rig, Role::Button, "Done"));
        let list = types(&rig);
        assert!(list.accesskit_node().is_disabled());

        select(&mut rig, "Arrow");
        assert!(rig.harness.query_by_label(WORDS).is_none());
        // Refused while one runs: nothing changes.
        let app = rig.harness.state_mut();
        let err = app.run(&ctx, "image.smartRedact", &json!({})).unwrap_err();
        assert!(err.to_string().contains("already running"), "{err}");
        assert_eq!(app.editor_mut().tool, Tool::Arrow);
        select(&mut rig, "Blur");
        rig.harness
            .get_by_role_and_label(Role::MultilineTextInput, WORDS)
            .focus();
        rig.frames("focus");
        rig.harness.event(egui::Event::Text("Hel".into()));
        rig.frames("typed");
        let editor = rig.harness.state_mut().editor_mut();
        editor.redact_lines(vec![one_word("Hello")], "");
        rig.frames("nothing found");
        assert!(
            still(&rig, ["Email addresses (0)", "Custom text (0)"]),
            "moved"
        );
        rig.harness.event(egui::Event::Text("lo".into()));
        rig.frames("typed on");
        assert!(
            still(&rig, ["Email addresses (0)", "Custom text (1)"]),
            "moved"
        );
        let editor = rig.harness.state_mut().editor_mut();
        assert_eq!(editor.doc().unwrap().objects.len(), 1);
    }
}

/// Many lines pasted into the custom text in a low window: the last one, with
/// the cursor, is in sight, and the first one again after Ctrl+Home.
#[test]
fn the_cursor_in_a_long_custom_text_is_in_sight() {
    use egui::accesskit::Role;
    for height in [480.0, 860.0] {
        let mut rig = Rig::new(&format!("redact-low-{height}"), false, 1.0);
        rig.harness.set_size(egui::vec2(1360.0, height));
        rig.harness.state_mut().editor_mut().tool = Tool::Blur;
        let editor = rig.harness.state_mut().editor_mut();
        editor.redact_lines(Vec::new(), "");
        rig.frames("panel");
        let field = |rig: &Rig| rig.harness.get_by_role(Role::MultilineTextInput).rect();
        rig.harness.get_by_role(Role::MultilineTextInput).focus();
        rig.frames("focus");
        rig.harness
            .event(egui::Event::Paste("entry\n".repeat(29) + "last"));
        rig.harness.run_steps(40);
        let done = rig.harness.get_by_role_and_label(Role::Button, "Done");
        // The room of the rows ends over the buttons.
        let end = done.rect().top() - 12.0;
        let (at, line) = (field(&rig), field(&rig).height() / 30.0);
        assert!(at.bottom() <= end + 1.0, "{height}: {at:?} {end}");
        assert!(at.bottom() > end - 8.0 * line, "{height}: {at:?} {end}");
        rig.harness.key_press_modifiers(
            egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
            egui::Key::Home,
        );
        rig.harness.run_steps(40);
        let at = field(&rig);
        assert!((120.0..end - line).contains(&at.top()), "{height}: {at:?}");
    }
}

/// A long list pasted while a page of 300 lines is shown, and saved or copied
/// at once: the word in it that is on the page is covered in what is written.
#[test]
fn a_typed_word_is_covered_in_what_is_saved() {
    use egui::accesskit::Role;
    let mut rig = Rig::new("redact-save", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let editor = rig.harness.state_mut().editor_mut();
    editor.tool = Tool::Blur;
    let mut page = vec![one_word("jane")];
    for i in 0..299u16 {
        let mut line = one_word("other");
        line.rect = peekture_doc::Rect::from_xywh(100.0, f32::from(i), 60.0, 12.0);
        line.words[0].rect = line.rect;
        page.push(line);
    }
    editor.redact_lines(page, "");
    rig.frames("panel");
    rig.harness.get_by_role(Role::MultilineTextInput).focus();
    rig.frames("focus");
    let list = "nothing\n".repeat(200) + "jane";
    rig.harness.event(egui::Event::Paste(list));
    rig.harness.step();
    let app = rig.harness.state_mut();
    app.run(&ctx, "file.save", &json!({})).unwrap();
    let path = app.editor_mut().tab().unwrap().path.clone().unwrap();
    let saved = peekture_io::load(&path).unwrap();
    let covered = saved.objects.iter().any(|o| match o.kind {
        peekture_doc::ObjectKind::Blur { rect } => {
            rect.contains(peekture_doc::Pt::new(21.0, 21.0))
                && rect.contains(peekture_doc::Pt::new(79.0, 31.0))
        }
        _ => false,
    });
    assert!(covered, "{:?}", saved.objects);
}

/// The run fails while own words are typed: the panel is gone, and the keys that
/// follow do nothing to what was selected on the canvas.
#[test]
fn the_panel_may_end_under_the_typing() {
    use egui::Key;
    use egui::accesskit::Role;
    let mut rig = Rig::new("redact-gone", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Blur;
    drag_doc(&mut rig, (200.0, 100.0), (300.0, 200.0));
    let before = rig.harness.state_mut().editor_mut().doc().unwrap().clone();
    // While the text is read, and with the result there.
    for found in [false, true] {
        let editor = rig.harness.state_mut().editor_mut();
        editor.select_only(before.objects[0].id);
        if found {
            editor.redact_lines(Vec::new(), "");
        } else {
            editor.show_redact_at(peekture_ocr::Step::Finding, true);
        }
        rig.frames("panel");
        rig.harness.get_by_role(Role::MultilineTextInput).focus();
        rig.frames("focus");
        let editor = rig.harness.state_mut().editor_mut();
        assert!(editor.selected.is_none(), "{found}");
        if found {
            editor.set_tool(Tool::Arrow);
        } else {
            editor.show_redact_result("Could not download");
        }
        rig.frames("no panel");
        assert!(
            rig.harness
                .query_by_role(Role::MultilineTextInput)
                .is_none()
        );
        for key in [Key::Backspace, Key::Delete, Key::ArrowLeft] {
            rig.harness.key_press(key);
        }
        rig.frames("keys");
        let editor = rig.harness.state_mut().editor_mut();
        assert_eq!(editor.doc().unwrap().objects, before.objects, "{found}");
        editor.tool = Tool::Blur;
    }
}

/// Smart Redact with the Crop tool and a box drawn: the box goes, uncropped,
/// and the panel is there. No text is read in a test, nor downloaded.
#[test]
fn smart_redact_leaves_the_crop_tool() {
    let mut rig = Rig::new("redact-crop", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let editor = rig.harness.state_mut().editor_mut();
    editor.set_tool(Tool::Crop);
    editor.crop = Some(peekture_doc::Rect::from_xywh(20.0, 20.0, 100.0, 80.0));
    rig.frames("crop box");
    let app = rig.harness.state_mut();
    app.run(&ctx, "image.smartRedact", &json!({})).unwrap();
    rig.frames("Smart Redact");
    let title = "Looking for text to redact";
    assert!(rig.harness.query_by_label(title).is_some());
    let editor = rig.harness.state_mut().editor_mut();
    assert_eq!((editor.tool, editor.crop), (Tool::Blur, None));
    assert_eq!(editor.doc().unwrap().width(), 400);
    assert!(editor.ocr.is_busy());
    assert!(!rig.data.join("models").exists());
}

/// No memory for the run: the Blur panel stays, its button ready for another
/// click, and the status bar says why.
#[test]
fn smart_redact_without_memory_says_so() {
    use egui::accesskit::Role;
    let mut rig = Rig::new("redact-memory", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let p = json!({ "width": 4000, "height": 3000 });
    let app = rig.harness.state_mut();
    app.run(&ctx, "file.newImage", &p).unwrap();
    app.editor_mut().tool = Tool::Blur;
    rig.frames("large image");
    rig.harness.state_mut().editor_mut().memory = || {
        Some(peekture_engine::memory::MemoryStatus {
            available: 0,
            physical: 0,
            total: 8 << 30,
        })
    };
    click_smart_redact(&mut rig);
    rig.frames("refused");
    let editor = rig.harness.state_mut().editor_mut();
    let (status, _) = editor.status.clone().unwrap();
    assert!(status.contains("GB of memory"), "{status}");
    assert!(!editor.ocr.is_busy());
    let button = rig
        .harness
        .get_by_role_and_label(Role::Button, "Smart Redact");
    assert!(!button.accesskit_node().is_disabled());
}

/// With the cursor in the custom text, the keys are the text's: nothing on the
/// canvas is deleted, undone or selected, no tool is picked. Escape leaves the
/// text first; the next one is Done. Also while a text box is open on the canvas.
#[test]
fn keys_in_the_custom_text_are_its_own() {
    use egui::accesskit::Role;
    use egui::{Key, Modifiers};
    let mut rig = Rig::new("redact-keys", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Blur;
    drag_doc(&mut rig, (200.0, 100.0), (300.0, 200.0));
    let state = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        let words = ed.ocr.redact.keywords.clone();
        let objects = ed.doc().unwrap().objects.len();
        (words, objects, ed.tool, ed.selected.is_some())
    };
    let open = |rig: &Rig| {
        rig.harness
            .query_by_role_and_label(Role::CheckBox, "Custom text (0)")
            .is_some()
    };
    let focused = |rig: &Rig| {
        let node = rig.harness.get_by_role(Role::MultilineTextInput);
        node.accesskit_node().is_focused()
    };
    let editor = rig.harness.state_mut().editor_mut();
    editor.redact_lines(Vec::new(), "");
    let id = editor.doc().unwrap().objects[0].id;
    editor.select_only(id);
    rig.frames("panel");
    assert!(open(&rig));

    // Tab: types, the colour, (nothing to switch), words, Done.
    types(&rig).focus();
    rig.frames("types");
    for stop in ["the colour", "the words"] {
        assert!(!focused(&rig));
        rig.harness.key_press(Key::Tab);
        rig.frames(stop);
    }
    assert!(focused(&rig));
    for (text, key) in [
        ("a b", None),
        ("", Some(Key::Enter)),
        ("t", None),
        (" ", Some(Key::Space)),
    ] {
        if let Some(key) = key {
            rig.harness.key_press(key);
        }
        if !text.is_empty() {
            rig.harness.event(egui::Event::Text(text.into()));
        }
        rig.frames("typing");
    }
    // Deselected: Delete has nothing to take, whatever becomes of the panel.
    assert_eq!(state(&mut rig), ("a b\nt ".into(), 1, Tool::Blur, false));
    rig.harness.key_press(Key::Backspace);
    rig.harness.key_press(Key::Home);
    rig.harness.key_press(Key::Delete);
    rig.frames("Delete");
    assert_eq!(state(&mut rig), ("a b\n".into(), 1, Tool::Blur, false));
    rig.harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    rig.frames("Ctrl+Z");
    let undone = state(&mut rig);
    assert_ne!(undone.0, "a b\n");
    assert_eq!((undone.1, undone.2, undone.3), (1, Tool::Blur, false));
    rig.harness.key_press_modifiers(Modifiers::COMMAND, Key::Y);
    rig.frames("Ctrl+Y");
    assert_eq!(state(&mut rig), ("a b\n".into(), 1, Tool::Blur, false));
    rig.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    rig.harness.key_press(Key::Delete);
    rig.frames("Ctrl+A, Delete");
    assert_eq!(state(&mut rig), (String::new(), 1, Tool::Blur, false));
    assert!(open(&rig) && focused(&rig));
    rig.escape();
    rig.frames("Escape");
    assert!(open(&rig) && !focused(&rig));
    rig.escape();
    rig.frames("Escape");
    assert!(!open(&rig));

    // With a text box open.
    let editor = rig.harness.state_mut().editor_mut();
    let rect = peekture_doc::Rect::from_xywh(20.0, 200.0, 100.0, 30.0);
    let kind = peekture_doc::ObjectKind::Text {
        rect,
        text: "hi".into(),
    };
    let id = editor
        .tab_mut()
        .unwrap()
        .doc
        .add(kind, Tool::Text.default_style());
    editor.begin_text_edit(id);
    rig.frames("text box");
    let editor = rig.harness.state_mut().editor_mut();
    editor.redact_lines(vec![one_word("jane@example.org")], "");
    rig.frames("panel");
    let words = "Custom text (whole words, one per line or comma-separated):";
    rig.harness
        .get_by_role_and_label(Role::MultilineTextInput, words)
        .focus();
    rig.frames("focus");
    rig.harness.event(egui::Event::Text("own".into()));
    rig.frames("typed");
    assert_eq!(state(&mut rig).0, "own");
    rig.escape();
    rig.frames("Escape");
    assert!(rig.harness.state_mut().editor_mut().text_edit.is_some());
    assert!(open(&rig));
}

/// The Blur panel: Type and Shape side by side over the strength, then the
/// Actions, Smart Redact over Select All. Smart Redact starts by its button, or
/// by the menu command, also with the side panel hidden; Cancel brings the
/// properties back.
#[test]
fn the_blur_panel_has_two_tiles_and_two_actions() {
    use egui::accesskit::Role;
    for scale in [1.0, 1.5] {
        let mut rig = Rig::new(&format!("blur-panel-{scale}"), false, scale);
        let ctx = rig.harness.ctx.clone();
        let run = |rig: &mut Rig, id: &str, p: serde_json::Value| {
            rig.harness.state_mut().run(&ctx, id, &p).unwrap();
            rig.frames(id);
        };
        run(&mut rig, "tool.select", json!({ "tool": "Blur" }));
        // The lowest one: the toolbar has a Shape button too.
        let at = |rig: &Rig, label: &str| {
            rig.harness
                .query_all_by_role_and_label(Role::Button, label)
                .map(|n| n.rect())
                .max_by(|a, b| a.min.y.total_cmp(&b.min.y))
                .unwrap()
        };
        let reading = |rig: &Rig| {
            let title = "Looking for text to redact";
            rig.harness.query_by_label(title).is_some()
        };
        let cancel = |rig: &mut Rig| {
            assert!(rig.harness.state_mut().editor_mut().ocr.is_busy());
            // The card comes a moment later.
            rig.harness.run_steps(60);
            rig.harness
                .get_by_role_and_label(Role::Button, "Cancel")
                .click();
            rig.frames("Cancel");
            assert!(!rig.harness.state_mut().editor_mut().ocr.is_busy());
        };
        let (kind, shape) = (at(&rig, "Type"), at(&rig, "Shape"));
        assert_eq!(kind.min.y, shape.min.y);
        assert!(kind.max.x < shape.min.x);
        let (redact, all) = (at(&rig, "Smart Redact"), at(&rig, "Select All (Blur)"));
        assert_eq!((redact.min.x, redact.size()), (all.min.x, all.size()));
        assert!(shape.max.y < redact.min.y && redact.max.y < all.min.y);
        // As much room under the buttons as over them; the canvas ends where
        // the panel does.
        let header = rig.harness.get_by_label("Actions").rect();
        let panel_end = rig.harness.get_by_label("Canvas").rect().max.y;
        let (over, under) = (redact.min.y - header.max.y, panel_end - all.max.y);
        assert!((over - under).abs() < 1.0, "{over} over, {under} under");

        assert!(!reading(&rig), "unasked");
        click_smart_redact(&mut rig);
        rig.frames("Smart Redact");
        assert!(reading(&rig), "the button");
        cancel(&mut rig);
        assert!(!reading(&rig), "Cancel");
        assert_eq!(at(&rig, "Smart Redact"), redact);

        run(&mut rig, "view.sideBar", json!({}));
        assert!(rig.harness.query_by_label("Smart Redact").is_none());
        run(&mut rig, "image.smartRedact", json!({}));
        assert!(reading(&rig), "the menu command");
        cancel(&mut rig);
        // With the Actions dragged out of sight, and from the Library.
        rig.harness.state_mut().settings_mut().quick_styles_height = 5000.0;
        rig.frames("header down");
        assert!(rig.harness.query_by_label("Smart Redact").is_none());
        run(&mut rig, "view.library", json!({}));
        run(&mut rig, "image.smartRedact", json!({}));
        assert!(reading(&rig), "the menu command, button out of sight");
        cancel(&mut rig);
        assert!(!reading(&rig));
        let height = &mut rig.harness.state_mut().settings_mut().quick_styles_height;
        assert_eq!(*height, 5000.0, "left where it was");
        *height = peekture_ui::Settings::default().quick_styles_height;
        rig.frames("header up");

        // The tiles set the tool's style.
        rig.harness
            .get_by_role_and_label(Role::Button, "Type")
            .click();
        rig.frames("Type");
        rig.harness
            .get_by_role_and_label(Role::Button, "Pixelate")
            .click();
        rig.frames("Pixelate");
        rig.harness
            .query_all_by_role_and_label(Role::Button, "Shape")
            .max_by(|a, b| a.rect().min.y.total_cmp(&b.rect().min.y))
            .unwrap()
            .click();
        rig.frames("Shape");
        rig.harness
            .get_by_role_and_label(Role::Button, "Ellipse")
            .click();
        rig.frames("Ellipse");
        drag_doc(&mut rig, (100.0, 100.0), (200.0, 180.0));
        let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
        let drawn = &doc.objects.last().unwrap();
        assert!(matches!(drawn.kind, peekture_doc::ObjectKind::Blur { .. }));
        assert_eq!(drawn.style.blur, peekture_doc::BlurMode::Pixelate);
        assert_eq!(drawn.style.shape, peekture_doc::ShapeKind::Ellipse);

        // Solid covers in black, whatever colour an older style had, with
        // no colour to choose.
        let settings = rig.harness.state_mut().settings_mut();
        let mut white = settings.style_for(Tool::Blur);
        white.fill = peekture_doc::Color::WHITE;
        settings.tool_styles.insert(Tool::Blur, white);
        rig.harness.state_mut().editor_mut().clear_selection();
        rig.frames("nothing selected");
        for label in ["Type", "Solid"] {
            rig.harness
                .get_by_role_and_label(Role::Button, label)
                .click();
            rig.frames(label);
        }
        let style = rig.harness.state_mut().settings_mut().style_for(Tool::Blur);
        assert_eq!(style.fill, peekture_doc::Color::BLACK);
        assert!(rig.harness.query_by_label("Color").is_none());
    }
}

fn custom_text_grows_at(scale: f32, height: f32) {
    use egui::accesskit::Role;
    let mut rig = Rig::new(&format!("redact-custom-{scale}-{height}"), false, scale);
    rig.harness.set_size(egui::vec2(1360.0, height));
    let ctx = rig.harness.ctx.clone();
    rig.harness
        .state_mut()
        .run(&ctx, "tool.select", &json!({ "tool": "Blur" }))
        .unwrap();
    rig.frames("blur tool");
    // Nothing found: the panel is there for the custom text.
    let editor = rig.harness.state_mut().editor_mut();
    editor.redact_lines(Vec::new(), "");
    rig.frames("nothing found");
    // How tall the box looks: from the label above it to the buttons under it
    // (the text edit inside moves and keeps growing when the box scrolls).
    let field = |rig: &Rig| {
        let top = rig
            .harness
            .get_by_role_and_label(
                Role::Label,
                "Custom text (whole words, one per line or comma-separated):",
            )
            .rect()
            .min
            .y;
        let button = rig.harness.get_by_role_and_label(Role::Button, "Remove");
        ((), button.rect().min.y - top)
    };
    let label = "Custom text (whole words, one per line or comma-separated):";
    rig.harness
        .get_by_role_and_label(Role::MultilineTextInput, label)
        .focus();
    rig.frames("focused");
    let entries: Vec<String> = ["password", "Project X", "jane", "4111"]
        .into_iter()
        .map(String::from)
        .chain((5..=12).map(|n| format!("entry {n}")))
        .collect();
    let mut heights = vec![field(&rig).1];
    for (n, entry) in entries.iter().enumerate() {
        if n > 0 {
            rig.harness.key_press(egui::Key::Enter);
        }
        rig.harness.event(egui::Event::Text(entry.clone()));
        rig.frames(entry);
        heights.push(field(&rig).1);
    }
    let o = &rig.harness.state_mut().editor_mut().ocr.redact;
    assert_eq!(o.keywords, entries.join("\n"));
    assert_eq!(o.keyword_list(), entries);
    // Two lines fit from the start; each further line adds one, up to
    // eight lines; after that the box scrolls instead of growing.
    // `heights[n]` is the box with n lines typed (0: empty); `grew[n - 1]`
    // is what line n added.
    let grew: Vec<f32> = heights
        .iter()
        .zip(heights.iter().skip(1))
        .map(|(a, b)| b - a)
        .collect();
    let line = *grew.get(2).unwrap();
    assert!(line > 10.0, "{heights:?}");
    for (n, g) in (1..).zip(&grew) {
        let want = match n {
            1 | 2 => 0.0,
            3..=8 => line,
            _ => 0.0,
        };
        assert!((g - want).abs() < 0.5, "line {n}: {heights:?}");
    }
}

/// An arrow key pressed while a box is being resized does nothing: the
/// drag ends where the pointer is, and undo takes back the resize and then
/// the box, with no step landing on a half-resized box.
#[test]
fn arrow_keys_wait_for_a_drag_to_end() {
    let mut rig = Rig::new("nudge-drag", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness.state_mut().editor_mut().tool = Tool::Blur;
    rig.frames("blur tool");
    drag_doc(&mut rig, (100.0, 100.0), (300.0, 200.0));
    let rects = |rig: &mut Rig| {
        let objects = &rig.harness.state_mut().editor_mut().doc().unwrap().objects;
        objects
            .iter()
            .map(|o| match o.kind {
                peekture_doc::ObjectKind::Blur { rect } => {
                    [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(f32::round)
                }
                ref k => panic!("not a blur: {k:?}"),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(rects(&mut rig), [[100.0, 100.0, 300.0, 200.0]]);

    select_last(&mut rig);
    // The right side, from 300 to 400, with arrow keys pressed half way.
    drag_doc_pressing_arrows(&mut rig, (300.0, 150.0), (400.0, 150.0));
    assert_eq!(rects(&mut rig), [[100.0, 100.0, 400.0, 200.0]]);

    let undo = |rig: &mut Rig| {
        rig.harness
            .state_mut()
            .run(&ctx, "edit.undo", &json!({}))
            .unwrap();
        rig.frames("undone");
    };
    undo(&mut rig);
    assert_eq!(rects(&mut rig), [[100.0, 100.0, 300.0, 200.0]]);
    undo(&mut rig);
    assert_eq!(rects(&mut rig), Vec::<[f32; 4]>::new());

    // Let go, the keys nudge again.
    drag_doc(&mut rig, (100.0, 100.0), (300.0, 200.0));
    select_last(&mut rig);
    rig.harness.key_press(egui::Key::ArrowDown);
    rig.frames("nudged");
    assert_eq!(rects(&mut rig), [[100.0, 101.0, 300.0, 201.0]]);

    // Moved by its body: the box goes where the pointer takes it, and undo
    // takes back the move, then the nudge.
    rig.harness.state_mut().editor_mut().set_tool(Tool::Move);
    rig.frames("move tool");
    drag_doc_pressing_arrows(&mut rig, (200.0, 150.0), (260.0, 150.0));
    assert_eq!(rects(&mut rig), [[160.0, 101.0, 360.0, 201.0]]);
    undo(&mut rig);
    assert_eq!(rects(&mut rig), [[100.0, 101.0, 300.0, 201.0]]);
    undo(&mut rig);
    assert_eq!(rects(&mut rig), [[100.0, 100.0, 300.0, 200.0]]);
}

/// `drag_doc`, pressing Down and Shift+Right half way.
fn drag_doc_pressing_arrows(rig: &mut Rig, from: (f32, f32), to: (f32, f32)) {
    let keys = [
        (egui::Modifiers::NONE, egui::Key::ArrowDown),
        (egui::Modifiers::SHIFT, egui::Key::ArrowRight),
    ];
    drag_doc_pressing(rig, from, to, &keys);
}

/// `drag_doc`, pressing `keys` half way.
fn drag_doc_pressing(
    rig: &mut Rig,
    from: (f32, f32),
    to: (f32, f32),
    keys: &[(egui::Modifiers, egui::Key)],
) {
    let (a, b) = (screen_at(rig, from.0, from.1), screen_at(rig, to.0, to.1));
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    rig.harness.hover_at(a);
    rig.harness.step();
    rig.harness.event(button(a, true));
    rig.harness.step();
    for i in 1..=6 {
        rig.harness.hover_at(a + (b - a) * (i as f32 / 6.0));
        rig.harness.step();
        if i == 3 {
            for &(mods, key) in keys {
                rig.harness.key_press_modifiers(mods, key);
            }
            rig.harness.step();
        }
    }
    rig.harness.event(button(b, false));
    rig.frames("dragged");
}

/// While the pointer drags, Enter and tool letters wait for it to let go.
/// Enter cropped while the crop box was still being drawn (and the drag
/// went on drawing a stray box); a tool letter switched tools under a crop
/// drag, leaving its box live under the new tool, or under a move, dropping
/// the rest of the selection when the new tool takes other objects.
#[test]
fn keys_wait_for_a_drag_to_end() {
    let mut rig = Rig::new("keys-drag", false, 1.0);
    let none = egui::Modifiers::NONE;

    // Drawing a crop box, with Enter and A (the Arrow tool) half way.
    rig.harness.state_mut().editor_mut().tool = Tool::Crop;
    rig.frames("crop tool");
    for key in [egui::Key::Enter, egui::Key::A] {
        drag_doc_pressing(&mut rig, (50.0, 50.0), (200.0, 200.0), &[(none, key)]);
        let ed = rig.harness.state_mut().editor_mut();
        assert_eq!(ed.tool, Tool::Crop, "{key:?}");
        let doc = ed.doc().unwrap();
        assert_eq!((doc.width(), doc.height()), (400, 300), "{key:?}");
        let r = ed.crop.unwrap();
        assert_eq!(
            [r.min.x, r.min.y, r.max.x, r.max.y].map(f32::round),
            [50.0, 50.0, 200.0, 200.0],
            "{key:?}"
        );
        ed.crop = None;
    }

    // Two blurs selected, one dragged by its body, with S (the Stamp tool,
    // which does not take blurs) half way: both move, both stay selected,
    // the Move tool stays.
    rig.harness.state_mut().editor_mut().tool = Tool::Blur;
    rig.frames("blur tool");
    drag_doc(&mut rig, (50.0, 50.0), (150.0, 100.0));
    drag_doc(&mut rig, (200.0, 50.0), (300.0, 100.0));
    {
        let ed = rig.harness.state_mut().editor_mut();
        let ids: Vec<u64> = ed.doc().unwrap().objects.iter().map(|o| o.id).collect();
        assert_eq!(ids.len(), 2);
        ed.selected = ids.first().copied();
        ed.extra = ids.get(1..).unwrap().to_vec();
        ed.tool = Tool::Move;
    }
    rig.frames("both selected");
    drag_doc_pressing(
        &mut rig,
        (100.0, 75.0),
        (100.0, 175.0),
        &[(none, egui::Key::S)],
    );
    let ed = rig.harness.state_mut().editor_mut();
    assert_eq!(ed.selection().len(), 2);
    assert_eq!(ed.tool, Tool::Move);
    let tops: Vec<f32> = ed
        .doc()
        .unwrap()
        .objects
        .iter()
        .map(|o| o.bounds().min.y.round())
        .collect();
    assert_eq!(tops, [150.0, 150.0]);
}

/// Thumbnails are made by the worker thread, not in the frame: with the
/// worker held, a changed capture keeps its old thumbnail and a Library card
/// shows none, however many frames pass; let go, both arrive. Drawn in the
/// frame, a large capture froze the window while it loaded and drew.
#[test]
fn the_tray_and_the_library_make_thumbnails_off_the_ui_thread() {
    use peekture_ui::thumbs::{Key, Thumbnailer};
    use std::time::Duration;
    fn worker(rig: &Rig) -> &Thumbnailer {
        rig.harness.state().editor().started_thumbnailer().unwrap()
    }
    fn settle(rig: &mut Rig) {
        assert!(worker(rig).wait_idle(Duration::from_secs(30)));
        rig.frames("thumbnails");
    }
    let mut rig = Rig::new("thumbs", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    assert!(
        rig.harness
            .state_mut()
            .editor_mut()
            .thumbnailer(&ctx)
            .is_some()
    );
    settle(&mut rig);
    let tab = &rig.harness.state().editor().tabs[0];
    let (id, first) = (tab.id, tab.version);
    assert_eq!(tab.thumb.as_ref().map(|(v, _)| *v), Some(first));

    // The capture changes while the worker is held.
    worker(&rig).pause(true);
    {
        let ed = rig.harness.state_mut().editor_mut();
        let tab = &mut ed.tabs[0];
        tab.version += 1;
        tab.thumb_updated = None;
    }
    rig.frames("held");
    let tab = &rig.harness.state().editor().tabs[0];
    assert_eq!(
        tab.thumb.as_ref().map(|(v, _)| *v),
        Some(first),
        "made in the frame"
    );
    let next = Key::Tab {
        id,
        version: first + 1,
    };
    assert!(worker(&rig).pending(&next));

    // A Library card while it is held.
    let png = rig.data.join("card.png");
    image::RgbaImage::from_pixel(60, 40, image::Rgba([0, 0, 255, 255]))
        .save(&png)
        .unwrap();
    let paths = json!({ "paths": [png.display().to_string()] });
    let app = rig.harness.state_mut();
    app.run(&ctx, "file.importToLibrary", &paths).unwrap();
    app.run(&ctx, "view.library", &json!({})).unwrap();
    rig.frames("library held");
    assert_eq!(
        rig.harness.state().library_thumbnails(),
        0,
        "made in the frame"
    );

    worker(&rig).pause(false);
    settle(&mut rig);
    assert!(rig.harness.state().library_thumbnails() >= 1);
    let tab = &rig.harness.state().editor().tabs[0];
    assert_eq!(tab.thumb.as_ref().map(|(v, _)| *v), Some(first + 1));
}

/// The numbers of the steps, in the order they were placed.
fn step_numbers(rig: &mut Rig) -> Vec<u32> {
    use peekture_doc::ObjectKind;
    let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
    let number = |o: &peekture_doc::Object| match o.kind {
        ObjectKind::Step { number, .. } => Some(number),
        _ => None,
    };
    doc.objects.iter().filter_map(number).collect()
}

/// Steps are placed at `places`; then the tool is ready for the next.
fn rig_with_steps(name: &str, places: &[(f32, f32)]) -> Rig {
    let mut rig = Rig::new(name, false, 1.0);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Step);
    rig.frames("tool");
    for (x, y) in places {
        click_doc(&mut rig, *x, *y);
    }
    rig
}

fn double_click(rig: &mut Rig, x: f32, y: f32) {
    let pos = screen_at(rig, x, y);
    rig.harness.hover_at(pos);
    rig.harness.step();
    // In one frame: the frames here are too far apart for a double-click.
    for pressed in [true, false, true, false] {
        rig.harness
            .input_mut()
            .events
            .push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
    }
    rig.frames("double-click");
}

/// A double-click that opens what is there for typing.
fn double_click_doc(rig: &mut Rig, x: f32, y: f32) {
    double_click(rig, x, y);
    let typing = &rig.harness.state().editor().text_edit;
    assert!(typing.is_some(), "nothing to type in");
}

fn type_keys(rig: &mut Rig, text: &str) {
    for c in text.chars() {
        rig.harness.event(egui::Event::Text(c.into()));
        rig.frames("typed");
    }
}

/// A double-click on a step opens its number: what is typed replaces it, is
/// one undo step, and its old number again is none. The side panel has no box
/// for it.
#[test]
fn a_double_click_on_a_step_edits_its_number() {
    let mut rig = rig_with_steps("step-number", &[(60.0, 60.0), (160.0, 60.0)]);
    assert!(rig.harness.query_by_label("Number").is_none());
    rig.harness
        .state_mut()
        .editor_mut()
        .tab_mut()
        .unwrap()
        .mark_saved();
    let start = undo_steps(&mut rig);
    let typing = |rig: &Rig| rig.harness.state().editor().text_edit.is_some();

    double_click_doc(&mut rig, 60.0, 60.0);
    type_keys(&mut rig, "12");
    assert_eq!(step_numbers(&mut rig), [12, 2], "while typing");
    press(&mut rig, egui::Key::Enter);
    assert!(!typing(&rig));
    assert_eq!(step_numbers(&mut rig), [12, 2]);
    assert_eq!(undo_steps(&mut rig), start + 1);

    // A press elsewhere ends it too, and nothing is lost. No letters, and
    // nothing at all is its old number.
    double_click_doc(&mut rig, 160.0, 60.0);
    type_keys(&mut rig, "x3x4");
    click_doc(&mut rig, 60.0, 60.0);
    assert!(!typing(&rig));
    assert_eq!(step_numbers(&mut rig), [12, 34]);
    double_click_doc(&mut rig, 60.0, 60.0);
    press(&mut rig, egui::Key::Backspace);
    press(&mut rig, egui::Key::Enter);
    double_click_doc(&mut rig, 60.0, 60.0);
    type_keys(&mut rig, "12");
    press(&mut rig, egui::Key::Escape);
    assert_eq!(step_numbers(&mut rig), [12, 34]);
    assert_eq!(undo_steps(&mut rig), start + 2);

    for want in [[12, 2], [1, 2]] {
        rig.harness.state_mut().editor_mut().undo();
        assert_eq!(step_numbers(&mut rig), want);
    }
    let tab = rig.harness.state().editor().tab().unwrap();
    assert!(!tab.unsaved());
}

/// Two quick dabs of the eraser on a step are two dabs; two quick clicks on an
/// empty place put a step there and open its number.
#[test]
fn a_quick_second_click_does_what_the_tool_does() {
    let mut rig = rig_with_steps("steps-quick", &[(60.0, 60.0)]);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Eraser);
    double_click(&mut rig, 60.0, 60.0);
    assert!(rig.harness.state().editor().text_edit.is_none());
    rig.harness.state_mut().editor_mut().set_tool(Tool::Step);
    double_click_doc(&mut rig, 160.0, 160.0);
    type_keys(&mut rig, "7");
    assert_eq!(step_numbers(&mut rig), [1, 7]);
}

/// A flat step is typed in like any other, and a press just below it ends that
/// and places the next step.
#[test]
fn a_press_beside_a_flat_step_ends_its_number() {
    let mut rig = rig_with_steps("step-flat", &[(200.0, 150.0)]);
    let ed = rig.harness.state_mut().editor_mut();
    let o = &mut ed.tab_mut().unwrap().doc.objects[0];
    o.style.font_size = 100.0;
    let peekture_doc::ObjectKind::Step { stretch, .. } = &mut o.kind else {
        panic!("no step");
    };
    *stretch = Some(peekture_doc::Pt::new(1.0, 0.35));
    let half = o.badge().unwrap().half;
    assert!(half.y < half.x / 2.0, "{half:?}");
    double_click_doc(&mut rig, 200.0, 150.0);
    type_keys(&mut rig, "4");
    click_doc(&mut rig, 200.0, 150.0 + half.y + 12.0);
    assert!(rig.harness.state().editor().text_edit.is_none());
    assert_eq!(step_numbers(&mut rig), [4, 5]);
}

/// Another kind of label picked while the number is typed shows at once, and
/// ending it is no step for a number that stayed. Nor is it when the image
/// grew meanwhile, which moved the step.
#[test]
fn a_style_picked_while_a_number_is_typed_is_its_own_step() {
    use peekture_doc::StepLabel;
    let mut rig = rig_with_steps("step-style", &[(60.0, 60.0)]);
    double_click_doc(&mut rig, 60.0, 60.0);
    let start = undo_steps(&mut rig);
    let ed = rig.harness.state_mut().editor_mut();
    ed.begin_style_edit();
    let o = &mut ed.tab_mut().unwrap().doc.objects[0];
    o.style.step_label = StepLabel::UpperRoman;
    o.style.font_size = 200.0;
    ed.end_style_edit();
    rig.frames("restyled");
    let ed = rig.harness.state().editor();
    assert!(ed.doc().unwrap().width() > 400 || ed.doc().unwrap().height() > 300);
    assert_eq!(ed.text_edit.as_ref().unwrap().buffer, "I");
    press(&mut rig, egui::Key::Escape);
    assert_eq!(undo_steps(&mut rig), start + 1);
}

/// The badge keeps showing its number as it will be drawn: a letter is typed
/// as a letter.
#[test]
fn the_number_of_a_step_is_typed_as_its_label() {
    use peekture_doc::StepLabel;
    let mut rig = rig_with_steps("step-letter", &[(60.0, 60.0)]);
    rig.harness.state_mut().editor_mut().edit("Labels", |d| {
        d.objects[0].style.step_label = StepLabel::UpperLetters;
    });
    rig.frames("letters");
    let shown = |rig: &Rig| {
        let typed = rig.harness.state().editor().text_edit.as_ref();
        typed.unwrap().buffer.clone()
    };
    double_click_doc(&mut rig, 60.0, 60.0);
    assert_eq!(shown(&rig), "A");
    type_keys(&mut rig, "ab");
    assert_eq!(shown(&rig), "AB");
    press(&mut rig, egui::Key::Enter);
    assert_eq!(step_numbers(&mut rig), [28]);
}

/// With the number box gone, this is how a second row begins: the last step
/// gets a number there is already. Not when two numbers were swapped.
#[test]
fn a_second_row_of_steps_counts_on_from_its_first() {
    let row = [(60.0, 60.0), (110.0, 60.0), (160.0, 60.0)];
    let mut rig = rig_with_steps("step-row", &row);
    let set = |rig: &mut Rig, x: f32, number: &str| {
        double_click_doc(rig, x, 60.0);
        type_keys(rig, number);
        press(rig, egui::Key::Enter);
    };
    set(&mut rig, 160.0, "1");
    click_doc(&mut rig, 60.0, 110.0);
    click_doc(&mut rig, 110.0, 110.0);
    assert_eq!(step_numbers(&mut rig), [1, 2, 1, 2, 3]);
    // Undone, the steps count as before.
    for _ in 0..3 {
        rig.harness.state_mut().editor_mut().undo();
    }
    rig.frames("undone");
    assert_eq!(step_numbers(&mut rig), [1, 2, 3]);
    assert_eq!(next_step(&rig), 4);

    for (first, second) in [((160.0, "2"), (110.0, "3")), ((110.0, "3"), (160.0, "2"))] {
        set(&mut rig, first.0, first.1);
        set(&mut rig, second.0, second.1);
        assert_eq!(step_numbers(&mut rig), [1, 3, 2]);
        assert_eq!(next_step(&rig), 4);
        for _ in 0..2 {
            rig.harness.state_mut().editor_mut().undo();
        }
        rig.frames("undone");
    }
    // A higher one goes on from there.
    set(&mut rig, 160.0, "20");
    assert_eq!(next_step(&rig), 21);
}

/// The number the next step gets.
fn next_step(rig: &Rig) -> u32 {
    let ed = rig.harness.state().editor();
    ed.tab().unwrap().next_step_number()
}

/// The labels ended at different places, and so did the rows.
#[test]
fn the_rows_of_a_step_line_up() {
    use egui::accesskit::Role;
    let rig = rig_with_steps("step-rows", &[]);
    let label = |text: &str| rig.harness.get_by_label(text).rect();
    let (labels, opacity) = (label("Labels"), rig.harness.query_all_by_label("Opacity"));
    let opacity: Vec<egui::Rect> = opacity.map(|n| n.rect()).collect();
    let text = opacity.iter().min_by(|a, b| a.left().total_cmp(&b.left()));
    let slider = opacity.iter().max_by(|a, b| a.left().total_cmp(&b.left()));
    let (text, slider) = (text.unwrap(), slider.unwrap());
    assert!((labels.right() - text.right()).abs() < 1.0);
    let list = rig
        .harness
        .query_all_by_role(Role::ComboBox)
        .map(|n| n.rect())
        .find(|r| (r.center().y - labels.center().y).abs() < 3.0)
        .unwrap();
    assert!((list.left() - slider.left()).abs() < 1.0, "{list} {slider}");
    assert!(
        (list.right() - slider.right()).abs() < 1.0,
        "{list} {slider}"
    );
}

/// `drag_doc` with modifier keys held down.
fn drag_doc_holding(rig: &mut Rig, mods: egui::Modifiers, from: (f32, f32), to: (f32, f32)) {
    rig.harness.event(egui::Event::ModifiersChanged(mods));
    drag_doc(rig, from, to);
    let none = egui::Modifiers::NONE;
    rig.harness.event(egui::Event::ModifiersChanged(none));
    rig.frames("keys up");
}

/// Selects every object (Select All selects the image, not them).
fn select_objects(app: &mut PeektureApp) {
    let ed = app.editor_mut();
    let objects = &ed.doc().unwrap().objects;
    let ids: Vec<u64> = objects.iter().map(|o| o.id).collect();
    ed.run("edit.select", &json!({ "ids": ids })).unwrap();
}

/// Selects the object drawn last: drawing leaves it unselected.
fn select_last(rig: &mut Rig) {
    let ed = rig.harness.state_mut().editor_mut();
    let id = ed.doc().unwrap().objects.last().unwrap().id;
    ed.select_only(id);
    rig.frames("selected");
}

/// The boxes (left, top, right, bottom) of the objects, in stacking order.
fn object_boxes(rig: &mut Rig) -> Vec<[f32; 4]> {
    let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
    let boxes = doc.objects.iter().map(|o| o.bounds());
    boxes
        .map(|r| [r.min.x, r.min.y, r.max.x, r.max.y])
        .collect()
}

/// Whether the highlighter draws strokes.
fn set_freehand(rig: &mut Rig, on: bool) {
    let settings = rig.harness.state_mut().settings_mut();
    let mut style = settings.style_for(Tool::Highlight);
    style.freehand = on;
    settings.tool_styles.insert(Tool::Highlight, style);
}

/// The highlighter marks a rectangle, drawn, snapped and resized as a blur's
/// box is.
#[test]
fn the_highlighter_draws_a_rectangle() {
    use peekture_doc::ObjectKind;
    let mut rig = Rig::new("highlight-area", false, 1.0);
    rig.harness
        .state_mut()
        .editor_mut()
        .set_tool(Tool::Highlight);
    rig.frames("highlighter");
    drag_doc(&mut rig, (100.4, 100.0), (200.0, 160.3));
    let ed = rig.harness.state_mut().editor_mut();
    let o = &ed.doc().unwrap().objects[0];
    assert!(matches!(o.kind, ObjectKind::HighlightArea { .. }), "{o:?}");
    assert_eq!(o.style.opacity, 0.75);
    assert_eq!(
        ed.tab().unwrap().history.undo_label(),
        Some("Add Highlight")
    );
    assert_eq!(object_boxes(&mut rig), [[100.0, 100.0, 200.0, 160.0]]);

    // Pressed on, it is moved; and its handles resize it.
    drag_doc(&mut rig, (150.0, 130.0), (170.0, 150.0));
    assert_eq!(object_boxes(&mut rig), [[120.0, 120.0, 220.0, 180.0]]);
    select_last(&mut rig);
    // Close to the border of the image it goes there.
    drag_doc(&mut rig, (220.0, 150.0), (397.0, 150.0));
    assert_eq!(object_boxes(&mut rig), [[120.0, 120.0, 400.0, 180.0]]);
    drag_doc(&mut rig, (400.0, 150.0), (250.0, 150.0));
    assert_eq!(object_boxes(&mut rig), [[120.0, 120.0, 250.0, 180.0]]);

    let (shift, ctrl) = (egui::Modifiers::SHIFT, egui::Modifiers::COMMAND);
    for (mods, from, to, expected) in [
        // To the border of the image, and in line with a box beside it.
        (
            egui::Modifiers::NONE,
            (300.0, 118.0),
            (397.0, 182.0),
            [300.0, 120.0, 400.0, 180.0],
        ),
        (
            shift,
            (20.0, 220.0),
            (60.0, 240.0),
            [20.0, 220.0, 60.0, 260.0],
        ),
        (ctrl, (60.0, 60.0), (90.0, 80.0), [30.0, 40.0, 90.0, 80.0]),
    ] {
        let ed = rig.harness.state_mut().editor_mut();
        ed.clear_selection();
        ed.edit("Clear", |d| d.objects.truncate(1));
        rig.frames("cleared");
        drag_doc_holding(&mut rig, mods, from, to);
        assert_eq!(object_boxes(&mut rig)[1..], [expected], "{mods:?}");
    }
}

/// It took hold of the text, moved it and changed to the Text tool.
#[test]
fn the_highlighter_and_the_blur_cover_a_text_box() {
    covers_a_text_box(Tool::Highlight, "highlight-text");
    covers_a_text_box(Tool::Blur, "blur-text");
}

fn covers_a_text_box(tool: Tool, name: &str) {
    use peekture_doc::{ObjectKind, Rect};
    let mut rig = Rig::new(name, false, 1.0);
    let ed = rig.harness.state_mut().editor_mut();
    ed.set_tool(tool);
    let text = ObjectKind::Text {
        rect: Rect::from_xywh(100.0, 100.0, 120.0, 60.0),
        text: "Hello".into(),
    };
    ed.edit("Text", |d| {
        d.add(text, Tool::Text.default_style());
    });
    ed.clear_selection();
    rig.frames("a text");
    drag_doc(&mut rig, (110.0, 110.0), (180.0, 140.0));
    let ed = rig.harness.state_mut().editor_mut();
    assert_eq!(ed.tool, tool);
    let text = [100.0, 100.0, 220.0, 160.0];
    assert_eq!(object_boxes(&mut rig), [text, [110.0, 110.0, 180.0, 140.0]]);
    // One of its own is taken hold of, and so is a text that is selected.
    rig.harness.state_mut().editor_mut().clear_selection();
    rig.frames("nothing selected");
    drag_doc(&mut rig, (145.0, 125.0), (155.0, 125.0));
    assert_eq!(object_boxes(&mut rig), [text, [120.0, 110.0, 190.0, 140.0]]);
    let ed = rig.harness.state_mut().editor_mut();
    let id = ed.doc().unwrap().objects.first().unwrap().id;
    ed.select_only(id);
    rig.frames("the text selected");
    drag_doc(&mut rig, (206.0, 150.0), (216.0, 150.0));
    let moved = [110.0, 100.0, 230.0, 160.0];
    assert_eq!(object_boxes(&mut rig).first(), Some(&moved));
}

/// Freehand is a switch of the highlighter's panel. Its colours keep it, and a
/// stroke of an old file, which knows of no switch, is still one with a width.
#[test]
fn the_highlighter_draws_strokes_with_freehand_on() {
    use peekture_doc::{Color, ObjectKind, Pt};
    let mut rig = Rig::new("freehand", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let app = rig.harness.state_mut();
    app.editor_mut().set_tool(Tool::Highlight);
    app.run(&ctx, "view.properties", &json!({})).unwrap();
    rig.frames("highlighter");
    let shown = |rig: &Rig, label| rig.harness.query_all_by_label(label).next().is_some();
    let freehand = |rig: &mut Rig| {
        let settings = rig.harness.state_mut().settings_mut();
        settings.style_for(Tool::Highlight).freehand
    };
    assert!(shown(&rig, "Freehand") && !shown(&rig, "Width"));
    drag_doc(&mut rig, (100.0, 100.0), (200.0, 160.0));
    let label = rig.harness.get_by_label("Freehand").rect();
    click_at(&mut rig, label.right_center() + egui::vec2(26.0, 0.0));
    rig.frames("freehand");
    assert!(freehand(&mut rig));
    assert!(shown(&rig, "Width"));
    // It may start on another mark.
    drag_doc(&mut rig, (150.0, 130.0), (250.0, 140.0));
    let ed = rig.harness.state_mut().editor_mut();
    let kinds: Vec<_> = ed.doc().unwrap().objects.iter().map(|o| &o.kind).collect();
    assert!(
        matches!(
            kinds[..],
            [
                ObjectKind::HighlightArea { .. },
                ObjectKind::Highlight { .. }
            ]
        ),
        "{kinds:?}"
    );

    set_freehand(&mut rig, false);
    let ed = rig.harness.state_mut().editor_mut();
    let mut id = 0;
    let points = vec![Pt::new(50.0, 250.0), Pt::new(150.0, 250.0)];
    let mut old = Tool::Highlight.default_style();
    (old.freehand, old.width) = (false, 24.0);
    ed.edit("Old", |d| id = d.add(ObjectKind::Highlight { points }, old));
    ed.select_only(id);
    rig.frames("an old stroke");
    assert!(shown(&rig, "Width") && !shown(&rig, "Freehand"));
    slider_to_the_end(&mut rig, "Width");
    let ed = rig.harness.state_mut().editor_mut();
    let o = ed.doc().unwrap().get(id).unwrap().clone();
    assert!(matches!(o.kind, ObjectKind::Highlight { .. }));
    assert_eq!((o.style.width, o.style.stroke), (80.0, Color::YELLOW));
    assert!(!freehand(&mut rig), "the next mark");
}

/// Two boxes over one line of text: the second takes the first one's top and
/// bottom when it is drawn, resized or moved close to them. Alt leaves it
/// where the pointer is.
#[test]
fn a_box_lines_up_with_another_one() {
    let mut rig = Rig::new("line-up", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Blur;
    rig.frames("blur tool");
    drag_doc(&mut rig, (50.0, 100.0), (150.0, 130.0));
    drag_doc(&mut rig, (200.0, 103.0), (300.0, 127.0));
    let lined_up = vec![[50.0, 100.0, 150.0, 130.0], [200.0, 100.0, 300.0, 130.0]];
    assert_eq!(object_boxes(&mut rig), lined_up, "drawn");
    let guides = &rig.harness.state_mut().editor_mut().guides;
    let at: Vec<_> = guides.iter().map(|g| (g.vertical, g.at)).collect();
    assert_eq!(at, [(false, 100.0), (false, 130.0)]);

    select_last(&mut rig);
    drag_doc(&mut rig, (250.0, 130.0), (250.0, 160.0));
    assert_eq!(object_boxes(&mut rig)[1], [200.0, 100.0, 300.0, 160.0]);
    drag_doc(&mut rig, (250.0, 160.0), (250.0, 133.0));
    assert_eq!(object_boxes(&mut rig), lined_up, "resized");
    // Close to its own top it does not fold up onto the other box's top.
    drag_doc(&mut rig, (250.0, 130.0), (250.0, 103.0));
    assert_eq!(object_boxes(&mut rig)[1], [200.0, 100.0, 300.0, 103.0]);
    rig.harness.state_mut().editor_mut().undo();
    rig.frames("undone");
    assert_eq!(object_boxes(&mut rig), lined_up);

    drag_doc(&mut rig, (230.0, 115.0), (230.0, 165.0));
    assert_eq!(object_boxes(&mut rig)[1], [200.0, 150.0, 300.0, 180.0]);
    drag_doc(&mut rig, (230.0, 165.0), (230.0, 118.0));
    assert_eq!(object_boxes(&mut rig), lined_up, "moved");
    drag_doc_holding(
        &mut rig,
        egui::Modifiers::ALT,
        (230.0, 115.0),
        (230.0, 118.0),
    );
    let apart = [200.0, 103.0, 300.0, 133.0];
    assert_eq!(object_boxes(&mut rig)[1], apart);

    // A click, on the box or on a handle, is not a move to the edge nearby.
    drag_doc(&mut rig, (230.0, 118.0), (231.0, 118.0));
    drag_doc(&mut rig, (250.0, 133.0), (250.0, 132.0));
    assert_eq!(object_boxes(&mut rig)[1], apart);
}

/// Ctrl keeps a move on a straight line. Ctrl+click still takes the object
/// out of the selection, but only when it is let go where it was pressed.
#[test]
fn ctrl_moves_in_a_straight_line() {
    let mut rig = Rig::new("straight", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Blur;
    rig.frames("blur tool");
    drag_doc(&mut rig, (60.0, 80.0), (120.0, 120.0));
    select_last(&mut rig);
    let ctrl = egui::Modifiers::COMMAND;
    drag_doc_holding(&mut rig, ctrl, (75.0, 90.0), (155.0, 110.0));
    assert_eq!(object_boxes(&mut rig), [[140.0, 80.0, 200.0, 120.0]]);
    // A box whose top is close to the line it moves along does not pull it off.
    let ed = rig.harness.state_mut().editor_mut();
    let near = peekture_doc::Rect::from_xywh(300.0, 83.0, 40.0, 20.0);
    let kind = peekture_doc::ObjectKind::Blur { rect: near };
    let id = ed
        .tab_mut()
        .unwrap()
        .doc
        .add(kind, Tool::Blur.default_style());
    drag_doc_holding(&mut rig, ctrl, (155.0, 90.0), (175.0, 95.0));
    assert_eq!(object_boxes(&mut rig)[0], [160.0, 80.0, 220.0, 120.0]);
    drag_doc_holding(&mut rig, ctrl, (175.0, 90.0), (155.0, 95.0));
    rig.harness
        .state_mut()
        .editor_mut()
        .tab_mut()
        .unwrap()
        .doc
        .remove(id);
    let keys = ctrl | egui::Modifiers::SHIFT;
    drag_doc_holding(&mut rig, keys, (155.0, 90.0), (170.0, 150.0));
    assert_eq!(object_boxes(&mut rig), [[140.0, 140.0, 200.0, 180.0]]);
    let picked = |rig: &mut Rig| rig.harness.state_mut().editor_mut().selection().len();
    assert_eq!(picked(&mut rig), 1, "moved, so still selected");
    drag_doc_holding(&mut rig, ctrl, (155.0, 150.0), (156.0, 150.0));
    assert_eq!(object_boxes(&mut rig), [[140.0, 140.0, 200.0, 180.0]]);
    assert_eq!(picked(&mut rig), 0, "clicked, so no longer selected");
}

/// A callout shape without a pointer, picked from the Shape list, is drawn
/// from corner to corner (one with a pointer: its tip stays where the drag
/// began), and the diamond on a page's bottom edge sets how large its folded
/// corner is.
#[test]
fn a_page_callout_is_drawn_like_a_box_and_its_fold_is_dragged() {
    let mut rig = Rig::new("page", false, 1.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Callout;
    rig.frames("callout tool");
    // The panel's tile, not the Shape tool.
    let tile = {
        let nodes = rig.harness.query_all_by_label("Shape");
        let boxes = nodes.filter_map(|n| n.accesskit_node().bounding_box());
        let b = boxes.max_by(|a, b| a.x0.total_cmp(&b.x0)).unwrap();
        egui::pos2((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0)
    };
    for pressed in [true, false] {
        rig.harness.hover_at(tile);
        rig.harness.event(egui::Event::PointerButton {
            pos: tile,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        rig.harness.step();
    }
    rig.frames("shapes");
    rig.harness.get_by_label("Folded Page").click();
    rig.frames("page");
    drag_doc(&mut rig, (60.0, 60.0), (260.0, 160.0));
    assert_eq!(object_boxes(&mut rig), [[60.0, 60.0, 260.0, 160.0]]);
    {
        let ed = rig.harness.state_mut().editor_mut();
        ed.text_edit = None;
        ed.tool = Tool::Move;
        ed.selected = ed.doc().unwrap().objects.first().map(|o| o.id);
    }
    rig.frames("selected");
    let fold = |rig: &mut Rig| {
        let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
        doc.objects[0].style.fold
    };
    assert_eq!(fold(&mut rig), 0.25);
    drag_doc(&mut rig, (85.0, 85.0), (100.0, 100.0));
    assert!((fold(&mut rig) - 0.4).abs() < 0.02, "{}", fold(&mut rig));
    assert_eq!(object_boxes(&mut rig), [[60.0, 60.0, 260.0, 160.0]]);
    // Never so large that it takes over the page.
    drag_doc(&mut rig, (100.0, 100.0), (150.0, 150.0));
    assert_eq!(fold(&mut rig), 0.45);

    // On a small page the diamond of a small fold is close to the corner's
    // handle and is still what is dragged there.
    {
        let ed = rig.harness.state_mut().editor_mut();
        let tab = ed.tab_mut().unwrap();
        if let peekture_doc::ObjectKind::Callout { rect, .. } = &mut tab.doc.objects[0].kind {
            *rect = peekture_doc::Rect::from_xywh(60.0, 60.0, 50.0, 60.0);
        }
        tab.doc.objects[0].style.fold = 0.1;
        tab.version += 1;
    }
    rig.frames("small");
    drag_doc(&mut rig, (65.0, 65.0), (75.0, 75.0));
    assert!((fold(&mut rig) - 0.3).abs() < 0.02, "{}", fold(&mut rig));
    assert_eq!(object_boxes(&mut rig), [[60.0, 60.0, 110.0, 120.0]]);

    // Drawn too flat to type in, it gets the default size.
    {
        let ed = rig.harness.state_mut().editor_mut();
        ed.selected = None;
        let tab = ed.tab_mut().unwrap();
        tab.doc.objects.clear();
        tab.version += 1;
        ed.tool = Tool::Callout;
    }
    rig.frames("callout tool again");
    drag_doc(&mut rig, (60.0, 60.0), (260.0, 63.0));
    rig.frames("typing");
    assert_eq!(object_boxes(&mut rig), [[60.0, 60.0, 260.0, 140.0]]);
}

/// An arrow callout points the way the list shows it, not back at where the
/// drag began: right, or left when drawn to the left, also after a
/// drag too short for a box and when a bubble is made an arrow. It keeps its way when resized.
#[test]
fn an_arrow_callout_points_the_way_it_is_drawn() {
    let mut rig = Rig::new("arrow-callout", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    // Which side of its box the tip is on: -1 left, 1 right.
    let side = |rig: &mut Rig| {
        let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
        let peekture_doc::ObjectKind::Callout { rect, tail, .. } = &doc.objects[0].kind else {
            panic!("no callout");
        };
        let c = rect.normalized().center();
        assert!((tail.y - c.y).abs() < 0.5, "{tail:?} {rect:?}");
        (tail.x - c.x).signum()
    };
    for (shape, from, to, expected) in [
        ("Arrow", (60.0, 60.0), (260.0, 160.0), 1.0),
        ("NotchedArrow", (260.0, 160.0), (60.0, 60.0), -1.0),
        ("TaperedArrow", (60.0, 160.0), (261.0, 60.0), 1.0),
        ("SoftArrow", (100.0, 100.0), (109.0, 107.0), 1.0),
        ("RoundArrow", (260.0, 100.0), (60.0, 104.0), -1.0),
        ("Rounded", (60.0, 60.0), (260.0, 160.0), 1.0),
    ] {
        {
            let ed = rig.harness.state_mut().editor_mut();
            ed.text_edit = None;
            ed.selected = None;
            let tab = ed.tab_mut().unwrap();
            tab.doc.objects.clear();
            tab.version += 1;
            ed.tool = Tool::Callout;
        }
        let mut style = Tool::Callout.default_style();
        style.callout = serde_json::from_value(json!(shape)).unwrap();
        let settings = rig.harness.state_mut().settings_mut();
        settings.tool_styles.insert(Tool::Callout, style);
        rig.frames("shape");
        drag_doc(&mut rig, from, to);
        rig.harness.state_mut().editor_mut().text_edit = None;
        rig.frames("drawn");
        assert_eq!(object_boxes(&mut rig).len(), 1, "{shape}");
        let id = rig.harness.state_mut().editor_mut().doc().unwrap().objects[0].id;
        if shape == "Rounded" {
            let style = json!({ "ids": [id], "style": { "callout": "Arrow" } });
            let app = rig.harness.state_mut();
            app.run(&ctx, "object.setStyle", &style).unwrap();
        }
        assert_eq!(side(&mut rig), expected, "{shape}");
        if shape == "RoundArrow" {
            // Too flat for text: only its height is the default one.
            assert_eq!(object_boxes(&mut rig), [[60.0, 100.0, 260.0, 180.0]]);
        }
        // Its box grown well past the tip.
        let doc = &mut rig.harness.state_mut().editor_mut().tab_mut().unwrap().doc;
        let far = peekture_doc::Pt::new(900.0, 170.0);
        doc.objects[0].drag_handle(
            peekture_doc::HandleId::Rect(peekture_doc::Handle::BottomRight),
            far,
        );
        assert_eq!(side(&mut rig), expected, "{shape} resized");
    }
}

/// Ctrl draws a box from its centre, Shift with equal sides.
#[test]
fn ctrl_draws_from_the_centre_and_shift_draws_a_square() {
    let ctrl = egui::Modifiers::COMMAND;
    let shift = egui::Modifiers::SHIFT;
    let mut rig = Rig::new("centre", false, 1.0);
    for (mods, expected) in [
        (ctrl, [160.0, 140.0, 240.0, 160.0]),
        (ctrl | shift, [160.0, 110.0, 240.0, 190.0]),
        (shift, [200.0, 150.0, 240.0, 190.0]),
    ] {
        let ed = rig.harness.state_mut().editor_mut();
        ed.selected = None;
        let tab = ed.tab_mut().unwrap();
        tab.doc.objects.clear();
        tab.version += 1;
        ed.tool = Tool::Shape;
        rig.frames("shape tool");
        drag_doc_holding(&mut rig, mods, (200.0, 150.0), (240.0, 160.0));
        assert_eq!(object_boxes(&mut rig), [expected], "{mods:?}");
    }
}

/// A thick outline is part of what is resized: the handles are on its outer
/// side, and that side follows the pointer.
#[test]
fn the_outer_side_of_the_outline_is_dragged() {
    use peekture_doc::{Color, ObjectKind, Pt, Rect, Style};
    let mut rig = Rig::new("outer-side", false, 1.0);
    let rect = Rect::from_xywh(100.0, 100.0, 100.0, 60.0);
    let callout = ObjectKind::Callout {
        rect,
        tail: Pt::new(120.0, 220.0),
        text: String::new(),
        extra_tails: Vec::new(),
    };
    for (kind, outset) in [
        (ObjectKind::Shape { rect }, 0.0),
        (
            ObjectKind::Spotlight {
                rect,
                corners: Vec::new(),
            },
            0.0,
        ),
        (callout, 20.0),
    ] {
        let ed = rig.harness.state_mut().editor_mut();
        let tab = ed.tab_mut().unwrap();
        tab.doc.objects.clear();
        let style = Style {
            width: 20.0,
            stroke: Color::RED,
            ..Style::default()
        };
        let id = tab.doc.add(kind, style);
        tab.version += 1;
        ed.tool = Tool::Move;
        ed.select_only(id);
        rig.frames("placed");
        let from = (200.0 + outset, 160.0 + outset);
        drag_doc(&mut rig, from, (from.0 + 40.0, from.1 + 30.0));
        let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
        let o = &doc.objects[0];
        let (outer, frame) = (o.outline_outset(), o.frame().unwrap());
        assert_eq!(outer, outset, "{}", o.kind.name());
        assert_eq!(frame, Rect::from_xywh(100.0, 100.0, 140.0, 90.0));
    }
}

/// The frame of a selected object is where its outline ends on the picture,
/// at odd widths too, and the outline is part of what a click picks. A box
/// stays where it was placed at any width: its outline grows inwards.
#[test]
fn a_thicker_outline_grows_inwards() {
    use peekture_doc::{CalloutShape, Color, Document, ObjectKind, Pt, Rect, Style};
    let rect = Rect::from_xywh(40.0, 40.0, 60.0, 40.0);
    let callout = ObjectKind::Callout {
        rect,
        tail: Pt::new(70.0, 60.0),
        text: String::new(),
        extra_tails: Vec::new(),
    };
    let center = Pt::new(70.0, 60.0);
    for kind in [
        ObjectKind::Shape { rect },
        ObjectKind::Spotlight {
            rect,
            corners: Vec::new(),
        },
        ObjectKind::Magnify { rect, source: None },
        ObjectKind::Text {
            rect,
            text: String::new(),
        },
        callout,
        ObjectKind::Step {
            center,
            number: 1,
            turn: peekture_doc::Object::STEP_TURN,
            stretch: None,
        },
    ] {
        for width in [1.0, 2.0, 3.0, 7.0, 12.0] {
            let white = image::Rgba([255, 255, 255, 255]);
            let mut doc = Document::new(image::RgbaImage::from_pixel(140, 120, white));
            let style = Style {
                width,
                stroke: Color::RED,
                fill: Color::WHITE,
                shape: peekture_doc::ShapeKind::Rectangle,
                step_shape: peekture_doc::ShapeKind::Rectangle,
                callout: CalloutShape::RectangleBox,
                shadow: false,
                dim: 0.0,
                font_size: 30.0,
                ..Style::default()
            };
            let id = doc.add(kind.clone(), style);
            let o = doc.get(id).unwrap();
            let outer = o.outer_bounds();
            let what = format!("{} {width}", kind.name());
            if !matches!(kind, ObjectKind::Callout { .. } | ObjectKind::Step { .. }) {
                assert_eq!(outer, rect, "{what}");
            }
            let out = peekture_render::flatten(&doc);
            let red = |p: &image::Rgba<u8>| p.0[1] < 200;
            let left = out
                .enumerate_pixels()
                .filter(|(_, _, p)| red(p))
                .map(|(x, ..)| x);
            let left = left.min().unwrap() as f32;
            assert!(
                (left - outer.min.x).abs() <= 1.0,
                "{what}: {left} {outer:?}"
            );
            // A stroke 1 px wide is a hairline, blurred over two.
            if !matches!(kind, ObjectKind::Step { .. }) && width > 1.0 {
                assert_eq!(left, outer.min.x, "{what}");
            }
            assert!(o.hit_test(Pt::new(outer.min.x + 0.1, 60.0), 0.1), "{what}");
        }
    }
}

/// The same keys on an object placed before: Ctrl resizes it around its
/// centre, Shift in proportion, and Shift turns a line's end in steps of 45°.
#[test]
fn ctrl_and_shift_resize_a_placed_object() {
    let ctrl = egui::Modifiers::COMMAND;
    let shift = egui::Modifiers::SHIFT;
    let mut rig = Rig::new("resize-keys", false, 1.0);
    let place = |rig: &mut Rig, kind: peekture_doc::ObjectKind| {
        let ed = rig.harness.state_mut().editor_mut();
        let tab = ed.tab_mut().unwrap();
        tab.doc.objects.clear();
        let id = tab.doc.add(kind, Tool::Blur.default_style());
        tab.version += 1;
        ed.tool = Tool::Move;
        ed.selected = Some(id);
        rig.frames("placed");
    };
    let (corner, right) = ((220.0, 160.0), (220.0, 140.0));
    let bottom = (180.0, 160.0);
    for (mods, from, to, expected) in [
        (ctrl, corner, (230.0, 180.0), [130.0, 100.0, 230.0, 180.0]),
        (ctrl, right, (240.0, 150.0), [120.0, 120.0, 240.0, 160.0]),
        (ctrl, bottom, (190.0, 170.0), [140.0, 110.0, 220.0, 170.0]),
        (shift, right, (240.0, 150.0), [140.0, 120.0, 240.0, 160.0]),
        // Past the centre and past the far side.
        (ctrl, right, (130.0, 140.0), [130.0, 120.0, 230.0, 160.0]),
        (shift, corner, (260.0, 165.0), [140.0, 120.0, 260.0, 180.0]),
        (
            ctrl | shift,
            corner,
            (240.0, 160.0),
            [120.0, 110.0, 240.0, 170.0],
        ),
        (
            ctrl | shift,
            corner,
            (120.0, 190.0),
            [80.0, 90.0, 280.0, 190.0],
        ),
    ] {
        let rect = peekture_doc::Rect::from_xywh(140.0, 120.0, 80.0, 40.0);
        place(&mut rig, peekture_doc::ObjectKind::Blur { rect });
        drag_doc_holding(&mut rig, mods, from, to);
        assert_eq!(object_boxes(&mut rig), [expected], "{mods:?} to {to:?}");
    }

    // A stroke too, whose box is wider than its points by half the line.
    let points = vec![
        peekture_doc::Pt::new(100.0, 140.0),
        peekture_doc::Pt::new(200.0, 160.0),
    ];
    place(&mut rig, peekture_doc::ObjectKind::Highlight { points });
    let [_, top, x, y] = object_boxes(&mut rig)[0];
    assert!(top < 140.0, "a stroke with a width");
    drag_doc_holding(&mut rig, ctrl, (x, y), (x + 30.0, y + 20.0));
    let [l, t, r, b] = object_boxes(&mut rig)[0];
    assert!(r > x + 15.0 && b > y + 5.0, "it grew: {r} {b}");
    assert!((l + r - 300.0).abs() < 0.1 && (t + b - 300.0).abs() < 0.1);

    let (a, b) = (
        peekture_doc::Pt::new(100.0, 150.0),
        peekture_doc::Pt::new(200.0, 180.0),
    );
    place(&mut rig, peekture_doc::ObjectKind::Line { a, b });
    drag_doc_holding(&mut rig, shift, (200.0, 180.0), (220.0, 155.0));
    let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
    let peekture_doc::ObjectKind::Line { a: start, b: end } = doc.objects[0].kind else {
        panic!("{:?}", doc.objects);
    };
    assert_eq!(start, a);
    assert!((end.y - 150.0).abs() < 0.01 && end.x > 215.0, "{end:?}");
}

/// A drop-down's list opens right under its field, as wide as the field,
/// with rows from edge to edge; a click on a row picks it and closes the
/// list.
#[test]
fn a_drop_down_opens_under_its_field_as_wide_as_it() {
    use egui::accesskit::Role;
    each_look(|rig| {
        let ctx = rig.harness.ctx.clone();
        rig.harness
            .state_mut()
            .run(&ctx, "tool.select", &json!({ "tool": "Step" }))
            .unwrap();
        rig.frames("step tool");
        let find = |rig: &Rig, value: &str| {
            let mut all = rig.harness.query_all_by_role(Role::ComboBox);
            all.find(|n| n.value().as_deref() == Some(value))
                .map(|n| n.rect())
        };
        let names = peekture_doc::StepLabel::ALL.map(|l| l.name());
        let field = find(rig, names[0]).expect("the Labels drop-down");
        let click = |rig: &mut Rig, at: egui::Pos2| {
            for pressed in [true, false] {
                rig.harness.event(egui::Event::PointerMoved(at));
                rig.harness.event(egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                rig.harness.step();
            }
            rig.frames("click");
        };
        click(rig, field.center());
        let mut bottom = field.bottom();
        for name in names {
            let row = rig.harness.get_by_role_and_label(Role::Button, name).rect();
            assert!((row.left() - field.left()).abs() <= 2.0, "{row} {field}");
            assert!((row.right() - field.right()).abs() <= 2.0, "{row} {field}");
            assert!(
                (0.0..=6.0).contains(&(row.top() - bottom)),
                "{row} {bottom}"
            );
            bottom = row.bottom();
        }
        let second = rig
            .harness
            .get_by_role_and_label(Role::Button, names[1])
            .rect();
        click(rig, second.center());
        assert!(find(rig, names[1]).is_some(), "picked");
        let mut rows = rig.harness.query_all_by_label(names[2]);
        assert!(rows.next().is_none(), "closed");
    });
}

/// Moved to a screen of another scale, the pictures were stretched.
#[test]
fn the_style_pictures_are_as_sharp_as_the_screen() {
    let mut rig = Rig::new("swatch-scale", false, 2.0);
    rig.harness.state_mut().editor_mut().tool = Tool::Arrow;
    rig.frames("at 200 %");
    let side = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        ed.swatches[&Tool::Arrow].1[0].size()[0]
    };
    let before = side(&mut rig);
    rig.harness.ctx.set_zoom_factor(0.5);
    rig.frames("at 100 %");
    assert_eq!(side(&mut rig) * 2, before);
}

/// The empty corner between a callout's box and its pointer's tip is not the
/// callout: a click there ends the typing, one on the box does not.
#[test]
fn a_click_beside_the_pointer_ends_the_typing() {
    use peekture_doc::{ObjectKind, Pt, Rect, Style};
    let mut rig = Rig::new("callout-typing", false, 1.0);
    let ed = rig.harness.state_mut().editor_mut();
    let tab = ed.tab_mut().unwrap();
    tab.doc.objects.clear();
    let kind = ObjectKind::Callout {
        rect: Rect::from_xywh(100.0, 100.0, 160.0, 80.0),
        tail: Pt::new(400.0, 320.0),
        text: String::from("Hello"),
        extra_tails: Vec::new(),
    };
    let id = tab.doc.add(kind, Style::default());
    tab.version += 1;
    ed.tool = Tool::Move;
    ed.select_only(id);
    ed.begin_text_edit(id);
    rig.frames("typing");
    // Beside the text, whose own area takes the clicks on it.
    drag_doc(&mut rig, (130.0, 104.0), (130.0, 104.0));
    let ed = rig.harness.state_mut().editor_mut();
    assert!(ed.text_edit.is_some(), "a click on the box");
    assert!(
        ed.doc().unwrap().objects[0]
            .bounds()
            .contains(Pt::new(130.0, 300.0))
    );
    drag_doc(&mut rig, (130.0, 300.0), (130.0, 300.0));
    let ed = rig.harness.state_mut().editor_mut();
    assert!(ed.text_edit.is_none(), "a click beside the pointer");
}

/// Opens a text of `size` px on the 400 x 300 image for typing, zoomed in
/// around the document point `at`.
fn type_zoomed_in(rig: &mut Rig, kind: peekture_doc::ObjectKind, size: f32, zoom: f32, at: f32) {
    let ed = rig.harness.state_mut().editor_mut();
    let tab = ed.tab_mut().unwrap();
    tab.doc.objects.clear();
    let style = peekture_doc::Style {
        font_size: size,
        ..Default::default()
    };
    let id = tab.doc.add(kind, style);
    tab.version += 1;
    tab.view.zoom = zoom;
    let from_centre = egui::vec2(200.0 - at, 150.0 - 20.0);
    tab.view.pan = from_centre * zoom;
    ed.tool = Tool::Move;
    ed.begin_text_edit(id);
    rig.frames("open for typing");
}

/// The glyphs did not fit egui's font texture: it panicked every frame, or
/// asked for more memory than there is.
#[test]
fn huge_text_can_be_typed() {
    use peekture_doc::{ObjectKind, Pt, Rect};
    let mut rig = Rig::new("huge-typing", false, 1.5);
    let rect = Rect::from_xywh(0.0, 0.0, 400.0, 300.0);
    for size in [1000.0, 1e6] {
        let text = String::from("Wg");
        let kinds = [
            ObjectKind::Text {
                rect,
                text: text.clone(),
            },
            ObjectKind::Callout {
                rect,
                tail: Pt::new(40.0, 290.0),
                text,
                extra_tails: Vec::new(),
            },
        ];
        for kind in kinds {
            type_zoomed_in(&mut rig, kind, size, 16.0, 200.0);
            rig.harness.event(egui::Event::Text("\u{e9}".into()));
            rig.frames("typed");
            let ed = rig.harness.state_mut().editor_mut();
            let buffer = &ed.text_edit.as_ref().unwrap().buffer;
            assert!(buffer.contains('\u{e9}'), "{size}: {buffer}");
            ed.text_edit = None;
        }
    }
}

/// Zoomed in, the text being typed sits where it will be drawn: a click
/// between two letters puts the caret there. A box larger than the window
/// was pushed to its edge.
#[test]
fn zoomed_in_text_is_typed_in_its_place() {
    use peekture_doc::{ObjectKind, Rect, Style};
    let mut rig = Rig::new("zoomed-typing", false, 1.0);
    let style = Style {
        font_size: 60.0,
        ..Default::default()
    };
    let rect = Rect::from_xywh(20.0, 0.0, 370.0, 90.0);
    let left = peekture_doc::Object::text_area(&rect, &style).min.x;
    // Below and above the size that is scaled up, and at 800 %.
    for zoom in [1.0, 4.0, 8.0] {
        for letters in 1..=3 {
            let (w, _) = peekture_render::measure_text(&"M".repeat(letters), &style, None);
            let text = String::from("MMMM");
            let kind = ObjectKind::Text { rect, text };
            type_zoomed_in(&mut rig, kind, 60.0, zoom, left + w);
            let at = (left + w + 3.0, 40.0);
            drag_doc(&mut rig, at, at);
            let ctx = &rig.harness.ctx;
            let id = ctx.memory(|m| m.focused()).expect("typing");
            let state = egui::text_edit::TextEditState::load(ctx, id).unwrap();
            let caret = state.cursor.char_range().unwrap().primary.index;
            assert_eq!(caret, letters.into(), "at zoom {zoom}");
        }
    }
}

/// The closed drop-down showing `value`.
fn drop_down<'a>(rig: &'a Rig, value: &str) -> Option<egui_kittest::Node<'a>> {
    let mut all = rig
        .harness
        .query_all_by_role(egui::accesskit::Role::ComboBox);
    all.find(|n| n.value().as_deref() == Some(value))
}

/// Is a list with the row `name` open?
fn has_row(rig: &Rig, name: &'static str) -> bool {
    let role = egui::accesskit::Role::Button;
    let mut rows = rig.harness.query_all_by_role_and_label(role, name);
    rows.next().is_some()
}

/// Put the keyboard on the row `name` of the open list.
fn focus_row(rig: &mut Rig, name: &'static str) {
    let role = egui::accesskit::Role::Button;
    rig.harness.get_by_role_and_label(role, name).focus();
    rig.frames(name);
}

/// What the focused control is called, or shows when it is a drop-down.
fn focused(rig: &Rig) -> String {
    let mut all = rig.harness.query_all_by(|n| n.is_focused());
    let node = all.next().map(|n| {
        let label = n.accesskit_node().label();
        label.or_else(|| n.value()).unwrap_or_default()
    });
    node.unwrap_or_default()
}

fn press(rig: &mut Rig, key: egui::Key) {
    rig.harness.key_press(key);
    rig.frames(key.name());
}

/// A press and a release of the primary button at `at`.
fn click_at(rig: &mut Rig, at: egui::Pos2) {
    rig.harness.hover_at(at);
    for pressed in [true, false] {
        rig.harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    rig.frames("click");
}

/// Enter or Space on a row of a drop-down picks it, closes the list and
/// gives the focus back to the field: the list stayed open.
#[test]
fn enter_and_space_pick_a_row_and_close_the_list() {
    use egui::Key;
    let mut rig = Rig::new("list-keys", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness.state_mut().invoke(&ctx, "edit.preferences");
    rig.frames("Preferences");
    drop_down(&rig, "Light").expect("the theme").focus();
    rig.frames("focused");

    // Enter opens the list and leaves it open; Tab goes to its first row.
    rig.harness.key_press(Key::Enter);
    rig.frames("opened");
    assert!(has_row(&rig, "Dark"), "Enter on the field opens the list");
    rig.harness.key_press(Key::Tab);
    rig.frames("first row");
    rig.harness.key_press(Key::Enter);
    rig.frames("Enter");
    assert!(!has_row(&rig, "Dark"), "Enter left the list open");
    let field = drop_down(&rig, "System").expect("Enter picked the first row");
    assert!(field.is_focused(), "the focus is not back on the field");

    rig.harness.key_press(Key::Enter);
    rig.frames("opened again");
    focus_row(&mut rig, "Dark");
    rig.harness.key_press(Key::Space);
    rig.frames("Space");
    assert!(!has_row(&rig, "Dark"), "Space left the list open");
    let field = drop_down(&rig, "Dark").expect("Space picked the row");
    assert!(field.is_focused(), "the focus is not back on the field");
}

/// The arrow keys go from row to row of an open list, and stay in it: they
/// went to a field hidden under the list.
#[test]
fn arrow_keys_stay_in_the_open_list() {
    use egui::Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Enter};
    let mut rig = Rig::new("list-arrows", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    // Pictures in rows of four, over the other properties.
    rig.harness
        .state_mut()
        .run(&ctx, "tool.select", &json!({ "tool": "Callout" }))
        .unwrap();
    rig.frames("callout");
    // Not the toolbar's Shape.
    let shape = rig.harness.query_all_by_label("Shape");
    shape
        .max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .unwrap()
        .focus();
    rig.frames("the shape tile");
    press(&mut rig, Enter);
    let names = peekture_doc::CalloutShape::ALL.map(|k| k.name());
    focus_row(&mut rig, names[0]);
    for (key, i) in [
        (ArrowRight, 1),
        (ArrowDown, 5),
        (ArrowDown, 9),
        (ArrowLeft, 8),
        (ArrowLeft, 8),
        (ArrowUp, 4),
        (ArrowUp, 0),
    ] {
        press(&mut rig, key);
        assert_eq!(focused(&rig), names[i], "{key:?}");
    }
    rig.escape();
    rig.frames("closed");

    // A list over the other fields of a dialog.
    rig.harness.state_mut().invoke(&ctx, "edit.preferences");
    rig.frames("Preferences");
    drop_down(&rig, "Light").expect("the theme").focus();
    rig.frames("focused");
    press(&mut rig, Enter);
    for (key, name) in [
        (ArrowDown, "System"),
        (ArrowDown, "Light"),
        (ArrowDown, "Dark"),
        (ArrowDown, "Dark"),
        (ArrowUp, "Light"),
        (ArrowUp, "System"),
    ] {
        press(&mut rig, key);
        assert_eq!(focused(&rig), name, "{key:?}");
    }
    press(&mut rig, ArrowUp);
    let field = drop_down(&rig, "Light").expect("the theme");
    assert!(field.is_focused(), "back on the field");
    assert!(has_row(&rig, "Dark"), "still open");
}

/// In a low window a menu opens over its button, not under it: the first
/// arrow down went to the row below the button, in the middle.
#[test]
fn arrow_down_goes_to_the_first_row_of_a_menu_over_its_button() {
    use egui::Key::{ArrowDown, ArrowUp, Enter, Escape};
    let mut rig = Rig::new("menu-over", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let callout = json!({ "tool": "Callout" });
    let app = rig.harness.state_mut();
    app.run(&ctx, "tool.select", &callout).unwrap();
    rig.harness.set_size(egui::vec2(1360.0, 420.0));
    rig.frames("low");
    let names = peekture_doc::CalloutShape::ALL.map(|k| k.name());
    let last = names[names.len() - 1];
    for (key, picture) in [(ArrowDown, names[0]), (ArrowUp, last)] {
        // Not the toolbar's Shape.
        let button = {
            let all = rig.harness.query_all_by_label("Shape");
            let lowest = all.max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
            let lowest = lowest.unwrap();
            lowest.focus();
            lowest.rect()
        };
        rig.frames("the shape tile");
        press(&mut rig, Enter);
        let first = rig.harness.get_by_label(names[0]).rect();
        assert!(first.top() < button.top(), "{first:?} {button:?}");
        press(&mut rig, key);
        assert_eq!(focused(&rig), picture);
        press(&mut rig, Escape);
    }
}

/// Puts the keyboard on the open menu's row whose label contains `name`.
fn on_row(rig: &mut Rig, name: &str) {
    let order = |n: &egui_kittest::Node<'_>| n.rect().top();
    let rows = rig.harness.query_all_by_label_contains(name);
    let row = rows.max_by(|a, b| order(a).total_cmp(&order(b)));
    row.unwrap_or_else(|| panic!("no {name}")).focus();
    rig.frames(name);
}

/// Enter on a row of the menu bar's menus and of the right-click menus runs
/// it and closes the menu, a submenu's row too, as a click does. They stayed
/// open, and the canvas had no keys.
#[test]
fn enter_on_a_row_of_a_context_menu_closes_it() {
    use egui::{Key, Modifiers, PointerButton};
    let mut rig = Rig::new("context-enter", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let closed = |rig: &Rig, what: &str| {
        assert!(!egui::Popup::is_any_open(&ctx), "{what} stayed open");
        assert!(
            ctx.memory(|m| m.focused()).is_none(),
            "{what}: {}",
            focused(rig)
        );
    };
    let tabs = |rig: &mut Rig| rig.harness.state_mut().editor_mut().tabs.len();
    let right = PointerButton::Secondary;

    rig.harness.get_by_label("View").click();
    rig.frames("View");
    on_row(&mut rig, "Dark Theme");
    press(&mut rig, Key::Enter);
    closed(&rig, "View");
    let theme = rig.harness.state_mut().settings_mut().theme;
    assert_eq!(theme, ThemeChoice::Dark);

    // File ▸ New ▸ New from Clipboard's neighbour, all with the keyboard.
    rig.harness.get_by_label("File").click();
    rig.frames("File");
    for key in [Key::ArrowDown, Key::Enter, Key::ArrowRight] {
        press(&mut rig, key);
    }
    assert!(focused(&rig).starts_with("New Image"), "{}", focused(&rig));
    press(&mut rig, Key::Enter);
    assert!(!egui::Popup::is_any_open(&ctx), "File stayed open");
    assert!(span(&rig, "Cancel").is_some(), "no New Image");
    rig.escape();
    rig.frames("cancelled");
    assert_eq!(tabs(&mut rig), 1);

    // Recent Captures, and its submenu.
    click_with(&mut rig, "(400 × 300)", Modifiers::NONE, right);
    on_row(&mut rig, "Duplicate");
    press(&mut rig, Key::Enter);
    closed(&rig, "the tray's menu");
    assert_eq!(tabs(&mut rig), 2);
    rig.harness.state_mut().editor_mut().close(1);
    rig.frames("one again");
    click_with(&mut rig, "(400 × 300)", Modifiers::NONE, right);
    on_row(&mut rig, "Thumbnail Size");
    for key in [Key::Enter, Key::ArrowRight, Key::ArrowUp, Key::ArrowUp] {
        press(&mut rig, key);
    }
    let size = focused(&rig);
    press(&mut rig, Key::Enter);
    closed(&rig, "Thumbnail Size");
    let now = rig.harness.state_mut().settings_mut().tray_size.name();
    assert_eq!(now, size);

    // The canvas: the Enter is not typed into the text it opens.
    let ed = rig.harness.state_mut().editor_mut();
    let id = ed.tab_mut().unwrap().doc.add(
        peekture_doc::ObjectKind::Text {
            rect: peekture_doc::Rect::from_xywh(100.0, 100.0, 200.0, 60.0),
            text: "text".into(),
        },
        peekture_doc::Style::default(),
    );
    ed.tool = Tool::Move;
    rig.frames("a text");
    let at = screen_at(&mut rig, 200.0, 130.0);
    rig.harness.hover_at(at);
    for pressed in [true, false] {
        rig.harness.event(egui::Event::PointerButton {
            pos: at,
            button: right,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    rig.frames("the canvas's menu");
    on_row(&mut rig, "Edit Text");
    press(&mut rig, Key::Enter);
    assert!(
        !egui::Popup::is_any_open(&ctx),
        "the canvas's menu stayed open"
    );
    let ed = rig.harness.state_mut().editor_mut();
    let typing = ed.text_edit.as_ref().map(|t| (t.id, t.buffer.as_str()));
    assert_eq!(typing, Some((id, "text")));
    ed.commit_text_edit();

    // A Quick Style, and a Library card.
    ed.tool = Tool::Arrow;
    ed.clear_selection();
    rig.frames("arrow");
    let at = first_style(&rig).center();
    rig.harness.hover_at(at);
    for pressed in [true, false] {
        rig.harness.event(egui::Event::PointerButton {
            pos: at,
            button: right,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    rig.frames("a style's menu");
    on_row(&mut rig, "Apply");
    press(&mut rig, Key::Enter);
    closed(&rig, "a style's menu");

    let file = rig.data.join("import.png");
    image::RgbaImage::new(20, 20).save(&file).unwrap();
    let app = rig.harness.state_mut();
    let import = json!({ "paths": [file] });
    app.run(&ctx, "file.importToLibrary", &import).unwrap();
    app.run(&ctx, "view.library", &json!({})).unwrap();
    rig.frames("library");
    let before = tabs(&mut rig);
    let card = {
        let mut cards = rig.harness.query_all_by_label_contains("Capture ");
        cards.next().unwrap().accesskit_node().label().unwrap()
    };
    click_with(&mut rig, &card, Modifiers::NONE, right);
    on_row(&mut rig, "Open in Editor");
    press(&mut rig, Key::Enter);
    closed(&rig, "the card's menu");
    assert_eq!(tabs(&mut rig), before + 1);
}

/// The place of the first Quick Style.
fn first_style(rig: &Rig) -> egui::Rect {
    let header = rig.harness.get_by_label("Quick Styles").rect();
    let mut all = rig.harness.root().children_recursive();
    let tile = |r: &egui::Rect| r.top() > header.top() && r.size() == egui::vec2(56.0, 56.0);
    all.find_map(|n| place(&n).filter(tile))
        .expect("a Quick Style")
}

/// Where `n` is, if anywhere (kittest's `rect` panics for one without a place).
fn place(n: &egui_kittest::Node<'_>) -> Option<egui::Rect> {
    n.accesskit_node().bounding_box()?;
    Some(n.rect())
}

/// How many edges are drawn just at `at`.
fn edges(rig: &Rig, at: egui::Rect) -> usize {
    use egui::epaint::Shape;
    let shapes = &rig.harness.output().shapes;
    let near = |r: egui::Rect| r.expand(0.1).contains_rect(at) && at.expand(0.1).contains_rect(r);
    let on = |s: &Shape| matches!(s, Shape::Rect(r) if near(r.rect) && r.stroke.width > 0.0);
    shapes.iter().filter(|s| on(&s.shape)).count()
}

/// The Quick Style, OK, Create and Cancel the keyboard is on have an edge:
/// nothing showed where it was.
#[test]
fn tiles_and_dialog_buttons_the_keyboard_is_on_are_marked() {
    let mut rig = Rig::new("focus-marks", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    for tool in ["Arrow", "CutOut"] {
        let p = json!({ "tool": tool });
        let app = rig.harness.state_mut();
        app.run(&ctx, "tool.select", &p).unwrap();
        rig.frames(tool);
        let at = first_style(&rig);
        assert_eq!(edges(&rig, at.shrink(3.0)), 0, "{tool}");
        let mut all = rig.harness.root().children_recursive();
        all.find(|n| place(n) == Some(at)).unwrap().focus();
        drop(all);
        rig.frames("a tile");
        assert_eq!(edges(&rig, at.shrink(3.0)), 1, "{tool}");
    }
    for (dialog, buttons) in [
        ("file.newImage", ["Create", "Cancel"]),
        ("edit.preferences", ["OK", "Cancel"]),
    ] {
        rig.harness.state_mut().invoke(&ctx, dialog);
        rig.frames(dialog);
        for name in buttons {
            // Not the toolbar's Create.
            let button = |rig: &Rig| {
                let all = rig.harness.query_all_by_label(name);
                let lowest = all.max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
                let lowest = lowest.unwrap();
                lowest.focus();
                lowest.rect()
            };
            let at = button(&rig).expand(3.0);
            assert_eq!(edges(&rig, at), 0, "{dialog} {name}");
            rig.frames(name);
            assert_eq!(edges(&rig, at), 1, "{dialog} {name}");
        }
        rig.escape();
        rig.frames("closed");
    }
}

/// Tab stopped twice on a colour button: New Image's is the one between
/// Height and Create.
#[test]
fn tab_stops_once_on_a_colour_button() {
    use egui::accesskit::Role;
    let mut rig = Rig::new("colour-tab", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness.state_mut().invoke(&ctx, "file.newImage");
    rig.frames("New Image");
    let fields = rig.harness.query_all_by_role(Role::TextInput);
    let height = fields.max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
    height.unwrap().focus();
    rig.frames("on Height");
    press(&mut rig, egui::Key::Tab);
    assert_ne!(focused(&rig), "Create", "past the colour button");
    press(&mut rig, egui::Key::Tab);
    assert_eq!(focused(&rig), "Create");
}

/// Opened with the mouse, nothing has the focus: Tab went to the menu bar, as
/// if no popup were there, and the arrows did nothing.
#[test]
fn tab_goes_into_a_popup_opened_with_the_mouse() {
    use egui::{Key, Modifiers};
    let mut rig = Rig::new("popup-tab", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let app = rig.harness.state_mut();
    let arrow = json!({ "tool": "Arrow" });
    app.run(&ctx, "tool.select", &arrow).unwrap();
    rig.frames("arrow");
    let white = peekture_doc::Color::WHITE.to_hex();
    for (button, first) in [
        ("More", "Selection"),
        ("Help", "Keyboard Shortcuts"),
        ("Color", white.as_str()),
    ] {
        for key in [Key::Tab, Key::ArrowDown] {
            rig.harness.get_by_label(button).click();
            rig.frames(button);
            press(&mut rig, key);
            assert!(
                focused(&rig).starts_with(first),
                "{button} {key:?}: {}",
                focused(&rig)
            );
            rig.escape();
            rig.frames("closed");
        }
    }
    rig.harness.get_by_label("More").click();
    rig.frames("More");
    rig.harness.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    rig.frames("Shift+Tab");
    assert_eq!(focused(&rig), "Customize Toolbar…");
    // On from there, egui's way.
    rig.harness.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    rig.frames("Shift+Tab");
    let up = focused(&rig);
    press(&mut rig, Key::Tab);
    assert_eq!(focused(&rig), "Customize Toolbar…");
    assert_ne!(up, "Customize Toolbar…");
}

/// The arrow keys go from colour to colour and stay in the popup: they went
/// to the controls behind it. In a value field they move the cursor.
#[test]
fn arrow_keys_stay_in_the_colours() {
    use egui::Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Enter};
    use egui::accesskit::Role;
    let mut rig = Rig::new("colour-arrows", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let app = rig.harness.state_mut();
    let arrow = json!({ "tool": "Arrow" });
    app.run(&ctx, "tool.select", &arrow).unwrap();
    rig.frames("arrow");
    rig.harness
        .get_by_role_and_label(Role::Button, "Color")
        .focus();
    rig.frames("the tile");
    press(&mut rig, Enter);
    let grey = |v: u8| peekture_doc::Color::rgb(v, v, v).to_hex();
    for (key, colour) in [
        (ArrowDown, grey(255)),
        (ArrowRight, grey(164)),
        (ArrowDown, grey(68)),
        (ArrowLeft, grey(0)),
        (ArrowLeft, grey(0)),
    ] {
        press(&mut rig, key);
        assert_eq!(focused(&rig), colour, "{key:?}");
    }
    let inside = || {
        let on = ctx
            .memory(|m| m.focused())
            .and_then(|id| ctx.read_response(id));
        on.is_some_and(|r| r.layer_id.order == egui::Order::Foreground)
    };
    for key in [
        ArrowDown, ArrowDown, ArrowDown, ArrowLeft, ArrowDown, ArrowDown, ArrowDown,
    ] {
        press(&mut rig, key);
        assert!(inside(), "{key:?} left the colours");
    }
    {
        let mut all = rig.harness.query_all_by_role(Role::TextInput);
        let hex = all.find(|n| n.value().is_some_and(|v| v.starts_with('#')));
        hex.expect("the hex field").focus();
    }
    rig.frames("the hex field");
    let field = ctx.memory(|m| m.focused());
    assert!(ctx.text_edit_focused());
    for key in [ArrowLeft, ArrowUp, ArrowDown] {
        press(&mut rig, key);
        assert_eq!(ctx.memory(|m| m.focused()), field, "{key:?} left it");
    }
}

/// In a low window, the lowest it can be made too, More ran past the bottom
/// edge: it scrolls, and follows the keyboard.
#[test]
fn the_more_menu_scrolls_in_a_low_window() {
    use egui::Key;
    let mut rig = Rig::new("more-low", false, 1.0);
    for height in [560.0, 380.0] {
        rig.harness.set_size(egui::vec2(1360.0, height));
        rig.frames("low");
        rig.harness.get_by_label("More").click();
        rig.frames("More");
        let place = |rig: &Rig, name: &str| {
            let all = rig.harness.query_all_by_label(name);
            let lowest = all.max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
            lowest.unwrap().rect()
        };
        let button = place(&rig, "More");
        let last = "Customize Toolbar…";
        assert!(
            place(&rig, last).bottom() > height,
            "{height}: nothing to scroll"
        );
        press(&mut rig, Key::ArrowUp);
        rig.frames("scrolled");
        for _ in 0..30 {
            rig.harness.step();
        }
        assert_eq!(focused(&rig), last);
        assert!(
            place(&rig, last).bottom() < height,
            "{height}: {:?}",
            place(&rig, last)
        );
        let layer = ctx_layer(&rig);
        assert!(
            layer.top() >= button.bottom() - 1.0 && layer.bottom() <= height,
            "{layer:?}"
        );
        rig.escape();
        rig.frames("closed");
    }
}

/// The place of the open menu.
fn ctx_layer(rig: &Rig) -> egui::Rect {
    let ctx = &rig.harness.ctx;
    let on = ctx
        .memory(|m| m.focused())
        .and_then(|id| ctx.read_response(id));
    let layer = on.expect("the keyboard in the menu").layer_id;
    ctx.memory(|m| m.area_rect(layer.id)).expect("the menu")
}

/// A file far down in folders made Save Changes? as wide as its path.
#[test]
fn a_long_path_does_not_widen_save_changes() {
    let mut rig = Rig::new("long-path", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let long = format!("C:/{}shot.peekture", "a folder/".repeat(40));
    let ed = rig.harness.state_mut().editor_mut();
    ed.tab_mut().unwrap().path = Some(PathBuf::from(&long));
    ed.edit("Round", |d| d.corner_radius = 5.0);
    rig.harness.state_mut().invoke(&ctx, "file.close");
    rig.frames("asked");
    assert!(span(&rig, "Save Changes?").is_some());
    let short = span(&rig, "…").filter(|_| span(&rig, &long).is_none());
    let (x0, x1, y0, y1) = {
        let mut all = rig.harness.query_all_by_label_contains("shot.peekture");
        let r = all.next().expect("the file's name").rect();
        assert!(short.is_some());
        (r.left(), r.right(), r.top(), r.bottom())
    };
    assert!(x1 - x0 <= 421.0 && x1 - x0 > 350.0, "{x0} {x1}");
    rig.harness
        .hover_at(egui::pos2((x0 + x1) / 2.0, (y0 + y1) / 2.0));
    rig.frames("hover");
    rig.frames("still");
    assert!(span(&rig, &long).is_some(), "no hover text");
}

/// The picture the keyboard is on has an accent edge: nothing showed it.
#[test]
fn a_picture_the_keyboard_is_on_is_marked() {
    use egui::epaint::Shape;
    let mut rig = Rig::new("picture-focus", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness
        .state_mut()
        .run(&ctx, "tool.select", &json!({ "tool": "Blur" }))
        .unwrap();
    rig.frames("blur");
    let role = egui::accesskit::Role::Button;
    rig.harness.get_by_role_and_label(role, "Type").focus();
    rig.frames("the tile");
    press(&mut rig, egui::Key::Enter);
    let at = rig.harness.get_by_role_and_label(role, "Solid").rect();
    let edges = |rig: &Rig| {
        let shapes = &rig.harness.output().shapes;
        let on = |s: &Shape| matches!(s, Shape::Rect(r) if r.rect == at && r.stroke.width > 0.0);
        shapes.iter().filter(|s| on(&s.shape)).count()
    };
    assert_eq!(edges(&rig), 0);
    focus_row(&mut rig, "Solid");
    assert_eq!(edges(&rig), 1);

    // The current colour, with its ring, too.
    rig.harness
        .state_mut()
        .run(&ctx, "tool.select", &json!({ "tool": "Arrow" }))
        .unwrap();
    let settings = rig.harness.state_mut().settings_mut();
    let hex: &'static str = settings.style_for(Tool::Arrow).stroke.to_hex().leak();
    rig.frames("arrow");
    rig.harness.get_by_role_and_label(role, "Color").focus();
    rig.frames("the colour tile");
    press(&mut rig, egui::Key::Enter);
    let at = rig.harness.get_by_role_and_label(role, hex).rect();
    let edges = |rig: &Rig| {
        let shapes = &rig.harness.output().shapes;
        let near =
            |r: egui::Rect| r.contains_rect(at.shrink(3.0)) && at.expand(6.0).contains_rect(r);
        let on = |s: &Shape| matches!(s, Shape::Rect(r) if near(r.rect) && r.stroke.width > 0.0);
        shapes.iter().filter(|s| on(&s.shape)).count()
    };
    let without = edges(&rig);
    focus_row(&mut rig, hex);
    assert_eq!(edges(&rig), without + 2);
}

/// Enter on a row of a menu of the toolbar or of Shadow ▾ picks it and
/// closes the menu, which stayed open; the focus is on nothing, so the
/// canvas has the keys.
#[test]
fn enter_on_a_row_of_a_menu_closes_it() {
    use egui::Key;
    use egui::accesskit::Role;
    let mut rig = Rig::new("menu-enter", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness.get_by_label("More").click();
    rig.frames("More");
    focus_row(&mut rig, "Magnify");
    press(&mut rig, Key::Enter);
    assert!(!has_row(&rig, "Customize Toolbar…"), "More stayed open");
    let tool = rig.harness.state_mut().editor_mut().tool;
    assert_eq!(tool, Tool::Magnify);
    assert_eq!(ctx.memory(|m| m.focused()), None);

    rig.harness
        .state_mut()
        .run(&ctx, "tool.select", &json!({ "tool": "Arrow" }))
        .unwrap();
    rig.frames("arrow");
    rig.harness.get_by_label("Shadow ▾").click();
    rig.frames("Shadow");
    let row = |rig: &Rig| {
        let role = Role::RadioButton;
        let mut all = rig.harness.query_all_by_role_and_label(role, "No shadow");
        all.next().map(|n| n.focus()).is_some()
    };
    assert!(row(&rig));
    rig.frames("on No shadow");
    press(&mut rig, Key::Enter);
    assert!(!row(&rig), "Shadow stayed open");
    let style = rig.harness.state_mut().settings_mut();
    assert!(!style.style_for(Tool::Arrow).shadow);

    // Create ▸ New Image…: the menu closes and the dialog is there to fill in.
    rig.harness.get_by_label("Create").click();
    rig.frames("Create");
    assert!(span(&rig, "New from Clipboard").is_some());
    {
        let mut rows = rig.harness.query_all_by_label_contains("New Image…");
        rows.next().unwrap().focus();
    }
    rig.frames("on New Image…");
    press(&mut rig, Key::Enter);
    assert!(
        span(&rig, "New from Clipboard").is_none(),
        "Create stayed open"
    );
    assert!(span(&rig, "Cancel").is_some(), "no New Image dialog");
    assert_eq!(rig.harness.state_mut().editor_mut().tabs.len(), 1);
}

/// Right after a pick with the keyboard, in a drop-down or the colours, Ctrl
/// shortcuts work, though the field has the focus; keys without Ctrl stay
/// with the field, and a text box keeps all of its keys.
#[test]
fn ctrl_shortcuts_work_right_after_a_pick_with_the_keyboard() {
    use egui::accesskit::Role;
    use egui::{Key, Modifiers};
    let mut rig = Rig::new("pick-undo", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let size = |rig: &mut Rig| {
        let d = rig.harness.state_mut().editor_mut().doc().unwrap();
        (d.width(), d.height())
    };
    let run = |rig: &mut Rig, id: &str, p: serde_json::Value| {
        rig.harness.state_mut().run(&ctx, id, &p).unwrap();
        rig.frames(id);
    };
    let undo = |rig: &mut Rig| {
        rig.harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
        rig.frames("Ctrl+Z");
    };
    run(&mut rig, "tool.select", json!({ "tool": "Step" }));
    run(&mut rig, "image.rotate", json!({ "direction": "left" }));
    assert_eq!(size(&mut rig), (300, 400));
    let names = peekture_doc::StepLabel::ALL.map(|l| l.name());
    drop_down(&rig, names[0]).expect("the labels").focus();
    rig.frames("focused");
    press(&mut rig, Key::Enter);
    focus_row(&mut rig, names[1]);
    press(&mut rig, Key::Enter);
    let field = drop_down(&rig, names[1]).expect("picked");
    assert!(field.is_focused());
    undo(&mut rig);
    assert_eq!(size(&mut rig), (400, 300), "after a drop-down");

    // A colour: Enter picks it and closes the colours.
    run(&mut rig, "tool.select", json!({ "tool": "Arrow" }));
    run(&mut rig, "image.rotate", json!({ "direction": "left" }));
    rig.harness
        .get_by_role_and_label(Role::Button, "Color")
        .focus();
    rig.frames("the colour tile");
    press(&mut rig, Key::Enter);
    let blue = peekture_doc::Color::BLUE;
    let hex: &'static str = blue.to_hex().leak();
    focus_row(&mut rig, hex);
    press(&mut rig, Key::Enter);
    assert!(!has_row(&rig, hex), "the colours stayed open");
    let settings = rig.harness.state_mut().settings_mut();
    assert_eq!(settings.style_for(Tool::Arrow).stroke, blue);
    assert_eq!(focused(&rig), "Color");
    undo(&mut rig);
    assert_eq!(size(&mut rig), (400, 300), "after a colour");

    // Delete under the focus is not the canvas's.
    let ed = rig.harness.state_mut().editor_mut();
    let mut id = 0;
    ed.edit("Add", |d| {
        let rect = peekture_doc::Rect::from_xywh(20.0, 20.0, 50.0, 50.0);
        id = d.add(
            peekture_doc::ObjectKind::Shape { rect },
            peekture_doc::Style::default(),
        );
    });
    ed.select_only(id);
    rig.frames("a shape");
    rig.harness.get_by_label("Copy All").focus();
    rig.frames("a button focused");
    press(&mut rig, Key::Delete);
    let count = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        ed.doc().unwrap().objects.len()
    };
    assert_eq!(count(&mut rig), 1, "Delete with a button focused");

    // The Library's search box: its own undo, not the capture's.
    run(&mut rig, "view.library", json!({}));
    rig.harness.get_by_role(Role::TextInput).focus();
    rig.frames("search");
    rig.harness.event(egui::Event::Text("ab".into()));
    rig.frames("typed");
    undo(&mut rig);
    assert_eq!(count(&mut rig), 1, "Ctrl+Z in a text box");
}

/// Enter in New Image creates the image from a number box, opens the
/// colours on the colour button, and cancels on Cancel: it always created.
#[test]
fn enter_in_new_image_is_the_focused_buttons() {
    use egui::Key;
    use egui::accesskit::Role;
    let mut rig = Rig::new("new-image-enter", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let sizes = |rig: &mut Rig| -> Vec<u32> {
        let tabs = &rig.harness.state_mut().editor_mut().tabs;
        tabs.iter().map(|t| t.doc.width()).collect()
    };
    let cancel = |rig: &Rig| span(rig, "Cancel");
    rig.harness.state_mut().invoke(&ctx, "file.newImage");
    rig.frames("New Image");
    rig.harness
        .get_by_role_and_label(Role::Button, "Cancel")
        .focus();
    rig.frames("on Cancel");
    press(&mut rig, Key::Enter);
    assert!(cancel(&rig).is_none(), "still open");
    assert_eq!(sizes(&mut rig), [400], "created by Cancel");

    rig.harness.state_mut().invoke(&ctx, "file.newImage");
    rig.frames("New Image");
    let fields = rig.harness.query_all_by_role(Role::TextInput);
    let mut fields: Vec<egui::Rect> = fields.map(|n| n.rect()).collect();
    fields.sort_by(|a, b| a.top().total_cmp(&b.top()));
    let [width, height] = fields[..] else {
        panic!("{fields:?}");
    };
    // The colour button is under the two.
    let at = height.center() + egui::vec2(0.0, 26.0);
    rig.harness
        .root()
        .children_recursive()
        .filter(|n| {
            let b = n.accesskit_node().bounding_box().unwrap_or_default();
            let at = egui::accesskit::Point::new(at.x.into(), at.y.into());
            b.contains(at) && b.width() < 70.0
        })
        .last()
        .expect("the colour button")
        .focus();
    rig.frames("on the colour button");
    press(&mut rig, Key::Enter);
    assert_eq!(sizes(&mut rig), [400], "created by the colour button");
    assert!(span(&rig, "No colour").is_some(), "no colours");
    rig.harness.get_by_label("No colour").focus();
    rig.frames("on No colour");
    press(&mut rig, Key::Enter);
    assert!(span(&rig, "No colour").is_none(), "the colours stayed open");
    assert_eq!(sizes(&mut rig), [400], "created by a colour");

    click_at(&mut rig, width.center());
    rig.harness
        .key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    rig.harness.event(egui::Event::Text("250".into()));
    rig.frames("typed");
    press(&mut rig, Key::Enter);
    assert_eq!(sizes(&mut rig), [400, 250]);
    assert!(cancel(&rig).is_none(), "still open");
}

/// With a card's menu open, Escape closes the menu only and Delete and
/// Enter do nothing; Enter on a focused button or card is theirs, and in the
/// search box it opens nothing.
#[test]
fn library_keys_under_a_card_menu_leave_the_picks_alone() {
    use egui::accesskit::Role;
    use egui::{Key, Modifiers, PointerButton};
    let mut rig = Rig::new("library-menu", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let files: Vec<String> = (0..3)
        .map(|i| {
            let p = rig.data.join(format!("import{i}.png"));
            image::RgbaImage::new(20 + i, 20).save(&p).unwrap();
            p.display().to_string()
        })
        .collect();
    let import = json!({ "paths": files });
    let app = rig.harness.state_mut();
    app.run(&ctx, "file.importToLibrary", &import).unwrap();
    app.run(&ctx, "view.library", &json!({})).unwrap();
    rig.frames("library");
    let cards = |rig: &Rig| -> Vec<(String, bool)> {
        let all = rig.harness.query_all_by_label_contains("Capture ");
        all.map(|n| n.accesskit_node())
            .map(|n| {
                let on = n.toggled() == Some(egui::accesskit::Toggled::True);
                (n.label().unwrap(), on)
            })
            .collect()
    };
    let picked = |rig: &Rig| cards(rig).iter().filter(|(_, on)| *on).count();
    let open = |rig: &mut Rig| rig.harness.state_mut().editor_mut().tabs.len();
    let names: Vec<String> = cards(&rig).into_iter().map(|(n, _)| n).collect();
    let tabs = open(&mut rig);
    let left = PointerButton::Primary;
    click_with(&mut rig, &names[0], Modifiers::NONE, left);
    click_with(&mut rig, &names[1], Modifiers::COMMAND, left);
    let right = PointerButton::Secondary;
    click_with(&mut rig, &names[0], Modifiers::NONE, right);
    let menu = |rig: &Rig| span(rig, "Open 2 in Editor").is_some();
    assert!(menu(&rig));
    press(&mut rig, Key::Delete);
    assert!(
        span(&rig, "moved to the Recycle Bin").is_none(),
        "Delete under the menu"
    );
    press(&mut rig, Key::Enter);
    assert_eq!(open(&mut rig), tabs, "Enter under the menu");
    press(&mut rig, Key::Escape);
    assert!(!menu(&rig), "the menu stayed open");
    assert_eq!(picked(&rig), 2, "Escape also dropped the picks");

    // Enter on Cancel cancels, on a button it is the button's.
    press(&mut rig, Key::Delete);
    assert!(
        span(&rig, "moved to the Recycle Bin").is_some(),
        "not asked"
    );
    rig.harness
        .get_by_role_and_label(Role::Button, "Cancel")
        .focus();
    rig.frames("on Cancel");
    press(&mut rig, Key::Enter);
    assert!(
        span(&rig, "moved to the Recycle Bin").is_none(),
        "still asking"
    );
    assert_eq!(cards(&rig).len(), names.len());
    assert_eq!(open(&mut rig), tabs, "Enter on Cancel");
    rig.harness.get_by_label("Open Library Folder").focus();
    rig.frames("on a button");
    press(&mut rig, Key::Enter);
    assert_eq!(open(&mut rig), tabs, "Enter on a button");
    rig.harness.get_by_role(Role::TextInput).focus();
    rig.frames("on the search box");
    press(&mut rig, Key::Delete);
    assert!(
        span(&rig, "moved to the Recycle Bin").is_none(),
        "Delete in the search box"
    );
    press(&mut rig, Key::Enter);
    assert_eq!(open(&mut rig), tabs, "Enter in the search box");
    assert_eq!(picked(&rig), 2);

    // On a card: that one opens.
    rig.harness.get_by_label(&names[2]).focus();
    rig.frames("on a card");
    press(&mut rig, Key::Enter);
    assert_eq!(open(&mut rig), tabs + 1, "Enter on a card");
}

/// Enter on the row of a submenu opens the submenu, Enter again closes it;
/// the list stays open both times.
#[test]
fn enter_on_a_submenu_keeps_the_list_open() {
    use egui::accesskit::Role;
    let mut rig = Rig::new("list-submenu", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    // A tool without an "Advanced" group of its own in the side panel.
    rig.harness
        .state_mut()
        .run(&ctx, "tool.select", &json!({ "tool": "Arrow" }))
        .unwrap();
    rig.harness.state_mut().show_capture_window();
    rig.frames("Capture Window");
    click_lowest(&mut rig, "Image");
    let at = drop_down(&rig, "Region").expect("Selection").rect();
    click_at(&mut rig, at.center());
    {
        let mut rows = rig.harness.query_all_by_label_contains("Advanced");
        rows.find(|n| n.accesskit_node().role() == Role::Button)
            .expect("the Advanced row")
            .focus();
    }
    rig.frames("on Advanced");
    rig.harness.key_press(egui::Key::Enter);
    rig.frames("submenu opened");
    assert!(span(&rig, "Multiple Area").is_some(), "no submenu");
    rig.harness.key_press(egui::Key::Enter);
    rig.frames("submenu closed");
    assert!(span(&rig, "Multiple Area").is_none(), "submenu still open");
    assert!(has_row(&rig, "Panoramic"), "the list closed with it");
}

/// Enter resizes from the Image Size popover, but not while its Units list
/// is open or Units has the focus: picking a unit applied the size too.
#[test]
fn enter_on_units_or_in_its_list_does_not_resize() {
    use egui::Key;
    use egui::accesskit::Role;
    let mut rig = Rig::new("units-enter", false, 1.0);
    rig.frames("open");
    rig.harness.get_by_label("400 x 300px").click();
    rig.frames("size popover");
    let popover = |rig: &Rig| span(rig, "Apply").is_some();

    // The list opened with the mouse: nothing has the focus.
    rig.harness
        .get_by_role_and_label(Role::ComboBox, "Pixels")
        .click();
    rig.frames("Units list");
    assert!(has_row(&rig, "Percent"));
    rig.harness.key_press(Key::Enter);
    rig.frames("Enter under the list");
    assert!(popover(&rig), "Enter under the open list applied the size");

    focus_row(&mut rig, "Percent");
    rig.harness.key_press(Key::Enter);
    rig.frames("Enter on a row");
    assert!(popover(&rig), "Enter on a row applied the size");
    assert!(!has_row(&rig, "Percent"), "Enter left the list open");
    let units = rig.harness.get_by_role_and_label(Role::ComboBox, "Percent");
    assert!(units.is_focused(), "the focus is not back on Units");

    rig.harness.key_press(Key::Enter);
    rig.frames("Enter on Units");
    assert!(popover(&rig), "Enter on Units applied the size");
    assert!(has_row(&rig, "Pixels"), "Enter on Units opens its list");

    // With the list closed and nothing focused, Enter applies.
    rig.escape();
    rig.frames("list closed");
    rig.harness.key_press(Key::Enter);
    rig.frames("Enter");
    assert!(!popover(&rig), "Enter no longer applies the size");
}

/// Escape with the Units list open closes the list, a second one the
/// popover: the first closed both.
#[test]
fn escape_closes_the_units_list_before_its_popover() {
    use egui::accesskit::Role;
    let mut rig = Rig::new("units-escape", false, 1.0);
    rig.frames("open");
    rig.harness.get_by_label("400 x 300px").click();
    rig.frames("size popover");
    rig.harness
        .get_by_role_and_label(Role::ComboBox, "Pixels")
        .click();
    rig.frames("Units list");
    assert!(has_row(&rig, "Percent"));
    rig.escape();
    rig.frames("first Escape");
    assert!(!has_row(&rig, "Percent"), "Escape left the list open");
    assert!(span(&rig, "Apply").is_some(), "Escape closed the popover");
    rig.escape();
    rig.frames("second Escape");
    assert!(span(&rig, "Apply").is_none(), "the popover stayed open");
}

/// A click outside Preferences while a list is open closes the list and
/// keeps the dialog with its edits; the next one cancels.
#[test]
fn a_click_outside_preferences_closes_an_open_list_first() {
    use egui::accesskit::Role;
    let mut rig = Rig::new("prefs-outside", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness.state_mut().invoke(&ctx, "edit.preferences");
    rig.frames("Preferences");
    let open = |rig: &mut Rig, value: &str| {
        let at = drop_down(rig, value).expect("the theme").rect();
        click_at(rig, at.center());
        assert!(has_row(rig, "System"), "no list");
    };
    open(&mut rig, "Light");
    let dark = rig.harness.get_by_role_and_label(Role::Button, "Dark");
    let at = dark.rect().center();
    click_at(&mut rig, at);
    open(&mut rig, "Dark");

    let outside = egui::pos2(40.0, 600.0);
    click_at(&mut rig, outside);
    assert!(!has_row(&rig, "System"), "the list stayed open");
    assert!(drop_down(&rig, "Dark").is_some(), "the edits are gone");
    click_at(&mut rig, outside);
    assert!(drop_down(&rig, "Dark").is_none(), "the dialog stayed open");
    let theme = rig.harness.state_mut().settings_mut().theme;
    assert_eq!(theme, ThemeChoice::Light, "cancelled");
}

/// A font name too long for its field is shown whole on hover.
#[test]
fn a_cut_font_name_shows_whole_on_hover() {
    const FONT: &str = "A Font Family With A Name Much Too Long For Its Little Field";
    let mut rig = Rig::new("long-font", false, 1.0);
    let ed = rig.harness.state_mut().editor_mut();
    let text = peekture_doc::ObjectKind::Text {
        rect: peekture_doc::Rect::from_xywh(20.0, 20.0, 200.0, 60.0),
        text: "text".into(),
    };
    let style = peekture_doc::Style {
        font_family: FONT.into(),
        ..Default::default()
    };
    let id = ed.tab_mut().unwrap().doc.add(text, style);
    ed.selected = Some(id);
    ed.tool = Tool::Move;
    rig.frames("a text selected");
    let field = drop_down(&rig, FONT).expect("the font").rect();
    assert!(span(&rig, FONT).is_none());
    rig.harness.hover_at(field.center());
    rig.frames("hover");
    rig.frames("still");
    assert!(span(&rig, FONT).is_some(), "no hover text");
}

/// Enter in the Width box applies it, though Enter on Units does not.
#[test]
fn enter_in_a_number_box_resizes() {
    let mut rig = Rig::new("width-enter", false, 1.0);
    rig.frames("open");
    rig.harness.get_by_label("400 x 300px").click();
    rig.frames("size popover");
    let units = span(&rig, "Pixels").unwrap();
    let width = egui::pos2(units.1 as f32 - 40.0, units.2 as f32 + 38.0);
    click_at(&mut rig, width);
    rig.harness
        .key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    rig.harness.event(egui::Event::Text("200".into()));
    rig.frames("typed");
    rig.harness.key_press(egui::Key::Enter);
    rig.frames("Enter");
    let doc = rig.harness.state_mut().editor_mut().doc().unwrap().clone();
    assert_eq!((doc.width(), doc.height()), (200, 150));
}

/// A row picked with the mouse leaves the focus alone: a focused field takes
/// the keys of the canvas.
#[test]
fn a_click_on_a_row_does_not_focus_the_field() {
    let mut rig = Rig::new("list-mouse", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness.state_mut().invoke(&ctx, "edit.preferences");
    rig.frames("Preferences");
    let at = drop_down(&rig, "Light").expect("the theme").rect().center();
    click_at(&mut rig, at);
    let role = egui::accesskit::Role::Button;
    let row = rig.harness.get_by_role_and_label(role, "Dark").rect();
    click_at(&mut rig, row.center());
    assert!(drop_down(&rig, "Dark").is_some(), "picked");
    assert!(!has_row(&rig, "Light"), "closed");
    assert_eq!(ctx.memory(|m| m.focused()), None);
}

/// Moving or resizing the box of a two-pointer callout, or dragging its
/// first pointer, leaves the second one where it points; moving the whole
/// callout takes both along. Each drag is one undo step, and one that ends
/// where it began none.
#[test]
fn dragging_a_callout_leaves_its_other_pointer_alone() {
    use peekture_doc::{CalloutShape, HandleId, ObjectKind, Pt, Rect, Style};
    let mut rig = Rig::new("two-pointers", false, 1.0);
    let rect = Rect::from_xywh(120.0, 80.0, 120.0, 60.0);
    let (first, second) = (Pt::new(230.0, 220.0), Pt::new(130.0, 220.0));
    let kind = ObjectKind::Callout {
        rect,
        tail: first,
        text: String::from("Hi"),
        extra_tails: Vec::new(),
    };
    let ed = rig.harness.state_mut().editor_mut();
    ed.tool = Tool::Move;
    let style = Style {
        callout: CalloutShape::Rounded,
        callout_tails: 2,
        ..Style::default()
    };
    ed.edit("Add Callout", |d| {
        d.objects.clear();
        d.add(kind, style);
    });
    let callout_id = ed.doc().unwrap().objects[0].id;
    ed.select_only(callout_id);
    rig.frames("callout");
    let callout = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        let o = &ed.doc().unwrap().objects[0];
        (o.frame().unwrap(), o.pointers())
    };
    let handle = |rig: &mut Rig, id: HandleId| {
        let ed = rig.harness.state_mut().editor_mut();
        let handles = ed.doc().unwrap().objects[0].handles();
        handles.into_iter().find(|(h, _)| *h == id).unwrap().1
    };
    let steps = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        let mut history = ed.tab().unwrap().history.clone();
        let mut doc = ed.doc().unwrap().clone();
        let mut n = 0;
        while history.undo(&mut doc).unwrap().is_some() {
            n += 1;
        }
        n
    };
    let before = steps(&mut rig);
    assert_eq!(callout(&mut rig), (rect, vec![first, second]));
    let right = HandleId::Rect(peekture_doc::Handle::Right);
    let d = Pt::new(20.0, 10.0);
    for (what, id, box_, tails) in [
        (
            "box moved",
            HandleId::MoveBox,
            rect.translate(d),
            [first, second],
        ),
        (
            "resized",
            right,
            Rect::new(rect.min, Pt::new(rect.max.x + 20.0, rect.max.y)),
            [first, second],
        ),
        ("pointer", HandleId::Tail, rect, [first + d, second]),
    ] {
        let from = handle(&mut rig, id);
        drag_doc(&mut rig, (from.x, from.y), (from.x + d.x, from.y + d.y));
        let (now, points) = callout(&mut rig);
        let near = |a: Pt, b: Pt| a.distance(b) < 0.6;
        assert!(
            near(now.min, box_.min) && near(now.max, box_.max),
            "{what}: {now:?}"
        );
        assert!(near(points[0], tails[0]), "{what}: {points:?}");
        assert!(near(points[1], tails[1]), "{what}: {points:?}");
        assert_eq!(steps(&mut rig), before + 1, "{what}");
        rig.harness.state_mut().editor_mut().undo();
        assert_eq!(
            callout(&mut rig),
            (rect, vec![first, second]),
            "{what} undone"
        );
        rig.harness.state_mut().editor_mut().select_only(callout_id);
        rig.frames("again");
    }
    // Away and back again: nothing to undo.
    let from = handle(&mut rig, HandleId::Tail);
    let (at, far) = (
        screen_at(&mut rig, from.x, from.y),
        screen_at(&mut rig, from.x + 40.0, from.y),
    );
    for (pos, pressed) in [(at, true), (at, false)] {
        rig.harness.hover_at(pos);
        rig.harness.step();
        rig.harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        rig.harness.step();
        if pressed {
            rig.harness.hover_at(far);
            rig.harness.step();
            let (_, points) = callout(&mut rig);
            assert!(points[0].x > first.x + 30.0, "{points:?}");
        }
    }
    rig.frames("back again");
    assert_eq!(callout(&mut rig), (rect, vec![first, second]));
    assert_eq!(steps(&mut rig), before, "back where it began");
    // The whole callout, by its box.
    drag_doc(&mut rig, (130.0, 88.0), (150.0, 98.0));
    assert_eq!(
        callout(&mut rig),
        (rect.translate(d), vec![first + d, second + d])
    );
}

/// A slider for a size in pixels ends where it did up to Full HD and goes on
/// in proportion on a larger image, up to what the commands accept; one for
/// a factor stays. A value past the end, as a smaller image leaves it, is
/// only shown.
#[test]
fn the_size_sliders_go_further_on_a_large_image() {
    let mut rig = Rig::new("large-sliders", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    for (size, ends) in [
        ((960, 540), [40.0, 8.0, 160.0, 20.0, 200.0, 60.0]),
        ((100, 7680), [160.0, 8.0, 640.0, 80.0, 400.0, 240.0]),
        ((40_000, 100), [400.0, 8.0, 1000.0, 400.0, 400.0, 1000.0]),
    ] {
        let image = json!({ "width": size.0, "height": size.1 });
        let app = rig.harness.state_mut();
        app.run(&ctx, "file.newImage", &image).unwrap();
        let sliders = [
            (Tool::Arrow, "Width"),
            (Tool::Magnify, "Zoom"),
            (Tool::Text, "Font Size"),
            (Tool::Text, "Outline Width"),
            (Tool::Eraser, "Size"),
            (Tool::Blur, "Intensity"),
        ];
        for ((tool, label), end) in sliders.into_iter().zip(ends) {
            rig.harness.state_mut().editor_mut().set_tool(tool);
            rig.frames("tool");
            slider_to_the_end(&mut rig, label);
            let s = rig.harness.state_mut().settings_mut().style_for(tool);
            let v = match label {
                "Zoom" => s.zoom,
                "Font Size" => s.font_size,
                "Intensity" => s.intensity,
                _ => s.width,
            };
            assert_eq!(v, end, "{size:?} {tool:?} {label}");
        }
    }
    // An object takes no more than a command would give it either (the
    // tool's own style is kept in that range anyway).
    let arrow =
        json!({ "kind": { "Arrow": { "a": { "x": 20, "y": 40 }, "b": { "x": 900, "y": 40 } } } });
    let app = rig.harness.state_mut();
    app.run(&ctx, "object.add", &arrow).unwrap();
    rig.frames("an arrow selected");
    slider_to_the_end(&mut rig, "Width");
    let ed = rig.harness.state_mut().editor_mut();
    assert_eq!(ed.selected_object().unwrap().style.width, 400.0);
    // Back on a small image: shown, not changed.
    let image = json!({ "width": 800, "height": 600 });
    let app = rig.harness.state_mut();
    app.run(&ctx, "file.newImage", &image).unwrap();
    app.editor_mut().set_tool(Tool::Arrow);
    rig.frames("a small image");
    let style = rig
        .harness
        .state_mut()
        .settings_mut()
        .style_for(Tool::Arrow);
    assert_eq!(style.width, 400.0);
}

/// Press the slider `label` at its right end.
fn slider_to_the_end(rig: &mut Rig, label: &str) {
    let at = rig
        .harness
        .query_all_by_role_and_label(egui::accesskit::Role::Slider, label)
        .find_map(|n| n.accesskit_node().bounding_box())
        .map(|b| egui::pos2(b.x1 as f32 - 2.0, ((b.y0 + b.y1) / 2.0) as f32))
        .unwrap_or_else(|| panic!("no slider {label}"));
    for pressed in [true, false] {
        rig.harness.hover_at(at);
        rig.harness.step();
        rig.harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        rig.harness.step();
    }
    rig.frames(label);
}

/// The same for the Effects panel's sizes, a shadow's blur up to the most
/// that is drawn, and the highlighter.
#[test]
fn the_effect_and_highlighter_sliders_go_further_on_a_large_image() {
    use peekture_doc::{Color, Effect};
    let mut rig = Rig::new("large-effects", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    for (side, [frame, blur, highlight]) in [
        (960, [60.0, 60.0, 80.0]),
        (3840, [120.0, 120.0, 160.0]),
        (7680, [240.0, 200.0, 320.0]),
        (19_200, [400.0, 200.0, 400.0]),
    ] {
        set_freehand(&mut rig, true);
        let image = json!({ "width": 100, "height": side });
        let app = rig.harness.state_mut();
        app.run(&ctx, "file.newImage", &image).unwrap();
        app.editor_mut().set_tool(Tool::Highlight);
        app.run(&ctx, "view.properties", &json!({})).unwrap();
        rig.frames("highlighter");
        slider_to_the_end(&mut rig, "Width");
        let style = rig
            .harness
            .state_mut()
            .settings_mut()
            .style_for(Tool::Highlight);
        assert_eq!(style.width, highlight, "{side}");

        let color = Color::rgba(0, 0, 0, 90);
        let app = rig.harness.state_mut();
        app.editor_mut().edit("Effects", |d| {
            d.effects = vec![
                Effect::Border { width: 1.0, color },
                Effect::Shadow {
                    offset: 1.0,
                    blur: 1.0,
                    color,
                },
                Effect::TornEdge {
                    size: 4.0,
                    top: true,
                    right: false,
                    bottom: false,
                    left: false,
                },
            ];
        });
        app.run(&ctx, "view.effects", &json!({})).unwrap();
        rig.frames("effects");
        for (row, sliders) in [
            ("Border", &["Width"][..]),
            ("Shadow", &["Offset", "Blur"][..]),
            ("Edges", &["Size"][..]),
        ] {
            click_lowest(&mut rig, row);
            rig.frames(row);
            for label in sliders {
                slider_to_the_end(&mut rig, label);
            }
            click_lowest(&mut rig, row);
        }
        let effects = &rig.harness.state_mut().editor_mut().doc().unwrap().effects;
        assert_eq!(
            effects[..],
            [
                Effect::Border {
                    width: frame,
                    color
                },
                Effect::Shadow {
                    offset: frame,
                    blur,
                    color
                },
                Effect::TornEdge {
                    size: frame,
                    top: true,
                    right: false,
                    bottom: false,
                    left: false,
                },
            ],
            "{side}"
        );
    }
}

/// An object a crop cut off is selected by a click on what shows of it, and
/// not by one beside the image where the rest would be; that deselects. A
/// click, or a drag that ends where it began, changes nothing. A drag grows
/// the image to hold all of it.
#[test]
fn a_cut_object_is_clicked_and_dragged_like_any_other() {
    use peekture_doc::{Color, ObjectKind, Rect, Style};
    let mut rig = Rig::new("cut-object", false, 1.0);
    let ed = rig.harness.state_mut().editor_mut();
    let mut id = 0;
    ed.edit("Add Shape", |d| {
        d.objects.clear();
        let rect = Rect::from_xywh(120.0, 60.0, 150.0, 40.0);
        let style = Style {
            fill: Color::BLUE,
            shadow: false,
            ..Style::default()
        };
        id = d.add(ObjectKind::Shape { rect }, style);
    });
    let area = json!({ "x": 0, "y": 0, "width": 200, "height": 150 });
    ed.run("image.crop", &area).unwrap();
    ed.tool = Tool::Move;
    rig.frames("cropped");
    let state = |rig: &mut Rig| {
        let ed = rig.harness.state_mut().editor_mut();
        let size = ed.doc().map(|d| (d.width(), d.height())).unwrap();
        let history = &ed.tab().unwrap().history;
        (size, history.undo_label().map(str::to_owned), ed.selected)
    };
    let cropped = |selected| ((200, 150), Some("Crop".to_owned()), selected);
    let click = |rig: &mut Rig, x, y| {
        let at = screen_at(rig, x, y);
        click_at(rig, at);
        rig.frames("clicked");
    };
    click(&mut rig, 160.0, 80.0);
    assert_eq!(state(&mut rig), cropped(Some(id)), "on it");
    click(&mut rig, 240.0, 80.0);
    assert_eq!(state(&mut rig), cropped(None), "beside the image");
    // Away and back.
    let (a, b) = (
        screen_at(&mut rig, 160.0, 80.0),
        screen_at(&mut rig, 130.0, 110.0),
    );
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    rig.harness.event(button(a, true));
    rig.harness.step();
    for at in [b, a] {
        rig.harness.hover_at(at);
        rig.harness.step();
    }
    rig.harness.event(button(a, false));
    rig.frames("let go");
    assert_eq!(state(&mut rig), cropped(Some(id)), "there and back");
    drag_doc(&mut rig, (160.0, 80.0), (150.0, 80.0));
    let (size, step, _) = state(&mut rig);
    assert_eq!((size, step.as_deref()), ((260, 150), Some("Move")));
}

/// The number of undo steps of the open capture.
fn undo_steps(rig: &mut Rig) -> usize {
    let ed = rig.harness.state_mut().editor_mut();
    let mut history = ed.tab().unwrap().history.clone();
    let mut doc = ed.doc().unwrap().clone();
    let mut n = 0;
    while history.undo(&mut doc).unwrap().is_some() {
        n += 1;
    }
    n
}

/// It stayed in the document, not to be seen. So did a drawing that a command
/// ended before it had a size.
#[test]
fn a_box_resized_to_nothing_stays_as_it_was() {
    let mut rig = Rig::new("to-nothing", false, 1.0);
    let ed = rig.harness.state_mut().editor_mut();
    ed.set_tool(Tool::Blur);
    rig.frames("blur");
    drag_doc(&mut rig, (100.0, 100.0), (200.0, 160.0));
    select_last(&mut rig);
    let (boxes, steps) = (object_boxes(&mut rig), undo_steps(&mut rig));
    drag_doc(&mut rig, (200.0, 130.0), (100.0, 130.0));
    assert_eq!(object_boxes(&mut rig), boxes);
    assert_eq!(undo_steps(&mut rig), steps);

    let from = screen_at(&mut rig, 250.0, 220.0);
    let button = |pressed| egui::Event::PointerButton {
        pos: from,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let settings = rig.harness.state_mut().settings_mut();
    let mut beside = settings.style_for(Tool::Magnify);
    beside.lens_apart = true;
    settings.tool_styles.insert(Tool::Magnify, beside);
    for tool in [Tool::Blur, Tool::Magnify] {
        let ed = rig.harness.state_mut().editor_mut();
        ed.clear_selection();
        ed.set_tool(tool);
        rig.harness.hover_at(from);
        rig.frames("a tool");
        rig.harness.event(button(true));
        rig.harness.step();
        rig.harness.hover_at(from + egui::vec2(40.0, 1.0));
        rig.harness.step();
        let ed = rig.harness.state_mut().editor_mut();
        assert_eq!(ed.doc().unwrap().objects.len(), 2, "{tool:?} being drawn");
        ed.finish_interactions();
        assert_eq!(object_boxes(&mut rig), boxes, "{tool:?}");
        assert_eq!(undo_steps(&mut rig), steps, "{tool:?}");
        rig.harness.event(button(false));
        rig.frames("released");
    }
}

/// A box lines up with the lens of a magnifier, not only with its source.
#[test]
fn a_box_lines_up_with_a_lens() {
    use peekture_doc::{ObjectKind, Rect};
    let mut rig = Rig::new("lens-edges", false, 1.0);
    let ed = rig.harness.state_mut().editor_mut();
    ed.set_tool(Tool::Blur);
    let mut style = Tool::Magnify.default_style();
    (style.lens_apart, style.zoom) = (true, 2.0);
    let lens = ObjectKind::Magnify {
        rect: Rect::from_xywh(200.0, 150.0, 80.0, 60.0),
        source: Some(Rect::from_xywh(20.0, 20.0, 40.0, 30.0)),
    };
    ed.edit("Lens", |d| {
        d.add(lens, style);
    });
    ed.clear_selection();
    rig.frames("a lens");
    drag_doc(&mut rig, (300.0, 230.0), (282.0, 260.0));
    assert_eq!(object_boxes(&mut rig)[1][0], 280.0);
}

/// An object just drawn, or a stamp or step just placed, is not selected, so
/// Delete leaves it alone and the colour picked next is for the next object:
/// it changed the one just drawn. What was selected before is not any more.
#[test]
fn a_colour_picked_after_drawing_is_for_the_next_object() {
    use peekture_doc::Color;
    let mut rig = Rig::new("drawn", false, 1.0);
    let selected = |rig: &mut Rig| rig.harness.state_mut().editor_mut().selection();
    for (n, tool) in [
        Tool::Line,
        Tool::Shape,
        Tool::Pen,
        Tool::Highlight,
        Tool::Blur,
        Tool::Spotlight,
        Tool::Magnify,
        Tool::Stamp,
        Tool::Step,
        Tool::Arrow,
    ]
    .into_iter()
    .enumerate()
    {
        let ed = rig.harness.state_mut().editor_mut();
        ed.edit("Clear", |d| d.objects.clear());
        let rect = peekture_doc::Rect::from_xywh(10.0, 10.0, 30.0, 30.0);
        let kind = peekture_doc::ObjectKind::Shape { rect };
        let mut other = 0;
        ed.edit("Add", |d| other = d.add(kind, Default::default()));
        ed.select_only(other);
        ed.tool = tool;
        rig.frames("tool");
        let before = undo_steps(&mut rig);
        if matches!(tool, Tool::Stamp | Tool::Step) {
            let at = screen_at(&mut rig, 150.0, 150.0);
            click_at(&mut rig, at);
            rig.frames("placed");
        } else {
            drag_doc(&mut rig, (100.0, 100.0), (200.0, 160.0));
        }
        assert_eq!(object_boxes(&mut rig).len(), 2, "{tool:?} {n}");
        assert!(selected(&mut rig).is_empty(), "{tool:?}");
        assert_eq!(undo_steps(&mut rig), before + 1, "{tool:?}");
        rig.harness.key_press(egui::Key::Delete);
        rig.frames("Delete");
        assert_eq!(object_boxes(&mut rig).len(), 2, "{tool:?}: deleted");
        assert_eq!(rig.harness.state_mut().editor_mut().tool, tool);
    }
    // The arrow is there; a blue one next.
    click_lowest(&mut rig, "Color");
    click_lowest(&mut rig, &Color::BLUE.to_hex());
    rig.escape();
    rig.frames("picked");
    let before = undo_steps(&mut rig);
    drag_doc(&mut rig, (100.0, 200.0), (200.0, 260.0));
    let colors: Vec<bool> = {
        let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
        let blue = |o: &peekture_doc::Object| o.style.stroke.with_alpha(255) == Color::BLUE;
        doc.objects.iter().skip(1).map(blue).collect()
    };
    assert_eq!(colors, [false, true]);
    assert_eq!(undo_steps(&mut rig), before + 1);
    rig.harness.state_mut().editor_mut().undo();
    assert_eq!(object_boxes(&mut rig).len(), 2);
}

fn step_badges(rig: &mut Rig) -> Vec<peekture_doc::Badge> {
    let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
    doc.objects.iter().filter_map(|o| o.badge()).collect()
}

/// A raindrop, 20 px in radius with its point 32 px to the left of 100, 100,
/// without an outline and selected.
fn placed_raindrop(name: &str) -> Rig {
    let mut rig = Rig::new(name, false, 1.0);
    let app = rig.harness.state_mut();
    app.editor_mut().set_tool(Tool::Step);
    let drop = peekture_doc::Style {
        step_shape: peekture_doc::ShapeKind::Drop,
        stroke: peekture_doc::Color::TRANSPARENT,
        font_size: 20.0 / 0.9,
        ..Tool::Step.default_style()
    };
    app.settings_mut().tool_styles.insert(Tool::Step, drop);
    rig.frames("tool");
    click_doc(&mut rig, 100.0, 100.0);
    select_last(&mut rig);
    rig
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.6
}

/// The boxes on its sides stretch a step, and its side dragged past the other
/// turns it round, each in one undo step. The next step looks the same.
#[test]
fn a_step_is_resized_and_turned_round_by_its_sides() {
    let mut rig = placed_raindrop("step-sides");
    let steps = undo_steps(&mut rig);
    drag_doc(&mut rig, (94.0, 120.0), (94.0, 160.0));
    let b = step_badges(&mut rig)[0];
    assert!(near(b.half.x, 20.0) && near(b.half.y, 40.0), "{b:?}");
    assert_eq!(undo_steps(&mut rig), steps + 1);

    drag_doc(&mut rig, (68.0, 120.0), (172.0, 120.0));
    let b = step_badges(&mut rig)[0];
    assert!(!b.left && b.angle == 0.0, "{b:?}");
    let [left, top, right, bottom] = object_boxes(&mut rig)[0];
    assert!(near(left, 120.0) && near(right, 172.0), "{left} {right}");
    assert!(near(top, 80.0) && near(bottom, 160.0), "{top} {bottom}");
    assert_eq!(undo_steps(&mut rig), steps + 2);

    // Shift on a corner keeps the proportions.
    let shift = egui::Modifiers::SHIFT;
    drag_doc_holding(&mut rig, shift, (172.0, 160.0), (224.0, 170.0));
    let [_, _, right, bottom] = object_boxes(&mut rig)[0];
    assert!(
        near(right, 224.0) && near(bottom, 240.0),
        "{right} {bottom}"
    );

    click_doc(&mut rig, 60.0, 60.0);
    let all = step_badges(&mut rig);
    assert_eq!(all.len(), 2);
    assert!(all[0].half.distance(all[1].half) < 0.01 && !all[1].left);
}

/// Whichever was resized last: its size with the stretch of another made a
/// third shape. A new image starts with a round one that covers as much.
#[test]
fn the_next_step_looks_like_the_last_one() {
    let mut rig = placed_raindrop("step-next");
    click_doc(&mut rig, 100.0, 180.0);
    click_doc(&mut rig, 100.0, 100.0);
    drag_doc(&mut rig, (94.0, 120.0), (94.0, 140.0));
    assert!(near(step_badges(&mut rig)[0].half.y, 30.0));
    click_doc(&mut rig, 200.0, 180.0);
    let next = step_badges(&mut rig)[2];
    assert!(
        near(next.half.x, 20.0) && near(next.half.y, 20.0),
        "{next:?}"
    );
    let tool = rig.harness.state_mut().settings_mut().style_for(Tool::Step);
    let even = (20.0f32 * 30.0).sqrt() / 0.9;
    assert!((tool.font_size - even).abs() < 0.5, "{}", tool.font_size);
}

/// It was put on whole pixels, which made a circle an ellipse.
#[test]
fn shift_keeps_a_circle_between_pixels_round() {
    let mut rig = placed_raindrop("step-round");
    let ed = rig.harness.state_mut().editor_mut();
    let o = &mut ed.tab_mut().unwrap().doc.objects[0];
    o.style.step_shape = peekture_doc::ShapeKind::Ellipse;
    o.translate(peekture_doc::Pt::new(0.3, 0.7));
    rig.frames("moved");
    let shift = egui::Modifiers::SHIFT;
    drag_doc_holding(&mut rig, shift, (120.3, 120.7), (131.0, 127.0));
    let b = step_badges(&mut rig)[0];
    assert!(
        b.half.x > 22.0 && (b.half.x - b.half.y).abs() < 0.01,
        "{b:?}"
    );
}

/// Dragged smaller than it may be, over several frames.
#[test]
fn a_step_at_its_smallest_stays_at_the_corner_across() {
    let mut rig = placed_raindrop("step-smallest");
    drag_doc(&mut rig, (120.0, 120.0), (70.0, 81.0));
    let [left, top, right, bottom] = object_boxes(&mut rig)[0];
    assert!(near(left, 68.0) && near(top, 80.0), "{left} {top}");
    assert!(near(right, 78.4) && near(bottom, 88.0), "{right} {bottom}");
}

/// The green point turns a step about the middle of its box, with Shift in
/// steps of 45°.
#[test]
fn the_point_above_a_step_turns_it() {
    let mut rig = placed_raindrop("step-turn");
    let scale = (screen_at(&mut rig, 100.0, 0.0) - screen_at(&mut rig, 0.0, 0.0)).x / 100.0;
    let steps = undo_steps(&mut rig);
    let above = 80.0 - 24.0 / scale;
    drag_doc(&mut rig, (94.0, above), (134.0, 100.0));
    let b = step_badges(&mut rig)[0];
    assert!((b.angle.to_degrees() - 90.0).abs() < 0.01, "{b:?}");
    let [left, top, right, bottom] = object_boxes(&mut rig)[0];
    assert!(near(left, 74.0) && near(right, 114.0), "{left} {right}");
    assert!(near(top, 74.0) && near(bottom, 126.0), "{top} {bottom}");
    assert_eq!(undo_steps(&mut rig), steps + 1);

    let shift = egui::Modifiers::SHIFT;
    let right = 114.0 + 24.0 / scale;
    drag_doc_holding(&mut rig, shift, (right, 100.0), (97.0, 150.0));
    let b = step_badges(&mut rig)[0];
    assert!((b.angle.to_degrees() - 180.0).abs() < 0.01, "{b:?}");
}

/// Its handles are close together at a low zoom, and lay over its middle.
#[test]
fn a_small_step_can_be_moved() {
    let mut rig = placed_raindrop("step-small");
    let ed = rig.harness.state_mut().editor_mut();
    let tab = ed.tab_mut().unwrap();
    tab.view.zoom = 0.3;
    tab.view.fit_pending = false;
    rig.frames("zoomed");
    let half = step_badges(&mut rig)[0].half;
    drag_doc(&mut rig, (95.0, 101.0), (155.0, 101.0));
    let b = step_badges(&mut rig)[0];
    assert_eq!(b.half, half);
    assert!((b.center.x - 160.0).abs() < 4.0, "{b:?}");
}

/// Picking a colour made a step that was resized small again.
#[test]
fn a_quick_style_leaves_the_size_of_a_step() {
    let mut rig = placed_raindrop("step-quick");
    drag_doc(&mut rig, (94.0, 120.0), (94.0, 160.0));
    let size = |rig: &mut Rig| {
        let app = rig.harness.state_mut();
        let tool = app.settings_mut().style_for(Tool::Step);
        let o = &app.editor_mut().doc().unwrap().objects[0];
        (o.style.fill, o.style.font_size, tool.font_size)
    };
    let (red, was, next) = size(&mut rig);
    assert!(was > 40.0 && next > 28.0, "{was} {next}");
    let tile = rig.harness.query_all_by_label("Quick Style").nth(1);
    match tile {
        Some(t) => t.click(),
        None => panic!("no Quick Styles"),
    }
    rig.frames("picked");
    let (fill, now, then) = size(&mut rig);
    assert_ne!(fill, red);
    assert_eq!((now, then), (was, next));
}

/// The pointer moved, let go and moved on within one frame: a fast stroke
/// ended short, or ran on to where the pointer went afterwards.
#[test]
fn a_drag_goes_to_where_it_is_let_go() {
    let mut rig = Rig::new("let-go", false, 1.0);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Shape);
    rig.frames("tool");
    let (a, b) = (
        screen_at(&mut rig, 50.0, 50.0),
        screen_at(&mut rig, 150.0, 120.0),
    );
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    rig.harness.hover_at(a);
    rig.harness.step();
    rig.harness.event(button(a, true));
    rig.harness.step();
    rig.harness.hover_at(a + (b - a) * 0.5);
    rig.harness.step();
    // In one frame: the harness gives each event it is sent its own.
    let events = &mut rig.harness.input_mut().events;
    events.push(egui::Event::PointerMoved(b));
    events.push(button(b, false));
    events.push(egui::Event::PointerMoved(b + egui::vec2(40.0, 30.0)));
    rig.frames("let go");
    assert_eq!(object_boxes(&mut rig), [[50.0, 50.0, 150.0, 120.0]]);
}

/// Every tool that places something: drawn, typed in, moved, resized, and all
/// of it undone and redone.
#[test]
fn every_tool_draws_what_can_be_moved_and_resized() {
    use peekture_doc::{Handle, HandleId, ObjectKind, Pt};
    // Where the object can be taken hold of once drawn from (50, 50) to
    // (150, 120), and the name of its undo step.
    let tools = [
        (Tool::Arrow, (100.0, 85.0), "Add Arrow"),
        (Tool::Line, (100.0, 85.0), "Add Line"),
        (Tool::Shape, (50.0, 85.0), "Add Shape"),
        (Tool::Text, (70.0, 60.0), "Add Text"),
        (Tool::Callout, (130.0, 105.0), "Add Callout"),
        (Tool::Stamp, (85.0, 85.0), "Add Stamp"),
        (Tool::Step, (50.0, 50.0), "Add Step"),
        (Tool::Pen, (100.0, 85.0), "Draw Pen"),
        (Tool::Highlight, (100.0, 85.0), "Add Highlight"),
        (Tool::Blur, (100.0, 85.0), "Add Blur"),
        (Tool::Magnify, (100.0, 85.0), "Add Magnify"),
        (Tool::Spotlight, (50.0, 85.0), "Add Spotlight"),
    ];
    let mut rig = Rig::new("every-tool", false, 1.0);
    for (tool, hold, label) in tools {
        let ed = rig.harness.state_mut().editor_mut();
        ed.open(
            peekture_doc::Document::new(image::RgbaImage::new(400, 300)),
            None,
        );
        ed.set_tool(tool);
        rig.frames("tool");
        if tool == Tool::Step {
            click_doc(&mut rig, 50.0, 50.0);
        } else {
            drag_doc(&mut rig, (50.0, 50.0), (150.0, 120.0));
        }
        let last_step = |rig: &mut Rig| {
            let tab = rig.harness.state_mut().editor_mut().tab().unwrap();
            tab.history.undo_label().map(str::to_owned)
        };
        assert_eq!(last_step(&mut rig).as_deref(), Some(label));
        let typed = matches!(tool, Tool::Text | Tool::Callout);
        if typed {
            rig.harness.event(egui::Event::Text("Hi".into()));
            rig.frames("typed");
            rig.escape();
            rig.frames("typing ended");
        }
        let doc = shown(&mut rig);
        let [o] = &doc.objects[..] else {
            panic!("{tool:?}: {:?}", doc.objects);
        };
        assert_eq!(o.text(), typed.then_some("Hi"), "{tool:?}");
        assert_eq!(peekture_ui::editor::tool_for_kind(&o.kind), Some(tool));
        let (id, drawn) = (o.id, o.bounds());

        let ed = rig.harness.state_mut().editor_mut();
        ed.set_tool(Tool::Move);
        ed.clear_selection();
        rig.frames("move");
        drag_doc(&mut rig, hold, (hold.0 + 30.0, hold.1 + 20.0));
        assert_eq!(last_step(&mut rig).as_deref(), Some("Move"), "{tool:?}");
        let moved = shown(&mut rig).get(id).unwrap().bounds();
        let by = Pt::new(30.0, 20.0);
        let near_to = |a: Pt, b: Pt| near(a.x, b.x) && near(a.y, b.y);
        assert!(
            near_to(moved.min, drawn.min + by) && near_to(moved.max, drawn.max + by),
            "{tool:?}: {drawn:?} to {moved:?}"
        );

        // By its last corner or its end.
        rig.harness.state_mut().editor_mut().select_only(id);
        rig.frames("selected");
        let doc = shown(&mut rig);
        let o = doc.get(id).unwrap();
        let handle = o
            .handles()
            .into_iter()
            .find(|(h, _)| matches!(h, HandleId::Rect(Handle::BottomRight) | HandleId::End));
        let (_, at) = handle.unwrap();
        drag_doc(&mut rig, (at.x, at.y), (at.x + 40.0, at.y + 40.0));
        assert_eq!(last_step(&mut rig).as_deref(), Some("Resize"), "{tool:?}");
        let doc = shown(&mut rig);
        let o = doc.get(id).unwrap();
        if let ObjectKind::Arrow { a, b } | ObjectKind::Line { a, b } = o.kind {
            assert_eq!((a, b), (Pt::new(80.0, 70.0), Pt::new(220.0, 180.0)));
        } else {
            let larger = o.bounds();
            assert!(near_to(larger.min, moved.min), "{tool:?}: {larger:?}");
            let grown = larger.max - moved.max;
            assert!(near_to(grown, Pt::new(40.0, 40.0)), "{tool:?}: {grown:?}");
        }

        let end = shown(&mut rig).objects;
        let steps = undo_steps(&mut rig);
        let ed = rig.harness.state_mut().editor_mut();
        (0..steps).for_each(|_| ed.undo());
        assert!(ed.doc().unwrap().objects.is_empty(), "{tool:?}: undone");
        (0..steps).for_each(|_| ed.redo());
        assert_eq!(ed.doc().unwrap().objects, end, "{tool:?}: redone");
    }
}

/// The press and the first move in one frame: the tool drew a shape as well.
#[test]
fn a_drag_of_the_corner_diamond_draws_nothing() {
    let mut rig = Rig::new("diamond-drag", false, 1.0);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Shape);
    rig.frames("tool");
    let (a, b, ..) = span(&rig, "Corner radius").unwrap();
    let y = screen_at(&mut rig, 400.0, 0.0).y;
    let at = egui::pos2(((a + b) / 2.0) as f32, y + 2.0);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let left = |x: f32| at + egui::vec2(-x, x);
    rig.harness.hover_at(at);
    rig.harness.step();
    rig.harness
        .input_mut()
        .events
        .extend([button(at, true), egui::Event::PointerMoved(left(3.0))]);
    rig.harness.step();
    rig.harness.hover_at(left(60.0));
    rig.harness.event(button(left(60.0), false));
    rig.frames("let go");
    assert!(object_boxes(&mut rig).is_empty(), "drawn");
    assert!(shown(&mut rig).corner_radius > 10.0);
}

/// The blue dot of a callout adds a pointer at once: dragged back to the dot
/// it was gone, and a further move of the same drag did not bring it back.
#[test]
fn a_pointer_dragged_back_is_still_added() {
    use peekture_doc::{ObjectKind, Pt, Rect, Style};
    let mut rig = Rig::new("pointer-back", false, 1.0);
    let ed = rig.harness.state_mut().editor_mut();
    let kind = ObjectKind::Callout {
        rect: Rect::from_xywh(100.0, 100.0, 100.0, 60.0),
        tail: Pt::new(120.0, 220.0),
        text: String::new(),
        extra_tails: Vec::new(),
    };
    let mut id = 0;
    ed.edit("Callout", |d| id = d.add(kind, Style::default()));
    ed.set_tool(Tool::Move);
    ed.select_only(id);
    rig.frames("selected");
    let steps = undo_steps(&mut rig);
    let scale = screen_at(&mut rig, 1.0, 0.0).x - screen_at(&mut rig, 0.0, 0.0).x;
    let dot = (120.0 - 20.0 / scale, 220.0);
    drag_through(&mut rig, &[dot, (dot.0 - 40.0, 240.0), dot]);
    let doc = shown(&mut rig);
    let ObjectKind::Callout { extra_tails, .. } = &doc.get(id).unwrap().kind else {
        panic!("{:?}", doc.objects);
    };
    assert_eq!(extra_tails.len(), 1);
    assert_eq!(undo_steps(&mut rig), steps + 1);
}

/// Pressed beside its middle, a handle jumped to the pointer: a click on one
/// of the crop box moved its side, and an arrow's end pulled back to where it
/// was pressed was an undo step.
#[test]
fn a_handle_keeps_its_distance_from_the_pointer() {
    use peekture_doc::{ObjectKind, Pt, Rect, Style};
    let mut rig = Rig::new("grab", false, 1.0);
    let ed = rig.harness.state_mut().editor_mut();
    let mut ids = Vec::new();
    ed.edit("Two", |d| {
        let (a, b) = (Pt::new(50.0, 50.0), Pt::new(150.0, 90.0));
        ids.push(d.add(ObjectKind::Arrow { a, b }, Style::default()));
        let rect = Rect::from_xywh(200.0, 100.0, 100.0, 60.0);
        ids.push(d.add(ObjectKind::Shape { rect }, Style::default()));
    });
    ed.set_tool(Tool::Move);
    let steps = undo_steps(&mut rig);
    let kinds = |rig: &mut Rig| -> Vec<ObjectKind> {
        let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
        doc.objects.iter().map(|o| o.kind.clone()).collect()
    };
    let was = kinds(&mut rig);
    for (i, x, y) in [(0, 153.0, 92.0), (1, 303.0, 162.0)] {
        rig.harness.state_mut().editor_mut().select_only(ids[i]);
        rig.frames("selected");
        drag_through(&mut rig, &[(x, y), (x + 40.0, y + 20.0), (x, y)]);
        assert_eq!(kinds(&mut rig), was, "there and back");
        assert_eq!(undo_steps(&mut rig), steps);
    }
    drag_doc(&mut rig, (303.0, 162.0), (323.0, 182.0));
    let rect = Rect::from_xywh(200.0, 100.0, 120.0, 80.0);
    assert_eq!(kinds(&mut rig)[1], ObjectKind::Shape { rect });

    let ed = rig.harness.state_mut().editor_mut();
    ed.set_tool(Tool::Crop);
    let crop = Rect::from_xywh(100.0, 80.0, 200.0, 140.0);
    ed.crop = Some(crop);
    rig.frames("crop");
    click_doc(&mut rig, 303.0, 223.0);
    assert_eq!(rig.harness.state_mut().editor_mut().crop, Some(crop));
    drag_doc(&mut rig, (303.0, 223.0), (313.0, 233.0));
    let larger = Rect::from_xywh(100.0, 80.0, 210.0, 150.0);
    assert_eq!(rig.harness.state_mut().editor_mut().crop, Some(larger));
}

/// It panned instead, and what was drawn so far had no undo step.
#[test]
fn a_drag_goes_on_while_the_middle_button_is_down() {
    let mut rig = Rig::new("middle", false, 1.0);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Shape);
    zoom_to(&mut rig, 4.0);
    let view = |rig: &mut Rig| {
        let v = rig
            .harness
            .state_mut()
            .editor_mut()
            .tab()
            .unwrap()
            .view
            .visible;
        v.unwrap()
    };
    let shown = view(&mut rig);
    let steps = undo_steps(&mut rig);
    let at = |x: f32, y: f32| (shown.min.x + x, shown.min.y + y);
    let [a, b, c] =
        [at(40.0, 40.0), at(80.0, 60.0), at(100.0, 90.0)].map(|(x, y)| screen_at(&mut rig, x, y));
    let button = |pos, button, pressed| egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let (left, middle) = (egui::PointerButton::Primary, egui::PointerButton::Middle);
    rig.harness.hover_at(a);
    rig.harness.event(button(a, left, true));
    rig.harness.hover_at(b);
    rig.harness.event(button(b, middle, true));
    rig.harness.hover_at(c);
    rig.harness.event(button(c, middle, false));
    rig.harness.event(button(c, left, false));
    rig.frames("drawn");
    assert_eq!(object_boxes(&mut rig).len(), 1);
    assert_eq!(undo_steps(&mut rig), steps + 1);
    assert_eq!(view(&mut rig), shown, "panned");

    // The view goes along to where the button is let go.
    rig.harness.hover_at(c);
    rig.harness.event(button(c, middle, true));
    rig.frames("held");
    let to = c - egui::vec2(40.0, 20.0);
    rig.harness
        .input_mut()
        .events
        .extend([egui::Event::PointerMoved(to), button(to, middle, false)]);
    rig.frames("panned");
    let moved = view(&mut rig).min - shown.min;
    let want = (40.0 / 4.0, 20.0 / 4.0);
    assert!(near(moved.x, want.0) && near(moved.y, want.1), "{moved:?}");
}

/// In one frame, as on a large image: the first shape had no undo step, and
/// the second began where the pointer was at the end of the frame.
#[test]
fn a_drag_that_starts_as_the_last_one_ends_loses_nothing() {
    let mut rig = Rig::new("drag-drag", false, 1.0);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Shape);
    rig.frames("tool");
    let steps = undo_steps(&mut rig);
    let [a, b, c, d] = [(50.0, 50.0), (150.0, 120.0), (200.0, 150.0), (300.0, 250.0)]
        .map(|(x, y)| screen_at(&mut rig, x, y));
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let moved = egui::Event::PointerMoved;
    rig.harness.hover_at(a);
    rig.harness.step();
    rig.harness.event(button(a, true));
    rig.harness.step();
    rig.harness.input_mut().events.extend([
        moved(b),
        button(b, false),
        moved(c),
        button(c, true),
        moved(c + (d - c) * 0.5),
    ]);
    rig.frames("both");
    rig.harness
        .input_mut()
        .events
        .extend([moved(d), button(d, false)]);
    rig.frames("let go");
    let both = [[50.0, 50.0, 150.0, 120.0], [200.0, 150.0, 300.0, 250.0]];
    assert_eq!(object_boxes(&mut rig), both);
    assert_eq!(undo_steps(&mut rig), steps + 2);

    // A whole drag within a frame.
    rig.harness.state_mut().editor_mut().undo();
    rig.harness.input_mut().events.extend([
        moved(c),
        button(c, true),
        moved(d),
        button(d, false),
        moved(a),
    ]);
    rig.frames("at once");
    assert_eq!(object_boxes(&mut rig), both);
}

/// A press inside a magnifier takes hold of it: no other one is drawn in it.
/// Its outline comes before its shape.
#[test]
fn a_magnifier_is_selected_by_a_click_inside_it() {
    let mut rig = Rig::new("lens-in-lens", false, 1.0);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Magnify);
    rig.frames("tool");
    drag_doc(&mut rig, (50.0, 50.0), (250.0, 250.0));
    let selected = |rig: &mut Rig| rig.harness.state_mut().editor_mut().selection().len();
    assert_eq!(selected(&mut rig), 0);
    let at = screen_at(&mut rig, 120.0, 120.0);
    click_at(&mut rig, at);
    rig.frames("clicked");
    assert_eq!(selected(&mut rig), 1);
    drag_doc(&mut rig, (120.0, 120.0), (130.0, 130.0));
    let boxes = object_boxes(&mut rig);
    assert_eq!(boxes.len(), 1);
    assert_eq!(boxes[0][..2], [60.0, 60.0]);

    let left = |rig: &Rig, tile| panel_tile(rig, tile).left();
    assert!(left(&rig, "Outline") < left(&rig, "Shape"));
}

/// With the type Beside, what is drawn round is enlarged at its bottom
/// right. A drag in the lens moves only that, one in the shape around the
/// source both; the source is resized and the lens is not, it follows.
#[test]
fn a_magnifier_beside_its_source_is_drawn_and_moved() {
    use peekture_doc::{Pt, Rect};
    let mut rig = Rig::new("lens-beside", false, 1.0);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Magnify);
    rig.frames("tool");
    let pick = |rig: &mut Rig, name: &str| {
        let at = panel_tile(rig, "Type").center();
        click_at(rig, at);
        rig.frames("types");
        rig.harness.get_by_label(name).click();
        rig.frames("picked");
    };
    pick(&mut rig, "Beside");
    drag_doc(&mut rig, (40.0, 40.0), (80.0, 80.0));
    let shapes = |rig: &mut Rig| {
        let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
        assert_eq!(doc.objects.len(), 1);
        let o = &doc.objects[0];
        (o.lens_apart().unwrap(), o.lens_source().unwrap())
    };
    let (lens, part) = shapes(&mut rig);
    assert_eq!(part, Rect::from_xywh(40.0, 40.0, 40.0, 40.0));
    assert_eq!((lens.width(), lens.height()), (80.0, 80.0));
    let d = lens.center() - part.center();
    assert!(d.x > 0.0 && d.x == d.y, "{d:?}");

    // In the lens: it alone, not selected yet, by its middle once it is.
    for grab in [Pt::new(20.0, 0.0), Pt::ZERO] {
        let (was, _) = shapes(&mut rig);
        let from = was.center() + grab;
        drag_doc(&mut rig, (from.x, from.y), (from.x + 10.0, from.y));
        let by = Pt::new(10.0, 0.0);
        assert_eq!(shapes(&mut rig), (was.translate(by), part));
    }
    // With Ctrl too, in a straight line; let go in place it is deselected.
    let (was, _) = shapes(&mut rig);
    let from = was.center() + Pt::new(20.0, 0.0);
    drag_doc_holding(
        &mut rig,
        egui::Modifiers::COMMAND,
        (from.x, from.y),
        (from.x - 10.0, from.y + 3.0),
    );
    let by = Pt::new(-10.0, 0.0);
    assert_eq!(shapes(&mut rig), (was.translate(by), part));
    let steps = |rig: &mut Rig| {
        let undo = undo_steps(rig);
        (undo, rig.harness.state_mut().editor_mut().selection().len())
    };
    let ed = rig.harness.state_mut().editor_mut();
    let label = ed.tab().unwrap().history.undo_label();
    assert_eq!(label, Some("Move Lens"));
    let before = steps(&mut rig);
    assert_eq!(before.1, 1);
    let at = (from.x - 10.0, from.y);
    drag_doc_holding(&mut rig, egui::Modifiers::COMMAND, at, at);
    assert_eq!(steps(&mut rig), (before.0, 0));
    // In the source: both.
    let (was, _) = shapes(&mut rig);
    drag_doc(&mut rig, (60.0, 60.0), (60.0, 70.0));
    let by = Pt::new(0.0, 10.0);
    assert_eq!(shapes(&mut rig), (was.translate(by), part.translate(by)));

    // The corner of the lens has no handle, that of the source does.
    let (was, part) = shapes(&mut rig);
    let out = was.max + Pt::new(-1.0, -1.0);
    let ed = rig.harness.state_mut().editor_mut();
    let handles = ed.selected_object().unwrap().handles();
    assert!(handles.iter().all(|(_, p)| p.distance(out) > 5.0));
    drag_doc(&mut rig, (part.min.x, part.min.y), (30.0, 40.0));
    let (lens, now) = shapes(&mut rig);
    assert_eq!(now, Rect::new(Pt::new(30.0, 40.0), part.max));
    assert_eq!(lens.width(), now.width() * 2.0);
    assert_eq!(lens.height(), now.height() * 2.0);

    pick(&mut rig, "In Place");
    let doc = rig.harness.state_mut().editor_mut().doc().unwrap();
    let o = &doc.objects[0];
    assert_eq!(o.lens_source(), None);
    assert_eq!(o.frame().unwrap().center(), now.center());
}

/// Ended by a command and not by letting go, a drawing has its lens too. It
/// stayed an outline.
#[test]
fn a_magnifier_whose_drawing_is_cut_short_has_its_lens() {
    let mut rig = Rig::new("lens-cut-short", false, 1.0);
    let ed = rig.harness.state_mut().editor_mut();
    ed.set_tool(Tool::Magnify);
    rig.frames("tool");
    let at = panel_tile(&rig, "Type").center();
    click_at(&mut rig, at);
    rig.frames("types");
    rig.harness.get_by_label("Beside").click();
    rig.frames("picked");
    let (a, b) = (
        screen_at(&mut rig, 40.0, 100.0),
        screen_at(&mut rig, 100.0, 160.0),
    );
    rig.harness.hover_at(a);
    rig.harness.step();
    rig.harness.event(egui::Event::PointerButton {
        pos: a,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    rig.harness.step();
    for part in [0.5, 1.0] {
        rig.harness.hover_at(a + (b - a) * part);
        rig.harness.step();
    }
    let ed = rig.harness.state_mut().editor_mut();
    let source =
        |d: Option<&peekture_doc::Document>| d.unwrap().objects.last().unwrap().lens_source();
    assert_eq!(source(ed.doc()), None, "still being drawn");
    ed.finish_interactions();
    assert!(source(ed.doc()).is_some());
}

/// Over an object just drawn the cursor is the one that moves it, and a drag
/// there does: with the tool that drew it, another one or Move. A click
/// selects it, Ctrl adds another.
#[test]
fn an_object_just_drawn_shows_the_move_cursor_and_is_moved() {
    use peekture_doc::{Color, Style};
    let mut rig = Rig::new("just-drawn", false, 1.0);
    for (tool, on) in [
        (Tool::Arrow, (150.0, 100.0)),
        (Tool::Line, (150.0, 100.0)),
        (Tool::Shape, (150.0, 120.0)),
        (Tool::Blur, (150.0, 120.0)),
        (Tool::Magnify, (150.0, 120.0)),
        // On its outline.
        (Tool::Spotlight, (100.0, 130.0)),
    ] {
        let filled = Style {
            fill: Color::BLUE,
            ..tool.default_style()
        };
        let app = rig.harness.state_mut();
        app.settings_mut().tool_styles.insert(tool, filled);
        let ed = app.editor_mut();
        ed.edit("Clear", |d| d.objects.clear());
        ed.tool = tool;
        rig.frames("tool");
        let flat = matches!(tool, Tool::Arrow | Tool::Line);
        let to = (200.0, if flat { 100.0 } else { 220.0 });
        drag_doc(&mut rig, (100.0, 100.0), to);
        let ed = rig.harness.state_mut().editor_mut();
        assert!(ed.selection().is_empty(), "{tool:?}");

        let cursor = |rig: &mut Rig, (x, y): (f32, f32)| {
            let at = screen_at(rig, x, y);
            rig.harness.hover_at(at);
            rig.harness.step();
            rig.harness.step();
            rig.harness.output().platform_output.cursor_icon
        };
        assert_eq!(cursor(&mut rig, on), egui::CursorIcon::Move, "{tool:?}");
        let beside = cursor(&mut rig, (on.0, 280.0));
        assert_eq!(beside, egui::CursorIcon::Crosshair, "{tool:?}");

        let first = object_boxes(&mut rig)[0][1];
        for with in [tool, Tool::Callout, Tool::Move] {
            let ed = rig.harness.state_mut().editor_mut();
            ed.clear_selection();
            ed.tool = with;
            rig.frames("deselected");
            let was = object_boxes(&mut rig)[0][1];
            let from = (on.0, was + on.1 - first);
            drag_doc(&mut rig, from, (from.0, from.1 + 20.0));
            let now = object_boxes(&mut rig);
            assert_eq!(now.len(), 1, "{tool:?} {with:?}");
            assert_eq!(now[0][1], was + 20.0, "{tool:?} {with:?}");
        }
        let ed = rig.harness.state_mut().editor_mut();
        ed.clear_selection();
        ed.tool = tool;
        rig.frames("deselected again");
        let at = (on.0, object_boxes(&mut rig)[0][1] + on.1 - first);
        drag_doc(&mut rig, at, at);
        let ed = rig.harness.state_mut().editor_mut();
        assert_eq!(ed.selection().len(), 1, "{tool:?}");
    }
    // Ctrl+click on a second arrow adds it to the first.
    let ed = rig.harness.state_mut().editor_mut();
    ed.edit("Clear", |d| d.objects.clear());
    ed.tool = Tool::Arrow;
    rig.frames("arrows");
    drag_doc(&mut rig, (50.0, 50.0), (150.0, 50.0));
    drag_doc(&mut rig, (50.0, 120.0), (150.0, 120.0));
    for (y, n) in [(50.0, 1), (120.0, 2)] {
        drag_doc_holding(&mut rig, egui::Modifiers::COMMAND, (100.0, y), (100.0, y));
        let ed = rig.harness.state_mut().editor_mut();
        assert_eq!(ed.selection().len(), n);
        assert_eq!(ed.doc().unwrap().objects.len(), 2);
    }
}

/// Delete while an object is still being drawn ends the drag and deletes
/// nothing, as right after it; with the Move tool picked after drawing, a
/// drag moves what was drawn.
#[test]
fn what_was_drawn_is_moved_with_the_move_tool() {
    let mut rig = Rig::new("drawn-then-move", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness.state_mut().editor_mut().tool = Tool::Blur;
    rig.frames("blur tool");
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let from = screen_at(&mut rig, 100.0, 100.0);
    let to = screen_at(&mut rig, 200.0, 160.0);
    rig.harness.hover_at(from);
    rig.harness.step();
    rig.harness.event(button(from, true));
    rig.harness.step();
    rig.harness.hover_at(to);
    rig.frames("drawing");
    let app = rig.harness.state_mut();
    app.run(&ctx, "edit.delete", &json!({})).ok();
    rig.harness.event(button(to, false));
    rig.frames("let go");
    assert_eq!(object_boxes(&mut rig).len(), 1);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Move);
    rig.frames("move tool");
    drag_doc(&mut rig, (150.0, 130.0), (150.0, 180.0));
    assert_eq!(object_boxes(&mut rig), [[100.0, 150.0, 200.0, 210.0]]);
    assert_eq!(rig.harness.state_mut().editor_mut().selection().len(), 1);

    // Selected with the others, it is moved with the drawing tool too.
    let ed = rig.harness.state_mut().editor_mut();
    ed.set_tool(Tool::Blur);
    ed.clear_selection();
    rig.frames("blur tool");
    drag_doc(&mut rig, (250.0, 50.0), (300.0, 100.0));
    let app = rig.harness.state_mut();
    select_objects(app);
    rig.frames("all");
    drag_doc(&mut rig, (275.0, 75.0), (275.0, 95.0));
    let moved = [[100.0, 170.0, 200.0, 230.0], [250.0, 70.0, 300.0, 120.0]];
    assert_eq!(object_boxes(&mut rig), moved);
}

/// A white capture on the white canvas, and its picture in Recent Captures on
/// the white tray, have a grey line round them.
#[test]
fn a_white_image_has_a_visible_edge() {
    let mut rig = Rig::new("white-edge", false, 1.0);
    let worker = rig.harness.state().editor().started_thumbnailer().unwrap();
    assert!(worker.wait_idle(std::time::Duration::from_secs(30)));
    rig.frames("a new image");
    let line = |r: &egui::epaint::RectShape| {
        r.stroke.color == egui::Color32::from_rgb(209, 212, 213)
            && r.fill == egui::Color32::TRANSPARENT
            && r.stroke_kind == egui::StrokeKind::Outside
    };
    let sizes: Vec<egui::Vec2> = rig
        .harness
        .output()
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Rect(r) if line(r) => Some(r.rect.size()),
            _ => None,
        })
        .collect();
    let near = |s: &egui::Vec2, w: f32, h: f32| (*s - egui::vec2(w, h)).length() < 1.0;
    assert!(sizes.iter().any(|s| near(s, 400.0, 300.0)), "{sizes:?}");
    assert!(sizes.iter().any(|s| s.x < 200.0), "the tray: {sizes:?}");
}

/// Cancel beside the crop box and the panel switch that is off keep the shape
/// of a button: both lie on white.
#[test]
fn buttons_on_white_look_like_buttons() {
    let mut rig = Rig::new("white-buttons", false, 1.0);
    let drawn = |rig: &Rig, label: &str, is: &dyn Fn(&egui::epaint::RectShape) -> bool| {
        let nodes = rig.harness.get_all_by_label(label);
        let points: Vec<_> = nodes.map(|n| n.rect().center()).collect();
        rig.harness.output().shapes.iter().any(|s| match &s.shape {
            egui::Shape::Rect(r) => {
                r.rect.height() < 40.0 && points.iter().any(|p| r.rect.contains(*p)) && is(r)
            }
            _ => false,
        })
    };
    let flat = egui::Color32::from_rgb(244, 245, 246);
    let filled = drawn(&rig, "Effects", &|r| r.fill == flat);
    // Crop has no side panel, and no switch for it.
    rig.harness.state_mut().editor_mut().tool = Tool::Crop;
    rig.frames("the crop box");
    let grey = egui::Color32::from_rgb(209, 212, 213);
    let outlined = drawn(&rig, "Cancel", &|r| {
        r.stroke.width > 0.0 && r.stroke.color == grey
    });
    assert_eq!((filled, outlined), (true, true));
}

/// The Library shows no Favorites, tools, More, Undo or Redo, and Ctrl+Z
/// there does not change the capture behind it. Back in the Editor both are
/// there again.
#[test]
fn the_library_shows_no_drawing_tools() {
    let mut rig = Rig::new("library-toolbar", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let run = |rig: &mut Rig, id: &str, p: serde_json::Value| {
        rig.harness.state_mut().run(&ctx, id, &p).unwrap();
    };
    let width = |rig: &mut Rig| rig.harness.state_mut().editor_mut().doc().unwrap().width();
    run(&mut rig, "image.canvasSize", json!({ "right": 10 }));
    rig.frames("wider");
    let shown = |rig: &Rig| {
        ["Favorites", "Arrow", "Text", "More", "Undo", "Redo"]
            .into_iter()
            .filter(|l| rig.harness.query_all_by_label(l).next().is_some())
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(&rig).len(), 6, "{:?}", shown(&rig));
    run(&mut rig, "view.library", json!({}));
    rig.frames("library");
    assert_eq!(shown(&rig), Vec::<&str>::new());
    for label in ["Editor", "Library", "Capture", "Create", "Copy All"] {
        assert!(
            rig.harness.query_all_by_label(label).next().is_some(),
            "{label}"
        );
    }
    let undo = |rig: &mut Rig| {
        rig.harness
            .key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        rig.frames("Ctrl+Z");
    };
    undo(&mut rig);
    // Nor do the commands of the menus that change it or its file.
    for id in ["edit.revert", "image.flattenAll", "image.flipVertical"] {
        rig.harness.state_mut().invoke(&ctx, id);
    }
    rig.harness
        .key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Delete);
    rig.frames("Ctrl+Del");
    assert_eq!(width(&mut rig), 410, "undone unseen");
    assert_eq!(undo_steps(&mut rig), 1);
    rig.harness.state_mut().invoke(&ctx, "view.editor");
    rig.frames("editor");
    assert_eq!(shown(&rig).len(), 6);
    undo(&mut rig);
    assert_eq!(width(&mut rig), 400);
}

/// Presses on screen at `a`, moves to `b` in steps, holds there for `hold`
/// frames, and lets go.
fn drag_screen(rig: &mut Rig, a: egui::Pos2, b: egui::Pos2, hold: usize) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    rig.harness.hover_at(a);
    rig.harness.step();
    rig.harness.event(button(a, true));
    rig.harness.step();
    for i in 1..=6 {
        rig.harness.hover_at(a + (b - a) * (i as f32 / 6.0));
        rig.harness.step();
    }
    for _ in 0..hold {
        rig.harness.step();
    }
    rig.harness.event(button(b, false));
    rig.frames("let go");
}

/// The squares around the image make it larger on their side, or smaller,
/// in the canvas colour and as one undo step. They are there with every tool
/// that places an object, not with those that change the image.
#[test]
fn the_squares_around_the_image_change_its_size() {
    use egui::vec2;
    let mut rig = Rig::new("border", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let run = |rig: &mut Rig, id: &str, p: serde_json::Value| {
        rig.harness.state_mut().run(&ctx, id, &p).unwrap();
        rig.frames("ran");
    };
    let size = |rig: &mut Rig| {
        let d = rig.harness.state_mut().editor_mut().doc().unwrap();
        (d.width(), d.height())
    };
    run(&mut rig, "tool.select", json!({ "tool": "Move" }));
    let (w, h) = size(&mut rig);
    let red = peekture_doc::Color::RED;
    let ed = rig.harness.state_mut().editor_mut();
    ed.tab_mut().unwrap().doc.canvas_color = red;
    let zoom = |rig: &mut Rig| {
        rig.harness
            .state_mut()
            .editor_mut()
            .tab()
            .unwrap()
            .view
            .zoom
    };
    let was = zoom(&mut rig);

    // Outwards, on the right and at the top left corner.
    let (fw, fh) = (w as f32, h as f32);
    let right = screen_at(&mut rig, fw, fh / 2.0) + vec2(4.0, 0.0);
    drag_screen(&mut rig, right, right + vec2(12.0, 5.0), 0);
    let px = (12.0 / was).round() as u32;
    assert_eq!(size(&mut rig), (w + px, h));
    let ed = rig.harness.state_mut().editor_mut();
    let d = ed.doc().unwrap();
    assert_eq!(d.base.get_pixel(w + 1, h / 2).0, [red.r, red.g, red.b, 255]);
    assert_eq!(zoom(&mut rig), was, "it had room");
    run(&mut rig, "edit.undo", json!({}));
    assert_eq!(size(&mut rig), (w, h), "one step");

    let corner = screen_at(&mut rig, 0.0, 0.0) - vec2(4.0, 4.0);
    drag_screen(&mut rig, corner, corner - vec2(8.0, 6.0), 0);
    let px = |v: f32| (v / was).round() as u32;
    assert_eq!(size(&mut rig), (w + px(8.0), h + px(6.0)));
    run(&mut rig, "edit.undo", json!({}));

    // Inwards.
    let bottom = screen_at(&mut rig, fw / 2.0, fh) + vec2(0.0, 4.0);
    drag_screen(&mut rig, bottom, bottom - vec2(0.0, 20.0), 0);
    assert_eq!(size(&mut rig), (w, h - px(20.0)));
    run(&mut rig, "edit.undo", json!({}));

    // A click changes nothing, nor does a drag that Escape ends.
    let right = screen_at(&mut rig, fw, fh / 2.0) + vec2(4.0, 0.0);
    drag_screen(&mut rig, right, right, 3);
    assert_eq!(size(&mut rig), (w, h), "a click");
    let to = right + vec2(12.0, 0.0);
    for (at, pressed) in [(right, true), (to, false)] {
        rig.harness.hover_at(at);
        rig.harness.step();
        if !pressed {
            assert!(rig.harness.state_mut().editor_mut().edit_in_progress());
            rig.harness.key_press(egui::Key::Escape);
            rig.harness.step();
        }
        rig.harness.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        rig.harness.step();
    }
    assert_eq!(size(&mut rig), (w, h), "Escape");

    let places = [
        Tool::Arrow,
        Tool::Text,
        Tool::Callout,
        Tool::Shape,
        Tool::Stamp,
        Tool::Blur,
        Tool::Step,
        Tool::Magnify,
        Tool::Spotlight,
        Tool::Pen,
        Tool::Highlight,
        Tool::Line,
    ];
    let changes = [Tool::Crop, Tool::Eraser];
    let tools = places.iter().map(|t| (t, true));
    for (&tool, places) in tools.chain(changes.iter().map(|t| (t, false))) {
        rig.harness.state_mut().editor_mut().set_tool(tool);
        rig.frames("tool");
        drag_screen(&mut rig, right, right + vec2(12.0, 0.0), 0);
        assert_eq!(size(&mut rig) != (w, h), places, "{tool:?}");
        if places {
            run(&mut rig, "edit.undo", json!({}));
        }
        let d = rig.harness.state_mut().editor_mut().doc().unwrap();
        assert!(d.objects.is_empty(), "{tool:?} placed something");
    }

    // With an object selected too, but its own handles go first.
    run(&mut rig, "tool.select", json!({ "tool": "Shape" }));
    let ed = rig.harness.state_mut().editor_mut();
    let rect = peekture_doc::Rect::from_xywh(fw - 60.0, fh / 2.0 - 40.0, 40.0, 30.0);
    let shape = peekture_doc::ObjectKind::Shape { rect };
    let id = ed
        .tab_mut()
        .unwrap()
        .doc
        .add(shape, Tool::Shape.default_style());
    ed.select_only(id);
    ed.touch();
    rig.frames("a shape");
    drag_screen(&mut rig, right, right + vec2(12.0, 0.0), 0);
    assert!(size(&mut rig).0 > w, "beside a selected object");
    run(&mut rig, "edit.undo", json!({}));
    let ed = rig.harness.state_mut().editor_mut();
    let d = &mut ed.tab_mut().unwrap().doc;
    let zoomed = fw + 4.0 / was;
    if let Some(o) = d.get_mut(id) {
        o.kind = peekture_doc::ObjectKind::Shape {
            rect: peekture_doc::Rect::from_xywh(zoomed - 80.0, fh / 2.0 - 20.0, 80.0, 40.0),
        };
    }
    ed.select_only(id);
    ed.touch();
    rig.frames("its handle on the square");
    drag_screen(&mut rig, right, right - vec2(30.0, 0.0), 0);
    assert_eq!(size(&mut rig), (w, h), "the object's handle");
    let ed = rig.harness.state_mut().editor_mut();
    let now = ed.doc().unwrap().get(id).unwrap().bounds();
    assert!(now.width() < 70.0, "{now:?}");

    run(&mut rig, "tool.select", json!({ "tool": "Move" }));
    run(&mut rig, "edit.selectAll", json!({}));
    drag_screen(&mut rig, right, right + vec2(12.0, 0.0), 0);
    assert_eq!(size(&mut rig), (w, h), "all selected");
}

/// With Shift a corner keeps the proportions, with Ctrl the opposite side does
/// the same.
#[test]
fn ctrl_and_shift_shape_a_border_drag() {
    use egui::{Modifiers, vec2};
    let both = Modifiers::COMMAND | Modifiers::SHIFT;
    let mut rig = Rig::new("border-keys", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    rig.harness.state_mut().editor_mut().set_tool(Tool::Move);
    rig.frames("tool");
    // 400 × 300, a marked pixel in the middle shows where the image went.
    let size = |rig: &mut Rig| {
        let d = rig.harness.state_mut().editor_mut().doc().unwrap();
        (d.width(), d.height())
    };
    let mark = image::Rgba([1, 2, 3, 255]);
    let ed = rig.harness.state_mut().editor_mut();
    let d = &mut ed.tab_mut().unwrap().doc;
    std::sync::Arc::make_mut(&mut d.base).put_pixel(200, 150, mark);
    ed.touch();
    rig.frames("mark");
    let zoom = rig
        .harness
        .state_mut()
        .editor_mut()
        .tab()
        .unwrap()
        .view
        .zoom;
    let corner = screen_at(&mut rig, 400.0, 300.0) + vec2(4.0, 4.0);
    let side = screen_at(&mut rig, 400.0, 150.0) + vec2(4.0, 0.0);
    // How far the mark moved: what was added at the left and the top.
    let mut dragged = |from: egui::Pos2, by: egui::Vec2, keys: Modifiers| {
        rig.harness.event(egui::Event::ModifiersChanged(keys));
        drag_screen(&mut rig, from, from + by * zoom, 1);
        rig.harness
            .event(egui::Event::ModifiersChanged(Modifiers::NONE));
        rig.harness.step();
        let now = size(&mut rig);
        let d = rig.harness.state_mut().editor_mut().doc().unwrap();
        let at = d.base.enumerate_pixels().find(|(_, _, p)| **p == mark);
        let (x, y, _) = at.unwrap();
        let app = rig.harness.state_mut();
        app.run(&ctx, "edit.undo", &json!({})).unwrap();
        rig.frames("undone");
        assert_eq!(size(&mut rig), (400, 300), "one step");
        (now, (x - 200, y - 150))
    };
    let (none, ctrl, shift) = (Modifiers::NONE, Modifiers::COMMAND, Modifiers::SHIFT);
    // Straight along the diagonal, and beside it: the nearest point there.
    for (from, by, keys, wanted, moved) in [
        (corner, (40.0, 6.0), none, (440, 306), (0, 0)),
        (corner, (40.0, 30.0), shift, (440, 330), (0, 0)),
        (corner, (58.0, 6.0), shift, (440, 330), (0, 0)),
        (corner, (-40.0, -30.0), shift, (360, 270), (0, 0)),
        (corner, (40.0, 6.0), ctrl, (480, 312), (40, 6)),
        (corner, (40.0, 30.0), both, (480, 360), (40, 30)),
        (side, (20.0, 9.0), none, (420, 300), (0, 0)),
        (side, (20.0, 9.0), shift, (420, 300), (0, 0)),
        (side, (20.0, 9.0), ctrl, (440, 300), (20, 0)),
        (side, (20.0, 9.0), both, (440, 300), (20, 0)),
    ] {
        let got = dragged(from, by.into(), keys);
        assert_eq!(got, (wanted, moved), "{by:?} {keys:?}");
    }
}

/// An image that fills the view, its corner dragged with Shift to where the
/// other side leaves the view: the image grows by the way of the pointer, and
/// not on and on while the pointer rests inside the view.
#[test]
fn a_locked_corner_waits_with_the_pointer() {
    use egui::{Modifiers, vec2};
    let both = Modifiers::COMMAND | Modifiers::SHIFT;
    for (keys, times) in [(Modifiers::SHIFT, 1.0), (both, 2.0)] {
        let mut rig = Rig::new("border-locked", false, 1.0);
        let ctx = rig.harness.ctx.clone();
        let size = json!({ "width": 1500, "height": 3000 });
        let app = rig.harness.state_mut();
        app.run(&ctx, "file.newImage", &size).unwrap();
        app.editor_mut().set_tool(Tool::Move);
        rig.frames("large");
        let tab = rig.harness.state_mut().editor_mut().tab();
        let zoom = tab.unwrap().view.zoom;
        let corner = screen_at(&mut rig, 1500.0, 3000.0) + vec2(4.0, 4.0);
        rig.harness.event(egui::Event::ModifiersChanged(keys));
        drag_screen(&mut rig, corner, corner + vec2(40.0, 0.0), 40);
        let d = rig.harness.state_mut().editor_mut().doc().unwrap();
        let (w, h) = (d.width() as f32, d.height() as f32);
        // A fifth of it: the diagonal is steep.
        let wanted = times * 8.0 / zoom;
        assert!(
            w - 1500.0 > wanted - 2.0 && w - 1500.0 < wanted * 1.1 + 2.0,
            "{w} for {wanted}"
        );
        assert!((h - 2.0 * w).abs() <= 2.0, "{w} x {h}");
    }
}

/// A wide image grows with a hand that is not steady, and one that ran on
/// past the view comes back with the pointer.
#[test]
fn a_locked_corner_follows_an_unsteady_hand_and_comes_back() {
    use egui::{Modifiers, vec2};
    let mut rig = Rig::new("border-steady", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let open = |rig: &mut Rig, w: u32, h: u32| {
        let app = rig.harness.state_mut();
        let size = json!({ "width": w, "height": h });
        app.run(&ctx, "file.newImage", &size).unwrap();
        app.editor_mut().set_tool(Tool::Move);
        rig.frames("open");
        let keys = egui::Event::ModifiersChanged(Modifiers::SHIFT);
        rig.harness.event(keys);
        screen_at(rig, w as f32, h as f32) + vec2(4.0, 4.0)
    };
    let width = |rig: &mut Rig| rig.harness.state_mut().editor_mut().doc().unwrap().width();
    let corner = open(&mut rig, 600, 100);
    drag_screen(&mut rig, corner, corner + vec2(60.0, -20.0), 1);
    let w = width(&mut rig);
    assert!((650..=665).contains(&w), "{w}");

    let corner = open(&mut rig, 3000, 2000);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::SHIFT,
    };
    rig.harness.hover_at(corner);
    rig.harness.step();
    rig.harness.event(button(corner, true));
    rig.harness.step();
    let shown = |rig: &mut Rig| {
        let frame = rig.harness.state_mut().editor_mut().border_drag();
        frame.unwrap().right_bottom()
    };
    for _ in 0..400 {
        rig.harness.hover_at(corner + vec2(60.0, 60.0));
        rig.harness.step();
    }
    let far = shown(&mut rig);
    for i in 1..=20 {
        rig.harness.hover_at(corner - vec2(15.0, 10.0) * i as f32);
        rig.harness.step();
    }
    let back = shown(&mut rig);
    assert!(far.x - back.x > 250.0, "{far:?} {back:?}");
    rig.harness.event(button(corner, false));
    rig.frames("let go");
}

/// Dragged in past the smallest size and out again, a locked corner is under
/// the pointer as before.
#[test]
fn a_locked_corner_comes_back_from_the_smallest_size() {
    use egui::{Modifiers, vec2};
    let mut rig = Rig::new("border-smallest", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    for keys in [Modifiers::SHIFT, Modifiers::COMMAND | Modifiers::SHIFT] {
        let app = rig.harness.state_mut();
        let size = json!({ "width": 400, "height": 300 });
        app.run(&ctx, "file.newImage", &size).unwrap();
        app.editor_mut().set_tool(Tool::Move);
        rig.frames("open");
        let corner = screen_at(&mut rig, 400.0, 300.0) + vec2(4.0, 4.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: corner,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: keys,
        };
        rig.harness.event(egui::Event::ModifiersChanged(keys));
        rig.harness.hover_at(corner);
        rig.harness.step();
        rig.harness.event(button(true));
        rig.harness.step();
        for i in (0..=24).chain((0..24).rev()) {
            rig.harness.hover_at(corner - vec2(20.0, 15.0) * i as f32);
            rig.harness.step();
        }
        let frame = rig.harness.state_mut().editor_mut().border_drag().unwrap();
        assert!((frame.width() - 400.0).abs() < 3.0, "{keys:?}: {frame:?}");
        // Ctrl pressed or let go while it is past the smallest size.
        for i in 0..=48 {
            let (step, now) = if i <= 24 {
                (i, keys)
            } else {
                (
                    48 - i,
                    Modifiers {
                        command: !keys.command,
                        ctrl: !keys.ctrl,
                        ..keys
                    },
                )
            };
            rig.harness.event(egui::Event::ModifiersChanged(now));
            rig.harness
                .hover_at(corner - vec2(20.0, 15.0) * step as f32);
            rig.harness.step();
        }
        let frame = rig.harness.state_mut().editor_mut().border_drag().unwrap();
        assert!((frame.width() - 400.0).abs() < 3.0, "{keys:?}: {frame:?}");
        rig.harness.event(button(false));
        rig.frames("let go");
    }
}

/// With a picture as large as the image selected, a press on a square still
/// changes the image, and one on the picture's handle the picture.
#[test]
fn a_square_beside_an_object_handle_is_taken() {
    use egui::vec2;
    let mut rig = Rig::new("border-beside", false, 1.0);
    let ed = rig.harness.state_mut().editor_mut();
    ed.set_tool(Tool::Move);
    let rect = peekture_doc::Rect::from_xywh(0.0, 0.0, 400.0, 300.0);
    let shape = peekture_doc::ObjectKind::Shape { rect };
    let doc = &mut ed.tab_mut().unwrap().doc;
    let id = doc.add(shape, Tool::Shape.default_style());
    ed.select_only(id);
    ed.touch();
    rig.frames("a shape");
    let corner = screen_at(&mut rig, 400.0, 300.0);
    let square = corner + vec2(4.0, 4.0);
    drag_screen(&mut rig, square, square + vec2(30.0, 30.0), 0);
    let bounds = |rig: &mut Rig| {
        let d = rig.harness.state_mut().editor_mut().doc().unwrap();
        (d.width(), d.get(id).unwrap().bounds().max.x)
    };
    let (w, right) = bounds(&mut rig);
    assert!(w > 420 && right < 410.0, "{w} {right}");
    let corner = screen_at(&mut rig, 400.0, 300.0);
    drag_screen(&mut rig, corner, corner - vec2(60.0, 60.0), 0);
    let (now, right) = bounds(&mut rig);
    assert!(now == w && right < 360.0, "{now} {right}");
}

/// The diamond, back on the corner, covers the square there: a press outside
/// the image still takes the square.
#[test]
fn the_diamond_leaves_the_square_beside_it() {
    use egui::vec2;
    let mut rig = Rig::new("border-diamond", false, 1.0);
    let ed = rig.harness.state_mut().editor_mut();
    ed.set_tool(Tool::Move);
    ed.tab_mut().unwrap().view.diamond_on_corner = true;
    rig.frames("diamond");
    let corner = screen_at(&mut rig, 400.0, 0.0);
    let square = corner + vec2(4.0, -4.0);
    drag_screen(&mut rig, square, square + vec2(30.0, -20.0), 0);
    let d = rig.harness.state_mut().editor_mut().doc().unwrap();
    assert!(d.width() > 410 && d.height() > 310, "{}", d.width());
    assert_eq!(d.corner_radius, 0.0);
}

/// Dragged inwards past the middle with the opposite side, an image keeps at
/// least a pixel or two: it was cut to nothing, which is refused.
#[test]
fn a_border_dragged_from_both_sides_leaves_a_pixel() {
    use egui::{Modifiers, vec2};
    let keys = Modifiers::COMMAND;
    let mut rig = Rig::new("border-least", false, 1.0);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Move);
    rig.frames("tool");
    let side = screen_at(&mut rig, 400.0, 150.0) + vec2(4.0, 0.0);
    rig.harness.event(egui::Event::ModifiersChanged(keys));
    drag_screen(&mut rig, side, side - vec2(390.0, 0.0), 1);
    rig.harness
        .event(egui::Event::ModifiersChanged(Modifiers::NONE));
    let d = rig.harness.state_mut().editor_mut().doc().unwrap();
    assert!((1..=2).contains(&d.width()), "{}", d.width());
    assert_eq!(d.height(), 300);
}

/// A blur drawn from the very edge of the image is drawn: the squares there
/// take presses outside the image only.
#[test]
fn a_drawing_starts_on_the_edge_of_the_image() {
    use egui::vec2;
    let mut rig = Rig::new("border-inside", false, 1.0);
    rig.harness.state_mut().editor_mut().set_tool(Tool::Blur);
    rig.frames("tool");
    let corner = screen_at(&mut rig, 0.0, 0.0) + vec2(1.0, 1.0);
    drag_screen(&mut rig, corner, corner + vec2(80.0, 60.0), 0);
    let d = rig.harness.state_mut().editor_mut().doc().unwrap();
    assert_eq!((d.width(), d.height()), (400, 300));
    assert_eq!(d.objects.len(), 1);
}

/// An image that fills the window can still grow: held past the edge of the
/// view, the side runs on, and the view zooms out so that all of it shows.
#[test]
fn a_border_dragged_past_the_view_runs_on() {
    use egui::vec2;
    let mut rig = Rig::new("border-far", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let size = json!({ "width": 3000, "height": 1500 });
    rig.harness
        .state_mut()
        .run(&ctx, "file.newImage", &size)
        .unwrap();
    rig.harness
        .state_mut()
        .run(&ctx, "tool.select", &json!({ "tool": "Move" }))
        .unwrap();
    rig.frames("large");
    let left = screen_at(&mut rig, 0.0, 750.0) - vec2(4.0, 0.0);
    drag_screen(&mut rig, left, left - vec2(14.0, 0.0), 60);
    let ed = rig.harness.state_mut().editor_mut();
    let (w, h) = (ed.doc().unwrap().width(), ed.doc().unwrap().height());
    assert!(w > 3200 && w < 20_000, "{w}");
    assert_eq!(h, 1500);
    let (view, all) = (ed.tab().unwrap().view, ed.doc().unwrap().bounds());
    let seen = view.visible.unwrap();
    assert!(seen.contains(all.min) && seen.contains(all.max), "{seen:?}");
}

/// On an image that fills the window, a border square moved a little adds
/// a little: the side ran on from the first point, by hundreds of pixels.
#[test]
fn a_small_border_drag_on_a_fitted_image_adds_a_little() {
    use egui::vec2;
    let mut rig = Rig::new("border-small", false, 1.5);
    let ctx = rig.harness.ctx.clone();
    let size = json!({ "width": 3000, "height": 1500 });
    let app = rig.harness.state_mut();
    app.run(&ctx, "file.newImage", &size).unwrap();
    app.run(&ctx, "tool.select", &json!({ "tool": "Move" }))
        .unwrap();
    rig.frames("large");
    let scale = rig
        .harness
        .state_mut()
        .editor_mut()
        .tab()
        .unwrap()
        .view
        .zoom
        / 1.5;
    let right = screen_at(&mut rig, 3000.0, 750.0) + vec2(4.0, 0.0);
    drag_screen(&mut rig, right, right + vec2(6.0, 0.0), 30);
    let w = rig.harness.state_mut().editor_mut().doc().unwrap().width();
    assert!(
        (w as f32 - 3000.0 - 6.0 / scale).abs() <= 1.0,
        "{w} at {scale}"
    );
}

/// While a side runs on and the view zooms out, the picture is drawn where
/// the frame around it is: they were a frame apart. An effect around the
/// image stays in view too.
#[test]
fn the_frame_stays_on_the_picture_while_a_side_runs_on() {
    use egui::vec2;
    let mut rig = Rig::new("border-frame", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let size = json!({ "width": 3000, "height": 1500, "color": "#00ff00" });
    let app = rig.harness.state_mut();
    app.run(&ctx, "file.newImage", &size).unwrap();
    app.run(&ctx, "tool.select", &json!({ "tool": "Move" }))
        .unwrap();
    let border =
        json!({ "effect": { "Border": { "width": 100.0, "color": peekture_doc::Color::RED } } });
    app.run(&ctx, "effects.add", &border).unwrap();
    rig.frames("large");
    let bottom = screen_at(&mut rig, 1500.0, 1500.0) + vec2(0.0, 4.0);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    rig.harness.hover_at(bottom);
    rig.harness.step();
    rig.harness.event(button(bottom, true));
    rig.harness.step();
    let down = bottom + vec2(0.0, 200.0);
    for _ in 0..12 {
        rig.harness.hover_at(down);
        rig.harness.step();
        let frame = rig.harness.state_mut().editor_mut().border_drag().unwrap();
        let (left, right) = (
            screen_at(&mut rig, 0.0, 0.0).x,
            screen_at(&mut rig, 3000.0, 0.0).x,
        );
        let apart = (frame.left() - left).abs() + (frame.right() - right).abs();
        assert!(apart < 0.1, "{frame:?} {left} {right}");
    }
    rig.harness.event(button(down, false));
    rig.frames("let go");
    let tab = rig.harness.state_mut().editor_mut().tab().unwrap();
    let (seen, all) = (tab.view.visible.unwrap(), tab.doc.bounds().expand(100.0));
    assert!(tab.doc.height() > 1700, "{}", tab.doc.height());
    assert!(
        seen.contains(all.min) && seen.contains(all.max),
        "{seen:?} {all:?}"
    );
}

/// A selection started just outside a corner of the image selects.
#[test]
fn a_selection_starts_just_outside_a_corner() {
    use egui::vec2;
    let mut rig = Rig::new("border-selection", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let tool = json!({ "tool": "Selection" });
    rig.harness
        .state_mut()
        .run(&ctx, "tool.select", &tool)
        .unwrap();
    rig.frames("tool");
    let size = |rig: &mut Rig| rig.harness.state_mut().editor_mut().doc().unwrap().bounds();
    let was = size(&mut rig);
    let from = screen_at(&mut rig, 0.0, 0.0) - vec2(4.0, 4.0);
    drag_screen(&mut rig, from, from + vec2(80.0, 60.0), 0);
    assert_eq!(size(&mut rig), was);
    let ed = rig.harness.state_mut().editor_mut();
    assert!(ed.selected.is_some());
}

/// A light picture with a grey button at (100, 80), 80 × 40, shown with the
/// Selection tool.
fn selection_rig(name: &str) -> (Rig, peekture_doc::Document) {
    let mut rig = Rig::new(name, false, 1.0);
    let picture = image::RgbaImage::from_fn(400, 300, |x, y| {
        let button = (100..180).contains(&x) && (80..120).contains(&y);
        image::Rgba(if button {
            [120, 130, 140, 255]
        } else {
            [240, 240, 240, 255]
        })
    });
    let doc = peekture_doc::Document::new(picture);
    let ed = rig.harness.state_mut().editor_mut();
    ed.open(doc.clone(), None);
    ed.set_tool(Tool::Selection);
    rig.frames("opened");
    (rig, doc)
}

fn shown(rig: &mut Rig) -> peekture_doc::Document {
    let ed = rig.harness.state_mut().editor_mut();
    ed.doc().unwrap().clone()
}

fn click_doc(rig: &mut Rig, x: f32, y: f32) {
    let at = screen_at(rig, x, y);
    click_at(rig, at);
}

fn alpha(d: &peekture_doc::Document, x: u32, y: u32) -> u8 {
    d.base.get_pixel(x, y).0[3]
}

/// Each shape is picked in the panel and drawn on the canvas; its piece is
/// selected, moved, deleted and undone like any other.
#[test]
fn every_selection_shape_is_drawn_and_moved() {
    use egui::Key;
    let (mut rig, was) = selection_rig("selection-shapes");
    for shape in ["Rectangle", "Ellipse", "Polygon", "Freehand"] {
        rig.harness.get_by_label(shape).click();
        rig.frames(shape);
        match shape {
            "Polygon" => {
                for (x, y) in [
                    (200.0, 100.0),
                    (300.0, 100.0),
                    (300.0, 200.0),
                    (200.0, 200.0),
                ] {
                    click_doc(&mut rig, x, y);
                    assert!(shown(&mut rig).same_as(&was), "still open");
                }
                click_doc(&mut rig, 203.0, 101.0);
            }
            "Freehand" => drag_through(
                &mut rig,
                &[
                    (200.0, 100.0),
                    (300.0, 100.0),
                    (300.0, 200.0),
                    (200.0, 200.0),
                ],
            ),
            _ => drag_doc(&mut rig, (200.0, 100.0), (300.0, 200.0)),
        }
        let now = shown(&mut rig);
        assert_eq!(now.objects.len(), 1, "{shape}");
        assert_eq!(object_boxes(&mut rig), [[200.0, 100.0, 300.0, 200.0]]);
        assert_eq!(alpha(&now, 250, 150), 0, "{shape}: a hole");
        let corner = if shape == "Ellipse" { 255 } else { 0 };
        assert_eq!(alpha(&now, 203, 103), corner, "{shape}");

        // Pressed inside, the piece moves; no other is started.
        drag_doc(&mut rig, (250.0, 150.0), (260.0, 170.0));
        assert_eq!(object_boxes(&mut rig), [[210.0, 120.0, 310.0, 220.0]]);
        rig.harness.key_press(Key::Delete);
        rig.frames("Delete");
        let now = shown(&mut rig);
        assert!(now.objects.is_empty(), "{shape}");
        assert_eq!(alpha(&now, 250, 150), 0, "{shape}: deleted");
        for _ in 0..3 {
            rig.harness.state_mut().editor_mut().undo();
        }
        assert!(shown(&mut rig).same_as(&was), "{shape}: three steps");
        rig.escape();
    }
}

/// The dark dashes of the moving line around a selection.
fn dashes(rig: &Rig) -> Vec<[egui::Pos2; 2]> {
    let dark = egui::Color32::from_gray(40);
    let shapes = &rig.harness.output().shapes;
    let ends = shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::LineSegment { points, stroke } if stroke.color == dark => Some(*points),
        _ => None,
    });
    ends.collect()
}

/// A piece just lifted is outlined as it was drawn, by moving dashes, and has
/// no handles; moved, it has the box of any other object, and back in its
/// place by undo the outline again.
#[test]
fn a_selection_keeps_its_shape_until_it_is_moved() {
    for shape in ["Rectangle", "Ellipse", "Freehand"] {
        let (mut rig, _) = selection_rig(&format!("selection-outline-{shape}"));
        rig.harness.get_by_label(shape).click();
        rig.frames(shape);
        if shape == "Freehand" {
            let corners = [(200.0, 100.0), (300.0, 100.0), (250.0, 200.0)];
            drag_through(&mut rig, &corners);
        } else {
            drag_doc(&mut rig, (200.0, 100.0), (300.0, 200.0));
        }
        let corner = screen_at(&mut rig, 300.0, 200.0);
        let near =
            |rig: &Rig, at: egui::Pos2| dashes(rig).iter().any(|[a, _]| a.distance(at) < 12.0);
        assert!(dashes(&rig).len() > 10, "{shape}");
        assert_eq!(near(&rig, corner), shape == "Rectangle", "{shape}");
        let was = dashes(&rig);
        rig.frames("a moment later");
        assert_ne!(dashes(&rig), was, "{shape}: they move");

        // No handle at the corner of the box: nothing is resized there.
        let boxes = object_boxes(&mut rig);
        let inside = if shape == "Rectangle" { 299.0 } else { 250.0 };
        drag_doc(&mut rig, (inside, 150.0), (inside + 20.0, 150.0));
        let now = object_boxes(&mut rig);
        assert_eq!(now[0][2] - now[0][0], boxes[0][2] - boxes[0][0], "{shape}");
        assert_eq!(now[0][0], boxes[0][0] + 20.0, "{shape}: moved");
        assert!(dashes(&rig).is_empty(), "{shape}: the usual box");
        let right = (now[0][2], 150.0);
        drag_doc(&mut rig, right, (right.0 + 20.0, 150.0));
        let wider = object_boxes(&mut rig);
        assert!(wider[0][2] > now[0][2] + 10.0, "{shape}: it has handles");

        for _ in 0..2 {
            rig.harness.state_mut().editor_mut().undo();
        }
        rig.frames("undo");
        click_doc(&mut rig, 250.0, 150.0);
        assert!(dashes(&rig).len() > 10, "{shape}: back in its place");
    }
}

/// Ctrl+Z takes back a rounding of the corners, made with the diamond or with
/// the slider in Effects, one drag at a time.
#[test]
fn rounding_the_corners_is_undone_with_the_keyboard() {
    for slider in [false, true] {
        let mut rig = Rig::new(&format!("corner-undo-{slider}"), false, 1.0);
        let ctx = rig.harness.ctx.clone();
        let app = rig.harness.state_mut();
        let size = json!({ "width": 400, "height": 300 });
        app.run(&ctx, "file.newImage", &size).unwrap();
        rig.frames("open");
        if slider {
            rig.harness.get_by_label("Effects").click();
            rig.frames("Effects");
        }
        let radius = |rig: &mut Rig| {
            rig.harness
                .state_mut()
                .editor_mut()
                .doc()
                .unwrap()
                .corner_radius
        };
        let mut was = vec![0.0];
        for _ in 0..2 {
            let (at, by) = if slider {
                // The row's name first, then the slider.
                let thumb = 7.0 + radius(&mut rig) / 2.0;
                let corners = rig.harness.get_all_by_label("Corners").last();
                (
                    corners.unwrap().rect().left_center() + egui::vec2(thumb, 0.0),
                    30.0,
                )
            } else {
                (
                    rig.harness.get_by_label("Corner radius").rect().center(),
                    -30.0,
                )
            };
            drag_screen(&mut rig, at, at + egui::vec2(by, 0.0), 0);
            let now = radius(&mut rig);
            assert!(now > was[was.len() - 1] + 10.0, "{slider}: {now} {was:?}");
            was.push(now);
        }
        for before in was.iter().rev().skip(1) {
            let ctrl = egui::Modifiers::COMMAND;
            rig.harness.key_press_modifiers(ctrl, egui::Key::Z);
            rig.frames("undo");
            assert_eq!(radius(&mut rig), *before, "{slider}");
        }
    }
}

/// The outline goes with the piece lifted, not with its id: an object in
/// another capture has the box, and rounding the corners leaves the outline.
/// Beside the shape, in its box, the next selection starts.
#[test]
fn the_outline_is_only_for_the_piece_itself() {
    let (mut rig, _) = selection_rig("selection-only-it");
    rig.harness.get_by_label("Ellipse").click();
    rig.frames("Ellipse");
    drag_doc(&mut rig, (200.0, 100.0), (300.0, 200.0));
    let ed = rig.harness.state_mut().editor_mut();
    let (piece, first) = (ed.selected.unwrap(), ed.tab().unwrap().doc.clone());
    ed.edit("Round", |d| d.corner_radius = 8.0);
    rig.frames("rounded");
    assert!(dashes(&rig).len() > 10, "it did not move");

    // The same id and box in another capture.
    let mut other = first.clone();
    let pixels = image::RgbaImage::from_pixel(100, 100, image::Rgba([9, 9, 9, 255]));
    if let peekture_doc::ObjectKind::Image { pixels: p, .. } =
        &mut other.get_mut(piece).unwrap().kind
    {
        *p = pixels.into();
    }
    let ed = rig.harness.state_mut().editor_mut();
    ed.open(other, None);
    ed.set_tool(Tool::Selection);
    ed.selected = Some(piece);
    rig.frames("another capture");
    assert!(dashes(&rig).is_empty());

    let ed = rig.harness.state_mut().editor_mut();
    ed.open(first, None);
    ed.set_tool(Tool::Selection);
    ed.selected = Some(piece);
    rig.frames("the piece again");
    assert!(dashes(&rig).len() > 10);
    drag_doc(&mut rig, (204.0, 104.0), (212.0, 112.0));
    let boxes = object_boxes(&mut rig);
    assert_eq!(boxes, [[204.0, 104.0, 212.0, 112.0]], "a new selection");
}

/// With a text box open, rounding the corners ends the typing: Ctrl+Z is for
/// the corners then.
#[test]
fn rounding_the_corners_ends_typing() {
    for slider in [false, true] {
        let mut rig = Rig::new(&format!("corner-typing-{slider}"), false, 1.0);
        let ctx = rig.harness.ctx.clone();
        let app = rig.harness.state_mut();
        let size = json!({ "width": 400, "height": 300 });
        app.run(&ctx, "file.newImage", &size).unwrap();
        app.editor_mut().set_tool(Tool::Text);
        rig.frames("open");
        if slider {
            rig.harness.get_by_label("Effects").click();
            rig.frames("Effects");
        }
        let kind = peekture_doc::ObjectKind::Text {
            rect: peekture_doc::Rect::from_xywh(60.0, 100.0, 140.0, 60.0),
            text: "Hello".into(),
        };
        let ed = rig.harness.state_mut().editor_mut();
        let id = ed
            .tab_mut()
            .unwrap()
            .doc
            .add(kind, Tool::Text.default_style());
        ed.select_only(id);
        ed.begin_text_edit(id);
        rig.frames("typing");
        let typing = |rig: &Rig| rig.harness.state().editor().text_edit.is_some();
        assert!(typing(&rig), "{slider}");
        let (at, by) = if slider {
            let corners = rig.harness.get_all_by_label("Corners").last();
            let row = corners.unwrap().rect().left_center();
            (row + egui::vec2(7.0, 0.0), 30.0)
        } else {
            let diamond = rig.harness.get_by_label("Corner radius").rect();
            (diamond.center(), -30.0)
        };
        drag_screen(&mut rig, at, at + egui::vec2(by, 0.0), 0);
        assert!(!typing(&rig), "{slider}");
        assert!(shown(&mut rig).corner_radius > 10.0, "{slider}");
        let ctrl = egui::Modifiers::COMMAND;
        rig.harness.key_press_modifiers(ctrl, egui::Key::Z);
        rig.frames("undo");
        let now = shown(&mut rig);
        assert_eq!((now.corner_radius, now.objects.len()), (0.0, 1), "{slider}");
    }
}

/// A number typed into the box of a slider is one undo step, not one a digit.
#[test]
fn a_typed_number_is_one_step() {
    let mut rig = Rig::new("typed-number", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let app = rig.harness.state_mut();
    let size = json!({ "width": 400, "height": 300 });
    app.run(&ctx, "file.newImage", &size).unwrap();
    rig.frames("open");
    rig.harness.get_by_label("Effects").click();
    rig.frames("Effects");
    let row = rig.harness.get_all_by_label("Corners").last();
    let at = row.unwrap().rect().right_center() + egui::vec2(24.0, 0.0);
    click_at(&mut rig, at);
    for digit in ["5", "0"] {
        rig.harness.event(egui::Event::Text(digit.into()));
        rig.frames("typed");
    }
    rig.harness.key_press(egui::Key::Enter);
    rig.frames("Enter");
    assert_eq!(shown(&mut rig).corner_radius, 50.0);
    let ctrl = egui::Modifiers::COMMAND;
    rig.harness.key_press_modifiers(ctrl, egui::Key::Z);
    rig.frames("undo");
    assert_eq!(shown(&mut rig).corner_radius, 0.0);
}

/// At radius 0 too: the diamond dragged to the corner of an unrounded image
/// goes back with Ctrl+Z or the Undo button, and a rounding undone leaves it
/// where it was before.
#[test]
fn undo_takes_the_diamond_back_from_the_corner() {
    let mut rig = Rig::new("diamond-undo", false, 1.0);
    let ctx = rig.harness.ctx.clone();
    let app = rig.harness.state_mut();
    let size = json!({ "width": 400, "height": 300 });
    app.run(&ctx, "file.newImage", &size).unwrap();
    rig.frames("open");
    let diamond = |rig: &Rig| rig.harness.get_by_label("Corner radius").rect().center();
    let state = |rig: &mut Rig| (shown(rig).corner_radius, diamond(rig).x);
    let drag = |rig: &mut Rig, by: f32| {
        let at = diamond(rig);
        drag_screen(rig, at, at + egui::vec2(by, 0.0), 0);
    };
    let key = |rig: &mut Rig, key| {
        rig.harness
            .key_press_modifiers(egui::Modifiers::COMMAND, key);
        rig.frames("key");
    };
    let rest = state(&mut rig);
    drag(&mut rig, 40.0);
    let corner = state(&mut rig);
    assert!(corner.0 == 0.0 && corner.1 > rest.1 + 5.0, "{corner:?}");
    rig.harness.get_by_label("Undo").click();
    rig.frames("Undo");
    assert_eq!(state(&mut rig), rest, "the button");

    // Put there, rounded, and back to 0: each is taken back in turn.
    let mut was = vec![rest];
    for by in [40.0, -50.0, 90.0] {
        drag(&mut rig, by);
        let now = state(&mut rig);
        assert_ne!(now, was[was.len() - 1]);
        was.push(now);
    }
    assert_eq!((was[1], was[2].0), (was[3], 50.0));
    for before in was.iter().rev().skip(1) {
        key(&mut rig, egui::Key::Z);
        assert_eq!(state(&mut rig), *before, "{was:?}");
    }
    key(&mut rig, egui::Key::Y);
    key(&mut rig, egui::Key::Y);
    assert_eq!(state(&mut rig), was[3], "redone");

    // Rounded from its resting place, it goes back there.
    let app = rig.harness.state_mut();
    app.run(&ctx, "file.newImage", &size).unwrap();
    rig.frames("open");
    drag(&mut rig, -40.0);
    drag(&mut rig, 90.0);
    key(&mut rig, egui::Key::Z);
    key(&mut rig, egui::Key::Z);
    assert_eq!(state(&mut rig), rest);

    // Rounded, back to 0, rounded again: undone, it is on the corner again.
    // Reverted, it is at rest.
    for by in [-40.0, 90.0, -50.0] {
        drag(&mut rig, by);
    }
    key(&mut rig, egui::Key::Z);
    assert_eq!(state(&mut rig), corner);
    let app = rig.harness.state_mut();
    app.run(&ctx, "edit.revert", &json!({})).unwrap();
    rig.frames("reverted");
    assert_eq!(state(&mut rig), rest, "reverted");

    // Rounded with the slider of the Effects panel and back.
    drag(&mut rig, 40.0);
    let ed = rig.harness.state_mut().editor_mut();
    ed.edit("Colour", |d| d.canvas_color = peekture_doc::Color::BLACK);
    for radius in [50.0, 0.0] {
        let ed = rig.harness.state_mut().editor_mut();
        ed.begin_style_edit();
        let t = ed.tab_mut().unwrap();
        t.doc.corner_radius = radius;
        t.previewed();
        ed.end_style_edit();
        rig.frames("slider");
    }
    assert_eq!(state(&mut rig), corner);
    for (k, radius) in [
        (egui::Key::Z, 50.0),
        (egui::Key::Z, 0.0),
        (egui::Key::Y, 50.0),
        (egui::Key::Y, 0.0),
    ] {
        key(&mut rig, k);
        let now = state(&mut rig);
        assert!(
            now.0 == radius && (radius > 0.0 || now == corner),
            "{now:?}"
        );
    }
}

/// The diamond put on the corner is taken back only where it is seen, and not
/// before the text being typed: Undo seemed to do nothing.
#[test]
fn undo_leaves_a_hidden_diamond_and_goes_to_the_typing_first() {
    use peekture_doc::{ObjectKind, Rect};
    for typing in [false, true] {
        let mut rig = Rig::new(&format!("diamond-hidden-{typing}"), false, 1.0);
        let ctx = rig.harness.ctx.clone();
        let app = rig.harness.state_mut();
        let size = json!({ "width": 400, "height": 300 });
        app.run(&ctx, "file.newImage", &size).unwrap();
        let ed = rig.harness.state_mut().editor_mut();
        let kind = ObjectKind::Text {
            rect: Rect::from_xywh(60.0, 100.0, 140.0, 60.0),
            text: "Hello".into(),
        };
        let mut id = 0;
        ed.edit("Text", |d| id = d.add(kind, Tool::Text.default_style()));
        rig.frames("open");
        let at = rig.harness.get_by_label("Corner radius").rect().center();
        drag_screen(&mut rig, at, at + egui::vec2(40.0, 0.0), 0);
        let ed = rig.harness.state_mut().editor_mut();
        assert_eq!(ed.undoes_first(), Some("Round Corners"));
        if typing {
            ed.select_only(id);
            ed.begin_text_edit(id);
        } else {
            ed.set_tool(Tool::Crop);
        }
        rig.frames("covered");
        assert_eq!(rig.harness.state().editor().undoes_first(), None);
        rig.harness.get_by_label("Undo").click();
        rig.frames("Undo");
        assert_eq!(
            object_boxes(&mut rig).len(),
            0,
            "{typing}: the step was undone"
        );
        assert!(rig.harness.state().editor().text_edit.is_none());
    }
}

/// Presses at the first point and moves through the others.
fn drag_through(rig: &mut Rig, points: &[(f32, f32)]) {
    let at: Vec<_> = points.iter().map(|(x, y)| screen_at(rig, *x, *y)).collect();
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let first = *at.first().unwrap();
    rig.harness.hover_at(first);
    rig.harness.step();
    rig.harness.event(button(first, true));
    for p in &at {
        rig.harness.hover_at(*p);
        rig.harness.step();
    }
    rig.harness.event(button(*at.last().unwrap(), false));
    rig.frames("drawn");
}

/// Shift makes a circle, Ctrl grows it from its centre, a click selects
/// nothing and Escape drops what is being drawn.
#[test]
fn the_modifiers_of_a_drawn_shape_work_for_a_selection() {
    let (mut rig, was) = selection_rig("selection-modifiers");
    rig.harness.get_by_label("Ellipse").click();
    rig.frames("Ellipse");
    for (mods, area) in [
        (egui::Modifiers::SHIFT, [200.0, 100.0, 260.0, 160.0]),
        (egui::Modifiers::COMMAND, [140.0, 80.0, 260.0, 120.0]),
    ] {
        drag_doc_holding(&mut rig, mods, (200.0, 100.0), (260.0, 120.0));
        assert_eq!(object_boxes(&mut rig), [area], "{mods:?}");
        rig.harness.state_mut().editor_mut().undo();
        rig.escape();
    }
    let keys = [(egui::Modifiers::NONE, egui::Key::Escape)];
    for shape in ["Rectangle", "Ellipse", "Freehand"] {
        rig.harness.get_by_label(shape).click();
        rig.frames(shape);
        click_doc(&mut rig, 250.0, 200.0);
        assert!(shown(&mut rig).same_as(&was), "{shape}: a click");
        drag_doc_pressing(&mut rig, (200.0, 100.0), (260.0, 160.0), &keys);
        assert!(shown(&mut rig).same_as(&was), "{shape}: Escape");
    }
}

/// Enter and a double-click close a polygon; Backspace takes back a corner,
/// Escape all; none of them does anything else meanwhile.
#[test]
fn a_polygon_is_closed_and_taken_back_with_keys() {
    use egui::Key;
    let (mut rig, was) = selection_rig("selection-polygon");
    rig.harness.get_by_label("Polygon").click();
    rig.frames("Polygon");
    let corners = |rig: &mut Rig, n: usize| {
        let all = [
            (200.0, 100.0),
            (300.0, 100.0),
            (300.0, 200.0),
            (120.0, 90.0),
        ];
        for (x, y) in &all[..n] {
            click_doc(rig, *x, *y);
        }
    };
    let press = |rig: &mut Rig, key: Key| {
        rig.harness.key_press(key);
        rig.frames("key");
    };
    // The fourth corner is taken back.
    corners(&mut rig, 4);
    press(&mut rig, Key::Backspace);
    press(&mut rig, Key::Enter);
    assert_eq!(object_boxes(&mut rig), [[200.0, 100.0, 300.0, 200.0]]);
    rig.harness.state_mut().editor_mut().undo();

    // Two corners make no area: it stays open for a third.
    corners(&mut rig, 2);
    press(&mut rig, Key::Enter);
    assert!(shown(&mut rig).same_as(&was));
    let at = screen_at(&mut rig, 300.0, 200.0);
    click_at(&mut rig, at);
    assert!(shown(&mut rig).same_as(&was), "one click");
    click_at(&mut rig, at);
    assert_eq!(object_boxes(&mut rig), [[200.0, 100.0, 300.0, 200.0]]);
    rig.harness.state_mut().editor_mut().undo();

    corners(&mut rig, 3);
    press(&mut rig, Key::Escape);
    press(&mut rig, Key::Enter);
    assert!(shown(&mut rig).same_as(&was), "Escape");
    // Ctrl+Z takes back a corner too, the last one with the shape, though
    // there is nothing in the history; an earlier edit stays.
    let undo = |rig: &mut Rig| {
        rig.harness
            .key_press_modifiers(egui::Modifiers::COMMAND, Key::Z);
        rig.frames("Ctrl+Z");
    };
    let ed = rig.harness.state_mut().editor_mut();
    assert!(!ed.tab().unwrap().history.can_undo());
    corners(&mut rig, 4);
    undo(&mut rig);
    press(&mut rig, Key::Enter);
    assert_eq!(object_boxes(&mut rig), [[200.0, 100.0, 300.0, 200.0]]);
    let lifted = shown(&mut rig);
    rig.escape();
    let tool = json!({ "tool": "Selection" });
    let ctx = rig.harness.ctx.clone();
    let app = rig.harness.state_mut();
    app.run(&ctx, "tool.select", &tool).unwrap();
    rig.frames("again");
    for (x, y) in [(350.0, 220.0), (380.0, 220.0)] {
        click_doc(&mut rig, x, y);
    }
    for open in [true, false] {
        undo(&mut rig);
        let ed = rig.harness.state_mut().editor_mut();
        assert_eq!(ed.selecting.polygon_open(), open);
        assert!(shown(&mut rig).same_as(&lifted));
    }
    undo(&mut rig);
    assert!(shown(&mut rig).same_as(&was), "then the selection");

    // A line has no area: said, not silent.
    for x in [200.0, 250.0, 300.0] {
        click_doc(&mut rig, x, 100.0);
    }
    rig.harness.state_mut().editor_mut().status = None;
    press(&mut rig, Key::Enter);
    assert!(shown(&mut rig).same_as(&was));
    let said = rig.harness.state_mut().editor_mut().status.take();
    assert!(said.unwrap().0.contains("no whole pixel"));

    // All corners taken back one by one: the next key is for the image.
    corners(&mut rig, 1);
    press(&mut rig, Key::Backspace);
    let ed = rig.harness.state_mut().editor_mut();
    assert!(!ed.selecting.polygon_open());
}

/// Another tool, another capture or a command ends a polygon being drawn;
/// what lies under a corner is not picked up meanwhile.
#[test]
fn an_unfinished_polygon_is_dropped() {
    use egui::{Key, Modifiers};
    let (mut rig, _) = selection_rig("selection-dropped");
    let line = json!({
        "kind": { "Line": { "a": { "x": 200, "y": 200 }, "b": { "x": 300, "y": 200 } } },
    });
    let ed = rig.harness.state_mut().editor_mut();
    ed.run("object.add", &line).unwrap();
    let rect = json!({ "min": { "x": 10, "y": 200 }, "max": { "x": 90, "y": 250 } });
    let text = json!({ "kind": { "Text": { "rect": rect, "text": "Hi" } } });
    ed.run("object.add", &text).unwrap();
    ed.clear_selection();
    ed.set_tool(Tool::Selection);
    let with_objects = shown(&mut rig);
    rig.frames("line");
    rig.harness.get_by_label("Polygon").click();
    rig.frames("Polygon");
    let open = |rig: &mut Rig| {
        for (x, y) in [(200.0, 100.0), (300.0, 100.0), (250.0, 200.0)] {
            click_doc(rig, x, y);
        }
        let ed = rig.harness.state_mut().editor_mut();
        assert!(ed.selection().is_empty() && ed.selecting.polygon_open());
    };
    type End = fn(&mut Rig);
    let ends: [(&str, End); 5] = [
        ("a tool", |rig| {
            rig.harness.key_press(Key::V);
            rig.frames("V");
            assert_ne!(rig.harness.state_mut().editor_mut().tool, Tool::Selection);
        }),
        ("another shape", |rig| {
            rig.harness.get_by_label("Ellipse").click();
        }),
        ("another capture", |rig| {
            let ed = rig.harness.state_mut().editor_mut();
            ed.activate(0);
            ed.activate(1);
        }),
        ("another command", |rig| {
            rig.harness.key_press_modifiers(Modifiers::COMMAND, Key::Y);
            rig.frames("redo");
            rig.harness.state_mut().editor_mut().redo();
        }),
        ("typing", |rig| {
            // As Edit Text in the context menu does.
            let ed = rig.harness.state_mut().editor_mut();
            let id = ed.doc().unwrap().objects[1].id;
            ed.begin_text_edit(id);
        }),
    ];
    for (name, end) in ends {
        open(&mut rig);
        end(&mut rig);
        rig.frames(name);
        let ed = rig.harness.state_mut().editor_mut();
        assert!(!ed.selecting.polygon_open(), "{name}");
        ed.finish_interactions();
        ed.clear_selection();
        ed.set_tool(Tool::Selection);
        let doc = shown(&mut rig);
        assert!(doc.same_as(&with_objects), "{name}");
        rig.frames(name);
        rig.harness.get_by_label("Polygon").click();
        rig.frames("Polygon");
    }
}

/// With Snap to object a box drawn roughly round a button is as large as the
/// button, unless Alt is held; it is off at first.
#[test]
fn a_selection_snaps_to_a_button() {
    let (mut rig, _) = selection_rig("selection-snap");
    let drawn = |rig: &mut Rig, mods| {
        drag_doc_holding(rig, mods, (97.0, 76.0), (184.0, 123.0));
        let boxes = object_boxes(rig);
        rig.harness.state_mut().editor_mut().undo();
        rig.escape();
        boxes
    };
    let (none, alt) = (egui::Modifiers::NONE, egui::Modifiers::ALT);
    let rough = [[97.0, 76.0, 184.0, 123.0]];
    assert_eq!(drawn(&mut rig, none), rough);
    rig.harness.get_by_label("Snap to object").click();
    rig.frames("on");
    assert_eq!(drawn(&mut rig, none), [[100.0, 80.0, 180.0, 120.0]]);
    assert_eq!(drawn(&mut rig, alt), rough);
    // Not for shapes that are no box.
    let off = |rig: &Rig| {
        let snap = rig.harness.get_by_label("Snap to object");
        snap.accesskit_node().is_disabled()
    };
    for (shape, disabled) in [("Ellipse", false), ("Polygon", true), ("Freehand", true)] {
        rig.harness.get_by_label(shape).click();
        rig.frames(shape);
        assert_eq!(off(&rig), disabled, "{shape}");
    }
}

/// Auto Fill, chosen before or after the selection was drawn, continues what
/// is around it; still one undo step. A piece moved since is not filled anew.
/// The choices are kept in the settings.
#[test]
fn the_fill_changes_for_the_piece_just_lifted() {
    let (mut rig, was) = selection_rig("selection-fill");
    let hole = |rig: &mut Rig| shown(rig).base.get_pixel(140, 100).0;
    let over_the_button = ((90.0, 70.0), (190.0, 130.0));
    drag_doc(&mut rig, over_the_button.0, over_the_button.1);
    assert_eq!(hole(&mut rig), [0; 4]);
    for (label, expected) in [("Auto Fill", [240, 240, 240, 255]), ("Transparent", [0; 4])] {
        rig.harness.get_by_label(label).click();
        rig.frames(label);
        assert_eq!(hole(&mut rig), expected, "{label}");
        let ed = rig.harness.state_mut().editor_mut();
        assert_eq!(ed.selection().len(), 1, "{label}");
    }
    rig.harness.state_mut().editor_mut().undo();
    assert!(shown(&mut rig).same_as(&was), "one step");
    rig.escape();

    rig.harness.get_by_label("Auto Fill").click();
    rig.frames("Auto Fill");
    drag_doc(&mut rig, over_the_button.0, over_the_button.1);
    assert_eq!(hole(&mut rig), [240, 240, 240, 255]);
    drag_doc(&mut rig, (140.0, 100.0), (240.0, 200.0));
    rig.harness.get_by_label("Transparent").click();
    rig.frames("Transparent");
    assert_eq!(hole(&mut rig), [240, 240, 240, 255], "moved since");

    rig.harness.get_by_label("Auto Fill").click();
    rig.harness.get_by_label("Freehand").click();
    rig.frames("chosen");
    let kept = rig.harness.state_mut().settings_mut().selection;
    assert_eq!(kept.shape, peekture_engine::lift::SelectShape::Lasso);
    assert_eq!(kept.fill, peekture_engine::lift::LiftFill::AutoFill);
}

/// Without memory for it, a shape is not lifted; a polygon stays to try again.
#[test]
fn a_selection_without_room_changes_nothing() {
    let (mut rig, _) = selection_rig("selection-room");
    let ed = rig.harness.state_mut().editor_mut();
    let big = peekture_doc::Document::new(image::RgbaImage::new(5000, 4000));
    ed.open(big.clone(), None);
    ed.set_tool(Tool::Selection);
    rig.frames("big");
    rig.harness.state_mut().editor_mut().memory = || {
        Some(peekture_engine::memory::MemoryStatus {
            available: 1 << 20,
            physical: 1 << 20,
            total: 8 << 30,
        })
    };
    for shape in ["Rectangle", "Ellipse", "Freehand", "Polygon"] {
        rig.harness.get_by_label(shape).click();
        rig.frames(shape);
        let corners = [(1000.0, 1000.0), (3000.0, 1000.0), (3000.0, 3000.0)];
        if shape == "Polygon" {
            for (x, y) in corners {
                click_doc(&mut rig, x, y);
            }
            rig.harness.key_press(egui::Key::Enter);
            rig.frames("Enter");
        } else {
            drag_through(&mut rig, &corners);
        }
        assert!(shown(&mut rig).same_as(&big), "{shape}");
        let ed = rig.harness.state_mut().editor_mut();
        let (said, _) = ed.status.take().expect(shape);
        assert!(said.contains("memory"), "{shape}: {said}");
    }
    let ed = rig.harness.state_mut().editor_mut();
    assert!(ed.selecting.polygon_open());
}

/// An undo refused for want of memory, or asked about first, changes no
/// fill: the piece was lifted a second time, out of its own hole.
#[test]
fn the_fill_stays_when_undo_is_refused() {
    let (mut rig, _) = selection_rig("selection-refused");
    let picture = image::RgbaImage::from_fn(5000, 4000, |x, y| {
        image::Rgba([(x % 251) as u8, (y % 13) as u8, 0, 255])
    });
    let ed = rig.harness.state_mut().editor_mut();
    ed.open(peekture_doc::Document::new(picture), None);
    ed.set_tool(Tool::Selection);
    ed.tab_mut().unwrap().history =
        peekture_engine::History::with_budgets(200, peekture_engine::history::PIXEL_BUDGET, 0);
    ed.memory = || None;
    rig.frames("large");
    drag_doc(&mut rig, (1000.0, 1000.0), (3000.0, 3000.0));
    let lifted = shown(&mut rig);
    assert_eq!(lifted.objects.len(), 1);
    let ed = rig.harness.state_mut().editor_mut();
    ed.ask_if_slow = true;
    ed.memory = || {
        Some(peekture_engine::memory::MemoryStatus {
            available: 32 << 30,
            physical: 512 << 20,
            total: 8 << 30,
        })
    };
    rig.harness.get_by_label("Auto Fill").click();
    rig.frames("Auto Fill");
    assert!(shown(&mut rig).same_as(&lifted));
    let ed = rig.harness.state_mut().editor_mut();
    assert!(ed.pending_slow.is_none());
    assert!(ed.status.take().unwrap().0.contains("next selection"));
}

/// Snap to object sees what the user sees: an edge under a bar does not
/// attract.
#[test]
fn a_selection_does_not_snap_to_what_is_hidden() {
    let (mut rig, doc) = selection_rig("selection-hidden");
    let ed = rig.harness.state_mut().editor_mut();
    let mut doc = doc;
    let bar = peekture_doc::ObjectKind::Shape {
        rect: peekture_doc::Rect::from_xywh(60.0, 50.0, 160.0, 100.0),
    };
    let style = peekture_doc::Style {
        stroke: peekture_doc::Color::BLACK,
        fill: peekture_doc::Color::BLACK,
        shadow: false,
        ..Default::default()
    };
    doc.add(bar, style);
    ed.open(doc, None);
    ed.set_tool(Tool::Selection);
    rig.harness.state_mut().settings_mut().selection.snap = true;
    rig.frames("hidden");
    // From beside the bar over the button it hides.
    drag_doc(&mut rig, (230.0, 160.0), (97.0, 76.0));
    assert_eq!(object_boxes(&mut rig), [[97.0, 76.0, 230.0, 160.0]]);
}

/// Select All shows dark dashes round the image that move.
#[test]
fn the_dashes_round_the_whole_image_move() {
    use egui::epaint::Shape;
    let mut rig = Rig::new("whole-dashes", false, 1.0);
    let dashes = |rig: &Rig| {
        let shapes = rig.harness.output().shapes.iter();
        let dark = egui::Color32::from_gray(40);
        let ends = shapes.filter_map(|s| match &s.shape {
            Shape::LineSegment { points, stroke } if stroke.color == dark => Some(*points),
            _ => None,
        });
        ends.collect::<Vec<_>>()
    };
    assert!(dashes(&rig).is_empty());
    rig.harness.state_mut().editor_mut().select_all();
    rig.frames("all selected");
    let was = dashes(&rig);
    assert!(was.len() > 100, "{}", was.len());
    rig.harness.step();
    assert!(dashes(&rig) != was, "they stand still");
    // The next picture is asked for: nothing else moves them.
    let windows = &rig.harness.output().viewport_output;
    let soon = std::time::Duration::from_millis(100);
    assert!(windows.values().any(|w| w.repaint_delay < soon));
}

/// Snap to object and both buttons of the Background fill are in the middle of
/// the side panel, and no text says how to drag.
#[test]
fn the_selection_options_are_centred() {
    let (mut rig, _) = selection_rig("selection-centred");
    rig.frames("panel");
    let middle = |rig: &Rig, label: &str| rig.harness.get_by_label(label).rect().center().x;
    let panel = middle(&rig, "Background fill");
    assert!((middle(&rig, "Snap to object") - panel).abs() <= 1.5);
    let left = rig.harness.get_by_label("Transparent").rect();
    let right = rig.harness.get_by_label("Auto Fill").rect();
    assert_eq!(left.center().y, right.center().y);
    let both = (left.left() + right.right()) / 2.0;
    assert!((both - panel).abs() <= 1.5, "{both} {panel}");
    // Equally wide, and together almost as wide as the panel.
    assert!((left.width() - right.width()).abs() < 0.1);
    let edge = rig.harness.ctx.content_rect().right();
    assert!(edge - right.right() < 24.0, "{right:?}");
    assert!(
        rig.harness
            .query_by_label_contains("Drag to select")
            .is_none()
    );
    rig.harness.get_by_label("Polygon").click();
    rig.frames("polygon");
    assert!(
        rig.harness
            .query_by_label_contains("Click the corners")
            .is_some()
    );
}

/// The icon of an effect that is on lies on the accent colour, in its row.
#[test]
fn the_effects_show_which_are_on() {
    let mut rig = Rig::new("effect-icons", false, 1.0);
    rig.harness.get_by_label("Effects").click();
    rig.frames("panel");
    let accent = peekture_ui::theme::Palette::get(&rig.harness.ctx).accent;
    let tiles = |rig: &Rig| {
        let shapes = &rig.harness.output().shapes;
        let tiles = shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.fill == accent && r.rect.size() == egui::vec2(24.0, 24.0) => {
                Some(r.rect)
            }
            _ => None,
        });
        tiles.collect::<Vec<_>>()
    };
    assert!(tiles(&rig).is_empty());
    let ed = rig.harness.state_mut().editor_mut();
    ed.edit("Effect", |d| {
        d.effects.push(peekture_doc::Effect::Grayscale)
    });
    rig.frames("on");
    let row = rig.harness.get_by_label("Filters").rect();
    let [tile] = tiles(&rig)[..] else {
        panic!("{:?}", tiles(&rig));
    };
    assert!(row.contains_rect(tile), "{row:?} {tile:?}");
}

fn spotlight_style(rig: &mut Rig) -> peekture_doc::Style {
    let settings = rig.harness.state_mut().settings_mut();
    settings.style_for(Tool::Spotlight)
}

/// A tile of the side panel: the toolbar on its left has a Shape too.
fn panel_tile(rig: &Rig, label: &str) -> egui::Rect {
    let all = rig.harness.query_all_by_label(label).map(|n| n.rect());
    all.max_by(|a, b| a.left().total_cmp(&b.left())).unwrap()
}

#[test]
fn the_spotlight_panel_has_no_theme_and_dims_at_least_a_little() {
    let (mut rig, _) = selection_rig("spotlight-panel");
    rig.harness
        .state_mut()
        .editor_mut()
        .set_tool(Tool::Spotlight);
    rig.frames("spotlight");
    assert!(rig.harness.query_by_label("Theme:").is_none());
    assert!(panel_tile(&rig, "Outline").left() < panel_tile(&rig, "Shape").left());
    let slider = |rig: &Rig| {
        let role = egui::accesskit::Role::Slider;
        rig.harness.get_by_role_and_label(role, "Dim").rect()
    };
    let at = slider(&rig).left_center() + egui::vec2(2.0, 0.0);
    click_at(&mut rig, at);
    rig.frames("least");
    assert_eq!(spotlight_style(&mut rig).dim, 0.05);

    // One saved without any stays as it is until it is changed.
    let ed = rig.harness.state_mut().editor_mut();
    let rect = json!({ "min": { "x": 50, "y": 50 }, "max": { "x": 150, "y": 150 } });
    let add = json!({ "kind": { "Spotlight": { "rect": rect } }, "style": { "dim": 0.0 } });
    ed.run("object.add", &add).unwrap();
    let id = ed.doc().unwrap().objects.first().unwrap().id;
    ed.select_only(id);
    rig.frames("selected");
    assert_eq!(shown(&mut rig).objects[0].style.dim, 0.0);
}

/// Clicked corner by corner, as a selection is; beyond the image a corner
/// comes back to its border, or the canvas would grow around it.
#[test]
fn a_spotlight_polygon_stays_on_the_image() {
    use egui::Key;
    use peekture_doc::{Object, ObjectKind, ShapeKind};
    let (mut rig, was) = selection_rig("spotlight-polygon");
    let ed = rig.harness.state_mut().editor_mut();
    ed.set_tool(Tool::Spotlight);
    rig.frames("spotlight");
    let at = panel_tile(&rig, "Shape").center();
    click_at(&mut rig, at);
    rig.frames("shapes");
    rig.harness.get_by_label("Polygon").click();
    rig.frames("polygon");
    assert_eq!(spotlight_style(&mut rig).shape, ShapeKind::Polygon);

    let corners = [(200.0, 100.0), (410.0, 100.0), (200.0, 200.0)];
    let draw = |rig: &mut Rig| {
        for (x, y) in corners {
            click_doc(rig, x, y);
        }
        let ed = rig.harness.state_mut().editor_mut();
        assert!(ed.selecting.polygon_open());
        assert!(ed.doc().unwrap().same_as(&was));
    };
    draw(&mut rig);
    click_doc(&mut rig, 200.0, 100.0);
    rig.frames("closed");
    let doc = shown(&mut rig);
    assert_eq!((doc.width(), doc.height()), (400, 300));
    let [o] = &doc.objects[..] else {
        panic!("{:?}", doc.objects);
    };
    let ObjectKind::Spotlight { rect, corners } = &o.kind else {
        panic!("{o:?}");
    };
    let drawn = Object::polygon_corners(*rect, corners);
    for (c, (x, y)) in drawn
        .iter()
        .zip([(200.0, 100.0), (400.0, 100.0), (200.0, 200.0)])
    {
        assert!((c.x - x).abs() < 1.0 && (c.y - y).abs() < 1.0, "{drawn:?}");
    }
    assert_eq!(o.style.shape, ShapeKind::Polygon);
    let ed = rig.harness.state_mut().editor_mut();
    assert!(!ed.selecting.polygon_open() && ed.selection().is_empty());
    // A click on its outline picks it.
    let id = o.id;
    click_doc(&mut rig, 250.0, 100.0);
    let ed = rig.harness.state_mut().editor_mut();
    assert_eq!(
        (ed.selected, ed.selecting.polygon_open()),
        (Some(id), false)
    );
    ed.undo();
    ed.clear_selection();
    rig.frames("undone");
    assert!(shown(&mut rig).same_as(&was));

    // Three corners in a line hold nothing.
    for x in [100.0, 200.0, 300.0] {
        click_doc(&mut rig, x, 150.0);
    }
    rig.harness.key_press(Key::Enter);
    rig.frames("flat");
    assert!(shown(&mut rig).same_as(&was));

    // Another shape chosen in the panel drops the corners.
    draw(&mut rig);
    let at = panel_tile(&rig, "Shape").center();
    click_at(&mut rig, at);
    rig.frames("shapes");
    rig.harness.get_by_label("Ellipse").click();
    rig.frames("ellipse");
    let ed = rig.harness.state_mut().editor_mut();
    assert!(!ed.selecting.polygon_open());
    assert!(ed.doc().unwrap().same_as(&was));
}

/// Its first press closes the shape. The second began another polygon there,
/// and beside the piece just lifted it dropped that too.
#[test]
fn a_double_click_on_the_first_corner_only_closes() {
    use egui::Key;
    let (mut rig, _) = selection_rig("polygon-double-click");
    for tool in [Tool::Selection, Tool::Spotlight] {
        let settings = rig.harness.state_mut().settings_mut();
        settings.selection.shape = peekture_engine::lift::SelectShape::Polygon;
        let mut style = settings.style_for(Tool::Spotlight);
        style.shape = peekture_doc::ShapeKind::Polygon;
        settings.tool_styles.insert(Tool::Spotlight, style);
        rig.harness.state_mut().editor_mut().set_tool(tool);
        rig.frames("tool");
        for (x, y) in [(200.0, 100.0), (300.0, 100.0), (200.0, 200.0)] {
            click_doc(&mut rig, x, y);
        }
        let at = screen_at(&mut rig, 200.0, 100.0) - egui::vec2(3.0, 3.0);
        rig.harness.hover_at(at);
        rig.harness.step();
        for (i, pressed) in [true, false, true, false].into_iter().enumerate() {
            rig.harness.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            // The release and the second press in one frame: a quick hand.
            if i != 1 {
                rig.harness.step();
            }
        }
        let ed = rig.harness.state_mut().editor_mut();
        assert!(!ed.selecting.polygon_open(), "{tool:?}");
        assert_eq!(ed.selected.is_some(), tool == Tool::Selection);
        assert_eq!(ed.doc().unwrap().objects.len(), 1);
        // Later, a press there begins the next one.
        rig.harness.key_press(Key::Escape);
        for _ in 0..8 {
            rig.harness.step();
        }
        click_doc(&mut rig, 190.0, 90.0);
        let ed = rig.harness.state_mut().editor_mut();
        assert!(ed.selecting.polygon_open(), "{tool:?}");
        ed.selecting.drop_polygon();
        ed.undo();
        ed.clear_selection();
        rig.frames("undone");
    }
}
