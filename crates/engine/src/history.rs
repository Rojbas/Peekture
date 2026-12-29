//! Snapshot-based undo/redo.
//!
//! A [`Document`] clone is cheap (pixels are behind `Arc`), so each history
//! entry simply stores the document as it was before an edit. The base image
//! of a state the document no longer shows is kept packed with lz4
//! (screenshots pack about 30 times smaller), each one standalone: a packed
//! step never refers to another state, so an edit made outside the history
//! (the canvas fitting itself to its objects) cannot spoil it.

use peekture_doc::{Document, ObjectKind, RgbaImage};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Most bytes of pixels the undo steps may keep beyond those the document
/// shows now, packed or not; the oldest steps go first, the last one always
/// stays. Unpacked, each step that changes pixels (flip, crop, fill, the
/// eraser, a canvas that grows) kept a whole copy: 1.6 GB each at the
/// largest image allowed (`old_pixels_beyond_the_budget_are_dropped_oldest_first`).
pub const PIXEL_BUDGET: u64 = 1 << 30;

/// Most bytes of the newest states not shown that stay unpacked, so undo on
/// a typical capture is as quick as a swap
/// (`a_small_capture_is_undone_without_unpacking`).
pub const LIVE_BUDGET: u64 = 256 << 20;

/// Bytes of image packed or unpacked as one piece, one per thread.
const CHUNK: usize = 4 << 20;

/// Packed to less than 1 / this of its size, or kept as it is: a photo packs
/// to about 97 %, which is not worth the time nor the second copy.
const MIN_RATIO: u64 = 3; // over 2: at least 1.5x smaller

/// A base image packed with lz4, in [`CHUNK`]s.
struct Packed {
    width: u32,
    height: u32,
    chunks: Vec<Box<[u8]>>,
}

impl Packed {
    fn bytes(&self) -> u64 {
        self.chunks.iter().map(|c| c.len() as u64).sum()
    }

    /// Bytes of the image unpacked.
    fn size(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height) * 4
    }
}

/// Where an entry's base image is. The entry's `doc.base` is always an empty
/// placeholder, so a document can only leave the history through
/// [`Entry::into_doc`], with its pixels.
#[derive(Clone)]
enum Kept {
    /// Not packed (yet).
    Live(Arc<RgbaImage>),
    Packed(Arc<Packed>),
    /// Unpacked again by an undo or redo; the packed bytes stay, so leaving
    /// the state again packs nothing.
    Both(Arc<RgbaImage>, Arc<Packed>),
    /// Does not pack well: kept as it is and never tried again.
    Raw(Arc<RgbaImage>),
}

impl Kept {
    fn live(&self) -> Option<&Arc<RgbaImage>> {
        match self {
            Kept::Live(l) | Kept::Both(l, _) | Kept::Raw(l) => Some(l),
            Kept::Packed(_) => None,
        }
    }

    fn packed(&self) -> Option<&Arc<Packed>> {
        match self {
            Kept::Packed(p) | Kept::Both(_, p) => Some(p),
            Kept::Live(_) | Kept::Raw(_) => None,
        }
    }
}

#[derive(Clone)]
struct Entry {
    label: String,
    /// Shared: every command copies the history first, to go back to should
    /// it panic, and copied the objects of all the steps with it
    /// (`a_copy_of_the_history_copies_no_object`).
    doc: Arc<Document>,
    kept: Kept,
    /// The id of the state `doc` is (see [`History::state`]).
    state: u64,
}

impl Entry {
    fn new(label: String, mut doc: Document, state: u64) -> Self {
        let base = std::mem::replace(&mut doc.base, placeholder());
        Self {
            label,
            doc: Arc::new(doc),
            kept: Kept::Live(base),
            state,
        }
    }

    /// The label and document, with `base`: the entry's own pixels,
    /// unpacked (see [`live_base`]).
    fn into_doc(self, base: Arc<RgbaImage>) -> (String, Document) {
        let mut doc = Arc::unwrap_or_clone(self.doc);
        doc.base = base;
        (self.label, doc)
    }
}

fn placeholder() -> Arc<RgbaImage> {
    Arc::new(RgbaImage::new(0, 0))
}

#[derive(Clone, Copy)]
enum Side {
    Undo,
    Redo,
}

/// See [`History::mark`]. A mark belongs to the history it was taken from;
/// a history is never replaced except by restoring a clone of itself (which
/// brings back its counts too).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pushes: u64,
    moves: u64,
    state: u64,
}

#[derive(Clone)]
pub struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    /// Steps recorded, and undos, redos, reverts and clears done: see
    /// [`History::roll_back_to`].
    pushes: u64,
    moves: u64,
    /// See [`History::state`].
    state: u64,
    /// The last id given to a state; none is given twice.
    last_state: u64,
    limit: usize,
    /// [`PIXEL_BUDGET`], smaller in tests.
    budget: u64,
    /// [`LIVE_BUDGET`], smaller in tests.
    live_budget: u64,
    /// Packing panics, to show a failure halfway leaves the history whole.
    #[cfg(test)]
    fail_packing: bool,
}

