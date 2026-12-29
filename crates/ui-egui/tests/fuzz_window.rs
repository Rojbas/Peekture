// Test code: unwrap and panic are how a test fails.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! Random clicks, drags, typing and shortcuts in the whole window: toolbar,
//! panels, menus, dialogs, tabs and the Library, while captures come in and
//! the window changes its size. Whatever is pressed, nothing panics, every
//! change of an image is an undo step, only the capture shown changes, one
//! that is not marked unsaved is in its file as it is shown, the settings load
//! again as they were, and Escape leads back to an image to draw on.
//!
//! A failure prints the fewest inputs that still show it. `PEEKTURE_FUZZ=200`
//! runs that many sequences instead of the few of `ci`, `PEEKTURE_FUZZ_FROM=7`
//! starts at that seed, `PEEKTURE_FUZZ_LENGTH=300` makes them longer.

mod fuzz;

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Vec2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use fuzz::{Rng, States, differs, same};
use peekture_doc::{Document, RgbaImage};
use peekture_engine::Tool;
use peekture_engine::memory::MemoryStatus;
use peekture_ui::editor::{Drag, Editor};
use peekture_ui::{AppEvent, Paths, PeektureApp, Settings, settings::Owner};
use peekture_ui_common::inbox::{Inbox, Meta};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::mpsc::{Sender, channel};

/// What can be pressed: the n-th with this role and name.
#[derive(Clone, Debug, PartialEq)]
struct Widget(Role, String, usize);

#[derive(Clone, Debug)]
enum Act {
    Click(Widget, PointerButton, Modifiers, usize),
    /// From the middle of a widget, or from this share of the canvas.
    Drag(Option<Widget>, Vec2, Vec2),
    Key(Modifiers, Key),
    Type(&'static str),
    /// Clicked, its text replaced, and this key pressed.
    Fill(Widget, &'static str, Key),
    Tool(Tool),
    /// The command of a menu.
    Menu(&'static str),
    Clipboard(Event),
    Wheel(Pos2, f32),
    Size(Vec2),
    /// The Capture program puts a capture in the inbox.
    Capture,
}

const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};
const CTRL_SHIFT: Modifiers = Modifiers {
    shift: true,
    ..CTRL
};
const NONE: Modifiers = Modifiers::NONE;

const KEYS: &[(Modifiers, Key)] = &[
    (NONE, Key::Escape),
    (NONE, Key::Escape),
    (NONE, Key::Enter),
    (NONE, Key::Enter),
    (NONE, Key::Tab),
    (NONE, Key::Tab),
    (Modifiers::SHIFT, Key::Tab),
    (NONE, Key::Space),
    (NONE, Key::Delete),
    (NONE, Key::Backspace),
    (NONE, Key::ArrowDown),
    (NONE, Key::ArrowUp),
    (NONE, Key::ArrowLeft),
    (NONE, Key::ArrowRight),
    (NONE, Key::Home),
    (CTRL, Key::Z),
    (CTRL, Key::Z),
    (CTRL, Key::Y),
    (CTRL, Key::A),
    (CTRL, Key::D),
    (CTRL, Key::N),
    (CTRL, Key::S),
    (CTRL, Key::W),
    (CTRL, Key::Tab),
    (CTRL_SHIFT, Key::Tab),
    (CTRL_SHIFT, Key::S),
    (NONE, Key::F2),
];

/// Not Grab Text, which starts the text recognition.
const TOOLS: &[Tool] = &[
    Tool::Move,
    Tool::Selection,
    Tool::Arrow,
    Tool::Line,
    Tool::Text,
    Tool::Callout,
    Tool::Shape,
    Tool::Stamp,
    Tool::Step,
    Tool::Pen,
    Tool::Highlight,
    Tool::Blur,
    Tool::Magnify,
    Tool::Spotlight,
    Tool::Fill,
    Tool::Eraser,
    Tool::Crop,
    Tool::CutOut,
];

const TEXTS: &[&str] = &[
    "0",
    "7",
    "300",
    "-5",
    "99999999",
    "1e9",
    "#ff8800",
    "a/b:c ✓ü",
];

/// Not pressed: they show text or hold others.
const PASSIVE: &[Role] = &[
    Role::Label,
    Role::Window,
    Role::Pane,
    Role::GenericContainer,
    Role::ScrollView,
    Role::Image,
    Role::ProgressIndicator,
    Role::TextRun,
    Role::ScrollBar,
];

thread_local! {
    /// Where the app panicked in this thread: caught or not, it is a bug.
    static PANIC: RefCell<Option<String>> = const { RefCell::new(None) };
    /// This thread runs sequences.
    static SEQUENCE: Cell<bool> = const { Cell::new(false) };
}

/// Where threads the app works with panicked (rendering, thumbnails, recovery
/// copies): of whichever sequence.
static ELSEWHERE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Where the app panicked since last asked.
fn panicked() -> Option<String> {
    PANIC.take().or_else(|| ELSEWHERE.lock().unwrap().pop())
}

struct Rig {
    harness: Harness<'static, PeektureApp>,
    data: std::path::PathBuf,
    events: Sender<AppEvent>,
    /// The document in each state the histories named.
    states: States,
    /// The state each open capture was in, and which one was shown.
    before: (Vec<(u64, u64)>, Option<u64>),
    /// States found in their file already.
    in_file: Vec<(u64, u64)>,
    /// What could be pressed when last nothing covered the editor.
    seen: Vec<Widget>,
    /// How often each was pressed.
    pressed: HashMap<(Role, String), usize>,
    captures: u8,
    /// Draws what the canvas should show.
    renderer: peekture_render::RenderCache,
}

impl Drop for Rig {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.data).ok();
    }
}

