// Test code: unwrap and panic are how a test fails.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The whole window, frame by frame: every menu, every tool's properties and
//! every dialog draws in both themes at 100 % and 150 % without a caught
//! panic ("… failed (…)" in the status bar) or an escaped one.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;
use snapcraft_engine::Tool;
use snapcraft_ui::theme::ThemeChoice;
use snapcraft_ui::{Paths, SnapCraftApp, catalogue};
use std::path::PathBuf;

struct Rig {
    harness: Harness<'static, SnapCraftApp>,
    data: PathBuf,
}

impl Rig {
    fn new(name: &str, dark: bool, scale: f32) -> Self {
        let data =
            std::env::temp_dir().join(format!("snapcraft-smoke-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let paths = Paths {
            root: data.clone(),
            portable: true,
        };
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1360.0, 860.0))
            .with_pixels_per_point(scale)
            .build_eframe(|cc| SnapCraftApp::with_paths(cc, None, Vec::new(), paths));
        // No file pickers or Explorer windows on the desktop running the tests.
        harness.state_mut().disable_native_ui();
        let s = harness.state_mut().settings_mut();
        s.show_capture_window_on_start = false;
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
    for scale in [1.0, 1.5] {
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
fn the_corner_diamond_follows_the_pointer_past_the_corner() {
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
    rig.harness.hover_at(start);
    rig.harness.step();
    rig.harness.event(button(start, true));
    rig.harness.step();
    // Out past the image's right edge: it stays under the pointer.
    for dx in [20.0, 60.0, 100.0] {
        rig.harness.hover_at(start + egui::vec2(dx, 0.0));
        rig.harness.step();
    }
    let held = span(&rig, "Corner radius").unwrap();
    let x = ((held.0 + held.1) / 2.0) as f32;
    assert!(
        (x - (start.x + 100.0)).abs() < 2.0,
        "diamond at {x}, pointer at {}",
        start.x + 100.0
    );
    // Back inward: it rounds by as much as it moved past its resting place.
    rig.harness.hover_at(start - egui::vec2(40.0, 0.0));
    rig.harness.step();
    rig.harness
        .event(button(start - egui::vec2(40.0, 0.0), false));
    rig.frames("released");
    let r = rig
        .harness
        .state_mut()
        .editor_mut()
        .doc()
        .unwrap()
        .corner_radius;
    assert!((r - 40.0).abs() <= 1.0, "radius {r}");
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
    use snapcraft_ui::settings::{CaptureMode, CaptureOptions, ShareTarget};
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
