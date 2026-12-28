//! The Peekture document model.
//!
//! A [`Document`] is a base raster (the capture) plus a stack of editable
//! annotation [`Object`]s and a list of whole-image [`Effect`]s. It is plain
//! data: no rendering, no UI. Cloning is cheap because pixel buffers are
//! shared behind `Arc`, which is what the undo history relies on.

mod callout;
mod lens;
mod object;
mod step;
mod style;

pub use callout::{
    CalloutPart, CalloutTail, MAX_FOLD, MIN_FOLD, TIP_AHEAD, callout_fold, callout_parts,
    callout_text_rect, callout_tip,
};
pub use lens::lens_link;
pub use object::{HandleId, Object, ObjectKind, resize_factor};
pub use step::Badge;
pub use style::{
    ArrowCap, BlurMode, CalloutShape, Color, PointerStyle, ShapeKind, StampKind, StepLabel, Style,
};

pub use image::RgbaImage;
pub use peekture_geom::{Handle, Pt, Rect, bounds_of};

/// Longest image side Peekture makes or shows, in pixels: room for a
/// scrolling capture of a very long page.
pub const MAX_SIDE: u32 = 1_000_000;
/// Most pixels an image Peekture makes or shows may have: 1.6 GB as RGBA, the
/// same bound as 20 000 × 20 000 had. Memory, not shape, is what needs a cap:
/// a 1920 px wide capture may be about 208 000 px long.
pub const MAX_PIXELS: u64 = 400_000_000;

/// Largest object id a file may use: a JSON number holds each up to it
/// exactly, and no use of the program comes near.
pub const MAX_ID: u64 = 1 << 53;

/// Whether a `w` × `h` image is within [`MAX_SIDE`] and [`MAX_PIXELS`].
pub fn size_allowed(w: u64, h: u64) -> bool {
    let side = 1..=u64::from(MAX_SIDE);
    side.contains(&w) && side.contains(&h) && w.saturating_mul(h) <= MAX_PIXELS
}

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;

/// Whole-image effects, applied after annotations are composited.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Effect {
    Border {
        width: f32,
        color: Color,
    },
    Shadow {
        offset: f32,
        blur: f32,
        color: Color,
    },
    TornEdge {
        size: f32,
        top: bool,
        right: bool,
        bottom: bool,
        left: bool,
    },
    Grayscale,
    Sepia,
    Invert,
    ColorAdjust {
        brightness: f32,
        contrast: f32,
        saturation: f32,
    },
    CaptureInfo {
        text: String,
    },
    /// Always on one line.
    Watermark {
        text: String,
        opacity: f32,
        /// From the bottom left to the top right.
        #[serde(default)]
        diagonal: bool,
    },
}

impl Effect {
    pub fn name(&self) -> &'static str {
        match self {
            Effect::Border { .. } => "Border",
            Effect::Shadow { .. } => "Shadow",
            Effect::TornEdge { .. } => "Edges",
            Effect::Grayscale => "Grayscale",
            Effect::Sepia => "Sepia",
            Effect::Invert => "Invert",
            Effect::ColorAdjust { .. } => "Color Adjustments",
            Effect::CaptureInfo { .. } => "Capture Info",
            Effect::Watermark { .. } => "Watermark",
        }
    }

    /// Effects that operate on colors only (applied before geometric effects).
    pub fn is_color_filter(&self) -> bool {
        matches!(
            self,
            Effect::Grayscale | Effect::Sepia | Effect::Invert | Effect::ColorAdjust { .. }
        )
    }

    /// Scale the sizes in pixels by `s`, as resizing the image by `s` does:
    /// a border, a shadow or torn edges keep their size against the image.
    /// Capture Info and Watermark already follow the image's size.
    pub fn scale(&mut self, s: f32) {
        match self {
            Effect::Border { width, .. } => *width *= s,
            Effect::Shadow { offset, blur, .. } => {
                *offset *= s;
                *blur *= s;
            }
            Effect::TornEdge { size, .. } => *size *= s,
            Effect::Grayscale
            | Effect::Sepia
            | Effect::Invert
            | Effect::ColorAdjust { .. }
            | Effect::CaptureInfo { .. }
            | Effect::Watermark { .. } => {}
        }
    }
}