/// A capture is named after the moment it was taken: another one the next time.
fn timeless(name: &str) -> String {
    let digits = |c: char| c.is_ascii_digit();
    if name.matches(digits).count() < 14 {
        return name.into();
    }
    name.replace(digits, "0")
}

fn picture(n: u8) -> RgbaImage {
    RgbaImage::from_fn(200, 150, |x, y| {
        image::Rgba([(x / 2) as u8, n.wrapping_mul(40), (y / 2) as u8, 255])
    })
}

/// Small and always the same: a number typed at random asks for no memory of
/// this computer.
fn little_memory() -> Option<MemoryStatus> {
    Some(MemoryStatus {
        available: 60 << 20,
        physical: 60 << 20,
        total: 120 << 20,
    })
}

impl Rig {
    fn new(name: &str) -> Self {
        let data =
            std::env::temp_dir().join(format!("peekture-window-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&data).ok();
        std::fs::create_dir_all(&data).unwrap();
        let paths = Paths {
            root: data.clone(),
            portable: true,
        };
        let (events, received) = channel();
        let mut harness = Harness::builder()
            .with_size(vec2(1100.0, 720.0))
            .build_eframe(|cc| PeektureApp::with_paths(cc, Some(received), Vec::new(), paths));
        let app = harness.state_mut();
        app.disable_native_ui();
        app.set_capture_link(Box::new(|_| Ok(())));
        app.editor_mut().memory = little_memory;
        app.editor_mut().open(Document::new(picture(0)), None);
        let mut rig = Rig {
            harness,
            data,
            events,
            states: States::new(),
            before: (Vec::new(), None),
            in_file: Vec::new(),
            seen: Vec::new(),
            pressed: HashMap::new(),
            captures: 0,
            renderer: peekture_render::RenderCache::new(),
        };
        rig.capture();
        rig.steps(4);
        rig.before = rig.now();
        rig
    }

    fn capture(&mut self) {
        self.captures += 1;
        let paths = Paths {
            root: self.data.clone(),
            portable: true,
        };
        let inbox = Inbox::new(paths.inbox_dir());
        inbox
            .put(&picture(self.captures), &Meta::default())
            .unwrap();
        self.events.send(AppEvent::Captured).unwrap();
    }

    fn steps(&mut self, n: usize) {
        for _ in 0..n {
            self.harness.step();
        }
    }

    fn ed(&mut self) -> &mut Editor {
        self.harness.state_mut().editor_mut()
    }

    fn event(&mut self, e: Event) {
        self.harness.input_mut().events.push(e);
    }

    fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool, modifiers: Modifiers) {
        self.event(Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        });
    }

