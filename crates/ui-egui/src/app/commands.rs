//! App commands: what needs the app rather than one document (files, the
//! clipboard, captures, views, windows). Together with the engine's document
//! commands ([`peekture_engine::commands`]) they are everything a menu,
//! shortcut or toolbar button does: those call [`PeektureApp::invoke`],
//! scripts and agents call [`PeektureApp::run`] with JSON parameters.
//!
//! `run` never opens a native (blocking) dialog: a command that needs a file
//! name takes it as a parameter. `invoke` opens the command's dialog when it
//! has one, so the user can fill it in.

use super::{Dialog, PeektureApp};
use crate::editor::canvas;
use crate::editor::panels::RightTab;
use crate::editor::toolbar::MainView;
use crate::settings::CaptureMode;
use crate::theme::ThemeChoice;
use crate::updates::Install;
use egui::{Context, Key, KeyboardShortcut, Modifiers, ViewportCommand};
use peekture_engine::{CommandError, Tool, commands as doc_commands};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, CommandError>;
type Enabled = fn(&PeektureApp) -> std::result::Result<(), &'static str>;

/// Who runs a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Caller {
    /// The user, through a menu, shortcut, button or dialog.
    #[default]
    User,
    /// Another program, through the control channel.
    Control,
}

/// `path` resolved, if it lies inside one of `roots` (which are canonical).
/// A file that does not exist yet is judged by its folder.
pub fn within_roots(path: &Path, roots: &[PathBuf]) -> std::result::Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("“{}” is not an absolute path", path.display()));
    }
    let canonical = match path.canonicalize() {
        Ok(p) => p,
        Err(_) => {
            let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
                return Err(format!("“{}” is not a file path", path.display()));
            };
            dir.canonicalize()
                .map_err(|e| format!("“{}”: {e}", dir.display()))?
                .join(name)
        }
    };
    if roots.iter().any(|r| canonical.starts_with(r)) {
        Ok(canonical)
    } else {
        Err(format!(
            "“{}” is outside the folders the control channel may use (start Peekture with --control-root DIR to allow one)",
            path.display()
        ))
    }
}

impl PeektureApp {
    /// Whether what happens now comes from another program: a command sent
    /// over the control channel, or the synthetic clicks and keys it sends.
    pub(super) fn remote(&self) -> bool {
        self.caller == Caller::Control || self.synthetic_input()
    }

    /// Every helper that reads, writes, renames or deletes a file calls this
    /// first: a remote caller may only touch files inside the allowed folders.
    pub(super) fn guard_path(&self, path: &Path) -> std::result::Result<(), String> {
        if !self.remote() {
            return Ok(());
        }
        within_roots(path, &self.control_roots).map(drop)
    }

    /// Native file and message dialogs block the UI thread (and with it the
    /// control channel), and their choice is the user's: not for remote callers.
    pub(super) fn native_dialog_allowed(&mut self) -> bool {
        if self.remote() {
            self.editor
                .set_status("This needs a file dialog, which the control channel cannot open.");
            return false;
        }
        if !self.native_ui {
            self.editor
                .set_status("Native dialogs and windows are switched off.");
            return false;
        }
        true
    }
}

pub struct AppCommand {
    pub id: &'static str,
    pub label: &'static str,
    pub menu: &'static str,
    pub keys: &'static [&'static str],
    /// The only names it takes, as for a document command.
    pub params: &'static str,
    pub enabled: Enabled,
    /// Run with parameters; never opens a native dialog.
    pub run: fn(&mut PeektureApp, &Context, &Value) -> Result<Value>,
    /// What a menu item or shortcut does instead of `run`: ask for input.
    pub dialog: Option<fn(&mut PeektureApp, &Context)>,
}

pub(super) fn find(id: &str) -> Option<&'static AppCommand> {
    APP.iter().find(|c| c.id == id)
}

/// Commands whose keys arrive as clipboard events, not key presses; the
/// shortcut handler leaves them alone.
const CLIPBOARD_KEYS: &[&str] = &["edit.cut", "edit.copy", "edit.copyAll", "edit.paste"];

/// What acts on what is selected on the canvas, or changes it unseen: not from
/// a menu or a key while the Library hides it
/// (`the_capture_behind_the_library_is_not_cut_or_copied`,
/// `the_library_shows_no_drawing_tools`).
const ON_THE_CANVAS: &[&str] = &[
    "edit.undo",
    "edit.redo",
    "edit.revert",
    "edit.deselectAll",
    "file.rename",
    "file.moveToRecycleBin",
    "image.flatten",
    "image.flattenAll",
    "image.crop",
    "image.trim",
    "image.resize",
    "image.canvasSize",
    "image.rotate",
    "image.flipHorizontal",
    "image.flipVertical",
    "edit.cut",
    "edit.copy",
    "edit.duplicate",
    "edit.delete",
    "edit.selectAll",
];

/// Shortcuts that still work while typing in a text field.
const WHILE_TYPING: &[&str] = &[
    "file.open",
    "file.save",
    "file.saveAs",
    "file.newImage",
    "file.newFromClipboard",
    "file.close",
];

