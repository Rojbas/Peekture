//! The Editor: open captures ("tabs" shown in the Recent Captures tray),
//! the active tool, selection and in-progress interactions.

pub mod canvas;
pub mod panels;
pub mod toolbar;
pub mod tray;

use egui::{Context, TextureHandle, TextureOptions, Vec2};
use snapcraft_doc::{Document, HandleId, Object, ObjectKind, Pt, Rect, Style};
use snapcraft_engine::{History, Tool};
use std::path::PathBuf;
use std::time::Instant;

/// Zoom / pan of one tab.
#[derive(Clone, Copy, Debug)]
pub struct ViewState {
    /// 1.0 = one image pixel per physical screen pixel.
    pub zoom: f32,
    pub pan: Vec2,
    /// Re-fit to the window on next frame.
    pub fit_pending: bool,
}

impl Default for ViewState {
    fn default() -> Self {
        Self { zoom: 1.0, pan: Vec2::ZERO, fit_pending: true }
    }
}

pub struct Tab {
    pub doc: Document,
    pub history: History,
    /// File backing this tab (library `.snapcraft` or a user file).
    pub path: Option<PathBuf>,
    pub dirty: bool,
    /// Bumped on every change; drives re-rendering and thumbnails.
    pub version: u64,
    pub thumb: Option<(u64, TextureHandle)>,
    pub view: ViewState,
}

impl Tab {
    pub fn new(doc: Document, path: Option<PathBuf>) -> Self {
        Self {
            doc,
            history: History::default(),
            path,
            dirty: false,
            version: 1,
            thumb: None,
            view: ViewState::default(),
        }
    }

    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .or_else(|| self.doc.meta.source.clone())
            .unwrap_or_else(|| "Untitled".into())
    }
}

/// An interaction in progress on the canvas.
pub enum Drag {
    None,
    Create { before: Document, id: u64, start: Pt },
    Move { before: Document, id: u64, last: Pt, moved: bool },
    Handle { before: Document, id: u64, handle: HandleId },
    Stroke { before: Document, id: u64 },
    Erase { before: Document, last: Pt },
    Crop { start: Pt },
    CropHandle { handle: snapcraft_doc::Handle },
    CutOut { start: Pt, cur: Pt },
    Marquee { start: Pt, cur: Pt },
    Pan,
}

pub struct TextEditState {
    pub id: u64,
    pub before: Document,
    pub buffer: String,
    pub focus_requested: bool,
}

/// Rendered canvas texture and the key it was rendered for.
pub struct CanvasCache {
    pub tex: Option<TextureHandle>,
    pub key: Option<(usize, u64, Option<u64>)>,
    /// Document origin inside the rendered image (effects can add margins).
    pub origin: Pt,
    pub size: [usize; 2],
    pub checker: Option<TextureHandle>,
}

pub struct Editor {
    pub tabs: Vec<Tab>,
    pub active: Option<usize>,
    pub tool: Tool,
    pub selected: Option<u64>,
    pub drag: Drag,
    pub text_edit: Option<TextEditState>,
    pub crop: Option<Rect>,
    pub cut_vertical: bool,
    pub clipboard_object: Option<Object>,
    pub cache: CanvasCache,
    /// Snapshot taken when a continuous style edit (slider drag) began.
    pub style_edit_before: Option<Document>,
    pub status: Option<(String, Instant)>,
    pub swatches: std::collections::HashMap<Tool, (u64, Vec<TextureHandle>)>,
    pub font_families: Vec<String>,
    /// Screen pixels per point, updated by the canvas each frame.
    pub ppp: f32,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            active: None,
            tool: Tool::Arrow,
            selected: None,
            drag: Drag::None,
            text_edit: None,
            crop: None,
            cut_vertical: false,
            clipboard_object: None,
            cache: CanvasCache { tex: None, key: None, origin: Pt::ZERO, size: [0, 0], checker: None },
            style_edit_before: None,
            status: None,
            swatches: Default::default(),
            font_families: Vec::new(),
            ppp: 1.0,
        }
    }
}