/// Information about where a capture came from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CaptureMeta {
    /// RFC 3339 timestamp.
    pub captured_at: Option<String>,
    /// Window title or application the capture was taken from.
    pub source: Option<String>,
    pub tags: Vec<String>,
}

/// A value in an opened file that this version of Peekture does not know. It
/// is written back when the document is saved, so a newer version's additions
/// are not lost (`what_a_file_has_beyond_this_version_is_kept` in
/// `peekture-io`).
#[derive(Clone, Debug, PartialEq)]
pub struct Unknown {
    /// The object it belongs to; `None` for the document.
    pub object: Option<u64>,
    /// The keys that lead to it from there.
    pub path: Vec<String>,
    pub json: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Document {
    /// The capture pixels (straight / non-premultiplied RGBA). The canvas size
    /// is always the size of this image.
    #[serde(skip, default = "empty_image")]
    pub base: Arc<RgbaImage>,
    pub objects: Vec<Object>,
    pub effects: Vec<Effect>,
    /// Rounded corners applied to the whole image, in pixels.
    pub corner_radius: f32,
    /// Color used when the canvas grows or pixels are removed.
    pub canvas_color: Color,
    pub meta: CaptureMeta,
    /// The original capture area inside an auto-extended canvas (`None` =
    /// the whole canvas). Auto-fit never shrinks the canvas below it.
    #[serde(default)]
    pub original: Option<Rect>,
    /// Whether outlines lie inside their rectangles; files from before that
    /// lack it ([`Document::take_outlines_inside`]).
    #[serde(default)]
    outlines_inside: bool,
    next_id: u64,
    #[serde(skip)]
    pub unknown: Arc<Vec<Unknown>>,
}

fn empty_image() -> Arc<RgbaImage> {
    Arc::new(RgbaImage::new(1, 1))
}

impl Default for Document {
    fn default() -> Self {
        Self::new(RgbaImage::from_pixel(
            800,
            600,
            image::Rgba([255, 255, 255, 255]),
        ))
    }
}

impl Document {
    pub fn new(base: RgbaImage) -> Self {
        Self {
            base: Arc::new(base),
            objects: Vec::new(),
            effects: Vec::new(),
            corner_radius: 0.0,
            canvas_color: Color::TRANSPARENT,
            meta: CaptureMeta::default(),
            original: None,
            outlines_inside: true,
            next_id: 1,
            unknown: Arc::default(),
        }
    }

    /// Brings a document from before outlines lay inside their rectangles up
    /// to date; it looks the same, but for text in a box too low for its
    /// outline and an outline that was cut off at the border.
    pub fn take_outlines_inside(&mut self) {
        if !std::mem::replace(&mut self.outlines_inside, true) {
            let canvas = self.bounds();
            for o in &mut self.objects {
                o.take_outline_inside(canvas);
            }
        }
    }

    pub fn width(&self) -> u32 {
        self.base.width()
    }

    pub fn height(&self) -> u32 {
        self.base.height()
    }

    pub fn bounds(&self) -> Rect {
        Rect::from_xywh(0.0, 0.0, self.width() as f32, self.height() as f32)
    }

    /// Whether `other` is this document unchanged: the same base pixels
    /// (shared, not compared: copied but not altered counts as a change) and
    /// everything else equal, image objects' pixels compared by value. A NaN
    /// in an object or effect counts as a change; the corner radius is
    /// compared by its bits.
    pub fn same_as(&self, other: &Document) -> bool {
        Arc::ptr_eq(&self.base, &other.base)
            && self.objects == other.objects
            && self.effects == other.effects
            && self.corner_radius.to_bits() == other.corner_radius.to_bits()
            && self.canvas_color == other.canvas_color
            && self.meta == other.meta
            && self.original == other.original
            && self.next_id == other.next_id
    }