/// The dialog a document command opens from a menu.
fn doc_dialog(id: &str) -> Option<fn(&mut PeektureApp, &Context)> {
    Some(match id {
        "image.resize" => |app, _| {
            if let Some(t) = app.editor.tab() {
                let d = &t.doc;
                app.dialog = Some(Dialog::Resize {
                    tab: t.id,
                    w: d.width(),
                    h: d.height(),
                    keep: app.settings.keep_aspect_ratio,
                    ratio: d.width() as f32 / d.height().max(1) as f32,
                });
            }
        },
        "image.canvasSize" => |app, _| {
            app.dialog = app.editor.tab().map(|tab| Dialog::Canvas {
                tab: tab.id,
                l: 20,
                t: 20,
                r: 20,
                b: 20,
            })
        },
        "image.crop" => |app, _| canvas::select_tool(&mut app.editor, Tool::Crop),
        _ => return None,
    })
}

/// One entry of the combined catalogue.
pub struct Entry {
    pub id: &'static str,
    pub label: &'static str,
    pub menu: &'static str,
    pub keys: &'static [&'static str],
    pub params: &'static str,
    /// Invoking it from a menu opens a dialog.
    pub dialog: bool,
}

/// Every command, app commands first.
pub fn catalogue() -> Vec<Entry> {
    let app = APP.iter().map(|c| Entry {
        id: c.id,
        label: c.label,
        menu: c.menu,
        keys: c.keys,
        params: c.params,
        dialog: c.dialog.is_some(),
    });
    let doc = doc_commands::specs().iter().map(|c| Entry {
        id: c.id,
        label: c.label,
        menu: c.menu,
        keys: c.keys,
        params: c.params,
        dialog: doc_dialog(c.id).is_some(),
    });
    app.chain(doc).collect()
}

/// Parse "Ctrl+Shift+T" into egui shortcuts (some keys have two spellings).
pub fn parse_keys(s: &str) -> Vec<KeyboardShortcut> {
    let (mods, key) = match s.rsplit_once('+') {
        // "Ctrl++": the key is "+".
        Some((m, "")) => (m.strip_suffix('+').unwrap_or(m), "+"),
        Some((m, k)) => (m, k),
        None => ("", s),
    };
    let mut m = Modifiers::NONE;
    for part in mods.split('+').filter(|p| !p.is_empty()) {
        match part {
            "Ctrl" => m |= Modifiers::COMMAND,
            "Shift" => m |= Modifiers::SHIFT,
            "Alt" => m |= Modifiers::ALT,
            _ => return Vec::new(),
        }
    }
    let keys: &[Key] = match key {
        "+" => &[Key::Plus, Key::Equals],
        "-" => &[Key::Minus],
        "Del" => &[Key::Delete],
        _ => match Key::from_name(key) {
            Some(k) => return vec![KeyboardShortcut::new(m, k)],
            None => return Vec::new(),
        },
    };
    keys.iter().map(|k| KeyboardShortcut::new(m, *k)).collect()
}

impl PeektureApp {
    /// Run a command by id with JSON parameters, as a script or agent does.
    pub fn run(&mut self, ctx: &Context, id: &str, params: &Value) -> Result<Value> {
        self.run_as(ctx, id, params, Caller::User)
    }

