//! The Editor: open captures ("tabs" shown in the Recent Captures tray),
//! the active tool, selection and in-progress interactions.

pub mod canvas;
pub mod panels;
pub mod props;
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
        Self {
            zoom: 1.0,
            pan: Vec2::ZERO,
            fit_pending: true,
        }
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
    pub thumb_updated: Option<Instant>,
    pub view: ViewState,
    /// Name given with File ▸ Rename to a document without a file.
    pub name: Option<String>,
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
            thumb_updated: None,
            view: ViewState::default(),
            name: None,
        }
    }

    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .or_else(|| self.name.clone())
            .or_else(|| self.doc.meta.source.clone())
            .unwrap_or_else(|| "Untitled".into())
    }
}

/// An interaction in progress on the canvas.
pub enum Drag {
    None,
    /// Mouse pressed with a creation tool; the object appears once dragged.
    Pending {
        before: Document,
        kind: ObjectKind,
        style: Style,
        start: Pt,
        threshold: f32,
    },
    Create {
        before: Document,
        id: u64,
        start: Pt,
    },
    Move {
        before: Document,
        id: u64,
        last: Pt,
        moved: bool,
    },
    Handle {
        before: Document,
        id: u64,
        handle: HandleId,
    },
    /// Moving only a callout's box (its tail tip stays).
    BoxMove {
        before: Document,
        id: u64,
        last: Pt,
    },
    Stroke {
        before: Document,
        id: u64,
    },
    Erase {
        before: Document,
        last: Pt,
    },
    Crop {
        start: Pt,
    },
    CropHandle {
        handle: snapcraft_doc::Handle,
    },
    CutOut {
        start: Pt,
        cur: Pt,
    },
    Marquee {
        start: Pt,
        cur: Pt,
    },
    /// Rubber-band selection of objects (Move tool).
    SelectBox {
        start: Pt,
        cur: Pt,
    },
    Pan,
}

pub struct TextEditState {
    pub id: u64,
    pub before: Document,
    pub buffer: String,
    pub focus_requested: bool,
}

/// One uploaded piece of the canvas image.
pub struct CanvasTile {
    pub tex: TextureHandle,
    /// Where it goes, in full-resolution image pixels: min x, min y, max x, max y.
    pub rect: [f32; 4],
}

/// Rendered canvas image, its textures and the key it was rendered for.
pub struct CanvasCache {
    /// The rendered image at full resolution (premultiplied RGBA, `size`).
    pub pixels: Vec<u8>,
    /// The image at mip `level` (halved `level` times), split into tiles
    /// that fit the GPU's texture size limit.
    pub tiles: Vec<CanvasTile>,
    pub level: Option<u32>,
    pub key: Option<(usize, u64, Option<u64>)>,
    /// Document origin inside the rendered image (effects can add margins).
    pub origin: Pt,
    pub size: [usize; 2],
    pub checker: Option<TextureHandle>,
    /// Per-object layer cache so unchanged annotations are not re-rasterized.
    pub renderer: snapcraft_render::RenderCache,
}

pub struct Editor {
    pub tabs: Vec<Tab>,
    pub active: Option<usize>,
    pub tool: Tool,
    pub selected: Option<u64>,
    /// Additional selected objects (multi-select with Shift/Ctrl or a selection box).
    pub extra: Vec<u64>,
    pub drag: Drag,
    pub text_edit: Option<TextEditState>,
    pub crop: Option<Rect>,
    pub cut_vertical: bool,
    /// Objects copied with Ctrl+C (the whole selection, in stacking order).
    pub clipboard_objects: Vec<Object>,
    pub cache: CanvasCache,
    /// Snapshot taken when a continuous style edit (slider drag) began.
    pub style_edit_before: Option<Document>,
    pub status: Option<(String, Instant)>,
    pub swatches: std::collections::HashMap<Tool, (u64, Vec<TextureHandle>)>,
    pub font_families: Vec<String>,
    /// Screen pixels per point, updated by the canvas each frame.
    pub ppp: f32,
    /// Tool whose style was just changed in Tool Properties: only then does
    /// Quick Styles offer the faded "keep this style" tile.
    pub edited_style_tool: Option<Tool>,
    /// Grab Text / Smart Redact (OCR) state.
    pub ocr: crate::ocr_ui::OcrUi,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            active: None,
            tool: Tool::Arrow,
            selected: None,
            extra: Vec::new(),
            drag: Drag::None,
            text_edit: None,
            crop: None,
            cut_vertical: false,
            clipboard_objects: Vec::new(),
            cache: CanvasCache {
                pixels: Vec::new(),
                tiles: Vec::new(),
                level: None,
                key: None,
                origin: Pt::ZERO,
                size: [0, 0],
                checker: None,
                renderer: Default::default(),
            },
            style_edit_before: None,
            status: None,
            swatches: Default::default(),
            font_families: Vec::new(),
            ppp: 1.0,
            edited_style_tool: None,
            ocr: Default::default(),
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
    pub fn open(&mut self, mut doc: Document, path: Option<PathBuf>) -> usize {
        self.finish_interactions();
        doc.align_to_pixels();
        self.tabs.push(Tab::new(doc, path));
        let i = self.tabs.len() - 1;
        self.active = Some(i);
        self.clear_selection();
        self.crop = None;
        i
    }

