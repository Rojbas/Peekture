// Test code: unwrap and panic are how a test fails.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! Random mouse and keyboard input on the canvas: drags with every tool, over
//! and beside what is there, with and without keys held, clicks, shortcuts,
//! undo and redo. Whatever the hand does, nothing panics, no drag stays held
//! after the button is let go, every change is an undo step, every undo step
//! changes something, undo and redo walk through the same states, the canvas
//! shows what an export would, and the file opens again.
//!
//! A failure prints the fewest inputs that still show it. `PEEKTURE_FUZZ=200`
//! runs that many sequences instead of the few of `ci`, `PEEKTURE_FUZZ_FROM=7`
//! starts at that seed.

use egui::{Event, Key, Modifiers, PointerButton};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use peekture_doc::{Document, Pt, RgbaImage, ShapeKind};
use peekture_engine::Tool;
use peekture_ui::editor::{Drag, Editor};
use peekture_ui::{Paths, PeektureApp};
use serde_json::json;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// xorshift64*: deterministic, so a failure names a seed that reproduces it.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 16) as usize % n.max(1)
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
    /// A place on the image, or a little outside.
    fn place(&mut self) -> Place {
        Place::At(self.below(460) as f32 - 30.0, self.below(360) as f32 - 30.0)
    }
}

/// Where the pointer goes, in the document.
#[derive(Clone, Copy, Debug)]
enum Place {
    At(f32, f32),
    /// The n-th object (counted round), at this share of its box: 0 and 1 are
    /// its edges, where its handles are.
    On(usize, f32, f32),
    /// This far from where the drag began.
    By(f32, f32),
}

#[derive(Clone, Copy, Debug)]
enum Meanwhile {
    Key(Modifiers, Key),
    Wheel(Modifiers, f32),
    /// The middle button, which pans.
    Middle,
}

#[derive(Clone, Debug)]
enum Act {
    Tool(Tool),
    Drag {
        from: Place,
        to: Vec<Place>,
        mods: Modifiers,
        /// Pressed or turned half way.
        meanwhile: Option<Meanwhile>,
        /// All of it within one frame, as on a slow computer.
        at_once: bool,
        /// Let go and pressed again, there, within one frame: a second drag.
        again: Option<Place>,
    },
    Click(Place, Modifiers, usize),
    Key(Modifiers, Key),
    Type(&'static str),
    /// Zooms with Ctrl, scrolls without.
    Wheel(Modifiers, f32),
    /// Another look of a tool that changes how it is drawn.
    Look(usize),
    Command(&'static str),
}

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

const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};
const CTRL_SHIFT: Modifiers = Modifiers {
    shift: true,
    ..CTRL
};
const HELD: &[Modifiers] = &[
    Modifiers::NONE,
    Modifiers::NONE,
    Modifiers::NONE,
    Modifiers::SHIFT,
    CTRL,
    CTRL_SHIFT,
    Modifiers::ALT,
];

const KEYS: &[(Modifiers, Key)] = &[
    (Modifiers::NONE, Key::Delete),
    (Modifiers::NONE, Key::Escape),
    (Modifiers::NONE, Key::Enter),
    (Modifiers::NONE, Key::Backspace),
    (Modifiers::NONE, Key::ArrowLeft),
    (Modifiers::SHIFT, Key::ArrowDown),
    (CTRL, Key::Z),
    (CTRL, Key::Z),
    (CTRL, Key::Y),
    (CTRL, Key::A),
    (CTRL, Key::D),
];

fn wheel(r: &mut Rng) -> (Modifiers, f32) {
    (r.pick(&[Modifiers::NONE, CTRL]), r.pick(&[-60.0, 60.0]))
}

fn from_again(r: &mut Rng) -> Place {
    if r.one_in(2) {
        r.place()
    } else {
        Place::On(r.below(8), 0.5, 0.0)
    }
}

fn act(r: &mut Rng) -> Act {
    let on = |r: &mut Rng| {
        let share = |r: &mut Rng| r.pick(&[0.0, 0.0, 0.5, 1.0, 1.0, 0.3]);
        Place::On(r.below(8), share(r), share(r))
    };
    let from = |r: &mut Rng| if r.one_in(3) { r.place() } else { on(r) };
    match r.below(20) {
        0..=3 => Act::Tool(r.pick(TOOLS)),
        4..=10 => {
            let from = from(r);
            let to = (0..=r.below(4))
                .map(|_| {
                    if r.one_in(3) {
                        r.place()
                    } else {
                        let by = |r: &mut Rng| r.pick(&[0.0, 1.0, -3.0, 20.0, -20.0, 75.0, -90.0]);
                        Place::By(by(r), by(r))
                    }
                })
                .collect();
            let mut to: Vec<Place> = to;
            if r.one_in(6) {
                to.push(Place::By(0.0, 0.0));
            }
            let mods = r.pick(HELD);
            let meanwhile = match r.below(12) {
                0 => {
                    let (mods, key) = r.pick(KEYS);
                    Some(Meanwhile::Key(mods, key))
                }
                1 => {
                    let (mods, by) = wheel(r);
                    Some(Meanwhile::Wheel(mods, by))
                }
                2 => Some(Meanwhile::Middle),
                _ => None,
            };
            Act::Drag {
                from,
                to,
                mods,
                meanwhile,
                at_once: r.one_in(8),
                again: r.one_in(8).then(|| from_again(r)),
            }
        }
        11 | 12 => {
            let at = from(r);
            Act::Click(at, r.pick(HELD), r.pick(&[1, 1, 1, 2]))
        }
        13..=15 => {
            let (mods, key) = r.pick(KEYS);
            Act::Key(mods, key)
        }
        16 => Act::Type(r.pick(&["a", "Hello", "Grüße ✓\n"])),
        17 => {
            let (mods, by) = wheel(r);
            Act::Wheel(mods, by)
        }
        18 => Act::Look(r.below(8)),
        _ => Act::Command(r.pick(&[
            "edit.undo",
            "edit.redo",
            "image.rotate",
            "image.flatten",
            "image.trim",
            "object.bringToFront",
        ])),
    }
}

struct Rig {
    harness: Harness<'static, PeektureApp>,
    data: std::path::PathBuf,
    /// Before a drag there and back with the Move tool.
    was: Option<(u64, Document)>,
    /// The document in each state its history named.
    states: HashMap<(u64, u64), Document>,
    /// Draws what the canvas should show.
    renderer: peekture_render::RenderCache,
}

impl Drop for Rig {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.data).ok();
    }
}