    /// [`Self::run`] for `caller`: the control channel may only touch files
    /// inside its allowed folders.
    pub(super) fn run_as(
        &mut self,
        ctx: &Context,
        id: &str,
        params: &Value,
        caller: Caller,
    ) -> Result<Value> {
        let Some(c) = find(id) else {
            // What the user starts stops to ask before work that may slow the
            // computer down; the control channel goes ahead with a warning.
            self.editor.ask_if_slow = matches!(caller, Caller::User);
            let out = self.editor.run(id, params);
            self.editor.ask_if_slow = false;
            if let Some(work) = self.editor.pending_slow.take() {
                self.dialog = Some(super::Dialog::SlowWork(work));
            }
            return out;
        };
        doc_commands::check_params(params)?;
        doc_commands::check_names(params, c.params)?;
        (c.enabled)(self).map_err(CommandError::new)?;
        let outer = std::mem::replace(&mut self.caller, caller);
        // A panic is a bug: report it and keep the app (and every other
        // open capture) alive, with the capture shown and its undo history
        // as they were: an app command that edited and then panicked left
        // its change and its undo step (`a_panicking_app_command_leaves_the_capture_as_it_was`).
        let point = self.editor.guard_point();
        let out =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (c.run)(self, ctx, params)));
        self.caller = outer;
        out.unwrap_or_else(|payload| {
            self.editor
                .restore_after_panic(point, c.label, payload.as_ref());
            Err(CommandError::new(doc_commands::panic_message(
                c.label,
                payload.as_ref(),
            )))
        })
    }

    /// [`Self::run`] for a user action: failures go to the status bar.
    pub(super) fn run_reporting(&mut self, ctx: &Context, id: &str, params: &Value) {
        if let Err(e) = self.run(ctx, id, params) {
            self.editor.set_status(e.to_string());
        }
    }

    /// Why a command is unavailable right now, if it is.
    pub fn command_enabled(&mut self, id: &str) -> std::result::Result<(), &'static str> {
        if self.view == MainView::Library && ON_THE_CANVAS.contains(&id) {
            return Err("Show the capture in the Editor first.");
        }
        if let Some(c) = find(id) {
            return (c.enabled)(self);
        }
        let Some(spec) = doc_commands::find(id) else {
            return Err("Unknown command.");
        };
        if id == "edit.undo" && self.editor.undoes_first().is_some() {
            return Ok(());
        }
        let selection = self.editor.selection();
        let whole = self.editor.everything_selected();
        let Some(t) = self.editor.tab_mut() else {
            return Err("No image is open.");
        };
        let mut s = peekture_engine::Session::new(&mut t.doc, &mut t.history, selection);
        s.whole = whole;
        (spec.enabled)(&s)
    }

    /// Run a command as the user does from a menu, button or shortcut: open
    /// its dialog when it has one, report failures in the status bar.
    pub fn invoke(&mut self, ctx: &Context, id: &str) {
        if let Err(why) = self.command_enabled(id) {
            self.editor.set_status(why);
            return;
        }
        let dialog = find(id).map_or_else(|| doc_dialog(id), |c| c.dialog);
        if let Some(open) = dialog {
            open(self, ctx);
            return;
        }
        if let Err(e) = self.run(ctx, id, &Value::Null) {
            self.editor.set_status(e.to_string());
        }
    }

    /// A menu entry for command `id`: its label (or `label`), shortcut and
    /// enabled state. Clicking it invokes the command.
    pub(super) fn menu_command(&mut self, ui: &mut egui::Ui, id: &str, label: Option<&str>) {
        let Some(e) = catalogue().into_iter().find(|e| e.id == id) else {
            return;
        };
        let mut text = label.unwrap_or(e.label).to_owned();
        if let Some(k) = e.keys.first() {
            text = format!("{text}\t{k}");
        }
        let enabled = self.command_enabled(id);
        let resp = ui.add_enabled(enabled.is_ok(), crate::theme::menu_item(text));
        let resp = match enabled {
            Err(why) => resp.on_disabled_hover_text(why),
            Ok(()) => resp,
        };
        if resp.clicked() {
            let ctx = ui.ctx().clone();
            self.invoke(&ctx, id);
        }
    }

    /// A menu check box for an on/off command (`{"show":bool}`).
    pub(super) fn menu_toggle(&mut self, ui: &mut egui::Ui, id: &str, on: bool) {
        let Some(e) = catalogue().into_iter().find(|e| e.id == id) else {
            return;
        };
        let mut next = on;
        if crate::theme::checkbox(ui, &mut next, e.label).changed() {
            let ctx = ui.ctx().clone();
            self.run_reporting(&ctx, id, &serde_json::json!({ "show": next }));
        }
    }

    /// A menu radio button that runs `id` with `params` (`view.theme`).
    pub(super) fn menu_choice(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        params: Value,
        selected: bool,
        label: &str,
    ) {
        if crate::theme::radio(ui, selected, label).clicked() && !selected {
            let ctx = ui.ctx().clone();
            self.run_reporting(&ctx, id, &params);
        }
    }

    /// Keyboard shortcuts of every command.
    pub(super) fn command_shortcuts(&mut self, ctx: &Context, typing: bool) {
        // Keys without Ctrl belong to the focused button, slider or list.
        let focused = ctx.egui_wants_keyboard_input();
        let mut bound: Vec<(KeyboardShortcut, &'static str)> = catalogue()
            .iter()
            .filter(|e| !CLIPBOARD_KEYS.contains(&e.id))
            .filter(|e| !typing || WHILE_TYPING.contains(&e.id))
            .flat_map(|e| {
                e.keys
                    .iter()
                    .flat_map(|k| parse_keys(k))
                    .map(move |k| (k, e.id))
            })
            .filter(|(k, _)| !focused || k.modifiers.command)
            .collect();
        // A shortcut also matches with more modifiers held: try the ones
        // with the most modifiers first.
        bound.sort_by_key(|(k, _)| {
            std::cmp::Reverse(
                u8::from(k.modifiers.shift)
                    + u8::from(k.modifiers.alt)
                    + u8::from(k.modifiers.command),
            )
        });
        // The Library uses Ctrl+A, Delete, Enter and Esc for its own picks.
        let library_keys = [
            KeyboardShortcut::new(Modifiers::COMMAND, Key::A),
            KeyboardShortcut::new(Modifiers::NONE, Key::Delete),
            KeyboardShortcut::new(Modifiers::NONE, Key::Enter),
            KeyboardShortcut::new(Modifiers::NONE, Key::Escape),
        ];
        let in_library = self.view == super::MainView::Library;
        for (k, id) in bound {
            if in_library && library_keys.contains(&k) {
                continue;
            }
            if ctx.input_mut(|i| i.consume_shortcut(&k)) && self.command_enabled(id).is_ok() {
                self.invoke(ctx, id);
            }
        }
    }
}

// ------------------------------------------------------------ parameters

fn bad(msg: impl Into<String>) -> CommandError {
    CommandError::new(msg)
}

fn str_param<'v>(p: &'v Value, key: &str) -> Result<Option<&'v str>> {
    match p.get(key).filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(v) => v
            .as_str()
            .map(Some)
            .ok_or_else(|| bad(format!("“{key}” must be a string"))),
    }
}

fn path_param(p: &Value) -> Result<PathBuf> {
    str_param(p, "path")?
        .map(PathBuf::from)
        .ok_or_else(|| bad("missing “path”"))
}

fn discard_param(p: &Value) -> Result<Option<bool>> {
    match p.get("discard").filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(v) => v
            .as_bool()
            .map(Some)
            .ok_or_else(|| bad("“discard” must be true or false")),
    }
}

fn enum_param<T: serde::de::DeserializeOwned>(p: &Value, key: &str) -> Result<Option<T>> {
    match p.get(key).filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(v) => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| bad(format!("bad “{key}”: {e}"))),
    }
}