impl Default for History {
    fn default() -> Self {
        Self::new(200)
    }
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self::with_budgets(limit, PIXEL_BUDGET, LIVE_BUDGET)
    }

    /// A history with other budgets than [`PIXEL_BUDGET`] and [`LIVE_BUDGET`],
    /// for tests.
    #[doc(hidden)]
    pub fn with_budgets(limit: usize, pixels: u64, live: u64) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            pushes: 0,
            moves: 0,
            state: 0,
            last_state: 0,
            limit: limit.max(1),
            budget: pixels,
            live_budget: live,
            #[cfg(test)]
            fail_packing: false,
        }
    }

    /// Record `before` as the state preceding an edit called `label`, which
    /// made `now`; whether it was recorded. An edit that changed nothing is
    /// not: it made an undo step that undid nothing and threw the redo steps
    /// away (Canvas Size with every side 0, a crop of the whole image, a
    /// style set to what it was: `an_edit_that_changes_nothing_is_no_step`).
    pub fn push(&mut self, label: impl Into<String>, before: Document, now: &Document) -> bool {
        if now.same_as(&before) {
            return false;
        }
        self.undo.push(Entry::new(label.into(), before, self.state));
        self.touch();
        // Counted once the entry is there and before packing, which may
        // fail: a roll back then takes exactly this entry.
        self.pushes += 1;
        self.redo.clear();
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        self.settle(now);
        true
    }

    /// The id of the state the document is in. Undo and redo bring a state's
    /// id back with it, so a capture is unsaved exactly when this is not the
    /// id it was saved at (`undoing_to_the_saved_state_is_not_unsaved`).
    pub fn state(&self) -> u64 {
        self.state
    }

    /// The document changed without a step of its own (a live preview, a
    /// nudge joining the last one): it is in a new state.
    pub fn touch(&mut self) {
        self.last_state += 1;
        self.state = self.last_state;
    }

    /// The document is back in `state`, an id [`History::state`] gave, or
    /// the step pushed next starts there: a live preview ended.
    pub fn return_to(&mut self, state: u64) {
        self.state = state;
    }

    /// Bytes an undo needs to unpack its state (0 when it is not packed).
    /// What it costs in all is more: the state it leaves stays until the
    /// next frame, and a document with objects is rendered anew.
    pub fn undo_needs(&self) -> u64 {
        needs(self.undo.last())
    }

    pub fn redo_needs(&self) -> u64 {
        needs(self.redo.last())
    }

    /// Bytes [`History::revert`] needs to unpack.
    pub fn revert_needs(&self) -> u64 {
        needs(self.undo.first())
    }

    /// Restore the previous state into `current`. Returns the undone label;
    /// an error (nothing changed) when its pixels cannot be unpacked.
    pub fn undo(&mut self, current: &mut Document) -> Result<Option<String>, String> {
        self.step(Side::Undo, current)
    }

    pub fn redo(&mut self, current: &mut Document) -> Result<Option<String>, String> {
        self.step(Side::Redo, current)
    }

    fn step(&mut self, side: Side, current: &mut Document) -> Result<Option<String>, String> {
        let Some(top) = self.stack(side).len().checked_sub(1) else {
            return Ok(None);
        };
        self.unpack_at(side, top)?;
        let base = live_base(self.stack(side).get(top))?;
        // Counted only when the history really moves: an undo with nothing
        // to undo, or one that fails, must not block a roll back.
        self.moves += 1;
        let Some(e) = self.stack_mut(side).pop() else {
            return Ok(None);
        };
        let left = std::mem::replace(&mut self.state, e.state);
        let (label, doc) = e.into_doc(base);
        let now = std::mem::replace(current, doc);
        let other = match side {
            Side::Undo => Side::Redo,
            Side::Redo => Side::Undo,
        };
        self.stack_mut(other)
            .push(Entry::new(label.clone(), now, left));
        self.settle(current);
        Ok(Some(label))
    }

    /// Undo every step at once, unpacking only the first state. Returns how
    /// many steps were undone; redo brings them back one by one.
    pub fn revert(&mut self, current: &mut Document) -> Result<usize, String> {
        if self.undo.is_empty() {
            return Ok(0);
        }
        self.unpack_at(Side::Undo, 0)?;
        let base = live_base(self.undo.first())?;
        self.moves += 1;
        let mut steps = std::mem::take(&mut self.undo).into_iter();
        let Some(first) = steps.next() else {
            return Ok(0);
        };
        let left = std::mem::replace(&mut self.state, first.state);
        let (first_label, start) = first.into_doc(base);
        // Step i's redo entry holds the state after it: the state before
        // step i + 1, or the current one after the last step.
        let mut labels = vec![first_label];
        let mut afters = Vec::new();
        for mut e in steps {
            labels.push(std::mem::take(&mut e.label));
            afters.push(e);
        }
        let now = std::mem::replace(current, start);
        afters.push(Entry::new(String::new(), now, left));
        let n = afters.len();
        for (mut e, label) in afters.into_iter().zip(labels).rev() {
            e.label = label;
            self.redo.push(e);
        }
        self.settle(current);
        Ok(n)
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
        self.moves += 1;
        self.undo.clear();
        self.redo.clear();
    }

    /// Where the history stands, for [`History::roll_back_to`]. Cheap: taken
    /// every frame, where a copy of the history (up to [`PIXEL_BUDGET`] of
    /// packed pixels) would not be.
    pub fn mark(&self) -> Mark {
        Mark {
            pushes: self.pushes,
            moves: self.moves,
            state: self.state,
        }
    }

    /// Take back the steps recorded since `mark` (a mark of this history).
    /// New steps land only at the end and old ones leave only from the
    /// front, so the last ones are the new ones. False when an undo, redo,
    /// revert or clear ran since: the history is left as it is, which at
    /// worst skips a state or keeps a step that changes nothing (each step
    /// is a whole snapshot), where clearing it would lose every step. The
    /// redo steps a recorded step dropped stay dropped. No packing here: it
    /// runs in panic recovery, which is not guarded itself.
    pub fn roll_back_to(&mut self, mark: Mark) -> bool {
        if self.moves != mark.moves {
            // The document goes back to the mark all the same, a state no
            // entry here is known to hold: a new one, so it counts as unsaved.
            self.touch();
            return false;
        }
        let added = self.pushes.saturating_sub(mark.pushes);
        let added = usize::try_from(added).unwrap_or(usize::MAX);
        self.undo.truncate(self.undo.len().saturating_sub(added));
        // Back to the mark's count, so an outer mark still holds.
        self.pushes = mark.pushes;
        self.state = mark.state;
        true
    }

    /// Drops the last step (one more reason besides a full history that a
    /// step from before a [`Mark`] may be gone) when what followed took it back: `now` is as it
    /// was before that step, and is in that state again. Whether it was so.
    pub fn drop_step_taken_back(&mut self, now: &mut Document) -> bool {
        let Some(e) = self.undo.last() else {
            return false;
        };
        let Some(base) = e.kept.live() else {
            return false;
        };
        let mut was = Document::clone(&e.doc);
        // The pixels last: a canvas that grew and shrank again has a copy.
        was.base = now.base.clone();
        if !now.same_as(&was) || (!Arc::ptr_eq(base, &now.base) && *base != now.base) {
            return false;
        }
        now.base = base.clone();
        self.state = e.state;
        self.undo.pop();
        self.pushes = self.pushes.saturating_sub(1);
        true
    }

    fn stack(&self, side: Side) -> &Vec<Entry> {
        match side {
            Side::Undo => &self.undo,
            Side::Redo => &self.redo,
        }
    }

    fn stack_mut(&mut self, side: Side) -> &mut Vec<Entry> {
        match side {
            Side::Undo => &mut self.undo,
            Side::Redo => &mut self.redo,
        }
    }

    /// Unpack the pixels of the entry at `side`/`i` when they are packed, and
    /// hand them to every entry holding the same packed bytes.
    fn unpack_at(&mut self, side: Side, i: usize) -> Result<(), String> {
        let Some(Kept::Packed(p)) = self.stack(side).get(i).map(|e| &e.kept) else {
            return Ok(());
        };
        let p = p.clone();
        let img = unpack(&p)?;
        for e in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            if let Kept::Packed(q) = &e.kept
                && Arc::ptr_eq(q, &p)
            {
                e.kept = Kept::Both(img.clone(), p.clone());
            }
        }
        Ok(())
    }

    /// Pack what is not shown beyond the live budget, then drop the oldest
    /// steps beyond the pixel budget. Called after every change of the
    /// history, and when the document's base changed outside it (the canvas
    /// fitting itself to its objects).
    ///
    /// Everything that can fail or take long (packing) happens before the
    /// entries change, and each entry changes in one assignment: a panic
    /// halfway leaves the history as it was
    /// (`a_failure_while_packing_leaves_the_history_whole`).
    pub fn settle(&mut self, now: &Document) {
        // States nearest the current one first: they stay unpacked.
        let mut order = Vec::new();
        let (u, r) = (self.undo.len(), self.redo.len());
        for k in 1..=u.max(r) {
            if let Some(i) = u.checked_sub(k) {
                order.push((Side::Undo, i));
            }
            if let Some(i) = r.checked_sub(k) {
                order.push((Side::Redo, i));
            }
        }
        // Entries holding the same pixels (by their live or packed buffer)
        // are decided together. Every buffer is held by an entry here, so no
        // address is reused while this runs.
        let mut groups: Vec<Group> = Vec::new();
        let mut by_ptr: HashMap<usize, usize> = HashMap::new();
        for &(side, i) in &order {
            let Some(e) = self.stack(side).get(i) else {
                continue;
            };
            let keys = [
                e.kept.live().map(|l| Arc::as_ptr(l) as usize),
                e.kept.packed().map(|p| Arc::as_ptr(p) as usize),
            ];
            let found = keys.iter().flatten().find_map(|k| by_ptr.get(k).copied());
            let g = found.unwrap_or_else(|| {
                groups.push(Group::default());
                groups.len() - 1
            });
            for k in keys.into_iter().flatten() {
                by_ptr.insert(k, g);
            }
            if let Some(grp) = groups.get_mut(g) {
                grp.members.push((side, i));
                if grp.live.is_none() {
                    grp.live = e.kept.live().cloned();
                }
                if grp.packed.is_none() {
                    grp.packed = e.kept.packed().cloned();
                }
                grp.raw |= matches!(e.kept, Kept::Raw(_));
            }
        }
        // Decide (and pack) first...
        let mut live_sum = 0u64;
        let mut decided = Vec::with_capacity(groups.len());
        for g in &groups {
            let kept = match (&g.live, &g.packed) {
                (None, Some(p)) => Kept::Packed(p.clone()),
                (None, None) => continue,
                (Some(l), p) => {
                    let bytes = l.as_raw().len() as u64;
                    let shown = Arc::ptr_eq(l, &now.base);
                    if g.raw {
                        Kept::Raw(l.clone())
                    } else if shown || live_sum.saturating_add(bytes) <= self.live_budget {
                        if !shown {
                            live_sum += bytes;
                        }
                        match p {
                            Some(p) => Kept::Both(l.clone(), p.clone()),
                            None => Kept::Live(l.clone()),
                        }
                    } else if let Some(p) = p {
                        Kept::Packed(p.clone())
                    } else {
                        match self.pack(l) {
                            Some(p) => Kept::Packed(Arc::new(p)),
                            None => Kept::Raw(l.clone()),
                        }
                    }
                }
            };
            decided.push((&g.members, kept));
        }
        // ...then apply, which cannot fail.
        let decided: Vec<(Vec<(Side, usize)>, Kept)> =
            decided.into_iter().map(|(m, k)| (m.clone(), k)).collect();
        for (members, kept) in decided {
            for (side, i) in members {
                if let Some(e) = self.stack_mut(side).get_mut(i) {
                    e.kept = kept.clone();
                }
            }
        }
        while self.undo.len() > 1 && self.kept_bytes(now) > self.budget {
            self.undo.remove(0);
        }
    }

    fn pack(&self, img: &RgbaImage) -> Option<Packed> {
        #[cfg(test)]
        self.packing_hook();
        pack(img)
    }

    #[cfg(test)]
    fn packing_hook(&self) {
        assert!(!self.fail_packing, "packing failed (test)");
    }

    /// Bytes of the pixels the undo steps keep that `now` does not show:
    /// unpacked and packed, each buffer once.
    fn kept_bytes(&self, now: &Document) -> u64 {
        let shown: HashSet<usize> = std::iter::once(Arc::as_ptr(&now.base) as usize)
            .chain(object_pixels(now).map(|(p, _)| p))
            .collect();
        let mut seen = HashSet::new();
        let mut sum = 0u64;
        for e in &self.undo {
            if let Some(l) = e.kept.live() {
                let p = Arc::as_ptr(l) as usize;
                if !shown.contains(&p) && seen.insert(p) {
                    sum += l.as_raw().len() as u64;
                }
            }
            if let Some(k) = e.kept.packed()
                && seen.insert(Arc::as_ptr(k) as usize)
            {
                sum += k.bytes();
            }
            for (p, bytes) in object_pixels(&e.doc) {
                if !shown.contains(&p) && seen.insert(p) {
                    sum += bytes;
                }
            }
        }
        sum
    }
}