/// The same to the user: the pixels, and what is drawn over them.
fn same(a: &Document, b: &Document) -> bool {
    (std::sync::Arc::ptr_eq(&a.base, &b.base) || a.base == b.base)
        && a.objects == b.objects
        && a.effects == b.effects
        && a.corner_radius == b.corner_radius
        && a.canvas_color == b.canvas_color
        // The image within a canvas that grew: where it shrinks back to.
        && a.original == b.original
}

fn differs(a: &Document, b: &Document) -> String {
    if a.base.dimensions() != b.base.dimensions() {
        return format!("size {:?} / {:?}", a.base.dimensions(), b.base.dimensions());
    }
    if a.objects != b.objects {
        for (x, y) in a.objects.iter().zip(&b.objects) {
            if x != y {
                let style = if x.style == y.style { "" } else { ", style" };
                return format!("{:?} / {:?}{style}", x.kind, y.kind);
            }
        }
        return format!("{} / {} objects", a.objects.len(), b.objects.len());
    }
    "pixels, effects or colours".into()
}

impl Rig {
    fn new(name: &str) -> Self {
        let data =
            std::env::temp_dir().join(format!("peekture-fuzz-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let paths = Paths {
            root: data.clone(),
            portable: true,
        };
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 640.0))
            .build_eframe(|cc| PeektureApp::with_paths(cc, None, Vec::new(), paths));
        harness.state_mut().disable_native_ui();
        let ed = harness.state_mut().editor_mut();
        // Memory unknown: what is free on this machine decides nothing here.
        ed.memory = || None;
        let picture = RgbaImage::from_fn(400, 300, |x, y| {
            image::Rgba([
                (x / 2) as u8,
                (y / 2) as u8,
                ((x / 16 + y / 16) % 2 * 90) as u8,
                255,
            ])
        });
        ed.open(Document::new(picture), None);
        let mut rig = Rig {
            harness,
            data,
            was: None,
            states: HashMap::new(),
            renderer: peekture_render::RenderCache::new(),
        };
        rig.steps(3);
        rig
    }

    fn steps(&mut self, n: usize) {
        for _ in 0..n {
            self.harness.step();
        }
    }

    fn ed(&mut self) -> &mut Editor {
        self.harness.state_mut().editor_mut()
    }

    fn point(&mut self, p: Place, start: Pt) -> Pt {
        match p {
            Place::At(x, y) => Pt::new(x, y),
            Place::By(x, y) => Pt::new(start.x + x, start.y + y),
            Place::On(n, x, y) => {
                let objects = &self.ed().doc().unwrap().objects;
                let Some(o) = objects.get(n % objects.len().max(1)) else {
                    return Pt::new(100.0 + 200.0 * x, 100.0 + 100.0 * y);
                };
                let b = o.bounds();
                Pt::new(b.min.x + x * b.width(), b.min.y + y * b.height())
            }
        }
    }

    /// Where a document point is on the screen, kept on the canvas.
    fn screen(&mut self, p: Pt) -> Option<egui::Pos2> {
        let canvas = self
            .harness
            .query_all_by_label("Canvas")
            .find_map(|n| n.accesskit_node().bounding_box())?;
        let view = self.ed().tab()?.view.visible?;
        let min = egui::pos2(canvas.x0 as f32, canvas.y0 as f32);
        let max = egui::pos2(canvas.x1 as f32, canvas.y1 as f32);
        let size = max - min;
        let at = min
            + egui::vec2(
                (p.x - view.min.x) / view.width() * size.x,
                (p.y - view.min.y) / view.height() * size.y,
            );
        let area = egui::Rect::from_min_max(min, max).shrink(3.0);
        Some(area.clamp(at))
    }

    /// For the next frame, with whatever else is: the harness's own `event`
    /// gives each a frame of its own.
    fn event(&mut self, e: Event) {
        self.harness.input_mut().events.push(e);
    }

    fn key(&mut self, modifiers: Modifiers, key: Key) {
        for pressed in [true, false] {
            self.event(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            });
        }
    }

    fn hold(&mut self, mods: Modifiers) {
        self.event(Event::ModifiersChanged(mods));
    }

    fn button(&mut self, pos: egui::Pos2, pressed: bool, modifiers: Modifiers) {
        self.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        });
    }

    fn wheel(&mut self, mods: Modifiers, by: f32) {
        self.hold(mods);
        self.event(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, by),
            phase: egui::TouchPhase::Move,
            modifiers: mods,
        });
        self.steps(1);
    }

    fn act(&mut self, a: &Act) {
        let none = Modifiers::NONE;
        match a {
            Act::Tool(t) => self.ed().set_tool(*t),
            Act::Drag {
                from,
                to,
                mods,
                meanwhile,
                at_once,
                again,
            } => {
                let start = self.point(*from, Pt::new(0.0, 0.0));
                let Some(at) = self.screen(start) else { return };
                // Points first: the view may follow the drag.
                let back = matches!(to.last(), Some(Place::By(x, y)) if (*x, *y) == (0.0, 0.0));
                let ed = self.ed();
                self.was = (back && ed.tool == Tool::Move && meanwhile.is_none())
                    .then(|| ed.tab().map(|t| (t.history.state(), t.doc.clone())))
                    .flatten()
                    .filter(|_| again.is_none() && self.ed().text_edit.is_none());
                let mut way = Vec::new();
                for p in to {
                    let p = self.point(*p, start);
                    way.extend(self.screen(p));
                }
                let frame = usize::from(!at_once);
                self.hold(*mods);
                self.event(Event::PointerMoved(at));
                self.steps(1);
                self.button(at, true, *mods);
                self.steps(frame);
                let (mut last, half) = (at, way.len() / 2);
                for (i, p) in way.into_iter().enumerate() {
                    let between = last + (p - last) / 2.0;
                    self.event(Event::PointerMoved(between));
                    self.steps(frame);
                    self.event(Event::PointerMoved(p));
                    self.steps(frame);
                    last = p;
                    match meanwhile {
                        Some(Meanwhile::Key(m, key)) if i == half => {
                            self.hold(*m);
                            self.key(*m, *key);
                            self.steps(frame);
                            self.hold(*mods);
                        }
                        Some(Meanwhile::Wheel(m, by)) if i == half => {
                            self.wheel(*m, *by);
                            self.hold(*mods);
                        }
                        Some(Meanwhile::Middle) if i == half => {
                            for pressed in [true, false] {
                                self.event(Event::PointerButton {
                                    pos: p,
                                    button: PointerButton::Middle,
                                    pressed,
                                    modifiers: *mods,
                                });
                                self.steps(frame);
                            }
                        }
                        _ => {}
                    }
                }
                let second = again.map(|p| self.point(p, start));
                let second = second.and_then(|p| self.screen(p));
                self.button(last, false, *mods);
                if let Some(at) = second {
                    self.event(Event::PointerMoved(at));
                    self.button(at, true, *mods);
                    self.steps(1);
                    for i in 1..=3 {
                        let by = egui::vec2(15.0, 10.0) * i as f32;
                        self.event(Event::PointerMoved(at + by));
                        self.steps(1);
                    }
                    self.button(at + egui::vec2(45.0, 30.0), false, *mods);
                }
                self.steps(1);
                self.hold(none);
            }
            Act::Click(p, mods, times) => {
                let p = self.point(*p, Pt::new(0.0, 0.0));
                let Some(at) = self.screen(p) else { return };
                self.hold(*mods);
                self.event(Event::PointerMoved(at));
                self.steps(1);
                for _ in 0..*times {
                    self.button(at, true, *mods);
                    self.button(at, false, *mods);
                    self.steps(1);
                }
                self.hold(none);
            }
            Act::Key(mods, key) => self.key(*mods, *key),
            Act::Type(text) => {
                if self.ed().text_edit.is_some() {
                    self.event(Event::Text((*text).into()));
                }
            }
            Act::Wheel(mods, by) => {
                self.wheel(*mods, *by);
                self.hold(none);
            }
            Act::Look(n) => {
                let settings = self.harness.state_mut().settings_mut();
                let on = n % 2 == 0;
                let tool = [
                    Tool::Highlight,
                    Tool::Spotlight,
                    Tool::Magnify,
                    Tool::Callout,
                ][n / 2 % 4];
                let mut style = settings.style_for(tool);
                match tool {
                    Tool::Highlight => style.freehand = on,
                    Tool::Callout => style.callout_tails = if on { 2 } else { 1 },
                    _ if on => style.shape = ShapeKind::Ellipse,
                    Tool::Spotlight => style.shape = ShapeKind::Polygon,
                    _ => style.shape = ShapeKind::Rectangle,
                }
                settings.tool_styles.insert(tool, style);
            }
            Act::Command(id) => {
                // Refused with nothing to undo or selected.
                let ctx = self.harness.ctx.clone();
                let app = self.harness.state_mut();
                app.run(&ctx, id, &json!({})).ok();
            }
        }
        self.steps(3);
    }

    /// What must hold after every input.
    fn check(&mut self) -> Result<(), String> {
        if let Some((status, _)) = &self.ed().status
            && status.contains("failed (")
        {
            return Err(format!("a caught panic: {status}"));
        }
        let was = self.was.take();
        let (ed, renderer) = (self.harness.state_mut().editor_mut(), &mut self.renderer);
        if !matches!(ed.drag, Drag::None) {
            return Err("a drag is still held".into());
        }
        let tab = ed.tab().ok_or("the capture is gone")?;
        if let Some((state, doc)) = was
            && (tab.history.state() != state || !same(&doc, &tab.doc))
        {
            return Err(format!("dragged back: {}", differs(&doc, &tab.doc)));
        }
        for o in &tab.doc.objects {
            let b = o.bounds();
            if ![b.min.x, b.min.y, b.max.x, b.max.y]
                .iter()
                .all(|v| v.is_finite())
            {
                return Err(format!("not a place: {:?}", o.kind));
            }
        }
        if let Some(id) = ed.selection().iter().find(|id| tab.doc.get(**id).is_none()) {
            return Err(format!("object {id} is selected and gone"));
        }
        if ed.edit_in_progress() || ed.selecting.polygon_open() {
            return Ok(());
        }
        let (state, doc) = ((tab.id, tab.history.state()), tab.doc.clone());
        if !ed.cache.pixels.is_empty() && ed.cache.live.is_none() {
            let options = peekture_render::RenderOptions::default();
            let shown = renderer.render_display(&doc, &options);
            if ed.cache.pixels.bytes() != shown.data.as_slice() {
                return Err("the canvas shows something else".into());
            }
        }
        match self.states.get(&state) {
            Some(was) if !same(was, &doc) => Err(format!(
                "changed without an undo step: {}",
                differs(was, &doc)
            )),
            Some(_) => Ok(()),
            None => {
                self.states.insert(state, doc);
                Ok(())
            }
        }
    }

    /// What must hold at the end.
    fn check_all(&mut self) -> Result<(), String> {
        self.ed().finish_interactions();
        self.steps(3);
        self.check()?;
        let ed = self.ed();
        let tab = ed.tab().unwrap();
        let (id, end) = (tab.id, tab.doc.clone());

        let bytes = peekture_io::to_bytes(&end).map_err(|e| format!("save: {e}"))?;
        let back = peekture_io::from_bytes(&bytes).map_err(|e| format!("reopen: {e}"))?;
        if !same(&back, &end) {
            return Err(format!("saved as another: {}", differs(&end, &back)));
        }

        let (mut history, mut doc) = (tab.history.clone(), end.clone());
        let mut n = 0;
        while let Some(label) = history.undo(&mut doc)? {
            n += 1;
            let after = if n == 1 {
                &end
            } else {
                &back_to(&history, &doc)?
            };
            if same(after, &doc) {
                return Err(format!("a step that changes nothing: “{label}”"));
            }
            if let Some(was) = self.states.get(&(id, history.state()))
                && !same(was, &doc)
            {
                return Err(format!(
                    "undoing “{label}” gives another state: {}",
                    differs(was, &doc)
                ));
            }
        }
        for _ in 0..n {
            history.redo(&mut doc)?;
        }
        if !same(&end, &doc) {
            return Err(format!("redone to another: {}", differs(&end, &doc)));
        }
        Ok(())
    }
}

