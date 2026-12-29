//! The Editor: open captures ("tabs" shown in the Recent Captures tray),
//! the active tool, selection and in-progress interactions.

pub mod align;
mod border;
pub mod canvas;
pub mod canvas_keys;
pub mod color_picker;
pub mod panels;
pub mod props;
pub mod selecting;
pub mod toolbar;
pub mod tray;

use egui::{Context, TextureHandle, TextureOptions, Vec2};
use peekture_doc::{Document, HandleId, Object, ObjectKind, Pt, Rect, Style};
use peekture_engine::{CommandError, History, Session, Tool, commands};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Zoom / pan of one tab.
#[derive(Clone, Copy, Debug)]
pub struct ViewState {
    /// 1.0 = one image pixel per physical screen pixel.
    pub zoom: f32,
    pub pan: Vec2,
    /// Re-fit to the window on next frame.
    pub fit_pending: bool,
    /// The corner diamond was let go at 0: it is shown there, not at rest.
    pub diamond_on_corner: bool,
    /// Where the diamond was when its drag began: the state of the history,
    /// and whether on the corner.
    diamond_from: Option<(u64, bool)>,
    /// The state in which it was dragged to the corner of an unrounded image:
    /// no step in the history, but undo takes it back.
    diamond_put: Option<u64>,
    /// It was drawn on the corner in the last frame: not with every tool,
    /// nor on a small image or below the handle of an object.
    diamond_shown: bool,
    /// Undo or redo changed the image size while all of it was in view: on
    /// the next frame, zoom out just enough (if at all) to keep it in view.
    /// The zoom otherwise stays as it was
    /// (`undo_keeps_the_zoom_when_the_image_changes_size`).
    pub keep_whole: bool,
    /// Not shown yet: its first frame applies Always shrink to fit.
    pub opened: bool,
    /// The part of the document the canvas showed last frame (document
    /// coordinates; may reach past the image).
    pub visible: Option<Rect>,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: Vec2::ZERO,
            fit_pending: true,
            diamond_on_corner: false,
            diamond_from: None,
            diamond_put: None,
            diamond_shown: false,
            keep_whole: false,
            opened: true,
            visible: None,
        }
    }
}

pub struct Tab {
    /// Unique for the run of the app (crash recovery files are named after it).
    pub id: u64,
    pub doc: Document,
    pub history: History,
    /// File backing this tab (library `.peekture` or a user file).
    pub path: Option<PathBuf>,
    /// That file as it was when the document was read from it or saved there:
    /// tells crash recovery whether someone else wrote it since. `None` when
    /// not known. Taken before reading, so never of something newer than the
    /// document.
    pub stamp: Option<crate::recovery::Stamp>,
    /// The state ([`History::state`]) its file holds; `None` when no file
    /// holds any (a capture not in the Library, or recovered after a crash).
    saved: Option<u64>,
    /// Bumped on every change; drives re-rendering and thumbnails.
    pub version: u64,
    pub thumb: Option<(u64, TextureHandle)>,
    pub thumb_updated: Option<Instant>,
    /// Work up to this many bytes that may slow the computer down was
    /// confirmed for this capture: not asked about again.
    pub slow_approved: u64,
    pub view: ViewState,
    /// The states ([`History::state`]) with the corner diamond on the corner.
    on_corner: Vec<u64>,
    /// Name given with File ▸ Rename to a document without a file.
    pub name: Option<String>,
    /// Steps count from this number, set while none was selected; the ids of
    /// those placed since.
    steps_from: Option<(u32, Vec<u64>)>,
}

impl Tab {
    /// The number of the next step: one more than the highest, of those
    /// placed since a number was set. Read from the document, so an undone
    /// step gives its number back.
    pub fn next_step_number(&self) -> u32 {
        let Some((first, placed)) = &self.steps_from else {
            return self.doc.next_step_number();
        };
        // Not a copy of an older one, nor one a redo brings back.
        let placed = self.doc.objects.iter().filter(|o| placed.contains(&o.id));
        placed
            .filter_map(|o| match o.kind {
                ObjectKind::Step { number, .. } => Some(number.saturating_add(1)),
                _ => None,
            })
            .max()
            .unwrap_or(*first)
    }

    /// Count steps from `number`.
    pub fn set_next_step_number(&mut self, number: u32) {
        self.steps_from = Some((number, Vec::new()));
    }

    /// A step was placed with the tool.
    pub fn step_placed(&mut self, id: u64) {
        if let Some((_, placed)) = &mut self.steps_from {
            placed.push(id);
        }
    }