impl Editor {
    pub fn tab(&self) -> Option<&Tab> {
        self.active.and_then(|i| self.tabs.get(i))
    }

    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.active.and_then(|i| self.tabs.get_mut(i))
    }

    pub fn doc(&self) -> Option<&Document> {
        self.tab().map(|t| &t.doc)
    }

    pub fn set_status(&mut self, s: impl Into<String>) {
        self.status = Some((s.into(), Instant::now()));
    }

    /// Open a document in a new tab and make it active.
    pub fn open(&mut self, doc: Document, path: Option<PathBuf>) -> usize {
        self.finish_interactions();
        self.tabs.push(Tab::new(doc, path));
        let i = self.tabs.len() - 1;
        self.active = Some(i);
        self.selected = None;
        self.crop = None;
        i
    }

    pub fn activate(&mut self, i: usize) {
        if i < self.tabs.len() && self.active != Some(i) {
            self.finish_interactions();
            self.active = Some(i);
            self.selected = None;
            self.crop = None;
        }
    }

    /// Close tab `i` and return it so the caller can persist it.
    pub fn close(&mut self, i: usize) -> Option<Tab> {
        if i >= self.tabs.len() {
            return None;
        }
        self.finish_interactions();
        let tab = self.tabs.remove(i);
        self.active = if self.tabs.is_empty() {
            None
        } else {
            Some(self.active.unwrap_or(0).min(self.tabs.len() - 1))
        };
        self.selected = None;
        self.cache.key = None;
        Some(tab)
    }

    /// Apply an undoable edit to the active document.
    pub fn edit(&mut self, label: &str, f: impl FnOnce(&mut Document)) {
        if let Some(t) = self.tab_mut() {
            let before = t.doc.clone();
            f(&mut t.doc);
            t.history.push(label, before);
            t.version += 1;
            t.dirty = true;
        }
        self.auto_fit_canvas();
    }

    /// Record an edit whose changes were already applied live.
    pub fn commit(&mut self, label: &str, before: Document) {
        if let Some(t) = self.tab_mut() {
            t.history.push(label, before);
            t.version += 1;
            t.dirty = true;
        }
        self.auto_fit_canvas();
    }

    /// Grow the canvas when annotations stick out of it, keeping the view steady.
    fn auto_fit_canvas(&mut self) {
        let ppp = self.ppp.max(0.1);
        let Some(t) = self.tab_mut() else { return };
        if let Some((l, top, r, b)) = snapcraft_engine::ops::fit_canvas_to_objects(&mut t.doc) {
            let s = t.view.zoom / ppp;
            t.view.pan += Vec2::new((r - l) as f32, (b - top) as f32) * 0.5 * s;
            t.version += 1;
        }
    }

    /// Mark the active document changed without a history entry (live preview).
    pub fn touch(&mut self) {
        if let Some(t) = self.tab_mut() {
            t.version += 1;
        }
    }

    pub fn undo(&mut self) {
        self.finish_interactions();
        if let Some(t) = self.tab_mut() {
            if let Some(l) = t.history.undo(&mut t.doc) {
                t.version += 1;
                t.dirty = true;
                self.selected = None;
                self.set_status(format!("Undo {l}"));
            }
        }
    }

    pub fn redo(&mut self) {
        self.finish_interactions();
        if let Some(t) = self.tab_mut() {
            if let Some(l) = t.history.redo(&mut t.doc) {
                t.version += 1;
                t.dirty = true;
                self.selected = None;
                self.set_status(format!("Redo {l}"));
            }
        }
    }

    /// Commit text editing and abandon half-done drags.
    pub fn finish_interactions(&mut self) {
        self.commit_text_edit();
        if let Drag::Create { before, .. }
        | Drag::Move { before, .. }
        | Drag::Handle { before, .. }
        | Drag::Stroke { before, .. }
        | Drag::Erase { before, .. } = std::mem::replace(&mut self.drag, Drag::None)
        {
            self.commit("Edit", before);
        }
    }

    pub fn begin_text_edit(&mut self, id: u64) {
        self.commit_text_edit();
        let Some(t) = self.tab() else { return };
        let Some(text) = t.doc.get(id).and_then(|o| o.text()).map(str::to_owned) else { return };
        let before = t.doc.clone();
        self.selected = Some(id);
        self.text_edit = Some(TextEditState { id, before, buffer: text, focus_requested: false });
        self.touch();
    }

    pub fn commit_text_edit(&mut self) {
        let Some(te) = self.text_edit.take() else { return };
        let Some(tab) = self.tab_mut() else { return };
        let Some(obj) = tab.doc.get_mut(te.id) else { return };
        let changed = obj.text() != Some(te.buffer.as_str());
        if let Some(t) = obj.text_mut() {
            *t = te.buffer.clone();
        }
        grow_text_box(obj);
        let empty = te.buffer.trim().is_empty();
        if empty && matches!(obj.kind, ObjectKind::Text { .. }) {
            tab.doc.remove(te.id);
            self.selected = None;
        }
        // The "Add Text" entry may already hold `before`; only record real changes.
        if changed || empty {
            self.commit("Edit Text", te.before);
        } else {
            self.touch();
        }
    }

    pub fn delete_selected(&mut self) {
        if let Some(id) = self.selected.take() {
            self.edit("Delete", |d| {
                d.remove(id);
            });
        }
    }

    pub fn selected_object(&self) -> Option<&Object> {
        let id = self.selected?;
        self.doc()?.get(id)
    }

    /// The style the properties panel edits: the selected object's, or the tool's.
    pub fn target_tool(&self) -> Tool {
        match self.selected_object().map(|o| &o.kind) {
            Some(k) => tool_for_kind(k).unwrap_or(self.tool),
            None => self.tool,
        }
    }

    pub fn copy_selected(&mut self) -> bool {
        if let Some(o) = self.selected_object().cloned() {
            self.clipboard_object = Some(o);
            return true;
        }
        false
    }

    pub fn paste_object(&mut self) -> bool {
        let Some(mut o) = self.clipboard_object.clone() else { return false };
        let mut new_id = None;
        self.edit("Paste", |d| {
            o.translate(Pt::new(16.0, 16.0));
            let id = d.add(o.kind.clone(), o.style.clone());
            new_id = Some(id);
        });
        self.clipboard_object.as_mut().map(|c| c.translate(Pt::new(16.0, 16.0)));
        self.selected = new_id;
        true
    }

    pub fn duplicate_selected(&mut self) {
        if self.copy_selected() {
            self.paste_object();
        }
    }
}