fn ok() -> Result<Value> {
    Ok(Value::Null)
}

// ---------------------------------------------------------- availability

fn always(_: &PeektureApp) -> std::result::Result<(), &'static str> {
    Ok(())
}

/// The side panel's Effects and Properties: not while cropping, when the
/// panel is empty (`cropping_leaves_the_side_panel_empty`).
fn not_cropping(app: &PeektureApp) -> std::result::Result<(), &'static str> {
    if app.editor.tool == Tool::Crop {
        return Err("Not while cropping: click Crop or Cancel first.");
    }
    Ok(())
}

fn has_doc(app: &PeektureApp) -> std::result::Result<(), &'static str> {
    match app.editor.active {
        Some(_) => Ok(()),
        None => Err("No image is open."),
    }
}

fn has_recovered(app: &PeektureApp) -> std::result::Result<(), &'static str> {
    match app.recovered.is_empty() {
        true => Err("There is nothing to recover."),
        false => Ok(()),
    }
}

fn has_file(app: &PeektureApp) -> std::result::Result<(), &'static str> {
    match app.editor.tab().map(|t| t.path.is_some()) {
        Some(true) => Ok(()),
        _ => Err("Only a capture that has been saved to a file can be moved to the Recycle Bin."),
    }
}

fn has_selection(app: &PeektureApp) -> std::result::Result<(), &'static str> {
    match app.editor.selected.is_some() || app.editor.everything_selected() {
        true => Ok(()),
        false => Err("Select one or more objects first."),
    }
}

// --------------------------------------------------------------- commands

fn new_image(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    let side = |k: &str| -> Result<u32> {
        match p.get(k).filter(|v| !v.is_null()) {
            None => {
                let [w, h] = app.settings.new_image_size;
                Ok(if k == "height" { h } else { w })
            }
            Some(v) => v
                .as_u64()
                .filter(|n| (1..=u64::from(doc_commands::MAX_SIDE)).contains(n))
                .map(|n| n as u32)
                .ok_or_else(|| bad(format!("“{k}” must be 1 to {}", doc_commands::MAX_SIDE))),
        }
    };
    let (w, h) = (side("width")?, side("height")?);
    let color = match str_param(p, "color")? {
        None => {
            let [r, g, b, a] = app.settings.new_image_color;
            egui::Color32::from_rgba_unmultiplied(r, g, b, a)
        }
        Some(s) => peekture_doc::Color::from_hex(s)
            .map(|c| {
                let [r, g, b, a] = c.to_array();
                egui::Color32::from_rgba_unmultiplied(r, g, b, a)
            })
            .ok_or_else(|| bad("“color” must be #RRGGBB or #RRGGBBAA"))?,
    };
    app.new_blank(w, h, color).map_err(bad)?;
    Ok(json!({ "width": w, "height": h }))
}

fn new_capture(app: &mut PeektureApp, ctx: &Context, p: &Value) -> Result<Value> {
    let mode: Option<CaptureMode> = enum_param(p, "mode")?;
    app.start_capture(ctx, mode);
    ok()
}

fn new_from_clipboard(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    match app.clipboard.image() {
        Some(img) => {
            PeektureApp::image_allowed(&img).map_err(bad)?;
            app.memory_problem(peekture_engine::memory::image_bytes(
                img.width().into(),
                img.height().into(),
            ))
            .map_err(bad)?;
            app.new_from_image(img, Some("Clipboard".into()));
            ok()
        }
        None => Err(bad("There is no image on the clipboard")),
    }
}

fn open(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    let path = path_param(p)?;
    app.open_file(&path).map_err(bad)?;
    ok()
}

fn recover(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    let discard = discard_param(p)?.unwrap_or(false);
    let (done, failed) = app.recover(discard).map_err(bad)?;
    Ok(json!({ "recovered": done, "failed": failed }))
}

fn save(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    let i = app.editor.active.ok_or_else(|| bad("No image is open."))?;
    match app.editor.tabs.get(i).and_then(|t| t.path.clone()) {
        Some(p) if app.is_library_path(&p) => app.save_to_library(i).map_err(bad)?,
        Some(p) if peekture_io::is_peekture(&p) => app.save_to(i, &p).map_err(bad)?,
        _ => {
            return Err(bad(
                "This capture has no file yet: use file.saveAs with a “path”.",
            ));
        }
    }
    ok()
}

fn save_as(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    let i = app.editor.active.ok_or_else(|| bad("No image is open."))?;
    let mut path = path_param(p)?;
    if !peekture_io::is_peekture(&path) {
        path = peekture_io::with_extension(&path, peekture_io::EXTENSION);
    }
    app.save_to(i, &path).map_err(bad)?;
    Ok(json!({ "path": path }))
}

fn export(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    let path = peekture_io::export_path(&path_param(p)?);
    app.export_to(&path).map_err(bad)?;
    Ok(json!({ "path": path }))
}

fn rename(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    let name = str_param(p, "name")?.ok_or_else(|| bad("missing “name”"))?;
    if let Some(problem) = super::rename_problem(name) {
        return Err(bad(problem));
    }
    app.rename_to(name.trim()).map_err(bad)?;
    ok()
}

fn duplicate(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.duplicate_document();
    ok()
}

fn recycle(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.move_to_recycle_bin().map_err(bad)?;
    ok()
}