    /// Scale everything drawn over the image by `sx` across and `sy` down,
    /// as resizing the image does: the objects' geometry and sizes, and the
    /// corner radius and effects by [`resize_factor`]. Left alone, a 10 ×
    /// shrink made the border, shadow, corners and blur 10 × bigger against
    /// the image (`resizing_scales_effects_corners_and_blur` in
    /// `peekture-engine`).
    pub fn scale_sizes(&mut self, sx: f32, sy: f32) {
        let s = resize_factor(sx, sy);
        for o in &mut self.objects {
            o.scale(sx, sy);
        }
        self.corner_radius *= s;
        for e in &mut self.effects {
            e.scale(s);
        }
    }

    /// Adds an object on top of the stack and returns its id.
    pub fn add(&mut self, kind: ObjectKind, style: Style) -> u64 {
        let id = self.alloc_id();
        self.objects.push(Object {
            id,
            kind,
            style,
            cut: false,
        });
        id
    }

    /// Adds a copy of `o`, cut off as `o` is, on top of the stack with an
    /// id of its own, and returns the id.
    pub fn add_copy(&mut self, mut o: Object) -> u64 {
        o.id = self.alloc_id();
        let id = o.id;
        self.objects.push(o);
        id
    }

    /// Objects moved, resized or reshaped since `before` are placed anew:
    /// no longer cut off at the edge of the image, which grows to fit them
    /// (`a_cut_object_that_is_moved_or_resized_grows_the_image` in
    /// `peekture-ui`).
    pub fn uncut_moved(&mut self, before: &Document) {
        for o in self.objects.iter_mut().filter(|o| o.cut) {
            if before.get(o.id).is_some_and(|was| was.kind != o.kind) {
                o.cut = false;
            }
        }
    }

    pub fn alloc_id(&mut self) -> u64 {
        // Ids may have been assigned by a loaded file; never hand out a duplicate.
        let max = self.objects.iter().map(|o| o.id).max().unwrap_or(0);
        // Ids of an opened file are at most [`MAX_ID`].
        self.next_id = self.next_id.max(max.saturating_add(1));
        let id = self.next_id;
        self.next_id = id.saturating_add(1);
        id
    }

    /// For a file just read: each object gets an id of its own, with room
    /// for more after it. Ids with none are all given anew, in the objects'
    /// order: the next object's id overflowed, and was then one already in
    /// use. Of objects with the same id the first keeps it: a click on
    /// another one selected, changed or deleted the first
    /// (`objects_of_a_file_with_one_id_get_their_own` in `peekture-io`).
    pub fn repair_ids(&mut self) {
        let max = self.objects.iter().map(|o| o.id).max().unwrap_or(0);
        if max.max(self.next_id) > MAX_ID {
            for (o, id) in self.objects.iter_mut().zip(1..) {
                o.id = id;
            }
            self.next_id = self.objects.len() as u64 + 1;
            // It names objects by the ids they had.
            self.unknown = Arc::default();
            return;
        }
        // Past every id: the new ones come from it.
        self.next_id = self.next_id.max(max + 1);
        let (mut seen, mut shared) = (HashSet::new(), HashSet::new());
        for o in &mut self.objects {
            if !seen.insert(o.id) {
                shared.insert(o.id);
                o.id = self.next_id;
                self.next_id += 1;
            }
        }
        if !shared.is_empty() {
            // Which of them it belonged to is not known any more.
            Arc::make_mut(&mut self.unknown)
                .retain(|u| u.object.is_none_or(|id| !shared.contains(&id)));
        }
    }

    pub fn get(&self, id: u64) -> Option<&Object> {
        self.objects.iter().find(|o| o.id == id)
    }

