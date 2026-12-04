//! Snapshot-based undo/redo.
//!
//! A [`Document`] clone is cheap (pixels are behind `Arc`), so each history
//! entry simply stores the document as it was before an edit.

use peekture_doc::{Document, ObjectKind};
use std::collections::HashSet;
use std::sync::Arc;

/// Most bytes of pixels the undo steps may keep beyond those the document
/// shows now; the oldest steps go first, the last one always stays. Each
/// step that changes pixels (flip, crop, fill, the eraser, a canvas that
/// grows) kept a whole copy, up to 200 of them: 1.6 GB each at the largest
/// image allowed (`old_pixels_beyond_the_budget_are_dropped_oldest_first`).
pub const PIXEL_BUDGET: u64 = 1 << 30;

#[derive(Clone)]
struct Entry {
    label: String,
    doc: Document,
}

#[derive(Clone)]
pub struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    limit: usize,
    /// [`PIXEL_BUDGET`], smaller in tests.
    budget: u64,
}

impl Default for History {
    fn default() -> Self {
        Self::new(200)
    }
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit: limit.max(1),
            budget: PIXEL_BUDGET,
        }
    }

    /// Record `before` as the state preceding an edit called `label`, which
    /// made `now`.
    pub fn push(&mut self, label: impl Into<String>, before: Document, now: &Document) {
        self.undo.push(Entry {
            label: label.into(),
            doc: before,
        });
        self.redo.clear();
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        while self.undo.len() > 1 && self.kept_bytes(now) > self.budget {
            self.undo.remove(0);
        }
    }

    /// Bytes of the pixels the undo steps keep that `now` does not show.
    fn kept_bytes(&self, now: &Document) -> u64 {
        let shown: HashSet<usize> = pixels(now).map(|(p, _)| p).collect();
        let mut seen = HashSet::new();
        self.undo
            .iter()
            .flat_map(|e| pixels(&e.doc))
            .filter(|(p, _)| !shown.contains(p) && seen.insert(*p))
            .map(|(_, bytes)| bytes)
            .sum()
    }

    /// Restore the previous state into `current`. Returns the undone label.
    pub fn undo(&mut self, current: &mut Document) -> Option<String> {
        let e = self.undo.pop()?;
        let now = std::mem::replace(current, e.doc);
        self.redo.push(Entry {
            label: e.label.clone(),
            doc: now,
        });
        Some(e.label)
    }

    pub fn redo(&mut self, current: &mut Document) -> Option<String> {
        let e = self.redo.pop()?;
        let now = std::mem::replace(current, e.doc);
        self.undo.push(Entry {
            label: e.label.clone(),
            doc: now,
        });
        Some(e.label)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|e| e.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|e| e.label.as_str())
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

/// The pixel buffers of `doc` (base and image objects): each one's address,
/// to tell shared ones apart, and its size in bytes.
fn pixels(doc: &Document) -> impl Iterator<Item = (usize, u64)> + '_ {
    let images = doc.objects.iter().filter_map(|o| match &o.kind {
        ObjectKind::Image { pixels, .. } => Some(pixels),
        _ => None,
    });
    std::iter::once(&doc.base)
        .chain(images)
        .map(|p| (Arc::as_ptr(p) as usize, p.as_raw().len() as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use peekture_doc::{ObjectKind, Pt, Style};

    /// Steps that changed pixels keep a copy each: beyond the budget the
    /// oldest go, the last always stays. Pixels the document still shows, as
    /// after adding an object to a large image, cost nothing.
    #[test]
    fn old_pixels_beyond_the_budget_are_dropped_oldest_first() {
        let big = |v: u8| {
            Document::new(peekture_doc::RgbaImage::from_pixel(
                1000,
                1000,
                image::Rgba([v, 0, 0, 255]),
            ))
        };
        let mut h = History::new(200);
        h.budget = 10_000_000;
        let mut doc = big(0);
        for v in 1..=10 {
            let before = std::mem::replace(&mut doc, big(v));
            h.push(format!("fill {v}"), before, &doc);
        }
        // 4 MB each: two fit in 10 MB.
        assert_eq!(h.undo.len(), 2);
        assert_eq!(h.undo_label(), Some("fill 10"));
        // Object edits share the shown pixels: none of them is dropped.
        for i in 0..20 {
            let before = doc.clone();
            doc.add(
                ObjectKind::Step {
                    center: Pt::ZERO,
                    number: i,
                },
                Style::default(),
            );
            h.push("Add Step", before, &doc);
        }
        assert_eq!(h.undo.len(), 22);
        // The last pixel step stays however large it is.
        h.budget = 1;
        let before = std::mem::replace(&mut doc, big(99));
        h.push("fill 99", before, &doc);
        assert!(h.can_undo());
        assert_eq!(h.undo(&mut doc).as_deref(), Some("fill 99"));
    }

    #[test]
    fn undo_redo_round_trip() {
        let mut doc = Document::default();
        let mut h = History::default();
        let before = doc.clone();
        doc.add(
            ObjectKind::Step {
                center: Pt::ZERO,
                number: 1,
            },
            Style::default(),
        );
        h.push("Add Step", before, &doc);
        assert_eq!(doc.objects.len(), 1);
        assert_eq!(h.undo(&mut doc).as_deref(), Some("Add Step"));
        assert_eq!(doc.objects.len(), 0);
        assert_eq!(h.redo(&mut doc).as_deref(), Some("Add Step"));
        assert_eq!(doc.objects.len(), 1);
        assert!(!h.can_redo());
    }

    #[test]
    fn limit_drops_oldest() {
        let mut h = History::new(2);
        for i in 0..5 {
            h.push(format!("e{i}"), Document::default(), &Document::default());
        }
        assert_eq!(h.undo_label(), Some("e4"));
        let mut d = Document::default();
        h.undo(&mut d);
        h.undo(&mut d);
        assert!(!h.can_undo());
    }
}