/// Entries holding the same pixels, and what they hold between them.
#[derive(Default)]
struct Group {
    members: Vec<(Side, usize)>,
    live: Option<Arc<RgbaImage>>,
    packed: Option<Arc<Packed>>,
    raw: bool,
}

/// The unpacked pixels of `e`, which [`History::unpack_at`] made sure of.
fn live_base(e: Option<&Entry>) -> Result<Arc<RgbaImage>, String> {
    e.and_then(|e| e.kept.live().cloned())
        .ok_or_else(|| "The pixels of this step are missing.".to_string())
}

fn needs(e: Option<&Entry>) -> u64 {
    match e.map(|e| &e.kept) {
        Some(Kept::Packed(p)) => p.size(),
        _ => 0,
    }
}

/// Pack `img`, a batch of chunks (one a thread) at a time; `None` as soon
/// as it does not pack to less than 2 / [`MIN_RATIO`] of its size, so a
/// photo costs one batch, not a second copy.
fn pack(img: &RgbaImage) -> Option<Packed> {
    let raw = img.as_raw();
    let batch = CHUNK.saturating_mul(rayon::current_num_threads().max(1));
    let (mut chunks, mut done, mut packed) = (Vec::new(), 0u64, 0u64);
    for part in raw.chunks(batch) {
        let out: Vec<Box<[u8]>> = part
            .par_chunks(CHUNK)
            .map(|c| lz4_flex::block::compress(c).into_boxed_slice())
            .collect();
        done += part.len() as u64;
        packed += out.iter().map(|c| c.len() as u64).sum::<u64>();
        chunks.extend(out);
        if packed.saturating_mul(MIN_RATIO) > done.saturating_mul(2) {
            return None;
        }
    }
    Some(Packed {
        width: img.width(),
        height: img.height(),
        chunks,
    })
}