    pub fn new(doc: Document, path: Option<PathBuf>) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        // In no file (Library autosave off, or its write failed), it is
        // unsaved from the start and stays so after an undo: it counted as
        // saved, closed without a question and had no recovery copy
        // (`a_capture_in_no_file_is_not_closed_unasked`).
        let saved = path.as_ref().map(|_| History::default().state());
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            doc,
            history: History::default(),
            path,
            stamp: None,
            saved,
            version: 1,
            thumb: None,
            thumb_updated: None,
            slow_approved: 0,
            view: ViewState::default(),
            on_corner: Vec::new(),
            name: None,
            steps_from: None,
        }
    }

    /// The capture has changes its file does not hold. Asked of the history,
    /// not kept as a flag: undo back to the saved state is saved again, and
    /// so is a slider dragged away and back.
    pub fn unsaved(&self) -> bool {
        self.saved != Some(self.history.state())
    }

    /// Its file now holds the document as it is.
    pub fn mark_saved(&mut self) {
        self.saved = Some(self.history.state());
    }

    /// No file holds the document, in any state so far.
    pub fn mark_unsaved(&mut self) {
        self.saved = None;
    }

    /// The document changed without an undo step yet (a live preview).
    pub fn previewed(&mut self) {
        self.version += 1;
        self.history.touch();
    }

    /// The diamond was put on the corner last, and is seen there: undo took
    /// back one that was hidden, and the step before it stayed.
    fn diamond_was_put(&self) -> bool {
        let v = &self.view;
        v.diamond_on_corner && v.diamond_shown && v.diamond_put == Some(self.history.state())
    }

    /// For undo and redo: the diamond is on the corner in this state.
    fn keep_diamond_place(&mut self) {
        let state = self.history.state();
        if self.view.diamond_on_corner && !self.on_corner.contains(&state) {
            self.on_corner.push(state);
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

/// The document and selection to go back to after a panic in UI code.
/// The capture is held by its [`Tab::id`], not its place in the tab list:
/// UI code that closed a tab before panicking moved the tabs after it, and
/// the closed capture's document was written into the one that took its
/// place (`a_panic_after_a_close_restores_no_other_capture`).
pub struct GuardPoint {
    tab: Option<u64>,
    doc: Option<Document>,
    /// Its history as it stood: steps the failed code recorded go again.
    history: Option<peekture_engine::Mark>,
    selection: (Option<u64>, Vec<u64>),
}

/// Where a handle was pressed, seldom right in its middle: it moved there at
/// once, so a click on it changed the box, and dragged back it was not where
/// it had been (`a_handle_keeps_its_distance_from_the_pointer`).
#[derive(Clone, Copy, Default)]
pub struct Grab {
    pub at: Pt,
    /// From there to the middle of the handle.
    pub off: Pt,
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
        /// Where the pointer was pressed: Ctrl keeps the move on a straight
        /// line from here.
        start: Pt,
        last: Pt,
        moved: bool,
        /// Pressed with Ctrl or Shift on an object that was selected already:
        /// it leaves the selection when let go without having moved.
        deselect: bool,
        /// Pressed without them on one of several selected: let go without
        /// having moved, a click, it is the only one selected.
        only: bool,
    },
    Handle {
        before: Document,
        id: u64,
        handle: HandleId,
        grab: Grab,
    },
    /// Pressed on the whole image, selected, with the Selection tool: it is
    /// lifted once dragged, a [`Self::Move`] from then on.
    Whole {
        start: Pt,
    },
    /// Moving only a callout's box (its tail tip stays) or a magnifier's lens.
    BoxMove {
        before: Document,
        id: u64,
        start: Pt,
        last: Pt,
        /// Let go in place it is taken out of the selection.
        deselect: bool,
    },
    Stroke {
        before: Document,
        id: u64,
    },
    Erase {
        before: Document,
        last: Pt,
        brush: peekture_engine::ops::EraserBrush,
        /// How strongly the stroke has erased each pixel so far.
        stroke: peekture_engine::ops::EraseStroke,
    },
    Crop {
        start: Pt,
    },
    CropHandle {
        handle: peekture_doc::Handle,
        /// The crop box when the drag began: the edges the handle does not
        /// move stay where they were.
        start: Rect,
        grab: Grab,
    },
    CutOut {
        start: Pt,
        cur: Pt,
    },
    /// The area Grab Text reads.
    Marquee {
        start: Pt,
        cur: Pt,
    },
    /// A square of the frame around the image: the canvas grows or shrinks.
    Border(border::Border),
    /// A box or an ellipse of the Selection tool.
    Select {
        start: Pt,
        area: Rect,
        ellipse: bool,
        /// The image as it shows, to snap to its edges; none without.
        seen: Option<std::sync::Arc<peekture_doc::RgbaImage>>,
    },
    /// A freehand outline of the Selection tool.
    Lasso {
        points: Vec<Pt>,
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
    /// The part of the texture that is the tile (the rest is its apron).
    pub uv: egui::Rect,
}

/// The canvas image at full resolution (premultiplied RGBA): rendered, or
/// the document's own pixels when that is what it shows (opaque, nothing
/// drawn on them): a large capture then is in memory once, not twice.
pub enum CanvasPixels {
    Owned(Vec<u8>),
    Shared(std::sync::Arc<image::RgbaImage>),
}

impl Default for CanvasPixels {
    fn default() -> Self {
        Self::Owned(Vec::new())
    }
}

impl CanvasCache {
    /// Forget the shown picture and everything made from it.
    pub fn drop_picture(&mut self) {
        self.key = None;
        self.pixels = CanvasPixels::default();
        self.tiles.clear();
        self.level_image = None;
        self.level = None;
        self.live = None;
        self.overlay = None;
        self.overlay_key = None;
        self.drawn = None;
        self.renderer = peekture_render::RenderCache::new();
    }
}

impl CanvasPixels {
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Owned(v) => v,
            Self::Shared(img) => img.as_raw(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.bytes().is_empty()
    }
}

/// A command that stopped before work that may slow the computer down,
/// to ask first; run again once confirmed.
#[derive(Clone, Debug)]
pub struct SlowWork {
    /// The capture (tab id) it is for, and what was selected on it: another
    /// one may be shown by the time of the answer.
    pub tab: u64,
    pub selection: Vec<u64>,
    pub whole: bool,
    pub command: String,
    pub params: Value,
    pub message: String,
    pub need: u64,
}

/// The memory this program can still get, from the system.
pub fn system_memory() -> Option<peekture_engine::memory::MemoryStatus> {
    peekture_capture::memory_status().map(|(available, physical, total)| {
        peekture_engine::memory::MemoryStatus {
            available,
            physical,
            total,
        }
    })
}

/// The document a canvas picture shows: what tells what changed since.
pub struct Drawn {
    pub tab: usize,
    /// Held weakly: a strong hold made the eraser copy the image at every dab.
    pub base: std::sync::Weak<image::RgbaImage>,
    pub size: (u32, u32),
    pub objects: Vec<peekture_doc::Object>,
}

/// Rendered canvas image, its textures and the key it was rendered for.
pub struct CanvasCache {
    /// The rendered image at full resolution (premultiplied RGBA, `size`).
    pub pixels: CanvasPixels,
    /// The image at mip `level` (halved `level` times), split into tiles
    /// that fit the GPU's texture size limit.
    pub tiles: std::collections::HashMap<(usize, usize), CanvasTile>,
    /// The image halved `level` times, when `level` > 0: its tiles are cut
    /// from it as they come into view.
    pub level_image: Option<(Vec<u8>, usize, usize)>,
    pub level: Option<u32>,
    pub key: Option<(usize, u64, Option<u64>)>,
    /// Document origin inside the rendered image (effects can add margins).
    pub origin: Pt,
    pub size: [usize; 2],
    /// While objects are dragged: the tab and the objects left out of
    /// `pixels`, which are drawn on their own above it (`overlay`).
    pub live: Option<(usize, Vec<u64>)>,
    /// The dragged objects and the document rectangle they cover.
    pub overlay: Option<(TextureHandle, Rect)>,
    /// What `overlay` shows them as (`RenderCache::overlay_key`) and where
    /// the first one was, when it shows them whole: objects only moved since
    /// are the same picture moved, not drawn again.
    pub overlay_key: Option<(u64, (i32, i32))>,
    /// How many times the dragged objects were drawn (for tests).
    pub overlay_renders: u64,
    /// The document `pixels` show, when they are a full render of it
    /// (canvas only, nothing hidden): a drag of an object drawn from the
    /// pixels below it (a blur) then draws only what changed since.
    pub drawn: Option<Drawn>,
    /// How many times only part of the canvas was drawn (for tests).
    pub region_renders: u64,
    /// Per-object layer cache so unchanged annotations are not re-rasterized.
    pub renderer: peekture_render::RenderCache,
}

/// See [`Editor::set_step_number`].
struct NumberEdit {
    tab: u64,
    id: u64,
    /// The history and the document before the first change.
    from: peekture_engine::history::Mark,
    before: Document,
    /// The history after the last one.
    now: peekture_engine::history::Mark,
}

pub struct Editor {
    pub tabs: Vec<Tab>,
    /// Commands stop to ask before work that may slow the computer down
    /// (set while running what the user started; see [`SlowWork`]).
    pub ask_if_slow: bool,
    /// A command that stopped to ask.
    pub pending_slow: Option<SlowWork>,
    /// The memory free for large work ([`system_memory`]); tests set their own.
    pub memory: fn() -> Option<peekture_engine::memory::MemoryStatus>,
    pub active: Option<usize>,
    pub tool: Tool,
    pub selected: Option<u64>,
    /// Additional selected objects (multi-select with Shift/Ctrl or a selection box).
    pub extra: Vec<u64>,
    /// Select All: see [`Editor::everything_selected`].
    whole: bool,
    pub drag: Drag,
    /// The edges the dragged object shares with others, shown as lines.
    pub guides: Vec<align::Guide>,
    /// Where the pointer was pressed, and how far (document px) it has to go
    /// from there before it moves or resizes anything: a click that moved an
    /// object to the edge next to it was no click
    /// (`a_box_lines_up_with_another_one`). `None` once it went that far.
    pub pressed: Option<(Pt, f32)>,
    pub text_edit: Option<TextEditState>,
    pub crop: Option<Rect>,
    /// The Selection tool's options and the polygon being drawn with it.
    pub selecting: selecting::Selecting,
    pub cut_vertical: bool,
    /// How Cut Out joins the parts (its Quick Styles; the reference app starts on Sharktooth).
    pub cut_seam: peekture_engine::ops::Seam,
    /// Captures picked in Recent Captures (tab ids); the active one is
    /// always among them.
    pub tray_selection: crate::multi_select::MultiSelect<u64>,
    /// Objects copied with Ctrl+C (the whole selection, in stacking order).
    pub clipboard_objects: Vec<Object>,
    /// The tab (by id) the copied objects came from.
    pub clipboard_from: Option<u64>,
    /// A whole capture copied (its pixels shared), in place of
    /// `clipboard_objects`. In memory only: it holds what a blur covers.
    pub clipboard_whole: Option<Document>,
    /// A command chosen in the canvas's context menu or in the side panel, for
    /// the app to run.
    pub chosen: Option<&'static str>,
    pub cache: CanvasCache,
    /// Snapshot taken when a continuous style edit (slider drag) began.
    pub style_edit_before: Option<Document>,
    /// The capture and the history state that edit started from.
    style_edit_from: Option<(u64, u64)>,
    pub status: Option<(String, Instant)>,
    /// When Copy All last put the image on the clipboard: its button shows a tick.
    pub copied_at: Option<Instant>,
    pub swatches: std::collections::HashMap<Tool, (u64, Vec<TextureHandle>)>,
    pub font_families: Vec<String>,
    /// Screen pixels per point, updated by the canvas each frame.
    pub ppp: f32,
    /// Tool whose style was just changed in Tool Properties: only then does
    /// Quick Styles offer the faded "keep this style" tile.
    pub edited_style_tool: Option<Tool>,
    /// Grab Text / Smart Redact (OCR) state.
    pub ocr: crate::ocr_ui::OcrUi,
    /// Zoom ▸ Always shrink to fit (from the settings).
    pub shrink_to_fit: bool,
    /// The canvas size last frame (points).
    pub canvas_size: Option<Vec2>,
    /// Something is over the editor this frame (a dialog, a menu, a popup):
    /// the canvas takes no keys. Set by the app at the start of each frame
    /// (see `canvas_keys`).
    pub covered: bool,
    /// The last nudge: its tab, the history right after it and the objects
    /// it moved. A nudge that follows with nothing in between joins its undo
    /// step (see [`Editor::nudge`]).
    pub last_nudge: Option<(u64, peekture_engine::history::Mark, Vec<u64>)>,
    /// Clicks of a frame that held more than one, for the next, and the
    /// number of their frame.
    later_clicks: Option<(u64, Vec<canvas::Click>)>,
    /// The Number box while it is typed in or dragged.
    number_edit: Option<NumberEdit>,
    /// Makes the tray's and the Library's thumbnails, started on first use
    /// ([`Editor::thumbnailer`]).
    thumbnailer: Option<crate::thumbs::Thumbnailer>,
    thumbnailer_tried: bool,
}

/// The state beneath an open text edit (`under`, the text edit's "before")
/// with the changes a style edit made between `was` and `now`: each object's
/// style, the effects, the canvas colour and the corner radius. The text
/// being typed stays out of it; it is the text edit's own step.
fn beneath_text_edit(under: &Document, was: &Document, now: &Document) -> Document {
    let mut out = under.clone();
    let image = out.bounds();
    for o in &mut out.objects {
        if let (Some(w), Some(n)) = (was.get(o.id), now.get(o.id))
            && w.style != n.style
        {
            let old = o.style.clone();
            o.set_style(n.style.clone());
            o.settle_lens(Some(&old), image);
            // Ending the typing with the text as it was goes back to this box
            // (`a_box_that_grew_while_typing_goes_back_with_the_text`).
            grow_restyled_text_box(o, &old);
        }
    }
    if was.effects != now.effects {
        out.effects = now.effects.clone();
    }
    if was.canvas_color != now.canvas_color {
        out.canvas_color = now.canvas_color;
    }
    if was.corner_radius != now.corner_radius {
        out.corner_radius = now.corner_radius;
    }
    out
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            memory: system_memory,
            ask_if_slow: false,
            pending_slow: None,
            active: None,
            tool: Tool::Arrow,
            selected: None,
            extra: Vec::new(),
            whole: false,
            drag: Drag::None,
            text_edit: None,
            crop: None,
            selecting: Default::default(),
            cut_vertical: false,
            cut_seam: peekture_engine::ops::Seam::Sharktooth,
            tray_selection: Default::default(),
            clipboard_objects: Vec::new(),
            clipboard_from: None,
            clipboard_whole: None,
            chosen: None,
            cache: CanvasCache {
                pixels: CanvasPixels::default(),
                tiles: Default::default(),
                level_image: None,
                level: None,
                key: None,
                origin: Pt::ZERO,
                size: [0, 0],
                live: None,
                overlay: None,
                overlay_key: None,
                overlay_renders: 0,
                drawn: None,
                region_renders: 0,
                renderer: Default::default(),
            },
            style_edit_before: None,
            style_edit_from: None,
            status: None,
            copied_at: None,
            swatches: Default::default(),
            font_families: Vec::new(),
            ppp: 1.0,
            edited_style_tool: None,
            ocr: Default::default(),
            shrink_to_fit: true,
            canvas_size: None,
            guides: Vec::new(),
            pressed: None,
            covered: false,
            last_nudge: None,
            later_clicks: None,
            number_edit: None,
            thumbnailer: None,
            thumbnailer_tried: false,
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

    /// Whether work needing `need` bytes fits the memory free; when not, the
    /// status bar says why and the work is not done. Running out of memory
    /// part way ends the program.
    pub fn room_for(&mut self, need: u64) -> bool {
        use peekture_engine::memory::Verdict;
        match peekture_engine::memory::check(need, (self.memory)()) {
            Verdict::Fits => true,
            // In the middle of a gesture, or not a command: said, and done.
            Verdict::Slow(why) => {
                self.set_status(why);
                true
            }
            Verdict::Refused(why) => {
                self.set_status(why);
                false
            }
        }
    }

    /// Bytes of the open image (0 when none is open).
    pub fn image_bytes(&self) -> u64 {
        self.doc().map_or(0, |d| {
            peekture_engine::memory::image_bytes(u64::from(d.width()), u64::from(d.height()))
        })
    }

    /// Open a document in a new tab and make it active.
    pub fn open(&mut self, mut doc: Document, path: Option<PathBuf>) -> usize {
        self.finish_interactions();
        doc.align_to_pixels();
        // It shows blank, which looks like an empty capture.
        if let Some(why) = peekture_render::undrawable(&doc) {
            self.set_status(format!("Not shown in full: {why}"));
        }
        self.tabs.push(Tab::new(doc, path));
        let i = self.tabs.len() - 1;
        self.active = Some(i);
        self.clear_selection();
        self.drop_crop();
        i
    }

    pub fn activate(&mut self, i: usize) {
        if i < self.tabs.len() && self.active != Some(i) {
            self.finish_interactions();
            self.active = Some(i);
            self.clear_selection();
            self.drop_crop();
        }
    }

    /// Drop the crop box, and a crop drag still drawing it. The box belongs
    /// to the capture, the tool and the image (its size, where its pixels
    /// are) it was drawn on: kept past a change of any, Enter cropped
    /// another capture or the wrong part of the image (`a_crop_box_…` tests
    /// in this file). A crop drag is ended here for a tool change that
    /// arrives while the button is held (`tool.select` and the like over the
    /// control channel); `open`, `activate`, `close` and `run` have ended it
    /// already with [`Self::finish_interactions`].
    fn drop_crop(&mut self) {
        self.crop = None;
        if matches!(self.drag, Drag::Crop { .. } | Drag::CropHandle { .. }) {
            self.drag = Drag::None;
        }
    }

    /// Change the tool. Only the Crop tool keeps a crop box.
    pub fn set_tool(&mut self, t: Tool) {
        if self.tool != t {
            self.tool = t;
            self.edited_style_tool = None;
            self.selecting.drop_polygon();
            // The Selection tool may be picked to move it.
            self.whole &= t == Tool::Selection;
            if t != Tool::Crop {
                self.drop_crop();
            }
        }
    }

    /// Close tab `i` and return it so the caller can persist it.
    pub fn close(&mut self, i: usize) -> Option<Tab> {
        if i >= self.tabs.len() {
            return None;
        }
        self.finish_interactions();
        let shown = self.tab().map(|t| t.id);
        let tab = self.tabs.remove(i);
        // A capture closed before the active one moves it down a place:
        // the user keeps editing the capture they had open
        // (`closing_another_capture_keeps_the_active_one`).
        self.active = match self.active {
            _ if self.tabs.is_empty() => None,
            Some(a) if i < a => Some(a - 1),
            a => Some(a.unwrap_or(0).min(self.tabs.len() - 1)),
        };
        self.clear_selection();
        if self.tab().map(|t| t.id) != shown {
            self.drop_crop();
        }
        // Its picture goes with it: the canvas kept it (and its tiles, its
        // cached base) until another was shown, and with no capture left,
        // for good (`closing_a_capture_frees_its_picture`). Dropped on every
        // close: the canvas cache is keyed by tab index, and the active
        // capture may have moved down a place.
        self.cache.drop_picture();
        Some(tab)
    }

    /// What undo takes back first that is no step in the history: the last
    /// corner of an open polygon, or the diamond put on the corner.
    pub fn undoes_first(&self) -> Option<&'static str> {
        if self.selecting.polygon_open() {
            return Some("Corner");
        }
        // Not while typing: the text goes first.
        let put = !self.edit_in_progress() && self.tab().is_some_and(Tab::diamond_was_put);
        put.then_some("Round Corners")
    }

    fn take_diamond_back(&mut self) -> bool {
        if self.undoes_first().is_none() {
            return false;
        }
        let Some(t) = self.tab_mut() else {
            return false;
        };
        let state = t.history.state();
        t.on_corner.retain(|s| *s != state);
        t.view.diamond_on_corner = false;
        t.view.diamond_put = None;
        true
    }

    /// Run a document command (see [`peekture_engine::commands`]) on the
    /// active document. The result is the command's JSON reply.
    pub fn run(&mut self, id: &str, params: &Value) -> Result<Value, CommandError> {
        let memory = (self.memory)();
        let ask_if_slow = self.ask_if_slow;
        let c = commands::find(id)
            .ok_or_else(|| CommandError::new(format!("unknown command “{id}”")))?;
        if id == "edit.undo" && (self.selecting.take_back() || self.take_diamond_back()) {
            return Ok(Value::Null);
        }
        self.finish_interactions();
        let before = self.selection();
        let was_everything = self.everything_selected();
        let Some(t) = self.tab_mut() else {
            return Err(CommandError::new("No image is open."));
        };
        t.keep_diamond_place();
        let tab = t.id;
        let radius = t.doc.corner_radius;
        let bounds = t.doc.bounds();
        let was_whole = t
            .view
            .visible
            .is_some_and(|v| v.contains(bounds.min) && v.contains(bounds.max));
        let approved = t.slow_approved;
        let mut s = Session::new(&mut t.doc, &mut t.history, before.clone());
        s.whole = was_everything;
        s.memory = memory;
        s.ask_if_slow = ask_if_slow;
        s.slow_approved = approved;
        let out = commands::execute(&mut s, c, params);
        let (changed, resized, selection, status) = (s.changed, s.resized, s.selection, s.status);
        let whole = s.whole && selection.is_empty();
        let slow = s.slow;
        if changed {
            t.version += 1;
        }
        // The diamond goes back with the radius: undone to 0, it stayed on
        // the corner (`undo_takes_the_diamond_back_from_the_corner`).
        let turned = t.doc.corner_radius != radius;
        if (matches!(id, "edit.undo" | "edit.redo") && turned) || (id == "edit.revert" && changed) {
            t.view.diamond_on_corner =
                t.doc.corner_radius == 0.0 && t.on_corner.contains(&t.history.state());
        }
        if resized {
            // Undo and redo step through edits made at the zoom the user
            // chose (a Cut Out keeps it): they keep it too, only making
            // room for an image that was all in view. Any other command that
            // changes the size (crop, resize, …) shows the result whole.
            if matches!(
                id,
                "edit.undo" | "edit.redo" | "edit.revert" | "image.cutOut"
            ) {
                t.view.keep_whole |= was_whole;
            } else {
                t.view.fit_pending = true;
            }
        }
        if changed {
            // Any change, not only one of size: a flip, a rotation of a
            // square image, Canvas Size moving the image or undoing one keep
            // the size but move the pixels under the box.
            self.drop_crop();
        }
        self.selected = selection.first().copied();
        self.extra = selection.iter().skip(1).copied().collect();
        // Several objects at once leave the tool alone, but for
        // Crop: they were selected and changed under its box
        // (`selecting_everything_under_crop_drops_the_box`).
        if selection != before
            && (selection.len() == 1 || (self.tool == Tool::Crop && !selection.is_empty()))
        {
            self.sync_tool_to_selection();
        }
        // Nothing is selected under the Crop tool's box.
        if whole && self.tool == Tool::Crop {
            self.set_tool(Tool::Move);
        }
        self.whole = whole;
        if changed {
            self.auto_fit_canvas();
        }
        if let Some((message, need)) = slow {
            self.pending_slow = Some(SlowWork {
                tab,
                selection: before,
                whole: was_everything,
                command: id.to_owned(),
                params: params.clone(),
                message,
                need,
            });
        }
        if let Some(m) = status {
            self.set_status(m);
        }
        out
    }

    /// [`Self::run`] for what the user does on the canvas: work that may slow
    /// the computer down stops to ask first, and the app shows the question.
    /// Whether it was done; when not, the status bar says why.
    pub fn run_asking(&mut self, id: &str, params: &Value) -> bool {
        let ask = std::mem::replace(&mut self.ask_if_slow, true);
        let out = self.run(id, params);
        self.ask_if_slow = ask;
        if let Err(e) = &out {
            self.set_status(e.to_string());
        }
        out.is_ok()
    }

    /// Run work the user confirmed, on the capture shown and what was
    /// selected on it then.
    pub fn run_confirmed(&mut self, work: &SlowWork) -> Result<Value, CommandError> {
        if let Some(t) = self.tab_mut() {
            t.slow_approved = t.slow_approved.max(work.need);
        }
        self.select_many(&work.selection);
        self.whole = work.whole;
        self.run(&work.command, &work.params)
    }

    /// [`Self::run`], reporting failures in the status bar.
    pub fn invoke_with(&mut self, id: &str, params: Value) {
        if let Err(e) = self.run(id, &params) {
            self.set_status(e.to_string());
        }
    }

    /// Run UI code that edits the document directly (canvas mouse and
    /// keyboard handling, Tool Properties), turning a panic (a bug) into a
    /// status message: the document goes back to how it was before the
    /// interaction in progress, which is abandoned.
    pub fn guarded_ui<R>(&mut self, what: &str, f: impl FnOnce(&mut Self) -> R) -> Option<R> {
        let point = self.guard_point();
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self))) {
            Ok(r) => Some(r),
            Err(payload) => {
                self.restore_after_panic(point, what, payload.as_ref());
                None
            }
        }
    }

    /// What [`Self::restore_after_panic`] goes back to: taken before UI code
    /// that may panic (see [`Self::guarded_ui`]).
    pub fn guard_point(&self) -> GuardPoint {
        GuardPoint {
            tab: self.tab().map(|t| t.id),
            doc: self.interaction_start(),
            history: self.tab().map(|t| t.history.mark()),
            selection: (self.selected, self.extra.clone()),
        }
    }

    /// Abandon the interaction in progress, put the document and selection
    /// back as they were at `point` and report the panic in the status bar.
    pub fn restore_after_panic(
        &mut self,
        point: GuardPoint,
        what: &str,
        payload: &(dyn std::any::Any + Send),
    ) {
        self.drag = Drag::None;
        self.selecting.drop_polygon();
        self.text_edit = None;
        self.crop = None;
        self.style_edit_before = None;
        self.style_edit_from = None;
        // Code that set the flag for one command (a canvas crop) did not get
        // to clear it, and a question it left is about abandoned work
        // (`a_panic_leaves_no_question_behind`).
        self.ask_if_slow = false;
        self.pending_slow = None;
        if let (Some(id), Some(doc)) = (point.tab, point.doc)
            && let Some(t) = self.tabs.iter_mut().find(|t| t.id == id)
        {
            t.doc = doc;
            t.version += 1;
            // Its undo steps too, by its id: the failed code may have shown
            // another capture. A step it recorded stayed, its "after" being the
            // abandoned state (`a_panic_after_an_edit_leaves_no_undo_step`).
            if let Some(mark) = point.history {
                t.history.roll_back_to(mark);
            }
        }
        // The selection names objects of the capture shown when the point
        // was taken; another capture may use the same object ids.
        if point.tab == self.tab().map(|t| t.id) {
            (self.selected, self.extra) = point.selection;
        } else {
            self.clear_selection();
        }
        self.cache.key = None;
        let msg = commands::panic_message(what, payload);
        self.set_status(format!("{msg}; the image was left as it was."));
    }

    /// The active document as it was before the interaction in progress.
    fn interaction_start(&self) -> Option<Document> {
        self.before_interaction().cloned()
    }

    fn before_interaction(&self) -> Option<&Document> {
        let from_drag = match &self.drag {
            Drag::Pending { before, .. }
            | Drag::Create { before, .. }
            | Drag::Move { before, .. }
            | Drag::Handle { before, .. }
            | Drag::BoxMove { before, .. }
            | Drag::Stroke { before, .. }
            | Drag::Erase { before, .. } => Some(before),
            _ => None,
        };
        from_drag
            .or(self.text_edit.as_ref().map(|t| &t.before))
            .or(self.style_edit_before.as_ref())
            .or(self.tab().map(|t| &t.doc))
    }

    /// Apply an undoable edit to the active document.
    pub fn edit(&mut self, label: &str, f: impl FnOnce(&mut Document)) {
        if let Some(t) = self.tab_mut() {
            let before = t.doc.clone();
            f(&mut t.doc);
            t.doc.align_to_pixels();
            // Changed nothing: no step, no unsaved mark, nothing to draw
            // anew (`History::push`).
            if t.history.push(label, before, &t.doc) {
                t.version += 1;
            }
        }
        self.auto_fit_canvas();
    }

    /// The thumbnail worker, started the first time it is asked for; `None`
    /// if its thread could not be started (no thumbnails then).
    pub fn thumbnailer(&mut self, ctx: &egui::Context) -> Option<&crate::thumbs::Thumbnailer> {
        if !self.thumbnailer_tried {
            self.thumbnailer_tried = true;
            self.thumbnailer = crate::thumbs::Thumbnailer::start(ctx, self.memory);
        }
        self.thumbnailer.as_ref()
    }

    /// The thumbnail worker if it was started.
    pub fn started_thumbnailer(&self) -> Option<&crate::thumbs::Thumbnailer> {
        self.thumbnailer.as_ref()
    }

    /// Move the selection by `d` (an arrow key). Nudges in a row of the same
    /// objects, with no other step, undo or redo in between, are one undo
    /// step: each press was its own, so holding an arrow key for about seven
    /// seconds pushed the whole history out (`nudges_in_a_row_are_one_undo_step`).
    pub fn nudge(&mut self, d: Pt) {
        if self.everything_selected() {
            self.nudge_everything(d);
            return;
        }
        let ids = self.selection();
        let move_all = |doc: &mut Document| {
            for id in &ids {
                if let Some(o) = doc.get_mut(*id) {
                    o.translate(d);
                    // Placed anew, whatever a crop cut off it.
                    o.cut = false;
                }
            }
        };
        let joins =
            self.tab()
                .zip(self.last_nudge.as_ref())
                .is_some_and(|(t, (tab, mark, last))| {
                    *tab == t.id
                        && *mark == t.history.mark()
                        && *last == ids
                        && t.history.undo_label() == Some("Nudge")
                });
        if joins {
            let Some(d) = self.placed(move_all) else {
                return;
            };
            if let Some(t) = self.tab_mut() {
                t.doc = d;
                t.previewed();
            }
            self.auto_fit_canvas();
            // Back where it was: a step that undid nothing stayed.
            if let Some(t) = self.tab_mut()
                && t.history.drop_step_taken_back(&mut t.doc)
            {
                self.last_nudge = None;
                return;
            }
        } else if !self.edit_placing("Nudge", move_all) {
            return;
        }
        self.last_nudge = self.tab().map(|t| (t.id, t.history.mark(), ids.clone()));
    }

    /// Give the step `id` the number `n`. Until [`Self::end_number_edit`] the
    /// changes of one step are one undo step, and none when it has its old
    /// number again: each digit and each tick of a drag was its own
    /// (`a_number_typed_or_dragged_is_one_undo_step`).
    fn set_step_number(&mut self, id: u64, n: u32) {
        let last = self.number_edit.take();
        let Some(t) = self.tab_mut() else { return };
        let (from, before) = match last {
            Some(e) if (e.tab, e.id, e.now) == (t.id, id, t.history.mark()) => {
                t.history.roll_back_to(e.from);
                t.doc = e.before.clone();
                // Also when it ends here, with no step to say so.
                t.version += 1;
                (e.from, e.before)
            }
            _ => (t.history.mark(), t.doc.clone()),
        };
        let tab = t.id;
        self.edit("Step Number", |d| {
            if let Some(ObjectKind::Step { number, .. }) = d.get_mut(id).map(|o| &mut o.kind) {
                *number = n;
            }
        });
        self.number_edit = self.tab().map(|t| NumberEdit {
            tab,
            id,
            from,
            before,
            now: t.history.mark(),
        });
    }

    /// The Number box was left: its next change is a new undo step.
    fn end_number_edit(&mut self) {
        self.number_edit = None;
    }

    /// The first nudge of the whole image, with the Selection tool only,
    /// lifts it, as a drag does; the next ones move what it lifted.
    fn nudge_everything(&mut self, d: Pt) {
        if self.tool != Tool::Selection || !self.room_for(2 * self.image_bytes()) {
            return;
        }
        let mut ids = Vec::new();
        if self.edit_placing("Nudge", |doc| {
            ids = peekture_engine::ops::lift_everything(doc);
            doc.objects.iter_mut().for_each(|o| o.translate(d));
        }) {
            self.select_many(&ids);
            self.last_nudge = self.tab().map(|t| (t.id, t.history.mark(), ids));
        }
    }

    /// Start a style edit (see [`Self::end_style_edit`]) unless one is in
    /// progress; its live changes are reported with [`Tab::previewed`].
    pub fn begin_style_edit(&mut self) {
        if self.style_edit_before.is_none()
            && let Some(t) = self.tab_mut()
        {
            t.keep_diamond_place();
            let from = (t.id, t.history.state());
            let before = t.doc.clone();
            self.style_edit_before = Some(before);
            self.style_edit_from = Some(from);
        }
    }

    /// End the style edit in progress (a property slider, the Effects panel,
    /// the corner-radius handle) with one undo step named after what changed,
    /// and none when it ended where it began. The side panel ends it on the
    /// release before the canvas sees the handle's drag stop, so a radius
    /// drag was labelled "Change Style", and a drag back to the start was an
    /// undo step that changed nothing (`the_corner_diamond_measures_the_radius_from_the_corner`).
    pub fn end_style_edit(&mut self) {
        let from = self.style_edit_from.take();
        let Some(before) = self.style_edit_before.take() else {
            return;
        };
        // Its step starts from the state before the live changes, and with
        // none the capture is back in it. Only in the capture it began in:
        // the ids of another one's states mean something else.
        if let Some((id, state)) = from
            && let Some(t) = self.tab_mut()
            && t.id == id
        {
            t.history.return_to(state);
        }
        // A thicker outline or larger text needs a higher text box: now, not
        // on the way, as it does not shrink again when the slider goes back
        // (`a_text_box_grows_when_its_outline_is_set`). The new style alone
        // makes the undo step; a touch of the history here made the capture
        // unsaved after undo.
        if let Some(t) = self.tab_mut() {
            for o in &mut t.doc.objects {
                if let Some(b) = before.get(o.id) {
                    grow_restyled_text_box(o, &b.style);
                }
            }
        }
        let Some(d) = self.doc() else { return };
        // With a text box open, the step goes beneath the text edit (as in
        // `add_objects`): `before` holds the half-typed text, and undo went
        // back to text that was never committed (`a_style_change_while_typing_goes_beneath_the_text`).
        let d = if let Some(te) = &self.text_edit {
            beneath_text_edit(&te.before, &before, d)
        } else {
            d.clone()
        };
        let under = self
            .text_edit
            .as_ref()
            .map(|te| &te.before)
            .unwrap_or(&before);
        let label = if d.objects != under.objects {
            "Change Style"
        } else if d.effects != under.effects || d.canvas_color != under.canvas_color {
            "Change Effects"
        } else if d.corner_radius != under.corner_radius {
            "Round Corners"
        } else {
            return;
        };
        let Some(te) = self.text_edit.as_mut() else {
            self.commit(label, before);
            return;
        };
        let Some(t) = self.active.and_then(|i| self.tabs.get_mut(i)) else {
            return;
        };
        let old = std::mem::replace(&mut te.before, d);
        t.history.push(label, old, &te.before);
        t.version += 1;
        // A shadow or a wider outline can reach past the image edge; the
        // text edit's own end grows nothing when the text is unchanged.
        self.auto_fit_canvas();
    }

    /// Add `objects` to the active document as one undo step. With a text box
    /// open, the step goes beneath the text edit, which stays open: its own
    /// step then starts from the added objects, so undo takes back the text
    /// first and the objects next. A Smart Redact result waited for the box
    /// to close, however long it stayed open, repainting all the while
    /// (`a_redact_result_goes_beneath_an_open_text_box`).
    pub fn add_objects(&mut self, label: &str, objects: Vec<(ObjectKind, Style)>) {
        let Some(te) = self.text_edit.as_mut() else {
            self.edit(label, |d| {
                for (kind, style) in objects {
                    d.add(kind, style);
                }
            });
            return;
        };
        let Some(t) = self.active.and_then(|i| self.tabs.get_mut(i)) else {
            return;
        };
        let old = te.before.clone();
        for (kind, style) in objects {
            // The id comes from the document, which holds every id the text
            // edit's "before" does and maybe a new text box's: unique in both.
            let id = t.doc.add(kind, style);
            if let Some(o) = t.doc.get_mut(id) {
                o.align_to_pixels();
                te.before.objects.push(o.clone());
            }
        }
        t.history.push(label, old, &te.before);
        t.version += 1;
        self.auto_fit_canvas();
    }

    /// Record a drag that drew, moved or resized objects: one a crop had cut
    /// off is placed anew, and the canvas grows to fit them. Where it cannot,
    /// everything is as it was before the drag, and false.
    fn commit_drag(&mut self, label: &str, before: Document) -> bool {
        if let Some(t) = self.tab_mut() {
            t.doc.align_to_pixels();
            t.doc.uncut_moved(&before);
            let now = t.doc.clone();
            if !self.can_grow_around(&before, &now) {
                if let Some(t) = self.tab_mut() {
                    t.doc = before;
                    t.version += 1;
                }
                if self.selection().is_empty() {
                    self.clear_selection();
                }
                return false;
            }
        }
        self.commit(label, before);
        true
    }

    /// Add an object that is clicked, not dragged. False, with the reason in
    /// the status bar, when there is no room for it.
    fn place(&mut self, kind: ObjectKind, style: Style) -> bool {
        let label = format!("Add {}", kind.name());
        let Some(t) = self.tab_mut() else {
            return false;
        };
        let before = t.doc.clone();
        t.doc.add(kind, style);
        t.version += 1;
        let added = self.commit_drag(&label, before);
        if added {
            self.clear_selection();
        }
        added
    }

    /// Whether the canvas can grow around the objects of `now`, the active
    /// document to be, that was `before`; when not, the status bar says why.
    /// However far an object is moved, size and memory are the limit
    /// (`what_the_canvas_cannot_grow_around_is_not_placed`).
    fn can_grow_around(&mut self, before: &Document, now: &Document) -> bool {
        match commands::growth_need(before, now) {
            Ok(need) => self.room_for(need),
            Err(e) => {
                self.set_status(format!("Not placed: {e}"));
                false
            }
        }
    }

    /// The active document after `f` added or moved objects; `None` where the
    /// canvas cannot grow around them.
    fn placed(&mut self, f: impl FnOnce(&mut Document)) -> Option<Document> {
        let before = self.doc()?.clone();
        let mut d = before.clone();
        f(&mut d);
        d.align_to_pixels();
        self.can_grow_around(&before, &d).then_some(d)
    }

    /// [`Self::edit`] that adds or moves objects: not done, and false, where
    /// the canvas cannot grow around them.
    pub fn edit_placing(&mut self, label: &str, f: impl FnOnce(&mut Document)) -> bool {
        let Some(d) = self.placed(f) else {
            return false;
        };
        self.edit(label, |doc| *doc = d);
        true
    }

    /// Record an edit whose changes were already applied live.
    pub fn commit(&mut self, label: &str, before: Document) {
        if let Some(t) = self.tab_mut() {
            t.doc.align_to_pixels();
            // A drag that ended where it began: no step, no unsaved mark; the
            // version still moves, as the live drag was drawn.
            t.history.push(label, before, &t.doc);
            t.version += 1;
        }
        self.auto_fit_canvas();
    }

    /// Grow the canvas when annotations stick out of it, keeping the view steady.
    fn auto_fit_canvas(&mut self) {
        let ppp = self.ppp.max(0.1);
        // The grown canvas and its render, before they are made: an object
        // moved far past the edge grew it unchecked.
        if let Some(d) = self.doc()
            && peekture_engine::ops::fit_canvas_growth(d).is_some()
        {
            let (w, h) = commands::fitted_size(d);
            if !self.room_for(2 * peekture_engine::memory::image_bytes(w, h)) {
                return;
            }
        }
        let Some(t) = self.tab_mut() else { return };
        if let Some((l, top, r, b)) = peekture_engine::ops::fit_canvas_to_objects(&mut t.doc) {
            let s = t.view.zoom / ppp;
            t.view.pan += Vec2::new((r - l) as f32, (b - top) as f32) * 0.5 * s;
            t.version += 1;
            // The base the last step left is no longer shown: the history
            // packs it now, not at the next edit.
            t.history.settle(&t.doc);
            // Grown or shrunk on the left or top, the image moved under
            // the crop box.
            self.drop_crop();
        }
    }

    /// Mark the active document changed without a history entry (live preview).
    pub fn touch(&mut self) {
        if let Some(t) = self.tab_mut() {
            t.version += 1;
        }
    }

    pub fn undo(&mut self) {
        self.run("edit.undo", &Value::Null).ok();
    }

    pub fn redo(&mut self) {
        self.run("edit.redo", &Value::Null).ok();
    }

    /// Where a border drag draws the image with what it adds, on screen.
    #[doc(hidden)]
    pub fn border_drag(&self) -> Option<egui::Rect> {
        match &self.drag {
            Drag::Border(b) => Some(b.target()),
            _ => None,
        }
    }

    /// Whether the user is in the middle of an edit that records its undo
    /// step when it ends (a drag, a text edit, a style slider): an edit made
    /// meanwhile would land between its start and its end in the history.
    pub fn edit_in_progress(&self) -> bool {
        !matches!(self.drag, Drag::None)
            || self.text_edit.is_some()
            || self.style_edit_before.is_some()
    }

    /// The capture ([`Tab::id`]) an edit in progress has changed so far.
    /// Typing is no step in the history until it ends, so [`Tab::unsaved`]
    /// does not see it; crash recovery asks here too, without ending the edit
    /// (`text_being_typed_has_a_recovery_copy`). Cheap enough for every
    /// frame: images are compared by their `Arc`, not by their pixels.
    pub fn half_done(&self) -> Option<u64> {
        // Not an eraser stroke: it changes the pixels in place, and the copy
        // recovery holds would make each dab copy the whole image. It counts
        // once let go (`an_eraser_stroke_is_not_half_done`).
        if !self.edit_in_progress() || matches!(self.drag, Drag::Erase { .. }) {
            return None;
        }
        let t = self.tab()?;
        let before = self.before_interaction()?;
        (!t.doc.same_as(before)).then_some(t.id)
    }

    /// End what is half done, each with its undo step: a style edit (first,
    /// as its step goes beneath an open text box), typing, a drag.
    pub fn finish_interactions(&mut self) {
        self.end_style_edit();
        self.end_number_edit();
        self.commit_text_edit();
        self.selecting.drop_polygon();
        let drawn = match self.drag {
            Drag::Create { id, .. } | Drag::Stroke { id, .. } => Some(id),
            _ => None,
        };
        if let Drag::Create { before, .. }
        | Drag::Move { before, .. }
        | Drag::Handle { before, .. }
        | Drag::Stroke { before, .. }
        | Drag::Erase { before, .. }
        | Drag::BoxMove { before, .. } = std::mem::replace(&mut self.drag, Drag::None)
        {
            let mut nothing = false;
            if let Some(id) = drawn
                && let Some(t) = self.tab_mut()
                && let Some(o) = t.doc.get_mut(id)
            {
                o.normalize();
                nothing = o.is_degenerate();
                o.settle_lens(None, before.bounds());
                if nothing {
                    t.doc.remove(id);
                    t.version += 1;
                }
            }
            if !nothing {
                self.commit_drag("Edit", before);
            }
            if drawn.is_some() {
                self.clear_selection();
            }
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
        let empty = te.buffer.trim().is_empty();
        if changed || empty {
            grow_text_box(obj);
        } else if let Some(ObjectKind::Text { rect: was, .. }) =
            te.before.get(te.id).map(|o| &o.kind)
            && let ObjectKind::Text { rect, .. } = &mut obj.kind
        {
            // The text is as it was, so no undo step follows: the box, grown
            // while typing, goes back to its size too
            // (`a_box_that_grew_while_typing_goes_back_with_the_text`). Only
            // its size: the canvas may have grown on the left or top since,
            // which moved it.
            let (now, then) = (rect.normalized().min, was.normalized().min);
            *rect = was.translate(now - then);
        }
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
        self.invoke_with("edit.delete", Value::Null);
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
        self.extra.clear();
        self.whole = false;
    }

    /// The whole image is selected as one area (Select All) and no object by
    /// itself, until something else is selected, a press or another tool:
    /// Copy, Cut and Delete take picture and objects, and the Selection tool
    /// moves them.
    pub fn everything_selected(&self) -> bool {
        self.whole && self.active.is_some() && self.selected.is_none()
    }

    /// Select `ids`, the first as the primary one; the tool stays.
    pub fn select_many(&mut self, ids: &[u64]) {
        self.selected = ids.first().copied();
        self.extra = ids.get(1..).unwrap_or_default().to_vec();
        self.whole = false;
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

    /// The objects a drag in progress is changing: the canvas shows them
    /// above the rest of the document until the button is released.
    pub fn live_objects(&self) -> Vec<u64> {
        match &self.drag {
            Drag::Create { id, .. }
            | Drag::Handle { id, .. }
            | Drag::BoxMove { id, .. }
            | Drag::Stroke { id, .. } => vec![*id],
            Drag::Move { id, moved, .. } if *moved => {
                // The whole multi-selection moves when it holds the object.
                let group = self.selection();
                if group.contains(id) { group } else { vec![*id] }
            }
            _ => Vec::new(),
        }
    }

    pub fn is_selected(&self, id: u64) -> bool {
        self.selected == Some(id) || self.extra.contains(&id)
    }

    /// Select a single object (clears any multi-selection).
    pub fn select_only(&mut self, id: u64) {
        self.selected = Some(id);
        self.extra.clear();
        self.whole = false;
        self.sync_tool_to_selection();
    }

    /// Shift/Ctrl+click: add or remove an object from the selection.
    pub fn toggle_select(&mut self, id: u64) {
        self.whole = false;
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
            self.set_tool(t);
        }
    }

    pub fn select_all(&mut self) {
        self.run("edit.selectAll", &Value::Null).ok();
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
        self.clipboard_from = self.tab().map(|t| t.id);
        self.clipboard_whole = None;
        true
    }

    /// Keep a capture, picture and objects, for [`Self::paste_whole`].
    pub fn copy_whole(&mut self, doc: Document) {
        self.clipboard_whole = Some(doc);
        self.clipboard_objects.clear();
        self.clipboard_from = None;
    }

    /// Paste a copied capture into the active one, where a pasted picture
    /// goes: its picture and its objects above it, all selected.
    pub fn paste_whole(&mut self, copy: Document) {
        self.finish_interactions();
        let at = self.view_center();
        let mut ids = Vec::new();
        if self.edit_placing("Paste", |d| {
            ids = peekture_engine::ops::paste_document(d, copy, at);
        }) {
            self.set_tool(Tool::Move);
            self.select_many(&ids);
        }
    }

    /// Paste the copied objects and select all of them: 16 px down-right
    /// of the copies in the same image while they are in view, otherwise
    /// in the middle of what the canvas shows.
    pub fn paste_object(&mut self) -> bool {
        if self.clipboard_objects.is_empty() {
            return false;
        }
        if !canvas::room_for_first_object(self) {
            return true;
        }
        let was = (self.clipboard_objects.clone(), self.clipboard_from);
        let here = self.tab().map(|t| t.id);
        let visible = self.tab().and_then(|t| t.view.visible);
        // Cut off by a crop of this image only: elsewhere it is whole.
        if here != self.clipboard_from {
            self.clipboard_objects
                .iter_mut()
                .for_each(|o| o.cut = false);
        }
        let mut offset = Pt::new(16.0, 16.0);
        // Of a cut off copy, what shows: the whole of it is never in view,
        // and every copy went to the middle of it.
        let mut group: Option<Rect> = None;
        if let Some(d) = self.active.and_then(|i| self.tabs.get(i)).map(|t| &t.doc) {
            for o in &mut self.clipboard_objects {
                let mut copy = o.clone();
                copy.translate(offset);
                peekture_engine::ops::cut_copy(d, &mut copy);
                o.cut = copy.cut;
                let r = if o.cut {
                    copy.bounds().intersect(&d.bounds())
                } else {
                    copy.bounds()
                };
                group = Some(group.map_or(r, |g| g.union(&r)));
            }
        }
        if let (Some(v), Some(g)) = (visible, group) {
            let in_view = v.contains(g.min) && v.contains(g.max);
            if here != self.clipboard_from || !in_view {
                let (c, gc) = (v.center(), g.center());
                offset = Pt::new(offset.x + c.x - gc.x, offset.y + c.y - gc.y);
                offset = Pt::new(offset.x.round(), offset.y.round());
            }
        }
        for o in &mut self.clipboard_objects {
            o.translate(offset);
        }
        self.clipboard_from = here;
        let objs = self.clipboard_objects.clone();
        let mut new_ids = Vec::new();
        if !self.edit_placing("Paste", |d| {
            for mut o in objs {
                peekture_engine::ops::cut_copy(d, &mut o);
                new_ids.push(d.add_copy(o));
            }
        }) {
            (self.clipboard_objects, self.clipboard_from) = was;
            return true;
        }
        self.select_many(&new_ids);
        self.sync_tool_to_selection();
        true
    }

    /// The middle of what the canvas shows (document coordinates).
    pub fn view_center(&self) -> Option<Pt> {
        self.tab().and_then(|t| t.view.visible).map(|v| v.center())
    }

    pub fn duplicate_selected(&mut self) {
        self.run("edit.duplicate", &Value::Null).ok();
    }
}

