//! The Peekture application: window layout, menus, shortcuts, dialogs and
//! file/clipboard plumbing around the Editor, Library and Capture flows.

mod clipboard;
mod commands;
mod control;
mod file_line;
mod new_image;
mod preferences;
mod status_popups;

use self::status_popups::Which;
use crate::capture::{CaptureController, Captured, TITLE_PREFIX};
use crate::editor::panels::{self, RightTab};
use crate::editor::toolbar::{self, MainView, ToolbarAction};
use crate::editor::tray::{self, TrayAction};
use crate::editor::{Editor, canvas};
use crate::library_view::{LibraryAction, LibraryView};
use crate::recovery::{Recovered, Recovery, Stamp};
use crate::roadmap;
use crate::settings::{CaptureMode, Owner, Paths, Settings, ShareTarget};
use crate::theme::{self, Palette, ThemeChoice};
use crate::updates::{self, Install, Updates, Version};
pub use commands::{Caller, Entry as CommandEntry, catalogue};
pub use control::{ControlReply, ControlRequest};
use egui::{Context, Key, RichText, ViewportCommand, vec2};
use peekture_doc::{Document, RgbaImage};
use peekture_engine::{Tool, memory, ops};
use peekture_library::Library;
use peekture_ui_common::inbox::{self, Inbox};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

/// Height of the status bar below the canvas (the reference app: 38 px at 100 %).
const STATUS_BAR_HEIGHT: f32 = 38.0;
/// Canvas column width below which the status bar shows icons only on its left:
/// Hide Recent and Tag (about 280) plus zoom and size (300) and a gap.
const STATUS_FULL_WIDTH: f32 = 620.0;

/// Events from outside the UI thread: a later launch of the Editor, the
/// Capture program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppEvent {
    /// Open these files (absolute paths; may be none) and come to the front.
    Open(Vec<PathBuf>),
    /// The Capture program put captures in the inbox: take them.
    Captured,
}

/// How the Editor asks the Capture program for a capture (in this mode, or
/// with the Capture Window's options). Without one, the Editor captures by
/// itself (tests, snapshots).
pub type CaptureLink = Box<dyn Fn(Option<CaptureMode>) -> Result<(), String>>;

/// One about a capture names it (`tab`, its id): another may be shown when the
/// user answers, as a capture just taken opens beneath the dialog
/// ([`PeektureApp::on_capture`]).
enum Dialog {
    Resize {
        tab: u64,
        w: u32,
        h: u32,
        keep: bool,
        ratio: f32,
    },
    Canvas {
        tab: u64,
        l: i32,
        t: i32,
        r: i32,
        b: i32,
    },
    About,
    /// Whether there is a newer version (Help ▸ Check for Updates…).
    Updates,
    Shortcuts,
    CustomizeToolbar,
    Preferences(preferences::Prefs),
    Message(String),
    Rename {
        tab: u64,
        name: String,
        /// Focus the name field on the first frame.
        focus: bool,
    },
    NewImage {
        w: u32,
        h: u32,
        color: egui::Color32,
    },
    /// Captures left behind by a crash (File ▸ Recover…).
    Recover,
    /// Closing with unsaved changes to files outside the Library.
    ConfirmExit,
    /// Closing these captures (tab ids), at least one of them not saved.
    ConfirmClose(Vec<u64>),
    /// "Ask for Each" in one of the two above: a question for each capture.
    AskEach(AskEach),
    /// Deleting several Library captures at once.
    ConfirmDelete(Vec<PathBuf>),
    /// Work that fits in memory but may slow the computer down: go ahead?
    SlowWork(crate::editor::SlowWork),
}

/// The questions of "Ask for Each" and the answers so far. Nothing is saved or
/// closed before the last answer, so Cancel leaves every capture open
/// (`ask_for_each_acts_after_the_last_answer`).
struct AskEach {
    /// The captures to close (tab ids); the saved ones are not asked about.
    ids: Vec<u64>,
    /// The captures asked about, and whether to save each.
    answers: Vec<(u64, bool)>,
    /// Close the window afterwards.
    exit: bool,
    /// What was shown before the questions, each asked over its capture.
    shown: (MainView, Option<u64>),
}

impl Dialog {
    fn new_image(settings: &Settings) -> Self {
        let [w, h] = settings.new_image_size;
        Dialog::NewImage {
            w: w.clamp(1, peekture_engine::commands::MAX_SIDE),
            h: h.clamp(1, peekture_engine::commands::MAX_SIDE),
            color: {
                let [r, g, b, a] = settings.new_image_color;
                egui::Color32::from_rgba_unmultiplied(r, g, b, a)
            },
        }
    }
}

pub struct PeektureApp {
    paths: Paths,
    settings: Settings,
    library: Option<Library>,
    editor: Editor,
    view: MainView,
    right_tab: RightTab,
    library_view: LibraryView,
    capture: CaptureController,
    events: Option<Receiver<AppEvent>>,
    /// Said once the open dialog is closed ([`Self::say`]).
    said_later: Option<String>,
    clipboard: clipboard::Clipboard,
    /// The clipboard as our last copy left it: something newer on it is
    /// pasted instead (`what_another_program_copied_since_is_pasted`).
    copied: Option<clipboard::Copied>,
    dialog: Option<Dialog>,
    /// Whether the dark theme is the one applied (`None` before the first frame).
    applied_dark: Option<bool>,
    /// The user chose to close despite unsaved files (or saved them).
    exit_confirmed: bool,
    /// Ctrl+V state last frame (image-only pastes never reach egui as events).
    paste_chord_down: bool,
    /// Keyboard focus has been requested once at startup.
    focus_requested: bool,
    last_title: String,
    /// Last settings written to disk (JSON) and when we last checked.
    saved_settings: String,
    settings_checked: std::time::Instant,
    /// Who runs the command in progress (see [`Caller`]).
    caller: Caller,
    /// Native file dialogs and file-manager windows may open (off in tests).
    native_ui: bool,
    /// The main window's raw handle (Windows), owner of modal windows.
    main_window: Option<isize>,
    /// Folders the control channel may read and write (canonical).
    control_roots: Vec<PathBuf>,
    control: Option<control::ControlState>,
    /// Writes unsaved captures for crash recovery (`None` once closed cleanly).
    recovery: Option<Recovery>,
    /// Whether the end of the session writes the unsaved captures at once
    /// ([`Recovery::at_session_end`]).
    session_end_hooked: bool,
    /// Captures a crashed session left behind, not yet recovered or discarded.
    recovered: Vec<Recovered>,
    /// Reads one of them (a test's own fails as it likes).
    load_copy: fn(&Path) -> peekture_io::Result<Document>,
    /// Finished captures wait here until the Editor opens them (`inbox.rs`).
    inbox: Inbox,
    /// Captures left in the inbox by an earlier run have been opened.
    inbox_swept: bool,
    /// Started by the Capture program: what waits in the inbox at start is
    /// new (shown as its capture asked), not left over.
    inbox_live_at_start: bool,
    /// Saved maximised, built without it: maximised on the first pass
    /// ([`Self::show_at_start`]).
    maximize_at_start: bool,
    /// The window cloaked at start until it is drawn maximised: its handle,
    /// the pass it was cloaked on and when.
    start_cloak: Option<(isize, u64, std::time::Instant)>,
    /// How New Capture reaches the Capture program (`None`: capture here).
    capture_link: Option<CaptureLink>,
    updates: Updates,
    /// A capture was asked for: the tab to save to the Library, once two
    /// frames after this one have begun.
    save_next: Option<(u64, u64)>,
}

/// The buttons of Save Changes?.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    Save,
    Each,
    DontSave,
    Cancel,
}

/// The buttons of Save Changes? for the captures `unsaved` (their tab ids
/// first). Enter is Save until Tab goes to another button. The buttons
/// belong to the captures listed: when another capture is asked about, or one
/// comes in, a click begun before does not count and Enter is Save again.
fn save_buttons(ui: &mut egui::Ui, unsaved: &[(u64, String, String)]) -> Option<Answer> {
    let several = unsaved.len() > 1;
    let buttons = [
        (if several { "Save All" } else { "Save" }, Answer::Save),
        ("Ask for Each", Answer::Each),
        ("Don't Save", Answer::DontSave),
        ("Cancel", Answer::Cancel),
    ];
    // A held Enter is one answer, not one to every question of "Ask for Each"
    // (`save_changes_takes_a_held_enter_once`).
    ui.input_mut(|i| {
        i.events.retain(|e| {
            use egui::{Event, Key};
            !matches!(
                e,
                Event::Key {
                    key: Key::Enter | Key::Space,
                    repeat: true,
                    ..
                }
            )
        });
    });
    let (mut answer, mut save, mut focused) = (None, None, false);
    let ids: Vec<u64> = unsaved.iter().map(|(id, ..)| *id).collect();
    ui.push_id(ids, |ui| {
        // The button Enter presses has an accent border; the theme's own mark
        // is the dark grey of a pressed button.
        let accent = Palette::get(ui.ctx()).accent;
        let widgets = &mut ui.visuals_mut().widgets;
        widgets.active = widgets.hovered;
        widgets.active.bg_stroke = egui::Stroke::new(2.0, accent);
        ui.horizontal(|ui| {
            for (label, a) in buttons {
                if a == Answer::Each && !several {
                    continue;
                }
                let r = ui.button(label);
                if r.clicked() {
                    answer = Some(a);
                }
                focused |= r.has_focus();
                save.get_or_insert(r);
            }
        });
    });
    if let Some(save) = save.filter(|_| !focused) {
        save.request_focus();
    }
    answer
}

/// What a dialog's OK button does, run once the dialog has closed.
type DialogAction = Box<dyn FnOnce(&mut PeektureApp)>;

