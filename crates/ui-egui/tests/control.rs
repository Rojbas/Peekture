// Test code: unwrap and panic are how a test fails.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! The control channel end to end, through an in-process channel instead of
//! TCP: requests reach the app, commands run, files stay inside the roots.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use peekture_ui::{ControlReply, ControlRequest, Paths, PeektureApp};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};

struct Rig {
    harness: Harness<'static, PeektureApp>,
    tx: Sender<ControlRequest>,
    data: PathBuf,
}

impl Rig {
    fn new(name: &str) -> Self {
        let data =
            std::env::temp_dir().join(format!("peekture-control-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let paths = Paths {
            root: data.clone(),
            portable: true,
        };
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1200.0, 800.0))
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths));
        // No file pickers or Explorer windows on the desktop running the tests.
        harness.state_mut().disable_native_ui();
        let (tx, rx) = channel();
        harness.state_mut().enable_control(rx, Vec::new());
        harness.run();
        Rig { harness, tx, data }
    }

    fn call(&mut self, method: &str, params: Value) -> ControlReply {
        let (reply, answer) = channel();
        self.tx
            .send(ControlRequest {
                method: method.into(),
                params,
                reply,
            })
            .unwrap();
        for _ in 0..20 {
            // kittest does not call eframe's raw_input_hook: do its work here.
            let ctx = self.harness.ctx.clone();
            let mut raw = egui::RawInput::default();
            self.harness.state_mut().control_input_hook(&ctx, &mut raw);
            for e in raw.events {
                self.harness.event(e);
            }
            self.harness.step();
            if let Ok(a) = answer.try_recv() {
                return a;
            }
        }
        panic!("no reply to {method}");
    }

    fn execute(&mut self, command: &str, params: Value) -> ControlReply {
        self.call(
            "app.execute",
            json!({ "command": command, "params": params }),
        )
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.data).ok();
    }
}

#[test]
fn execute_and_inspect() {
    let mut rig = Rig::new("exec");
    let commands = rig.call("app.commands", Value::Null).unwrap();
    let undo = commands
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "edit.undo")
        .unwrap();
    assert_eq!(undo["enabled"], false);

    rig.execute("file.newImage", json!({ "width": 300, "height": 200 }))
        .unwrap();
    rig.execute("image.rotate", json!({ "direction": "left" }))
        .unwrap();
    let state = rig.call("ui.inspect", Value::Null).unwrap();
    assert_eq!(state["view"], "editor");
    let tab = &state["tabs"][state["active"].as_u64().unwrap() as usize];
    assert_eq!(
        (tab["width"].clone(), tab["height"].clone()),
        (json!(200), json!(300))
    );
    assert_eq!(state["undo"], "Rotate Left");

    assert!(rig.execute("image.resize", json!({ "width": 0 })).is_err());
    // Long is fine, too many pixels is refused before anything is allocated.
    rig.execute("file.newImage", json!({ "width": 4, "height": 120_000 }))
        .unwrap();
    let err = rig
        .execute(
            "file.newImage",
            json!({ "width": 1_000_000, "height": 1_000_000 }),
        )
        .unwrap_err();
    assert!(err.contains("megapixels"), "{err}");
    assert!(rig.call("no.such.method", Value::Null).is_err());
    assert!(rig.execute("no.such.command", Value::Null).is_err());
}

#[test]
fn files_stay_inside_the_allowed_folders() {
    let mut rig = Rig::new("files");
    rig.execute("file.newImage", json!({ "width": 40, "height": 30 }))
        .unwrap();
    let inside = rig.data.join("automation").join("out.png");
    rig.execute("file.export", json!({ "path": inside }))
        .unwrap();
    assert!(inside.exists());

    let outside = std::env::temp_dir().join(format!("peekture-outside-{}.png", std::process::id()));
    let err = rig
        .execute("file.export", json!({ "path": outside }))
        .unwrap_err();
    assert!(err.contains("outside"), "{err}");
    assert!(!outside.exists());
    let sneaky = rig
        .data
        .join("automation")
        .join("..")
        .join("..")
        .join("x.png");
    assert!(
        rig.execute("file.saveAs", json!({ "path": sneaky }))
            .is_err()
    );
    assert!(
        rig.execute("file.open", json!({ "path": outside }))
            .is_err()
    );
    assert!(
        rig.execute("file.export", json!({ "path": "relative.png" }))
            .is_err()
    );
}