fn import(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    let files: Vec<PathBuf> = enum_param::<Vec<String>>(p, "paths")?
        .ok_or_else(|| bad("missing “paths”"))?
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let (done, failed) = app.import_files(&files).map_err(bad)?;
    Ok(json!({ "imported": done, "failed": failed }))
}

fn close(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    let i = match p.get("index").filter(|v| !v.is_null()) {
        None => app.editor.active.ok_or_else(|| bad("No image is open."))?,
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n < app.editor.tabs.len())
            .ok_or_else(|| bad("“index” must be the number of an open capture"))?,
    };
    let discard = discard_param(p)?.unwrap_or(false);
    app.autosave(i);
    if app.has_unsaved_file(i) && !discard {
        return Err(bad(
            "The capture is not saved: save it first, or pass \"discard\": true.",
        ));
    }
    app.editor.close(i);
    ok()
}

fn switch_to(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    let i = p
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n < app.editor.tabs.len())
        .ok_or_else(|| bad("“index” must be the number of an open capture"))?;
    app.editor.activate(i);
    app.view = MainView::Editor;
    ok()
}

fn exit(app: &mut PeektureApp, ctx: &Context, p: &Value) -> Result<Value> {
    // With changes no file holds the window asks first, unless
    // the caller already chose to throw those changes away.
    if let Some(discard) = discard_param(p)? {
        app.exit_confirmed = discard;
    }
    ctx.send_viewport_cmd(ViewportCommand::Close);
    ok()
}

fn cut(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    if app.copy_selection() {
        app.editor.delete_selected();
    }
    ok()
}

fn copy(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.copy_selection();
    ok()
}

fn copy_all(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.copy_all();
    ok()
}

fn paste(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.paste();
    ok()
}

fn grab_text(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    canvas::select_tool(&mut app.editor, Tool::GrabText);
    ok()
}

fn preferences(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.dialog = Some(Dialog::Preferences(super::preferences::Prefs::of(
        &app.settings,
    )));
    ok()
}

fn select_tool(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    let tool: Tool = enum_param(p, "tool")?.ok_or_else(|| bad("missing “tool”"))?;
    if !tool.implemented() {
        return Err(bad(format!("{} is not available yet", tool.name())));
    }
    canvas::select_tool(&mut app.editor, tool);
    ok()
}

/// The Blur panel's button: Smart Redact at once, for all kinds and the custom
/// words of this session, with its panel in the side bar.
fn smart_redact(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    if app.editor.ocr.is_busy() {
        return Err(bad(crate::ocr_ui::ALREADY));
    }
    canvas::select_tool(&mut app.editor, Tool::Blur);
    app.right_tab = RightTab::Properties;
    app.view = MainView::Editor;
    app.settings.show_side_panel = true;
    let style = app.settings.style_for(Tool::Blur);
    crate::ocr_ui::smart_redact_in_panel(&mut app.editor, &style).map_err(bad)?;
    ok()
}

/// Longest custom text `image.redact` takes, so a caller cannot hand it
/// megabytes: the entries are looked for on the UI thread.
const MAX_REDACT_TEXT: usize = crate::redact_panel::MAX_WORDS;

/// Smart Redact now: reads the text of the capture shown and blurs what it
/// finds with black boxes. All kinds are looked for but those switched
/// off by a parameter; `text` takes the place of the panel's custom words for
/// this run.
fn redact(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    let mut opts = app.editor.ocr.redact.clone();
    for (key, flag) in [
        ("emails", &mut opts.emails),
        ("phones", &mut opts.phones),
        ("cards", &mut opts.cards),
        ("ips", &mut opts.ips),
        ("urls", &mut opts.urls),
        ("addresses", &mut opts.addresses),
    ] {
        if let Some(v) = p.get(key).filter(|v| !v.is_null()) {
            *flag = v
                .as_bool()
                .ok_or_else(|| bad(format!("“{key}” must be true or false")))?;
        }
    }
    if let Some(k) = str_param(p, "text")? {
        if k.len() > MAX_REDACT_TEXT {
            return Err(bad(format!(
                "“text” is longer than {MAX_REDACT_TEXT} bytes"
            )));
        }
        k.clone_into(&mut opts.keywords);
    }
    let style = app.settings.style_for(Tool::Blur);
    crate::ocr_ui::smart_redact(&mut app.editor, &style, opts).map_err(bad)?;
    ok()
}

fn zoom_by(app: &mut PeektureApp, f: f32) {
    if let Some(t) = app.editor.tab_mut() {
        t.view.zoom = (t.view.zoom * f).clamp(0.05, 16.0);
    }
}

fn zoom_in(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    zoom_by(app, 1.25);
    ok()
}

fn zoom_out(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    zoom_by(app, 0.8);
    ok()
}

fn zoom_to_fit(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.refit();
    ok()
}

fn set_zoom(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    let pct = match p.get("percent").filter(|v| !v.is_null()) {
        None => 100.0,
        Some(v) => v
            .as_f64()
            .filter(|z| (5.0..=1600.0).contains(z))
            .ok_or_else(|| bad("“percent” must be 5 to 1600"))?,
    };
    if let Some(t) = app.editor.tab_mut() {
        t.view.zoom = pct as f32 / 100.0;
    }
    ok()
}

fn show_effects(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.right_tab = RightTab::Effects;
    ok()
}

fn show_properties(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.right_tab = RightTab::Properties;
    ok()
}

fn show_library(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.view = MainView::Library;
    ok()
}