    fn size(&self) -> Vec2 {
        self.harness.ctx.content_rect().size()
    }

    /// Everything in the window that can be pressed, and where.
    fn widgets(&self) -> Vec<(Widget, Pos2)> {
        let window = egui::Rect::from_min_size(Pos2::ZERO, self.size());
        let mut found: Vec<(Widget, Pos2)> = Vec::new();
        for n in self.harness.query_all_by(|_| true) {
            let n = n.accesskit_node();
            let (role, Some(b)) = (n.role(), n.bounding_box()) else {
                continue;
            };
            let at = pos2((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0);
            if PASSIVE.contains(&role) || n.is_disabled() || !window.contains(at) {
                continue;
            }
            let name = timeless(&n.label().unwrap_or_default());
            if role == Role::Unknown && name.is_empty() {
                continue;
            }
            let same = |w: &Widget| w.0 == role && w.1 == name;
            let nth = found.iter().filter(|(w, _)| same(w)).count();
            found.push((Widget(role, name, nth), at));
        }
        found
    }

    fn find(&self, w: &Widget) -> Option<Pos2> {
        self.widgets()
            .into_iter()
            .find(|(x, _)| x == w)
            .map(|w| w.1)
    }

    fn canvas(&self) -> Option<egui::Rect> {
        // Not a button of that name.
        let b = self
            .harness
            .query_all_by_label("Canvas")
            .filter_map(|n| n.accesskit_node().bounding_box())
            .max_by(|a, b| a.area().total_cmp(&b.area()))?;
        Some(egui::Rect::from_min_max(
            pos2(b.x0 as f32, b.y0 as f32),
            pos2(b.x1 as f32, b.y1 as f32),
        ))
    }

    /// Something to do next, among what is there now.
    fn next(&mut self, r: &mut Rng) -> Act {
        let all: Vec<Widget> = self.widgets().into_iter().map(|w| w.0).collect();
        // Mostly what is new: in the menu or the dialog open, if one is.
        let new: Vec<Widget> = all
            .iter()
            .filter(|w| !self.seen.contains(w))
            .cloned()
            .collect();
        let covered = self.ed().covered;
        if !covered {
            self.seen.clone_from(&all);
        }
        let from = if new.is_empty() || r.one_in(5) {
            &all
        } else {
            &new
        };
        if self.ed().text_edit.is_some() && r.one_in(3) {
            return Act::Type(r.pick(TEXTS));
        }
        let pressed = &mut self.pressed;
        let mut widget = |r: &mut Rng| {
            // Each name as often, however many there are of it.
            let mut names: Vec<_> = Vec::new();
            for w in from {
                if !names.contains(&(w.0, &w.1)) {
                    names.push((w.0, &w.1));
                }
            }
            // Of a few, the one pressed least: a dialog has little that is
            // new, the window under it much that is not.
            let some: Vec<_> = (0..4).map(|_| r.below(names.len())).collect();
            let often = |i: &usize| {
                let (role, name) = *names.get(*i)?;
                pressed.get(&(role, name.clone())).copied()
            };
            let name = names.get(*some.iter().min_by_key(|i| often(i))?)?;
            *pressed.entry((name.0, name.1.clone())).or_default() += 1;
            let same: Vec<_> = from.iter().filter(|w| (w.0, &w.1) == *name).collect();
            Some(same[r.below(same.len())].clone())
        };
        let size = self.harness.ctx.content_rect().size();
        let share = |r: &mut Rng| r.below(100) as f32 / 100.0;
        match r.below(32) {
            0..=15 => {
                let Some(w) = widget(r) else {
                    return Act::Key(NONE, Key::Escape);
                };
                let button = if r.one_in(10) {
                    PointerButton::Secondary
                } else {
                    PointerButton::Primary
                };
                if matches!(w.0, Role::SpinButton | Role::TextInput | Role::ComboBox)
                    && !r.one_in(4)
                {
                    let key = r.pick(&[Key::Enter, Key::Tab, Key::Escape]);
                    return Act::Fill(w, r.pick(TEXTS), key);
                }
                let mods = r.pick(&[NONE, NONE, NONE, NONE, NONE, CTRL, Modifiers::SHIFT]);
                Act::Click(w, button, mods, if r.one_in(10) { 2 } else { 1 })
            }
            16 | 17 => {
                let by = vec2(r.below(200) as f32 - 100.0, r.below(100) as f32 - 50.0);
                Act::Drag(widget(r), Vec2::ZERO, by)
            }
            18..=20 => {
                let from = vec2(0.3 + share(r) * 0.4, 0.3 + share(r) * 0.4);
                let by = vec2(r.below(160) as f32 - 80.0, r.below(120) as f32 - 60.0);
                Act::Drag(None, from, by)
            }
            21..=24 => {
                let (mods, key) = r.pick(KEYS);
                Act::Key(mods, key)
            }
            25 => Act::Type(r.pick(TEXTS)),
            26 | 30 | 31 if covered => Act::Key(NONE, Key::Enter),
            26 | 30 | 31 if r.one_in(5) => Act::Tool(r.pick(TOOLS)),
            // As from a menu, which has no commands of its own.
            26 | 30 | 31 => {
                let all = peekture_ui::catalogue();
                Act::Menu(all[r.below(all.len())].id)
            }
            27 => Act::Clipboard(match r.below(3) {
                0 => Event::Copy,
                1 => Event::Cut,
                _ => Event::Paste("42".into()),
            }),
            28 if r.one_in(3) => Act::Size(r.pick(&[
                vec2(1100.0, 720.0),
                vec2(640.0, 400.0),
                vec2(400.0, 260.0),
                vec2(1600.0, 1000.0),
            ])),
            28 => {
                let at = pos2(share(r) * size.x, share(r) * size.y);
                Act::Wheel(at, r.pick(&[-120.0, 120.0]))
            }
            _ => Act::Capture,
        }
    }

    fn act(&mut self, a: &Act) {
        match a {
            Act::Click(w, button, mods, times) => {
                let Some(at) = self.find(w) else { return };
                self.event(Event::ModifiersChanged(*mods));
                self.event(Event::PointerMoved(at));
                self.steps(1);
                for _ in 0..*times {
                    self.button(at, *button, true, *mods);
                    self.steps(1);
                    self.button(at, *button, false, *mods);
                    self.steps(1);
                }
                self.event(Event::ModifiersChanged(NONE));
            }
            Act::Drag(w, from, by) => {
                let at = match w {
                    Some(w) => self.find(w),
                    None => self.canvas().map(|c| c.min + *from * c.size()),
                };
                let Some(at) = at else { return };
                self.event(Event::PointerMoved(at));
                self.steps(1);
                self.button(at, PointerButton::Primary, true, NONE);
                self.steps(1);
                for part in [0.3, 0.7, 1.0] {
                    self.event(Event::PointerMoved(at + *by * part));
                    self.steps(1);
                }
                self.button(at + *by, PointerButton::Primary, false, NONE);
            }
            Act::Key(modifiers, key) => {
                self.event(Event::ModifiersChanged(*modifiers));
                for pressed in [true, false] {
                    self.event(Event::Key {
                        key: *key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: *modifiers,
                    });
                    self.steps(1);
                }
                self.event(Event::ModifiersChanged(NONE));
            }
            Act::Type(text) => self.event(Event::Text((*text).into())),
            Act::Fill(w, text, key) => {
                if self.find(w).is_none() {
                    return;
                }
                self.act(&Act::Click(w.clone(), PointerButton::Primary, NONE, 1));
                self.act(&Act::Key(CTRL, Key::A));
                self.act(&Act::Type(text));
                self.act(&Act::Key(NONE, *key));
            }
            Act::Tool(t) => self.ed().set_tool(*t),
            Act::Menu(id) => {
                let ctx = self.harness.ctx.clone();
                self.harness.state_mut().invoke(&ctx, id);
            }
            Act::Clipboard(e) => self.event(e.clone()),
            Act::Wheel(at, by) => {
                self.event(Event::PointerMoved(*at));
                self.steps(1);
                self.event(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, *by),
                    phase: egui::TouchPhase::Move,
                    modifiers: NONE,
                });
            }
            Act::Size(size) => {
                self.harness.set_size(*size);
            }
            Act::Capture => self.capture(),
        }
        self.steps(3);
    }

    /// The state of each open capture, and the one shown.
    fn now(&mut self) -> (Vec<(u64, u64)>, Option<u64>) {
        let ed = self.ed();
        let states = ed.tabs.iter().map(|t| (t.id, t.history.state()));
        (states.collect(), ed.tab().map(|t| t.id))
    }

    /// What must hold after every input.
    fn check(&mut self) -> Result<(), String> {
        if let Some(at) = panicked() {
            return Err(format!("a panic at {at}"));
        }
        let now = self.now();
        let (before, shown) = std::mem::replace(&mut self.before, now.clone());
        for (id, state) in &before {
            let hidden = shown != Some(*id) && now.1 != Some(*id);
            if hidden && now.0.iter().any(|(i, s)| i == id && s != state) {
                return Err("a capture changed that was not shown".into());
            }
        }
        let canvas = self.canvas().is_some();
        let ed = self.harness.state_mut().editor_mut();
        if !matches!(ed.drag, Drag::None) {
            return Err("a drag is still held".into());
        }
        let selected = ed.selection();
        if let Some(t) = ed.tab()
            && let Some(id) = selected.iter().find(|id| t.doc.get(**id).is_none())
        {
            return Err(format!("object {id} is selected and gone"));
        }
        let busy = ed.edit_in_progress() || ed.selecting.polygon_open();
        if canvas
            && !busy
            && !ed.cache.pixels.is_empty()
            && ed.cache.live.is_none()
            && let Some(t) = ed.tab()
        {
            let options = peekture_render::RenderOptions::default();
            let export = self.renderer.render_display(&t.doc, &options);
            if ed.cache.pixels.bytes() != export.data.as_slice() {
                return Err("the canvas shows something else".into());
            }
        }
        for t in ed.tabs.iter().filter(|t| t.unsaved()) {
            // Saved again, it is written again.
            self.in_file.retain(|(id, _)| *id != t.id);
        }
        for t in &ed.tabs {
            if busy && now.1 == Some(t.id) {
                continue;
            }
            let state = (t.id, t.history.state());
            match self.states.get(&state) {
                Some(was) if !same(was, &t.doc) => {
                    let how = differs(was, &t.doc);
                    return Err(format!("changed without an undo step: {how}"));
                }
                Some(_) => {}
                None => drop(self.states.insert(state, t.doc.clone())),
            }
            if let Some(path) = &t.path
                && !t.unsaved()
                && !self.in_file.contains(&state)
            {
                let file = peekture_io::open(path)
                    .map_err(|e| format!("a saved capture does not open: {e}"))?;
                if !same(&file, &t.doc) {
                    let how = differs(&file, &t.doc);
                    return Err(format!("not marked unsaved, but its file differs: {how}"));
                }
                self.in_file.push(state);
            }
        }
        Ok(())
    }

    /// What must hold at the end.
    fn check_all(&mut self) -> Result<(), String> {
        for _ in 0..8 {
            self.act(&Act::Key(NONE, Key::Escape));
            self.check()?;
        }
        self.ed().finish_interactions();
        self.steps(3);
        self.check()?;
        self.comes_to_rest()?;
        let states = std::mem::take(&mut self.states);
        for t in &self.ed().tabs {
            fuzz::check_history(t.id, &t.doc, &t.history, &states)?;
        }

        let paths = Paths {
            root: self.data.join("again"),
            portable: true,
        };
        let settings = self.harness.state_mut().settings_mut();
        settings.save_as(&paths, Owner::Editor);
        let value = |s: &Settings| serde_json::to_value(s).unwrap();
        let (was, is) = (value(settings), value(&Settings::load(&paths)));
        for (key, v) in was.as_object().unwrap() {
            if !peekture_ui::settings::CAPTURE_KEYS.contains(&key.as_str()) && is[key] != *v {
                return Err(format!(
                    "the setting “{key}” loads as another: {v} / {}",
                    is[key]
                ));
            }
        }

        // Nothing is stuck: a new image, and a shape drawn on it.
        self.harness.set_size(vec2(1100.0, 720.0));
        self.steps(2);
        self.capture();
        self.steps(4);
        let n = self.ed().doc().ok_or("no capture is shown")?.objects.len();
        self.ed().set_tool(Tool::Shape);
        self.steps(2);
        self.act(&Act::Drag(None, vec2(0.45, 0.45), vec2(40.0, 30.0)));
        self.check()?;
        if self.ed().doc().ok_or("no capture is shown")?.objects.len() != n + 1 {
            return Err("nothing can be drawn any more".into());
        }
        Ok(())
    }

    /// At rest nothing is drawn again and again: it would keep the processor
    /// busy. The tick of a copy and thumbnails take a moment.
    fn comes_to_rest(&mut self) -> Result<(), String> {
        let since = std::time::Instant::now();
        loop {
            self.steps(1);
            let mut windows = self.harness.output().viewport_output.values();
            // Text recognition is held back in tests: its bar runs on.
            let waits = Queryable::query_all_by_role(&self.harness, Role::ProgressIndicator);
            if windows.all(|w| !w.repaint_delay.is_zero()) || waits.count() > 0 {
                return Ok(());
            }
            if since.elapsed().as_secs() > 30 {
                let why = self.harness.ctx.repaint_causes();
                return Err(format!("never comes to rest: {why:?}"));
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Does `a` and checks: why it fails, if it does.
    fn try_act(&mut self, a: &Act) -> Option<String> {
        self.guarded(|rig| {
            rig.act(a);
            rig.check()
        })
    }

    fn guarded(&mut self, f: impl FnOnce(&mut Self) -> Result<(), String>) -> Option<String> {
        panicked();
        match catch_unwind(AssertUnwindSafe(|| f(self))) {
            Ok(r) => r.err(),
            Err(_) => Some(format!("a panic at {}", panicked().unwrap_or_default())),
        }
    }
}

/// Why the inputs fail, if they do, and after how many.
fn run(name: &str, acts: &[Act]) -> Option<(usize, String)> {
    let mut rig = Rig::new(name);
    for (i, a) in acts.iter().enumerate() {
        if let Some(e) = rig.try_act(a) {
            return Some((i + 1, e));
        }
    }
    rig.guarded(Rig::check_all).map(|e| (acts.len(), e))
}

/// Inputs until one fails, or `n` of them, and why they do.
fn explore(name: &str, r: &mut Rng, n: usize) -> (Vec<Act>, Option<String>) {
    let mut rig = Rig::new(name);
    let mut acts = Vec::new();
    for _ in 0..n {
        let mut next = None;
        if let Some(e) = rig.guarded(|rig| {
            next = Some(rig.next(r));
            Ok(())
        }) {
            return (acts, Some(e));
        }
        let Some(a) = next else { continue };
        acts.push(a.clone());
        if let Some(e) = rig.try_act(&a) {
            return (acts, Some(e));
        }
    }
    let why = rig.guarded(Rig::check_all);
    (acts, why)
}

/// The test, and so its thread.
const TEST: &str = "random_input_in_the_window_keeps_its_invariants";

#[test]
fn random_input_in_the_window_keeps_its_invariants() {
    let said = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let at = info.location().map(ToString::to_string).unwrap_or_default();
        if SEQUENCE.get() {
            PANIC.set(Some(at));
        } else if std::thread::current().name() == Some(TEST) {
            said(info);
        } else {
            ELSEWHERE.lock().unwrap().push(at);
        }
    }));
    let length = std::env::var("PEEKTURE_FUZZ_LENGTH")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(80);
    fuzz::each_seed(8, |seed, r| {
        SEQUENCE.set(true);
        let name = seed.to_string();
        let (acts, why) = explore(&name, r, length);
        let why = why?;
        let (acts, why) = match run(&name, &acts) {
            // Each run of it waits long.
            Some((_, e)) if e.starts_with("never") => (acts, e),
            Some((_, e)) => fuzz::fewest(acts, e, |acts: &[Act]| run(&name, acts)),
            None => (acts, format!("{why} (not every time)")),
        };
        Some(fuzz::report(&acts, &why))
    });
}