#[test]
fn every_command_survives_junk() {
    let mut rig = Rig::new("junk");
    // These reach the screen, the network (OCR models) or end the app.
    let skip = [
        "file.newCapture",
        "file.exit",
        "edit.grabText",
        "image.smartRedact",
        "image.redact",
    ];
    let junk = [
        json!(null),
        json!({}),
        json!({ "path": "", "index": 99, "width": -1, "percent": "x", "kind": 3 }),
        json!({ "path": 5, "index": -1, "height": 1e6, "command": {}, "discard": "no" }),
    ];
    let commands = rig.call("app.commands", Value::Null).unwrap();
    for c in commands.as_array().unwrap() {
        let id = c["id"].as_str().unwrap();
        if skip.contains(&id) {
            continue;
        }
        // Those of other commands are refused unread: its own, with junk in them.
        let names = peekture_engine::commands::param_names(c["params"].as_str().unwrap());
        let values = [json!(-1), json!(""), json!([{}]), json!(1e6)];
        let own = names
            .iter()
            .flat_map(|name| values.iter().map(move |v| json!({ *name: v })));
        for p in junk.iter().cloned().chain(own) {
            // With and without an image open: some commands just closed it.
            if rig.call("ui.inspect", Value::Null).unwrap()["tabs"]
                .as_array()
                .is_none_or(|t| t.is_empty())
            {
                rig.execute("file.newImage", json!({ "width": 60, "height": 40 }))
                    .unwrap();
            }
            if let Err(e) = rig.execute(id, p.clone()) {
                assert!(!e.contains("failed ("), "{id} {p}: {e}");
            }
        }
    }
}