fn show_editor(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.view = MainView::Editor;
    ok()
}

/// `{"show": bool}` sets it; without, it toggles.
fn toggle(p: &Value, v: &mut bool) -> Result<Value> {
    *v = match p.get("show").filter(|v| !v.is_null()) {
        None => !*v,
        Some(x) => x
            .as_bool()
            .ok_or_else(|| bad("“show” must be true or false"))?,
    };
    Ok(json!({ "show": *v }))
}

fn side_bar(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    toggle(p, &mut app.settings.show_side_panel)
}

fn tray(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    toggle(p, &mut app.settings.show_tray)
}

fn tool_labels(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    toggle(p, &mut app.settings.show_tool_labels)
}

fn theme(app: &mut PeektureApp, _: &Context, p: &Value) -> Result<Value> {
    app.settings.theme = match str_param(p, "theme")? {
        Some("light") => ThemeChoice::Light,
        Some("dark") => ThemeChoice::Dark,
        Some("system") => ThemeChoice::System,
        _ => return Err(bad("“theme” must be light, dark or system")),
    };
    ok()
}

fn library_folder(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    let dir = app.paths.library_dir();
    app.reveal_folder(&dir);
    ok()
}

fn customize_toolbar(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.dialog = Some(Dialog::CustomizeToolbar);
    ok()
}

fn shortcuts(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.dialog = Some(Dialog::Shortcuts);
    ok()
}

fn about(app: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    app.dialog = Some(Dialog::About);
    ok()
}

fn check_for_updates(app: &mut PeektureApp, ctx: &Context, _: &Value) -> Result<Value> {
    if app.native_ui {
        app.updates.ask(ctx);
    } else {
        app.updates.failed = Some("switched off".into());
    }
    app.dialog = Some(Dialog::Updates);
    ok()
}

/// Yes to "Update now?". Peekture closes when the download is done, and asks
/// about unsaved files as always.
fn install_update(app: &mut PeektureApp, ctx: &Context, _: &Value) -> Result<Value> {
    // It ends the program and replaces it: the user's own click only.
    if app.remote() || app.updates.way.is_none() {
        return Err(bad("this copy of Peekture cannot update itself from here"));
    }
    if matches!(app.updates.install, Install::Ready(_)) {
        app.restart_for_update(ctx);
    } else if !app.native_ui {
        app.updates.failed = Some("switched off".into());
    } else {
        app.updates.fetch(ctx, &app.paths.root);
        app.dialog = Some(Dialog::Updates);
    }
    ok()
}

/// The commands, with what they list.
fn list(_: &mut PeektureApp, _: &Context, _: &Value) -> Result<Value> {
    let all: Vec<Value> = catalogue()
        .iter()
        .map(|e| {
            json!({
                "id": e.id,
                "label": e.label,
                "menu": e.menu,
                "keys": e.keys,
                "params": e.params,
            })
        })
        .collect();
    Ok(Value::Array(all))
}

