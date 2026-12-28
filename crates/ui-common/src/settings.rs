//! Persistent settings and data locations (installed vs. portable mode).

use crate::theme::ThemeChoice;
use peekture_doc::{Color, Style};
use peekture_engine::Tool;
use peekture_engine::lift::SelectionOptions;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Where Peekture keeps its data.
///
/// If a file named `portable.txt` sits next to the executable, everything
/// lives in `./data` beside it (USB-stick friendly). Otherwise the per-user
/// application data directory is used.
#[derive(Clone, Debug)]
pub struct Paths {
    pub root: PathBuf,
    pub portable: bool,
}

impl Paths {
    pub fn detect() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        if let Some(dir) = exe_dir.filter(|d| d.join("portable.txt").exists()) {
            return Self {
                root: dir.join("data"),
                portable: true,
            };
        }
        let root = directories::ProjectDirs::from("app", "Peekture", "Peekture")
            .map(|d| d.data_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("peekture-data"));
        Self {
            root,
            portable: false,
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    pub fn library_dir(&self) -> PathBuf {
        self.root.join("Library")
    }

    /// Where finished captures wait for the Editor (`inbox.rs`).
    pub fn inbox_dir(&self) -> PathBuf {
        self.root.join("inbox")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureMode {
    AllInOne,
    Region,
    Window,
    Fullscreen,
    /// Select a region, then scroll it automatically and stitch the frames.
    Scrolling,
    /// Select a region, then stitch frames while the user scrolls or pans.
    Panoramic,
    /// Select a region; its text is recognised and shown, ready to copy.
    /// The image itself is not kept.
    GrabText,
}

impl CaptureMode {
    pub fn name(&self) -> &'static str {
        match self {
            CaptureMode::AllInOne => "All-in-One",
            CaptureMode::Region => "Region",
            CaptureMode::Window => "Window",
            CaptureMode::Fullscreen => "Fullscreen",
            CaptureMode::Scrolling => "Scrolling",
            CaptureMode::Panoramic => "Panoramic",
            CaptureMode::GrabText => "Grab Text",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShareTarget {
    None,
    Clipboard,
    File,
}

impl ShareTarget {
    pub fn name(&self) -> &'static str {
        match self {
            ShareTarget::None => "None",
            ShareTarget::Clipboard => "Clipboard",
            ShareTarget::File => "File",
        }
    }
}

/// A saved capture configuration (Capture Window ▸ Presets).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub mode: CaptureMode,
    pub delay_secs: u32,
    pub share: ShareTarget,
    pub preview_in_editor: bool,
    pub copy_to_clipboard: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureOptions {
    pub mode: CaptureMode,
    pub delay_secs: u32,
    pub share: ShareTarget,
    pub preview_in_editor: bool,
    pub copy_to_clipboard: bool,
    pub capture_cursor: bool,
    pub magnifier: bool,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            mode: CaptureMode::AllInOne,
            delay_secs: 0,
            share: ShareTarget::None,
            preview_in_editor: true,
            copy_to_clipboard: false,
            capture_cursor: false,
            magnifier: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub toolbar: Vec<Tool>,
    /// The last tool used from outside the toolbar (More, a shortcut): shown
    /// after the toolbar's tools, like the reference app's.
    pub recent_tool: Option<Tool>,
    pub show_tool_labels: bool,
    pub show_tray: bool,
    pub tool_styles: HashMap<Tool, Style>,
    pub custom_quick_styles: HashMap<Tool, Vec<Style>>,
    pub capture: CaptureOptions,
    pub presets: Vec<Preset>,
    pub capture_hotkey: String,
    pub auto_save_to_library: bool,
    pub recent_files: Vec<PathBuf>,
    pub last_export_dir: Option<PathBuf>,
    /// Width and height last used in File > New.
    pub new_image_size: [u32; 2],
    /// Canvas colour last chosen in File > New (straight RGBA).
    pub new_image_color: [u8; 4],
    /// Resizing the image keeps its aspect ratio (the lock in the status bar's
    /// Image Size popover and Image ▸ Resize): the last choice holds for the
    /// session, and every start begins locked (not saved).
    #[serde(skip, default = "locked")]
    pub keep_aspect_ratio: bool,
    /// Height of the Quick Styles grid (dragged with the side-panel splitter).
    pub quick_styles_height: f32,
    /// Size of the Recent Captures thumbnails.
    pub tray_size: TraySize,
    /// The side panel (Quick Styles, Tool Properties, Effects) is shown.
    pub show_side_panel: bool,
    /// Zoom ▸ Always shrink to fit: images open fitted and shrink with the window.
    pub shrink_to_fit: bool,
    /// Built-in presets added so far (see `PRESETS_VERSION`); 0 in settings
    /// files written before this field existed.
    #[serde(default)]
    pub presets_version: u32,
    /// The Selection tool's shape, snapping and fill.
    pub selection: SelectionOptions,
    /// The colour popup's My Colors, in the order they were added.
    pub my_colors: Vec<Color>,
    /// How the app shows dates and times.
    pub date_format: DateFormat,
    pub time_format: TimeFormat,
    /// Look for a new version of Peekture once a day.
    pub check_for_updates: bool,
    /// When the last look succeeded (seconds since 1970), and what it found.
    pub updates_checked: u64,
    pub newest_version: Option<String>,
    /// When the user was last asked whether to update (seconds since 1970).
    pub update_asked: u64,
    /// The version the user does not want to hear about.
    pub skipped_version: Option<String>,
}

/// Every start begins with the aspect ratio locked.
fn locked() -> bool {
    true
}

/// Room between the Quick Styles and Tool Properties headers: the Theme
/// row and four and a half rows of styles by default (like the reference app).
pub const QUICK_STYLES_HEIGHT: f32 = 38.0 + 4.5 * 60.0 - 2.0;

/// Bump when new built-in presets are added; older settings get the new
/// ones once, presets the user deleted later stay deleted.
const PRESETS_VERSION: u32 = 2;

impl Default for Settings {
    fn default() -> Self {
        let preset = |name: &str, mode| Preset {
            name: name.into(),
            mode,
            delay_secs: 0,
            share: ShareTarget::None,
            preview_in_editor: true,
            copy_to_clipboard: false,
        };
        Self {
            theme: ThemeChoice::Light,
            toolbar: Tool::DEFAULT_TOOLBAR.to_vec(),
            recent_tool: Some(Tool::Selection),
            show_tool_labels: true,
            show_tray: true,
            shrink_to_fit: true,
            tool_styles: HashMap::new(),
            custom_quick_styles: HashMap::new(),
            capture: CaptureOptions::default(),
            presets: vec![
                Preset {
                    copy_to_clipboard: true,
                    ..preset("Region to Clipboard", CaptureMode::Region)
                },
                preset("Window", CaptureMode::Window),
                preset("Fullscreen", CaptureMode::Fullscreen),
                preset("Scrolling Window", CaptureMode::Scrolling),
                preset("Panoramic", CaptureMode::Panoramic),
                Preset {
                    delay_secs: 3,
                    ..preset("Menu with Time Delay", CaptureMode::AllInOne)
                },
            ],
            capture_hotkey: "PrintScreen".into(),
            auto_save_to_library: true,
            recent_files: Vec::new(),
            last_export_dir: None,
            new_image_size: [1280, 720],
            new_image_color: [255, 255, 255, 255],
            keep_aspect_ratio: true,
            quick_styles_height: QUICK_STYLES_HEIGHT,
            tray_size: TraySize::Large,
            show_side_panel: true,
            presets_version: PRESETS_VERSION,
            selection: SelectionOptions::default(),
            my_colors: Vec::new(),
            date_format: DateFormat::System,
            time_format: TimeFormat::System,
            check_for_updates: true,
            updates_checked: 0,
            newest_version: None,
            update_asked: 0,
            skipped_version: None,
        }
    }
}

impl Settings {
    pub fn load(paths: &Paths) -> Self {
        let mut s: Settings = read_object(paths)
            .and_then(|m| readable(Value::Object(m), &reads))
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        s.numbers_into_range();
        // Old default toolbars (ending in Selection, or Selection, Blur and
        // Step) become the new one; Selection is then the recent tool.
        let old = [Tool::DEFAULT_TOOLBAR.as_slice(), &[Tool::Selection]].concat();
        if s.toolbar == old || s.toolbar == [old.as_slice(), &[Tool::Blur, Tool::Step]].concat() {
            s.toolbar = Tool::DEFAULT_TOOLBAR.to_vec();
        }
        // Old defaults (three rows; the grid alone) become the new one.
        if [176.0, 4.5 * 60.0 - 2.0].contains(&s.quick_styles_height) {
            s.quick_styles_height = QUICK_STYLES_HEIGHT;
        }
        if s.presets_version < PRESETS_VERSION {
            for p in Settings::default().presets {
                if !s.presets.iter().any(|q| q.mode == p.mode) {
                    s.presets.push(p);
                }
            }
            s.presets_version = PRESETS_VERSION;
        }
        s
    }

    /// A number too big for `f32` reads as infinity. New objects would be drawn
    /// with it, and it is saved as `null`, which does not read.
    fn numbers_into_range(&mut self) {
        for s in self.tool_styles.values_mut() {
            peekture_engine::commands::style_into_range(s);
        }
        // Saved from an object, which resizing may have taken past what a
        // tool's own style may hold.
        for s in self.custom_quick_styles.values_mut().flatten() {
            peekture_engine::commands::saved_style_into_range(s);
        }
        if !self.quick_styles_height.is_finite() {
            self.quick_styles_height = QUICK_STYLES_HEIGHT;
        }
    }

    /// Write the keys `owner` owns into the settings file, keeping the other
    /// program's keys as they are on disk. The Editor and the Capture program
    /// both keep the whole settings in memory; a plain save by one would
    /// undo the other's changes. A missing or unreadable file is written whole.
    pub fn save_as(&self, paths: &Paths, owner: Owner) {
        let _ = std::fs::create_dir_all(&paths.root);
        let mine = match serde_json::to_value(self) {
            Ok(Value::Object(m)) => m,
            Ok(_) => return,
            Err(e) => {
                log::warn!("serializing settings failed: {e}");
                return;
            }
        };
        let merged = match read_object(paths) {
            None => mine,
            Some(mut disk) => {
                for (k, v) in mine {
                    if owner.owns(&k) {
                        disk.insert(k, v);
                    }
                }
                disk
            }
        };
        match serde_json::to_vec_pretty(&Value::Object(merged)) {
            Ok(b) => {
                if let Err(e) = peekture_io::write_atomic(&paths.settings_file(), &b) {
                    log::warn!("saving settings failed: {e}");
                }
            }
            Err(e) => log::warn!("serializing settings failed: {e}"),
        }
    }

    /// Take the keys `owner` does not own from the settings file (the other
    /// program changed them: the theme, say); keep the rest as it is.
    pub fn take_others(&mut self, paths: &Paths, owner: Owner) {
        let (Some(mut disk), Ok(Value::Object(mut mine))) =
            (read_object(paths), serde_json::to_value(&*self))
        else {
            return;
        };
        disk.retain(|k, _| !owner.owns(k));
        let Some(Value::Object(disk)) = readable(Value::Object(disk), &reads) else {
            return;
        };
        mine.extend(disk);
        if let Ok(s) = serde_json::from_value(Value::Object(mine)) {
            *self = s;
            self.numbers_into_range();
        }
    }

    pub fn style_for(&self, tool: Tool) -> Style {
        self.tool_styles
            .get(&tool)
            .cloned()
            .unwrap_or_else(|| tool.default_style())
    }

    pub fn push_recent(&mut self, p: PathBuf) {
        self.recent_files.retain(|r| r != &p);
        self.recent_files.insert(0, p);
        self.recent_files.truncate(10);
    }
}

/// Which program a settings key belongs to: the Capture program writes
/// [`CAPTURE_KEYS`], the Editor everything else (see [`Settings::save_as`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Editor,
    Capture,
}

/// The settings the Capture Window edits.
pub const CAPTURE_KEYS: [&str; 3] = ["capture", "presets", "presets_version"];

impl Owner {
    pub fn owns(self, key: &str) -> bool {
        CAPTURE_KEYS.contains(&key) == (self == Owner::Capture)
    }
}

fn reads(v: Value) -> bool {
    serde_json::from_value::<Settings>(v).is_ok()
}

/// `v` without the values in it that do not read (a damaged one, a tool of a
/// newer version), each tried on its own; `None` when nothing of it reads. One
/// such value reset all settings
/// (`a_value_that_does_not_read_loses_no_other_setting`).
fn readable(v: Value, reads: &dyn Fn(Value) -> bool) -> Option<Value> {
    if reads(v.clone()) {
        return Some(v);
    }
    let v = match v {
        Value::Object(m) => {
            let kept = m.into_iter().filter_map(|(k, v)| {
                let within = |v| reads(Value::Object([(k.clone(), v)].into_iter().collect()));
                let v = readable(v, &within)?;
                Some((k, v))
            });
            Value::Object(kept.collect())
        }
        Value::Array(a) => {
            let within = |v| reads(Value::Array(vec![v]));
            let kept = a.into_iter().filter_map(|v| readable(v, &within));
            Value::Array(kept.collect())
        }
        _ => return None,
    };
    reads(v.clone()).then_some(v)
}

fn read_object(paths: &Paths) -> Option<serde_json::Map<String, Value>> {
    match serde_json::from_slice(&std::fs::read(paths.settings_file()).ok()?).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use peekture_engine::lift::{LiftFill, SelectShape};

    #[test]
    fn each_program_saves_only_its_own_settings() {
        let root = std::env::temp_dir().join(format!("peekture-owners-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = Paths {
            root: root.clone(),
            portable: true,
        };
        // Both start from the same file.
        Settings::default().save_as(&paths, Owner::Editor);
        let mut editor = Settings::load(&paths);
        let mut capture = Settings::load(&paths);
        // Each changes its own and the other's settings, then saves.
        editor.theme = ThemeChoice::Dark;
        editor.capture.delay_secs = 9;
        capture.capture.delay_secs = 4;
        capture.presets.clear();
        capture.theme = ThemeChoice::System;
        capture.save_as(&paths, Owner::Capture);
        editor.save_as(&paths, Owner::Editor);
        let s = Settings::load(&paths);
        assert_eq!(s.theme, ThemeChoice::Dark, "the Editor's key");
        assert_eq!(s.capture.delay_secs, 4, "the Capture program's key");
        // The Capture program picks up the Editor's change, keeps its own.
        capture.take_others(&paths, Owner::Capture);
        assert_eq!(capture.theme, ThemeChoice::Dark);
        assert_eq!(capture.capture.delay_secs, 4);
        // A broken file is written whole.
        std::fs::write(paths.settings_file(), "{oops").expect("write");
        capture.save_as(&paths, Owner::Capture);
        assert_eq!(Settings::load(&paths).theme, ThemeChoice::Dark);
        std::fs::remove_dir_all(&root).ok();
    }

    /// One value that did not read (`null`, as an infinite number is saved)
    /// reset every setting, and a huge one gave new objects infinite width.
    #[test]
    fn a_value_that_does_not_read_loses_no_other_setting() {
        let root = std::env::temp_dir().join(format!("peekture-damaged-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("folder");
        let paths = Paths {
            root: root.clone(),
            portable: true,
        };
        let mut s = Settings {
            theme: ThemeChoice::Dark,
            new_image_size: [640, 480],
            quick_styles_height: 123.0,
            selection: SelectionOptions {
                shape: SelectShape::Lasso,
                snap: true,
                fill: LiftFill::AutoFill,
            },
            ..Settings::default()
        };
        let style = |width| Style {
            width,
            font_size: 33.0,
            ..Style::default()
        };
        s.tool_styles.insert(Tool::Arrow, style(9.0));
        s.tool_styles.insert(Tool::Text, style(8.0));
        // From an object of an enlarged image.
        let large = Style {
            font_size: 1500.0,
            ..style(500.0)
        };
        s.custom_quick_styles
            .insert(Tool::Arrow, vec![style(2.0), style(3.0), large.clone()]);
        let whole = serde_json::to_value(&s).expect("serialize");
        let load = |json: &Value| {
            std::fs::write(paths.settings_file(), json.to_string()).expect("write");
            Settings::load(&paths)
        };
        assert_eq!(serde_json::to_value(load(&whole)).expect("json"), whole);

        let mut json = whole.clone();
        for (at, v) in [
            ("/tool_styles/Arrow/width", Value::Null),
            ("/tool_styles/Text/width", serde_json::json!(1e39)),
            (
                "/custom_quick_styles/Arrow/0/width",
                serde_json::json!(1e39),
            ),
            ("/custom_quick_styles/Arrow/1/opacity", Value::Null),
            ("/quick_styles_height", serde_json::json!(1e39)),
            ("/presets/0/mode", "Later".into()),
            ("/toolbar/0", "Later".into()),
            ("/new_image_size/1", Value::Null),
            ("/selection/shape", "Star".into()),
            ("/selection/snap", 7.into()),
        ] {
            *json.pointer_mut(at).expect(at) = v;
        }
        let back = load(&json);
        assert_eq!(back.theme, ThemeChoice::Dark);
        let d = Style::default();
        // Only the number itself is lost.
        assert_eq!(back.tool_styles[&Tool::Arrow], style(d.width));
        assert_eq!(back.tool_styles[&Tool::Text], style(d.width));
        let quick = &back.custom_quick_styles[&Tool::Arrow];
        assert_eq!(quick, &[style(d.width), style(3.0), large]);
        assert_eq!(back.quick_styles_height, QUICK_STYLES_HEIGHT);
        assert_eq!(back.presets, s.presets[1..]);
        assert_eq!(back.toolbar, s.toolbar[1..]);
        assert_eq!(back.new_image_size, Settings::default().new_image_size);
        let kept = SelectionOptions {
            fill: LiftFill::AutoFill,
            ..SelectionOptions::default()
        };
        assert_eq!(back.selection, kept);
        // A file from before there was one.
        let mut old = whole.clone();
        old.as_object_mut().expect("object").remove("selection");
        assert_eq!(load(&old).selection, SelectionOptions::default());
        load(&json);

        // The other program's changes come through as well.
        let mut capture = Settings::load(&paths);
        capture.theme = ThemeChoice::Light;
        capture.take_others(&paths, Owner::Capture);
        assert_eq!(capture.theme, ThemeChoice::Dark);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_new_image_size_survives_a_restart() {
        let mut s = Settings::default();
        assert_eq!(s.new_image_size, [1280, 720]);
        s.new_image_size = [640, 480];
        s.new_image_color = [0, 0, 0, 0];
        s.theme = ThemeChoice::System;
        let json = serde_json::to_string(&s).expect("settings serialize");
        let back: Settings = serde_json::from_str(&json).expect("settings parse");
        assert_eq!(back.new_image_size, [640, 480]);
        assert_eq!(back.new_image_color, [0, 0, 0, 0]);
        assert_eq!(back.theme, ThemeChoice::System);
        // Settings written before the field existed get the default.
        let old: Settings = serde_json::from_str("{}").expect("empty settings parse");
        assert_eq!(old.new_image_size, [1280, 720]);
        assert_eq!(old.new_image_color, [255, 255, 255, 255]);
    }
}

/// How dates are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DateFormat {
    /// As the computer's regional settings say.
    #[default]
    System,
    DayDots,
    DaySlashes,
    MonthSlashes,
    YearFirst,
}

impl DateFormat {
    pub const ALL: [Self; 5] = [
        Self::System,
        Self::DayDots,
        Self::DaySlashes,
        Self::MonthSlashes,
        Self::YearFirst,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::DayDots => "31.12.2026",
            Self::DaySlashes => "31/12/2026",
            Self::MonthSlashes => "12/31/2026",
            Self::YearFirst => "2026-12-31",
        }
    }
}

/// How times are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TimeFormat {
    #[default]
    System,
    Hours24,
    Hours12,
}

impl TimeFormat {
    pub const ALL: [Self; 3] = [Self::System, Self::Hours24, Self::Hours12];

    pub fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Hours24 => "14:30",
            Self::Hours12 => "2:30 PM",
        }
    }
}

/// Thumbnail size of the Recent Captures tray.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TraySize {
    Small,
    Medium,
    #[default]
    Large,
}

impl TraySize {
    pub const ALL: [TraySize; 3] = [TraySize::Small, TraySize::Medium, TraySize::Large];

    pub fn name(self) -> &'static str {
        match self {
            TraySize::Small => "Small",
            TraySize::Medium => "Medium",
            TraySize::Large => "Large",
        }
    }

    /// Thumbnail width and height (points).
    pub fn thumb(self) -> (f32, f32) {
        match self {
            TraySize::Small => (78.0, 44.0),
            TraySize::Medium => (118.0, 66.0),
            TraySize::Large => (160.0, 88.0),
        }
    }

    /// Height of the whole tray (the reference app: 61 px small, 112 px large).
    pub fn tray_height(self) -> f32 {
        self.thumb().1 + 24.0
    }
}