    pub fn activate(&mut self, i: usize) {
        if i < self.tabs.len() && self.active != Some(i) {
            self.finish_interactions();
            self.active = Some(i);
            self.clear_selection();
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
        self.clear_selection();
        self.cache.key = None;
        Some(tab)
    }

    /// Apply an undoable edit to the active document.
    pub fn edit(&mut self, label: &str, f: impl FnOnce(&mut Document)) {
        if let Some(t) = self.tab_mut() {
            let before = t.doc.clone();
            f(&mut t.doc);
            t.doc.align_to_pixels();
            t.history.push(label, before);
            t.version += 1;
            t.dirty = true;
        }
        self.auto_fit_canvas();
    }

    /// Record an edit whose changes were already applied live.
    pub fn commit(&mut self, label: &str, before: Document) {
        if let Some(t) = self.tab_mut() {
            t.doc.align_to_pixels();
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
                self.clear_selection();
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
                self.clear_selection();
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
        | Drag::Erase { before, .. }
        | Drag::BoxMove { before, .. } = std::mem::replace(&mut self.drag, Drag::None)
        {
            self.commit("Edit", before);
        }
    }

    pub fn begin_text_edit(&mut self, id: u64) {
        self.commit_text_edit();
        let Some(t) = self.tab() else { return };
        let Some(text) = t.doc.get(id).and_then(|o| o.text()).map(str::to_owned) else {
            return;
        };
        let before = t.doc.clone();
        self.select_only(id);
        self.text_edit = Some(TextEditState {
            id,
            before,
            buffer: text,
            focus_requested: false,
        });
        self.touch();
    }

    pub fn commit_text_edit(&mut self) {
        let Some(te) = self.text_edit.take() else {
            return;
        };
        let Some(tab) = self.tab_mut() else { return };
        let Some(obj) = tab.doc.get_mut(te.id) else {
            return;
        };
        let changed = te.before.get(te.id).and_then(|o| o.text()) != Some(te.buffer.as_str());
        if let Some(t) = obj.text_mut() {
            *t = te.buffer.clone();
        }
        grow_text_box(obj);
        let empty = te.buffer.trim().is_empty();
        if empty && matches!(obj.kind, ObjectKind::Text { .. }) {
            tab.doc.remove(te.id);
            self.clear_selection();
        }
        // The "Add Text" entry may already hold `before`; only record real changes.
        if changed || empty {
            self.commit("Edit Text", te.before);
        } else {
            self.touch();
        }
    }

    pub fn delete_selected(&mut self) {
        let ids = self.selection();
        if ids.is_empty() {
            return;
        }
        self.clear_selection();
        self.edit("Delete", |d| {
            for id in ids {
                d.remove(id);
            }
        });
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
        self.extra.clear();
    }

    /// All selected object ids (primary first).
    pub fn selection(&self) -> Vec<u64> {
        let Some(doc) = self.doc() else {
            return Vec::new();
        };
        self.selected
            .iter()
            .chain(self.extra.iter())
            .copied()
            .filter(|id| doc.get(*id).is_some())
            .collect()
    }

    pub fn is_selected(&self, id: u64) -> bool {
        self.selected == Some(id) || self.extra.contains(&id)
    }

    /// Select a single object (clears any multi-selection).
    pub fn select_only(&mut self, id: u64) {
        self.selected = Some(id);
        self.extra.clear();
        self.sync_tool_to_selection();
    }

    /// Shift/Ctrl+click: add or remove an object from the selection.
    pub fn toggle_select(&mut self, id: u64) {
        if self.selected == Some(id) {
            self.selected = self.extra.pop();
        } else if let Some(pos) = self.extra.iter().position(|x| *x == id) {
            self.extra.remove(pos);
        } else {
            if let Some(old) = self.selected.replace(id) {
                self.extra.push(old);
            }
        }
        self.sync_tool_to_selection();
    }

    /// Clicking an object activates the tool that made it (Image layers: Move).
    fn sync_tool_to_selection(&mut self) {
        let kind_tool = self
            .selected_object()
            .map(|o| tool_for_kind(&o.kind).unwrap_or(Tool::Move));
        if let Some(t) = kind_tool {
            if self.tool != t {
                self.tool = t;
                self.crop = None;
                self.edited_style_tool = None;
            }
        }
    }

    pub fn select_all(&mut self) {
        let ids: Vec<u64> = self
            .doc()
            .map(|d| d.objects.iter().map(|o| o.id).collect())
            .unwrap_or_default();
        self.extra = ids.iter().skip(1).copied().collect();
        self.selected = ids.first().copied();
    }

    /// Merge the selected objects into the image.
    pub fn flatten_selected(&mut self) {
        let ids = self.selection();
        if ids.is_empty() {
            return;
        }
        self.finish_interactions();
        self.clear_selection();
        self.edit("Flatten", |d| {
            snapcraft_engine::ops::flatten_objects(d, &ids)
        });
    }

    pub fn flatten_all(&mut self) {
        self.finish_interactions();
        self.clear_selection();
        self.edit("Flatten All", snapcraft_engine::ops::flatten);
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

    /// Copy every selected object (keeps their stacking order).
    pub fn copy_selected(&mut self) -> bool {
        let ids = self.selection();
        let Some(doc) = self.doc() else { return false };
        let objs: Vec<Object> = doc
            .objects
            .iter()
            .filter(|o| ids.contains(&o.id))
            .cloned()
            .collect();
        if objs.is_empty() {
            return false;
        }
        self.clipboard_objects = objs;
        true
    }

    /// Paste the copied objects 16 px down-right and select all of them.
    pub fn paste_object(&mut self) -> bool {
        if self.clipboard_objects.is_empty() {
            return false;
        }
        let offset = Pt::new(16.0, 16.0);
        for o in &mut self.clipboard_objects {
            o.translate(offset);
        }
        let objs = self.clipboard_objects.clone();
        let mut new_ids = Vec::new();
        self.edit("Paste", |d| {
            for o in objs {
                new_ids.push(d.add(o.kind, o.style));
            }
        });
        self.selected = new_ids.first().copied();
        self.extra = new_ids.iter().skip(1).copied().collect();
        self.sync_tool_to_selection();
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
        let (_, h) =
            snapcraft_render::measure_text(text, &style, Some((r.width() - 8.0).max(10.0)));
        if h + 8.0 > r.height() {
            *rect = Rect::new(r.min, Pt::new(r.max.x, r.min.y + h + 10.0));
        }
    }
    // Callouts keep their size: text that does not fit is clipped until the
    // box is resized.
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
pub fn to_texture(
    ctx: &Context,
    name: &str,
    img: &image::RgbaImage,
    opts: TextureOptions,
) -> TextureHandle {
    let ci = egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    );
    ctx.load_texture(name, ci, opts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use snapcraft_render::{RenderCache, RenderOptions};

    #[test]
    fn copy_paste_keeps_whole_selection() {
        let mut ed = Editor::default();
        ed.open(Document::new(image::RgbaImage::new(400, 300)), None);
        let (a, b) = {
            let d = &mut ed.tab_mut().unwrap().doc;
            let a = d.add(
                ObjectKind::Shape {
                    rect: Rect::from_xywh(10.0, 10.0, 30.0, 30.0),
                },
                Style::default(),
            );
            let b = d.add(
                ObjectKind::Arrow {
                    a: Pt::new(0.0, 0.0),
                    b: Pt::new(50.0, 50.0),
                },
                Style::default(),
            );
            (a, b)
        };
        ed.select_only(a);
        ed.toggle_select(b);
        assert!(ed.copy_selected());
        assert!(ed.paste_object());
        assert_eq!(ed.doc().unwrap().objects.len(), 4);
        assert_eq!(ed.selection().len(), 2, "both pasted objects are selected");
        ed.duplicate_selected();
        assert_eq!(ed.doc().unwrap().objects.len(), 6);
        ed.undo();
        assert_eq!(ed.doc().unwrap().objects.len(), 4);
    }

    /// Simulates typing into a new callout: live text updates, auto-grow,
    /// rendering with the edited text hidden, and committing.
    #[test]
    fn typing_into_callout() {
        for tool in [Tool::Callout, Tool::Text] {
            for style in tool
                .quick_styles()
                .into_iter()
                .chain([tool.default_style()])
            {
                let mut ed = Editor::default();
                ed.open(Document::new(image::RgbaImage::new(400, 300)), None);
                let kind = if tool == Tool::Callout {
                    ObjectKind::Callout {
                        rect: Rect::from_xywh(50.0, 50.0, 120.0, 56.0),
                        tail: Pt::new(20.0, 200.0),
                        text: String::new(),
                        extra_tails: Vec::new(),
                    }
                } else {
                    ObjectKind::Text {
                        rect: Rect::from_xywh(50.0, 50.0, 120.0, 30.0),
                        text: String::new(),
                    }
                };
                let before = ed.doc().unwrap().clone();
                let id = ed.tab_mut().unwrap().doc.add(kind, style);
                ed.commit("Add", before);
                ed.begin_text_edit(id);
                let mut cache = RenderCache::new();
                for text in [
                    "H",
                    "Hello",
                    "Hello world, this is a long line of text\nand a second line\n\n",
                ] {
                    ed.text_edit.as_mut().unwrap().buffer = text.into();
                    let obj = ed.tab_mut().unwrap().doc.get_mut(id).unwrap();
                    *obj.text_mut().unwrap() = text.into();
                    grow_text_box(obj);
                    ed.touch();
                    let mut d = ed.doc().unwrap().clone();
                    d.get_mut(id).unwrap().text_mut().unwrap().clear();
                    cache.render_display(&d, &RenderOptions::default());
                    cache.render_display(ed.doc().unwrap(), &RenderOptions::default());
                }
                ed.commit_text_edit();
                ed.undo();
                ed.redo();
            }
        }
    }
}