impl PeektureApp {
    /// `locked`: this process has the Editor's lock on the data folder
    /// (`instance.rs`) and keeps it while it runs.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        events: Option<Receiver<AppEvent>>,
        open: Vec<PathBuf>,
        locked: bool,
    ) -> Self {
        Self::build(cc, events, open, Paths::detect(), locked)
    }

    /// Like [`Self::new`], with settings and the capture library under `paths`
    /// instead of the user's data folder (offscreen snapshots and tests).
    pub fn with_paths(
        cc: &eframe::CreationContext<'_>,
        events: Option<Receiver<AppEvent>>,
        open: Vec<PathBuf>,
        paths: Paths,
    ) -> Self {
        Self::build(cc, events, open, paths, false)
    }

    fn build(
        cc: &eframe::CreationContext<'_>,
        events: Option<Receiver<AppEvent>>,
        open: Vec<PathBuf>,
        paths: Paths,
        locked: bool,
    ) -> Self {
        let settings = Settings::load(&paths);
        let inbox_dir = paths.inbox_dir();
        theme::install_system_font(&cc.egui_ctx);
        // Font discovery for annotations is slow; warm it up off the UI thread.
        std::thread::spawn(|| {
            drop(peekture_render::TextEngine::global().lock());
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
            clipboard: Default::default(),
            copied: None,
            said_later: None,
            dialog: None,
            applied_dark: None,
            exit_confirmed: false,
            paste_chord_down: false,
            focus_requested: false,
            last_title: String::new(),
            saved_settings: String::new(),
            settings_checked: std::time::Instant::now(),
            caller: Caller::User,
            native_ui: true,
            main_window: None,
            control_roots: Vec::new(),
            control: None,
            recovery: None,
            session_end_hooked: false,
            recovered: Vec::new(),
            load_copy: peekture_io::load,
            inbox: Inbox::new(inbox_dir),
            inbox_swept: false,
            inbox_live_at_start: false,
            maximize_at_start: false,
            start_cloak: None,
            capture_link: None,
            updates: Updates::default(),
            save_next: None,
        };
        let recovery = Recovery::start(app.paths.root.join("recovery"), locked);
        app.recovered = recovery.find();
        app.recovery = Some(recovery);
        // Those that could not be reopened stay in the menu only.
        if app.recovered.iter().any(|r| !r.failed) {
            app.dialog = Some(Dialog::Recover);
        }
        app.editor.tool = Tool::Arrow;
        app.editor.ocr.models =
            peekture_ocr::ModelDirs::beside_program(app.paths.root.join("models"));
        // Fill the tray with the most recent captures.
        if let Some(lib) = &app.library {
            let recent: Vec<PathBuf> = lib
                .entries()
                .iter()
                .take(6)
                .map(|e| lib.path_of(e))
                .collect();
            for p in recent.into_iter().rev() {
                // One that does not fit the memory free stays in the Library.
                if let Some((w, h)) = peekture_io::file_dimensions(&p)
                    && app
                        .memory_problem(2 * memory::image_bytes(w.into(), h.into()))
                        .is_err()
                {
                    continue;
                }
                let stamp = Stamp::of(&p);
                match peekture_io::load(&p) {
                    Ok(doc) => {
                        app.open_tab(doc, Some(p), stamp);
                    }
                    Err(e) => log::warn!("{} is not shown: {e}", p.display()),
                }
            }
        }
        for p in open {
            app.open_path(&p);
        }
        app
    }

    /// The editor state, for looking at the app from outside (tests).
    pub fn editor(&self) -> &Editor {
        &self.editor
    }

    /// The editor state, for driving the app from outside (snapshots, tests).
    pub fn editor_mut(&mut self) -> &mut Editor {
        &mut self.editor
    }

    /// How many Library cards show a thumbnail (tests).
    pub fn library_thumbnails(&self) -> usize {
        self.library_view.thumbnails()
    }

    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    /// Open the Capture Window in the Editor (tests and snapshots; the real
    /// one belongs to the Capture program).
    pub fn show_capture_window(&mut self) {
        self.capture.window_open = true;
    }

    /// Send New Capture to the Capture program through `link`.
    pub fn set_capture_link(&mut self, link: CaptureLink) {
        self.capture_link = Some(link);
    }

    /// Started by the Capture program (`--take-captures`): take the inbox at
    /// start as just captured.
    pub fn take_captures_at_start(&mut self) {
        self.inbox_live_at_start = true;
    }

    /// The window was saved maximised and built without it
    /// ([`hold_back_maximize`]): maximise it on the first pass, unseen.
    pub fn maximize_at_start(&mut self) {
        self.maximize_at_start = true;
    }

    /// On the first pass of a window saved maximised: cloak it (Windows keeps
    /// composing it, off the screen) and maximise it, before anything else
    /// sends the window a command (a capture taken quietly minimises it).
    /// Then, every pass: uncloak it once it has been drawn at its size
    /// ([`reveal_now`]). Runs in `logic`, which runs on every pass, hidden or
    /// not, so the window cannot stay unseen.
    fn show_at_start(&mut self, ctx: &Context, frame: &eframe::Frame) {
        if std::mem::take(&mut self.maximize_at_start) {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let hwnd = match frame.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(w)) => Some(w.hwnd.get()),
                _ => None,
            };
            if self.native_ui
                && let Some(hwnd) = hwnd
                && peekture_capture::set_cloaked(hwnd, true)
            {
                self.start_cloak =
                    Some((hwnd, ctx.cumulative_pass_nr(), std::time::Instant::now()));
            }
            // Uncloaked, the window only shows un-maximised for a frame.
            ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
        }
        if let Some((hwnd, pass, since)) = self.start_cloak {
            let minimized = ctx.input(|i| i.viewport().minimized) == Some(true);
            let passes = ctx.cumulative_pass_nr().saturating_sub(pass);
            if reveal_now(passes, since.elapsed(), minimized) {
                if !peekture_capture::set_cloaked(hwnd, false) {
                    log::warn!("the Editor window could not be uncloaked");
                }
                self.start_cloak = None;
            } else {
                ctx.request_repaint();
            }
        }
    }

    // ------------------------------------------------------------- files

    fn open_path(&mut self, p: &Path) {
        if let Err(e) = self.open_file(p) {
            self.say(&format!("Could not open {}:\n{e}", p.display()));
        }
    }

    fn open_file(&mut self, p: &Path) -> Result<(), String> {
        self.guard_path(p)?;
        let stamp = Stamp::of(p);
        let doc = self.open_checked(p)?;
        self.open_tab(doc, Some(p.to_path_buf()), stamp);
        self.settings.push_recent(p.to_path_buf());
        self.view = MainView::Editor;
        Ok(())
    }

    /// Open `doc`, in the file `path` that was `stamp` ([`Tab::stamp`]).
    ///
    /// [`Tab::stamp`]: crate::editor::Tab::stamp
    fn open_tab(&mut self, doc: Document, path: Option<PathBuf>, stamp: Option<Stamp>) -> usize {
        let i = self.editor.open(doc, path);
        if let Some(t) = self.editor.tabs.get_mut(i) {
            t.stamp = stamp;
        }
        i
    }

    /// Read an image or capture file, if the memory it takes is free.
    fn open_checked(&self, p: &Path) -> Result<Document, String> {
        // From its header, before decoding: the decoder's buffer and the image.
        if let Some((w, h)) = peekture_io::file_dimensions(p) {
            self.memory_problem(2 * memory::image_bytes(w.into(), h.into()))?;
        }
        peekture_io::open(p).map_err(|e| e.to_string())
    }

    fn open_dialog(&mut self) {
        if !self.native_dialog_allowed() {
            return;
        }
        let files = rfd::FileDialog::new()
            .set_title("Open")
            .add_filter("Images and captures", peekture_io::OPEN_EXTENSIONS)
            .pick_files();
        for f in files.unwrap_or_default() {
            self.open_path(&f);
        }
    }

    fn is_library_path(&self, p: &Path) -> bool {
        self.library.as_ref().is_some_and(|l| l.contains(p))
    }

    /// Persist tab `i` if it belongs to the library (auto-save). A failure
    /// leaves the tab unsaved, so Close and Exit ask (`has_unsaved_file`).
    fn autosave(&mut self, i: usize) {
        if let Err(e) = self.save_to_library(i) {
            log::warn!("autosave failed: {e}");
        }
    }

    /// End what is half done in tab `i` before it is saved or closed.
    /// Typing and drags change the document before they are a step in its
    /// history, which is what tells whether it is saved: text being typed
    /// was dropped by Close, and saving halfway and undoing after it showed a
    /// capture as saved that its file did not hold
    /// (`typing_counts_when_a_capture_is_saved_or_closed`).
    ///
    /// Returns the text being typed, for [`Self::resume_typing`].
    fn settle(&mut self, i: usize) -> Option<u64> {
        if self.editor.active != Some(i) {
            return None;
        }
        let typing = self.editor.text_edit.as_ref().map(|te| te.id);
        self.editor.finish_interactions();
        typing
    }

    /// Go on typing after a save: with the text box closed but its object
    /// selected, the next Backspace deleted the object
    /// (`typing_counts_when_a_capture_is_saved_or_closed`).
    fn resume_typing(&mut self, typing: Option<u64>) {
        if let Some(id) = typing {
            self.editor.begin_text_edit(id);
        }
    }

    /// Write tab `i` to its Library file if it has changes there; `Ok` when
    /// there is nothing to write.
    fn save_to_library(&mut self, i: usize) -> Result<(), String> {
        let typing = self.settle(i);
        let done = self.write_to_library(i);
        self.resume_typing(typing);
        done
    }

    fn write_to_library(&mut self, i: usize) -> Result<(), String> {
        let Some(tab) = self.editor.tabs.get(i) else {
            return Ok(());
        };
        let Some(path) = tab.path.clone() else {
            return Ok(());
        };
        if !tab.unsaved() || !self.is_library_path(&path) {
            return Ok(());
        }
        let doc = tab.doc.clone();
        let Some(lib) = &mut self.library else {
            return Ok(());
        };
        lib.update(&path, &doc).map_err(|e| e.to_string())?;
        if let Some(t) = self.editor.tabs.get_mut(i) {
            t.mark_saved();
            t.stamp = Stamp::of(&path);
        }
        self.library_view.invalidate(&path);
        Ok(())
    }

    fn save(&mut self) {
        let Some(i) = self.editor.active else { return };
        let Some(path) = self.editor.tabs.get(i).map(|t| t.path.clone()) else {
            return;
        };
        match path {
            // It said "Saved to Library" after a failed write too
            // (`a_failed_library_save_says_so`).
            Some(p) if self.is_library_path(&p) => match self.save_to_library(i) {
                Ok(()) => self.editor.set_status("Saved to Library"),
                Err(e) => self.dialog = Some(Dialog::Message(format!("Save failed: {e}"))),
            },
            Some(p) if peekture_io::is_peekture(&p) => {
                if let Err(e) = self.save_to(i, &p) {
                    self.dialog = Some(Dialog::Message(format!("Save failed: {e}")));
                }
            }
            _ => self.save_as(),
        }
    }

    /// Save tab `i` as an editable `.peekture` file; the tab then belongs to it.
    fn save_to(&mut self, i: usize, path: &Path) -> Result<(), String> {
        self.guard_path(path)?;
        let typing = self.settle(i);
        let done = self.write_to(i, path);
        self.resume_typing(typing);
        done
    }

    fn write_to(&mut self, i: usize, path: &Path) -> Result<(), String> {
        let tab = self.editor.tabs.get_mut(i).ok_or("no such capture")?;
        peekture_io::save(&tab.doc, path).map_err(|e| e.to_string())?;
        tab.path = Some(path.to_path_buf());
        tab.mark_saved();
        tab.stamp = Stamp::of(path);
        if !self.is_library_path(path) {
            self.settings.push_recent(path.to_path_buf());
        }
        self.editor.set_status(format!("Saved {}", path.display()));
        Ok(())
    }

    /// Save the editable document under a new name; the tab then belongs to
    /// that file.
    fn save_as(&mut self) {
        if !self.native_dialog_allowed() {
            return;
        }
        let Some(i) = self.editor.active else { return };
        let Some(title) = self.editor.tabs.get(i).map(|t| t.title()) else {
            return;
        };
        let mut dlg = rfd::FileDialog::new()
            .set_title("Save As")
            .set_file_name(format!("{}.{}", title, peekture_io::EXTENSION))
            .add_filter("Peekture (editable)", &[peekture_io::EXTENSION]);
        if let Some(dir) = &self.settings.last_export_dir {
            dlg = dlg.set_directory(dir);
        }
        let Some(mut path) = dlg.save_file() else {
            return;
        };
        if !peekture_io::is_peekture(&path) {
            path = peekture_io::with_extension(&path, peekture_io::EXTENSION);
        }
        self.settings.last_export_dir = path.parent().map(Path::to_path_buf);
        if let Err(e) = self.save_to(i, &path) {
            self.dialog = Some(Dialog::Message(format!("Save failed: {e}")));
        }
    }

    /// Write the flattened image (PNG, JPEG, …); the tab keeps its file.
    fn export(&mut self) {
        if !self.native_dialog_allowed() {
            return;
        }
        let Some(title) = self.editor.tab().map(|t| t.title()) else {
            return;
        };
        let mut dlg = rfd::FileDialog::new()
            .set_title("Export")
            .set_file_name(format!("{title}.png"));
        for (name, exts) in peekture_io::EXPORT_FORMATS {
            dlg = dlg.add_filter(*name, exts);
        }
        if let Some(dir) = &self.settings.last_export_dir {
            dlg = dlg.set_directory(dir);
        }
        let Some(path) = dlg.save_file() else {
            return;
        };
        let path = peekture_io::export_path(&path);
        self.settings.last_export_dir = path.parent().map(Path::to_path_buf);
        if let Err(e) = self.export_to(&path) {
            self.dialog = Some(Dialog::Message(format!("Export failed: {e}")));
        }
    }

    /// Write the active document's flattened image to `path`.
    fn export_to(&mut self, path: &Path) -> Result<(), String> {
        self.guard_path(path)?;
        // The render, its conversion and the encoded file.
        self.memory_problem(3 * self.editor.doc().map_or(0, rendered_bytes))?;
        let doc = self.editor.doc().ok_or("No image is open.")?;
        peekture_io::export(doc, path).map_err(|e| e.to_string())?;
        self.editor
            .set_status(format!("Exported {}", path.display()));
        Ok(())
    }

    fn rename_dialog(&mut self) {
        if let Some(t) = self.editor.tab() {
            self.dialog = Some(Dialog::Rename {
                tab: t.id,
                name: t.title(),
                focus: true,
            });
        }
    }

    /// Rename the active document: its file (in the library or elsewhere),
    /// or just its name when it has none yet.
    fn rename_to(&mut self, name: &str) -> Result<(), String> {
        let i = self.editor.active.ok_or("No image is open.")?;
        let tab = self.editor.tabs.get_mut(i).ok_or("No image is open.")?;
        let Some(old) = tab.path.clone() else {
            tab.name = Some(name.to_owned());
            return Ok(());
        };
        self.guard_path(&old)?;
        self.autosave(i);
        let result = if self.is_library_path(&old) {
            match self.library.as_mut() {
                Some(lib) => lib.rename(&old, name).map_err(|e| e.to_string()),
                None => Err("the library is not available".into()),
            }
        } else {
            let ext = old.extension().map(|e| e.to_string_lossy().into_owned());
            let mut new = old.with_file_name(name);
            if let Some(ext) = ext {
                new = peekture_io::with_extension(&new, &ext);
            }
            if peekture_io::name_taken(&old, &new) {
                Err(format!("“{}” already exists", new.display()))
            } else {
                std::fs::rename(&old, &new)
                    .map(|()| new)
                    .map_err(|e| e.to_string())
            }
        };
        let new = result?;
        self.settings.recent_files.retain(|p| p != &old);
        if !self.is_library_path(&new) {
            self.settings.push_recent(new.clone());
        }
        self.library_view.invalidate(&old);
        if let Some(t) = self.editor.tabs.get_mut(i) {
            t.path = Some(new);
        }
        self.editor.set_status(format!("Renamed to {name}"));
        Ok(())
    }

    /// Reopen the captures a crash left behind, with their unsaved changes
    /// (or throw them away); returns how many opened and how many failed.
    /// Those that failed stay for another try, and are named
    /// (`a_capture_that_cannot_be_recovered_is_kept_and_named`).
    fn recover(&mut self, discard: bool) -> Result<(usize, usize), String> {
        // Reopening reads only Peekture's own files; throwing the user's
        // work away is not for a remote caller outside its folders.
        if discard {
            for r in &self.recovered {
                self.guard_path(&r.file)?;
            }
        }
        // All of them or none, for want of memory. They stay for another try.
        if !discard {
            let need: u64 = self
                .recovered
                .iter()
                .filter_map(|r| peekture_io::file_dimensions(&r.file))
                .map(|(w, h)| 2 * memory::image_bytes(w.into(), h.into()))
                .sum();
            self.memory_problem(need)?;
        }
        if discard {
            for r in std::mem::take(&mut self.recovered) {
                if let Some(rec) = &self.recovery {
                    rec.forget(&r);
                }
            }
            return Ok((0, 0));
        }
        // One at a time, each marked before it is read, and those that failed
        // before last: one that panics, or ends the program, does not keep the
        // others from being reopened, at the next start either
        // (`a_copy_that_panics_does_not_block_the_others`).
        let older = older_copies(&self.recovered);
        self.recovered.sort_by_key(|r| r.failed);
        let (mut done, mut failed) = (0, 0);
        let (mut apart, mut beside) = (Vec::new(), Vec::new());
        while let Some(r) = self.recovered.get_mut(failed) {
            if let Some(rec) = &self.recovery {
                rec.trying(r);
            }
            let (load, file) = (self.load_copy, r.file.clone());
            let doc = std::panic::catch_unwind(|| load(&file).map_err(|e| e.to_string()))
                .unwrap_or_else(|_| Err("it panicked".into()));
            match doc {
                Ok(doc) => {
                    let r = self.recovered.remove(failed);
                    let older = older.contains(&r.file);
                    let path = match older {
                        true => None,
                        false => self.place_for_copy(&r),
                    };
                    let i = self.open_tab(doc, path.clone(), r.stamp);
                    if let Some(t) = self.editor.tabs.get_mut(i) {
                        t.mark_unsaved();
                        if path.is_none() {
                            t.name = Some(match r.path {
                                Some(_) => format!("{} (recovered)", r.title),
                                None => r.title.clone(),
                            });
                        }
                        if path != r.path {
                            let list = if older { &mut beside } else { &mut apart };
                            list.push(format!("“{}”", t.title()));
                        }
                        if let Some(rec) = &self.recovery {
                            rec.reopened(&r, t.id);
                        }
                    }
                    done += 1;
                }
                Err(e) => {
                    log::warn!("recovering {} failed: {e}", file.display());
                    r.failed = true;
                    failed += 1;
                }
            }
        }
        self.view = MainView::Editor;
        if let Some(rec) = &mut self.recovery {
            // Once written anew, their old copies go.
            rec.tick(&self.editor.tabs, self.editor.half_done(), true);
        }
        let named = |mut names: Vec<String>| {
            const NAMED: usize = 5;
            let more = names.len().saturating_sub(NAMED);
            names.truncate(NAMED);
            if more > 0 {
                names.push(format!("and {more} more"));
            }
            names.join(", ")
        };
        if !apart.is_empty() {
            self.say(&format!(
                "Opened as new captures: {}. Their files, or the captures open from them, may \
                 hold newer changes, so they were left as they are. Save the new ones to keep \
                 them.",
                named(apart)
            ));
        }
        if !beside.is_empty() {
            self.say(&format!(
                "Older copies, opened as new captures: {}. There is a newer copy of each. Save \
                 the older ones only if you need them.",
                named(beside)
            ));
        }
        if failed > 0 {
            let names = self.recovered.iter().take(failed);
            let names = named(names.map(|r| format!("“{}”", r.title)).collect());
            self.say(&format!(
                "Could not be reopened: {names}. Kept for another try, or to be discarded: \
                 File > Recover…"
            ));
        }
        Ok((done, failed))
    }

    /// The file the copy `r` goes on with, or none for a new capture: its file
    /// is never overwritten with something older
    /// (`a_file_saved_after_the_copy_is_not_overwritten`). A tab showing the
    /// file as it is on disk makes way: two tabs on one file save over each
    /// other (`a_recovered_capture_takes_the_tab_of_its_file`). With its file
    /// gone, that tab has the only copy of what was in it, and stays
    /// (`a_tab_whose_file_is_gone_is_not_closed_by_recover`).
    fn place_for_copy(&mut self, r: &Recovered) -> Option<PathBuf> {
        let path = r.path.as_ref()?;
        if r.file_changed() {
            return None;
        }
        // Text being typed there is a change too.
        self.editor.finish_interactions();
        let real = path.canonicalize().ok();
        let same = |p: &PathBuf| p == path || (real.is_some() && p.canonicalize().ok() == real);
        let tabs = self.editor.tabs.iter().enumerate();
        let open: Vec<(usize, bool)> = tabs
            .filter(|(_, t)| t.path.as_ref().is_some_and(same))
            .map(|(i, t)| (i, t.unsaved()))
            .collect();
        if open.iter().any(|(_, unsaved)| *unsaved) || (!open.is_empty() && !path.is_file()) {
            return None;
        }
        for (i, _) in open.into_iter().rev() {
            self.editor.close(i);
        }
        Some(path.clone())
    }

    /// A copy of the active document as a new capture.
    fn duplicate_document(&mut self) {
        let Some(t) = self.editor.tab() else { return };
        let mut doc = t.doc.clone();
        let title = t.title();
        doc.meta.source = Some(format!("Copy of {title}"));
        let (path, problem) = self.keep_in_library(&doc);
        let stamp = path.as_deref().and_then(Stamp::of);
        self.open_tab(doc, path, stamp);
        self.editor
            .set_status(problem.unwrap_or_else(|| format!("Duplicated {title}")));
    }

    /// Write a new capture to the Library if captures go there: its file, or
    /// why there is none. The failure was dropped: the capture was in no file
    /// and nothing said so (`a_capture_the_library_did_not_take_is_told`).
    fn keep_in_library(&mut self, doc: &Document) -> (Option<PathBuf>, Option<String>) {
        if !self.settings.auto_save_to_library {
            return (None, None);
        }
        let added = match self.library.as_mut() {
            Some(l) => l.add(doc).map_err(|e| e.to_string()),
            None => Err("it is not available".to_owned()),
        };
        match added {
            Ok(path) => (Some(path), None),
            Err(e) => {
                log::warn!("a new capture was not written to the Library: {e}");
                let why = format!("The capture was not saved to the Library: {e}");
                (None, Some(why))
            }
        }
    }

    /// Move the captures in `paths` to the Recycle Bin (see
    /// [`Self::recycle`]) and say so; one that cannot be moved (another
    /// program holds it) stays, open if it was, and is named in a message.
    /// `no_file` more have none to delete, and are named too, not skipped
    /// without a word
    /// (`deleting_several_captures_keeps_the_shown_one_and_names_the_skipped`).
    fn delete_files(&mut self, paths: &[PathBuf], no_file: usize) {
        let mut failed: Vec<String> = Vec::new();
        failed.extend(paths.iter().filter_map(|p| self.recycle(p).err()));
        let moved = paths.len() - failed.len();
        let s = if moved == 1 { "" } else { "s" };
        let mut status = format!("Moved {moved} capture{s} to the Recycle Bin");
        if no_file > 0 {
            let (verb, them) = if no_file == 1 {
                ("is", "it stays")
            } else {
                ("are", "they stay")
            };
            status.push_str(&format!(
                "; {no_file} {verb} not saved to a file yet, so {them} open"
            ));
        }
        if failed.is_empty() {
            self.editor.set_status(status);
        } else {
            failed.push(format!("{status}."));
            self.say(&failed.join("\n\n"));
        }
    }

    /// Move the capture in `path` to the Recycle Bin, with the changes made
    /// where it is open
    /// (`a_capture_deleted_in_the_library_is_in_the_recycle_bin`), and close
    /// it there. One already gone only leaves the lists.
    fn recycle(&mut self, path: &Path) -> Result<(), String> {
        // The last first: closing one moves those after it.
        let mut open = Vec::new();
        for (i, t) in self.editor.tabs.iter().enumerate().rev() {
            if t.path.as_deref() == Some(path) {
                open.push(i);
            }
        }
        let in_words = |e: String| {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            format!("Could not move “{name}” to the Recycle Bin:\n{e}")
        };
        self.guard_path(path)?;
        for i in &open {
            // Not saved, not deleted: the changes would be gone.
            let elsewhere = !self.is_library_path(path) && peekture_io::is_peekture(path);
            if elsewhere && self.editor.tabs.get(*i).is_some_and(|t| t.unsaved()) {
                self.save_to(*i, path).map_err(in_words)?;
            } else {
                self.save_to_library(*i).map_err(in_words)?;
            }
        }
        if path.try_exists().map_err(|e| in_words(e.to_string()))? {
            self.recycle_file(path).map_err(in_words)?;
        }
        if self.is_library_path(path)
            && let Some(lib) = &mut self.library
        {
            lib.forget(path);
            self.library_view.invalidate(path);
        }
        self.settings.recent_files.retain(|p| p != path);
        for i in open {
            self.editor.close(i);
        }
        Ok(())
    }

    /// Move `path` to the Recycle Bin. Tests, which never fill the user's,
    /// have a folder for it, and move only files of their own.
    fn recycle_file(&self, path: &Path) -> Result<(), String> {
        if cfg!(test) || !self.native_ui {
            if !path.starts_with(&self.paths.root) {
                return Err("The file is not in the data folder.".into());
            }
            let bin = self.paths.root.join("recycled");
            // Copied, which refuses a folder: a file that cannot be moved.
            return std::fs::create_dir_all(&bin)
                .and_then(|()| std::fs::copy(path, bin.join(path.file_name().unwrap_or_default())))
                .and_then(|_| std::fs::remove_file(path))
                .map_err(|e| e.to_string());
        }
        trash::delete(path).map_err(|e| e.to_string())
    }

    /// Move the active document's file to the recycle bin and close it.
    fn move_to_recycle_bin(&mut self) -> Result<(), String> {
        let tab = self.editor.tab().ok_or("No image is open.")?;
        let path = tab.path.clone().ok_or("The capture has no file.")?;
        let title = tab.title();
        self.recycle(&path)?;
        self.editor
            .set_status(format!("Moved “{title}” to the Recycle Bin"));
        Ok(())
    }

    /// Tray ▸ Delete N Captures: the capture shown before stays shown when it
    /// was not among them.
    fn delete_many(&mut self, mut many: Vec<usize>) {
        many.sort_unstable();
        many.dedup();
        let tabs = many.iter().filter_map(|i| self.editor.tabs.get(*i));
        let (with, without): (Vec<_>, Vec<_>) =
            tabs.map(|t| t.path.clone()).partition(Option::is_some);
        let mut paths: Vec<PathBuf> = with.into_iter().flatten().collect();
        // One open twice is one file.
        paths.sort_unstable();
        paths.dedup();
        self.delete_files(&paths, without.len());
    }

    /// What the Recent Captures tray asked for, under the tray's panic guard:
    /// it ran outside it, so a panic in closing or deleting a capture (a bug)
    /// ended the program (`a_panic_in_a_tray_action_is_caught`).
    fn tray_action(&mut self, ctx: &Context, a: TrayAction) {
        self.guarded("Recent Captures", |app| app.tray_action_unguarded(ctx, a));
    }

    /// Files dropped onto the window, opened under a panic guard: a bug in
    /// opening one ended the program (`a_panic_opening_a_file_is_caught`).
    fn open_dropped(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        self.guarded("Open", |app| {
            for p in paths {
                app.open_path(&p);
            }
        });
    }

    /// What the Library view asked for, under the Library's panic guard: it
    /// ran outside it (`a_panic_opening_a_file_is_caught`).
    fn library_action(&mut self, a: LibraryAction) {
        self.guarded("Library", |app| match a {
            LibraryAction::Open(paths) => {
                for p in paths {
                    if let Some(i) = app
                        .editor
                        .tabs
                        .iter()
                        .position(|t| t.path.as_ref() == Some(&p))
                    {
                        app.editor.activate(i);
                        app.view = MainView::Editor;
                    } else {
                        app.open_path(&p);
                    }
                }
            }
            LibraryAction::Copy(path) => app.copy_from_library(&path),
            // One goes at once; several are confirmed.
            LibraryAction::Delete(paths) if paths.len() > 1 => {
                app.dialog = Some(Dialog::ConfirmDelete(paths));
            }
            LibraryAction::Delete(paths) => app.delete_files(&paths, 0),
            LibraryAction::RevealFolder => {
                app.reveal_folder(&app.paths.library_dir());
            }
        });
    }

    fn tray_action_unguarded(&mut self, ctx: &Context, a: TrayAction) {
        match a {
            TrayAction::Close(i) => self.close_tab(i),
            TrayAction::CloseAll => self.close_tabs(0..self.editor.tabs.len()),
            TrayAction::CloseOthers(keep) => {
                self.close_tabs((0..self.editor.tabs.len()).filter(|i| !keep.contains(i)));
            }
            TrayAction::CloseMany(many) => self.close_tabs(many),
            TrayAction::DeleteMany(many) => self.delete_many(many),
            TrayAction::Copy(i) => {
                self.editor.activate(i);
                self.invoke(ctx, "edit.copyAll");
            }
            TrayAction::Paste(i) => {
                self.editor.activate(i);
                self.invoke(ctx, "edit.paste");
            }
            TrayAction::Rename(i) => {
                self.editor.activate(i);
                self.invoke(ctx, "file.rename");
            }
            TrayAction::Duplicate(i) => {
                self.editor.activate(i);
                self.invoke(ctx, "file.duplicate");
            }
            TrayAction::Delete(i) => self.delete_one(ctx, i),
            TrayAction::OpenLocation(i) => {
                if let Some(dir) = self
                    .editor
                    .tabs
                    .get(i)
                    .and_then(|t| t.path.as_ref())
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf)
                {
                    self.reveal_folder(&dir);
                }
            }
            TrayAction::Details(i) => {
                if let Some(t) = self.editor.tabs.get(i) {
                    let path = t
                        .path
                        .as_ref()
                        .map_or_else(|| "not saved yet".to_owned(), |p| p.display().to_string());
                    self.dialog = Some(Dialog::Message(format!(
                        "{}\n{} × {} px\nFile: {path}",
                        t.title(),
                        t.doc.width(),
                        t.doc.height()
                    )));
                }
            }
            TrayAction::Size(s) => self.settings.tray_size = s,
            TrayAction::Library => self.invoke(ctx, "view.library"),
            TrayAction::Combine(src) => {
                // A full render of it, pasted as a layer.
                let need = self.editor.tabs.get(src).map_or(0, |t| {
                    4 * memory::image_bytes(t.doc.width().into(), t.doc.height().into())
                });
                if self.editor.room_for(need)
                    && let Some(img) = self
                        .editor
                        .tabs
                        .get(src)
                        .map(|t| peekture_render::render(&t.doc, &Default::default()).image)
                {
                    let mut id = 0;
                    if self
                        .editor
                        .edit_placing("Combine Images", |d| id = ops::paste_image(d, img, None))
                    {
                        self.editor.select_only(id);
                        self.editor.set_tool(Tool::Move);
                    }
                }
            }
        }
    }

    /// Tray ▸ Delete: move capture `i`'s file to the Recycle Bin. The capture
    /// shown stays shown, as with Delete N Captures.
    fn delete_one(&mut self, ctx: &Context, i: usize) {
        let shown = self.editor.tab().map(|t| t.id);
        self.editor.activate(i);
        self.invoke(ctx, "file.moveToRecycleBin");
        self.show_again(shown);
    }

    /// Show the capture with id `shown` again, if it is still open.
    fn show_again(&mut self, shown: Option<u64>) {
        if let Some(j) = shown.and_then(|id| self.editor.tabs.iter().position(|t| t.id == id)) {
            self.editor.activate(j);
        }
    }

    /// Add image files to the library without opening them.
    fn import_to_library(&mut self) {
        if !self.native_dialog_allowed() {
            return;
        }
        let Some(files) = rfd::FileDialog::new()
            .set_title("Import to Library")
            .add_filter("Images and captures", peekture_io::OPEN_EXTENSIONS)
            .pick_files()
        else {
            return;
        };
        match self.import_files(&files) {
            Ok((done, failed)) if failed.is_empty() => self
                .editor
                .set_status(format!("Imported {done} file(s) to the Library")),
            Ok((done, failed)) => {
                self.dialog = Some(Dialog::Message(format!(
                    "Imported {done} file(s). These failed:\n{}",
                    failed.join("\n")
                )))
            }
            Err(e) => self.dialog = Some(Dialog::Message(e)),
        }
    }

    /// Add `files` to the library: how many were added, and what failed.
    fn import_files(&mut self, files: &[PathBuf]) -> Result<(usize, Vec<String>), String> {
        for f in files {
            self.guard_path(f)?;
        }
        if self.library.is_none() {
            return Err("The library is not available.".into());
        }
        let (mut done, mut failed) = (0, Vec::new());
        for f in files {
            let added = self.open_checked(f).and_then(|mut d| {
                if d.meta.source.is_none() {
                    d.meta.source = f.file_name().map(|n| n.to_string_lossy().into_owned());
                }
                let lib = self
                    .library
                    .as_mut()
                    .ok_or("The library is not available.")?;
                lib.add(&d).map_err(|e| e.to_string())
            });
            match added {
                Ok(_) => done += 1,
                Err(e) => failed.push(format!("{}: {e}", f.display())),
            }
        }
        Ok((done, failed))
    }

    /// Tab `i` has changes no file holds, or is in no file at all (see
    /// [`crate::editor::Tab::new`]). Callers autosave first, so a Library
    /// capture counts only when its autosave failed: then Close and Exit ask
    /// instead of dropping its changes and its recovery copy
    /// (`a_library_capture_whose_autosave_failed_is_not_closed_unasked`).
    fn has_unsaved_file(&self, i: usize) -> bool {
        self.editor.tabs.get(i).is_some_and(|t| t.unsaved())
    }

    /// Tabs with changes no file holds (see `has_unsaved_file`).
    fn unsaved_files(&self) -> Vec<usize> {
        (0..self.editor.tabs.len())
            .filter(|&i| self.has_unsaved_file(i))
            .collect()
    }

    /// The window is to close: save what saves itself, and ask about the
    /// changes left (files outside the Library, or a failed Library write).
    /// Part of `logic`: a minimised or covered window draws no `ui`, and closed
    /// from the taskbar without asking. The question then brings the window up
    /// (`closing_a_minimised_window_asks_and_shows_it`).
    fn close_requested(&mut self, ctx: &Context) {
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        for i in 0..self.editor.tabs.len() {
            self.autosave(i);
        }
        if !self.exit_confirmed && !self.unsaved_files().is_empty() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            self.dialog = Some(Dialog::ConfirmExit);
            return;
        }
        if self.updates.restarting.take().is_some()
            && let Install::Ready(plan) = &self.updates.install
            && let Err(e) = updates::install::start(plan)
        {
            // Still open: closed, it would not come back.
            log::error!("the update did not start: {e}");
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            // "Don't Save" was for this exit, not for a later one.
            self.exit_confirmed = false;
            self.updates.install = Install::Failed(e);
            self.dialog = Some(Dialog::Updates);
            return;
        }
        self.settings.save_as(&self.paths, Owner::Editor);
        // A clean exit: nothing to recover next time.
        if let Some(r) = self.recovery.take() {
            r.finish();
        }
    }

    /// Close for the downloaded update, which starts Peekture again.
    fn restart_for_update(&mut self, ctx: &Context) {
        self.updates.restarting = Some(RESTART_FRAMES);
        self.dialog = None;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    /// Every frame, after [`Self::close_requested`]: ask about a new version,
    /// close when it is downloaded, and notice when the user stays after all
    /// (`staying_open_keeps_the_update_for_later`).
    fn poll_update(&mut self, ctx: &Context) {
        if self.updates.fetched() {
            self.restart_for_update(ctx);
        } else if let Some(left) = self.updates.restarting {
            if self.dialog.is_some() {
                self.updates.restarting = Some(RESTART_FRAMES);
            } else {
                self.updates.restarting = left.checked_sub(1);
                ctx.request_repaint();
            }
        }
        // Not over anything else, nor in the middle of an edit or of typing.
        let free = !self.editor_covered(ctx)
            && !ctx.text_edit_focused()
            && self.editor.text_edit.is_none()
            && self.editor.half_done().is_none()
            && !ctx.input(|i| i.pointer.any_down());
        let failed = matches!(self.updates.install, Install::Failed(_));
        if free && (failed || self.updates.asks(&mut self.settings)) {
            self.dialog = Some(Dialog::Updates);
        }
    }

    /// Close the window now, without asking about unsaved files again.
    fn exit_now(&mut self, ctx: &Context) {
        self.exit_confirmed = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    /// Save every capture with unsaved changes (Save As for those without a
    /// `.peekture` file), then close if nothing is left unsaved. Stops at the
    /// first that is not saved: a cancelled Save As cancels the rest.
    fn save_all_and_exit(&mut self, ctx: &Context) {
        for i in self.unsaved_files() {
            self.editor.activate(i);
            self.save();
            if self.has_unsaved_file(i) {
                break;
            }
        }
        if self.unsaved_files().is_empty() {
            // Not `exit_now`: a capture taken meanwhile is asked about.
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            self.editor
                .set_status("Not every capture was saved, so Peekture stays open.");
        }
    }

    /// Every frame: recovery copies of what no file holds. Not during an eraser
    /// stroke: the copy shares its pixels with the capture, so each dab would
    /// first copy the whole image
    /// (`an_eraser_stroke_does_not_copy_the_image_at_each_dab`).
    fn keep_recovery(&mut self) {
        if matches!(self.editor.drag, crate::editor::Drag::Erase { .. }) {
            return;
        }
        if let Some(r) = &mut self.recovery {
            r.tick(&self.editor.tabs, self.editor.half_done(), false);
        }
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        self.editor.tabs.iter().position(|t| t.id == id)
    }

    /// Do `f` on the capture with id `tab`, shown again if another one is; when
    /// it was closed meanwhile, say so and do nothing
    /// (`a_dialog_stays_with_its_capture`).
    fn on_capture(&mut self, tab: u64, f: impl FnOnce(&mut Self)) {
        match self.index_of(tab) {
            Some(i) => {
                self.editor.activate(i);
                f(self);
            }
            None => self
                .editor
                .set_status("The capture was closed: nothing was changed"),
        }
    }

    /// Close several captures. When any is not saved, one question is asked
    /// for all of them, and nothing closes before the answer
    /// (`closing_several_unsaved_captures_asks_once`).
    fn close_tabs(&mut self, many: impl IntoIterator<Item = usize>) {
        let (mut ids, mut unsaved) = (Vec::new(), false);
        for i in many {
            self.autosave(i);
            unsaved |= self.has_unsaved_file(i);
            ids.extend(self.editor.tabs.get(i).map(|t| t.id));
        }
        if unsaved {
            self.dialog = Some(Dialog::ConfirmClose(ids));
        } else {
            self.close_each(&ids, |app, i| {
                app.editor.close(i);
            });
        }
    }

    /// Start the questions of "Ask for Each", for captures `ids` or, on
    /// exit (`None`), for all that are not saved.
    fn ask_each(&mut self, ids: Option<Vec<u64>>) {
        let exit = ids.is_none();
        let ids = ids.unwrap_or_else(|| {
            let unsaved = self.unsaved_files().into_iter();
            unsaved
                .filter_map(|i| self.editor.tabs.get(i).map(|t| t.id))
                .collect()
        });
        let shown = (self.view, self.editor.tab().map(|t| t.id));
        self.dialog = Some(Dialog::AskEach(AskEach {
            ids,
            answers: Vec::new(),
            exit,
            shown,
        }));
    }

    /// The capture "Ask for Each" asks about now: the first not saved and not
    /// answered, so one closed or saved meanwhile is passed over.
    fn question(&self, ask: &AskEach) -> Option<u64> {
        let open = |id: &u64| self.index_of(*id).is_some_and(|i| self.has_unsaved_file(i));
        let asked = |id: &u64| ask.answers.iter().any(|(a, _)| a == id);
        ask.ids.iter().copied().find(|id| open(id) && !asked(id))
    }

    /// Every frame before the dialog is drawn: show the capture "Ask for
    /// Each" asks about (also when another one came in and was shown), or, with
    /// no question left, do as answered.
    fn ask_next(&mut self, ctx: &Context) {
        let question = match &self.dialog {
            Some(Dialog::AskEach(ask)) => self.question(ask),
            _ => return,
        };
        if question.is_some() {
            if question != self.editor.tab().map(|t| t.id) {
                // The canvas is drawn already.
                ctx.request_repaint();
            }
            self.view = MainView::Editor;
            self.show_again(question);
        } else if let Some(Dialog::AskEach(ask)) = self.dialog.take() {
            let exit = ask.exit;
            if self.answer_each(&ask) && exit {
                // Not `exit_now`, as in `save_all_and_exit`.
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    /// Every question of "Ask for Each" is answered: save, then close.
    /// Returns whether all went as answered. Saving comes first and stops at the
    /// first capture not saved, so that nothing is thrown away before.
    fn answer_each(&mut self, ask: &AskEach) -> bool {
        self.view = ask.shown.0;
        self.show_again(ask.shown.1);
        let save = |id: u64| ask.answers.contains(&(id, true));
        let mut ids = ask.ids.clone();
        ids.sort_by_key(|id| !save(*id));
        self.close_each(&ids, |app, i| {
            if app.editor.tabs.get(i).is_some_and(|t| save(t.id)) {
                app.save_and_close(i);
            } else {
                app.editor.close(i);
            }
        })
    }

    /// Close captures `ids` with `close`, the unsaved ones first. Stops at the
    /// first that stays open (Cancel, or not saved), so that the others stay
    /// too. Returns whether all are closed.
    fn close_each(&mut self, ids: &[u64], close: impl Fn(&mut Self, usize)) -> bool {
        let mut ids = ids.to_vec();
        ids.sort_by_key(|id| !self.index_of(*id).is_some_and(|i| self.has_unsaved_file(i)));
        for id in ids {
            if let Some(i) = self.index_of(id) {
                close(self, i);
            }
            if self.index_of(id).is_some() {
                return false;
            }
        }
        true
    }

    /// Close tab `i`, asking first when it is not saved.
    fn close_tab(&mut self, i: usize) {
        self.close_tabs([i]);
    }

    /// "Save" before closing: save tab `i`, and close it only when
    /// the save happened. A cancelled Save As or a failed write closed it
    /// anyway, its recovery copy with it, and the changes were lost
    /// (`save_closes_a_capture_only_once_it_is_saved`). The capture shown
    /// before stays shown (saving shows tab `i`; closing it showed its
    /// neighbour).
    fn save_and_close(&mut self, i: usize) {
        let shown = self.editor.tab().map(|t| t.id);
        let closing = self.editor.tabs.get(i).map(|t| t.id);
        self.editor.activate(i);
        self.save();
        if self.has_unsaved_file(i) {
            self.editor
                .set_status("The capture was not saved, so it stays open.");
            return;
        }
        self.editor.close(i);
        if shown != closing
            && let Some(j) = shown.and_then(|id| self.editor.tabs.iter().position(|t| t.id == id))
        {
            self.editor.activate(j);
        }
    }

    // --------------------------------------------------------- clipboard

    /// Puts `img` on the clipboard; true when it worked.
    fn copy_image(&mut self, img: &RgbaImage) -> bool {
        match self.clipboard.set_image(img) {
            Ok(()) => {
                self.editor.set_status("Copied to clipboard");
                true
            }
            Err(e) => {
                self.editor.set_status(format!("Clipboard error: {e}"));
                false
            }
        }
    }

    /// Copy the whole capture: a flat picture for other programs, picture and
    /// objects for Peekture. False when it was not copied.
    fn copy_all(&mut self) -> bool {
        let Some(doc) = self.editor.doc().cloned() else {
            return false;
        };
        self.copy_document(doc)
    }

    /// Copy a capture of the Library as it is in its tab, or else its file.
    fn copy_from_library(&mut self, path: &Path) {
        let mut tabs = self.editor.tabs.iter();
        let open = tabs.find(|t| t.path.as_deref() == Some(path));
        let doc = match open.map(|t| t.doc.clone()) {
            Some(doc) => Ok(doc),
            None => self.guard_path(path).and_then(|()| self.open_checked(path)),
        };
        match doc {
            // The Library has no status bar: a refused copy looked like one
            // that worked (`a_failed_copy_in_the_library_says_so`).
            Ok(doc) => {
                let before = self.editor.copied_at;
                self.copy_document(doc);
                if self.editor.copied_at == before
                    && let Some((why, _)) = self.editor.status.clone()
                {
                    self.say(&why);
                }
            }
            Err(e) => self.say(&format!("Could not copy {}:\n{e}", path.display())),
        }
    }

    fn copy_document(&mut self, doc: Document) -> bool {
        if let Some(why) = peekture_render::undrawable(&doc) {
            self.editor.set_status(format!("Not copied: {why}"));
            return false;
        }
        if !self.editor.room_for(3 * rendered_bytes(&doc)) {
            return false;
        }
        let img = peekture_render::render(&doc, &Default::default()).image;
        let copied = self.copy_image(&img);
        if copied {
            self.editor.copied_at = Some(std::time::Instant::now());
        }
        self.editor.copy_whole(doc);
        let picture = copied.then_some(&img);
        self.copied = Some(clipboard::Copied::now(&self.clipboard, picture));
        true
    }

    /// Copy what is selected: objects, or the whole capture after Select All.
    /// False when nothing was copied.
    fn copy_selection(&mut self) -> bool {
        if self.editor.everything_selected() {
            return self.copy_all();
        }
        if !self.editor.copy_selected() {
            return false;
        }
        let img = self.selected_image().filter(|img| self.copy_image(img));
        self.copied = Some(clipboard::Copied::now(&self.clipboard, img.as_ref()));
        true
    }

    /// Paste what was copied last: objects or a capture copied here, or an
    /// image another program put on the clipboard since. Not our old copy when
    /// the clipboard holds something else by now. The Editor is shown for it.
    fn paste(&mut self) {
        use clipboard::Holds;
        let open = self.editor.active.is_some();
        let whole = self.editor.clipboard_whole.clone();
        let holds = if whole.is_some() || (open && !self.editor.clipboard_objects.is_empty()) {
            let copied = self.copied.as_ref();
            copied.map_or(Holds::Copy, |c| c.since(&self.clipboard))
        } else {
            self.clipboard.image().map_or(Holds::NoImage, Holds::Image)
        };
        let done = match (holds, whole) {
            (Holds::NoImage, _) => {
                self.editor.set_status("The clipboard holds no image");
                return;
            }
            (Holds::Image(img), _) => self.paste_image_data(img),
            (Holds::Copy, Some(copy)) => self.paste_capture(copy),
            (Holds::Copy, None) => {
                self.editor.paste_object();
                Ok(())
            }
        };
        self.view = MainView::Editor;
        if let Err(e) = done {
            self.dialog = Some(Dialog::Message(e));
        }
    }

    /// Paste a copied capture with its objects, where [`Self::paste_image_data`]
    /// puts a picture.
    fn paste_capture(&mut self, copy: Document) -> Result<(), String> {
        let (w, h) = (u64::from(copy.width()), u64::from(copy.height()));
        if self.editor.active.is_none() {
            self.memory_problem(2 * memory::image_bytes(w, h))?;
            self.new_from_document(copy, Some("Clipboard".into()));
            return Ok(());
        }
        // As a pasted picture; drawing it first takes two more.
        let (w, h) = peekture_render::effects_size(w, h, &copy.effects);
        let pictures = if ops::paste_draws(&copy) { 4 } else { 2 };
        self.memory_problem(pictures * memory::image_bytes(w, h))?;
        self.editor.paste_whole(copy);
        Ok(())
    }

    /// Paste `img` into the open capture as an object, or as a new capture
    /// when none is open; refused when larger than Peekture allows.
    pub(crate) fn paste_image_data(&mut self, img: RgbaImage) -> Result<(), String> {
        Self::image_allowed(&img)?;
        // Pasted into a capture: its layer, and a rendered canvas.
        self.memory_problem(2 * memory::image_bytes(img.width().into(), img.height().into()))?;
        if self.editor.active.is_some() {
            let mut id = 0;
            let at = self.editor.view_center();
            if self
                .editor
                .edit_placing("Paste Image", |d| id = ops::paste_image(d, img, at))
            {
                self.editor.select_only(id);
                self.editor.set_tool(Tool::Move);
            }
        } else {
            self.new_from_image(img, Some("Clipboard".into()));
        }
        Ok(())
    }

    /// An image from outside (the clipboard) within the size Peekture allows
    /// (`size_allowed`): a larger one went in unchecked, and every render of
    /// it could run out of memory (`a_clipboard_image_too_large_is_refused`).
    pub(crate) fn image_allowed(img: &RgbaImage) -> Result<(), String> {
        let (w, h) = (u64::from(img.width()), u64::from(img.height()));
        if peekture_engine::commands::size_allowed(w, h) {
            Ok(())
        } else {
            Err(format!(
                "The image on the clipboard is too large: {}",
                peekture_engine::commands::size_problem(w, h)
            ))
        }
    }

    /// Why work needing `need` bytes cannot be done with the memory free.
    fn memory_problem(&self, need: u64) -> Result<(), String> {
        match memory::problem(need, (self.editor.memory)()) {
            Some(why) => Err(why),
            None => Ok(()),
        }
    }

    /// A new image of one colour; refused, before allocating, beyond what
    /// commands may produce (`size_allowed`).
    fn new_blank(&mut self, w: u32, h: u32, c: egui::Color32) -> Result<(), String> {
        let (w, h) = (w.max(1), h.max(1));
        if !peekture_engine::commands::size_allowed(w.into(), h.into()) {
            return Err(peekture_engine::commands::size_problem(w.into(), h.into()));
        }
        self.memory_problem(memory::image_bytes(w.into(), h.into()))?;
        let [r, g, b, a] = c.to_srgba_unmultiplied();
        let img = RgbaImage::from_pixel(w, h, image::Rgba([r, g, b, a]));
        self.new_from_image(img, Some("New Image".into()));
        // Blank, it is nothing to lose, in a file or not: no question until
        // something is on it (`a_capture_in_no_file_is_not_closed_unasked`).
        if let Some(t) = self.editor.tab_mut() {
            t.mark_saved();
        }
        Ok(())
    }

    /// Open `img` as a new capture, kept in the Library if captures go
    /// there. Why it could not be is said in the status bar, and returned
    /// for a caller that sets another status after it.
    fn new_from_image(&mut self, img: RgbaImage, source: Option<String>) -> Option<String> {
        self.new_from_document(Document::new(img), source)
    }

    /// [`Self::new_from_image`] with objects on it.
    fn new_from_document(&mut self, mut doc: Document, source: Option<String>) -> Option<String> {
        doc.meta = peekture_doc::CaptureMeta {
            captured_at: Some(peekture_library::time::rfc3339(
                &peekture_library::time::now(),
            )),
            source,
            ..Default::default()
        };
        let (path, problem) = self.keep_in_library(&doc);
        let stamp = path.as_deref().and_then(Stamp::of);
        self.open_tab(doc, path, stamp);
        self.view = MainView::Editor;
        if let Some(why) = &problem {
            self.editor.set_status(why.clone());
        }
        problem
    }

    // ------------------------------------------------------------ capture

    fn start_capture(&mut self, ctx: &Context, mode: Option<CaptureMode>) {
        let mut o = self.settings.capture;
        if let Some(m) = mode {
            o.mode = m;
            o.delay_secs = 0;
        }
        self.editor.finish_interactions();
        if let Some(link) = &self.capture_link {
            if let Err(e) = link(mode) {
                self.dialog = Some(Dialog::Message(format!("Capture failed: {e}")));
            }
            // Saving a large image takes a while: the capture is not kept
            // waiting for it.
            let frame = ctx.cumulative_frame_nr();
            self.save_next = self.editor.tab().map(|t| (t.id, frame));
            ctx.request_repaint();
            return;
        }
        if let Some(i) = self.editor.active {
            self.autosave(i);
        }
        self.capture.start(ctx, o);
    }

    /// A capture taken here (no Capture program: tests, snapshots) goes
    /// through the inbox like one from the Capture program, then straight
    /// back out.
    fn on_captured(&mut self, ctx: &Context, c: Captured) {
        let meta = inbox::Meta::of(&c.options, c.source);
        if meta.copies_image(&c.options) {
            self.copy_image(&c.image);
        }
        match self.inbox.put(&c.image, &meta) {
            Ok(_) => self.take_from_inbox(ctx, true),
            Err(e) => {
                // Never lose a capture over the inbox: open it directly.
                log::warn!("capture inbox unavailable ({e}); opening the capture directly");
                self.deliver(ctx, c.image, meta);
            }
        }
    }

    /// Open the captures waiting in the inbox, oldest first, then delete
    /// them there. `live`: just captured, so the window does what the capture
    /// asked for; otherwise left over from an earlier run (opened as tabs).
    ///
    /// Not once the user chose to exit without saving: that was about the
    /// captures open then. A later one stays in the inbox for the next start
    /// (`a_capture_taken_while_exiting_is_not_lost`).
    fn take_from_inbox(&mut self, ctx: &Context, live: bool) {
        if self.exit_confirmed {
            return;
        }
        let (mut left_over, mut unreadable) = (0, 0);
        let mut too_large = None;
        let mut not_kept = None;
        for p in self.inbox.pending() {
            // Not decoded when it does not fit the memory free: it stays in the
            // inbox (not set aside as unreadable) for when there is room.
            if let Some((w, h)) = peekture_io::file_dimensions(p.image_path())
                && let Err(why) = self.memory_problem(2 * memory::image_bytes(w.into(), h.into()))
            {
                too_large = Some(why);
                continue;
            }
            match p.read() {
                Ok((image, meta)) => {
                    let problem = if live || meta.grab_text {
                        self.deliver(ctx, image, meta)
                    } else {
                        left_over += 1;
                        self.new_from_image(image, meta.source)
                    };
                    not_kept = problem.or(not_kept);
                    // The inbox lets go of it once it is in another file: the
                    // Library's, or a recovery copy, made now and not in 20 s
                    // (`a_capture_in_no_file_has_a_recovery_copy_at_once`).
                    if self.newest_is_on_disk() {
                        p.remove();
                    } else {
                        p.set_aside();
                        let kept = format!("Its image is kept in {}.", self.inbox.dir().display());
                        not_kept = Some(match not_kept {
                            Some(why) => format!("{why} {kept}"),
                            None => format!("The capture is in no file yet. {kept}"),
                        });
                    }
                }
                Err(e) => {
                    log::error!("capture {} unreadable: {e}", p.image_path().display());
                    p.set_aside();
                    unreadable += 1;
                }
            }
        }
        let plural = |n: usize| if n == 1 { "capture" } else { "captures" };
        let mut said = Vec::new();
        if unreadable > 0 {
            said.push(format!(
                "{unreadable} {} could not be read; kept in {}",
                plural(unreadable),
                self.inbox.dir().display()
            ));
        } else if left_over > 0 {
            said.push(format!(
                "Opened {left_over} {} waiting in the inbox",
                plural(left_over)
            ));
        }
        if let Some(why) = not_kept {
            // As below: the window may be minimised, or behind others.
            if live {
                self.tell(ctx, &why);
            }
            said.push(why);
        }
        if let Some(why) = too_large {
            let waits = format!(
                "A capture waits in {} until there is room for it. {why}",
                self.inbox.dir().display()
            );
            // Just taken: the Editor comes forward and says so, not only a
            // line in a status bar that may be behind other windows.
            if live {
                self.tell(ctx, &waits);
            }
            said.push(waits);
        }
        if !said.is_empty() {
            self.editor.set_status(said.join(" · "));
        }
    }

    /// Show a message, after one already shown. Another dialog stays, as the
    /// message would drop what was entered there: it is shown after that
    /// (`a_message_waits_for_the_open_dialog`).
    fn say(&mut self, message: &str) {
        let text = match &mut self.dialog {
            Some(Dialog::Message(m)) => m,
            Some(_) => self.said_later.get_or_insert_default(),
            None => {
                self.dialog = Some(Dialog::Message(message.to_owned()));
                return;
            }
        };
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(message);
    }

    /// [`Self::say`] and come forward. The status bar says it too.
    fn tell(&mut self, ctx: &Context, message: &str) {
        self.say(message);
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// Whether the capture just opened is in a file; one in no file gets its
    /// recovery copy here.
    fn newest_is_on_disk(&mut self) -> bool {
        let editing = self.editor.half_done();
        let Some(t) = self.editor.tab() else {
            return false;
        };
        if t.path.is_some() {
            return true;
        }
        self.recovery.as_mut().is_some_and(|rec| {
            rec.tick(&self.editor.tabs, editing, true);
            rec.has_copy(t)
        })
    }

    /// Open a capture the way its options ask: to the front, minimised, or
    /// straight to Export. A Grab Text capture opens like any other, to the
    /// front, and its text is recognised and shown in the Grab Text window
    /// (`a_grab_text_capture_opens_and_shows_its_text`). Returns why it is
    /// not in the Library, as [`Self::new_from_image`].
    fn deliver(&mut self, ctx: &Context, image: RgbaImage, meta: inbox::Meta) -> Option<String> {
        if meta.grab_text {
            crate::ocr_ui::grab_text_image(&mut self.editor, image.clone());
            let problem = self.new_from_image(image, meta.source);
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            return problem;
        }
        let problem = self.new_from_image(image, meta.source);
        if !meta.preview_in_editor && meta.share != ShareTarget::File {
            // Still keep it in the library/tray, just don't pull focus.
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            return problem;
        }
        if meta.share == ShareTarget::File {
            self.export();
        }
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        problem
    }

    // ---------------------------------------------------------- shortcuts

    /// Something is over the editor: one of our dialogs, Grab Text, any other
    /// modal, a menu, a context menu, an open combo box or a status-bar
    /// popover. The canvas then takes no keys (`editor::canvas_keys`).
    fn editor_covered(&self, ctx: &Context) -> bool {
        self.dialog.is_some()
            || self.editor.ocr.window_open()
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || egui::Popup::is_any_open(ctx)
            || status_popups::any_open(ctx)
    }

    fn shortcuts(&mut self, ctx: &Context) {
        // A focused button or drop-down takes no Ctrl shortcut: after a pick
        // with the keyboard they waited until it lost the focus
        // (`ctrl_shortcuts_work_right_after_a_pick_with_the_keyboard`).
        let typing = ctx.text_edit_focused() || self.editor.text_edit.is_some();
        self.command_shortcuts(ctx, typing);
        if typing {
            return;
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
        let selected = self.command_enabled("edit.copy").is_ok();
        let id = match (copy_all, cut, copy) {
            (true, _, _) => Some("edit.copyAll"),
            (_, true, _) if selected => Some("edit.cut"),
            (_, _, true) if selected => Some("edit.copy"),
            (_, _, true) if self.view == MainView::Editor => Some("edit.copyAll"),
            _ => None,
        };
        if let Some(id) = id.filter(|id| self.command_enabled(id).is_ok()) {
            self.invoke(ctx, id);
        }
        // egui drops Ctrl+V entirely when the clipboard holds only an image,
        // so also watch the physical key chord.
        // The real keyboard: not in tests, which run while the user types.
        let chord =
            self.native_ui && ctx.input(|i| i.focused) && peekture_capture::paste_chord_down();
        let paste = paste || (chord && !self.paste_chord_down);
        self.paste_chord_down = chord;
        if paste {
            self.invoke(ctx, "edit.paste");
        }
    }

    /// The selection as other programs get it, when an Image layer is in it:
    /// its pixels, or, of several objects, what they look like together. A blur
    /// over the layer is drawn, selected or not: other programs would get what
    /// it covers (`a_pasted_capture_copied_again_keeps_its_blur`,
    /// `a_layer_copied_alone_keeps_what_a_blur_hides`).
    fn selected_image(&mut self) -> Option<RgbaImage> {
        let ids = self.editor.selection();
        let layer = |id: &u64| match &self.editor.doc()?.get(*id)?.kind {
            peekture_doc::ObjectKind::Image { pixels, .. } => Some(pixels.clone()),
            _ => None,
        };
        let first = ids.iter().find_map(layer)?;
        if ids.len() == 1 && ops::blurs_over(self.editor.doc()?, &ids).is_empty() {
            return Some((*first).clone());
        }
        if !self.editor.room_for(4 * self.editor.image_bytes()) {
            return None;
        }
        ops::picture_of(self.editor.doc()?, &ids)
    }

    // --------------------------------------------------------------- menus

    fn menu_bar(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        use crate::dropdown::menu_button;
        egui::MenuBar::new().ui(ui, |ui| {
            let mut bar: Vec<egui::Response> = Vec::new();
            bar.push(menu_button(ui, "File", |ui| {
                ui.menu_button("New", |ui| {
                    self.menu_command(ui, "file.newImage", None);
                    self.menu_command(ui, "file.newCapture", None);
                    self.menu_command(ui, "file.newFromClipboard", None);
                });
                roadmap::TEMPLATES.menu_item(ui, "Create Image from Template…", "Ctrl+Alt+T");
                self.menu_command(ui, "file.open", None);
                self.menu_command(ui, "file.recover", None);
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
                for id in ["file.save", "file.saveAs", "file.rename", "file.duplicate"] {
                    self.menu_command(ui, id, None);
                }
                ui.separator();
                self.menu_command(ui, "file.moveToRecycleBin", None);
                ui.separator();
                ui.menu_button("Import", |ui| {
                    roadmap::TEMPLATES.menu_item(ui, "Import Stamps…", "");
                    roadmap::TEMPLATES.menu_item(ui, "Import Templates…", "");
                    ui.separator();
                    roadmap::CLOUD.menu_item(ui, "Import from OneDrive", "");
                    ui.separator();
                    self.menu_command(ui, "file.importToLibrary", None);
                });
                self.menu_command(ui, "file.export", None);
                ui.menu_button("Print", |ui| {
                    roadmap::PRINTING.menu_item(ui, "Print…", "Ctrl+P");
                    roadmap::PRINTING.menu_item(ui, "Quick Print", "");
                    roadmap::PRINTING.menu_item(ui, "Print Preview", "");
                    roadmap::PRINTING.menu_item(ui, "Page Setup…", "");
                });
                ui.separator();
                self.menu_command(ui, "file.exit", None);
            }));
            bar.push(menu_button(ui, "Edit", |ui| {
                let (u, r) = self.editor.tab().map_or((None, None), |t| {
                    (
                        t.history.undo_label().map(str::to_owned),
                        t.history.redo_label().map(str::to_owned),
                    )
                });
                let undo = self.editor.undoes_first().map(str::to_owned).or(u);
                let undo = undo.map(|l| format!("Undo {l}"));
                let redo = r.map(|l| format!("Redo {l}"));
                self.menu_command(ui, "edit.undo", undo.as_deref());
                self.menu_command(ui, "edit.redo", redo.as_deref());
                self.menu_command(ui, "edit.revert", None);
                ui.separator();
                for id in [
                    "edit.cut",
                    "edit.copy",
                    "edit.copyAll",
                    "edit.paste",
                    "edit.duplicate",
                    "edit.delete",
                ] {
                    self.menu_command(ui, id, None);
                }
                ui.separator();
                self.menu_command(ui, "edit.grabText", Some("Grab Text…"));
                ui.separator();
                self.menu_command(ui, "edit.selectAll", None);
                self.menu_command(ui, "edit.deselectAll", None);
                roadmap::SMART_TOOLS.menu_item(ui, "Invert Selection", "Ctrl+Shift+I");
                ui.separator();
                self.menu_command(ui, "edit.preferences", Some("Editor Settings…"));
            }));
            bar.push(menu_button(ui, "Image", |ui| {
                ui.add_enabled_ui(self.editor.active.is_some(), |ui| {
                    ui.menu_button("Tools", |ui| {
                        for t in Tool::ALL.iter().filter(|t| t.implemented()) {
                            if ui.button(t.name()).clicked() {
                                self.run_reporting(
                                    ctx,
                                    "tool.select",
                                    &serde_json::json!({ "tool": t }),
                                );
                            }
                        }
                    });
                    self.menu_command(ui, "view.effects", Some("Effects…"));
                    ui.separator();
                    roadmap::SMART_TOOLS.menu_item(ui, "Group", "Ctrl+Shift+G");
                    roadmap::SMART_TOOLS.menu_item(ui, "Ungroup", "Ctrl+Shift+U");
                    ui.separator();
                    self.menu_command(ui, "image.flatten", None);
                    self.menu_command(ui, "image.flattenAll", None);
                    ui.separator();
                    self.menu_command(ui, "image.smartRedact", None);
                    ui.separator();
                    self.menu_command(ui, "image.crop", Some("Crop…"));
                    self.menu_command(ui, "image.trim", None);
                    self.menu_command(ui, "image.resize", Some("Resize Image…"));
                    self.menu_command(ui, "image.canvasSize", Some("Canvas Size…"));
                    roadmap::TEMPLATES.menu_item(ui, "Apply Template…", "Ctrl+Alt+C");
                    ui.menu_button("Rotate", |ui| {
                        for (label, dir) in [
                            ("Rotate Right", "right"),
                            ("Rotate Left", "left"),
                            ("Rotate 180°", "180"),
                        ] {
                            let on = self.command_enabled("image.rotate").is_ok();
                            if ui.add_enabled(on, egui::Button::new(label)).clicked() {
                                self.run_reporting(
                                    ctx,
                                    "image.rotate",
                                    &serde_json::json!({ "direction": dir }),
                                );
                            }
                        }
                        self.menu_command(ui, "image.flipHorizontal", None);
                        self.menu_command(ui, "image.flipVertical", None);
                    });
                    roadmap::SMART_TOOLS.menu_item(ui, "Canvas Snapping", "Ctrl+;");
                    self.menu_command(ui, "view.effects", Some("Canvas Color…"));
                    ui.separator();
                    roadmap::LIBRARY.menu_item(ui, "Tag Image", "");
                });
            }));
            bar.push(menu_button(ui, "Share", |ui| {
                self.menu_command(ui, "file.export", Some("File"));
                roadmap::CLOUD.menu_item(ui, "Program", "");
                self.menu_command(ui, "edit.copyAll", Some("Clipboard"));
                roadmap::PRINTING.menu_item(ui, "Printer", "");
                ui.separator();
                roadmap::CLOUD.menu_item(ui, "Share History", "");
                roadmap::CLOUD.menu_item(ui, "Share Preferences…", "");
            }));
            bar.push(menu_button(ui, "View", |ui| {
                for id in [
                    "view.zoomIn",
                    "view.zoomOut",
                    "view.zoomToFit",
                    "view.actualSize",
                ] {
                    self.menu_command(ui, id, None);
                }
                roadmap::SMART_TOOLS.menu_item(ui, "Pixel Grid", "Ctrl+G");
                ui.separator();
                self.menu_command(ui, "view.effects", None);
                self.menu_command(ui, "view.properties", None);
                self.menu_toggle(ui, "view.sideBar", self.settings.show_side_panel);
                ui.separator();
                self.menu_command(ui, "view.library", None);
                self.menu_toggle(ui, "view.recentCaptures", self.settings.show_tray);
                self.menu_toggle(ui, "view.toolbarLabels", self.settings.show_tool_labels);
                ui.separator();
                for (choice, name, label) in [
                    (ThemeChoice::Light, "light", "Light Theme"),
                    (ThemeChoice::Dark, "dark", "Dark Theme"),
                    (ThemeChoice::System, "system", "System Theme"),
                ] {
                    let on = self.settings.theme == choice;
                    let p = serde_json::json!({ "theme": name });
                    self.menu_choice(ui, "view.theme", p, on, label);
                }
            }));
            bar.push(menu_button(ui, "Help", |ui| {
                self.menu_command(ui, "help.shortcuts", None);
                self.menu_command(ui, "help.checkForUpdates", None);
                self.menu_command(ui, "help.about", None);
            }));
            // Native menu-bar behaviour: while one menu is open, hovering
            // another title switches to it without clicking.
            let ids: Vec<egui::Id> = bar.iter().map(egui::Popup::default_response_id).collect();
            if ids.iter().any(|id| egui::Popup::is_id_open(ctx, *id))
                && let Some((_, id)) = bar
                    .iter()
                    .zip(&ids)
                    .find(|(r, id)| r.hovered() && !egui::Popup::is_id_open(ctx, **id))
            {
                egui::Popup::open_id(ctx, *id);
            }
            if let Some(v) = updates::notice(&self.settings) {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let text = RichText::new(format!("Peekture {v} is available"));
                    let link = egui::Button::new(text.color(Palette::get(ctx).accent));
                    if ui.add(link.frame(false)).clicked() {
                        self.dialog = Some(Dialog::Updates);
                    }
                });
            }
        });
    }

    fn refit(&mut self) {
        if let Some(t) = self.editor.tab_mut() {
            t.view.fit_pending = true;
        }
    }

    // ------------------------------------------------------------- dialogs

    /// Once a frame: drop queued thumbnail jobs no longer wanted (closed
    /// captures; the Library's when it is not shown) and show the ones made.
    fn thumbnails(&mut self, ctx: &Context) {
        let live: Vec<u64> = self.editor.tabs.iter().map(|t| t.id).collect();
        let library = self.view == MainView::Library;
        let Some(t) = self.editor.started_thumbnailer() else {
            return;
        };
        t.retain_tabs(&live);
        if !library {
            t.retain_files(&[]);
        }
        for (key, img) in t.finished() {
            match key {
                crate::thumbs::Key::Tab { id, version } => {
                    if let Some(img) = img {
                        crate::editor::tray::accept_thumbnail(
                            ctx,
                            &mut self.editor,
                            id,
                            version,
                            &img,
                        );
                    }
                }
                crate::thumbs::Key::File { path, generation } => {
                    self.library_view.accept(ctx, path, generation, img);
                }
            }
        }
    }

    fn dialogs(&mut self, ctx: &Context) {
        if self.dialog.is_none() {
            self.dialog = self.said_later.take().map(Dialog::Message);
        }
        self.ask_next(ctx);
        // Read before the dialog borrows `self`: what Save Changes? lists.
        let asks = |id: u64| match &self.dialog {
            Some(Dialog::ConfirmExit) => true,
            Some(Dialog::ConfirmClose(ids)) => ids.contains(&id),
            Some(Dialog::AskEach(ask)) => self.question(ask) == Some(id),
            _ => false,
        };
        let unsaved: Vec<(u64, String, String)> = self
            .unsaved_files()
            .into_iter()
            .filter_map(|i| self.editor.tabs.get(i))
            .filter(|t| asks(t.id))
            .map(|t| {
                let from = t.path.as_ref().map_or_else(
                    || "Not saved to a file".to_owned(),
                    |p| p.display().to_string(),
                );
                (t.id, t.title(), from)
            })
            .collect();
        // Saved or closed meanwhile (the control channel): nothing to ask.
        if unsaved.is_empty()
            && matches!(
                self.dialog,
                Some(Dialog::ConfirmExit | Dialog::ConfirmClose(_))
            )
        {
            self.dialog = None;
        }
        if !matches!(self.dialog, Some(Dialog::NewImage { .. })) {
            new_image::release(ctx, self.main_window);
        }
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let mut close = false;
        let mut apply: Option<DialogAction> = None;
        // Resize's "Keep aspect ratio", remembered for the next resize
        // (`the_aspect_ratio_lock_is_remembered`).
        let mut keep_ratio: Option<bool> = None;
        // New Image is a window of its own; the others are drawn over the app.
        if let Dialog::NewImage { w, h, color } = dialog {
            match new_image::window(ctx, self.main_window, w, h, color) {
                Some(new_image::Outcome::Create) => {
                    let (w, h, c) = (*w, *h, *color);
                    apply = Some(Box::new(move |app| {
                        app.settings.new_image_size = [w, h];
                        app.settings.new_image_color = c.to_srgba_unmultiplied();
                        if let Err(e) = app.new_blank(w, h, c) {
                            app.dialog = Some(Dialog::Message(format!("New Image: {e}")));
                        }
                    }));
                    close = true;
                }
                Some(new_image::Outcome::Cancel) => close = true,
                None => {}
            }
        }
        if let Dialog::Preferences(prefs) = dialog {
            let hotkey = crate::capture::key_name(&self.settings.capture_hotkey);
            let data_folder = format!(
                "{}{}",
                self.paths.root.display(),
                if self.paths.portable {
                    " (portable)"
                } else {
                    ""
                }
            );
            let facts = preferences::Facts {
                hotkey: &hotkey,
                data_folder: &data_folder,
            };
            match preferences::show(ctx, prefs, &facts) {
                Some(preferences::Outcome::Ok) => {
                    let prefs = prefs.clone();
                    apply = Some(Box::new(move |app| prefs.apply(&mut app.settings)));
                    close = true;
                }
                Some(preferences::Outcome::Cancel) => close = true,
                None => {}
            }
        }
        let modal = egui::Modal::new(egui::Id::new("peekture-dialog"));
        let own_window = matches!(dialog, Dialog::NewImage { .. } | Dialog::Preferences(_));
        let modal = (!own_window).then(|| modal.show(ctx, |ui| {
            ui.set_min_width(340.0);
            match dialog {
                Dialog::Resize { tab, w, h, keep, ratio } => {
                    ui.heading("Resize Image");
                    ui.add_space(6.0);
                    egui::Grid::new("resize").num_columns(2).show(ui, |ui| {
                        ui.label("Width");
                        if ui
                            .add(crate::theme::drag_value(w, 1..=peekture_engine::commands::MAX_SIDE).suffix(" px"))
                            .changed()
                            && *keep
                        {
                            *h = ((*w as f32) / *ratio).round().max(1.0) as u32;
                        }
                        ui.end_row();
                        ui.label("Height");
                        if ui
                            .add(crate::theme::drag_value(h, 1..=peekture_engine::commands::MAX_SIDE).suffix(" px"))
                            .changed()
                            && *keep
                        {
                            *w = ((*h as f32) * *ratio).round().max(1.0) as u32;
                        }
                        ui.end_row();
                    });
                    crate::theme::checkbox(ui, keep, "Keep aspect ratio");
                    keep_ratio = Some(*keep);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Resize").clicked() {
                            let (tab, ctx) = (*tab, ctx.clone());
                            let p = serde_json::json!({ "width": *w, "height": *h });
                            apply = Some(Box::new(move |app| {
                                app.on_capture(tab, |app| app.run_reporting(&ctx, "image.resize", &p));
                            }));
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Canvas { tab, l, t, r, b } => {
                    ui.heading("Canvas Size");
                    ui.label("Add (or remove, with negative values) space around the image.");
                    ui.label("Objects outside a smaller image are removed; those reaching out of it are cut off at its edge.");
                    egui::Grid::new("canvas").num_columns(2).show(ui, |ui| {
                        for (name, v) in [
                            ("Left", &mut *l),
                            ("Top", &mut *t),
                            ("Right", &mut *r),
                            ("Bottom", &mut *b),
                        ] {
                            ui.label(name);
                            ui.add(crate::theme::drag_value(v, -5000..=5000).suffix(" px"));
                            ui.end_row();
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Apply").clicked() {
                            let (tab, ctx) = (*tab, ctx.clone());
                            let p = serde_json::json!({ "left": *l, "top": *t, "right": *r, "bottom": *b });
                            apply = Some(Box::new(move |app| {
                                app.on_capture(tab, |app| app.run_reporting(&ctx, "image.canvasSize", &p));
                            }));
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::About => {
                    ui.heading("Peekture");
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.label("Screen capture and image annotation, written entirely in Rust.");
                    ui.label("Clean-room. Licensed under MIT OR Apache-2.0.");
                    ui.add_space(6.0);
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                }
                Dialog::Updates => {
                    let ctx = ctx.clone();
                    let update = move |app: &mut Self| {
                        app.run_reporting(&ctx, "help.installUpdate", &serde_json::json!({}));
                    };
                    match updates_dialog(ui, &self.updates, updates::newer(&self.settings)) {
                        Some(UpdateAnswer::Update) => apply = Some(Box::new(update)),
                        Some(UpdateAnswer::Page(v)) => {
                            apply = Some(Box::new(move |app| {
                                app.reveal_folder(Path::new(&v.page()));
                            }));
                        }
                        Some(UpdateAnswer::Skip(v)) => {
                            apply = Some(Box::new(move |app| {
                                app.settings.skipped_version = Some(v.to_string());
                            }));
                            close = true;
                        }
                        Some(UpdateAnswer::Close) => close = true,
                        None => {}
                    }
                }
                Dialog::Shortcuts => {
                    ui.heading("Keyboard Shortcuts");
                    egui::Grid::new("keys")
                        .num_columns(2)
                        .striped(true)
                        .show(ui, |ui| {
                            // Every command with a shortcut, then keys that are not commands.
                            let commands = catalogue();
                            let rows = commands
                                .iter()
                                .filter(|e| !e.keys.is_empty())
                                .map(|e| (e.keys.join(" / "), e.label.to_owned()))
                                .chain(
                                    [
                                        ("Print Screen", "New capture (global)"),
                                        ("Backspace", "Delete selection"),
                                        ("Arrows (+Shift)", "Nudge selection 1 px (10 px)"),
                                        ("Ctrl+wheel", "Zoom"),
                                        ("Space+drag, middle drag", "Pan"),
                                        ("Shift while drawing", "Constrain angle / square"),
                                        ("Shift while resizing", "Constrain angle / keep proportions"),
                                        ("Ctrl while drawing or resizing", "Keep a box's center in place"),
                                        ("Ctrl while moving", "Move in a straight line"),
                                        ("Alt while dragging", "No snapping to edges"),
                                        ("Enter / Esc", "Apply / cancel crop"),
                                    ]
                                    .map(|(k, d)| (k.to_owned(), d.to_owned())),
                                );
                            for (k, d) in rows {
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
                            let name = t.milestone().map_or_else(
                                || t.name().to_owned(),
                                |m| roadmap::by_milestone(m).label(t.name()),
                            );
                            if ui
                                .add_enabled(t.implemented(), crate::theme::Checkbox::new(&mut on, name))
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
                Dialog::NewImage { .. } | Dialog::Preferences(_) => {}
                Dialog::Rename { tab, name, focus } => {
                    ui.heading("Rename");
                    ui.add_space(6.0);
                    let edit =
                        ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
                    if std::mem::take(focus) {
                        edit.request_focus();
                    }
                    let problem = rename_problem(name);
                    if let Some(p) = problem {
                        ui.colored_label(ui.visuals().warn_fg_color, p);
                    }
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let ok = ui.add_enabled(problem.is_none(), egui::Button::new("Rename"));
                        if (ok.clicked() || enter) && problem.is_none() {
                            let (tab, name) = (*tab, name.trim().to_owned());
                            apply = Some(Box::new(move |app| {
                                app.on_capture(tab, |app| {
                                    if let Err(e) = app.rename_to(&name) {
                                        app.dialog = Some(Dialog::Message(format!("Could not rename: {e}")));
                                    }
                                });
                            }));
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
                Dialog::Recover => {
                    ui.heading("Recover Captures");
                    ui.add_space(6.0);
                    let all_failed = self.recovered.iter().all(|r| r.failed);
                    ui.label(if all_failed {
                        "These captures could not be reopened last time:"
                    } else {
                        "Peekture did not close properly. These captures had unsaved changes:"
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .show(ui, |ui| {
                            let dates = crate::dates::Dates::get(ctx);
                            for r in &self.recovered {
                                let from = r.path.as_ref().map_or_else(
                                    || "Not saved to a file".to_owned(),
                                    |p| p.display().to_string(),
                                );
                                file_line::show(ui, &r.title, &from, &format!(" · {}", crate::recovery::saved_at(&r.saved, &dates)));
                                if r.failed && !all_failed {
                                    ui.label("Could not be reopened last time");
                                }
                                ui.add_space(4.0);
                            }
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        for (label, discard) in [("Recover", false), ("Discard", true)] {
                            if ui.button(label).clicked() {
                                let ctx = ctx.clone();
                                apply = Some(Box::new(move |app| {
                                    let p = serde_json::json!({ "discard": discard });
                                    app.run_reporting(&ctx, "file.recover", &p);
                                }));
                                close = true;
                            }
                        }
                        if ui
                            .button("Later")
                            .on_hover_text("Keep them for File > Recover…")
                            .clicked()
                        {
                            close = true;
                        }
                    });
                }
                Dialog::ConfirmExit | Dialog::ConfirmClose(_) | Dialog::AskEach(_) => {
                    ui.heading("Save Changes?");
                    ui.add_space(6.0);
                    let several = unsaved.len() > 1;
                    ui.label(if several {
                        "These captures, or changes to them, are not saved:"
                    } else {
                        "This capture, or changes to it, are not saved:"
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for (_, title, from) in &unsaved {
                                file_line::show(ui, title, from, "");
                                ui.add_space(4.0);
                            }
                        });
                    ui.add_space(8.0);
                    let answer = save_buttons(ui, &unsaved);
                    let ctx = ctx.clone();
                    match (answer, dialog) {
                        (None, _) => {}
                        (Some(Answer::Cancel), _) => close = true,
                        (Some(answer), Dialog::AskEach(ask)) => {
                            let save = answer == Answer::Save;
                            ask.answers.extend(unsaved.iter().map(|(id, ..)| (*id, save)));
                            ctx.request_repaint();
                        }
                        (Some(answer), dialog) => {
                            // None: every capture, then exit.
                            let closing = match dialog {
                                Dialog::ConfirmClose(ids) => Some(std::mem::take(ids)),
                                _ => None,
                            };
                            apply = Some(Box::new(move |app| app.save_or_not(&ctx, answer, closing)));
                            close = true;
                        }
                    }
                }
                Dialog::ConfirmDelete(paths) => {
                    ui.heading(format!("Delete {} Captures?", paths.len()));
                    ui.add_space(6.0);
                    ui.label("They are moved to the Recycle Bin.");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Delete").clicked() {
                            let paths = std::mem::take(paths);
                            apply = Some(Box::new(move |app| app.delete_files(&paths, 0)));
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
                Dialog::SlowWork(work) => {
                    ui.label(work.message.as_str());
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Continue").clicked() {
                            let work = work.clone();
                            apply = Some(Box::new(move |app| {
                                app.on_capture(work.tab, |app| app.run_slow_work(&work));
                            }));
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
            }
        }));
        if modal.is_some_and(|m| m.should_close()) {
            close = true;
        }
        if let Some(k) = keep_ratio {
            self.settings.keep_aspect_ratio = k;
        }
        if close {
            // Closing it cancels a download; what failed was read.
            if matches!(self.dialog, Some(Dialog::Updates)) {
                self.updates.answered(&mut self.settings);
            }
            // Cancel in "Ask for Each": back to what was shown.
            if let Some(Dialog::AskEach(ask)) = self.dialog.take() {
                self.view = ask.shown.0;
                self.show_again(ask.shown.1);
            }
            // A text box open under the dialog takes the keys again
            // (`cancel_goes_on_typing`).
            if let Some(te) = &mut self.editor.text_edit {
                te.focus_requested = false;
            }
        }
        if let Some(f) = apply {
            f(self);
        }
    }

    /// Do as answered in Save Changes? for captures `closing`, or for all
    /// of them and exit.
    fn save_or_not(&mut self, ctx: &Context, answer: Answer, closing: Option<Vec<u64>>) {
        match (answer, closing) {
            (Answer::Cancel, _) => {}
            (Answer::Each, closing) => self.ask_each(closing),
            (Answer::Save, None) => self.save_all_and_exit(ctx),
            (Answer::DontSave, None) => self.exit_now(ctx),
            (Answer::Save, Some(ids)) => {
                self.close_each(&ids, |app, i| {
                    app.autosave(i);
                    if app.has_unsaved_file(i) {
                        app.save_and_close(i);
                    } else {
                        app.editor.close(i);
                    }
                });
            }
            (Answer::DontSave, Some(ids)) => {
                self.close_each(&ids, |app, i| {
                    app.editor.close(i);
                });
            }
        }
    }

    /// Run work the user confirmed though it may slow the computer down; work
    /// up to its size is not asked about again for this capture.
    fn run_slow_work(&mut self, work: &crate::editor::SlowWork) {
        match self.editor.run_confirmed(work) {
            // The crop the user confirmed on the canvas (`canvas::apply_crop`).
            Ok(_) if work.command == "image.crop" && self.editor.tool == Tool::Crop => {
                crate::editor::canvas::select_tool(&mut self.editor, Tool::Move);
            }
            Ok(_) => {}
            Err(e) => self.editor.set_status(e.to_string()),
        }
    }

    // ------------------------------------------------------------- events

    fn show_editor(&mut self, ctx: &Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        self.view = MainView::Editor;
    }

    fn poll_events(&mut self, ctx: &Context) {
        let events: Vec<AppEvent> = self
            .events
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        for e in events {
            match e {
                AppEvent::Captured => self.take_from_inbox(ctx, true),
                AppEvent::Open(paths) => {
                    for p in &paths {
                        self.open_path(p);
                    }
                    // A capture in progress owns the window and restores it
                    // when it ends; the opened files wait in their tabs.
                    if !self.capture.is_busy() {
                        self.show_editor(ctx);
                    }
                }
            }
        }
    }

    /// Status bar, like the reference app's: Recent and Tag at the left, zoom and image
    /// size centered under the canvas, the Effects | Properties switch under
    /// the side panel.
    fn status_bar(&mut self, ui: &mut egui::Ui) {
        use crate::editor::toolbar::{bar_button_ex, segment_button};
        use crate::icons::Icon;
        let pal = Palette::get(ui.ctx());
        let full = ui.max_rect();
        let panel_left = full.right() - panels::PANEL_WIDTH + 8.0;
        let region = |x0: f32, x1: f32| egui::Rect::from_x_y_ranges(x0..=x1, full.y_range());
        let mut resize: Option<(u32, u32)> = None;

        // Left: tray toggle and tags; icons only when the canvas column is
        // too narrow for them and the zoom and size controls side by side.
        let compact = panel_left - full.left() < STATUS_FULL_WIDTH;
        let left = region(full.left(), panel_left);
        let buttons_right = ui
            .scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let recent = if self.settings.show_tray {
                        "Hide Recent"
                    } else {
                        "Show Recent"
                    };
                    let r = bar_button_ex(ui, Icon::History, recent, true, !compact);
                    let r = if compact { r.on_hover_text(recent) } else { r };
                    if r.clicked() {
                        self.settings.show_tray = !self.settings.show_tray;
                    }
                    let tags = roadmap::LIBRARY;
                    bar_button_ex(ui, Icon::Tag, &tags.label("Tag"), false, !compact)
                        .on_disabled_hover_text(tags.hover())
                        .rect
                        .right()
                })
                .inner
            })
            .inner;

        // Centre: zoom and image size, centred on the window as in the reference app
        // (their width is measured in the previous frame), never over the
        // buttons on the left.
        let width_id = egui::Id::new("status-zoom-width");
        let group_w = ui.data(|d| d.get_temp::<f32>(width_id)).unwrap_or(200.0);
        let center_left = (full.center().x - group_w / 2.0)
            .round()
            .max(buttons_right + 12.0);
        let center = region(center_left, center_left + group_w + 60.0);

        // Transient messages between the two.
        let messages = region(buttons_right + 8.0, center_left - 8.0);
        if messages.width() > 24.0 {
            ui.scope_builder(egui::UiBuilder::new().max_rect(messages), |ui| {
                ui.horizontal_centered(|ui| {
                    if let Some((msg, at)) = &self.editor.status
                        && at.elapsed().as_secs() < 4
                    {
                        ui.add(egui::Label::new(RichText::new(msg).color(pal.accent)).truncate());
                    }
                });
            });
        }
        self.editor.shrink_to_fit = self.settings.shrink_to_fit;
        let shrink = &mut self.settings.shrink_to_fit;
        let keep_ratio = &mut self.settings.keep_aspect_ratio;
        ui.scope_builder(egui::UiBuilder::new().max_rect(center), |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let Some(t) = self.editor.tab_mut() else {
                    return;
                };
                // Zoom and image size: the reference app's 110 px segments, each with a
                // popover above it.
                let ctx = ui.ctx().clone();
                let pct = (t.view.zoom * 100.0).round();
                let zoom_open = status_popups::is_open(&ctx, Which::Zoom);
                let zb = status_popups::segment(
                    ui,
                    Some(Icon::Zoom),
                    &format!("{pct}%"),
                    6.0,
                    zoom_open,
                );
                if zb.clicked() {
                    status_popups::toggle(&ctx, Which::Zoom);
                }
                if status_popups::is_open(&ctx, Which::Zoom) {
                    let change = status_popups::zoom(ui, zb.rect, t.view.zoom, shrink);
                    if change.fit {
                        t.view.fit_pending = true;
                    }
                    if let Some(z) = change.zoom {
                        t.view.zoom = z.clamp(0.05, 16.0);
                    }
                }
                let (w, h) = (t.doc.width(), t.doc.height());
                // Another capture opened under it: its numbers are not for
                // that one (`the_size_popover_closes_with_its_capture`).
                if status_popups::is_open(&ctx, Which::Size)
                    && status_popups::size_of(&ctx) != Some(t.id)
                {
                    status_popups::close(&ctx);
                }
                let size_open = status_popups::is_open(&ctx, Which::Size);
                let sb = status_popups::segment(ui, None, &format!("{w} x {h}px"), 17.0, size_open);
                if sb.clicked() {
                    status_popups::reset_size(&ctx, t.id, w, h, *keep_ratio);
                    status_popups::toggle(&ctx, Which::Size);
                }
                if status_popups::is_open(&ctx, Which::Size) {
                    resize = status_popups::size(ui, sb.rect, t.id, w, h, keep_ratio);
                }
                let w = ui.min_rect().width();
                ui.data_mut(|d| d.insert_temp(width_id, w));
            });
        });
        if let Some((nw, nh)) = resize {
            let p = serde_json::json!({ "width": nw, "height": nh });
            let ctx = ui.ctx().clone();
            self.run_reporting(&ctx, "image.resize", &p);
        }

        // Right, under the side panel: what the panel shows.
        let right = region(panel_left, full.right());
        ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                // Greyed out while cropping: the panel is empty then.
                if self.command_enabled("view.effects").is_err() {
                    ui.disable();
                }
                if segment_button(
                    ui,
                    Icon::Properties,
                    "Properties",
                    self.right_tab == RightTab::Properties,
                )
                .clicked()
                {
                    self.right_tab = RightTab::Properties;
                }
                if segment_button(
                    ui,
                    Icon::Effects,
                    "Effects",
                    self.right_tab == RightTab::Effects,
                )
                .clicked()
                {
                    self.right_tab = RightTab::Effects;
                }
            });
        });
    }
}

/// The Editor's window as eframe builds it from the saved state, without
/// being maximised, and whether it was saved maximised (then
/// [`PeektureApp::maximize_at_start`]). On Windows, winit maximises a new
/// window by showing it, and egui-winit then moves and maximises it again,
/// each time shown and hidden: a blank white window flashed before the
/// Editor appeared. Built un-maximised, it stays hidden until drawn.
pub fn hold_back_maximize(builder: egui::ViewportBuilder) -> (egui::ViewportBuilder, bool) {
    if builder.maximized == Some(true) {
        (builder.with_maximized(false), true)
    } else {
        (builder, false)
    }
}

/// The recovery copies of which `all` has a newer one of the same file, by the
/// time they were written. Only the newest goes on with the file
/// (`the_newest_of_two_copies_takes_the_file`).
fn older_copies(all: &[Recovered]) -> Vec<PathBuf> {
    let mut newest: std::collections::HashMap<PathBuf, &Recovered> = Default::default();
    let mut older = Vec::new();
    for r in all {
        let Some(path) = &r.path else { continue };
        let file = path.canonicalize().unwrap_or_else(|_| path.clone());
        let last = newest.entry(file).or_insert(r);
        if last.time <= r.time {
            if last.file != r.file {
                older.push(last.file.clone());
            }
            *last = r;
        } else {
            older.push(r.file.clone());
        }
    }
    older
}

/// Whether the window cloaked at start is shown: once drawn three more
/// times (the frame asked for the maximised size, then one at it, then one
/// more on its way to the screen, as for the Capture Window), after half a
/// second when no frames come, or at once when it starts minimised (a
/// capture taken quietly), so its taskbar button is there.
fn reveal_now(passes: u64, waited: std::time::Duration, minimized: bool) -> bool {
    passes >= 3 || waited > std::time::Duration::from_millis(500) || minimized
}

impl eframe::App for PeektureApp {
    /// The program ends without the Editor's own exit, the one that asks
    /// about unsaved files (macOS ends it so at log-out and shutdown):
    /// unsaved captures are kept for File ▸ Recover.
    /// On every exit, what the Library's index still lacks is written
    /// (`a_capture_is_saved_though_the_library_index_is_held`).
    fn on_exit(&mut self) {
        if let Some(lib) = &mut self.library {
            lib.flush();
        }
        if let Some(r) = self.recovery.take() {
            r.end_unconfirmed(&self.editor.tabs, self.editor.half_done());
        }
    }

    fn raw_input_hook(&mut self, ctx: &Context, raw_input: &mut egui::RawInput) {
        self.control_input_hook(ctx, raw_input);
    }

    /// Runs every frame, including while the window is hidden for a capture.
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.show_at_start(ctx, frame);
        if !self.inbox_swept {
            self.inbox_swept = true;
            self.take_from_inbox(ctx, self.inbox_live_at_start);
        }
        if let Some((id, asked)) = self.save_next {
            // The menu it was asked from is still drawn in that frame, and
            // gone in the next: a save before that one kept it on screen, and
            // in the picture (`a_capture_is_asked_for_before_the_image_is_saved`).
            if ctx.cumulative_frame_nr() < asked + 2 {
                ctx.request_repaint();
            } else {
                self.save_next = None;
                if let Some(i) = self.editor.tabs.iter().position(|t| t.id == id) {
                    self.guarded("Save", |app| app.autosave(i));
                }
            }
        }
        self.poll_events(ctx);
        self.poll_control(ctx);
        crate::dates::Dates::of(&self.settings).put(ctx);
        self.updates.tick(ctx, &mut self.settings);
        if let Some(c) = self.capture.logic(ctx) {
            self.on_captured(ctx, c);
        }
        if let Some(e) = self.capture.error.take() {
            self.say(&format!("Capture failed: {e}"));
        }
        self.keep_recovery();
        if let Some(r) = &self.recovery
            && let Some(wait) = r.next_tick(&self.editor.tabs, self.editor.half_done())
        {
            ctx.request_repaint_after(wait);
        }
        self.close_requested(ctx);
        self.poll_update(ctx);
        // Files its index did not list, a few at a time
        // (`captures_the_index_lacks_are_listed_after_the_start`).
        if let Some(lib) = &mut self.library
            && lib.catch_up(std::time::Duration::from_millis(5))
        {
            ctx.request_repaint();
        }
    }

    fn ui(&mut self, root: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = &root.ctx().clone();
        if self.main_window.is_none() {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = frame.window_handle()
                && let RawWindowHandle::Win32(w) = h.as_raw()
            {
                self.main_window = Some(w.hwnd.get());
            }
        }
        // Shut down or signed out with unsaved captures: they are written at
        // once and offered at the next start (File ▸ Recover), as after a crash.
        // Never in tests: it hooks the window and, off Windows, the signals.
        if !self.session_end_hooked
            && self.native_ui
            && (self.main_window.is_some() || !cfg!(windows))
            && let Some(r) = &self.recovery
        {
            self.session_end_hooked = true;
            let hwnd = self.main_window.unwrap_or(0);
            if !peekture_capture::on_session_end(hwnd, Box::new(r.at_session_end())) {
                log::warn!("unsaved captures are not written when the session ends");
            }
        }
        // My Colors live in the settings; the colour popups edit a copy.
        crate::editor::color_picker::set_my_colors(ctx, &self.settings.my_colors);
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

        // The colour popup's eyedropper picks anywhere on the desktop; without
        // native windows (tests, the control channel) the canvas picks instead.
        if crate::editor::color_picker::take_screen_request(ctx) && self.native_ui && !self.remote()
        {
            self.capture.start_color_pick(ctx);
        }
        self.capture.color_pick_ui(ctx);
        // During a capture the root window is the selection overlay.
        if self.capture.overlay_active() {
            if let Some(c) = self.capture.overlay_ui(root) {
                self.on_captured(ctx, c);
            }
            return;
        }
        self.capture.capture_window(ctx, &mut self.settings);
        // Decided before the menus and popovers draw, so the Escape that
        // closes one of them this frame does not also reach the canvas. Keys
        // belong to what is on top: no command shortcuts under a dialog, a
        // menu or a popup either (Delete under the Edit menu deleted).
        self.editor.covered = self.editor_covered(ctx);
        // Out of sight in the Library, where Delete and Cut are not about it.
        if self.view != MainView::Editor && self.editor.everything_selected() {
            self.editor.clear_selection();
        }
        if !self.editor.covered {
            self.guarded("Shortcut", |app| app.shortcuts(ctx));
        }

        // Files dropped onto the window.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        self.open_dropped(dropped);

        let pal = Palette::get(ctx);
        egui::Panel::top("menu")
            .frame(
                egui::Frame::new()
                    .fill(pal.chrome)
                    .inner_margin(egui::Margin::symmetric(6, 2)),
            )
            .show(root, |ui| {
                self.guarded("Menu", |app| app.menu_bar(ui, ctx));
            });
        egui::Panel::top("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(pal.toolbar)
                    .inner_margin(egui::Margin::symmetric(8, 4)),
            )
            // One line under the toolbar, the accent one drawn below.
            .show_separator_line(false)
            .exact_size(if self.settings.show_tool_labels {
                64.0
            } else {
                48.0
            })
            .show(root, |ui| {
                // The accent line along the toolbar's bottom edge, in the
                // pixel row the panel separator would take.
                let r = ui.max_rect().expand2(vec2(8.0, 4.0));
                // The selected tool's marker is drawn over it (toolbar.rs).
                ui.data_mut(|d| d.insert_temp(egui::Id::new(toolbar::TOOLBAR_LINE), r.bottom()));
                ui.ctx()
                    .layer_painter(egui::LayerId::new(
                        egui::Order::Middle,
                        egui::Id::new(toolbar::TOOLBAR_LINE),
                    ))
                    .line_segment(
                        [
                            r.left_bottom() + vec2(0.0, 0.5),
                            r.right_bottom() + vec2(0.0, 0.5),
                        ],
                        egui::Stroke::new(1.0, pal.accent),
                    );
                // The action runs under the guard too: opening a command's
                // dialog is not a command run (`run_as` guards those).
                self.guarded("Toolbar", |app| {
                    let action =
                        toolbar::show(ui, &mut app.editor, &mut app.settings, &mut app.view);
                    let Some(a) = action else {
                        return;
                    };
                    let id = match a {
                        ToolbarAction::Capture => "file.newCapture",
                        ToolbarAction::NewImage => "file.newImage",
                        ToolbarAction::NewFromClipboard => "file.newFromClipboard",
                        ToolbarAction::Undo => "edit.undo",
                        ToolbarAction::Redo => "edit.redo",
                        ToolbarAction::CopyAll | ToolbarAction::ShareClipboard => "edit.copyAll",
                        ToolbarAction::ShareFile => "file.export",
                        ToolbarAction::ShareLibraryFolder => "share.libraryFolder",
                        ToolbarAction::CustomizeToolbar => "toolbar.customize",
                    };
                    app.invoke(ctx, id);
                });
            });

        match self.view {
            MainView::Editor => {
                // Bottom up: the Recent Captures tray, then the status bar
                // across the whole width; the right panel ends above both.
                if self.settings.show_tray {
                    egui::Panel::bottom("tray")
                        .frame(
                            egui::Frame::new()
                                .fill(pal.tray)
                                .inner_margin(egui::Margin::symmetric(6, 4)),
                        )
                        // The status bar's frame draws the line above.
                        .show_separator_line(false)
                        .exact_size(self.settings.tray_size.tray_height())
                        .resizable(false)
                        .show(root, |ui| {
                            let mut action = None;
                            self.guarded("Recent Captures", |app| {
                                action = tray::show(ui, &mut app.editor, app.settings.tray_size);
                            });
                            if let Some(a) = action {
                                self.tray_action(ctx, a);
                            }
                        });
                }
                egui::Panel::bottom("status")
                    .frame(
                        egui::Frame::new()
                            .fill(pal.chrome)
                            .inner_margin(egui::Margin::symmetric(8, 0))
                            .stroke(egui::Stroke::new(1.0, pal.border)),
                    )
                    .exact_size(STATUS_BAR_HEIGHT)
                    .show_separator_line(false)
                    .resizable(false)
                    .show(root, |ui| {
                        self.guarded("Status bar", |app| app.status_bar(ui))
                    });
                // Fixed width, like the reference app's side panel (View ▸ Side Bar).
                // Cropping, it is gone and the canvas takes its place, as in the
                // reference app: Crop and Cancel float under the crop box,
                // Auto-trim is in the Image menu (`cropping_hides_the_side_panel`).
                if self.settings.show_side_panel && self.editor.tool != Tool::Crop {
                    let side = egui::Panel::right("properties")
                        .frame(egui::Frame::new().fill(pal.panel).inner_margin(
                            egui::Margin::symmetric(crate::editor::props::PANEL_MARGIN as i8, 0),
                        ))
                        .exact_size(panels::PANEL_WIDTH)
                        .resizable(false)
                        // Its one edge line is drawn with the shadow.
                        .show_separator_line(false)
                        .show(root, |ui| {
                            let (settings, tab) = (&mut self.settings, self.right_tab);
                            self.editor.guarded_ui("Side panel", |ed| {
                                panels::show(ui, ed, settings, tab);
                            });
                        });
                    panel_shadow(ctx, side.response.rect, pal.border);
                }
                egui::CentralPanel::no_frame().show(root, |ui| {
                    let settings = &mut self.settings;
                    self.editor.ocr.canvas = Some(ui.max_rect());
                    self.editor
                        .guarded_ui("Canvas", |ed| canvas::show(ui, ed, settings));
                });
            }
            MainView::Library => {
                egui::CentralPanel::default().show(root, |ui| {
                    let mut action = None;
                    self.guarded("Library", |app| {
                        action = app
                            .library_view
                            .show(ui, app.library.as_ref(), &mut app.editor);
                    });
                    if let Some(a) = action {
                        self.library_action(a);
                    }
                });
            }
        }

        if let Some(id) = self.editor.chosen.take() {
            self.invoke(ctx, id);
        }
        // The canvas ran a command that stopped before work that may slow the
        // computer down (a crop by Enter or the Crop button): ask, as for one
        // started from a menu (`cropping_on_the_canvas_asks_before_slow_work`).
        if let Some(work) = self.editor.pending_slow.take() {
            self.dialog = Some(Dialog::SlowWork(work));
        }
        self.guarded("Thumbnails", |app| app.thumbnails(ctx));
        self.guarded("Dialog", |app| app.dialogs(ctx));
        self.editor.ocr.panel_hidden =
            !self.settings.show_side_panel || self.editor.tool == Tool::Crop;
        self.editor
            .guarded_ui("Text recognition", |ed| crate::ocr_ui::show(ctx, ed));
        if std::mem::take(&mut self.editor.ocr.show_review) {
            self.right_tab = RightTab::Properties;
        }

        let title = match self.editor.tab() {
            Some(t) => format!(
                "{TITLE_PREFIX} Editor — {}{}",
                t.title(),
                if t.unsaved() { " •" } else { "" }
            ),
            None => format!("{TITLE_PREFIX} Editor"),
        };
        // Only on change: setting the title makes Windows request another frame,
        // so doing it every frame kept the app repainting while idle.
        if title != self.last_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }

        let mine = crate::editor::color_picker::my_colors(ctx);
        if mine != self.settings.my_colors {
            self.settings.my_colors = mine;
        }

        // Persist settings shortly after any change (Quick Styles, presets, toolbar...).
        if self.settings_checked.elapsed().as_secs_f32() > 1.0 {
            self.settings_checked = std::time::Instant::now();
            let json = serde_json::to_string(&self.settings).unwrap_or_default();
            if json != self.saved_settings {
                if !self.saved_settings.is_empty() {
                    self.settings.save_as(&self.paths, Owner::Editor);
                }
                self.saved_settings = json;
            }
        }
    }
}

/// Until closing for an update that did not come about is forgotten.
const RESTART_FRAMES: u8 = 10;

/// What the user chose in the updates dialog.
enum UpdateAnswer {
    Update,
    Page(Version),
    Skip(Version),
    Close,
}

fn updates_dialog(
    ui: &mut egui::Ui,
    updates: &Updates,
    newer: Option<Version>,
) -> Option<UpdateAnswer> {
    let current = Version::current();
    let mut answer = None;
    let mut button = |ui: &mut egui::Ui, text: &str, a: UpdateAnswer| {
        if ui.button(text).clicked() {
            answer = Some(a);
        }
    };
    match (&updates.install, newer) {
        (Install::Fetching(f), _) => {
            let (done, total) = f.progress();
            ui.heading("Downloading the update");
            ui.add_space(6.0);
            let part = if total == 0 {
                0.0
            } else {
                done as f32 / total as f32
            };
            let mb = |bytes: u64| bytes / 1_000_000;
            let text = format!("{} of {} MB", mb(done), mb(total));
            ui.add(egui::ProgressBar::new(part).text(if total == 0 {
                String::new()
            } else {
                text
            }));
            ui.label("Peekture then closes, updates itself and starts again.");
            ui.add_space(6.0);
            button(ui, "Cancel", UpdateAnswer::Close);
        }
        (Install::Ready(_), _) => {
            ui.heading("The update is ready");
            ui.label("Peekture closes, updates itself and starts again.");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                button(ui, "Restart Now", UpdateAnswer::Update);
                button(ui, "Later", UpdateAnswer::Close);
            });
        }
        (Install::Failed(e), _) => {
            ui.heading("Peekture could not be updated");
            ui.add(egui::Label::new(format!("{e}.")).wrap());
            ui.label(format!("This is still version {current}."));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if updates.way.is_some() {
                    button(ui, "Try Again", UpdateAnswer::Update);
                }
                if let Some(v) = newer {
                    button(ui, "Download Page…", UpdateAnswer::Page(v));
                }
                button(ui, "Close", UpdateAnswer::Close);
            });
        }
        (Install::Idle, Some(v)) => {
            ui.heading(format!("Peekture {v} is available"));
            ui.label(format!("This is version {current}."));
            if updates.way.is_some() {
                ui.label("Update now? Peekture closes, updates itself and starts again.");
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if updates.way.is_some() {
                    button(ui, "Update Now", UpdateAnswer::Update);
                    button(ui, "What's New…", UpdateAnswer::Page(v));
                } else {
                    button(ui, "Download…", UpdateAnswer::Page(v));
                }
                button(ui, "Skip This Version", UpdateAnswer::Skip(v));
                button(ui, "Later", UpdateAnswer::Close);
            });
        }
        (Install::Idle, None) => {
            ui.heading("Check for Updates");
            if updates.waiting.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Looking for a new version…");
                });
            } else if let Some(e) = &updates.failed {
                ui.label(format!("Could not look for a new version: {e}"));
            } else {
                ui.label(format!("Peekture {current} is the newest version."));
            }
            ui.add_space(6.0);
            button(ui, "Close", UpdateAnswer::Close);
        }
    }
    answer
}