/// Tool that creates objects of this kind (for the properties panel).
pub fn tool_for_kind(k: &ObjectKind) -> Option<Tool> {
    Some(match k {
        ObjectKind::Arrow { .. } => Tool::Arrow,
        ObjectKind::Line { .. } => Tool::Line,
        ObjectKind::Shape { .. } => Tool::Shape,
        ObjectKind::Text { .. } => Tool::Text,
        ObjectKind::Callout { .. } => Tool::Callout,
        ObjectKind::Step { .. } => Tool::Step,
        ObjectKind::Stamp { .. } => Tool::Stamp,
        ObjectKind::Pen { .. } => Tool::Pen,
        ObjectKind::Highlight { .. } => Tool::Highlight,
        ObjectKind::Blur { .. } => Tool::Blur,
        ObjectKind::Spotlight { .. } => Tool::Spotlight,
        ObjectKind::Magnify { .. } => Tool::Magnify,
        ObjectKind::Image { .. } => return None,
    })
}

/// Make a Text box tall enough for its text.
pub fn grow_text_box(obj: &mut Object) {
    let style = obj.style.clone();
    if let ObjectKind::Text { rect, text } = &mut obj.kind {
        let r = rect.normalized();
        let (_, h) = snapcraft_render::measure_text(text, &style, Some((r.width() - 8.0).max(10.0)));
        if h + 8.0 > r.height() {
            *rect = Rect::new(r.min, Pt::new(r.max.x, r.min.y + h + 10.0));
        }
    }
}

/// Default size for click-to-create objects.
pub fn default_rect(kind_tool: Tool, at: Pt, style: &Style) -> Rect {
    match kind_tool {
        Tool::Text => {
            let w = (style.font_size * 10.0).max(160.0);
            Rect::from_xywh(at.x, at.y, w, style.font_size * 1.6 + 10.0)
        }
        Tool::Callout => Rect::from_xywh(at.x, at.y - 100.0, 200.0, 80.0),
        Tool::Stamp => Rect::from_center(at, 32.0, 32.0),
        _ => Rect::from_center(at, 50.0, 35.0),
    }
}

/// Load an image into a texture.
pub fn to_texture(ctx: &Context, name: &str, img: &image::RgbaImage, opts: TextureOptions) -> TextureHandle {
    let ci = egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    );
    ctx.load_texture(name, ci, opts)
}