pub use peekture_engine::tools::tool_for_kind;

pub use peekture_engine::ops::{grow_restyled_text_box, grow_text_box};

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
    use peekture_render::{RenderCache, RenderOptions};

    #[test]
    fn a_text_box_grows_when_its_outline_is_set() {
        let mut ed = Editor::default();
        ed.open(Document::new(peekture_doc::RgbaImage::new(400, 300)), None);
        let rect = Rect::from_xywh(20.0, 20.0, 200.0, 50.0);
        let text = String::from("Hello");
        let style = Style {
            font_size: 28.0,
            width: 1.0,
            ..Style::default()
        };
        let mut id = 0;
        ed.edit("Add", |d| {
            id = d.add(ObjectKind::Text { rect, text }, style)
        });
        ed.tab_mut().unwrap().mark_saved();
        ed.begin_style_edit();
        for (width, grows) in [(20.0, false), (1.0, false), (20.0, true)] {
            ed.tab_mut().unwrap().doc.get_mut(id).unwrap().style.width = width;
            if grows {
                ed.end_style_edit();
            }
            let o = ed.doc().unwrap().get(id).unwrap();
            assert_eq!(o.bounds() == rect, !grows);
        }
        let o = ed.doc().unwrap().get(id).unwrap();
        let area = Object::text_area(&o.bounds(), &o.style);
        assert!(area.height() >= 28.0, "{area:?}");
        assert_eq!((o.bounds().min, o.bounds().max.x), (rect.min, rect.max.x));
        ed.undo();
        assert!(!ed.tab().unwrap().unsaved());
        assert_eq!(ed.doc().unwrap().get(id).unwrap().bounds(), rect);
    }

    #[test]
    fn a_panic_mid_drag_restores_the_document() {
        let mut ed = Editor::default();
        ed.open(Document::new(image::RgbaImage::new(40, 30)), None);
        let before = ed.doc().unwrap().clone();
        let id = ed.tab_mut().unwrap().doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(1.0, 1.0, 5.0, 5.0),
            },
            Style::default(),
        );
        ed.drag = Drag::Create {
            before,
            id,
            start: Pt::new(1.0, 1.0),
        };
        let out = ed.guarded_ui("Canvas", |ed| {
            let d = &mut ed.tab_mut().unwrap().doc;
            let extra = d.objects[0].clone();
            d.objects.push(extra);
            panic!("boom");
        });
        assert!(out.is_none());
        assert!(ed.doc().unwrap().objects.is_empty());
        assert!(matches!(ed.drag, Drag::None));
        assert!(
            ed.status
                .as_ref()
                .unwrap()
                .0
                .starts_with("Canvas failed (boom)")
        );
        // Still usable afterwards.
        assert_eq!(ed.guarded_ui("Canvas", |_| 7), Some(7));
    }

    /// A panic between setting `ask_if_slow` for one command and clearing it
    /// left later commands asking, and a question it left would be about
    /// work that was abandoned.
    #[test]
    fn a_panic_leaves_no_question_behind() {
        let mut ed = Editor::default();
        ed.open(Document::new(image::RgbaImage::new(40, 30)), None);
        let out = ed.guarded_ui("Canvas", |ed| {
            ed.ask_if_slow = true;
            ed.pending_slow = Some(SlowWork {
                tab: 0,
                selection: Vec::new(),
                whole: false,
                command: "image.crop".into(),
                params: Value::Null,
                message: "slow".into(),
                need: 1,
            });
            panic!("boom");
        });
        assert!(out.is_none());
        assert!(!ed.ask_if_slow);
        assert!(ed.pending_slow.is_none());
    }

    /// A step the failed code recorded goes with the document it made: it
    /// stayed, so undo seemed to do nothing. Rolled back on the capture the
    /// guard point was taken on, whichever is shown when it fails; after an
    /// undo in the failed code the history is left as it is.
    #[test]
    fn a_panic_after_an_edit_leaves_no_undo_step() {
        let shape = || ObjectKind::Shape {
            rect: Rect::from_xywh(1.0, 1.0, 5.0, 5.0),
        };
        let labels = |ed: &Editor, i: usize| ed.tabs[i].history.undo_label().map(str::to_owned);
        let mut ed = Editor::default();
        ed.open(Document::new(image::RgbaImage::new(40, 30)), None);
        ed.edit("First", |d| {
            d.add(shape(), Style::default());
        });
        let out = ed.guarded_ui("Canvas", |ed| {
            ed.edit("Add", |d| {
                d.add(shape(), Style::default());
            });
            panic!("boom");
        });
        assert!(out.is_none());
        assert_eq!(ed.doc().unwrap().objects.len(), 1);
        assert_eq!(labels(&ed, 0).as_deref(), Some("First"));

        // A finished drag's step goes too.
        let before = ed.doc().unwrap().clone();
        let id = ed.tab_mut().unwrap().doc.add(shape(), Style::default());
        ed.drag = Drag::Create {
            before: before.clone(),
            id,
            start: Pt::new(1.0, 1.0),
        };
        ed.guarded_ui("Canvas", |ed| {
            ed.drag = Drag::None;
            ed.commit("Add Shape", before.clone());
            panic!("boom");
        });
        assert_eq!(ed.doc().unwrap().objects.len(), 1);
        assert_eq!(labels(&ed, 0).as_deref(), Some("First"));

        // [A, B]: the failed code edits A, then shows B. A's step goes; B,
        // with more steps than A, keeps all of its own.
        ed.open(Document::new(image::RgbaImage::new(50, 30)), None);
        for l in ["b1", "b2", "b3"] {
            ed.edit(l, |d| {
                d.add(shape(), Style::default());
            });
        }
        ed.activate(0);
        ed.guarded_ui("Canvas", |ed| {
            ed.edit("Add", |d| {
                d.add(shape(), Style::default());
            });
            ed.activate(1);
            panic!("boom");
        });
        assert_eq!(labels(&ed, 0).as_deref(), Some("First"));
        assert_eq!(ed.tabs[0].doc.objects.len(), 1);
        assert_eq!(labels(&ed, 1).as_deref(), Some("b3"));
        assert_eq!(ed.tabs[1].doc.objects.len(), 3);

        // An undo, then the panic: the document goes back, the history
        // stays as it is (clearing it would lose every step).
        ed.activate(1);
        ed.guarded_ui("Canvas", |ed| {
            ed.undo();
            panic!("boom");
        });
        assert_eq!(ed.doc().unwrap().objects.len(), 3);
        let h = &ed.tabs[1].history;
        assert_eq!((h.undo_label(), h.redo_label()), (Some("b2"), Some("b3")));
    }

    #[test]
    fn a_style_edit_is_named_after_what_changed_and_a_no_op_adds_nothing() {
        let mut ed = Editor::default();
        ed.open(Document::new(image::RgbaImage::new(40, 30)), None);
        let id = ed.tab_mut().unwrap().doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(1.0, 1.0, 5.0, 5.0),
            },
            Style::default(),
        );
        let label = |ed: &Editor| {
            ed.tab()
                .and_then(|t| t.history.undo_label().map(str::to_owned))
        };
        let start = label(&ed);
        // Ends an edit made by `f` live, as the side panel and the canvas do.
        let edit = |ed: &mut Editor, f: &dyn Fn(&mut Document)| {
            ed.style_edit_before = ed.doc().cloned();
            f(&mut ed.tab_mut().unwrap().doc);
            ed.end_style_edit();
        };

        edit(&mut ed, &|_| {});
        assert_eq!(label(&ed), start, "nothing changed, no step");
        assert!(ed.style_edit_before.is_none());
        // Changed and changed back within the edit: no step either.
        edit(&mut ed, &|d| {
            d.corner_radius = 5.0;
            d.corner_radius = 0.0;
        });
        assert_eq!(label(&ed), start);

        edit(&mut ed, &|d| {
            if let Some(o) = d.get_mut(id) {
                o.style.width += 2.0;
            }
        });
        assert_eq!(label(&ed).as_deref(), Some("Change Style"));
        edit(&mut ed, &|d| {
            d.effects.push(peekture_doc::Effect::Border {
                width: 4.0,
                color: peekture_doc::Color::BLACK,
            });
        });
        assert_eq!(label(&ed).as_deref(), Some("Change Effects"));
        edit(&mut ed, &|d| d.canvas_color = peekture_doc::Color::RED);
        assert_eq!(label(&ed).as_deref(), Some("Change Effects"));
        edit(&mut ed, &|d| d.corner_radius = 6.0);
        assert_eq!(label(&ed).as_deref(), Some("Round Corners"));
    }

    /// UI code that closes the capture being dragged on and then panics:
    /// the capture after it took its place in the tab list, and the restore
    /// wrote the closed capture's document into it, with no undo step.
    #[test]
    fn a_panic_after_a_close_restores_no_other_capture() {
        let mut ed = Editor::default();
        ed.open(Document::new(image::RgbaImage::new(40, 30)), None);
        ed.open(Document::new(image::RgbaImage::new(50, 30)), None);
        ed.activate(0);
        let before = ed.doc().unwrap().clone();
        let id = ed.tab_mut().unwrap().doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(1.0, 1.0, 5.0, 5.0),
            },
            Style::default(),
        );
        ed.selected = Some(id);
        ed.drag = Drag::Create {
            before,
            id,
            start: Pt::new(1.0, 1.0),
        };
        let out = ed.guarded_ui("Canvas", |ed| {
            ed.close(0);
            panic!("boom");
        });
        assert!(out.is_none());
        assert_eq!(ed.tabs.len(), 1);
        let b = ed.doc().unwrap();
        assert_eq!((b.width(), b.objects.len()), (50, 0));
        assert_eq!(ed.selected, None, "the other capture's selection");
        assert!(matches!(ed.drag, Drag::None));

        // The same capture still shown: its selection comes back.
        let id = ed.tab_mut().unwrap().doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(1.0, 1.0, 5.0, 5.0),
            },
            Style::default(),
        );
        ed.selected = Some(id);
        let out = ed.guarded_ui("Canvas", |ed| {
            ed.selected = None;
            panic!("boom");
        });
        assert!(out.is_none());
        assert_eq!(ed.selected, Some(id), "its own selection");
    }

    #[test]
    fn closing_another_capture_keeps_the_active_one() {
        let width = |ed: &Editor| ed.doc().map(Document::width);
        let three = || {
            let mut ed = Editor::default();
            for w in [400, 500, 600] {
                ed.open(Document::new(image::RgbaImage::new(w, 300)), None);
            }
            ed
        };
        // Before the active one: the active capture moves down a place.
        let mut ed = three();
        ed.activate(1);
        ed.close(0);
        assert_eq!(width(&ed), Some(500));
        assert_eq!(ed.active, Some(0));
        // After it: nothing moves.
        let mut ed = three();
        ed.activate(1);
        ed.close(2);
        assert_eq!(width(&ed), Some(500));
        // The active one, last: the one before it shows.
        let mut ed = three();
        ed.close(2);
        assert_eq!(width(&ed), Some(500));
        // The active one, not last: the next one takes its place.
        let mut ed = three();
        ed.activate(1);
        ed.close(1);
        assert_eq!(width(&ed), Some(600));
        // The last capture: none is active.
        let mut ed = Editor::default();
        ed.open(Document::new(image::RgbaImage::new(400, 300)), None);
        ed.close(0);
        assert_eq!(ed.active, None);
    }

    /// Nothing is moved, drawn, nudged or pasted where the canvas cannot grow
    /// around it, for its size (a long capture, an object far to the side) or
    /// for memory: the capture, its undo steps, the selection and the clipboard
    /// stay as they were, and the status bar says why.
    #[test]
    fn what_the_canvas_cannot_grow_around_is_not_placed() {
        fn low() -> Option<peekture_engine::memory::MemoryStatus> {
            Some(peekture_engine::memory::MemoryStatus {
                available: 1 << 20,
                physical: 1 << 20,
                total: 8 << 30,
            })
        }
        type Free = fn() -> Option<peekture_engine::memory::MemoryStatus>;
        for (w, h, memory, far, why) in [
            (100, 100_000, (|| None) as Free, (5000.0, 0.0), "megapixels"),
            (3000, 300, low as Free, (0.0, 4000.0), "GB of memory"),
        ] {
            let far = Pt::new(far.0, far.1);
            let mut ed = Editor {
                memory,
                ..Editor::default()
            };
            ed.open(Document::new(image::RgbaImage::new(w, h)), None);
            let rect = Rect::from_xywh(20.0, 20.0, 30.0, 30.0);
            let mut id = 0;
            let shape = ObjectKind::Shape { rect };
            ed.edit("Add", |d| id = d.add(shape.clone(), Style::default()));
            ed.select_only(id);

            let check = |ed: &mut Editor, was: &Document, steps: usize, what: &str| {
                assert!(ed.doc().unwrap().same_as(was), "{what}");
                assert_eq!(size(ed), Some((w, h)), "{what}");
                let mut history = ed.tab().unwrap().history.clone();
                let mut doc = was.clone();
                for _ in 0..steps {
                    assert!(history.undo(&mut doc).unwrap().is_some(), "{what}");
                }
                assert!(history.undo(&mut doc).unwrap().is_none(), "{what}");
                let said = ed.status.take().map(|(s, _)| s).unwrap_or_default();
                assert!(said.contains(why), "{what}: {said}");
                assert_eq!(ed.selection(), [id], "{what}");
            };
            let was = ed.doc().unwrap().clone();
            ed.nudge(far);
            check(&mut ed, &was, 1, "nudged");
            ed.nudge(Pt::new(1.0, 0.0));
            ed.status = None;
            let was = ed.doc().unwrap().clone();
            ed.nudge(far);
            check(&mut ed, &was, 2, "nudged on");

            ed.tab_mut()
                .unwrap()
                .doc
                .get_mut(id)
                .unwrap()
                .translate(far);
            ed.drag = Drag::Move {
                before: was.clone(),
                id,
                start: Pt::new(30.0, 30.0),
                last: Pt::new(30.0, 30.0),
                moved: true,
                deselect: false,
                only: false,
            };
            ed.finish_interactions();
            check(&mut ed, &was, 2, "moved");

            let mut copy = was.get(id).unwrap().clone();
            copy.kind = ObjectKind::Shape {
                rect: Rect::from_xywh(0.0, 0.0, far.x.max(30.0), far.y.max(30.0)),
            };
            ed.clipboard_objects = vec![copy];
            let held = ed.clipboard_objects.clone();
            assert!(ed.paste_object());
            check(&mut ed, &was, 2, "pasted");
            assert_eq!(ed.clipboard_objects, held);
            if w == 3000 {
                // Out there since memory was short: it can be brought back.
                ed.tab_mut()
                    .unwrap()
                    .doc
                    .get_mut(id)
                    .unwrap()
                    .translate(far);
                let top = |ed: &Editor| ed.doc().unwrap().get(id).unwrap().bounds().min.y;
                let was = top(&ed);
                ed.nudge(Pt::new(0.0, -10.0));
                assert_eq!(top(&ed), was - 10.0);
            }
        }
    }

    /// An editor on a `w`×`h` capture, the Crop tool picked and a box drawn
    /// from 50,50 to 200,200.
    fn crop_rig(w: u32, h: u32) -> Editor {
        let mut ed = Editor {
            memory: || None,
            ..Editor::default()
        };
        ed.open(Document::new(image::RgbaImage::new(w, h)), None);
        canvas::select_tool(&mut ed, Tool::Crop);
        ed.crop = Some(Rect::from_xywh(50.0, 50.0, 150.0, 150.0));
        ed
    }

    fn size(ed: &Editor) -> Option<(u32, u32)> {
        ed.doc().map(|d| (d.width(), d.height()))
    }

    /// Closing the capture the box was drawn on drops it: Enter cropped the
    /// capture shown next with it. Closing another one keeps it.
    #[test]
    fn a_crop_box_goes_with_its_capture() {
        let mut ed = crop_rig(400, 300);
        ed.open(Document::new(image::RgbaImage::new(500, 300)), None);
        ed.crop = Some(Rect::from_xywh(50.0, 50.0, 150.0, 150.0));
        ed.close(0);
        assert!(ed.crop.is_some(), "another capture closed");
        ed.open(Document::new(image::RgbaImage::new(400, 300)), None);
        ed.activate(0);
        ed.crop = Some(Rect::from_xywh(50.0, 50.0, 150.0, 150.0));
        ed.close(0);
        assert_eq!(ed.crop, None);
        canvas::apply_crop(&mut ed);
        assert_eq!(size(&ed), Some((400, 300)));
    }

    /// Showing another capture, by switching or by opening one, drops the
    /// box: Enter would crop that capture to it.
    #[test]
    fn a_crop_box_goes_when_another_capture_is_shown() {
        let mut ed = crop_rig(400, 300);
        ed.open(Document::new(image::RgbaImage::new(500, 300)), None);
        ed.activate(0);
        ed.crop = Some(Rect::from_xywh(50.0, 50.0, 150.0, 150.0));
        ed.activate(0);
        assert!(ed.crop.is_some(), "the shown capture chosen again");
        ed.activate(1);
        assert_eq!(ed.crop, None, "switched");
        ed.crop = Some(Rect::from_xywh(50.0, 50.0, 150.0, 150.0));
        ed.open(Document::new(image::RgbaImage::new(600, 300)), None);
        assert_eq!(ed.crop, None, "opened");
        canvas::apply_crop(&mut ed);
        assert_eq!(size(&ed), Some((600, 300)));
    }

    /// A command that changes the image drops the box, whether or not the
    /// size changes: it lay over other pixels afterwards.
    #[test]
    fn a_crop_box_goes_with_a_change_of_the_image() {
        for (id, params) in [
            ("image.rotate", serde_json::json!({})),
            ("image.flipHorizontal", serde_json::json!({})),
            (
                "image.canvasSize",
                serde_json::json!({"left": 20, "right": -20}),
            ),
            ("image.resize", serde_json::json!({"width": 200})),
        ] {
            let mut ed = crop_rig(400, 300);
            ed.run(id, &params).unwrap();
            assert_eq!(ed.crop, None, "{id}");
            // Undone, the box drawn since goes too.
            ed.crop = Some(Rect::from_xywh(50.0, 50.0, 100.0, 100.0));
            ed.undo();
            assert_eq!(size(&ed), Some((400, 300)), "{id}");
            assert_eq!(ed.crop, None, "{id} undone");
        }
    }

    /// The canvas grown or shrunk around objects moves the image under the
    /// box: with objects selected under the Crop tool, moving them past the
    /// left edge moved what the box covers.
    #[test]
    fn a_crop_box_goes_when_the_canvas_fits_the_objects() {
        let mut ed = crop_rig(400, 300);
        let ids: Vec<u64> = (0..2)
            .map(|n| {
                ed.tab_mut().unwrap().doc.add(
                    ObjectKind::Shape {
                        rect: Rect::from_xywh(20.0 + 100.0 * n as f32, 20.0, 50.0, 50.0),
                    },
                    Style::default(),
                )
            })
            .collect();
        ed.select_many(&ids);
        assert_eq!(ed.selection().len(), 2);
        ed.set_tool(Tool::Crop);
        ed.crop = Some(Rect::from_xywh(50.0, 50.0, 150.0, 150.0));
        ed.edit("Nudge", |d| {
            for id in &ids {
                if let Some(o) = d.get_mut(*id) {
                    o.translate(Pt::new(-60.0, 0.0));
                }
            }
        });
        assert!(size(&ed).unwrap().0 > 400, "the canvas grew");
        assert_eq!(ed.crop, None);
    }

    /// Select All selects the image as one area and no object by itself,
    /// with objects on it or without, until something else is selected, the
    /// tool or the capture is another. The Selection tool keeps it, to move it.
    #[test]
    fn select_all_selects_the_whole_image() {
        type End = fn(&mut Editor);
        let ends: [(&str, End); 7] = [
            ("deselected", |ed| ed.clear_selection()),
            ("deselect command", |ed| {
                ed.run("edit.deselectAll", &Value::Null).unwrap();
            }),
            ("another tool", |ed| canvas::select_tool(ed, Tool::Text)),
            ("an object", |ed| {
                add_box(ed, 200.0, 100.0, 9.0, 9.0);
                let id = ed.doc().unwrap().objects[0].id;
                ed.select_only(id);
            }),
            ("another capture", |ed| ed.activate(0)),
            ("a new capture", |ed| {
                ed.open(Document::new(image::RgbaImage::new(5, 5)), None);
            }),
            ("closed", |ed| {
                ed.close(1);
            }),
        ];
        for objects in 0..3 {
            for (name, end) in &ends {
                let mut ed = crop_rig(400, 300);
                ed.open(Document::new(image::RgbaImage::new(400, 300)), None);
                ed.set_tool(Tool::Arrow);
                for i in 0..objects {
                    add_box(&mut ed, 20.0 + 100.0 * i as f32, 20.0, 50.0, 50.0);
                }
                assert!(!ed.everything_selected());
                ed.select_all();
                ed.select_all();
                assert!(ed.everything_selected(), "{objects}");
                assert!(ed.selection().is_empty(), "{objects}");
                assert_eq!(ed.target_tool(), Tool::Arrow, "its properties");
                canvas::select_tool(&mut ed, Tool::Selection);
                assert!(ed.everything_selected(), "{objects}: Selection tool");
                end(&mut ed);
                assert!(!ed.everything_selected(), "{objects} {name}");
                ed.clear_selection();
                assert!(!ed.everything_selected(), "{objects} {name}: came back");
            }
        }
    }

    /// Without room for the emptied image, Delete changes nothing and says why.
    #[test]
    fn a_refused_delete_says_why() {
        let mut ed = Editor {
            memory: || {
                Some(peekture_engine::memory::MemoryStatus {
                    available: 1 << 20,
                    physical: 1 << 20,
                    total: 8 << 30,
                })
            },
            ..Editor::default()
        };
        ed.open(Document::new(image::RgbaImage::new(5000, 4000)), None);
        let was = ed.doc().unwrap().clone();
        ed.select_all();
        ed.delete_selected();
        assert!(ed.doc().unwrap().same_as(&was));
        let (said, _) = ed.status.as_ref().unwrap();
        assert!(said.contains("memory"), "{said}");
    }

    /// The arrow keys move the whole image with the Selection tool only:
    /// picture and objects, which stay editable, in one undo step however
    /// often they are pressed; behind it is the canvas colour. What a crop
    /// cut off an object stays cut off.
    #[test]
    fn the_whole_image_is_nudged_with_the_selection_tool_only() {
        let mut ed = crop_rig(400, 300);
        let a = add_box(&mut ed, 20.0, 20.0, 50.0, 50.0);
        let b = add_box(&mut ed, 330.0, 200.0, 50.0, 50.0);
        add_box(&mut ed, 370.0, 20.0, 60.0, 50.0);
        crop_to(&mut ed, 0.0, 0.0, 400.0, 300.0);
        let was = ed.doc().unwrap().clone();
        assert!(was.objects[2].cut);
        let picture = peekture_render::flatten(&was);
        ed.set_tool(Tool::Move);
        ed.select_all();
        ed.nudge(Pt::new(5.0, 0.0));
        assert!(ed.doc().unwrap().same_as(&was), "moved with the Move tool");
        canvas::select_tool(&mut ed, Tool::Selection);
        ed.nudge(Pt::new(5.0, 0.0));
        ed.nudge(Pt::new(5.0, 0.0));
        let d = ed.doc().unwrap();
        let x = |id| d.get(id).unwrap().bounds().min.x;
        assert_eq!((x(a), x(b)), (30.0, 340.0));
        let now = peekture_render::flatten(d);
        assert_eq!(now.dimensions(), (410, 300));
        assert!((0..10).all(|x| now.get_pixel(x, 150).0[3] == 0));
        let moved = image::imageops::crop_imm(&now, 10, 0, 400, 300).to_image();
        assert!(moved == picture, "looks different");
        ed.undo();
        assert!(ed.doc().unwrap().same_as(&was), "one step");
    }

    fn add_box(ed: &mut Editor, x: f32, y: f32, w: f32, h: f32) -> u64 {
        let rect = Rect::from_xywh(x, y, w, h);
        let kind = ObjectKind::Shape { rect };
        let mut id = 0;
        ed.edit("Add Shape", |d| id = d.add(kind, Style::default()));
        id
    }

    /// Select All leaves Crop and drops its box, however many objects there
    /// are: nothing may be selected and changed under it.
    #[test]
    fn selecting_everything_under_crop_drops_the_box() {
        for n in 0..3 {
            let mut ed = crop_rig(400, 300);
            for i in 0..n {
                add_box(&mut ed, 20.0 + 100.0 * i as f32, 20.0, 50.0, 50.0);
            }
            ed.select_all();
            assert!(ed.everything_selected());
            assert_eq!((ed.tool, ed.crop.is_some()), (Tool::Move, false), "{n}");
        }
        // Another tool stays.
        let mut ed = crop_rig(400, 300);
        for x in [20.0, 120.0] {
            add_box(&mut ed, x, 20.0, 50.0, 50.0);
        }
        canvas::select_tool(&mut ed, Tool::Arrow);
        ed.select_all();
        assert_eq!(ed.tool, Tool::Arrow);
    }

    fn crop_to(ed: &mut Editor, x: f32, y: f32, w: f32, h: f32) {
        ed.set_tool(Tool::Crop);
        ed.crop = Some(Rect::from_xywh(x, y, w, h));
        canvas::apply_crop(ed);
    }

    /// Cropped, by the box or by the command, the image is as large as the
    /// box although an object reaches out of it, and stays so when it is
    /// selected, restyled or typed in, and whatever else is edited. Undo goes
    /// back step by step.
    #[test]
    fn a_cropped_image_is_as_large_as_the_box_and_stays_so() {
        for by_command in [false, true] {
            let mut ed = crop_rig(400, 300);
            let cut = add_box(&mut ed, 150.0, 100.0, 200.0, 20.0);
            let inside = add_box(&mut ed, 80.0, 80.0, 20.0, 20.0);
            let outside = add_box(&mut ed, 300.0, 20.0, 50.0, 20.0);
            let ids = |ed: &Editor| -> Vec<u64> {
                ed.doc().unwrap().objects.iter().map(|o| o.id).collect()
            };
            if by_command {
                let area = serde_json::json!({"x": 50, "y": 50, "width": 150, "height": 150});
                ed.run("image.crop", &area).unwrap();
            } else {
                crop_to(&mut ed, 50.0, 50.0, 150.0, 150.0);
            }
            let cropped = (Some((150, 150)), vec![cut, inside]);
            assert_eq!((size(&ed), ids(&ed)), cropped);
            for id in [inside, cut] {
                let style = serde_json::json!({ "ids": [id], "style": { "width": 12 } });
                ed.run("object.setStyle", &style).unwrap();
                ed.select_only(id);
                ed.begin_style_edit();
                ed.tab_mut().unwrap().doc.get_mut(id).unwrap().style.width = 20.0;
                ed.end_style_edit();
                assert_eq!(size(&ed), cropped.0);
            }
            ed.run("object.bringToFront", &Value::Null).unwrap();
            ed.select_only(inside);
            ed.nudge(Pt::new(0.0, 1.0));
            assert_eq!(size(&ed), cropped.0);
            assert!(ed.doc().unwrap().get(cut).unwrap().cut);
            for _ in 0..7 {
                ed.undo();
            }
            assert_eq!(size(&ed), Some((400, 300)));
            assert_eq!(ids(&ed), [cut, inside, outside]);
            ed.redo();
            assert_eq!((size(&ed), ids(&ed)), cropped);
        }
    }

    /// A cut off object moved by the arrow keys, or let go moved or resized,
    /// is an object like any other: the image grows to hold all of it. A
    /// crop that cut only its shadow makes no difference.
    #[test]
    fn a_cut_object_that_is_moved_or_resized_grows_the_image() {
        for w in [200.0, 48.0] {
            for how in ["nudge", "move", "handle", "interrupted"] {
                let mut ed = crop_rig(400, 300);
                let id = add_box(&mut ed, 150.0, 100.0, w, 20.0);
                crop_to(&mut ed, 50.0, 50.0, 150.0, 150.0);
                assert_eq!(size(&ed), Some((150, 150)), "{how}");
                ed.select_only(id);
                let before = ed.doc().unwrap().clone();
                let o = ed.tab_mut().unwrap().doc.get_mut(id).unwrap();
                match how {
                    "nudge" => ed.nudge(Pt::new(-1.0, 0.0)),
                    "handle" => {
                        let at = Pt::new(110.0, 60.0);
                        o.drag_handle(HandleId::Rect(peekture_doc::Handle::Left), at);
                        ed.commit_drag("Resize", before.clone());
                    }
                    _ => {
                        o.translate(Pt::new(-1.0, 0.0));
                        ed.drag = Drag::Move {
                            before: before.clone(),
                            id,
                            start: Pt::ZERO,
                            last: Pt::ZERO,
                            moved: true,
                            deselect: false,
                            only: false,
                        };
                        ed.finish_interactions();
                    }
                }
                let shift = if how == "handle" { 0.0 } else { 1.0 };
                let right = 100.0 + w - shift + peekture_render::SHADOW_REACH;
                assert_eq!(size(&ed), Some((right as u32, 150)), "{how} {w}");
                ed.undo();
                assert!(ed.doc().unwrap().same_as(&before), "{how}: one step");
            }
        }
    }

    /// Another object moved out of the image grows it, also over a cut one,
    /// and moved back it is as large as the crop box again. Cropped again,
    /// the cut object is cut anew, or whole again if it now lies in the box.
    #[test]
    fn a_cut_object_stays_cut_while_the_canvas_grows_and_shrinks() {
        let mut ed = crop_rig(400, 300);
        let cut = add_box(&mut ed, 150.0, 100.0, 80.0, 20.0);
        let other = add_box(&mut ed, 100.0, 60.0, 20.0, 20.0);
        crop_to(&mut ed, 50.0, 50.0, 150.0, 150.0);
        ed.select_only(other);
        ed.nudge(Pt::new(200.0, 0.0));
        assert!(size(&ed).unwrap().0 > 270);
        ed.nudge(Pt::new(-200.0, 0.0));
        assert_eq!(size(&ed), Some((150, 150)));
        crop_to(&mut ed, 90.0, 40.0, 20.0, 40.0);
        assert_eq!(size(&ed), Some((20, 40)));
        assert!(ed.doc().unwrap().get(cut).unwrap().cut);
        ed.undo();
        ed.select_only(other);
        ed.nudge(Pt::new(200.0, 0.0));
        let grown = size(&ed).unwrap();
        crop_to(&mut ed, 1.0, 1.0, grown.0 as f32 - 1.0, 149.0);
        assert!(!ed.doc().unwrap().get(cut).unwrap().cut);
    }

    /// The words of a cut off text box and its font size change without the
    /// image growing.
    #[test]
    fn typing_in_a_cut_text_box_leaves_the_image_size_alone() {
        let mut ed = crop_rig(400, 300);
        let mut id = 0;
        ed.edit("Add", |d| {
            let rect = Rect::from_xywh(100.0, 100.0, 200.0, 40.0);
            let text = "hello".into();
            id = d.add(ObjectKind::Text { rect, text }, Style::default());
        });
        crop_to(&mut ed, 50.0, 50.0, 150.0, 100.0);
        ed.begin_text_edit(id);
        ed.text_edit.as_mut().unwrap().buffer = "a line\n".repeat(9);
        ed.commit_text_edit();
        assert!(ed.doc().unwrap().get(id).unwrap().bounds().height() > 100.0);
        assert_eq!(size(&ed), Some((150, 100)));
        let style = serde_json::json!({ "ids": [id], "style": { "font_size": 60 } });
        ed.run("object.setStyle", &style).unwrap();
        assert_eq!(size(&ed), Some((150, 100)));
    }

    /// A duplicate or a pasted copy of a cut off object is cut off too, 16 px
    /// down-right as any copy, and the image keeps its size. One that would
    /// be nowhere to be seen, and one pasted into another capture, is whole:
    /// the image grows to show it.
    #[test]
    fn a_copy_of_a_cut_object_is_cut_too_and_always_shows() {
        for how in ["duplicate", "paste"] {
            // The left end shows 40 px of it, or 10.
            for (x, cut) in [(160.0, true), (190.0, false)] {
                let mut ed = crop_rig(400, 300);
                let id = add_box(&mut ed, x, 100.0, 180.0, 20.0);
                crop_to(&mut ed, 50.0, 50.0, 150.0, 150.0);
                let bounds = ed.doc().unwrap().bounds();
                ed.tab_mut().unwrap().view.visible = Some(bounds);
                ed.select_only(id);
                if how == "paste" {
                    ed.copy_selected();
                    ed.paste_object();
                } else {
                    ed.duplicate_selected();
                }
                let objects = &ed.doc().unwrap().objects;
                assert_eq!((objects[0].cut, objects[1].cut), (true, cut), "{how} {x}");
                if cut {
                    let at = objects[0].bounds().translate(Pt::new(16.0, 16.0));
                    assert_eq!(objects[1].bounds(), at, "{how}");
                    assert_eq!(size(&ed), Some((150, 150)), "{how}");
                } else {
                    assert!(size(&ed).unwrap().0 >= 180, "{how}");
                }
                ed.copy_selected();
                ed.open(Document::new(image::RgbaImage::new(90, 90)), None);
                ed.paste_object();
                assert!(!ed.doc().unwrap().objects[0].cut);
                assert!(size(&ed).unwrap().0 >= 180, "{how}: into another capture");
            }
        }
    }

    /// Canvas Size with negative sides is one step: undone, the size and all
    /// objects are back.
    #[test]
    fn a_smaller_canvas_is_undone_in_one_step() {
        let mut ed = crop_rig(400, 300);
        let cut = add_box(&mut ed, 100.0, 100.0, 290.0, 20.0);
        let far = add_box(&mut ed, 350.0, 200.0, 20.0, 20.0);
        let near = add_box(&mut ed, 200.0, 200.0, 20.0, 20.0);
        ed.select_only(far);
        let before = ed.doc().unwrap().clone();
        let sides = serde_json::json!({ "left": -150, "right": -100, "top": 10 });
        ed.run("image.canvasSize", &sides).unwrap();
        assert_eq!(size(&ed), Some((150, 310)));
        let ids: Vec<u64> = ed.doc().unwrap().objects.iter().map(|o| o.id).collect();
        assert_eq!(ids, [cut, near]);
        assert!(ed.selection().is_empty());
        ed.undo();
        assert!(ed.doc().unwrap().same_as(&before));
    }

    /// A style change while a text box is open is a step beneath the text
    /// edit: undo takes back the text, then the style, and never shows the
    /// half-typed text. "Change Style" was recorded from a state holding
    /// "hel", which the second undo brought back.
    #[test]
    fn a_style_change_while_typing_goes_beneath_the_text() {
        let mut ed = Editor {
            memory: || None,
            ..Editor::default()
        };
        ed.open(Document::new(image::RgbaImage::new(400, 300)), None);
        let id = ed.tab_mut().unwrap().doc.add(
            ObjectKind::Text {
                rect: Rect::from_xywh(50.0, 50.0, 120.0, 40.0),
                text: "hi".into(),
            },
            Style::default(),
        );
        let font = Style::default().font_size;
        ed.begin_text_edit(id);
        // Typing, as the canvas does it: the buffer, and the box live.
        let typed = |ed: &mut Editor, s: &str| {
            ed.text_edit.as_mut().unwrap().buffer = s.into();
            let o = ed.tab_mut().unwrap().doc.get_mut(id).unwrap();
            *o.text_mut().unwrap() = s.into();
        };
        typed(&mut ed, "hel");
        // A font size change from the side panel.
        ed.style_edit_before = Some(ed.doc().unwrap().clone());
        ed.tab_mut()
            .unwrap()
            .doc
            .get_mut(id)
            .unwrap()
            .style
            .font_size = font + 10.0;
        ed.end_style_edit();
        assert!(ed.text_edit.is_some(), "the text box stays open");
        typed(&mut ed, "hello");
        ed.commit_text_edit();

        let now = |ed: &Editor| {
            let o = ed.doc().unwrap().get(id).unwrap();
            (o.text().unwrap().to_owned(), o.style.font_size)
        };
        assert_eq!(now(&ed), ("hello".into(), font + 10.0));
        ed.undo();
        assert_eq!(
            now(&ed),
            ("hi".into(), font + 10.0),
            "undo takes back the text"
        );
        ed.undo();
        assert_eq!(now(&ed), ("hi".into(), font), "then the style");
        assert!(!ed.tab().unwrap().history.can_undo());
        ed.redo();
        ed.redo();
        assert_eq!(now(&ed), ("hello".into(), font + 10.0));
    }

    /// A shadow turned on while typing grows the canvas at once, even when
    /// the text box then closes unchanged.
    #[test]
    fn a_style_change_while_typing_grows_the_canvas() {
        let mut ed = Editor {
            memory: || None,
            ..Editor::default()
        };
        ed.open(Document::new(image::RgbaImage::new(400, 300)), None);
        let id = ed.tab_mut().unwrap().doc.add(
            ObjectKind::Text {
                rect: Rect::from_xywh(280.0, 200.0, 120.0, 100.0),
                text: "hi".into(),
            },
            Style {
                shadow: false,
                ..Style::default()
            },
        );
        ed.begin_text_edit(id);
        ed.style_edit_before = Some(ed.doc().unwrap().clone());
        let s = &mut ed.tab_mut().unwrap().doc.get_mut(id).unwrap().style;
        s.shadow = true;
        s.shadow_dir = [1, 1];
        ed.end_style_edit();
        assert_eq!(ed.tab().unwrap().history.undo_label(), Some("Change Style"));
        ed.commit_text_edit();
        let d = ed.doc().unwrap();
        assert!(
            d.width() > 400 && d.height() > 300,
            "{}x{}",
            d.width(),
            d.height()
        );
    }

    /// The state before it holds the picture: with no capture left, nothing
    /// drew the Number box, and it was kept for good.
    #[test]
    fn a_number_edit_ends_with_its_capture() {
        let mut ed = Editor::default();
        ed.open(Document::new(image::RgbaImage::new(100, 100)), None);
        let mut id = 0;
        ed.edit("Step", |d| {
            let kind = ObjectKind::Step {
                center: Pt::new(50.0, 50.0),
                number: 1,
                turn: peekture_doc::Object::STEP_TURN,
                stretch: None,
            };
            id = d.add(kind, Style::default());
        });
        ed.set_step_number(id, 2);
        assert!(ed.number_edit.is_some());
        ed.close(0);
        assert!(ed.number_edit.is_none());
    }

    /// The step stayed, and undo seemed to do nothing. Also when the canvas
    /// grew for it and shrank again.
    #[test]
    fn a_nudge_taken_back_is_no_step() {
        let mut ed = Editor {
            memory: || None,
            ..Editor::default()
        };
        ed.open(Document::new(image::RgbaImage::new(400, 300)), None);
        for x in [100.0, 360.0] {
            let rect = Rect::from_xywh(x, 100.0, 40.0, 40.0);
            ed.edit("Shape", |d| {
                d.add(ObjectKind::Shape { rect }, Style::default());
            });
            ed.selected = ed.doc().unwrap().objects.last().map(|o| o.id);
            let (was, state) = {
                let t = ed.tab().unwrap();
                (t.doc.clone(), t.history.state())
            };
            for d in [1.0, 10.0, -1.0, -10.0] {
                ed.nudge(Pt::new(d, 0.0));
                let grown = ed.doc().unwrap().width() > was.width();
                assert_eq!(grown, x > 300.0 && d != -10.0);
            }
            let t = ed.tab().unwrap();
            assert_eq!(t.history.undo_label(), Some("Shape"));
            assert_eq!(t.history.state(), state);
            assert!(t.doc.same_as(&was));

            // Saved in between, its file holds something else.
            ed.nudge(Pt::new(1.0, 0.0));
            ed.tab_mut().unwrap().mark_saved();
            ed.nudge(Pt::new(-1.0, 0.0));
            assert!(ed.tab().unwrap().unsaved());
        }
    }

    /// Arrow presses in a row are one undo step; another edit, an undo or
    /// another selection starts a new one. Each press was its own step, so
    /// holding an arrow key pushed the whole history out.
    #[test]
    fn nudges_in_a_row_are_one_undo_step() {
        let mut ed = Editor {
            memory: || None,
            ..Editor::default()
        };
        ed.open(Document::new(image::RgbaImage::new(400, 300)), None);
        let shape = |ed: &mut Editor, x: f32| {
            ed.tab_mut().unwrap().doc.add(
                ObjectKind::Shape {
                    rect: Rect::from_xywh(x, 100.0, 40.0, 40.0),
                },
                Style::default(),
            )
        };
        let a = shape(&mut ed, 100.0);
        let b = shape(&mut ed, 200.0);
        let x = |ed: &Editor, id: u64| ed.doc().unwrap().get(id).unwrap().bounds().min.x;
        let steps = |ed: &Editor| {
            let mut h = ed.tab().unwrap().history.clone();
            let mut d = ed.doc().unwrap().clone();
            let mut n = 0;
            while h.undo(&mut d).unwrap().is_some() {
                n += 1;
            }
            n
        };
        ed.selected = Some(a);
        for _ in 0..300 {
            ed.nudge(Pt::new(1.0, 0.0));
        }
        assert_eq!(x(&ed, a), 400.0);
        assert_eq!(steps(&ed), 1);
        ed.undo();
        assert_eq!(x(&ed, a), 100.0, "one undo takes back every press");
        ed.redo();
        assert_eq!(x(&ed, a), 400.0);

        // After an undo, a new step.
        ed.undo();
        ed.selected = Some(a);
        ed.nudge(Pt::new(1.0, 0.0));
        ed.nudge(Pt::new(1.0, 0.0));
        assert_eq!(steps(&ed), 1);
        assert_eq!(x(&ed, a), 102.0);
        // Another object: a new step.
        ed.selected = Some(b);
        ed.nudge(Pt::new(0.0, 1.0));
        assert_eq!(steps(&ed), 2);
        // Another edit in between: a new step.
        ed.edit("Other", |d| d.corner_radius += 1.0);
        ed.nudge(Pt::new(0.0, 1.0));
        assert_eq!(steps(&ed), 4);
        ed.undo();
        assert_eq!(ed.doc().unwrap().get(b).unwrap().bounds().min.y, 101.0);
        // A Nudge back on top after an undo: still a new step, which drops
        // the redo ("Later"), so it cannot bring back a stale state.
        ed.redo();
        ed.edit("Later", |d| d.corner_radius += 1.0);
        ed.undo();
        assert_eq!(ed.tab().unwrap().history.undo_label(), Some("Nudge"));
        ed.selected = Some(b);
        ed.nudge(Pt::new(0.0, 1.0));
        assert!(!ed.tab().unwrap().history.can_redo());
        assert_eq!(steps(&ed), 5);
    }

    /// A tool change drops the box and a crop drag still drawing it: a tool
    /// picked while the button was held (`tool.select` over the control
    /// channel) left the drag drawing a box under the new tool.
    #[test]
    fn a_crop_box_goes_with_its_tool() {
        let mut ed = crop_rig(400, 300);
        ed.drag = Drag::Crop {
            start: Pt::new(10.0, 10.0),
        };
        canvas::select_tool(&mut ed, Tool::Arrow);
        assert_eq!(ed.crop, None);
        assert!(matches!(ed.drag, Drag::None));
    }

    /// Enter or Crop with a box left under another tool does not crop.
    #[test]
    fn a_crop_box_crops_only_under_the_crop_tool() {
        let mut ed = crop_rig(400, 300);
        ed.tool = Tool::Move;
        canvas::apply_crop(&mut ed);
        assert_eq!(size(&ed), Some((400, 300)));
        assert_eq!(ed.crop, None);
        let mut ed = crop_rig(400, 300);
        canvas::apply_crop(&mut ed);
        assert_eq!(size(&ed), Some((150, 150)));
    }

    /// A box within a pixel of every edge is the whole image: Enter drops
    /// it. It went to the crop command, which records no step for the whole
    /// image, so the box stayed and Enter did nothing.
    #[test]
    fn a_crop_box_of_the_whole_image_goes_away() {
        let mut ed = crop_rig(400, 300);
        ed.crop = Some(Rect::new(Pt::new(0.3, 0.4), Pt::new(399.7, 299.6)));
        canvas::apply_crop(&mut ed);
        assert_eq!(size(&ed), Some((400, 300)));
        assert_eq!(ed.crop, None);
    }

    /// An edit that changes nothing leaves the capture saved and the redo
    /// step in place.
    #[test]
    fn an_edit_that_changes_nothing_leaves_the_capture_saved() {
        let mut ed = Editor {
            memory: || None,
            ..Editor::default()
        };
        ed.open(Document::new(image::RgbaImage::new(400, 300)), None);
        ed.edit("Corners", |d| d.corner_radius = 8.0);
        ed.undo();
        ed.tab_mut().unwrap().mark_saved();
        ed.edit("Nothing", |_| {});
        let before = ed.doc().unwrap().clone();
        ed.commit("Drag", before);
        let t = ed.tab().unwrap();
        assert!(!t.unsaved());
        assert!(t.history.can_redo());
    }

    /// A capture is unsaved only while it differs from what its file holds:
    /// undo or redo back to the saved state showed "•" and Close asked.
    #[test]
    fn undoing_to_the_saved_state_is_not_unsaved() {
        let mut ed = Editor {
            memory: || None,
            ..Editor::default()
        };
        let file = Some(PathBuf::from("a.peekture"));
        ed.open(Document::new(image::RgbaImage::new(400, 300)), file);
        let unsaved = |ed: &Editor| ed.tab().unwrap().unsaved();
        assert!(!unsaved(&ed), "just opened");
        ed.edit("One", |d| d.corner_radius = 8.0);
        assert!(unsaved(&ed));
        ed.undo();
        assert!(!unsaved(&ed), "back to the opened state");
        ed.redo();
        assert!(unsaved(&ed));
        ed.tab_mut().unwrap().mark_saved();
        ed.edit("Two", |d| d.corner_radius = 9.0);
        ed.edit("Three", |d| d.corner_radius = 10.0);
        ed.undo();
        assert!(unsaved(&ed), "one step past the saved state");
        ed.undo();
        assert!(!unsaved(&ed));
        ed.undo();
        assert!(unsaved(&ed), "one step before it");
        ed.redo();
        assert!(!unsaved(&ed));
        // Every step at once, and back one by one.
        ed.run("edit.revert", &Value::Null).unwrap();
        assert!(unsaved(&ed));
        ed.redo();
        assert!(!unsaved(&ed));
        ed.redo();
        assert!(unsaved(&ed));
        // As many steps as at the save, but others.
        ed.undo();
        ed.undo();
        ed.edit("Other", |d| d.corner_radius = 20.0);
        assert!(unsaved(&ed));
        // A recovered capture is in no file, whatever is undone.
        ed.tab_mut().unwrap().mark_unsaved();
        ed.undo();
        assert!(unsaved(&ed));
    }

    /// A slider dragged away and back leaves the capture saved; it left "•"
    /// with no step to undo. Saved halfway, the file holds the halfway state.
    #[test]
    fn a_live_change_taken_back_is_not_unsaved() {
        let mut ed = Editor {
            memory: || None,
            ..Editor::default()
        };
        let file = Some(PathBuf::from("a.peekture"));
        ed.open(Document::new(image::RgbaImage::new(400, 300)), file);
        let drag = |ed: &mut Editor, r: f32| {
            ed.begin_style_edit();
            let t = ed.tab_mut().unwrap();
            t.doc.corner_radius = r;
            t.previewed();
        };
        let unsaved = |ed: &Editor| ed.tab().unwrap().unsaved();
        drag(&mut ed, 5.0);
        assert!(unsaved(&ed), "while it moves");
        drag(&mut ed, 0.0);
        ed.end_style_edit();
        assert!(!unsaved(&ed), "taken back");
        assert!(!ed.tab().unwrap().history.can_undo());

        drag(&mut ed, 5.0);
        ed.end_style_edit();
        assert!(unsaved(&ed), "a step");
        ed.undo();
        assert!(!unsaved(&ed), "undone");

        drag(&mut ed, 5.0);
        ed.tab_mut().unwrap().mark_saved();
        assert!(!unsaved(&ed));
        drag(&mut ed, 0.0);
        ed.end_style_edit();
        assert!(unsaved(&ed), "the file holds radius 5");
    }

    /// A command or another capture during a slider drag ends it first: its
    /// step stays in its own capture, and undo takes it back like any other.
    /// The release found the capture back at its start and called it saved.
    #[test]
    fn a_held_style_edit_ends_before_what_comes_next() {
        let mut ed = Editor {
            memory: || None,
            ..Editor::default()
        };
        let file = Some(PathBuf::from("a.peekture"));
        ed.open(Document::new(image::RgbaImage::new(400, 300)), file);
        let drag = |ed: &mut Editor| {
            ed.begin_style_edit();
            let t = ed.tab_mut().unwrap();
            t.doc.corner_radius = 5.0;
            t.previewed();
        };
        drag(&mut ed);
        ed.undo();
        ed.end_style_edit();
        let t = ed.tab().unwrap();
        assert_eq!(t.doc.corner_radius, 0.0);
        assert!(!t.unsaved() && t.history.can_redo());

        drag(&mut ed);
        ed.open(Document::new(image::RgbaImage::new(50, 50)), None);
        ed.end_style_edit();
        let steps: Vec<bool> = ed.tabs.iter().map(|t| t.history.can_undo()).collect();
        assert_eq!(steps, [true, false]);
    }

    /// Text that ends as it was is no undo step, so the box goes back as
    /// well: it stayed as high as the longest text typed. A larger font set
    /// meanwhile is a step of its own, with the box it needs.
    #[test]
    fn a_box_that_grew_while_typing_goes_back_with_the_text() {
        let mut ed = Editor {
            memory: || None,
            ..Editor::default()
        };
        ed.open(Document::new(image::RgbaImage::new(400, 300)), None);
        let rect = Rect::from_xywh(50.0, 50.0, 120.0, 40.0);
        let style = Style {
            font_size: 14.0,
            ..Style::default()
        };
        let mut id = 0;
        ed.edit("Add", |d| {
            let text = "hi".into();
            id = d.add(ObjectKind::Text { rect, text }, style);
        });
        let bounds = |ed: &Editor| ed.doc().unwrap().get(id).unwrap().bounds();
        // Typing, as the canvas does it: the buffer, and the box live.
        let typed = |ed: &mut Editor, s: &str| {
            ed.text_edit.as_mut().unwrap().buffer = s.into();
            let o = ed.tab_mut().unwrap().doc.get_mut(id).unwrap();
            *o.text_mut().unwrap() = s.into();
            grow_text_box(o);
        };
        let label = |ed: &Editor| ed.tab().unwrap().history.undo_label().map(str::to_owned);
        ed.begin_text_edit(id);
        typed(&mut ed, "hi\n1\n2\n3\n4\n5");
        assert!(bounds(&ed).height() > rect.height());
        typed(&mut ed, "hi");
        ed.commit_text_edit();
        assert_eq!(bounds(&ed), rect);
        assert_eq!(label(&ed).as_deref(), Some("Add"));
        // Moved meanwhile, as when the canvas grows on the left: it stays there.
        ed.begin_text_edit(id);
        let by = Pt::new(7.0, 5.0);
        let tab = ed.tab_mut().unwrap();
        tab.doc.get_mut(id).unwrap().translate(by);
        ed.commit_text_edit();
        assert_eq!(bounds(&ed), rect.translate(by));
        let tab = ed.tab_mut().unwrap();
        tab.doc.get_mut(id).unwrap().translate(Pt::new(-7.0, -5.0));

        ed.begin_text_edit(id);
        ed.begin_style_edit();
        let t = ed.tab_mut().unwrap();
        t.doc.get_mut(id).unwrap().style.font_size = 60.0;
        t.previewed();
        ed.end_style_edit();
        ed.commit_text_edit();
        let area = |ed: &Editor| {
            let o = ed.doc().unwrap().get(id).unwrap();
            Object::text_area(&o.bounds(), &o.style).height()
        };
        assert!(area(&ed) >= 60.0, "{}", area(&ed));
        assert_eq!(label(&ed).as_deref(), Some("Change Style"));
        ed.undo();
        assert_eq!(bounds(&ed), rect);
    }

    /// The copy crash recovery holds of a half-done capture would make each
    /// dab of the eraser copy the image: a stroke is left out until it ends.
    #[test]
    fn an_eraser_stroke_is_not_half_done() {
        let mut ed = Editor {
            memory: || None,
            ..Editor::default()
        };
        ed.open(Document::new(image::RgbaImage::new(40, 30)), None);
        let id = ed.tab().unwrap().id;
        let before = ed.doc().unwrap().clone();
        let stroke = peekture_engine::ops::EraseStroke::new(&before);
        ed.tab_mut().unwrap().doc.corner_radius = 5.0;
        let last = Pt::new(1.0, 1.0);
        ed.drag = Drag::Erase {
            before: before.clone(),
            last,
            brush: canvas::eraser_brush(&Style::default()),
            stroke,
        };
        assert_eq!(ed.half_done(), None);
        // Any other drag counts once it changed something.
        ed.drag = Drag::Create {
            before,
            id: 1,
            start: last,
        };
        assert_eq!(ed.half_done(), Some(id));
        ed.tab_mut().unwrap().doc.corner_radius = 0.0;
        assert_eq!(ed.half_done(), None);
    }

    /// A nudge that joins the last one records no step, but changes the
    /// capture all the same.
    #[test]
    fn a_nudge_joining_a_saved_one_is_unsaved() {
        let mut ed = Editor {
            memory: || None,
            ..Editor::default()
        };
        ed.open(Document::new(image::RgbaImage::new(400, 300)), None);
        let rect = Rect::from_xywh(100.0, 100.0, 40.0, 40.0);
        let t = ed.tab_mut().unwrap();
        let id = t.doc.add(ObjectKind::Shape { rect }, Style::default());
        ed.selected = Some(id);
        ed.nudge(Pt::new(1.0, 0.0));
        ed.tab_mut().unwrap().mark_saved();
        ed.nudge(Pt::new(1.0, 0.0));
        assert!(ed.tab().unwrap().unsaved());
    }

    /// A crop refused for want of memory keeps its box, for when there is
    /// room: it went, and the user had to draw it again.
    #[test]
    fn a_crop_refused_for_memory_keeps_its_box() {
        fn low() -> Option<peekture_engine::memory::MemoryStatus> {
            Some(peekture_engine::memory::MemoryStatus {
                available: 1 << 20,
                physical: 1 << 20,
                total: 8 << 30,
            })
        }
        let mut ed = crop_rig(5000, 4000);
        let half = Rect::from_xywh(0.0, 0.0, 2500.0, 4000.0);
        ed.crop = Some(half);
        ed.memory = low;
        canvas::apply_crop(&mut ed);
        assert_eq!(size(&ed), Some((5000, 4000)));
        assert_eq!(ed.crop, Some(half));
        ed.memory = || None;
        canvas::apply_crop(&mut ed);
        assert_eq!(size(&ed), Some((2500, 4000)));
    }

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
