//! The SnapCraft application: window layout, menus, shortcuts, dialogs and
//! file/clipboard plumbing around the Editor, Library and Capture flows.

use crate::capture::{CaptureController, Captured, TITLE_PREFIX};
use crate::editor::panels::{self, RightTab};
use crate::editor::toolbar::{self, MainView, ToolbarAction};
use crate::editor::tray::{self, TrayAction};
use crate::editor::{Editor, canvas};
use crate::library_view::{LibraryAction, LibraryView};
use crate::settings::{CaptureMode, Paths, Settings, ShareTarget};
use crate::theme::{self, Palette, ThemeChoice};
use egui::{Context, Key, KeyboardShortcut, Modifiers, RichText, ViewportCommand};
use snapcraft_doc::{Document, RgbaImage};
use snapcraft_engine::{Tool, ops};
use snapcraft_library::Library;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

/// Events from outside the UI thread (tray icon, global hotkey).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppEvent {
    Capture,
    CaptureMode(CaptureMode),
    ShowEditor,
    ShowCaptureWindow,
    Quit,
}

enum Dialog {
    Resize {
        w: u32,
        h: u32,
        keep: bool,
        ratio: f32,
    },
    Canvas {
        l: i32,
        t: i32,
        r: i32,
        b: i32,
    },
    About,
    Shortcuts,
    CustomizeToolbar,
    Preferences,
    Message(String),
    NewImage {
        w: u32,
        h: u32,
        color: egui::Color32,
    },
}

impl Dialog {
    fn new_image(settings: &Settings) -> Self {
        let [w, h] = settings.new_image_size;
        Dialog::NewImage {
            w: w.clamp(1, 20000),
            h: h.clamp(1, 20000),
            color: egui::Color32::WHITE,
        }
    }
}

pub struct SnapCraftApp {
    paths: Paths,
    settings: Settings,
    library: Option<Library>,
    editor: Editor,
    view: MainView,
    right_tab: RightTab,
    library_view: LibraryView,
    capture: CaptureController,
    events: Option<Receiver<AppEvent>>,
    dialog: Option<Dialog>,
    /// Whether the dark theme is the one applied (`None` before the first frame).
    applied_dark: Option<bool>,
    quitting: bool,
    /// Ctrl+V state last frame (image-only pastes never reach egui as events).
    paste_chord_down: bool,
    /// Keyboard focus has been requested once at startup.
    focus_requested: bool,
    last_title: String,
    /// Last settings written to disk (JSON) and when we last checked.
    saved_settings: String,
    settings_checked: std::time::Instant,
}