/// The image `p` holds. Every chunk must unpack to exactly its part: a
/// mismatch is an error, never a picture with wrong pixels; so is too little
/// memory, instead of the abort of a failed allocation.
fn unpack(p: &Packed) -> Result<Arc<RgbaImage>, String> {
    let missing = || "The pixels of this step are damaged.".to_string();
    let len = usize::try_from(p.size()).map_err(|_| missing())?;
    let mut buf: Vec<u8> = Vec::new();
    buf.try_reserve_exact(len)
        .map_err(|_| "There is not enough memory to undo this step.".to_string())?;
    buf.resize(len, 0);
    if buf.chunks(CHUNK).count() != p.chunks.len() {
        return Err(missing());
    }
    buf.par_chunks_mut(CHUNK)
        .zip(p.chunks.par_iter())
        .try_for_each(
            |(out, packed)| match lz4_flex::block::decompress_into(packed, out) {
                Ok(n) if n == out.len() => Ok(()),
                _ => Err(()),
            },
        )
        .map_err(|()| missing())?;
    RgbaImage::from_raw(p.width, p.height, buf)
        .map(Arc::new)
        .ok_or_else(missing)
}

/// The pixel buffers of `doc`'s image objects: each one's address, to tell
/// shared ones apart, and its size in bytes.
fn object_pixels(doc: &Document) -> impl Iterator<Item = (usize, u64)> + '_ {
    doc.objects
        .iter()
        .filter_map(|o| match &o.kind {
            ObjectKind::Image { pixels, .. } => Some(pixels),
            _ => None,
        })
        .map(|p| (Arc::as_ptr(p) as usize, p.as_raw().len() as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use peekture_doc::{ObjectKind, Pt, Style};

    /// An image that does not pack: every byte from a pseudo-random sequence.
    fn noise(w: u32, h: u32, seed: u32) -> RgbaImage {
        let mut x = seed.wrapping_mul(2_654_435_761) | 1;
        RgbaImage::from_fn(w, h, |_, _| {
            let mut px = [0u8; 4];
            for b in &mut px {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                *b = x as u8;
            }
            image::Rgba(px)
        })
    }

    /// Something like a screenshot: flat panels, rows of "text", a few
    /// colours. 1200 × 1000 is more than one chunk, and not a whole number of
    /// them.
    fn screenshot() -> RgbaImage {
        RgbaImage::from_fn(1200, 1000, |x, y| {
            let panel = if x < 240 {
                [240, 240, 245]
            } else {
                [255, 255, 255]
            };
            let text = y % 24 < 12 && (x / 7 + y / 24) % 5 != 0 && x % 7 < 5;
            let [r, g, b] = if text {
                [30, 30, (y % 200) as u8]
            } else {
                panel
            };
            image::Rgba([r, g, b, 255])
        })
    }

    /// Fill a 40 × 40 square: the edit a fill or an eraser stroke makes.
    fn fill(doc: &mut Document, i: u32) {
        let img = doc.base_mut();
        let (x0, y0) = ((i * 37) % 1100, (i * 53) % 900);
        for y in y0..y0 + 40 {
            for x in x0..x0 + 40 {
                img.put_pixel(x, y, image::Rgba([i as u8, 200, 0, 255]));
            }
        }
    }

    fn step(doc: &mut Document, h: &mut History, i: u32) {
        let before = doc.clone();
        fill(doc, i);
        assert!(h.push(format!("fill {i}"), before, doc));
    }

    /// Each step that changes pixels kept a whole copy: with a 10 MB budget,
    /// a 4.8 MB capture could undo two of them. Packed, all 30 stay, and each
    /// undo and redo gives back exactly the pixels it had.
    #[test]
    fn pixel_steps_on_a_screenshot_stay_undoable_far_past_the_budget() {
        let mut h = History::with_budgets(200, 10_000_000, 0);
        let mut doc = Document::new(screenshot());
        let mut states = vec![doc.base.as_raw().clone()];
        for i in 0..30 {
            step(&mut doc, &mut h, i);
            states.push(doc.base.as_raw().clone());
        }
        let mut undone = 0;
        while h.undo(&mut doc).unwrap().is_some() {
            undone += 1;
            assert!(
                doc.base.as_raw() == &states[30 - undone],
                "undo {undone} changed pixels"
            );
        }
        assert_eq!(undone, 30);
        while h.redo(&mut doc).unwrap().is_some() {
            undone -= 1;
            assert!(
                doc.base.as_raw() == &states[30 - undone],
                "redo to {undone} changed pixels"
            );
        }
        assert_eq!(undone, 0);
    }

    /// Steps that changed pixels keep a copy each: beyond the budget the
    /// oldest go, the last always stays. Pixels the document still shows, as
    /// after adding an object to a large image, cost nothing. A photo does
    /// not pack, so it costs what it did unpacked.
    #[test]
    fn old_pixels_beyond_the_budget_are_dropped_oldest_first() {
        let big = |v: u32| Document::new(noise(1000, 1000, v));
        let mut h = History::with_budgets(200, 10_000_000, 0);
        let mut doc = big(0);
        for v in 1..=10 {
            let before = std::mem::replace(&mut doc, big(v));
            assert!(h.push(format!("fill {v}"), before, &doc));
        }
        // 4 MB each: two fit in 10 MB.
        assert_eq!(h.undo.len(), 2);
        assert_eq!(h.undo_label(), Some("fill 10"));
        assert!(h.undo.iter().all(|e| matches!(e.kept, Kept::Raw(_))));
        // Object edits share the shown pixels: none of them is dropped.
        for i in 0..20 {
            let before = doc.clone();
            doc.add(
                ObjectKind::Step {
                    center: Pt::ZERO,
                    number: i,
                    turn: peekture_doc::Object::STEP_TURN,
                    stretch: None,
                },
                Style::default(),
            );
            assert!(h.push("Add Step", before, &doc));
        }
        assert_eq!(h.undo.len(), 22);
        // The last pixel step stays however large it is.
        h.budget = 1;
        let before = std::mem::replace(&mut doc, big(99));
        assert!(h.push("fill 99", before, &doc));
        assert!(h.can_undo());
        assert_eq!(h.undo(&mut doc).unwrap().as_deref(), Some("fill 99"));
    }

    /// The copy taken before every command shares the document of each step,
    /// also once the history packs, records and undoes steps beside it, and
    /// still holds them all.
    #[test]
    fn a_copy_of_the_history_copies_no_object() {
        let mut h = History::with_budgets(200, PIXEL_BUDGET, 0);
        let mut doc = Document::new(RgbaImage::new(64, 64));
        let center = Pt::ZERO;
        for number in 0..1000 {
            let (turn, stretch) = (peekture_doc::Object::STEP_TURN, None);
            let kind = ObjectKind::Step {
                center,
                number,
                turn,
                stretch,
            };
            doc.add(kind, Style::default());
        }
        for i in 0..200 {
            let before = doc.clone();
            doc.translate_objects(Pt::new(1.0, 0.0));
            assert!(h.push(format!("move {i}"), before, &doc));
        }
        let copy = h.clone();
        assert_eq!(copy.undo.len(), 200);
        let shared = |h: &History| {
            let pairs = h.undo.iter().zip(&copy.undo);
            pairs.filter(|(a, b)| Arc::ptr_eq(&a.doc, &b.doc)).count()
        };
        assert_eq!(shared(&h), 200);

        // Other pixels: the ones of all the steps are packed now.
        h.limit = 201;
        let before = doc.clone();
        doc.base_mut().put_pixel(0, 0, image::Rgba([1, 2, 3, 4]));
        assert!(h.push("fill", before, &doc));
        assert!(h.undo.iter().all(|e| e.kept.live().is_none()));
        assert_eq!(shared(&h), 200);
        h.undo(&mut doc).unwrap();
        h.undo(&mut doc).unwrap();
        assert_eq!(shared(&h), 199);

        let mut copy = copy;
        copy.undo(&mut doc).unwrap();
        assert_eq!(doc.objects.len(), 1000);
        assert_eq!(copy.undo_label(), Some("move 198"));
    }

    /// One fill, many object steps sharing its pixels, another fill: the
    /// shared pixels are packed once and, undone, unpacked once.
    #[test]
    fn pixels_shared_by_many_steps_are_packed_and_unpacked_once() {
        let mut h = History::with_budgets(200, PIXEL_BUDGET, 0);
        let mut doc = Document::new(screenshot());
        step(&mut doc, &mut h, 0);
        for i in 0..20 {
            let before = doc.clone();
            doc.add(
                ObjectKind::Step {
                    center: Pt::ZERO,
                    number: i,
                    turn: peekture_doc::Object::STEP_TURN,
                    stretch: None,
                },
                Style::default(),
            );
            assert!(h.push("Add Step", before, &doc));
        }
        step(&mut doc, &mut h, 1);
        let packs = |h: &History| {
            let mut s = HashSet::new();
            for e in h.undo.iter().chain(&h.redo) {
                if let Some(p) = e.kept.packed() {
                    s.insert(Arc::as_ptr(p) as usize);
                }
            }
            s.len()
        };
        // The first state and the one after the first fill, each once.
        assert_eq!(packs(&h), 2);
        let first = h.undo.first().unwrap().kept.packed().unwrap().clone();
        let shared = h.undo.last().unwrap().kept.packed().unwrap().clone();
        assert!(shared.bytes() * 10 < 1200 * 1000 * 4, "packed poorly");
        assert_eq!(h.kept_bytes(&doc), first.bytes() + shared.bytes());
        // Undone, the shared pixels are unpacked once for all the steps.
        h.undo(&mut doc).unwrap();
        let shown = doc.base.clone();
        for _ in 0..19 {
            h.undo(&mut doc).unwrap();
            assert!(Arc::ptr_eq(&doc.base, &shown), "unpacked again");
        }
        assert_eq!(doc.objects.len(), 1);
        // Leaving them again packs nothing anew: the old steps and a new one
        // holding them share the packed copy they had.
        let before = doc.clone();
        doc.add(
            ObjectKind::Step {
                center: Pt::ZERO,
                number: 99,
                turn: peekture_doc::Object::STEP_TURN,
                stretch: None,
            },
            Style::default(),
        );
        assert!(h.push("Add Step", before, &doc));
        step(&mut doc, &mut h, 2);
        assert_eq!(h.undo.len(), 4);
        assert!(h.undo.iter().all(|e| e.kept.live().is_none()));
        for e in h.undo.iter().skip(1) {
            assert!(
                Arc::ptr_eq(e.kept.packed().unwrap(), &shared),
                "{}",
                e.label
            );
        }
        assert_eq!(packs(&h), 2);
    }

    /// Within the live budget nothing is packed: undo is a swap, as before.
    #[test]
    fn a_small_capture_is_undone_without_unpacking() {
        let mut h = History::default();
        let mut doc = Document::new(screenshot());
        let first = doc.base.clone();
        step(&mut doc, &mut h, 0);
        assert_eq!(h.undo_needs(), 0);
        h.undo(&mut doc).unwrap();
        assert!(Arc::ptr_eq(&doc.base, &first));
    }

    /// A packing that fails halfway (a bug) leaves every step undoable,
    /// pixel for pixel.
    #[test]
    fn a_failure_while_packing_leaves_the_history_whole() {
        let mut h = History::with_budgets(200, PIXEL_BUDGET, 0);
        let mut doc = Document::new(screenshot());
        let first = doc.base.as_raw().clone();
        step(&mut doc, &mut h, 0);
        let second = doc.base.as_raw().clone();
        h.fail_packing = true;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            step(&mut doc, &mut h, 1);
        }));
        assert!(r.is_err());
        h.fail_packing = false;
        h.undo(&mut doc).unwrap();
        assert!(doc.base.as_raw() == &second);
        h.undo(&mut doc).unwrap();
        assert!(doc.base.as_raw() == &first);
    }

    /// Damaged packed pixels are an error, and the step stays where it was.
    #[test]
    fn damaged_packed_pixels_are_an_error_not_a_wrong_picture() {
        let mut h = History::with_budgets(200, PIXEL_BUDGET, 0);
        let mut doc = Document::new(screenshot());
        step(&mut doc, &mut h, 0);
        let shown = doc.base.as_raw().clone();
        let e = h.undo.last_mut().unwrap();
        let Kept::Packed(p) = &e.kept else {
            panic!("not packed")
        };
        let mut chunks = p.chunks.clone();
        chunks.pop();
        e.kept = Kept::Packed(Arc::new(Packed {
            width: p.width,
            height: p.height,
            chunks,
        }));
        assert!(h.undo(&mut doc).is_err());
        assert!(doc.base.as_raw() == &shown);
        assert_eq!(h.undo_label(), Some("fill 0"));
    }

    /// Revert unpacks only the first state; redo brings every step back.
    #[test]
    fn revert_unpacks_once_and_redo_brings_every_step_back() {
        let mut h = History::with_budgets(200, PIXEL_BUDGET, 0);
        let mut doc = Document::new(screenshot());
        let mut states = vec![doc.base.as_raw().clone()];
        for i in 0..5 {
            step(&mut doc, &mut h, i);
            states.push(doc.base.as_raw().clone());
        }
        assert_eq!(h.revert_needs(), 1200 * 1000 * 4);
        assert_eq!(h.revert(&mut doc).unwrap(), 5);
        assert!(doc.base.as_raw() == &states[0]);
        assert!(!h.can_undo());
        let unpacked = h.redo.iter().filter(|e| e.kept.live().is_some()).count();
        assert_eq!(unpacked, 0, "only the first state was unpacked");
        for (i, want) in states.iter().enumerate().skip(1) {
            assert_eq!(h.redo(&mut doc).unwrap(), Some(format!("fill {}", i - 1)));
            assert!(doc.base.as_raw() == want, "redo {i}");
        }
        assert!(!h.can_redo());
    }

    /// The Editor's pixel edits (fill, eraser, lifting a selection, pasting),
    /// each followed, as in the Editor, by the canvas fitting itself to its
    /// objects outside the history: every undo and redo, step by step, gives
    /// back exactly the state it names, packed or not, with old steps dropped
    /// or kept.
    #[test]
    fn the_editors_pixel_edits_undo_and_redo_exactly() {
        use crate::ops;
        let key = |d: &Document| (d.base.as_raw().clone(), d.width(), d.objects.clone());
        for (budget, live) in [(PIXEL_BUDGET, 0), (300_000, 0), (PIXEL_BUDGET, LIVE_BUDGET)] {
            let mut h = History::with_budgets(200, budget, live);
            let mut doc = Document::new(RgbaImage::from_fn(300, 200, |x, y| {
                if y < 100 {
                    image::Rgba([((x * 7) ^ (y * 13)) as u8, (x * y) as u8, 9, 255])
                } else {
                    image::Rgba([250, 250, (x / 50) as u8 * 40, 255])
                }
            }));
            let mut states = vec![key(&doc)];
            for i in 0..24u32 {
                let before = doc.clone();
                let p = Pt::new((i * 41 % 290) as f32, (i * 23 % 190) as f32);
                let label = match i % 4 {
                    0 => {
                        let c = peekture_doc::Color::rgba(i as u8 * 10, 0, 200, 255);
                        ops::flood_fill(&mut doc, p, c, 20);
                        "Fill"
                    }
                    1 => {
                        let mut stroke = ops::EraseStroke::new(&doc);
                        let brush = ops::EraserBrush {
                            radius: 9.0,
                            opacity: 0.6,
                            antialias: true,
                        };
                        let end = Pt::new(p.x + 60.0, p.y + 20.0);
                        ops::erase_segment(&mut doc, &before.base, &mut stroke, p, end, brush);
                        "Eraser"
                    }
                    2 => {
                        let r = peekture_doc::Rect::from_xywh(p.x, p.y, 30.0, 25.0);
                        ops::lift_selection(&mut doc, r);
                        "Selection"
                    }
                    _ => {
                        // Past the right edge: the canvas grows to hold it.
                        let img = RgbaImage::from_pixel(20, 20, image::Rgba([0, 90, 0, 255]));
                        let at = Pt::new(doc.width() as f32 + 15.0, p.y);
                        ops::paste_image(&mut doc, img, Some(at));
                        "Paste"
                    }
                };
                // A random step may change nothing (no step then).
                h.push(label, before, &doc);
                if ops::fit_canvas_to_objects(&mut doc).is_some() {
                    h.settle(&doc);
                }
                states.push(key(&doc));
            }
            let mut pos = states.len() - 1;
            while h.undo(&mut doc).unwrap().is_some() {
                pos -= 1;
                assert!(key(&doc) == states[pos], "budget {budget}: undo to {pos}");
            }
            if budget == PIXEL_BUDGET {
                assert_eq!(pos, 0);
            }
            while h.redo(&mut doc).unwrap().is_some() {
                pos += 1;
                assert!(key(&doc) == states[pos], "budget {budget}: redo to {pos}");
            }
            assert_eq!(pos, states.len() - 1);
        }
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
                turn: peekture_doc::Object::STEP_TURN,
                stretch: None,
            },
            Style::default(),
        );
        assert!(h.push("Add Step", before, &doc));
        assert_eq!(doc.objects.len(), 1);
        assert_eq!(h.undo(&mut doc).unwrap().as_deref(), Some("Add Step"));
        assert_eq!(doc.objects.len(), 0);
        assert_eq!(h.redo(&mut doc).unwrap().as_deref(), Some("Add Step"));
        assert_eq!(doc.objects.len(), 1);
        assert!(!h.can_redo());
    }

    #[test]
    fn limit_drops_oldest() {
        let mut h = History::new(2);
        for i in 0..5 {
            assert!(h.push(format!("e{i}"), Document::default(), &changed()));
        }
        assert_eq!(h.undo_label(), Some("e4"));
        let mut d = Document::default();
        h.undo(&mut d).unwrap();
        h.undo(&mut d).unwrap();
        assert!(!h.can_undo());
    }

    /// A document unlike `Document::default()`: an edit to one that changed
    /// nothing records no step.
    fn changed() -> Document {
        Document::new(RgbaImage::new(2, 2))
    }

    fn push(h: &mut History, label: &str) {
        assert!(h.push(label, Document::default(), &changed()));
    }

    /// Taking steps back brings back the state's id; when an undo ran since,
    /// the state is one no entry is known to hold, so it gets a new id.
    #[test]
    fn a_roll_back_restores_the_state() {
        let mut h = History::new(200);
        push(&mut h, "a");
        let (mark, at) = (h.mark(), h.state());
        push(&mut h, "b");
        assert_ne!(h.state(), at);
        assert!(h.roll_back_to(mark));
        assert_eq!(h.state(), at);
        push(&mut h, "c");
        let later = h.state();
        h.undo(&mut Document::default()).unwrap();
        assert_eq!(h.state(), at);
        assert!(!h.roll_back_to(mark));
        assert!(h.state() != at && h.state() != later);
    }

    /// A panic restore takes back the steps the failed code recorded: they
    /// stayed, their "after" being the abandoned state.
    #[test]
    fn roll_back_to_takes_back_the_steps_since_the_mark() {
        let mut h = History::new(200);
        push(&mut h, "a");
        let mark = h.mark();
        push(&mut h, "b");
        push(&mut h, "c");
        assert!(h.roll_back_to(mark));
        assert_eq!(h.undo_label(), Some("a"));
        assert!(!h.can_redo());
        let mut d = Document::default();
        h.undo(&mut d).unwrap();
        assert!(!h.can_undo());

        // Nested: the inner roll back leaves the outer mark good.
        let mut h = History::new(200);
        push(&mut h, "e0");
        let outer = h.mark();
        push(&mut h, "a");
        let inner = h.mark();
        push(&mut h, "b");
        assert!(h.roll_back_to(inner));
        push(&mut h, "c");
        assert!(h.roll_back_to(outer));
        assert_eq!(h.undo_label(), Some("e0"));

        // Past the limit, the oldest step went for good: only the new one
        // goes back (counting the undo stack would take e1 too).
        let mut h = History::new(2);
        push(&mut h, "e0");
        push(&mut h, "e1");
        let mark = h.mark();
        push(&mut h, "e2");
        assert!(h.roll_back_to(mark));
        assert_eq!(h.undo_label(), Some("e1"));
        h.undo(&mut d).unwrap();
        assert!(!h.can_undo());
    }

    /// After an undo, redo, revert or clear the history cannot go back to a
    /// mark: it is left as it is. An undo or redo with nothing to do does not
    /// count.
    #[test]
    fn a_move_since_the_mark_blocks_the_roll_back() {
        let mut d = Document::default();
        type Move = fn(&mut History, &mut Document);
        let moves: [Move; 4] = [
            |h, d| drop(h.undo(d)),
            |h, d| {
                drop(h.undo(d));
                drop(h.redo(d));
            },
            |h, d| drop(h.revert(d)),
            |h, _| h.clear(),
        ];
        for (i, m) in moves.into_iter().enumerate() {
            let mut h = History::new(200);
            push(&mut h, "a");
            let mark = h.mark();
            push(&mut h, "b");
            m(&mut h, &mut d);
            let (u, r) = (
                h.undo_label().map(str::to_owned),
                h.redo_label().map(str::to_owned),
            );
            assert!(!h.roll_back_to(mark), "move {i}");
            assert_eq!(
                (h.undo_label(), h.redo_label()),
                (u.as_deref(), r.as_deref())
            );
        }

        // A redo on its own.
        let mut h = History::new(200);
        push(&mut h, "a");
        push(&mut h, "b");
        h.undo(&mut d).unwrap();
        let mark = h.mark();
        assert_eq!(h.redo(&mut d), Ok(Some("b".to_owned())));
        assert!(!h.roll_back_to(mark), "redo");
        assert_eq!(h.undo_label(), Some("b"));

        let mut h = History::new(200);
        let mark = h.mark();
        assert_eq!(h.undo(&mut d), Ok(None));
        assert_eq!(h.redo(&mut d), Ok(None));
        assert_eq!(h.revert(&mut d), Ok(0));
        push(&mut h, "a");
        assert!(h.roll_back_to(mark), "nothing moved");
        assert!(!h.can_undo());
    }

    /// An undo or revert that fails (its pixels cannot be unpacked) moves
    /// nothing, so it does not block a roll back.
    #[test]
    fn a_failed_undo_does_not_block_the_roll_back() {
        let mut h = History::with_budgets(200, PIXEL_BUDGET, 0);
        let mut doc = Document::new(screenshot());
        step(&mut doc, &mut h, 0);
        let e = h.undo.last_mut().unwrap();
        let Kept::Packed(p) = &e.kept else {
            panic!("not packed")
        };
        let mut chunks = p.chunks.clone();
        chunks.pop();
        e.kept = Kept::Packed(Arc::new(Packed {
            width: p.width,
            height: p.height,
            chunks,
        }));
        let mark = h.mark();
        assert!(h.undo(&mut doc).is_err());
        assert!(h.revert(&mut doc).is_err());
        step(&mut doc, &mut h, 1);
        assert!(
            h.roll_back_to(mark),
            "a failed undo or revert moved nothing"
        );
        assert_eq!(h.undo_label(), Some("fill 0"));
    }

    /// A push that fails while packing leaves its entry, counted: a roll back
    /// takes exactly that one.
    #[test]
    fn a_push_that_fails_while_packing_is_rolled_back() {
        let mut h = History::with_budgets(200, PIXEL_BUDGET, 0);
        let mut doc = Document::new(screenshot());
        let first = doc.base.clone();
        step(&mut doc, &mut h, 0);
        let mark = h.mark();
        h.fail_packing = true;
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            step(&mut doc, &mut h, 1);
        }));
        assert!(failed.is_err());
        h.fail_packing = false;
        assert!(h.roll_back_to(mark));
        assert_eq!(h.undo_label(), Some("fill 0"));
        h.undo(&mut doc).unwrap();
        assert!(doc.base.as_raw() == first.as_raw());
    }
}