impl PeektureApp {
    /// For pictures of the app: as if it could update itself.
    pub fn show_as_updatable(&mut self) {
        self.updates.way = Some(updates::install::Way::Files);
    }

    /// Look for a new version once a day and offer to install it (only the
    /// program itself does).
    pub fn look_for_updates_daily(&mut self) {
        self.updates.daily = true;
        self.updates.way = updates::install::Way::here();
        if let Some(e) = updates::install::left_over(&self.paths.root) {
            self.updates.install = Install::Failed(e);
        }
    }

    /// Open a folder in the platform's file manager, or a web page in the
    /// browser; refused like a native dialog (control channel, tests).
    pub(crate) fn reveal_folder(&mut self, path: &Path) {
        if self.native_dialog_allowed() {
            open_in_file_manager(path);
        }
    }

    /// Run UI code that may change anything in the app (menus, toolbar, tray,
    /// status bar, dialogs, Library view). A panic is a bug: it is reported,
    /// the document goes back as in [`Editor::guarded_ui`] and an open dialog
    /// closes, and the app keeps running.
    fn guarded(&mut self, what: &str, f: impl FnOnce(&mut Self)) {
        let point = self.editor.guard_point();
        if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self))) {
            self.dialog = None;
            self.editor
                .restore_after_panic(point, what, payload.as_ref());
        }
    }

    /// Never open native file dialogs or file-manager windows (for tests).
    /// Copies go to a clipboard in memory, not to the user's, and no text is
    /// read: that would download the text recognition.
    pub fn disable_native_ui(&mut self) {
        self.native_ui = false;
        self.clipboard.keep_in_memory();
        self.editor.hold_text_recognition();
    }
}