impl SnapCraftApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        events: Option<Receiver<AppEvent>>,
        open: Vec<PathBuf>,
    ) -> Self {
        Self::with_paths(cc, events, open, Paths::detect())
    }

    /// Like [`Self::new`], with settings and the capture library under `paths`
    /// instead of the user's data folder (offscreen snapshots and tests).
    pub fn with_paths(
        cc: &eframe::CreationContext<'_>,
        events: Option<Receiver<AppEvent>>,
        open: Vec<PathBuf>,
        paths: Paths,
    ) -> Self {
        let settings = Settings::load(&paths);
        theme::install_system_font(&cc.egui_ctx);
        // Font discovery for annotations is slow; warm it up off the UI thread.
        std::thread::spawn(|| {
            drop(snapcraft_render::TextEngine::global().lock());
        });
        let library = match Library::open(paths.library_dir()) {
            Ok(l) => Some(l),
            Err(e) => {
                log::error!("library unavailable: {e}");
                None
            }
        };
        let mut app = Self {
            paths,
            settings,
            library,
            editor: Editor::default(),
            view: MainView::Editor,
            right_tab: RightTab::Properties,
            library_view: LibraryView::default(),
            capture: CaptureController::default(),
            events,
            dialog: None,
            applied_dark: None,
            quitting: false,
            paste_chord_down: false,
            focus_requested: false,
            last_title: String::new(),
            saved_settings: String::new(),
            settings_checked: std::time::Instant::now(),
        };
        app.editor.tool = Tool::Arrow;
        app.editor.ocr.models_dir = app.paths.root.join("models");
        // Fill the tray with the most recent captures.
        if let Some(lib) = &app.library {
            let recent: Vec<PathBuf> = lib
                .entries()
                .iter()
                .take(6)
                .map(|e| lib.path_of(e))
                .collect();
            for p in recent.into_iter().rev() {
                if let Ok(doc) = snapcraft_io::load(&p) {
                    app.editor.open(doc, Some(p));
                }
            }
        }
        for p in open {
            app.open_path(&p);
        }
        app.capture.window_open = app.settings.show_capture_window_on_start;
        app
    }

    /// The editor state, for driving the app from outside (snapshots, tests).
    pub fn editor_mut(&mut self) -> &mut Editor {
        &mut self.editor
    }

    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    // ------------------------------------------------------------- files

    fn open_path(&mut self, p: &Path) {
        match snapcraft_io::open(p) {
            Ok(doc) => {
                self.editor.open(doc, Some(p.to_path_buf()));
                self.settings.push_recent(p.to_path_buf());
                self.view = MainView::Editor;
            }
            Err(e) => {
                self.dialog = Some(Dialog::Message(format!(
                    "Could not open {}:\n{e}",
                    p.display()
                )))
            }
        }
    }

    fn open_dialog(&mut self) {
        let files = rfd::FileDialog::new()
            .set_title("Open")
            .add_filter("Images and captures", snapcraft_io::OPEN_EXTENSIONS)
            .pick_files();
        for f in files.unwrap_or_default() {
            self.open_path(&f);
        }
    }

    fn is_library_path(&self, p: &Path) -> bool {
        self.library.as_ref().is_some_and(|l| l.contains(p))
    }

    /// Persist tab `i` if it belongs to the library (auto-save).
    fn autosave(&mut self, i: usize) {
        let Some(tab) = self.editor.tabs.get(i) else {
            return;
        };
        let Some(path) = tab.path.clone() else { return };
        if !tab.dirty || !self.is_library_path(&path) {
            return;
        }
        let doc = tab.doc.clone();
        if let Some(lib) = &mut self.library {
            match lib.update(&path, &doc) {
                Ok(()) => {
                    self.editor.tabs[i].dirty = false;
                    self.library_view.invalidate(&path);
                }
                Err(e) => log::warn!("autosave failed: {e}"),
            }
        }
    }

    fn save(&mut self) {
        let Some(i) = self.editor.active else { return };
        let path = self.editor.tabs[i].path.clone();
        match path {
            Some(p) if self.is_library_path(&p) => {
                self.autosave(i);
                self.editor.set_status("Saved to Library");
            }
            Some(p) if snapcraft_io::is_snapcraft(&p) => {
                match snapcraft_io::save(&self.editor.tabs[i].doc, &p) {
                    Ok(()) => {
                        self.editor.tabs[i].dirty = false;
                        self.editor.set_status(format!("Saved {}", p.display()));
                    }
                    Err(e) => self.dialog = Some(Dialog::Message(format!("Save failed: {e}"))),
                }
            }
            _ => self.save_as(),
        }
    }

    fn save_as(&mut self) {
        let Some(i) = self.editor.active else { return };
        let mut dlg = rfd::FileDialog::new()
            .set_title("Save As")
            .set_file_name(format!("{}.png", self.editor.tabs[i].title()))
            .add_filter("PNG", &["png"]);
        for (name, exts) in snapcraft_io::EXPORT_FORMATS.iter().skip(1) {
            dlg = dlg.add_filter(*name, exts);
        }
        dlg = dlg.add_filter("SnapCraft (editable)", &[snapcraft_io::EXTENSION]);
        if let Some(dir) = &self.settings.last_export_dir {
            dlg = dlg.set_directory(dir);
        }
        let Some(mut path) = dlg.save_file() else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("png");
        }
        self.settings.last_export_dir = path.parent().map(Path::to_path_buf);
        let doc = &self.editor.tabs[i].doc;
        let res = if snapcraft_io::is_snapcraft(&path) {
            snapcraft_io::save(doc, &path)
        } else {
            snapcraft_io::export(doc, &path)
        };
        match res {
            Ok(()) => {
                if snapcraft_io::is_snapcraft(&path) {
                    self.editor.tabs[i].path = Some(path.clone());
                    self.editor.tabs[i].dirty = false;
                }
                self.settings.push_recent(path.clone());
                self.editor.set_status(format!("Saved {}", path.display()));
            }
            Err(e) => self.dialog = Some(Dialog::Message(format!("Save failed: {e}"))),
        }
    }

    fn close_tab(&mut self, i: usize) {
        self.autosave(i);
        let dirty_external =
            self.editor.tabs.get(i).is_some_and(|t| {
                t.dirty && !t.path.as_ref().is_some_and(|p| self.is_library_path(p))
            });
        if dirty_external {
            let r = rfd::MessageDialog::new()
                .set_title(TITLE_PREFIX)
                .set_description("Save changes to this capture before closing?")
                .set_buttons(rfd::MessageButtons::YesNoCancel)
                .show();
            match r {
                rfd::MessageDialogResult::Yes => {
                    self.editor.activate(i);
                    self.save();
                }
                rfd::MessageDialogResult::Cancel => return,
                _ => {}
            }
        }
        self.editor.close(i);
    }

    // --------------------------------------------------------- clipboard

    fn copy_image(&mut self, img: &RgbaImage) {
        let res = arboard::Clipboard::new().and_then(|mut c| {
            c.set_image(arboard::ImageData {
                width: img.width() as usize,
                height: img.height() as usize,
                bytes: std::borrow::Cow::Borrowed(img.as_raw()),
            })
        });
        match res {
            Ok(()) => self.editor.set_status("Copied to clipboard"),
            Err(e) => self.editor.set_status(format!("Clipboard error: {e}")),
        }
    }

    fn copy_all(&mut self) {
        if let Some(doc) = self.editor.doc() {
            let img = snapcraft_render::render(doc, &Default::default()).image;
            self.copy_image(&img);
        }
    }

    fn clipboard_image() -> Option<RgbaImage> {
        let mut c = arboard::Clipboard::new().ok()?;
        let img = c.get_image().ok()?;
        RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.into_owned())
    }

    fn paste(&mut self) {
        if !self.editor.clipboard_objects.is_empty() && self.editor.active.is_some() {
            self.editor.paste_object();
            return;
        }
        if let Some(img) = Self::clipboard_image() {
            if self.editor.active.is_some() {
                let mut id = 0;
                self.editor
                    .edit("Paste Image", |d| id = ops::paste_image(d, img, None));
                self.editor.select_only(id);
                self.editor.tool = Tool::Move;
            } else {
                self.new_from_image(img, Some("Clipboard".into()));
            }
        }
    }

    fn new_from_clipboard(&mut self) {
        match Self::clipboard_image() {
            Some(img) => self.new_from_image(img, Some("Clipboard".into())),
            None => self.editor.set_status("There is no image on the clipboard"),
        }
    }

    fn new_blank(&mut self, w: u32, h: u32, c: egui::Color32) {
        let [r, g, b, a] = c.to_srgba_unmultiplied();
        let img = RgbaImage::from_pixel(w.max(1), h.max(1), image::Rgba([r, g, b, a]));
        self.new_from_image(img, Some("New Image".into()));
    }

    fn new_from_image(&mut self, img: RgbaImage, source: Option<String>) {
        let mut doc = Document::new(img);
        doc.meta.captured_at = Some(chrono::Local::now().to_rfc3339());
        doc.meta.source = source;
        let path = if self.settings.auto_save_to_library {
            self.library.as_mut().and_then(|l| l.add(&doc).ok())
        } else {
            None
        };
        self.editor.open(doc, path);
        self.view = MainView::Editor;
    }

    // ------------------------------------------------------------ capture

    fn start_capture(&mut self, ctx: &Context, mode: Option<CaptureMode>) {
        let mut o = self.settings.capture;
        if let Some(m) = mode {
            o.mode = m;
            o.delay_secs = 0;
        }
        self.editor.finish_interactions();
        if let Some(i) = self.editor.active {
            self.autosave(i);
        }
        self.capture.start(ctx, o);
    }

    fn on_captured(&mut self, ctx: &Context, c: Captured) {
        let image = c.image;
        if c.options.copy_to_clipboard || c.options.share == ShareTarget::Clipboard {
            self.copy_image(&image);
        }
        if !c.options.preview_in_editor && c.options.share != ShareTarget::File {
            // Still keep it in the library/tray, just don't pull focus.
            self.new_from_image(image, c.source);
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            return;
        }
        self.new_from_image(image, c.source);
        if c.options.share == ShareTarget::File {
            self.save_as();
        }
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    // ---------------------------------------------------------- shortcuts

    fn shortcuts(&mut self, ctx: &Context) {
        let typing = ctx.egui_wants_keyboard_input() || self.editor.text_edit.is_some();
        let sc = |m: Modifiers, k: Key| KeyboardShortcut::new(m, k);
        let cmd = Modifiers::COMMAND;
        let cmd_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));

        if pressed(sc(cmd, Key::O)) {
            self.open_dialog();
        }
        if pressed(sc(cmd_shift, Key::S)) {
            self.save_as();
        }
        if pressed(sc(cmd, Key::S)) {
            self.save();
        }
        if pressed(sc(cmd_shift, Key::N)) {
            self.dialog = Some(Dialog::new_image(&self.settings));
        }
        if pressed(sc(cmd_shift, Key::V)) {
            self.new_from_clipboard();
        }
        if pressed(sc(cmd, Key::N)) {
            self.start_capture(ctx, None);
        }
        if pressed(sc(cmd, Key::W)) {
            if let Some(i) = self.editor.active {
                self.close_tab(i);
            }
        }
        if typing {
            return;
        }
        if pressed(sc(cmd_shift, Key::Z)) || pressed(sc(cmd, Key::Y)) {
            self.editor.redo();
        }
        if pressed(sc(cmd, Key::Z)) {
            self.editor.undo();
        }
        if pressed(sc(cmd, Key::D)) {
            self.editor.duplicate_selected();
        }
        if pressed(sc(cmd, Key::Num0)) {
            if let Some(t) = self.editor.tab_mut() {
                t.view.fit_pending = true;
            }
        }
        if pressed(sc(cmd, Key::Num1)) {
            if let Some(t) = self.editor.tab_mut() {
                t.view.zoom = 1.0;
            }
        }
        if pressed(sc(cmd, Key::Plus)) || pressed(sc(cmd, Key::Equals)) {
            if let Some(t) = self.editor.tab_mut() {
                t.view.zoom = (t.view.zoom * 1.25).min(16.0);
            }
        }
        if pressed(sc(cmd, Key::Minus)) {
            if let Some(t) = self.editor.tab_mut() {
                t.view.zoom = (t.view.zoom / 1.25).max(0.05);
            }
        }
        // Copy / paste arrive as clipboard events, not key presses.
        let (copy, cut, paste, copy_all) = ctx.input(|i| {
            let mut c = (false, false, false, false);
            for e in &i.events {
                match e {
                    egui::Event::Copy => c.0 = true,
                    egui::Event::Cut => c.1 = true,
                    egui::Event::Paste(_) => c.2 = true,
                    egui::Event::Key {
                        key: Key::V,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.command => c.2 = true,
                    egui::Event::Key {
                        key: Key::C,
                        pressed: true,
                        modifiers,
                        ..
                    } if modifiers.command && modifiers.shift => c.3 = true,
                    _ => {}
                }
            }
            c
        });
        if copy_all {
            self.copy_all();
        } else if copy || cut {
            if let Some(img) = self.selected_image() {
                self.copy_image(&img);
            }
            if self.editor.copy_selected() && cut {
                self.editor.delete_selected();
            } else if self.editor.selected.is_none() && copy {
                self.copy_all();
            }
        }
        // egui drops Ctrl+V entirely when the clipboard holds only an image,
        // so also watch the physical key chord.
        let chord = ctx.input(|i| i.focused) && snapcraft_capture::paste_chord_down();
        let paste = paste || (chord && !self.paste_chord_down);
        self.paste_chord_down = chord;
        if paste {
            self.paste();
        }
    }

    /// Pixels of a selected Image layer (for copying selections to the OS clipboard).
    fn selected_image(&self) -> Option<RgbaImage> {
        match &self.editor.selected_object()?.kind {
            snapcraft_doc::ObjectKind::Image { pixels, .. } => Some((**pixels).clone()),
            _ => None,
        }
    }

    // --------------------------------------------------------------- menus

    fn menu_bar(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        egui::MenuBar::new().ui(ui, |ui| {
            let has_doc = self.editor.active.is_some();
            let mut bar: Vec<egui::Response> = Vec::new();
            bar.push(ui.menu_button("File", |ui| {
                if ui.button("New…\tCtrl+Shift+N").clicked() {
                    self.dialog = Some(Dialog::new_image(&self.settings));
                }
                if ui.button("New Capture\tCtrl+N").clicked() {
                    self.start_capture(ctx, None);
                }
                if ui.button("New from Clipboard	Ctrl+Shift+V").clicked() {
                    self.new_from_clipboard();
                }
                if ui.button("Open…\tCtrl+O").clicked() {
                    self.open_dialog();
                }
                ui.menu_button("Open Recent", |ui| {
                    let recent = self.settings.recent_files.clone();
                    if recent.is_empty() {
                        ui.label("(none)");
                    }
                    for p in recent {
                        if ui.button(p.display().to_string()).clicked() {
                            self.open_path(&p);
                        }
                    }
                });
                ui.separator();
                if ui.add_enabled(has_doc, egui::Button::new("Save\tCtrl+S")).clicked() {
                    self.save();
                }
                if ui.add_enabled(has_doc, egui::Button::new("Save As / Export…\tCtrl+Shift+S")).clicked() {
                    self.save_as();
                }
                if ui.add_enabled(has_doc, egui::Button::new("Close\tCtrl+W")).clicked() {
                    if let Some(i) = self.editor.active {
                        self.close_tab(i);
                    }
                }
                ui.separator();
                if ui.button("Exit").clicked() {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }).response);
            bar.push(ui.menu_button("Edit", |ui| {
                let (u, r) = self.editor.tab().map_or((None, None), |t| {
                    (t.history.undo_label().map(str::to_owned), t.history.redo_label().map(str::to_owned))
                });
                if ui.add_enabled(u.is_some(), egui::Button::new(format!("Undo {}\tCtrl+Z", u.unwrap_or_default()))).clicked() {
                    self.editor.undo();
                }
                if ui.add_enabled(r.is_some(), egui::Button::new(format!("Redo {}\tCtrl+Y", r.unwrap_or_default()))).clicked() {
                    self.editor.redo();
                }
                ui.separator();
                let sel = self.editor.selected.is_some();
                if ui.add_enabled(sel, egui::Button::new("Copy\tCtrl+C")).clicked() {
                    self.editor.copy_selected();
                    if let Some(img) = self.selected_image() {
                        self.copy_image(&img);
                    }
                }
                if ui.add_enabled(has_doc, egui::Button::new("Copy All\tCtrl+Shift+C")).clicked() {
                    self.copy_all();
                }
                if ui.button("Paste\tCtrl+V").clicked() {
                    self.paste();
                }
                if ui.add_enabled(sel, egui::Button::new("Duplicate\tCtrl+D")).clicked() {
                    self.editor.duplicate_selected();
                }
                if ui.add_enabled(sel, egui::Button::new("Delete\tDel")).clicked() {
                    self.editor.delete_selected();
                }
                ui.separator();
                if ui.button("Preferences…").clicked() {
                    self.dialog = Some(Dialog::Preferences);
                }
            }).response);
            bar.push(ui.menu_button("Image", |ui| {
                ui.add_enabled_ui(has_doc, |ui| {
                    if ui.button("Crop…").clicked() {
                        canvas::select_tool(&mut self.editor, Tool::Crop);
                    }
                    if ui.button("Trim").clicked() {
                        self.editor.edit("Trim", |d| {
                            ops::trim(d);
                        });
                        self.refit();
                    }
                    if ui.button("Resize Image…").clicked() {
                        if let Some(d) = self.editor.doc() {
                            self.dialog = Some(Dialog::Resize { w: d.width(), h: d.height(), keep: true, ratio: d.width() as f32 / d.height().max(1) as f32 });
                        }
                    }
                    if ui.button("Canvas Size…").clicked() {
                        self.dialog = Some(Dialog::Canvas { l: 20, t: 20, r: 20, b: 20 });
                    }
                    ui.separator();
                    for (label, rot) in [
                        ("Rotate Right", ops::Rotation::Cw90),
                        ("Rotate Left", ops::Rotation::Ccw90),
                        ("Rotate 180°", ops::Rotation::Half),
                    ] {
                        if ui.button(label).clicked() {
                            self.editor.clear_selection();
                            self.editor.edit(label, |d| ops::rotate(d, rot));
                            self.refit();
                        }
                    }
                    if ui.button("Flip Horizontal").clicked() {
                        self.editor.clear_selection();
                        self.editor.edit("Flip Horizontal", |d| ops::flip(d, true));
                    }
                    if ui.button("Flip Vertical").clicked() {
                        self.editor.clear_selection();
                        self.editor.edit("Flip Vertical", |d| ops::flip(d, false));
                    }
                    ui.separator();
                    let n = self.editor.selection().len();
                    if ui.add_enabled(n > 0, egui::Button::new(format!("Flatten Selected ({n})"))).clicked() {
                        self.editor.flatten_selected();
                    }
                    if ui.button("Flatten All").clicked() {
                        self.editor.flatten_all();
                    }
                    if ui.button("Effects…").clicked() {
                        self.right_tab = RightTab::Effects;
                    }
                });
            }).response);
            bar.push(ui.menu_button("Capture", |ui| {
                if ui.button("All-in-One\tPrint Screen").clicked() {
                    self.start_capture(ctx, Some(CaptureMode::AllInOne));
                }
                if ui.button("Region").clicked() {
                    self.start_capture(ctx, Some(CaptureMode::Region));
                }
                if ui.button("Window").clicked() {
                    self.start_capture(ctx, Some(CaptureMode::Window));
                }
                if ui.button("Fullscreen").clicked() {
                    self.start_capture(ctx, Some(CaptureMode::Fullscreen));
                }
                ui.menu_button(format!("Delay: {}", if self.settings.capture.delay_secs == 0 { "Off".to_owned() } else { format!("{} s", self.settings.capture.delay_secs) }), |ui| {
                    toolbar::delay_menu(ui, &mut self.settings.capture.delay_secs);
                });
                if ui.button("Scrolling").on_hover_text("Select a window or region; it is scrolled and stitched automatically").clicked() {
                    self.start_capture(ctx, Some(CaptureMode::Scrolling));
                }
                if ui.button("Panoramic").on_hover_text("Select a region, then scroll or pan it yourself while frames are stitched").clicked() {
                    self.start_capture(ctx, Some(CaptureMode::Panoramic));
                }
                ui.separator();
                if ui.button("Capture Window…").clicked() {
                    self.capture.window_open = true;
                }
            }).response);
            bar.push(ui.menu_button("View", |ui| {
                if ui.button("Zoom to Fit\tCtrl+0").clicked() {
                    self.refit();
                }
                if ui.button("Actual Size\tCtrl+1").clicked() {
                    if let Some(t) = self.editor.tab_mut() {
                        t.view.zoom = 1.0;
                    }
                }
                ui.separator();
                ui.checkbox(&mut self.settings.show_tray, "Recent Captures Tray");
                ui.checkbox(&mut self.settings.show_tool_labels, "Toolbar Labels");
                ui.separator();
                ui.radio_value(&mut self.settings.theme, ThemeChoice::Light, "Light Theme");
                ui.radio_value(&mut self.settings.theme, ThemeChoice::Dark, "Dark Theme");
                ui.radio_value(&mut self.settings.theme, ThemeChoice::System, "System Theme");
                ui.separator();
                if ui.button("Library").clicked() {
                    self.view = MainView::Library;
                }
                if ui.button("Editor").clicked() {
                    self.view = MainView::Editor;
                }
            }).response);
            bar.push(ui.menu_button("Share", |ui| {
                ui.add_enabled_ui(has_doc, |ui| {
                    if ui.button("Clipboard").clicked() {
                        self.copy_all();
                    }
                    if ui.button("File…").clicked() {
                        self.save_as();
                    }
                });
            }).response);
            bar.push(ui.menu_button("Help", |ui| {
                if ui.button("Keyboard Shortcuts").clicked() {
                    self.dialog = Some(Dialog::Shortcuts);
                }
                if ui.button("About SnapCraft").clicked() {
                    self.dialog = Some(Dialog::About);
                }
            }).response);
            // Native menu-bar behaviour: while one menu is open, hovering
            // another title switches to it without clicking.
            let ids: Vec<egui::Id> = bar.iter().map(egui::Popup::default_response_id).collect();
            if ids.iter().any(|id| egui::Popup::is_id_open(ctx, *id)) {
                if let Some((_, id)) = bar
                    .iter()
                    .zip(&ids)
                    .find(|(r, id)| r.hovered() && !egui::Popup::is_id_open(ctx, **id))
                {
                    egui::Popup::open_id(ctx, *id);
                }
            }
        });
    }

    fn refit(&mut self) {
        if let Some(t) = self.editor.tab_mut() {
            t.view.fit_pending = true;
        }
    }

    // ------------------------------------------------------------- dialogs

    fn dialogs(&mut self, ctx: &Context) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let mut close = false;
        let mut apply: Option<Box<dyn FnOnce(&mut SnapCraftApp)>> = None;
        let modal = egui::Modal::new(egui::Id::new("snapcraft-dialog")).show(ctx, |ui| {
            ui.set_min_width(340.0);
            match dialog {
                Dialog::Resize { w, h, keep, ratio } => {
                    ui.heading("Resize Image");
                    ui.add_space(6.0);
                    egui::Grid::new("resize").num_columns(2).show(ui, |ui| {
                        ui.label("Width");
                        if ui
                            .add(egui::DragValue::new(w).range(1..=20000).suffix(" px"))
                            .changed()
                            && *keep
                        {
                            *h = ((*w as f32) / *ratio).round().max(1.0) as u32;
                        }
                        ui.end_row();
                        ui.label("Height");
                        if ui
                            .add(egui::DragValue::new(h).range(1..=20000).suffix(" px"))
                            .changed()
                            && *keep
                        {
                            *w = ((*h as f32) * *ratio).round().max(1.0) as u32;
                        }
                        ui.end_row();
                    });
                    ui.checkbox(keep, "Keep aspect ratio");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Resize").clicked() {
                            let (w, h) = (*w, *h);
                            apply = Some(Box::new(move |app| {
                                app.editor.edit("Resize Image", |d| ops::resize(d, w, h));
                                app.refit();
                            }));
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Canvas { l, t, r, b } => {
                    ui.heading("Canvas Size");
                    ui.label("Add (or remove, with negative values) space around the image.");
                    egui::Grid::new("canvas").num_columns(2).show(ui, |ui| {
                        for (name, v) in [
                            ("Left", &mut *l),
                            ("Top", &mut *t),
                            ("Right", &mut *r),
                            ("Bottom", &mut *b),
                        ] {
                            ui.label(name);
                            ui.add(egui::DragValue::new(v).range(-5000..=5000).suffix(" px"));
                            ui.end_row();
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Apply").clicked() {
                            let (l, t, r, b) = (*l, *t, *r, *b);
                            apply = Some(Box::new(move |app| {
                                app.editor
                                    .edit("Canvas Size", |d| ops::expand_canvas(d, l, t, r, b));
                                app.refit();
                            }));
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::About => {
                    ui.heading("SnapCraft");
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.label("Screen capture and image annotation, written entirely in Rust.");
                    ui.label("Clean-room. Licensed under MIT OR Apache-2.0.");
                    ui.add_space(6.0);
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                }
                Dialog::Shortcuts => {
                    ui.heading("Keyboard Shortcuts");
                    egui::Grid::new("keys")
                        .num_columns(2)
                        .striped(true)
                        .show(ui, |ui| {
                            for (k, d) in [
                                ("Print Screen", "New capture (global)"),
                                ("Ctrl+N", "New capture"),
                                ("Ctrl+O / Ctrl+S", "Open / Save"),
                                ("Ctrl+Shift+S", "Save As / Export"),
                                ("Ctrl+Z / Ctrl+Y", "Undo / Redo"),
                                ("Ctrl+C / Ctrl+V", "Copy / Paste"),
                                ("Ctrl+Shift+C", "Copy All"),
                                ("Ctrl+D", "Duplicate"),
                                ("Delete", "Delete selection"),
                                ("Arrows (+Shift)", "Nudge selection 1 px (10 px)"),
                                ("Ctrl+0 / Ctrl+1", "Zoom to fit / 100%"),
                                ("Ctrl+wheel", "Zoom"),
                                ("Space+drag, middle drag", "Pan"),
                                ("Shift while drawing", "Constrain angle / square"),
                                ("Enter / Esc", "Apply / cancel crop"),
                            ] {
                                ui.label(RichText::new(k).strong());
                                ui.label(d);
                                ui.end_row();
                            }
                        });
                    ui.add_space(4.0);
                    ui.label(RichText::new("Tool keys").strong());
                    let tools: Vec<String> = Tool::ALL
                        .iter()
                        .filter_map(|t| t.shortcut().map(|c| format!("{c} {}", t.name())))
                        .collect();
                    ui.label(tools.join(" · "));
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                }
                Dialog::CustomizeToolbar => {
                    ui.heading("Customize Toolbar");
                    ui.label("Choose which tools appear in the toolbar. The rest stay under More.");
                    let mut toolbar = self.settings.toolbar.clone();
                    egui::Grid::new("tb").num_columns(3).show(ui, |ui| {
                        for (n, t) in Tool::ALL.iter().enumerate() {
                            let mut on = toolbar.contains(t);
                            if ui
                                .add_enabled(
                                    t.implemented(),
                                    egui::Checkbox::new(&mut on, t.name()),
                                )
                                .changed()
                            {
                                if on {
                                    toolbar.push(*t);
                                } else {
                                    toolbar.retain(|x| x != t);
                                }
                            }
                            if n % 3 == 2 {
                                ui.end_row();
                            }
                        }
                    });
                    self.settings.toolbar = toolbar;
                    ui.horizontal(|ui| {
                        if ui.button("Reset").clicked() {
                            self.settings.toolbar = Tool::DEFAULT_TOOLBAR.to_vec();
                        }
                        if ui.button("Done").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Preferences => {
                    ui.heading("Preferences");
                    egui::Grid::new("prefs")
                        .num_columns(2)
                        .spacing([16.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("Theme");
                            ui.horizontal(|ui| {
                                ui.radio_value(
                                    &mut self.settings.theme,
                                    ThemeChoice::Light,
                                    "Light",
                                );
                                ui.radio_value(&mut self.settings.theme, ThemeChoice::Dark, "Dark");
                                ui.radio_value(
                                    &mut self.settings.theme,
                                    ThemeChoice::System,
                                    "System",
                                )
                                .on_hover_text("Follow the Windows light / dark setting");
                            });
                            ui.end_row();
                            ui.label("Capture hotkey");
                            ui.label(RichText::new(&self.settings.capture_hotkey).monospace());
                            ui.end_row();
                            ui.label("Library");
                            ui.checkbox(
                                &mut self.settings.auto_save_to_library,
                                "Automatically save captures to the Library",
                            );
                            ui.end_row();
                            ui.label("Startup");
                            ui.checkbox(
                                &mut self.settings.show_capture_window_on_start,
                                "Show Capture Window on start",
                            );
                            ui.end_row();
                            ui.label("Data folder");
                            ui.label(format!(
                                "{}{}",
                                self.paths.root.display(),
                                if self.paths.portable {
                                    " (portable)"
                                } else {
                                    ""
                                }
                            ));
                            ui.end_row();
                        });
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                }
                Dialog::NewImage { w, h, color } => {
                    ui.heading("New Image");
                    ui.add_space(6.0);
                    egui::Grid::new("new-image")
                        .num_columns(2)
                        .spacing([16.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("Width");
                            ui.add(egui::DragValue::new(w).range(1..=20000).suffix(" px"));
                            ui.end_row();
                            ui.label("Height");
                            ui.add(egui::DragValue::new(h).range(1..=20000).suffix(" px"));
                            ui.end_row();
                            ui.label("Background");
                            ui.horizontal(|ui| {
                                egui::color_picker::color_edit_button_srgba(
                                    ui,
                                    color,
                                    egui::color_picker::Alpha::OnlyBlend,
                                );
                                if ui.small_button("White").clicked() {
                                    *color = egui::Color32::WHITE;
                                }
                                if ui.small_button("Transparent").clicked() {
                                    *color = egui::Color32::TRANSPARENT;
                                }
                            });
                            ui.end_row();
                        });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Presets:");
                        for (pw, ph) in [(800, 600), (1280, 720), (1920, 1080), (1080, 1080)] {
                            if ui.small_button(format!("{pw}×{ph}")).clicked() {
                                (*w, *h) = (pw, ph);
                            }
                        }
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Create").clicked() {
                            let (w, h, c) = (*w, *h, *color);
                            apply = Some(Box::new(move |app| {
                                app.settings.new_image_size = [w, h];
                                app.new_blank(w, h, c)
                            }));
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Message(m) => {
                    ui.label(m.as_str());
                    if ui.button("OK").clicked() {
                        close = true;
                    }
                }
            }
        });
        if modal.should_close() {
            close = true;
        }
        if close {
            self.dialog = None;
        }
        if let Some(f) = apply {
            f(self);
        }
    }

    // ------------------------------------------------------------- events

    fn poll_events(&mut self, ctx: &Context) {
        let events: Vec<AppEvent> = self
            .events
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        for e in events {
            match e {
                AppEvent::Capture => self.start_capture(ctx, None),
                AppEvent::CaptureMode(m) => self.start_capture(ctx, Some(m)),
                AppEvent::ShowEditor => {
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                    self.view = MainView::Editor;
                }
                AppEvent::ShowCaptureWindow => self.capture.window_open = true,
                AppEvent::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let pal = Palette::get(ui.ctx());
        ui.horizontal(|ui| {
            if let Some(t) = self.editor.tab_mut() {
                let pct = (t.view.zoom * 100.0).round();
                egui::ComboBox::from_id_salt("zoom")
                    .width(80.0)
                    .selected_text(format!("{pct}%"))
                    .show_ui(ui, |ui| {
                        if ui.button("Fit").clicked() {
                            t.view.fit_pending = true;
                        }
                        for z in [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0] {
                            if ui
                                .selectable_label(
                                    (t.view.zoom - z).abs() < 0.001,
                                    format!("{}%", z * 100.0),
                                )
                                .clicked()
                            {
                                t.view.zoom = z;
                            }
                        }
                    });
                ui.label(
                    RichText::new(format!("{} × {} px", t.doc.width(), t.doc.height()))
                        .color(pal.text_dim),
                );
                ui.label(RichText::new(t.title()).color(pal.text_dim));
            }
            if let Some((msg, at)) = &self.editor.status {
                if at.elapsed().as_secs() < 4 {
                    ui.label(RichText::new(msg).color(pal.accent));
                }
            }
            crate::ocr_ui::status_ui(ui, &self.editor);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if self.settings.show_tray {
                    "Hide Recent"
                } else {
                    "Show Recent"
                };
                if ui.small_button(label).clicked() {
                    self.settings.show_tray = !self.settings.show_tray;
                }
            });
        });
    }
}

impl eframe::App for SnapCraftApp {
    /// Runs every frame, including while the window is hidden for a capture.
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.poll_events(ctx);
        if let Some(c) = self.capture.logic(ctx) {
            self.on_captured(ctx, c);
        }
        if let Some(e) = self.capture.error.take() {
            self.dialog = Some(Dialog::Message(format!("Capture failed: {e}")));
        }
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &root.ctx().clone();
        // Checked every frame so "System" follows the OS setting while running.
        let dark = self.settings.theme.is_dark(ctx);
        if self.applied_dark != Some(dark) {
            theme::apply(ctx, dark);
            self.applied_dark = Some(dark);
        }
        // Windows can activate our window without giving it keyboard focus
        // (e.g. when launched from a background process); keys then arrive as
        // "system" keys and Windows plays its error ding for each one. Ask for
        // focus at startup and whenever the user clicks into an unfocused window.
        let (pressed, focused) = ctx.input(|i| (i.pointer.any_pressed(), i.focused));
        if !self.focus_requested || (pressed && !focused) {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            self.focus_requested = true;
        }

        // During a capture the root window is the selection overlay.
        if self.capture.overlay_active() {
            if let Some(c) = self.capture.overlay_ui(root) {
                self.on_captured(ctx, c);
            }
            return;
        }
        self.capture.capture_window(ctx, &mut self.settings);
        if self.dialog.is_none() && !self.editor.ocr.window_open() {
            self.shortcuts(ctx);
        }

        // Files dropped onto the window.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        for p in dropped {
            self.open_path(&p);
        }

        let pal = Palette::get(ctx);
        egui::Panel::top("menu")
            .frame(
                egui::Frame::new()
                    .fill(pal.chrome)
                    .inner_margin(egui::Margin::symmetric(6, 2)),
            )
            .show(root, |ui| {
                self.menu_bar(ui, ctx);
            });
        egui::Panel::top("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(pal.toolbar)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .stroke(egui::Stroke::new(1.0, pal.border)),
            )
            .exact_size(if self.settings.show_tool_labels {
                64.0
            } else {
                48.0
            })
            .show(root, |ui| {
                if let Some(a) =
                    toolbar::show(ui, &mut self.editor, &mut self.settings, &mut self.view)
                {
                    match a {
                        ToolbarAction::Capture => self.start_capture(ctx, None),
                        ToolbarAction::CopyAll => self.copy_all(),
                        ToolbarAction::ShareClipboard => self.copy_all(),
                        ToolbarAction::ShareFile => self.save_as(),
                        ToolbarAction::ShareLibraryFolder => {
                            reveal_folder(&self.paths.library_dir());
                        }
                        ToolbarAction::CustomizeToolbar => {
                            self.dialog = Some(Dialog::CustomizeToolbar)
                        }
                    }
                }
            });

        match self.view {
            MainView::Editor => {
                egui::Panel::bottom("tray")
                    .frame(
                        egui::Frame::new()
                            .fill(pal.tray)
                            .inner_margin(egui::Margin::symmetric(8, 4)),
                    )
                    .show(root, |ui| {
                        self.status_bar(ui);
                        if self.settings.show_tray {
                            ui.separator();
                            if let Some(a) = tray::show(ui, &mut self.editor) {
                                match a {
                                    TrayAction::Close(i) => self.close_tab(i),
                                    TrayAction::Open => self.open_dialog(),
                                    TrayAction::NewImage => {
                                        self.dialog = Some(Dialog::new_image(&self.settings))
                                    }
                                    TrayAction::FromClipboard => self.new_from_clipboard(),
                                    TrayAction::Combine(src) => {
                                        if let Some(img) = self.editor.tabs.get(src).map(|t| {
                                            snapcraft_render::render(&t.doc, &Default::default())
                                                .image
                                        }) {
                                            let mut id = 0;
                                            self.editor.edit("Combine Images", |d| {
                                                id = ops::paste_image(d, img, None)
                                            });
                                            self.editor.select_only(id);
                                            self.editor.tool = Tool::Move;
                                        }
                                    }
                                }
                            }
                        }
                    });
                egui::Panel::right("properties")
                    .frame(
                        egui::Frame::new()
                            .fill(pal.panel)
                            .inner_margin(egui::Margin::symmetric(10, 4)),
                    )
                    .default_size(panels::PANEL_MIN_WIDTH)
                    // Exactly one row of Quick Styles plus the 10 px side margins.
                    .min_size(panels::PANEL_MIN_WIDTH)
                    .max_size(380.0)
                    .show(root, |ui| {
                        panels::show(
                            ui,
                            &mut self.editor,
                            &mut self.settings,
                            &mut self.right_tab,
                        );
                    });
                egui::CentralPanel::no_frame().show(root, |ui| {
                    canvas::show(ui, &mut self.editor, &mut self.settings);
                });
            }
            MainView::Library => {
                egui::CentralPanel::default().show(root, |ui| {
                    if let Some(a) = self.library_view.show(ui, self.library.as_ref()) {
                        match a {
                            LibraryAction::Open(p) => {
                                if let Some(i) = self
                                    .editor
                                    .tabs
                                    .iter()
                                    .position(|t| t.path.as_ref() == Some(&p))
                                {
                                    self.editor.activate(i);
                                    self.view = MainView::Editor;
                                } else {
                                    self.open_path(&p);
                                }
                            }
                            LibraryAction::Delete(p) => {
                                if let Some(i) = self
                                    .editor
                                    .tabs
                                    .iter()
                                    .position(|t| t.path.as_ref() == Some(&p))
                                {
                                    self.editor.tabs[i].dirty = false;
                                    self.editor.close(i);
                                }
                                if let Some(lib) = &mut self.library {
                                    let _ = lib.delete(&p);
                                }
                                self.library_view.invalidate(&p);
                            }
                            LibraryAction::RevealFolder => {
                                reveal_folder(&self.paths.library_dir());
                            }
                        }
                    }
                });
            }
        }

        self.dialogs(ctx);
        crate::ocr_ui::show(ctx, &mut self.editor);

        let title = match self.editor.tab() {
            Some(t) => format!(
                "{TITLE_PREFIX} Editor — {}{}",
                t.title(),
                if t.dirty { " •" } else { "" }
            ),
            None => format!("{TITLE_PREFIX} Editor"),
        };
        // Only on change: setting the title makes Windows request another frame,
        // so doing it every frame kept the app repainting while idle.
        if title != self.last_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }

        // Persist settings shortly after any change (Quick Styles, presets, toolbar...).
        if self.settings_checked.elapsed().as_secs_f32() > 1.0 {
            self.settings_checked = std::time::Instant::now();
            let json = serde_json::to_string(&self.settings).unwrap_or_default();
            if json != self.saved_settings {
                if !self.saved_settings.is_empty() {
                    self.settings.save(&self.paths);
                }
                self.saved_settings = json;
            }
        }

        if ctx.input(|i| i.viewport().close_requested()) {
            for i in 0..self.editor.tabs.len() {
                self.autosave(i);
            }
            self.settings.save(&self.paths);
        }
    }
}

/// Open a folder in the platform's file manager.
fn reveal_folder(path: &Path) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    if let Err(e) = std::process::Command::new(program).arg(path).spawn() {
        log::warn!("could not open {}: {e}", path.display());
    }
}