/// The state a step just undone led to.
fn back_to(history: &peekture_engine::History, doc: &Document) -> Result<Document, String> {
    let (mut history, mut doc) = (history.clone(), doc.clone());
    history.redo(&mut doc)?;
    Ok(doc)
}

/// Why the inputs fail, if they do, and after how many.
fn run(name: &str, acts: &[Act]) -> Option<(usize, String)> {
    let mut rig = Rig::new(name);
    for (i, a) in acts.iter().enumerate() {
        let done = catch_unwind(AssertUnwindSafe(|| {
            rig.act(a);
            rig.check()
        }));
        match done {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Some((i + 1, e)),
            Err(_) => return Some((i + 1, "a panic".into())),
        }
    }
    match catch_unwind(AssertUnwindSafe(|| rig.check_all())) {
        Ok(Ok(())) => None,
        Ok(Err(e)) => Some((acts.len(), e)),
        Err(_) => Some((acts.len(), "a panic at the end".into())),
    }
}

/// The kind of failure: what stays the same while inputs are left out.
fn sort_of(e: &str) -> &str {
    e.split([':', '“']).next().unwrap_or(e)
}

/// Leaves out inputs as long as it still fails the same way.
fn fewest(name: &str, mut acts: Vec<Act>, mut why: String) -> (Vec<Act>, String) {
    let mut size = acts.len().div_ceil(2);
    loop {
        let mut i = 0;
        while i < acts.len() {
            let mut fewer = acts.clone();
            fewer.drain(i..(i + size).min(acts.len()));
            match run(name, &fewer) {
                Some((n, e)) if sort_of(&e) == sort_of(&why) => {
                    fewer.truncate(n);
                    (acts, why) = (fewer, e);
                }
                _ => i += size,
            }
        }
        if size == 1 {
            break;
        }
        size = size.div_ceil(2);
    }
    // And points of the drags left, and keys held.
    for i in 0..acts.len() {
        let mut k = 0usize;
        loop {
            let mut fewer = acts.clone();
            let Some(Act::Drag {
                to,
                mods,
                meanwhile,
                at_once,
                again,
                ..
            }) = fewer.get_mut(i)
            else {
                break;
            };
            let point = k < to.len();
            match k.checked_sub(to.len()) {
                None => drop(to.remove(k)),
                Some(0) => *mods = Modifiers::NONE,
                Some(1) => *meanwhile = None,
                Some(2) => *at_once = false,
                Some(3) => *again = None,
                Some(_) => break,
            }
            match run(name, &fewer) {
                Some((n, e)) if n == fewer.len() && sort_of(&e) == sort_of(&why) => {
                    (acts, why) = (fewer, e);
                    k += usize::from(!point);
                }
                _ => k += 1,
            }
        }
    }
    (acts, why)
}

#[test]
fn random_input_on_the_canvas_keeps_its_invariants() {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let count = number("PEEKTURE_FUZZ").unwrap_or(8);
    let from = number("PEEKTURE_FUZZ_FROM").unwrap_or(1);
    let next = std::sync::atomic::AtomicU64::new(from);
    let failures = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if seed >= from + count {
                        return;
                    }
                    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
                    let mut acts: Vec<Act> = (0..60).map(|_| act(&mut r)).collect();
                    let name = seed.to_string();
                    if let Some((n, why)) = run(&name, &acts) {
                        acts.truncate(n);
                        let (acts, why) = fewest(&name, acts, why);
                        let mut found = failures.lock().unwrap();
                        let acts: Vec<String> = acts.iter().map(|a| format!("  {a:?}")).collect();
                        found.push(format!("seed {seed}: {why}\n{}", acts.join("\n")));
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
