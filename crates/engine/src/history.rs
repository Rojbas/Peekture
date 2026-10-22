//! Snapshot-based undo/redo.
//!
//! A [`Document`] clone is cheap (pixels are behind `Arc`), so each history
//! entry simply stores the document as it was before an edit.

use snapcraft_doc::Document;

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
        }
    }

    /// Record `before` as the state preceding an edit called `label`.
    pub fn push(&mut self, label: impl Into<String>, before: Document) {
        self.undo.push(Entry {
            label: label.into(),
            doc: before,
        });
        self.redo.clear();
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use snapcraft_doc::{ObjectKind, Pt, Style};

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
        h.push("Add Step", before);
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
            h.push(format!("e{i}"), Document::default());
        }
        assert_eq!(h.undo_label(), Some("e4"));
        let mut d = Document::default();
        h.undo(&mut d);
        h.undo(&mut d);
        assert!(!h.can_undo());
    }
}