    /// See [`Object::align_to_pixels`].
    pub fn align_to_pixels(&mut self) {
        for o in &mut self.objects {
            o.align_to_pixels();
        }
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Object> {
        self.objects.iter_mut().find(|o| o.id == id)
    }

    pub fn remove(&mut self, id: u64) -> Option<Object> {
        let idx = self.objects.iter().position(|o| o.id == id)?;
        Some(self.objects.remove(idx))
    }

    /// Topmost object under `p`, with hit tolerance `tol` (document pixels).
    /// The part of one cut off at the edge of the image is not to be seen,
    /// nor picked: a click beside the image, to deselect, selected it.
    pub fn hit_test(&self, p: Pt, tol: f32) -> Option<u64> {
        let inside = self.bounds().contains(p);
        self.objects
            .iter()
            .rev()
            .find(|o| (inside || !o.cut) && o.hit_test(p, tol))
            .map(|o| o.id)
    }

    /// Next number for the Step tool.
    pub fn next_step_number(&self) -> u32 {
        self.objects
            .iter()
            .filter_map(|o| match o.kind {
                ObjectKind::Step { number, .. } => Some(number),
                _ => None,
            })
            .max()
            .map_or(1, |n: u32| n.saturating_add(1))
    }

    /// The font size, turn and stretch of the last step: the next one looks
    /// the same.
    pub fn last_step_pose(&self) -> Option<(f32, f32, Option<Pt>)> {
        self.objects.iter().rev().find_map(|o| match o.kind {
            ObjectKind::Step { turn, stretch, .. } => Some((o.style.font_size, turn, stretch)),
            _ => None,
        })
    }

    pub fn bring_to_front(&mut self, id: u64) {
        if let Some(o) = self.remove(id) {
            self.objects.push(o);
        }
    }

    pub fn send_to_back(&mut self, id: u64) {
        if let Some(o) = self.remove(id) {
            self.objects.insert(0, o);
        }
    }

    /// Mutable access to the base pixels (copy-on-write).
    pub fn base_mut(&mut self) -> &mut RgbaImage {
        Arc::make_mut(&mut self.base)
    }

    pub fn translate_objects(&mut self, d: Pt) {
        for o in &mut self.objects {
            o.translate(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_hit_test_finds_topmost() {
        let mut doc = Document::default();
        let a = doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
            },
            Style::default_for_fill(),
        );
        let b = doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(50.0, 50.0, 100.0, 100.0),
            },
            Style::default_for_fill(),
        );
        assert_ne!(a, b);
        assert_eq!(doc.hit_test(Pt::new(75.0, 75.0), 2.0), Some(b));
        assert_eq!(doc.hit_test(Pt::new(10.0, 10.0), 2.0), Some(a));
        doc.bring_to_front(a);
        assert_eq!(doc.hit_test(Pt::new(75.0, 75.0), 2.0), Some(a));
    }

    #[test]
    fn step_numbers_increment() {
        let mut doc = Document::default();
        assert_eq!(doc.next_step_number(), 1);
        doc.add(
            ObjectKind::Step {
                center: Pt::ZERO,
                number: 1,
                turn: Object::STEP_TURN,
                stretch: None,
            },
            Style::default(),
        );
        doc.add(
            ObjectKind::Step {
                center: Pt::ZERO,
                number: 2,
                turn: Object::STEP_TURN,
                stretch: None,
            },
            Style::default(),
        );
        assert_eq!(doc.next_step_number(), 3);
    }

    #[test]
    fn serde_round_trip() {
        let mut doc = Document::default();
        doc.add(
            ObjectKind::Arrow {
                a: Pt::new(1.0, 2.0),
                b: Pt::new(3.0, 4.0),
            },
            Style::default(),
        );
        doc.effects.push(Effect::Border {
            width: 4.0,
            color: Color::BLACK,
        });
        let json = serde_json::to_string(&doc).unwrap();
        let back: Document = serde_json::from_str(&json).unwrap();
        assert_eq!(back.objects, doc.objects);
        assert_eq!(back.effects, doc.effects);
    }
}