const APP: &[AppCommand] = &[
    AppCommand {
        id: "file.newImage",
        label: "New Image…",
        menu: "File/New",
        keys: &["Ctrl+N"],
        params: r##"{"width":px=last,"height":px=last,"color":"#RRGGBBAA"=last}"##,
        enabled: always,
        run: new_image,
        dialog: Some(|app, _| app.dialog = Some(Dialog::new_image(&app.settings))),
    },
    AppCommand {
        id: "file.newCapture",
        label: "New Capture",
        menu: "File/New",
        keys: &[],
        params: r#"{"mode":"AllInOne|Region|Window|Fullscreen|Scrolling|Panoramic|GrabText"=settings}"#,
        enabled: always,
        run: new_capture,
        dialog: None,
    },
    AppCommand {
        id: "file.newFromClipboard",
        label: "New from Clipboard",
        menu: "File/New",
        keys: &["Ctrl+Shift+N"],
        params: "{}",
        enabled: always,
        run: new_from_clipboard,
        dialog: None,
    },
    AppCommand {
        id: "file.open",
        label: "Open…",
        menu: "File",
        keys: &["Ctrl+O"],
        params: r#"{"path":"file"}"#,
        enabled: always,
        run: open,
        dialog: Some(|app, _| app.open_dialog()),
    },
    AppCommand {
        id: "file.recover",
        label: "Recover…",
        menu: "File",
        keys: &[],
        params: r#"{"discard":bool=false}"#,
        enabled: has_recovered,
        run: recover,
        dialog: Some(|app, _| app.dialog = Some(Dialog::Recover)),
    },
    AppCommand {
        id: "file.save",
        label: "Save",
        menu: "File",
        keys: &["Ctrl+S"],
        params: "{}",
        enabled: has_doc,
        run: save,
        // Asks for a file name when the capture has none yet.
        dialog: Some(|app, _| app.save()),
    },
    AppCommand {
        id: "file.saveAs",
        label: "Save As…",
        menu: "File",
        keys: &["Ctrl+Shift+S"],
        params: r#"{"path":"file.peekture"}"#,
        enabled: has_doc,
        run: save_as,
        dialog: Some(|app, _| app.save_as()),
    },
    AppCommand {
        id: "file.rename",
        label: "Rename",
        menu: "File",
        keys: &["F2"],
        params: r#"{"name":"new name"}"#,
        enabled: has_doc,
        run: rename,
        dialog: Some(|app, _| app.rename_dialog()),
    },
    AppCommand {
        id: "file.duplicate",
        label: "Duplicate",
        menu: "File",
        keys: &["Ctrl+Shift+D"],
        params: "{}",
        enabled: has_doc,
        run: duplicate,
        dialog: None,
    },
    AppCommand {
        id: "file.moveToRecycleBin",
        label: "Move to Recycle Bin",
        menu: "File",
        keys: &["Ctrl+Del"],
        params: "{}",
        enabled: has_file,
        run: recycle,
        dialog: None,
    },
    AppCommand {
        id: "file.importToLibrary",
        label: "Import to Library…",
        menu: "File/Import",
        keys: &[],
        params: r#"{"paths":["file"]}"#,
        enabled: always,
        run: import,
        dialog: Some(|app, _| app.import_to_library()),
    },
    AppCommand {
        id: "file.export",
        label: "Export…",
        menu: "File",
        keys: &[],
        params: r#"{"path":"file.png|jpg|bmp|…"}"#,
        enabled: has_doc,
        run: export,
        dialog: Some(|app, _| app.export()),
    },
    AppCommand {
        id: "file.close",
        label: "Close",
        menu: "",
        keys: &["Ctrl+W"],
        params: r#"{"index":n=active,"discard":bool=false}"#,
        enabled: has_doc,
        run: close,
        dialog: Some(|app, _| {
            if let Some(i) = app.editor.active {
                app.close_tab(i);
            }
        }),
    },
    AppCommand {
        id: "file.switchTo",
        label: "Switch Capture",
        menu: "",
        keys: &[],
        params: r#"{"index":n}"#,
        enabled: has_doc,
        run: switch_to,
        dialog: None,
    },
    AppCommand {
        id: "file.exit",
        label: "Exit Peekture",
        menu: "File",
        keys: &["Alt+F4"],
        params: r#"{"discard":bool=false}"#,
        enabled: always,
        run: exit,
        dialog: None,
    },
    AppCommand {
        id: "edit.cut",
        label: "Cut",
        menu: "Edit",
        keys: &["Ctrl+X"],
        params: "{}",
        enabled: has_selection,
        run: cut,
        dialog: None,
    },
    AppCommand {
        id: "edit.copy",
        label: "Copy",
        menu: "Edit",
        keys: &["Ctrl+C"],
        params: "{}",
        enabled: has_selection,
        run: copy,
        dialog: None,
    },
    AppCommand {
        id: "edit.copyAll",
        label: "Copy All",
        menu: "Edit",
        keys: &["Ctrl+Shift+C"],
        params: "{}",
        enabled: has_doc,
        run: copy_all,
        dialog: None,
    },
    AppCommand {
        id: "edit.paste",
        label: "Paste",
        menu: "Edit",
        keys: &["Ctrl+V"],
        params: "{}",
        enabled: always,
        run: paste,
        dialog: None,
    },
    AppCommand {
        id: "edit.grabText",
        label: "Grab Text",
        menu: "Edit",
        keys: &[],
        params: "{}",
        enabled: has_doc,
        run: grab_text,
        dialog: None,
    },
    AppCommand {
        id: "edit.preferences",
        label: "Editor Settings",
        menu: "Edit",
        keys: &[],
        params: "{}",
        enabled: always,
        run: preferences,
        dialog: None,
    },
    AppCommand {
        id: "tool.select",
        label: "Select Tool",
        menu: "Image/Tools",
        keys: &[],
        params: r#"{"tool":"Arrow|Text|Callout|Shape|…"}"#,
        enabled: has_doc,
        run: select_tool,
        dialog: None,
    },
    AppCommand {
        id: "image.smartRedact",
        label: "Smart Redact",
        menu: "Image",
        keys: &[],
        params: "{}",
        enabled: has_doc,
        run: smart_redact,
        dialog: None,
    },
    AppCommand {
        id: "image.redact",
        label: "Redact",
        menu: "",
        keys: &[],
        params: r#"{"emails":bool,"phones":bool,"cards":bool,"ips":bool,"urls":bool,"addresses":bool,"text":"custom text"}"#,
        enabled: has_doc,
        run: redact,
        dialog: None,
    },
    AppCommand {
        id: "view.zoomIn",
        label: "Zoom In",
        menu: "View",
        keys: &["Ctrl++"],
        params: "{}",
        enabled: has_doc,
        run: zoom_in,
        dialog: None,
    },
    AppCommand {
        id: "view.zoomOut",
        label: "Zoom Out",
        menu: "View",
        keys: &["Ctrl+-"],
        params: "{}",
        enabled: has_doc,
        run: zoom_out,
        dialog: None,
    },
    AppCommand {
        id: "view.zoomToFit",
        label: "Zoom to Fit",
        menu: "View",
        keys: &["Ctrl+0"],
        params: "{}",
        enabled: has_doc,
        run: zoom_to_fit,
        dialog: None,
    },
    AppCommand {
        id: "view.actualSize",
        label: "Actual Size",
        menu: "View",
        keys: &["Ctrl+1"],
        params: r#"{"percent":5..1600=100}"#,
        enabled: has_doc,
        run: set_zoom,
        dialog: None,
    },
    AppCommand {
        id: "view.effects",
        label: "Effects",
        menu: "View",
        keys: &[],
        params: "{}",
        enabled: not_cropping,
        run: show_effects,
        dialog: None,
    },
    AppCommand {
        id: "view.properties",
        label: "Properties",
        menu: "View",
        keys: &[],
        params: "{}",
        enabled: not_cropping,
        run: show_properties,
        dialog: None,
    },
    AppCommand {
        id: "view.sideBar",
        label: "Side Bar",
        menu: "View",
        keys: &[],
        params: r#"{"show":bool=toggle}"#,
        enabled: always,
        run: side_bar,
        dialog: None,
    },
    AppCommand {
        id: "view.library",
        label: "Switch to Library",
        menu: "View",
        keys: &[],
        params: "{}",
        enabled: always,
        run: show_library,
        dialog: None,
    },
    AppCommand {
        id: "view.editor",
        label: "Switch to Editor",
        menu: "",
        keys: &[],
        params: "{}",
        enabled: always,
        run: show_editor,
        dialog: None,
    },
    AppCommand {
        id: "view.recentCaptures",
        label: "Recent Captures",
        menu: "View",
        keys: &[],
        params: r#"{"show":bool=toggle}"#,
        enabled: always,
        run: tray,
        dialog: None,
    },
    AppCommand {
        id: "view.toolbarLabels",
        label: "Toolbar Labels",
        menu: "View",
        keys: &[],
        params: r#"{"show":bool=toggle}"#,
        enabled: always,
        run: tool_labels,
        dialog: None,
    },
    AppCommand {
        id: "view.theme",
        label: "Theme",
        menu: "View",
        keys: &[],
        params: r#"{"theme":"light|dark|system"}"#,
        enabled: always,
        run: theme,
        dialog: None,
    },
    AppCommand {
        id: "share.libraryFolder",
        label: "Library Folder",
        menu: "Share",
        keys: &[],
        params: "{}",
        enabled: always,
        run: library_folder,
        dialog: None,
    },
    AppCommand {
        id: "toolbar.customize",
        label: "Customize Toolbar…",
        menu: "",
        keys: &[],
        params: "{}",
        enabled: always,
        run: customize_toolbar,
        dialog: None,
    },
    AppCommand {
        id: "help.shortcuts",
        label: "Keyboard Shortcuts…",
        menu: "Help",
        keys: &[],
        params: "{}",
        enabled: always,
        run: shortcuts,
        dialog: None,
    },
    AppCommand {
        id: "help.checkForUpdates",
        label: "Check for Updates…",
        menu: "Help",
        keys: &[],
        params: "{}",
        enabled: always,
        run: check_for_updates,
        dialog: None,
    },
    AppCommand {
        id: "help.installUpdate",
        label: "Update Now",
        menu: "",
        keys: &[],
        params: "{}",
        enabled: always,
        run: install_update,
        dialog: None,
    },
    AppCommand {
        id: "help.about",
        label: "About Peekture",
        menu: "Help",
        keys: &[],
        params: "{}",
        enabled: always,
        run: about,
        dialog: None,
    },
    AppCommand {
        id: "app.commands",
        label: "List Commands",
        menu: "",
        keys: &[],
        params: "{}",
        enabled: always,
        run: list,
        dialog: None,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_across_both_registries() {
        let mut seen = std::collections::HashSet::new();
        for e in catalogue() {
            assert!(seen.insert(e.id), "duplicate id {}", e.id);
            assert!(!e.label.is_empty() && !e.params.is_empty(), "{}", e.id);
        }
    }

    #[test]
    fn control_paths_stay_inside_the_roots() {
        let base = std::env::temp_dir().join(format!("peekture-roots-{}", std::process::id()));
        let root = base.join("allowed");
        let other = base.join("other");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("secret.png"), b"x").unwrap();
        let roots = vec![root.canonicalize().unwrap()];

        // Existing and new files inside the root.
        assert!(within_roots(&root.join("sub"), &roots).is_ok());
        assert!(within_roots(&root.join("sub").join("new.png"), &roots).is_ok());
        // Outside, also through `..`, a relative path or a missing folder.
        assert!(within_roots(&other.join("secret.png"), &roots).is_err());
        assert!(within_roots(&root.join("..").join("other").join("secret.png"), &roots).is_err());
        assert!(within_roots(&root.join("..").join("other").join("new.png"), &roots).is_err());
        assert!(within_roots(Path::new("relative.png"), &roots).is_err());
        assert!(within_roots(&root.join("missing").join("x.png"), &roots).is_err());
        // A sibling whose name starts like the root is outside.
        let sibling = base.join("allowed-not");
        std::fs::create_dir_all(&sibling).unwrap();
        assert!(within_roots(&sibling.join("x.png"), &roots).is_err());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn every_shortcut_parses_and_none_is_bound_twice() {
        let mut seen = std::collections::HashMap::new();
        for e in catalogue() {
            for k in e.keys {
                let parsed = parse_keys(k);
                assert!(!parsed.is_empty(), "{}: cannot parse {k}", e.id);
                for p in parsed {
                    if let Some(other) = seen.insert(p, e.id) {
                        panic!("{k} is bound to both {other} and {}", e.id);
                    }
                }
            }
        }
        let plus = parse_keys("Ctrl++");
        assert_eq!(plus.len(), 2);
        assert!(plus.iter().all(|k| k.modifiers == Modifiers::COMMAND));
        assert_eq!(
            parse_keys("Ctrl+Shift+T"),
            vec![KeyboardShortcut::new(
                Modifiers::COMMAND | Modifiers::SHIFT,
                Key::T
            )]
        );
    }
}