#[test]
fn captures_left_by_a_crash_are_offered_and_recovered() {
    // A session that crashed: its folder has no fresh "alive" mark.
    let name = "recover";
    let data = std::env::temp_dir().join(format!("peekture-control-{name}-{}", std::process::id()));
    let old = data.join("recovery").join("1-1");
    std::fs::create_dir_all(&old).unwrap();
    let doc = peekture_doc::Document::new(image::RgbaImage::new(33, 22));
    peekture_io::save(&doc, &old.join("9.peekture")).unwrap();
    std::fs::write(
        old.join("9.json"),
        r#"{"title":"Login screen","path":null,"saved":"2026-10-23 14:05"}"#,
    )
    .unwrap();

    let mut rig = Rig::new(name);
    let state = rig.call("ui.inspect", Value::Null).unwrap();
    assert_eq!(state["dialog"], "recover", "{state}");
    assert!(
        rig.execute("file.recover", json!({ "discard": "yes" }))
            .is_err()
    );
    let done = rig.execute("file.recover", json!({})).unwrap();
    assert_eq!(done, json!({ "recovered": 1, "failed": 0 }));
    let state = rig.call("ui.inspect", Value::Null).unwrap();
    let tab = &state["tabs"][state["active"].as_u64().unwrap() as usize];
    assert_eq!(tab["width"], 33);
    assert_eq!(tab["dirty"], true);
    assert_eq!(tab["title"], "Login screen", "{tab}");
    // The old session goes once the reopened capture is safe in this one.
    let start = std::time::Instant::now();
    while old.exists() {
        assert!(start.elapsed().as_secs() < 10, "old session still there");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let err = rig.execute("file.recover", json!({})).unwrap_err();
    assert!(err.contains("nothing to recover"), "{err}");
}

/// Recover deleted a copy it could not open together with those it had
/// reopened. The next start does not ask about it again: it is in the menu.
#[test]
fn a_capture_that_cannot_be_recovered_is_kept_and_named() {
    let name = "recover-damaged";
    let data = std::env::temp_dir().join(format!("peekture-control-{name}-{}", std::process::id()));
    let old = data.join("recovery").join("1-1");
    std::fs::create_dir_all(&old).unwrap();
    let doc = peekture_doc::Document::new(image::RgbaImage::new(33, 22));
    peekture_io::save(&doc, &old.join("8.peekture")).unwrap();
    std::fs::write(old.join("9.peekture"), b"damaged").unwrap();
    std::fs::write(
        old.join("9.json"),
        r#"{"title":"Login screen","path":null,"saved":"2026-10-23 14:05"}"#,
    )
    .unwrap();

    let mut rig = Rig::new(name);
    let state = rig.call("ui.inspect", Value::Null).unwrap();
    assert_eq!(state["dialog"], "recover", "{state}");
    let done = rig.execute("file.recover", json!({})).unwrap();
    assert_eq!(done, json!({ "recovered": 1, "failed": 1 }));
    let start = std::time::Instant::now();
    while old.join("8.peekture").exists() {
        assert!(start.elapsed().as_secs() < 10, "the reopened one stays");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(old.join("9.peekture").exists());
    assert!(old.join("9.json").exists());

    // Named, over what else is there, and offered again.
    let done = rig.execute("file.recover", json!({})).unwrap();
    assert_eq!(done, json!({ "recovered": 0, "failed": 1 }));
    // The rig removes its folder.
    let aside = data.with_extension("aside");
    std::fs::rename(&old, &aside).unwrap();
    drop(rig);
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::rename(&aside, &old).unwrap();
    let mut rig = Rig::new(name);
    let state = rig.call("ui.inspect", Value::Null).unwrap();
    assert_eq!(state["dialog"], Value::Null, "{state}");
    rig.execute("file.recover", json!({})).unwrap();
    let state = rig.call("ui.inspect", Value::Null).unwrap();
    assert_eq!(state["dialog"], "message", "{state}");
    assert!(
        rig.harness
            .query_by_label_contains("“Login screen”")
            .is_some()
    );
}

#[test]
fn closing_with_unsaved_files_asks_first() {
    let mut rig = Rig::new("exit");
    let dir = rig.data.join("automation");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("shot.png");
    image::RgbaImage::new(20, 10).save(&file).unwrap();
    rig.execute("file.open", json!({ "path": file })).unwrap();
    rig.execute("image.rotate", json!({ "direction": "left" }))
        .unwrap();

    let close = |rig: &mut Rig| {
        rig.harness
            .input_mut()
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        rig.harness.step();
        rig.harness
            .input_mut()
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .clear();
    };
    close(&mut rig);
    let state = rig.call("ui.inspect", Value::Null).unwrap();
    assert_eq!(state["dialog"], "confirmExit", "{state}");
    assert!(
        rig.execute("file.exit", json!({ "discard": "yes" }))
            .is_err()
    );
    // The edit is still there, and the file untouched.
    assert_eq!(image::open(&file).unwrap().width(), 20);
}

#[test]
fn synthetic_keys_get_the_same_limits() {
    let mut rig = Rig::new("keys");
    let outside = std::env::temp_dir().join(format!("peekture-keep-{}.png", std::process::id()));
    image::RgbaImage::new(20, 10).save(&outside).unwrap();
    let doc = peekture_io::open(&outside).unwrap();
    rig.harness
        .state_mut()
        .editor_mut()
        .open(doc, Some(outside.clone()));
    rig.harness.run();
    // Ctrl+Del moves the capture's file to the Recycle Bin, and Ctrl+O
    // opens a native dialog: neither for synthetic input.
    rig.call("ui.key", json!({ "key": "Delete", "ctrl": true }))
        .unwrap();
    assert!(outside.exists());
    rig.call("ui.key", json!({ "key": "O", "ctrl": true }))
        .unwrap();
    let state = rig.call("ui.inspect", Value::Null).unwrap();
    assert!(
        state["status"]
            .as_str()
            .is_some_and(|s| s.contains("file dialog")),
        "{state}"
    );
    std::fs::remove_file(&outside).ok();
}