/// The side panel's left edge: one line, and a soft shadow on the canvas
/// (the status bar's frame draws the line under the panel).
fn panel_shadow(ctx: &Context, panel: egui::Rect, edge: egui::Color32) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Middle,
        egui::Id::new("panel-shadow"),
    ));
    for i in 0..6u8 {
        let x = panel.left() - 0.5 - f32::from(i);
        painter.vline(
            x,
            panel.y_range(),
            egui::Stroke::new(1.0, egui::Color32::from_black_alpha(18 - 3 * i)),
        );
    }
    painter.vline(
        panel.left() + 0.5,
        panel.y_range(),
        egui::Stroke::new(1.0, edge),
    );
}

fn open_in_file_manager(path: &Path) {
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

/// Why `name` cannot be used as a document name, if it cannot.
fn rename_problem(name: &str) -> Option<&'static str> {
    let n = name.trim();
    if n.is_empty() {
        Some("Enter a name.")
    } else if n
        .chars()
        .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
    {
        Some("A name cannot contain \\ / : * ? \" < > |")
    } else if n.ends_with('.') {
        Some("A name cannot end with a dot.")
    } else {
        None
    }
}

/// Bytes of an image as exported (with its effects).
fn rendered_bytes(d: &Document) -> u64 {
    let (w, h) = peekture_render::effects_size(d.width().into(), d.height().into(), &d.effects);
    memory::image_bytes(w, h)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;

    #[test]
    fn a_panic_in_app_ui_is_reported_and_undone() {
        let data = std::env::temp_dir().join(format!("peekture-guard-{}", std::process::id()));
        let paths = Paths {
            root: data.clone(),
            portable: true,
        };
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths));
        let app = harness.state_mut();
        app.disable_native_ui();
        app.editor.open(Document::new(RgbaImage::new(10, 10)), None);
        app.dialog = Some(Dialog::About);
        app.guarded("Toolbar", |app| {
            if let Some(t) = app.editor.tab_mut() {
                t.doc = Document::new(RgbaImage::new(5, 5));
            }
            panic!("boom");
        });
        assert_eq!(app.editor.doc().unwrap().width(), 10);
        assert!(app.dialog.is_none());
        let status = app.editor.status.as_ref().map(|(m, _)| m.clone());
        assert!(
            status
                .as_deref()
                .is_some_and(|m| m.contains("Toolbar failed (boom)")),
            "{status:?}"
        );
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// The notice in the menu bar opens the dialog, and goes once skipped.
    #[test]
    fn a_new_version_is_told_until_it_is_skipped() {
        use egui_kittest::kittest::Queryable as _;
        let data = std::env::temp_dir().join(format!("peekture-newer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let paths = Paths {
            root: data.clone(),
            portable: true,
        };
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1200.0, 800.0))
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths));
        let app = harness.state_mut();
        app.disable_native_ui();
        assert!(!app.updates.daily, "tests never ask");
        app.settings.newest_version = Some("999.1.0".into());
        harness.run_steps(3);
        harness
            .get_by_label("Peekture 999.1.0 is available")
            .click();
        harness.run_steps(3);
        harness.get_by_label("Skip This Version").click();
        harness.run_steps(3);
        assert!(harness.state().dialog.is_none());
        assert!(
            harness
                .query_by_label("Peekture 999.1.0 is available")
                .is_none()
        );

        // Asked for, it is shown all the same; without a network, why not.
        let ctx = harness.ctx.clone();
        for (newest, text) in [
            (Some("999.1.0"), "Peekture 999.1.0 is available"),
            (None, "Could not look for a new version: switched off"),
        ] {
            let app = harness.state_mut();
            app.settings.newest_version = newest.map(str::to_owned);
            app.run(&ctx, "help.checkForUpdates", &serde_json::json!({}))
                .unwrap();
            assert!(app.updates.waiting.is_none(), "asked GitHub");
            harness.run_steps(3);
            harness.get_by_label(text);
        }
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// The app with version 999.1.0 out and able to update itself, though no
    /// test reaches the network or installs anything.
    fn updatable(tag: &str) -> (PathBuf, egui_kittest::Harness<'static, PeektureApp>) {
        let data = std::env::temp_dir().join(format!("peekture-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let paths = Paths {
            root: data.clone(),
            portable: true,
        };
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1200.0, 800.0))
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths));
        let app = harness.state_mut();
        app.disable_native_ui();
        app.updates.way = Some(updates::install::Way::Files);
        app.settings.newest_version = Some("999.1.0".into());
        // Looked a moment ago: not again.
        let now = std::time::SystemTime::now();
        let now = now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        app.settings.updates_checked = now;
        app.updates.daily = true;
        (data, harness)
    }

    #[test]
    fn the_user_is_asked_once_a_day_whether_to_update() {
        use egui_kittest::kittest::Queryable;
        let (data, mut harness) = updatable("ask-update");
        // Not in the middle of something.
        harness.state_mut().dialog = Some(Dialog::About);
        harness.run_steps(3);
        assert!(matches!(harness.state().dialog, Some(Dialog::About)));
        let app = harness.state_mut();
        app.dialog = None;
        app.new_from_image(RgbaImage::new(400, 300), None);
        let d = &mut app.editor.tab_mut().unwrap().doc;
        let rect = peekture_doc::Rect::from_xywh(10.0, 10.0, 100.0, 40.0);
        let kind = peekture_doc::ObjectKind::Text {
            rect,
            text: "x".into(),
        };
        let id = d.add(kind, Default::default());
        app.editor.begin_text_edit(id);
        harness.run_steps(3);
        assert!(harness.state().editor.text_edit.is_some());
        assert!(harness.state().dialog.is_none(), "asked while typing");
        harness.state_mut().editor.text_edit = None;
        harness.run_steps(3);
        harness.get_by_label("Update Now");
        harness.get_by_label("Later").click();
        harness.run_steps(5);
        assert!(harness.state().dialog.is_none(), "asked again at once");
        let app = harness.state_mut();
        app.settings.update_asked -= 25 * 60 * 60;
        app.settings.skipped_version = Some("999.1.0".into());
        harness.run_steps(3);
        assert!(harness.state().dialog.is_none(), "a version skipped");
        harness.state_mut().settings.skipped_version = None;
        harness.run_steps(3);
        harness.get_by_label("Update Now");
        assert!(harness.state().updates.waiting.is_none(), "asked GitHub");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_download_can_be_cancelled_and_a_failed_one_is_told() {
        use egui_kittest::kittest::Queryable;
        let (data, mut harness) = updatable("cancel-update");
        let (fetching, _tx) = updates::Fetching::fake();
        let stopped = fetching.stopped();
        harness.state_mut().updates.install = Install::Fetching(fetching);
        harness.state_mut().dialog = Some(Dialog::Updates);
        harness.run_steps(3);
        harness.get_by_label("Downloading the update");
        assert!(!stopped());
        harness.get_by_label("Cancel").click();
        harness.run_steps(3);
        assert!(stopped() && harness.state().dialog.is_none());
        assert!(harness.state().updates.restarting.is_none());

        let (fetching, tx) = updates::Fetching::fake();
        harness.state_mut().updates.install = Install::Fetching(fetching);
        harness.state_mut().dialog = Some(Dialog::Updates);
        tx.send(Err("no connection".into())).unwrap();
        harness.run_steps(3);
        harness.get_by_label("no connection.");
        harness.get_by_label("Try Again");
        harness.get_by_label("Close").click();
        harness.run_steps(3);
        assert!(matches!(harness.state().updates.install, Install::Idle));
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Cancel at "Save changes?": closing the program hours later does not
    /// install the update and start it again.
    #[test]
    fn staying_open_keeps_the_update_for_later() {
        use egui_kittest::kittest::Queryable;
        let (data, mut harness) = updatable("stay-update");
        let app = harness.state_mut();
        app.settings.auto_save_to_library = false;
        app.new_from_image(RgbaImage::new(40, 30), None);
        assert!(!app.unsaved_files().is_empty());
        let (fetching, tx) = updates::Fetching::fake();
        app.updates.install = Install::Fetching(fetching);
        tx.send(Ok(updates::install::Plan::broken(&data))).unwrap();
        let close = |harness: &mut egui_kittest::Harness<'static, PeektureApp>| {
            let root = harness.input_mut().viewports.entry(egui::ViewportId::ROOT);
            root.or_default().events.push(egui::ViewportEvent::Close);
            harness.step();
        };
        harness.step();
        assert!(harness.state().updates.restarting.is_some());
        close(&mut harness);
        assert!(matches!(harness.state().dialog, Some(Dialog::ConfirmExit)));
        harness.run_steps(30);
        assert!(harness.state().updates.restarting.is_some(), "still asked");
        harness.state_mut().dialog = None;
        harness.run_steps(15);
        assert!(harness.state().updates.restarting.is_none());
        assert!(matches!(harness.state().updates.install, Install::Ready(_)));

        // Now for the update. It cannot start, so the program stays, and with
        // it the recovery copies.
        harness.state_mut().dialog = Some(Dialog::Updates);
        harness.run_steps(3);
        harness.get_by_label("Restart Now").click();
        harness.step();
        harness.state_mut().exit_confirmed = true;
        close(&mut harness);
        assert!(matches!(
            harness.state().updates.install,
            Install::Failed(_)
        ));
        assert!(harness.state().recovery.is_some());
        assert!(!harness.state().exit_confirmed, "the next exit asks");
        harness.run_steps(3);
        harness.get_by_label("Peekture could not be updated");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Saving a large image first kept the capture waiting.
    #[test]
    fn a_capture_is_asked_for_before_the_image_is_saved() {
        let data = std::env::temp_dir().join(format!("peekture-asked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let paths = Paths {
            root: data.clone(),
            portable: true,
        };
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths));
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        app.disable_native_ui();
        let asked = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = asked.clone();
        app.set_capture_link(Box::new(move |_| {
            count.set(count.get() + 1);
            Ok(())
        }));
        app.new_from_image(RgbaImage::new(40, 30), None);
        let i = app.editor.active.unwrap();
        assert!(app.editor.tabs[i].path.is_some());
        app.editor
            .edit("Colour", |d| d.canvas_color = peekture_doc::Color::RED);
        // As from a menu: within a frame, which still draws the menu.
        app.save_next = None;
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| {
            app.start_capture(ctx, None);
        });
        assert_eq!(asked.get(), 1);
        assert!(app.editor.tabs[i].unsaved(), "saved first");
        let asked = app.save_next.unwrap().1;
        while harness.state().editor.tabs[i].unsaved() {
            assert!(ctx.cumulative_frame_nr() < asked + 4, "never saved");
            harness.step();
        }
        assert!(
            ctx.cumulative_frame_nr() > asked + 2,
            "the menu is still up"
        );
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_grab_text_capture_opens_and_shows_its_text() {
        let data = std::env::temp_dir().join(format!("peekture-grabtext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let paths = Paths {
            root: data.clone(),
            portable: true,
        };
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths));
        let ctx = harness.ctx.clone();
        // No frame runs after this, so the recognition is queued, never
        // started (it would download its models).
        let app = harness.state_mut();
        app.disable_native_ui();
        let entries = |app: &PeektureApp| app.library.as_ref().map_or(0, |l| l.entries().len());
        let (tabs, kept) = (app.editor.tabs.len(), entries(app));
        let grab = inbox::Meta {
            grab_text: true,
            ..inbox::Meta::default()
        };
        app.inbox.put(&RgbaImage::new(8, 6), &grab).unwrap();
        app.take_from_inbox(&ctx, true);
        assert_eq!(app.editor.tabs.len(), tabs + 1, "opened");
        assert_eq!(
            app.editor.doc().map(|d| (d.width(), d.height())),
            Some((8, 6)),
            "the capture is the active tab"
        );
        assert_eq!(entries(app), kept + 1, "kept in the Library");
        assert!(app.editor.ocr.is_busy(), "its text is being recognised");
        assert!(app.inbox.pending().is_empty(), "taken out of the inbox");
        // Also when it waited in the inbox from an earlier run.
        app.inbox.put(&RgbaImage::new(8, 8), &grab).unwrap();
        app.take_from_inbox(&ctx, false);
        assert_eq!(app.editor.tabs.len(), tabs + 2);
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn files_handed_over_by_a_later_launch_open_in_tabs() {
        let data = std::env::temp_dir().join(format!("peekture-handover-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let file = data.join("handed.peekture");
        peekture_io::save(&Document::new(RgbaImage::new(7, 9)), &file).unwrap();
        let paths = Paths {
            root: data.join("data"),
            portable: true,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, Some(rx), Vec::new(), paths));
        harness.state_mut().disable_native_ui();
        tx.send(AppEvent::Open(vec![file.clone()])).unwrap();
        harness.run();
        let app = harness.state();
        assert_eq!(
            app.editor.doc().map(|d| (d.width(), d.height())),
            Some((7, 9))
        );
        assert!(
            app.editor
                .tabs
                .iter()
                .any(|t| t.path.as_deref() == Some(file.as_path()))
        );
        assert!(app.dialog.is_none());
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    fn inbox_rig(tag: &str) -> (PathBuf, Paths) {
        let data =
            std::env::temp_dir().join(format!("peekture-inbox-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let paths = Paths {
            root: data.clone(),
            portable: true,
        };
        (data, paths)
    }

    fn inbox_files(paths: &Paths) -> Vec<String> {
        std::fs::read_dir(paths.inbox_dir())
            .map(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_capture_goes_through_the_inbox_into_the_library() {
        let (data, paths) = inbox_rig("live");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let library_before = app.library.as_ref().map_or(0, |l| l.entries().len());
        app.on_captured(
            &ctx,
            Captured {
                image: RgbaImage::new(11, 6),
                source: Some("Notepad".into()),
                options: Default::default(),
            },
        );
        let doc = app.editor.doc().unwrap();
        assert_eq!((doc.width(), doc.height()), (11, 6));
        assert_eq!(doc.meta.source.as_deref(), Some("Notepad"));
        assert_eq!(
            app.library.as_ref().map_or(0, |l| l.entries().len()),
            library_before + 1
        );
        assert_eq!(
            inbox_files(&paths),
            Vec::<String>::new(),
            "taken out of the inbox"
        );
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// A window saved maximised is built without it, so it is not shown
    /// (blank, white) before it is drawn; any other is built as saved.
    #[test]
    fn a_window_saved_maximised_is_built_without_it() {
        let saved = egui::ViewportBuilder::default()
            .with_inner_size([800.0, 600.0])
            .with_maximized(true);
        let (built, was) = hold_back_maximize(saved);
        assert!(was);
        assert_eq!(built.maximized, Some(false));
        assert_eq!(built.inner_size, Some(vec2(800.0, 600.0)));
        for saved in [
            egui::ViewportBuilder::default(),
            egui::ViewportBuilder::default().with_maximized(false),
        ] {
            let (built, was) = hold_back_maximize(saved.clone());
            assert!(!was);
            assert_eq!(built, saved);
        }
    }

    /// The window cloaked at start shows once drawn at its size, after half a
    /// second without frames, or at once when it starts minimised.
    #[test]
    fn the_window_cloaked_at_start_is_shown_once_drawn() {
        use std::time::Duration;
        let soon = Duration::from_millis(10);
        assert!(!reveal_now(0, soon, false));
        assert!(!reveal_now(2, soon, false));
        assert!(reveal_now(3, soon, false));
        assert!(reveal_now(0, Duration::from_millis(600), false));
        assert!(reveal_now(0, soon, true));
    }

    /// Saved maximised, the window is maximised on the first frame before
    /// anything else: a capture taken quietly (no preview) then still leaves
    /// it minimised, not maximised back up.
    #[test]
    fn a_window_saved_maximised_is_maximised_first_and_a_quiet_capture_still_minimises_it() {
        let (data, paths) = inbox_rig("maximised");
        let quiet = inbox::Meta {
            preview_in_editor: false,
            ..inbox::Meta::default()
        };
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        // A start as the Capture program makes it, on the next frame (the
        // harness has drawn the first ones already).
        Inbox::new(paths.inbox_dir())
            .put(&RgbaImage::new(4, 3), &quiet)
            .unwrap();
        let app = harness.state_mut();
        app.maximize_at_start();
        app.take_captures_at_start();
        app.inbox_swept = false;
        harness.step();
        let commands = &harness.output().viewport_output[&egui::ViewportId::ROOT].commands;
        let at = |c: ViewportCommand| commands.iter().position(|x| *x == c);
        let (max, min) = (
            at(ViewportCommand::Maximized(true)),
            at(ViewportCommand::Minimized(true)),
        );
        assert!(
            max.zip(min).is_some_and(|(max, min)| max < min),
            "{commands:?}"
        );
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// An image on the clipboard larger than Peekture allows is refused,
    /// pasted into a capture or as a new one; it went in unchecked.
    #[test]
    fn a_clipboard_image_too_large_is_refused() {
        let (data, paths) = inbox_rig("too-large");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state_mut();
        let tabs = app.editor.tabs.len();
        let long = RgbaImage::new(1, 1_000_001);
        let err = app.paste_image_data(long.clone()).unwrap_err();
        assert!(err.contains("megapixels"), "{err}");
        assert_eq!(app.editor.tabs.len(), tabs);
        assert!(PeektureApp::image_allowed(&RgbaImage::new(1, 1_000_000)).is_ok());
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    fn boxed(x: f32) -> peekture_doc::ObjectKind {
        peekture_doc::ObjectKind::Shape {
            rect: peekture_doc::Rect::from_xywh(x, 20.0, 30.0, 20.0),
        }
    }

    /// An app on one capture, 200 × 100 with two objects, the second a solid
    /// blur over part of the image.
    fn copy_rig(tag: &str) -> (PathBuf, egui_kittest::Harness<'static, PeektureApp>) {
        let (data, paths) = inbox_rig(tag);
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state_mut();
        app.editor.memory = || None;
        app.editor.tabs.clear();
        app.editor.active = None;
        let mut doc = Document::new(RgbaImage::from_pixel(
            200,
            100,
            image::Rgba([10, 200, 30, 255]),
        ));
        doc.add(boxed(10.0), Default::default());
        let rect = peekture_doc::Rect::from_xywh(100.0, 40.0, 40.0, 30.0);
        let solid = peekture_doc::Style {
            blur: peekture_doc::BlurMode::Solid,
            ..Default::default()
        };
        doc.add(peekture_doc::ObjectKind::Blur { rect }, solid);
        app.editor.open(doc, None);
        (data, harness)
    }

    /// A copied capture, by Copy All or by Select All and Copy, pastes with
    /// its objects: into itself, again, into another capture and, its own
    /// closed, as a new one. Other programs get the flat picture.
    #[test]
    fn a_copied_capture_pastes_with_its_objects() {
        use peekture_doc::ObjectKind;
        for all in [false, true] {
            let (data, mut harness) = copy_rig(&format!("copy-whole-{all}"));
            let ctx = harness.ctx.clone();
            let app = harness.state_mut();
            let none = serde_json::Value::Null;
            let was = app.editor.doc().unwrap().clone();
            if all {
                app.run(&ctx, "edit.copyAll", &none).unwrap();
            } else {
                app.run(&ctx, "edit.selectAll", &none).unwrap();
                app.run(&ctx, "edit.copy", &none).unwrap();
            }
            let flat = peekture_render::render(&was, &Default::default()).image;
            assert!(app.clipboard.image() == Some(flat), "for other programs");

            let kinds = |app: &PeektureApp| -> Vec<&'static str> {
                let objects = &app.editor.doc().unwrap().objects;
                objects.iter().map(|o| o.kind.name()).collect()
            };
            app.run(&ctx, "edit.paste", &none).unwrap();
            let once = ["Shape", "Blur", "Image", "Shape", "Blur"];
            assert_eq!(kinds(app), once);
            let d = app.editor.doc().unwrap();
            let mut ids: Vec<u64> = d.objects.iter().map(|o| o.id).collect();
            assert_eq!(app.editor.selection(), ids[2..], "all of them selected");
            ids.dedup();
            assert_eq!(ids.len(), 5);
            let ObjectKind::Image { pixels, rect } = &d.objects[2].kind else {
                panic!("no picture");
            };
            assert!(std::sync::Arc::ptr_eq(pixels, &was.base), "copied");
            assert_eq!(rect.min, peekture_doc::Pt::ZERO, "in the middle");
            app.run(&ctx, "edit.paste", &none).unwrap();
            assert_eq!(kinds(app).len(), 8, "twice");
            app.editor.undo();
            assert_eq!(kinds(app), once);
            app.editor.undo();
            assert!(app.editor.doc().unwrap().same_as(&was), "one step each");

            // Another capture; then with nothing open.
            let other = Document::new(RgbaImage::new(600, 400));
            app.editor.open(other, None);
            app.run(&ctx, "edit.paste", &none).unwrap();
            assert_eq!(kinds(app), once[2..]);
            app.editor.close(1);
            app.editor.close(0);
            app.run(&ctx, "edit.paste", &none).unwrap();
            let d = app.editor.doc().unwrap();
            assert!(std::sync::Arc::ptr_eq(&d.base, &was.base));
            assert_eq!(d.objects, was.objects);
            assert!(app.editor.tab().unwrap().path.is_some(), "in the Library");
            drop(harness);
            std::fs::remove_dir_all(&data).ok();
        }
    }

    /// Cut with everything selected copies the capture and leaves an empty
    /// image of its size, onto which Paste brings everything back.
    #[test]
    fn cutting_everything_empties_the_image() {
        let (data, mut harness) = copy_rig("cut-whole");
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let none = serde_json::Value::Null;
        let flat = |app: &PeektureApp| peekture_render::flatten(app.editor.doc().unwrap());
        let was = flat(app);
        app.run(&ctx, "edit.selectAll", &none).unwrap();
        for id in ["edit.cut", "edit.delete", "image.flatten"] {
            assert_eq!(app.command_enabled(id), Ok(()), "{id}");
        }
        app.run(&ctx, "edit.cut", &none).unwrap();
        let d = app.editor.doc().unwrap();
        assert_eq!((d.width(), d.height(), d.objects.len()), (200, 100, 0));
        assert!(d.base.pixels().all(|p| p.0[3] == 0), "the picture stayed");
        app.run(&ctx, "edit.paste", &none).unwrap();
        assert!(flat(app) == was);
        assert_eq!(app.editor.selection().len(), 3);
        app.editor.undo();
        app.editor.undo();
        let d = app.editor.doc().unwrap();
        assert_eq!(d.objects.len(), 2, "one step each");
        assert!(flat(app) == was);
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// An image another program put on the clipboard after a copy here is
    /// pasted, not the copy. The copy's own picture put back by a clipboard
    /// manager is no newer, nor is what was there before.
    #[test]
    fn what_another_program_copied_since_is_pasted() {
        let (data, mut harness) = copy_rig("newer-copy");
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let none = serde_json::Value::Null;
        let id = app.editor.doc().unwrap().objects[0].id;
        let foreign = RgbaImage::new(7, 5);
        app.clipboard.set_image(&foreign).unwrap();
        for whole in [true, false] {
            let pasted = |app: &mut PeektureApp| {
                app.run(&ctx, "edit.paste", &none).unwrap();
                let n = app.editor.selection().len();
                let b = app.editor.selected_object().unwrap().bounds();
                app.editor.undo();
                (n, b.width())
            };
            if whole {
                app.run(&ctx, "edit.copyAll", &none).unwrap();
            } else {
                app.editor.select_only(id);
                app.run(&ctx, "edit.copy", &none).unwrap();
            }
            let ours = if whole { (3, 200.0) } else { (1, 30.0) };
            assert_eq!(pasted(app), ours, "{whole}");
            if whole {
                let same = app.clipboard.image().unwrap();
                app.clipboard.set_image(&same).unwrap();
                assert_eq!(pasted(app), ours, "put back");
            }
            app.clipboard.set_image(&foreign).unwrap();
            assert_eq!(pasted(app), (1, 7.0), "{whole}: newer");
            // Text is not pasted as the old copy.
            app.clipboard.hold_text();
            let n = app.editor.doc().unwrap().objects.len();
            app.run(&ctx, "edit.paste", &none).unwrap();
            assert_eq!(app.editor.doc().unwrap().objects.len(), n, "{whole}: text");
            let (said, _) = app.editor.status.as_ref().unwrap();
            assert!(said.contains("no image"), "{said}");
        }
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// While the Library is shown, Cut, Copy and Delete from the keys
    /// or the Edit menu leave the capture behind it alone, the whole of it
    /// selected before or an object. Paste shows the Editor.
    #[test]
    fn the_capture_behind_the_library_is_not_cut_or_copied() {
        let (data, mut harness) = copy_rig("library-cut");
        let ctx = harness.ctx.clone();
        let none = serde_json::Value::Null;
        let was = harness.state().editor.doc().unwrap().clone();
        for whole in [true, false] {
            let app = harness.state_mut();
            if whole {
                app.run(&ctx, "edit.selectAll", &none).unwrap();
            } else {
                app.editor.select_only(was.objects[0].id);
            }
            app.run(&ctx, "view.library", &none).unwrap();
            for event in [egui::Event::Cut, egui::Event::Copy] {
                harness.event(event);
                harness.run();
            }
            let app = harness.state_mut();
            assert!(!app.editor.everything_selected());
            for id in ["edit.cut", "edit.copy", "edit.delete"] {
                app.invoke(&ctx, id);
            }
            assert!(app.editor.doc().unwrap().same_as(&was), "{whole}");
            assert!(app.clipboard.image().is_none(), "{whole}");
            assert!(app.view == MainView::Library);
        }
        let app = harness.state_mut();
        app.clipboard.set_image(&RgbaImage::new(7, 5)).unwrap();
        app.invoke(&ctx, "edit.paste");
        assert!(app.view == MainView::Editor);
        assert_eq!(app.editor.doc().unwrap().objects.len(), 3);
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Only the picture of a pasted capture copied: other programs get it with
    /// the blur above it, Peekture the picture alone.
    #[test]
    fn a_layer_copied_alone_keeps_what_a_blur_hides() {
        let (data, mut harness) = copy_rig("copy-layer");
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let none = serde_json::Value::Null;
        app.run(&ctx, "edit.copyAll", &none).unwrap();
        let flat = app.clipboard.image().unwrap();
        app.run(&ctx, "edit.paste", &none).unwrap();
        let layer = app.editor.selection()[0];
        app.editor.select_only(layer);
        app.run(&ctx, "edit.copy", &none).unwrap();
        let got = app.clipboard.image().unwrap();
        assert_eq!(got.dimensions(), (200, 100));
        let green = image::Rgba([10, 200, 30, 255]);
        assert_ne!(flat.get_pixel(120, 55), &green, "no blur there");
        assert_eq!(got.get_pixel(120, 55), flat.get_pixel(120, 55));
        assert_eq!(got.get_pixel(10, 30), &green, "the box is not on it");
        assert_eq!(app.editor.clipboard_objects.len(), 1);
        // Without the blur, its own pixels.
        let blur = app.editor.doc().unwrap().objects[4].id;
        app.editor.edit("Delete", |d| {
            d.remove(blur);
        });
        app.run(&ctx, "edit.copy", &none).unwrap();
        let got = app.clipboard.image().unwrap();
        assert!(got.pixels().all(|p| p == &green));
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Pasted, a capture is an image object with its blur above it. Copied
    /// again, other programs get what they look like together, not the bare
    /// image.
    #[test]
    fn a_pasted_capture_copied_again_keeps_its_blur() {
        let (data, mut harness) = copy_rig("copy-again");
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let none = serde_json::Value::Null;
        app.run(&ctx, "edit.copyAll", &none).unwrap();
        let flat = app.clipboard.image().unwrap();
        app.run(&ctx, "edit.paste", &none).unwrap();
        app.run(&ctx, "edit.copy", &none).unwrap();
        assert!(app.clipboard.image() == Some(flat));
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Deleting in the Library removed the file for good, one without asking;
    /// deleting anywhere lost the changes since it was last saved.
    #[test]
    fn a_capture_deleted_in_the_library_is_in_the_recycle_bin() {
        let (data, mut harness) = copy_rig("delete-recycles");
        let app = harness.state_mut();
        let doc = Document::new(RgbaImage::new(20, 10));
        let [a, b] = [0, 1].map(|_| app.library.as_mut().unwrap().add(&doc).unwrap());
        // Open twice, and changed; the other deleted by hand meanwhile.
        app.editor.open(doc.clone(), Some(a.clone()));
        app.editor.open(doc, Some(a.clone()));
        app.editor.edit("Corners", |d| d.corner_radius = 4.0);
        app.settings.push_recent(a.clone());
        std::fs::remove_file(&b).unwrap();
        app.delete_files(&[a.clone(), b.clone()], 0);
        let recycled = app.paths.root.join("recycled");
        let kept = peekture_io::open(&recycled.join(a.file_name().unwrap())).unwrap();
        assert_eq!(kept.corner_radius, 4.0);
        assert!(!a.exists() && !app.settings.recent_files.contains(&a));
        assert!(app.editor.tabs.iter().all(|t| t.path.is_none()));
        let lib = app.library.as_ref().unwrap();
        assert!(!lib.contains(&a) && !lib.contains(&b));

        // From the tray, elsewhere than in the Library, and open twice with
        // another between: one file.
        let [c, d] = ["c", "d"].map(|n| app.paths.root.join(format!("{n}.peekture")));
        let doc = Document::new(RgbaImage::new(20, 10));
        let first = app.editor.tabs.len();
        for p in [&c, &d, &c] {
            peekture_io::save(&doc, p).unwrap();
            app.editor.open(doc.clone(), Some(p.clone()));
        }
        app.editor.edit("Corners", |d| d.corner_radius = 4.0);
        app.delete_many(vec![first, first + 1, first + 2]);
        let kept = peekture_io::open(&recycled.join("c.peekture")).unwrap();
        assert_eq!(kept.corner_radius, 4.0);
        let (said, _) = app.editor.status.take().unwrap();
        assert_eq!(said, "Moved 2 captures to the Recycle Bin");
        assert_eq!(app.editor.tabs.len(), first);
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// A Library capture that cannot be deleted stays in the Library, and open
    /// with its changes; a message names it. The others go.
    #[test]
    fn a_capture_that_cannot_be_deleted_stays_and_is_named() {
        let (data, mut harness) = copy_rig("delete-fails");
        let app = harness.state_mut();
        let files: Vec<PathBuf> = (1..=3)
            .map(|w| {
                let doc = Document::new(RgbaImage::new(w * 10, 10));
                let path = app.library.as_mut().unwrap().add(&doc).unwrap();
                app.editor.open(doc, Some(path.clone()));
                path
            })
            .collect();
        // No file any more, so that it cannot be deleted as one.
        std::fs::remove_file(&files[1]).unwrap();
        std::fs::create_dir(&files[1]).unwrap();
        let name = files[1].file_stem().unwrap().to_string_lossy().into_owned();
        for (paths, others) in [(&files[..], true), (&files[1..2], false)] {
            app.dialog = None;
            app.delete_files(paths, 0);
            let open: Vec<_> = app.editor.tabs.iter().map(|t| t.path.as_ref()).collect();
            assert_eq!(open, [None, Some(&files[1])]);
            let lib = app.library.as_ref().unwrap();
            assert_eq!(files.iter().filter(|f| lib.contains(f)).count(), 1);
            let Some(Dialog::Message(said)) = &app.dialog else {
                panic!("no word of it");
            };
            assert!(said.contains("Could not move") && said.contains(name.as_str()));
            assert_eq!(said.contains("Moved 2 captures"), others, "{said}");
        }
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Renamed only in case, an open capture keeps its file, in the Library
    /// and elsewhere; the name of another file is refused.
    #[test]
    fn a_capture_can_be_renamed_in_case_only() {
        let (data, mut harness) = copy_rig("rename-case");
        let app = harness.state_mut();
        let elsewhere = data.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        for library in [true, false] {
            for name in ["other", "shot"] {
                let doc = Document::new(RgbaImage::new(20, 10));
                let path = if library {
                    app.library.as_mut().unwrap().add(&doc).unwrap()
                } else {
                    let path = elsewhere.join(format!("{name} new.peekture"));
                    peekture_io::save(&doc, &path).unwrap();
                    path
                };
                app.editor.open(doc, Some(path));
                app.rename_to(name).unwrap();
            }
            app.rename_to("Shot").unwrap();
            assert!(app.rename_to("other").is_err(), "taken");
            let path = app.editor.tab().unwrap().path.clone().unwrap();
            assert_eq!(path.file_name().unwrap(), "Shot.peekture");
            let mut there = std::fs::read_dir(path.parent().unwrap()).unwrap().flatten();
            assert!(there.any(|f| f.file_name() == "Shot.peekture"));
            assert_eq!(app.library.as_ref().unwrap().contains(&path), library);
        }
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Save As, Export and Rename keep what follows a dot in a name: "v1.2" is
    /// no file of format "2".
    #[test]
    fn a_name_may_have_a_dot() {
        let (data, mut harness) = copy_rig("dot-names");
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let at = |name: &str| serde_json::json!({ "path": data.join(name) });
        app.run(&ctx, "file.export", &at("w1.2")).unwrap();
        assert!(data.join("w1.2.png").exists());
        app.run(&ctx, "file.saveAs", &at("w1.2")).unwrap();
        for (typed, file) in [
            ("w1.2", "w1.2.peekture"),
            ("v1.3", "v1.3.peekture"),
            ("v1.4.peekture", "v1.4.peekture"),
        ] {
            if typed != "w1.2" {
                app.rename_to(typed).unwrap();
            }
            let path = app.editor.tab().unwrap().path.clone().unwrap();
            assert_eq!(path, data.join(file));
            assert!(path.exists());
        }
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn deleting_several_captures_keeps_the_shown_one_and_names_the_skipped() {
        let (data, paths) = inbox_rig("delete-many");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state_mut();
        // [A, B, C] in the Library, D not saved anywhere.
        let mut files = Vec::new();
        for w in [10, 20, 30] {
            let doc = Document::new(RgbaImage::new(w, 10));
            let path = app.library.as_mut().unwrap().add(&doc).unwrap();
            app.editor.open(doc, Some(path.clone()));
            files.push(path);
        }
        app.editor.open(Document::new(RgbaImage::new(40, 10)), None);
        // A shown: deleting the captures after it used to leave D shown,
        // the neighbour of the last one deleted.
        app.editor.activate(0);
        let width = |app: &PeektureApp| app.editor.doc().map(|d| d.width());
        assert_eq!(width(app), Some(10));

        app.delete_many(vec![3, 1, 2]);
        assert_eq!(app.editor.tabs.len(), 2, "B and C deleted, D stays");
        assert_eq!(width(app), Some(10), "A, shown before, stays shown");
        assert!(files[0].exists() && !files[1].exists() && !files[2].exists());
        let status = app.editor.status.as_ref().map(|s| s.0.clone());
        assert_eq!(
            status.as_deref(),
            Some(
                "Moved 2 captures to the Recycle Bin; 1 is not saved to a file yet, so it stays open"
            )
        );

        // Delete on one capture in the tray: A stays shown too. [A, D, E],
        // D saved into the Library first so it has a file.
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let d = app.editor.tabs[1].doc.clone();
        let path = app.library.as_mut().unwrap().add(&d).unwrap();
        app.editor.tabs[1].path = Some(path.clone());
        app.editor.open(Document::new(RgbaImage::new(50, 10)), None);
        app.editor.activate(0);
        app.delete_one(&ctx, 1);
        assert_eq!(app.editor.tabs.len(), 2);
        assert!(!path.exists());
        assert_eq!(width(app), Some(10), "A stays shown");

        // [A, E, F, G], G's file a folder (its delete fails); F listed twice
        // and a capture that does not exist: each acted on once, the failure
        // reported with what was done.
        let mut more = Vec::new();
        for w in [60, 70] {
            let doc = Document::new(RgbaImage::new(w, 10));
            let path = app.library.as_mut().unwrap().add(&doc).unwrap();
            app.editor.open(doc, Some(path.clone()));
            more.push(path);
        }
        std::fs::remove_file(&more[1]).unwrap();
        std::fs::create_dir(&more[1]).unwrap();
        app.editor.activate(0);
        app.dialog = None;
        app.delete_many(vec![2, 2, 99, 3, 1]);
        let widths: Vec<u32> = app.editor.tabs.iter().map(|t| t.doc.width()).collect();
        assert_eq!(widths, [10, 50, 70], "F deleted; E (no file) and G stay");
        assert!(!more[0].exists() && more[1].is_dir());
        assert_eq!(width(app), Some(10), "A stays shown");
        let Some(Dialog::Message(m)) = &app.dialog else {
            panic!("no word of the failure");
        };
        assert_eq!(m.matches("Could not move").count(), 1, "{m}");
        assert!(
            m.ends_with(
                "Moved 1 capture to the Recycle Bin; 1 is not saved to a file yet, so it stays open."
            ),
            "{m}"
        );
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_panic_in_a_tray_action_is_caught() {
        let (data, paths) = inbox_rig("tray-panic");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        app.editor.open(Document::new(RgbaImage::new(40, 30)), None);
        // An object being drawn: the restore takes it away with the drag.
        let before = app.editor.doc().unwrap().clone();
        let id = app.editor.tab_mut().unwrap().doc.add(
            peekture_doc::ObjectKind::Shape {
                rect: peekture_doc::Rect::from_xywh(1.0, 1.0, 5.0, 5.0),
            },
            peekture_doc::Style::default(),
        );
        app.editor.drag = crate::editor::Drag::Create {
            before,
            id,
            start: peekture_doc::Pt::new(1.0, 1.0),
        };
        // Combine asks how much memory is free first: a bug there panics.
        app.editor.memory = || panic!("memory (test)");
        app.tray_action(&ctx, TrayAction::Combine(0));
        assert!(matches!(app.editor.drag, crate::editor::Drag::None));
        let status = app.editor.status.as_ref().map(|s| s.0.clone());
        assert!(
            status
                .as_deref()
                .is_some_and(|s| s.starts_with("Recent Captures failed")),
            "{status:?}"
        );
        assert_eq!(app.editor.tabs.len(), 1);
        assert!(app.editor.doc().unwrap().objects.is_empty());
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Too large for the memory that is free: said in a dialog, as the Library
    /// has no status bar.
    #[test]
    fn a_failed_copy_in_the_library_says_so() {
        let (data, mut harness) = copy_rig("copy-refused");
        let file = data.join("other.png");
        RgbaImage::new(4000, 2500).save(&file).unwrap();
        let app = harness.state_mut();
        let doc = app.open_checked(&file).unwrap();
        let i = app.editor.open(doc, Some(file.clone()));
        assert_eq!(app.editor.active, Some(i));
        app.editor.memory = || {
            Some(peekture_engine::memory::MemoryStatus {
                available: 1 << 20,
                physical: 1 << 20,
                total: 1 << 30,
            })
        };
        app.library_action(LibraryAction::Copy(file));
        assert!(app.clipboard.image().is_none());
        assert!(matches!(&app.dialog, Some(Dialog::Message(m)) if !m.is_empty()));
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Each is refused by its name with a wrong value; one that is not
    /// documented is refused before the command runs.
    #[test]
    fn every_documented_parameter_is_read() {
        use peekture_engine::commands::param_names;
        let (data, mut harness) = copy_rig("documented-parameters");
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let mut read = 0;
        for entry in commands::catalogue() {
            // The document commands have a test of their own.
            let Some(c) = commands::find(entry.id) else {
                continue;
            };
            for name in param_names(c.params) {
                let spoilt = serde_json::json!({ name: [{}] });
                let error = (c.run)(app, &ctx, &spoilt).unwrap_err().to_string();
                assert!(error.contains(&format!("“{name}”")), "{}: {error}", c.id);
                read += 1;
            }
        }
        assert!(read > 20, "{read}");
        let typo = serde_json::json!({ "Show": true });
        let shown = app.settings.show_side_panel;
        let error = app.run(&ctx, "view.sideBar", &typo).unwrap_err();
        assert!(error.to_string().contains("“Show”"), "{error}");
        assert_eq!(app.settings.show_side_panel, shown);
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// What would come out blank is neither copied nor shown without a word.
    #[test]
    fn an_image_that_cannot_be_drawn_is_reported() {
        let (data, mut harness) = copy_rig("copy-undrawable");
        let app = harness.state_mut();
        app.editor.open(Document::new(RgbaImage::new(0, 0)), None);
        let said = |app: &PeektureApp| app.editor.status.clone().unwrap().0;
        assert!(said(app).contains("cannot be drawn"), "{}", said(app));
        app.editor.status = None;
        assert!(!app.copy_all());
        assert!(said(app).contains("Not copied"), "{}", said(app));
        assert!(app.clipboard.image().is_none());
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// The right-click menus of the image, of Recent Captures and of the
    /// Library all copy; the first two paste as well.
    #[test]
    fn the_right_click_menus_copy_and_paste() {
        use egui_kittest::kittest::Queryable as _;
        let (data, mut harness) = copy_rig("copy-menus");
        harness.step();
        let right_click = |harness: &mut egui_kittest::Harness<'_, PeektureApp>, at| {
            harness.hover_at(at);
            harness.step();
            for pressed in [true, false] {
                harness.event(egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                harness.step();
            }
            harness.run_steps(3);
        };
        let objects = |app: &PeektureApp| app.editor.doc().unwrap().objects.len();
        let was = harness.state().editor.doc().unwrap().clone();
        let flat = peekture_render::render(&was, &Default::default()).image;

        // The image, nothing selected.
        let canvas = harness.ctx.content_rect().center();
        right_click(&mut harness, canvas);
        harness.state_mut().editor.clear_selection();
        harness.step();
        harness.get_by_label("Copy All Ctrl+Shift+C").click();
        harness.run_steps(3);
        assert!(harness.state().clipboard.image().as_ref() == Some(&flat));
        right_click(&mut harness, canvas);
        harness.get_by_label("Paste Ctrl+V").click();
        harness.run_steps(3);
        assert_eq!(objects(harness.state()), 2 * was.objects.len() + 1);
        harness.state_mut().editor.undo();
        harness.run_steps(3);

        // Recent Captures.
        let card = harness.get_by_label_contains(" × ").rect().center();
        right_click(&mut harness, card);
        harness.get_by_label("Paste").click();
        harness.run_steps(3);
        assert_eq!(objects(harness.state()), 2 * was.objects.len() + 1);

        // The Library: a capture that is not open, from its file.
        let file = data.join("other.png");
        let other = RgbaImage::from_pixel(9, 7, image::Rgba([1, 2, 3, 255]));
        other.save(&file).unwrap();
        let tabs = harness.state().editor.tabs.len();
        let app = harness.state_mut();
        app.library_action(LibraryAction::Copy(file));
        assert!(app.clipboard.image() == Some(other));
        assert_eq!(app.editor.tabs.len(), tabs, "it was opened");
        assert!(app.dialog.is_none());
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Dropped files and the Library's Open: a panic while opening is
    /// reported and the program goes on.
    #[test]
    fn a_panic_opening_a_file_is_caught() {
        let (data, paths) = inbox_rig("open-panic");
        std::fs::create_dir_all(&data).unwrap();
        let file = data.join("dropped.png");
        RgbaImage::new(4, 4).save(&file).unwrap();
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state_mut();
        // Opening asks how much memory is free first: a bug there panics.
        app.editor.memory = || panic!("memory (test)");
        let status = |app: &PeektureApp| app.editor.status.as_ref().map(|s| s.0.clone());
        app.open_dropped(vec![file.clone()]);
        assert!(
            status(app).is_some_and(|s| s.starts_with("Open failed")),
            "{:?}",
            status(app)
        );
        app.library_action(LibraryAction::Open(vec![file]));
        assert!(
            status(app).is_some_and(|s| s.starts_with("Library failed")),
            "{:?}",
            status(app)
        );
        assert!(app.editor.tabs.is_empty());
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_panicking_app_command_leaves_the_capture_as_it_was() {
        let (data, paths) = inbox_rig("app-command-panic");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        app.editor.open(Document::new(RgbaImage::new(40, 30)), None);
        // An object being drawn when the command runs.
        let before = app.editor.doc().unwrap().clone();
        let id = app.editor.tab_mut().unwrap().doc.add(
            peekture_doc::ObjectKind::Shape {
                rect: peekture_doc::Rect::from_xywh(1.0, 1.0, 5.0, 5.0),
            },
            peekture_doc::Style::default(),
        );
        app.editor.drag = crate::editor::Drag::Create {
            before,
            id,
            start: peekture_doc::Pt::new(1.0, 1.0),
        };
        // Copy asks how much memory is free first: a bug there panics.
        app.editor.memory = || panic!("memory (test)");
        let out = app.run(&ctx, "edit.copyAll", &serde_json::json!({}));
        assert!(out.is_err());
        assert!(matches!(app.editor.drag, crate::editor::Drag::None));
        assert!(app.editor.doc().unwrap().objects.is_empty());
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// The models that came with the program are looked for beside it; those
    /// downloaded are in the data folder.
    #[test]
    fn the_models_beside_the_program_are_used() {
        let (data, paths) = inbox_rig("models");
        let harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        let exe = std::env::current_exe().unwrap();
        let models = &harness.state().editor.ocr.models;
        assert_eq!(models.shipped, Some(exe.with_file_name("models")));
        assert_eq!(models.downloaded, data.join("models"));
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// `image.redact` refuses bad options; the options it is given replace
    /// the button's, all kinds and the panel's words, for that run only. No frame runs after it:
    /// the worker would download the text recognition models.
    #[test]
    fn redact_takes_its_options_from_the_params_and_the_panel() {
        use serde_json::json;
        let (data, paths) = inbox_rig("redact-command");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        app.editor.memory = || None;
        app.editor.open(Document::new(RgbaImage::new(40, 30)), None);
        let nothing = json!({
            "emails": false, "phones": false, "cards": false, "ips": false, "urls": false,
            "addresses": false, "text": " , ;\n",
        });
        for p in [
            json!({ "emails": "yes" }),
            json!({ "urls": 1 }),
            json!({ "text": 5 }),
            json!({ "text": "x".repeat(10_001) }),
            nothing,
        ] {
            assert!(app.run(&ctx, "image.redact", &p).is_err(), "{p}");
            assert!(!app.editor.ocr.is_busy(), "{p}");
        }
        // The longest text taken, and every option the other way round
        // from the panel's.
        let panel = app.editor.ocr.redact.clone();
        let text = format!("{:<10000}", "secret");
        let flipped = peekture_ocr::RedactOptions {
            emails: !panel.emails,
            phones: !panel.phones,
            cards: !panel.cards,
            ips: !panel.ips,
            urls: !panel.urls,
            addresses: !panel.addresses,
            keywords: text.clone(),
        };
        // The Blur tool's style, not the default one.
        let mut blur = app.settings.style_for(Tool::Blur);
        blur.intensity = 37.0;
        app.settings.tool_styles.insert(Tool::Blur, blur.clone());
        let p = json!({
            "emails": flipped.emails, "phones": flipped.phones, "cards": flipped.cards,
            "ips": flipped.ips, "urls": flipped.urls, "addresses": flipped.addresses, "text": text,
        });
        app.run(&ctx, "image.redact", &p).unwrap();
        let (style, queued) = app.editor.ocr.queued_redact().unwrap();
        assert_eq!(queued, &flipped);
        assert_eq!(style, &blur);
        assert_eq!(app.editor.ocr.redact, panel, "the panel keeps its options");
        let err = app.run(&ctx, "image.redact", &json!({})).unwrap_err();
        assert!(err.to_string().contains("already running"), "{err}");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_failed_library_save_says_so() {
        let (data, paths) = inbox_rig("library-save-fail");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let doc = Document::new(RgbaImage::new(40, 30));
        let path = app.library.as_mut().unwrap().add(&doc).unwrap();
        app.editor.open(doc, Some(path.clone()));
        let i = app.editor.active.unwrap();
        // A folder where its file was: the write fails.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        app.editor.tabs[i].mark_unsaved();

        app.save();
        let status = app.editor.status.as_ref().map(|s| s.0.clone());
        assert_ne!(status.as_deref(), Some("Saved to Library"));
        assert!(
            matches!(&app.dialog, Some(Dialog::Message(m)) if m.starts_with("Save failed")),
            "no word of the failure"
        );
        assert!(app.editor.tabs[i].unsaved());
        app.dialog = None;
        assert!(app.run(&ctx, "file.save", &serde_json::json!({})).is_err());

        // Once the file can be written again, Save saves and says so.
        std::fs::remove_dir(&path).unwrap();
        app.save();
        let status = app.editor.status.as_ref().map(|s| s.0.clone());
        assert_eq!(status.as_deref(), Some("Saved to Library"));
        assert!(!app.editor.tabs[i].unsaved());
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// More captures than the start had time to read arrive while it runs.
    #[test]
    fn captures_the_index_lacks_are_listed_after_the_start() {
        let (data, paths) = inbox_rig("index-lost");
        let mut lib = Library::open(paths.library_dir()).unwrap();
        for _ in 0..4 {
            lib.add(&Document::default()).unwrap();
        }
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        std::fs::remove_file(paths.library_dir().join("index.json")).unwrap();
        let lib = Library::open_within(paths.library_dir(), std::time::Duration::ZERO).unwrap();
        assert_eq!(lib.entries().len(), 1);
        harness.state_mut().library = Some(lib);
        harness.run();
        let listed = harness.state().library.as_ref().unwrap().entries().len();
        assert_eq!(listed, 4);
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// The Library's index held by another program: the captures are saved
    /// and nothing says otherwise; the index is written on exit.
    #[test]
    fn a_capture_is_saved_though_the_library_index_is_held() {
        let (data, paths) = inbox_rig("index-held");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state_mut();
        let index = paths.library_dir().join("index.json");
        std::fs::create_dir(&index).unwrap();
        let told = app.new_from_image(RgbaImage::new(40, 30), Some("Notepad".into()));
        assert_eq!(told, None);
        app.editor.edit("Round", |d| d.corner_radius = 5.0);
        app.save();
        let status = app.editor.status.as_ref().map(|s| s.0.clone());
        assert_eq!(status.as_deref(), Some("Saved to Library"));
        assert!(!app.editor.tab().unwrap().unsaved());
        std::fs::remove_dir(&index).unwrap();
        eframe::App::on_exit(app);
        assert!(index.is_file());
        let kept = Library::open(paths.library_dir()).unwrap();
        assert_eq!(kept.entries().len(), 1, "one capture, once");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_library_capture_whose_autosave_failed_is_not_closed_unasked() {
        let (data, paths) = inbox_rig("autosave-fail");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let doc = Document::new(RgbaImage::new(40, 30));
        let path = app.library.as_mut().unwrap().add(&doc).unwrap();
        app.editor.open(doc, Some(path.clone()));
        let i = app.editor.active.unwrap();
        let tabs = app.editor.tabs.len();

        // Saved by its autosave: closes without a question.
        app.editor.tabs[i].mark_unsaved();
        app.autosave(i);
        assert!(!app.has_unsaved_file(i));

        // A folder where its file was: the autosave fails, the changes stay
        // unsaved, and Close asks.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        app.editor.tabs[i].mark_unsaved();
        app.close_tab(i);
        assert_eq!(app.editor.tabs.len(), tabs, "closed unasked");
        assert!(matches!(app.dialog.take(), Some(Dialog::ConfirmClose(_))));
        assert!(app.has_unsaved_file(i));
        // The close command refuses too, unless told to discard.
        assert!(app.run(&ctx, "file.close", &serde_json::json!({})).is_err());
        assert_eq!(app.editor.tabs.len(), tabs);
        app.run(&ctx, "file.close", &serde_json::json!({ "discard": true }))
            .unwrap();
        assert_eq!(app.editor.tabs.len(), tabs - 1, "discard closes it");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// A capture in no file (Library autosave off) counts as unsaved,
    /// untouched or after an undo: it closed without a question, for good.
    /// Nothing is asked where nothing is lost: a capture in the Library, an
    /// opened file, a blank new image.
    #[test]
    fn a_capture_in_no_file_is_not_closed_unasked() {
        let (data, paths) = inbox_rig("no-file");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state_mut();
        app.editor.memory = || None;
        let image = || RgbaImage::new(40, 30);
        let closes = |app: &mut PeektureApp| {
            let (i, tabs) = (app.editor.active.unwrap(), app.editor.tabs.len());
            app.close_tab(i);
            let closed = app.editor.tabs.len() < tabs;
            assert_ne!(closed, app.dialog.take().is_some(), "asked or closed");
            closed
        };
        let round = |app: &mut PeektureApp| {
            app.editor.edit("Round", |d| d.corner_radius = 5.0);
        };

        app.new_from_image(image(), Some("Notepad".into()));
        assert!(closes(app), "in the Library");
        let png = data.join("opened.png");
        image().save(&png).unwrap();
        app.open_file(&png).unwrap();
        assert!(closes(app), "an opened file");

        app.settings.auto_save_to_library = false;
        app.new_blank(20, 20, egui::Color32::WHITE).unwrap();
        assert!(closes(app), "a blank image");
        app.new_blank(20, 20, egui::Color32::WHITE).unwrap();
        round(app);
        assert!(!closes(app), "something on the blank image");
        app.editor.undo();
        assert!(closes(app), "blank again");

        app.new_from_image(image(), Some("Notepad".into()));
        assert!(!closes(app), "closed unasked");
        round(app);
        app.editor.undo();
        assert!(!closes(app), "closed unasked after an undo");
        assert_eq!(app.unsaved_files().len(), 1, "Exit asks too");
        // Given a file, it is saved like any other.
        let i = app.editor.active.unwrap();
        app.save_to(i, &data.join("kept.peekture")).unwrap();
        assert!(closes(app), "saved");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// The Library cannot be written: the capture opens, counts as unsaved,
    /// and the status bar says it is not in the Library. Nothing said so.
    #[test]
    fn a_capture_the_library_did_not_take_is_told() {
        let (data, paths) = inbox_rig("library-add-fail");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        // A file where the Library's folder was: every write fails.
        std::fs::remove_dir_all(paths.library_dir()).unwrap();
        std::fs::write(paths.library_dir(), b"").unwrap();
        let told = |app: &mut PeektureApp, how: &str| {
            let status = app.editor.status.take().map(|s| s.0).unwrap_or_default();
            assert!(
                status.contains("not saved to the Library"),
                "{how}: {status}"
            );
            assert!(app.editor.tab().unwrap().unsaved(), "{how}");
        };
        for live in [true, false] {
            app.inbox
                .put(&RgbaImage::new(8, 6), &inbox::Meta::default())
                .unwrap();
            app.take_from_inbox(&ctx, live);
            told(app, if live { "just captured" } else { "left over" });
            let shown = matches!(app.dialog.take(), Some(Dialog::Message(_)));
            assert_eq!(shown, live, "over the other windows");
        }
        assert_eq!(app.editor.tabs.len(), 2);
        app.duplicate_document();
        assert_eq!(app.editor.tabs.len(), 3);
        told(app, "duplicated");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_capture_in_no_file_has_a_recovery_copy_at_once() {
        let (data, paths) = inbox_rig("no-file-recovery");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        app.settings.auto_save_to_library = false;
        app.inbox
            .put(&RgbaImage::new(8, 6), &inbox::Meta::default())
            .unwrap();
        app.take_from_inbox(&ctx, true);
        let name = format!("{}.peekture", app.editor.tab().unwrap().id);
        let copied = || {
            // The folder is not there before the first copy.
            std::fs::read_dir(data.join("recovery"))
                .is_ok_and(|dir| dir.flatten().any(|e| e.path().join(&name).exists()))
        };
        assert!(copied());
        let images = || {
            let files = std::fs::read_dir(paths.inbox_dir()).unwrap();
            files.flatten().count()
        };
        assert_eq!(images(), 0);

        // No recovery copy either (a file where its folder was): the inbox
        // keeps the image, and it is not opened again.
        std::fs::remove_dir_all(data.join("recovery")).unwrap();
        std::fs::write(data.join("recovery"), b"").unwrap();
        app.inbox
            .put(&RgbaImage::new(8, 6), &inbox::Meta::default())
            .unwrap();
        app.take_from_inbox(&ctx, true);
        assert_eq!(app.editor.tabs.len(), 2);
        assert_eq!(images(), 1);
        assert!(app.inbox.pending().is_empty());
        let told = matches!(&app.dialog, Some(Dialog::Message(m)) if m.contains("is kept in"));
        assert!(told);
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// A copy whose reading panicked emptied the list, and the next start met
    /// it first again. It is marked before it is read, for one that ends the
    /// program.
    #[test]
    fn a_copy_that_panics_does_not_block_the_others() {
        use egui_kittest::kittest::Queryable;
        let (data, paths) = inbox_rig("recover-panics");
        let old = data.join("recovery").join("1-1");
        std::fs::create_dir_all(&old).unwrap();
        for id in 1..=9 {
            let doc = Document::new(RgbaImage::new(8, 6));
            peekture_io::save(&doc, &old.join(format!("{id}.peekture"))).unwrap();
            let json = format!(r#"{{"title":"Shot {id}","path":null,"saved":"2026-10-0{id}"}}"#);
            std::fs::write(old.join(format!("{id}.json")), json).unwrap();
        }
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        assert!(harness.query_by_label_contains("did not close").is_some());
        let app = harness.state_mut();
        app.dialog = None;
        app.load_copy = |p| {
            assert!(p.with_extension("failed").exists());
            let n = p.file_stem().and_then(|s| s.to_str()?.parse::<u32>().ok());
            assert!(n > Some(7), "a damaged copy");
            peekture_io::load(p)
        };
        assert_eq!(app.recover(false).unwrap(), (2, 7));
        assert_eq!(app.editor.tabs.len(), 2);
        let message = match app.dialog.take() {
            Some(Dialog::Message(m)) => m,
            _ => String::new(),
        };
        assert!(message.contains("“Shot 5”, and 2 more."), "{message}");
        let rec = app.recovery.as_ref().unwrap();
        assert!(app.editor.tabs.iter().all(|t| rec.has_copy(t)));
        let left = |id: u32| old.join(format!("{id}.peekture")).exists();
        assert!((1..=7).all(left) && !left(8) && !left(9));
        assert!(old.join("7.failed").exists());

        // Shown again, the dialog says what these are.
        app.dialog = Some(Dialog::Recover);
        harness.run();
        assert!(harness.query_by_label_contains("did not close").is_none());
        let why = harness.query_by_label_contains("could not be reopened last time");
        assert!(why.is_some());

        // Those not tried yet come first.
        let app = harness.state_mut();
        app.dialog = None;
        app.recovered[6].failed = false;
        static TRIED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        app.load_copy = |p| {
            let before = TRIED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            assert!(before == 0 && p.ends_with("7.peekture"));
            peekture_io::load(p)
        };
        assert_eq!(app.recover(false).unwrap(), (1, 6));
        assert_eq!(app.recover(true).unwrap(), (0, 0));
        let rec = app.recovery.as_ref().unwrap();
        assert!(app.editor.tabs.iter().all(|t| rec.has_copy(t)));
        assert!(!old.exists());
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// An Editor on `paths` that has the lock, as the real one does.
    fn started(paths: &Paths) -> egui_kittest::Harness<'static, PeektureApp> {
        let paths = paths.clone();
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(move |cc| PeektureApp::build(cc, None, Vec::new(), paths, true));
        harness.state_mut().disable_native_ui();
        harness.state_mut().editor.memory = || None;
        harness.run();
        harness
    }

    /// End it without its exit, with a copy of every unsaved capture on disk.
    fn crash(mut harness: egui_kittest::Harness<'static, PeektureApp>) {
        let app = harness.state_mut();
        let mut rec = app.recovery.take().unwrap();
        rec.tick(&app.editor.tabs, app.editor.half_done(), true);
        let mut tabs = app.editor.tabs.iter();
        assert!(tabs.all(|t| !t.unsaved() || rec.has_copy(t)));
        std::mem::forget(rec);
    }

    fn offered(app: &PeektureApp) -> bool {
        matches!(app.dialog, Some(Dialog::Recover))
    }

    /// A Library capture among the recent ones, open since the start, was open
    /// twice on one file after Recover: each saved over the other.
    #[test]
    fn a_recovered_capture_takes_the_tab_of_its_file() {
        let (data, paths) = inbox_rig("recover-tab");
        let mut harness = started(&paths);
        let app = harness.state_mut();
        app.new_from_image(RgbaImage::new(40, 30), None);
        app.new_from_image(RgbaImage::new(50, 30), None);
        let file = app.editor.tabs[0].path.clone().unwrap();
        app.editor.activate(0);
        app.editor.edit("Round", |d| d.corner_radius = 5.0);
        crash(harness);

        // Recovered, and a crash again: offered again, on the same file.
        for _ in 0..2 {
            let mut harness = started(&paths);
            let app = harness.state_mut();
            assert!(offered(app));
            app.dialog = None;
            assert_eq!(app.editor.tabs.len(), 2);
            assert_eq!(app.recover(false).unwrap(), (1, 0));
            assert!(app.dialog.is_none(), "nothing to say");
            assert_eq!(app.editor.tabs.len(), 2, "one tab a file");
            let t = app.editor.tab().unwrap();
            assert_eq!((&t.path, t.doc.corner_radius), (&Some(file.clone()), 5.0));
            assert!(t.unsaved());
            crash(harness);
        }

        let mut harness = started(&paths);
        let app = harness.state_mut();
        app.recover(false).unwrap();
        app.save_to_library(app.editor.active.unwrap()).unwrap();
        assert_eq!(peekture_io::load(&file).unwrap().corner_radius, 5.0);
        // A clean exit: nothing next time.
        app.recovery.take().unwrap().finish();
        drop(harness);
        let harness = started(&paths);
        assert!(!offered(harness.state()) && harness.state().recovered.is_empty());
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// "Later", then more work on the same capture, then Recover: the next
    /// autosave put the old copy in place of that work. Saved, not saved or
    /// still being typed, the newer work keeps the file.
    #[test]
    fn a_file_saved_after_the_copy_is_not_overwritten() {
        use peekture_doc::{ObjectKind, Rect, Style};
        let (data, paths) = inbox_rig("recover-newer");
        for later in ["saved", "edited", "typing"] {
            let mut harness = started(&paths);
            let app = harness.state_mut();
            app.editor.tabs.clear();
            app.editor.active = None;
            app.new_from_image(RgbaImage::new(40, 30), None);
            let file = app.editor.tab().unwrap().path.clone().unwrap();
            let mut id = 0;
            app.editor.edit("Text", |d| {
                let rect = Rect::from_xywh(5.0, 5.0, 20.0, 10.0);
                let text = "old".into();
                id = d.add(ObjectKind::Text { rect, text }, Style::default());
            });
            app.save_to_library(app.editor.active.unwrap()).unwrap();
            app.editor.edit("Round", |d| d.corner_radius = 5.0);
            crash(harness);

            let mut harness = started(&paths);
            let app = harness.state_mut();
            assert!(offered(app));
            // Later.
            app.dialog = None;
            let mut tabs = app.editor.tabs.iter();
            let i = tabs.position(|t| t.path.as_ref() == Some(&file)).unwrap();
            app.editor.activate(i);
            if later == "typing" {
                // As the canvas does for a key typed.
                app.editor.begin_text_edit(id);
                app.editor.text_edit.as_mut().unwrap().buffer = "new".into();
                let o = app.editor.tab_mut().unwrap().doc.get_mut(id).unwrap();
                *o.text_mut().unwrap() = "new".into();
                app.editor.touch();
            } else {
                app.editor.edit("Text", |d| {
                    *d.get_mut(id).unwrap().text_mut().unwrap() = "new".into();
                });
            }
            if later == "saved" {
                app.save_to_library(i).unwrap();
            }
            let tabs = app.editor.tabs.len();
            assert_eq!(app.recover(false).unwrap(), (1, 0));
            assert_eq!(app.editor.tabs.len(), tabs + 1);
            let t = app.editor.tab().unwrap();
            assert_eq!((&t.path, t.doc.corner_radius), (&None, 5.0));
            assert!(t.unsaved() && t.title().ends_with(" (recovered)"));
            let said = match app.dialog.take() {
                Some(Dialog::Message(m)) => m,
                _ => String::new(),
            };
            assert!(said.contains(&t.title()), "{said}");
            for i in 0..app.editor.tabs.len() {
                app.autosave(i);
            }
            let kept = peekture_io::load(&file).unwrap();
            assert_eq!(kept.get(id).unwrap().text(), Some("new"), "{later}");
            assert_eq!(kept.corner_radius, 0.0, "{later}");
            app.recovery.take().unwrap().finish();
            drop(harness);
        }
        std::fs::remove_dir_all(&data).ok();
    }

    /// Two sessions crashed with changes to one capture: the one in the list
    /// first got the file, the newer changes a new capture. The newest goes on
    /// with it, also when the minutes shown say otherwise (a clock set back).
    #[test]
    fn the_newest_of_two_copies_takes_the_file() {
        let (data, paths) = inbox_rig("recover-two");
        for swapped in [false, true] {
            let mut harness = started(&paths);
            let app = harness.state_mut();
            app.editor.tabs.clear();
            app.editor.active = None;
            app.new_from_image(RgbaImage::new(40, 30), None);
            let file = app.editor.tab().unwrap().path.clone().unwrap();
            crash(harness);
            for radius in [5.0, 6.0] {
                let mut harness = started(&paths);
                let app = harness.state_mut();
                app.dialog = None;
                let mut tabs = app.editor.tabs.iter();
                let i = tabs.position(|t| t.path.as_ref() == Some(&file)).unwrap();
                app.editor.activate(i);
                app.editor.edit("Round", |d| d.corner_radius = radius);
                crash(harness);
            }
            let mut harness = started(&paths);
            let app = harness.state_mut();
            assert!(offered(app) && app.recovered.len() == 2);
            app.dialog = None;
            if swapped {
                app.recovered.reverse();
                app.recovered[0].saved = "2026-01-01 00:00".into();
                app.recovered[1].saved = "2026-12-31 00:00".into();
            }
            assert_eq!(app.recover(false).unwrap(), (2, 0));
            let radius = |on_file: bool| -> Vec<f32> {
                let tabs = app.editor.tabs.iter().filter(|t| t.unsaved());
                tabs.filter(|t| (t.path.as_ref() == Some(&file)) == on_file)
                    .map(|t| t.doc.corner_radius)
                    .collect()
            };
            assert_eq!((radius(true), radius(false)), (vec![6.0], vec![5.0]));
            let said = match app.dialog.take() {
                Some(Dialog::Message(m)) => m,
                _ => String::new(),
            };
            assert!(said.starts_with("Older copies, opened"), "{said}");
            assert!(said.contains(" (recovered)”. There is a newer"), "{said}");
            app.recovery.take().unwrap().finish();
            drop(harness);
        }
        std::fs::remove_dir_all(&data).ok();
    }

    /// The tab open since the start is not closed for the copy when its file
    /// was deleted meanwhile: nothing else had what was in it.
    #[test]
    fn a_tab_whose_file_is_gone_is_not_closed_by_recover() {
        let (data, paths) = inbox_rig("recover-gone");
        let mut harness = started(&paths);
        let app = harness.state_mut();
        app.new_from_image(RgbaImage::new(40, 30), None);
        let file = app.editor.tab().unwrap().path.clone().unwrap();
        app.editor.edit("Round", |d| d.corner_radius = 5.0);
        crash(harness);
        let mut harness = started(&paths);
        let app = harness.state_mut();
        assert!(offered(app) && app.editor.tabs.len() == 1);
        app.dialog = None;
        std::fs::remove_file(&file).unwrap();
        assert_eq!(app.recover(false).unwrap(), (1, 0));
        assert_eq!(app.editor.tabs.len(), 2);
        assert_eq!(app.editor.tabs[0].path.as_ref(), Some(&file));
        assert_eq!(app.editor.tabs[1].path, None);
        assert!(matches!(app.dialog, Some(Dialog::Message(_))));
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// The stamp of a capture is of the file it was read from or saved to, not
    /// of what someone else wrote there since: then the copy opens apart.
    #[test]
    fn a_file_written_by_another_program_is_not_overwritten() {
        let (data, paths) = inbox_rig("recover-other");
        std::fs::create_dir_all(&data).unwrap();
        let shot = data.join("shot.png");
        let other = |file: &Path| {
            let f = std::fs::File::options().write(true).open(file).unwrap();
            let time = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
            f.set_modified(time).unwrap();
        };
        for how in ["new", "opened", "saved", "saved as", "copied"] {
            for written in [false, true] {
                RgbaImage::new(40, 30).save(&shot).unwrap();
                let mut harness = started(&paths);
                let app = harness.state_mut();
                match how {
                    "opened" => app.open_file(&shot).unwrap(),
                    _ => drop(app.new_from_image(RgbaImage::new(40, 30), None)),
                }
                let i = app.editor.active.unwrap();
                match how {
                    "saved" => {
                        app.editor.edit("Round", |d| d.corner_radius = 4.0);
                        app.save_to_library(i).unwrap();
                    }
                    "saved as" => app.save_to(i, &data.join("as.peekture")).unwrap(),
                    "copied" => app.duplicate_document(),
                    _ => {}
                }
                let file = app.editor.tab().unwrap().path.clone().unwrap();
                app.editor.edit("Round", |d| d.corner_radius = 5.0);
                if written {
                    other(&file);
                }
                crash(harness);
                let mut harness = started(&paths);
                let app = harness.state_mut();
                app.dialog = None;
                assert_eq!(app.recover(false).unwrap(), (1, 0));
                let path = app.editor.tab().unwrap().path.clone();
                assert_eq!(path, (!written).then_some(file), "{how} {written}");
                app.recovery.take().unwrap().finish();
                drop(harness);
            }
        }
        std::fs::remove_dir_all(&data).ok();
    }

    /// Closing the window leaves nothing to recover, after "Don't Save" too;
    /// ended by the system, or dropped by a panic, the app leaves its copies.
    #[test]
    fn closing_the_window_leaves_nothing_to_recover() {
        let (data, paths) = inbox_rig("recover-closing");
        for end in ["saved", "Don't Save", "on_exit", "dropped"] {
            let mut harness = started(&paths);
            let ctx = harness.ctx.clone();
            let app = harness.state_mut();
            app.dialog = None;
            app.settings.auto_save_to_library = false;
            app.new_from_image(RgbaImage::new(40, 30), None);
            assert!(app.newest_is_on_disk(), "{end}");
            let session = std::fs::read_dir(data.join("recovery")).unwrap();
            assert_eq!(session.count(), 1, "{end}");
            match end {
                "saved" => app.save_to(0, &data.join("as.peekture")).unwrap(),
                "Don't Save" => app.exit_now(&ctx),
                _ => {}
            }
            if matches!(end, "saved" | "Don't Save") {
                let root = egui::ViewportId::ROOT;
                let info = egui::ViewportInfo {
                    events: vec![egui::ViewportEvent::Close],
                    ..Default::default()
                };
                let input = egui::RawInput {
                    viewports: std::iter::once((root, info)).collect(),
                    ..Default::default()
                };
                let mut frame = eframe::Frame::_new_kittest();
                let _ = ctx.run_logic(&input, |ctx| eframe::App::logic(app, ctx, &mut frame));
                assert!(app.recovery.is_none(), "{end}");
            }
            if end != "dropped" {
                eframe::App::on_exit(app);
            }
            drop(harness);
            let mut harness = started(&paths);
            let app = harness.state_mut();
            let left = usize::from(matches!(end, "on_exit" | "dropped"));
            assert_eq!(app.recovered.len(), left, "{end}");
            app.dialog = None;
            app.recover(true).unwrap();
            app.recovery.take().unwrap().finish();
            drop(harness);
        }
        std::fs::remove_dir_all(&data).ok();
    }

    /// A new capture in no file: offered after "Later" and another crash too,
    /// under its own name.
    #[test]
    fn a_new_capture_survives_two_crashes() {
        let (data, paths) = inbox_rig("recover-twice");
        let mut harness = started(&paths);
        let app = harness.state_mut();
        app.settings.auto_save_to_library = false;
        app.new_from_image(RgbaImage::new(40, 30), Some("Notepad".into()));
        crash(harness);
        for recover in [false, true, true] {
            let mut harness = started(&paths);
            let app = harness.state_mut();
            assert!(offered(app));
            app.dialog = None;
            if recover {
                assert_eq!(app.recover(false).unwrap(), (1, 0));
                assert!(app.dialog.is_none() && app.editor.tabs.len() == 1);
                assert_eq!(app.editor.tab().unwrap().title(), "Notepad");
            }
            crash(harness);
        }
        std::fs::remove_dir_all(&data).ok();
    }

    /// "Don't Save" on exit is about the captures open then, and saving them all
    /// asks again about one that came since. Save All stops at the first that
    /// is not saved.
    #[test]
    fn a_capture_taken_while_exiting_is_not_lost() {
        use egui_kittest::kittest::Queryable;
        let (data, paths) = inbox_rig("exit-late");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let (one, two) = (data.join("one.peekture"), data.join("two.peekture"));
        // (button, unsaved captures, how many stay unsaved, exit is certain)
        for (button, unsaved, left, certain) in [
            ("Save All", [None, Some(&one)], 2, false),
            ("Save All", [Some(&one), Some(&two)], 0, false),
            ("Ask for Each", [Some(&one), Some(&two)], 0, false),
            ("Don't Save", [None, Some(&one)], 2, true),
        ] {
            let app = harness.state_mut();
            app.editor.tabs.clear();
            app.editor.active = None;
            for path in unsaved {
                app.editor
                    .open(Document::new(RgbaImage::new(8, 6)), path.cloned());
                app.editor.tab_mut().unwrap().mark_unsaved();
            }
            app.dialog = Some(Dialog::ConfirmExit);
            harness.run_steps(4);
            harness.get_by_label(button).click();
            harness.run_steps(4);
            if button == "Ask for Each" {
                for _ in 0..2 {
                    assert_eq!(harness.state().unsaved_files().len(), 2);
                    harness.get_by_label("Save").click();
                    harness.run_steps(4);
                }
            }
            let app = harness.state();
            assert_eq!(app.unsaved_files().len(), left, "{button}");
            assert_eq!(app.exit_confirmed, certain, "{button}");
        }
        let app = harness.state_mut();
        let tabs = app.editor.tabs.len();
        app.inbox
            .put(&RgbaImage::new(8, 6), &inbox::Meta::default())
            .unwrap();
        app.take_from_inbox(&ctx, true);
        assert_eq!(app.editor.tabs.len(), tabs);
        assert_eq!(app.inbox.pending().len(), 1, "waits for the next start");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Close All with several unsaved captures: one question, and nothing
    /// closes before the answer. Saving stops at the first capture that is
    /// not saved.
    #[test]
    fn closing_several_unsaved_captures_asks_once() {
        use egui_kittest::kittest::Queryable;
        let (data, paths) = inbox_rig("close-several");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let doc = || Document::new(RgbaImage::new(8, 6));
        // One saved capture, then unsaved ones: with a file, or in none.
        let (one, two) = (data.join("one.peekture"), data.join("two.peekture"));
        let open = |app: &mut PeektureApp, unsaved: [Option<&PathBuf>; 2]| {
            app.editor.tabs.clear();
            app.editor.active = None;
            app.editor.open(doc(), Some(data.join("saved.peekture")));
            for path in unsaved {
                app.editor.open(doc(), path.cloned());
                app.editor.tab_mut().unwrap().mark_unsaved();
            }
            app.tray_action_unguarded(&ctx, TrayAction::CloseAll);
        };
        for (button, unsaved, left) in [
            ("Cancel", [None, Some(&one)], 3),
            ("Don't Save", [None, Some(&one)], 0),
            ("Save All", [Some(&one), Some(&two)], 0),
            // Save As is needed for the first, and there are no file dialogs
            // here: as if it was cancelled.
            ("Save All", [None, Some(&one)], 3),
        ] {
            open(harness.state_mut(), unsaved);
            let app = harness.state();
            assert!(matches!(app.dialog, Some(Dialog::ConfirmClose(_))));
            assert_eq!(app.editor.tabs.len(), 3, "nothing closed yet");
            // Not `run`: thumbnails made meanwhile ask for more frames.
            harness.run_steps(4);
            harness.get_by_label(button).click();
            harness.run_steps(4);
            let app = harness.state();
            assert!(app.dialog.is_none());
            assert_eq!(app.editor.tabs.len(), left, "{button}");
        }
        assert!(one.exists() && two.exists());
        // One unsaved: the same question, and the saved one waits for it too.
        open(harness.state_mut(), [None, None]);
        let app = harness.state_mut();
        app.dialog = None;
        app.editor.tabs.truncate(2);
        app.tray_action_unguarded(&ctx, TrayAction::CloseAll);
        assert!(matches!(app.dialog, Some(Dialog::ConfirmClose(_))));
        assert_eq!(app.editor.tabs.len(), 2);
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// "Ask for Each": each capture is shown with its question, and nothing
    /// closes or is saved before the last answer: "No" to the first and then
    /// Cancel had closed the first. An answer is about the capture asked
    /// about, also when another one opens or closes meanwhile.
    #[test]
    fn ask_for_each_acts_after_the_last_answer() {
        use egui_kittest::kittest::Queryable;
        let (data, paths) = inbox_rig("ask-each");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let file = |w: u32| data.join(format!("{w}.peekture"));
        let doc = |w: u32| Document::new(RgbaImage::new(w, 6));
        // 10 saved, 20, 30 and 40 not, 10 shown; then the answers.
        let ask = |harness: &mut egui_kittest::Harness<'_, PeektureApp>| {
            let app = harness.state_mut();
            app.editor.tabs.clear();
            app.editor.active = None;
            for w in [10, 20, 30, 40] {
                std::fs::remove_file(file(w)).ok();
                app.editor.open(doc(w), Some(file(w)));
                if w > 10 {
                    app.editor.tab_mut().unwrap().mark_unsaved();
                }
            }
            app.editor.activate(0);
            app.tray_action_unguarded(&ctx, TrayAction::CloseAll);
            harness.run_steps(4);
            harness.get_by_label("Ask for Each").click();
            harness.run_steps(4);
        };
        let click = |harness: &mut egui_kittest::Harness<'_, PeektureApp>, button: &str| {
            harness.get_by_label(button).click();
            harness.run_steps(4);
        };
        let shown = |app: &PeektureApp| app.editor.doc().map(|d| d.width());
        let open = |app: &PeektureApp| -> Vec<u32> {
            app.editor.tabs.iter().map(|t| t.doc.width()).collect()
        };

        ask(&mut harness);
        assert_eq!(shown(harness.state()), Some(20));
        click(&mut harness, "Don't Save");
        assert_eq!(shown(harness.state()), Some(30), "each behind its question");
        click(&mut harness, "Save");
        assert_eq!(shown(harness.state()), Some(40));
        click(&mut harness, "Cancel");
        let app = harness.state();
        assert!(app.dialog.is_none());
        assert_eq!(open(app), [10, 20, 30, 40], "Cancel leaves every one open");
        assert_eq!(shown(app), Some(10), "and shows what was shown");
        assert_eq!(app.unsaved_files().len(), 3);

        ask(&mut harness);
        for button in ["Don't Save", "Save", "Don't Save"] {
            assert_eq!(open(harness.state()), [10, 20, 30, 40]);
            click(&mut harness, button);
        }
        assert!(harness.state().dialog.is_none());
        assert_eq!(open(harness.state()), [0; 0]);
        let saved = [20, 30, 40].map(|w| file(w).exists());
        assert_eq!(saved, [false, true, false]);

        // 20 is asked about when 50 comes in and is shown, then 30 closes.
        ask(&mut harness);
        let app = harness.state_mut();
        app.editor.open(doc(50), None);
        harness.run_steps(4);
        assert_eq!(
            shown(harness.state()),
            Some(20),
            "still the one asked about"
        );
        click(&mut harness, "Don't Save");
        let app = harness.state_mut();
        assert_eq!(shown(app), Some(30));
        app.editor.close(2);
        harness.run_steps(4);
        assert_eq!(shown(harness.state()), Some(40));
        click(&mut harness, "Save");
        let app = harness.state();
        assert_eq!(open(app), [50], "it was not asked about");
        assert!(!file(20).exists() && file(40).exists());

        // The first cannot be saved (a folder in its place): the others stay.
        ask(&mut harness);
        std::fs::create_dir(file(20)).unwrap();
        for button in ["Save", "Don't Save", "Don't Save"] {
            click(&mut harness, button);
        }
        assert_eq!(open(harness.state()), [10, 20, 30, 40]);
        assert!(matches!(harness.state().dialog, Some(Dialog::Message(_))));
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Closing one unsaved capture asks in Peekture's own dialog, with the
    /// keyboard too: Enter saves, Escape cancels, Tab goes on to Don't Save.
    /// The capture asked about goes, also when another one is shown.
    #[test]
    fn save_changes_answers_to_the_keyboard() {
        let (data, paths) = inbox_rig("save-changes-keys");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let file = data.join("one.peekture");
        for (keys, closed, saved) in [
            (&[Key::Escape][..], false, false),
            (&[Key::Enter], true, true),
            (&[Key::Tab, Key::Enter], true, false),
            (&[Key::Tab, Key::Tab, Key::Enter], false, false),
        ] {
            std::fs::remove_file(&file).ok();
            let app = harness.state_mut();
            app.editor.tabs.clear();
            app.editor.active = None;
            for (w, path) in [(10, &file), (20, &data.join("two.peekture"))] {
                app.editor
                    .open(Document::new(RgbaImage::new(w, 6)), Some(path.clone()));
            }
            app.editor.tabs[0].mark_unsaved();
            app.tray_action_unguarded(&ctx, TrayAction::Close(0));
            harness.run_steps(4);
            for key in keys {
                harness.key_press(*key);
                harness.run_steps(2);
            }
            let app = harness.state();
            assert!(app.dialog.is_none(), "{keys:?}");
            assert_eq!(
                app.editor.tabs.len(),
                if closed { 1 } else { 2 },
                "{keys:?}"
            );
            assert_eq!(file.exists(), saved, "{keys:?}");
            assert_eq!(app.editor.doc().map(|d| d.width()), Some(20), "{keys:?}");
        }
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Enter held down answers one question of "Ask for Each", not all.
    #[test]
    fn save_changes_takes_a_held_enter_once() {
        let (data, paths) = inbox_rig("save-changes-held");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state_mut();
        for w in [10, 20, 30] {
            let file = data.join(format!("{w}.peekture"));
            app.editor
                .open(Document::new(RgbaImage::new(w, 6)), Some(file));
            app.editor.tab_mut().unwrap().mark_unsaved();
        }
        app.ask_each(None);
        harness.run_steps(4);
        let key = |pressed| egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        for (pressed, answered) in [(true, 1), (true, 1), (true, 1), (false, 1), (true, 2)] {
            harness.event(key(pressed));
            harness.run_steps(3);
            let Some(Dialog::AskEach(ask)) = &harness.state().dialog else {
                panic!("no question left");
            };
            assert_eq!(ask.answers.len(), answered);
        }
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Closed from the taskbar while minimised, when only `logic` runs: the
    /// question is asked, and the window comes up to show it. It closed.
    #[test]
    fn closing_a_minimised_window_asks_and_shows_it() {
        let (data, paths) = inbox_rig("close-minimised");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let root = egui::ViewportId::ROOT;
        let info = egui::ViewportInfo {
            minimized: Some(true),
            events: vec![egui::ViewportEvent::Close],
            ..Default::default()
        };
        let input = egui::RawInput {
            viewports: std::iter::once((root, info)).collect(),
            ..Default::default()
        };
        let app = harness.state_mut();
        let close = |app: &mut PeektureApp| {
            let mut frame = eframe::Frame::_new_kittest();
            let out = ctx.run_logic(&input, |ctx| eframe::App::logic(app, ctx, &mut frame));
            out.viewport_commands
                .get(&root)
                .cloned()
                .unwrap_or_default()
        };
        app.editor.open(
            Document::new(RgbaImage::new(8, 6)),
            Some(data.join("a.peekture")),
        );
        app.editor.tab_mut().unwrap().mark_unsaved();
        let commands = close(app);
        for c in [
            ViewportCommand::CancelClose,
            ViewportCommand::Minimized(false),
            ViewportCommand::Focus,
        ] {
            assert!(commands.contains(&c), "{c:?}: {commands:?}");
        }
        assert!(matches!(app.dialog, Some(Dialog::ConfirmExit)));

        // Nothing unsaved: it closes as it is.
        app.dialog = None;
        app.editor.tab_mut().unwrap().mark_saved();
        let commands = close(app);
        assert!(!commands.contains(&ViewportCommand::CancelClose));
        assert!(!commands.contains(&ViewportCommand::Minimized(false)));
        assert!(app.dialog.is_none() && app.recovery.is_none());
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Ctrl+W while typing, then Cancel: the text box is still open and the
    /// next key goes into it.
    #[test]
    fn cancel_goes_on_typing() {
        use peekture_doc::{ObjectKind, Rect, Style};
        let (data, paths) = inbox_rig("cancel-typing");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state_mut();
        let mut doc = Document::new(RgbaImage::new(200, 100));
        let rect = Rect::from_xywh(10.0, 10.0, 120.0, 60.0);
        let text = String::new();
        let id = doc.add(ObjectKind::Text { rect, text }, Style::default());
        app.editor.open(doc, None);
        app.editor.begin_text_edit(id);
        harness.run_steps(4);
        let typed = |harness: &mut egui_kittest::Harness<'_, PeektureApp>, s: &str| {
            harness.event(egui::Event::Text(s.into()));
            harness.run_steps(4);
            let app = harness.state();
            app.editor.text_edit.as_ref().map(|te| te.buffer.clone())
        };
        assert_eq!(typed(&mut harness, "a").as_deref(), Some("a"));
        harness.key_press_modifiers(egui::Modifiers::COMMAND, Key::W);
        harness.run_steps(4);
        assert!(matches!(
            harness.state().dialog,
            Some(Dialog::ConfirmClose(_))
        ));
        assert_eq!(typed(&mut harness, "x").as_deref(), Some("a"), "under it");
        harness.key_press(Key::Escape);
        harness.run_steps(4);
        assert!(harness.state().dialog.is_none());
        let text = typed(&mut harness, "b").unwrap();
        assert!(text == "ab" || text == "ba", "{text}");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Text being typed is saved with the capture, by Save and by Close,
    /// and undoing it after a save is a change the file does not hold.
    #[test]
    fn typing_counts_when_a_capture_is_saved_or_closed() {
        use peekture_doc::{ObjectKind, Rect, Style};
        let (data, paths) = inbox_rig("save-typing");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let mut doc = Document::new(RgbaImage::new(200, 100));
        let id = doc.add(
            ObjectKind::Text {
                rect: Rect::from_xywh(10.0, 10.0, 120.0, 40.0),
                text: "Price 10".into(),
            },
            Style::default(),
        );
        let library = app.library.as_mut().unwrap().add(&doc).unwrap();
        let own = data.join("own.peekture");
        peekture_io::save(&doc, &own).unwrap();
        // As the canvas does for each key typed.
        let type_text = |app: &mut PeektureApp, s: &str| {
            app.editor.begin_text_edit(id);
            app.editor.text_edit.as_mut().unwrap().buffer = s.into();
            let o = app.editor.tab_mut().unwrap().doc.get_mut(id).unwrap();
            *o.text_mut().unwrap() = s.into();
            app.editor.touch();
        };
        let in_file = |path: &Path| {
            let doc = peekture_io::load(path).unwrap();
            doc.get(id).unwrap().text().unwrap().to_owned()
        };
        for path in [library, own] {
            app.editor.open(doc.clone(), Some(path.clone()));
            type_text(app, "Price 99");
            app.run(&ctx, "file.save", &serde_json::json!({})).unwrap();
            assert_eq!(in_file(&path), "Price 99");
            assert!(!app.editor.tab().unwrap().unsaved());
            let typing = app.editor.text_edit.as_ref().map(|te| te.id);
            assert_eq!(typing, Some(id), "typing goes on after a save");
            app.editor.finish_interactions();
            app.editor.undo();
            let t = app.editor.tab().unwrap();
            assert_eq!(t.doc.get(id).unwrap().text(), Some("Price 10"));
            assert!(t.unsaved(), "the file says Price 99");
            app.run(&ctx, "file.save", &serde_json::json!({})).unwrap();

            // Closed while typing: the Library keeps it, another file asks.
            type_text(app, "Price 50");
            let tabs = app.editor.tabs.len();
            let i = app.editor.active.unwrap();
            app.close_tab(i);
            if app.is_library_path(&path) {
                assert_eq!(app.editor.tabs.len(), tabs - 1);
                assert_eq!(in_file(&path), "Price 50");
            } else {
                assert_eq!(app.editor.tabs.len(), tabs, "closed unasked");
                assert!(matches!(app.dialog.take(), Some(Dialog::ConfirmClose(_))));
                assert!(app.has_unsaved_file(i));
            }
        }
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Windows signs the user out while text is being typed in a capture
    /// saved before: the text is in the copy written then.
    #[test]
    fn text_being_typed_survives_the_end_of_the_session() {
        use peekture_doc::{ObjectKind, Rect, Style};
        let (data, paths) = inbox_rig("typing-session-end");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state_mut();
        let mut doc = Document::new(RgbaImage::new(200, 100));
        let id = doc.add(
            ObjectKind::Text {
                rect: Rect::from_xywh(10.0, 10.0, 120.0, 60.0),
                text: "Price 10".into(),
            },
            Style::default(),
        );
        let path = app.library.as_mut().unwrap().add(&doc).unwrap();
        app.editor.open(doc, Some(path));
        app.editor.begin_text_edit(id);
        // As the canvas does for each key typed.
        app.editor.text_edit.as_mut().unwrap().buffer = "Price 99".into();
        let t = app.editor.tab_mut().unwrap();
        *t.doc.get_mut(id).unwrap().text_mut().unwrap() = "Price 99".into();
        app.editor.touch();
        harness.step();
        let app = harness.state();
        assert!(app.editor.text_edit.is_some(), "still typing");
        let name = format!("{}.peekture", app.editor.tab().unwrap().id);
        (app.recovery.as_ref().unwrap().at_session_end())();
        let copy = std::fs::read_dir(data.join("recovery"))
            .unwrap()
            .flatten()
            .map(|e| e.path().join(&name))
            .find(|p| p.exists())
            .unwrap();
        let copy = peekture_io::load(&copy).unwrap();
        assert_eq!(copy.get(id).unwrap().text(), Some("Price 99"));
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn an_eraser_stroke_does_not_copy_the_image_at_each_dab() {
        let (data, paths) = inbox_rig("erase-recovery");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state_mut();
        app.editor.open(Document::new(RgbaImage::new(40, 30)), None);
        app.editor.tab_mut().unwrap().mark_unsaved();
        app.keep_recovery();
        let before = app.editor.doc().unwrap().clone();
        let stroke = ops::EraseStroke::new(&before);
        app.editor.drag = crate::editor::Drag::Erase {
            before,
            last: peekture_doc::Pt::new(1.0, 1.0),
            brush: crate::editor::canvas::eraser_brush(&peekture_doc::Style::default()),
            stroke,
        };
        let dab = |app: &mut PeektureApp| {
            let t = app.editor.tab_mut().unwrap();
            t.version += 1;
            std::ptr::from_ref(std::sync::Arc::make_mut(&mut t.doc.base))
        };
        let first = dab(app);
        app.keep_recovery();
        assert_eq!(dab(app), first, "the image was copied");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn save_closes_a_capture_only_once_it_is_saved() {
        let (data, paths) = inbox_rig("save-close");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state_mut();
        let first = app.editor.tabs.len();
        // [B, A, C]: A changed, no file (so Save As, which cannot open here);
        // B shown. Closing the shown A alone would show its neighbour C.
        app.editor.open(Document::new(RgbaImage::new(50, 30)), None);
        app.editor.open(Document::new(RgbaImage::new(40, 30)), None);
        app.editor.open(Document::new(RgbaImage::new(60, 30)), None);
        let (b, a) = (first, first + 1);
        app.editor.activate(b);
        app.editor.tabs[a].mark_unsaved();
        assert!(app.has_unsaved_file(a));
        app.save_and_close(a);
        assert_eq!(app.editor.tabs.len(), first + 3, "not saved, still open");
        assert!(app.has_unsaved_file(a));

        // Given a file, the save happens: A closes and B is still shown.
        app.editor.activate(b);
        let file = data.join("a.peekture");
        app.editor.tabs[a].path = Some(file.clone());
        app.save_and_close(a);
        assert!(file.is_file());
        assert_eq!(app.editor.tabs.len(), first + 2);
        assert_eq!(app.editor.doc().map(|d| d.width()), Some(50), "B shown");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// An image pasted under the Crop tool switches to Move and drops the
    /// crop box (selecting the image does both), so Enter cannot crop with
    /// a box the Move tool hides. Pins the behaviour of the shared tool
    /// switch, `Editor::set_tool`.
    #[test]
    fn pasting_an_image_under_crop_drops_the_box() {
        let (data, paths) = inbox_rig("paste-crop");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state_mut();
        app.editor.memory = || None;
        app.editor
            .open(Document::new(RgbaImage::new(400, 300)), None);
        crate::editor::canvas::select_tool(&mut app.editor, Tool::Crop);
        app.editor.crop = Some(peekture_doc::Rect::from_xywh(50.0, 50.0, 150.0, 150.0));
        app.paste_image_data(RgbaImage::new(20, 20)).unwrap();
        assert_eq!(app.editor.tool, Tool::Move);
        assert_eq!(app.editor.crop, None);
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// An image pasted or combined that the canvas has no memory to grow
    /// around is not added, and the tool and the selection stay.
    #[test]
    fn an_image_the_canvas_cannot_grow_around_is_not_pasted() {
        fn low() -> Option<peekture_engine::memory::MemoryStatus> {
            Some(peekture_engine::memory::MemoryStatus {
                available: 1 << 20,
                physical: 1 << 20,
                total: 8 << 30,
            })
        }
        let (data, paths) = inbox_rig("paste-no-room");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        app.editor.memory = low;
        app.editor
            .open(Document::new(RgbaImage::new(100, 9000)), None);
        app.editor
            .open(Document::new(RgbaImage::new(3000, 300)), None);
        app.editor.set_tool(Tool::Arrow);
        for how in ["paste", "combine"] {
            app.editor.status = None;
            match how {
                "paste" => app.paste_image_data(RgbaImage::new(100, 9000)).unwrap(),
                _ => app.tray_action(&ctx, TrayAction::Combine(0)),
            }
            let doc = app.editor.doc().unwrap();
            assert_eq!((doc.objects.len(), doc.height()), (0, 300), "{how}");
            assert!(!app.editor.tab().unwrap().history.can_undo(), "{how}");
            assert_eq!(app.editor.tool, Tool::Arrow, "{how}");
            let said = app.editor.status.take().map(|(s, _)| s);
            assert!(said.unwrap_or_default().contains("GB of memory"), "{how}");
        }
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// With too little memory free, a new image, opening a file and export are
    /// refused with a message, and a capture waiting in the inbox stays there
    /// (not set aside as unreadable) for when there is room: running out of
    /// memory part way ended the program.
    #[test]
    fn work_needing_more_memory_than_is_free_is_refused_and_captures_wait() {
        fn low() -> Option<peekture_engine::memory::MemoryStatus> {
            Some(peekture_engine::memory::MemoryStatus {
                available: 1 << 20,
                physical: 1 << 20,
                total: 8 << 30,
            })
        }
        let (data, paths) = inbox_rig("low-memory");
        // Large enough (48 MB) not to be small enough to always go ahead.
        let large = RgbaImage::new(4000, 3000);
        Inbox::new(paths.inbox_dir())
            .put(&large, &inbox::Meta::default())
            .unwrap();
        let png = data.join("picture.png");
        large.save(&png).unwrap();
        let mut harness = egui_kittest::Harness::builder().build_eframe(|cc| {
            let mut app = PeektureApp::with_paths(cc, None, Vec::new(), paths.clone());
            app.disable_native_ui();
            app.editor.memory = low;
            app
        });
        harness.run();
        let app = harness.state_mut();
        let left = inbox_files(&paths);
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(left.iter().all(|f| !f.ends_with(".unreadable")), "{left:?}");
        let status = app
            .editor
            .status
            .as_ref()
            .map(|(m, _)| m.clone())
            .unwrap_or_default();
        assert!(status.contains("memory"), "{status}");
        let tabs = app.editor.tabs.len();
        let kept = app.library.as_ref().unwrap().entries().len();
        let (done, failed) = app.import_files(std::slice::from_ref(&png)).unwrap();
        assert_eq!((done, failed.len()), (0, 1));
        assert!(failed[0].contains("GB of memory"), "{failed:?}");
        assert_eq!(app.library.as_ref().unwrap().entries().len(), kept);
        let why = app.new_blank(5000, 4000, egui::Color32::WHITE).unwrap_err();
        assert!(why.contains("memory"), "{why}");
        assert!(app.open_file(&png).unwrap_err().contains("memory"));
        assert_eq!(app.editor.tabs.len(), tabs);
        // An object placed far past a small capture: the canvas would grow to
        // 6000 × 5000 (twice 120 MB with its render): it stays as it is.
        app.editor
            .open(Document::new(RgbaImage::new(100, 100)), None);
        app.editor.edit("Add", |d| {
            let rect = peekture_doc::Rect::from_xywh(5900.0, 4900.0, 10.0, 10.0);
            d.add(
                peekture_doc::ObjectKind::Shape { rect },
                peekture_doc::Style::default(),
            );
        });
        let d = app.editor.doc().unwrap();
        assert_eq!((d.width(), d.height()), (100, 100));
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// A message, also about a file another program asked to open, leaves the
    /// open dialog alone and is shown after it.
    #[test]
    fn a_message_waits_for_the_open_dialog() {
        let (data, mut harness) = copy_rig("message-waits");
        let ctx = harness.ctx.clone();
        harness.state_mut().invoke(&ctx, "image.resize");
        for why in ["No room.", "Still no room."] {
            harness.state_mut().tell(&ctx, why);
        }
        harness.state_mut().open_path(&data.join("missing.png"));
        harness.run();
        let app = harness.state_mut();
        assert!(matches!(app.dialog, Some(Dialog::Resize { .. })));
        app.dialog = None;
        harness.run();
        match &harness.state().dialog {
            Some(Dialog::Message(m)) => {
                assert!(m.starts_with("No room.\n\nStill no room.\n\nCould not open"));
            }
            _ => panic!("not shown"),
        }
        harness.state_mut().dialog = None;
        harness.run();
        assert!(harness.state().dialog.is_none(), "shown again");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// The question before slow work is about the capture it was asked for
    /// and what was selected on it, though another capture opened meanwhile.
    /// That one closed, the work is dropped and the status bar says so.
    #[test]
    fn confirmed_work_is_done_on_its_capture() {
        use egui_kittest::kittest::Queryable;
        fn slow() -> Option<peekture_engine::memory::MemoryStatus> {
            Some(peekture_engine::memory::MemoryStatus {
                available: 32 << 30,
                physical: 512 << 20,
                total: 8 << 30,
            })
        }
        for closed in [false, true] {
            let (data, mut harness) = copy_rig(&format!("slow-elsewhere-{closed}"));
            let ctx = harness.ctx.clone();
            let app = harness.state_mut();
            let mut doc = Document::new(RgbaImage::new(5000, 4000));
            let ids = [10.0, 100.0].map(|x| doc.add(boxed(x), Default::default()));
            app.editor.open(doc, None);
            app.editor.select_only(ids[1]);
            app.editor.memory = slow;
            app.invoke(&ctx, "image.flatten");
            assert!(matches!(app.dialog, Some(Dialog::SlowWork(_))));
            app.editor.memory = || None;
            app.new_from_image(RgbaImage::new(30, 20), None);
            if closed {
                app.editor.close(1);
            }
            harness.run();
            harness.get_by_label("Continue").click();
            harness.run();
            let app = harness.state();
            let objects: Vec<Vec<u64>> = (app.editor.tabs.iter())
                .map(|t| t.doc.objects.iter().map(|o| o.id).collect())
                .collect();
            if closed {
                assert_eq!((objects[0].len(), objects[1].len()), (2, 0));
                assert_eq!(app.editor.active, Some(1));
                let (said, _) = app.editor.status.as_ref().unwrap();
                assert!(said.contains("closed"), "{said}");
            } else {
                assert_eq!(objects[1], [ids[0]], "the selected one is flattened");
                assert_eq!((objects[0].len(), objects[2].len()), (2, 0));
                assert_eq!(app.editor.active, Some(1), "shown again");
            }
            drop(harness);
            std::fs::remove_dir_all(&data).ok();
        }
    }

    /// A command the user starts on a large image that fits but not in the
    /// memory free asks first; Continue runs it, and the same work on that
    /// capture is not asked about again.
    #[test]
    fn work_that_may_slow_the_computer_down_is_asked_about_once() {
        fn slow() -> Option<peekture_engine::memory::MemoryStatus> {
            Some(peekture_engine::memory::MemoryStatus {
                available: 32 << 30,
                physical: 512 << 20,
                total: 8 << 30,
            })
        }
        let (data, paths) = inbox_rig("slow-work");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        app.editor
            .open(Document::new(RgbaImage::new(5000, 4000)), None);
        app.editor.memory = slow;
        let version = |app: &PeektureApp| app.editor.tab().map(|t| t.version);
        let before = version(app);
        assert!(
            app.run(&ctx, "image.flipHorizontal", &serde_json::Value::Null)
                .is_err()
        );
        assert_eq!(version(app), before, "flipped before asking");
        let Some(Dialog::SlowWork(work)) = app.dialog.take() else {
            panic!("not asked");
        };
        assert!(work.message.contains("slow down"), "{}", work.message);
        app.run_slow_work(&work);
        assert_ne!(version(app), before, "not flipped once confirmed");
        let flipped = version(app);
        app.run(&ctx, "image.flipHorizontal", &serde_json::Value::Null)
            .unwrap();
        assert!(app.dialog.is_none(), "asked again");
        assert_ne!(version(app), flipped);
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    /// Undo unpacks a step's old pixels into a new image: when that may slow
    /// the computer down, the user is asked first, and Continue undoes it,
    /// pixel for pixel.
    #[test]
    fn an_undo_that_may_slow_the_computer_down_is_asked_about() {
        fn slow() -> Option<peekture_engine::memory::MemoryStatus> {
            Some(peekture_engine::memory::MemoryStatus {
                available: 32 << 30,
                physical: 512 << 20,
                total: 8 << 30,
            })
        }
        let (data, paths) = inbox_rig("slow-undo");
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let first = RgbaImage::from_fn(5000, 4000, |x, y| {
            image::Rgba([(x % 251) as u8, (y % 13) as u8, 0, 255])
        });
        app.editor.open(Document::new(first.clone()), None);
        if let Some(t) = app.editor.tab_mut() {
            t.history = peekture_engine::History::with_budgets(
                200,
                peekture_engine::history::PIXEL_BUDGET,
                0,
            );
        }
        // Not the computer's own reading: with little memory free, the flip
        // already asked.
        app.editor.memory = || None;
        app.run(&ctx, "image.flipHorizontal", &serde_json::Value::Null)
            .unwrap();
        app.editor.memory = slow;
        let version = |app: &PeektureApp| app.editor.tab().map(|t| t.version);
        let flipped = version(app);
        assert!(
            app.run(&ctx, "edit.undo", &serde_json::Value::Null)
                .is_err()
        );
        assert_eq!(version(app), flipped, "undone before asking");
        let Some(Dialog::SlowWork(work)) = app.dialog.take() else {
            panic!("not asked");
        };
        assert_eq!(work.command, "edit.undo");
        app.run_slow_work(&work);
        let t = app.editor.tab().unwrap();
        assert!(!t.history.can_undo(), "not undone once confirmed");
        assert!(t.doc.base.as_raw() == first.as_raw());
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn captures_left_in_the_inbox_open_at_the_next_start() {
        let (data, paths) = inbox_rig("left");
        let inbox = Inbox::new(paths.inbox_dir());
        inbox
            .put(&RgbaImage::new(4, 3), &inbox::Meta::default())
            .unwrap();
        let bad = inbox
            .put(&RgbaImage::new(2, 2), &inbox::Meta::default())
            .unwrap();
        std::fs::write(&bad, b"not a png").unwrap();
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths.clone()));
        harness.state_mut().disable_native_ui();
        harness.run();
        let app = harness.state();
        assert!(
            app.editor
                .tabs
                .iter()
                .any(|t| (t.doc.width(), t.doc.height()) == (4, 3)),
            "the good capture is open"
        );
        let left = inbox_files(&paths);
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(left[0].ends_with(".png.unreadable"), "{left:?}");
        let status = app
            .editor
            .status
            .as_ref()
            .map(|(m, _)| m.clone())
            .unwrap_or_default();
        assert!(status.contains("could not be read"), "{status}");
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn new_image_remembers_the_last_canvas_colour() {
        let data = std::env::temp_dir().join(format!("peekture-newimg-{}", std::process::id()));
        let paths = Paths {
            root: data.clone(),
            portable: true,
        };
        let mut harness = egui_kittest::Harness::builder()
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths));
        let app = harness.state_mut();
        app.disable_native_ui();
        app.settings.auto_save_to_library = false;
        app.dialog = Some(Dialog::new_image(&app.settings));
        let Some(Dialog::NewImage { w, h, color }) = &mut app.dialog else {
            panic!("no New Image dialog");
        };
        assert_eq!(*color, egui::Color32::WHITE);
        (*w, *h) = (30, 20);
        *color = egui::Color32::from_rgb(10, 200, 30);
        harness.run();
        // Enter is Create (the toolbar has a "Create" button too).
        harness.key_press(egui::Key::Enter);
        harness.run();
        let app = harness.state_mut();
        assert!(app.dialog.is_none());
        let doc = app.editor.doc().unwrap();
        assert_eq!((doc.width(), doc.height()), (30, 20));
        assert_eq!(app.settings.new_image_color, [10, 200, 30, 255]);
        let Dialog::NewImage { color, .. } = Dialog::new_image(&app.settings) else {
            panic!("no New Image dialog");
        };
        assert_eq!(color, egui::Color32::from_rgb(10, 200, 30));
        drop(harness);
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn rename_accepts_file_names_only() {
        assert_eq!(rename_problem("Login screen (2) – ä"), None);
        for bad in [
            "", "   ", "a/b", "a\\b", "a:b", "what?", "x.", "a|b", "\"q\"",
        ] {
            assert!(rename_problem(bad).is_some(), "{bad:?} was accepted");
        }
    }
}
