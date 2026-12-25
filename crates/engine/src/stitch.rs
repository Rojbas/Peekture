//! Stitching for Scrolling and Panoramic capture.
//!
//! Frames of the same size are captured while content scrolls. Each new frame
//! is located in the canvas stitched so far, and only the rows it reveals
//! below the canvas end are appended. Locating against the whole canvas (not
//! just the previous frame) lets manual scrolling go back and forth, jump by
//! almost a full frame, and recover after the view ran ahead of the capture.
//!
//! Matching works on per-row *profiles*: every row is reduced to a short
//! vector of grayscale bucket averages, and candidate offsets are scored by
//! the mean absolute difference of the overlapping profiles. Rows that do not
//! move at all between two frames (sticky headers at the top, footers or
//! status bars at the bottom) are detected per frame pair and excluded from
//! matching, so they appear exactly once in the result.
//!
//! Horizontal stitching is vertical stitching on transposed frames.
//!
//! [`auto_scroll`] drives a complete automatic scrolling capture through
//! caller-supplied `grab` / `scroll` closures, which keeps it OS-agnostic and
//! testable with a synthetic "virtual page".

use image::{RgbaImage, imageops};
use std::time::Duration;

/// Scroll direction of the content being stitched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Direction {
    /// Content moves up (scrolling down); the result grows downwards.
    #[default]
    Vertical,
    /// Content moves left (scrolling right); the result grows to the right.
    Horizontal,
    /// Decide on the first frame that moved (Panoramic capture).
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StitchOptions {
    pub direction: Direction,
    /// Stop growing once the result reaches this many pixels along the
    /// scroll axis.
    pub max_length: u32,
    /// Maximum accepted mean absolute difference (0..255) of a match.
    pub max_cost: f32,
    /// Columns (rows, for horizontal) at the trailing edge that are ignored
    /// while matching — typically the scrollbar, whose thumb moves.
    pub ignore_trailing: u32,
    /// Static bands (header / footer) are capped at this fraction of the frame.
    pub max_static_fraction: f32,
}

impl Default for StitchOptions {
    fn default() -> Self {
        Self {
            direction: Direction::Vertical,
            max_length: 30_000,
            max_cost: 6.0,
            ignore_trailing: 24,
            max_static_fraction: 0.4,
        }
    }
}

/// What happened to a pushed frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Push {
    /// `n` new rows (columns) were appended.
    Appended(u32),
    /// The view moved above (left of) the start: `n` new rows (columns) were
    /// added at the top, below any sticky header.
    Prepended(u32),
    /// Nothing moved; the frame was ignored.
    Duplicate,
    /// The view moved to content that is already in the canvas (scrolled
    /// back); tracking follows it, nothing was appended.
    Known,
    /// The frame could not be placed in the canvas (moved too far at once,
    /// or the content changed); it was ignored and the
    /// stitcher is [lost](Stitcher::is_lost) until a frame overlaps again.
    NoMatch,
    /// The maximum length has been reached; nothing more is accepted.
    Full,
}

/// Number of grayscale buckets a row is reduced to (at most).
const BUCKETS: usize = 128;

/// Per-row luminance profiles of a frame (in stitching orientation).
struct Profiles {
    buckets: usize,
    /// `height * buckets` values.
    data: Vec<u8>,
}

impl Profiles {
    fn new(img: &RgbaImage, ignore_trailing: u32) -> Self {
        let w = img.width();
        Self::of_columns(img.as_raw(), w, matched_columns(0, w, ignore_trailing))
    }

    /// Profiles of the rows in `raw` (RGBA, `w` wide) over columns `cols`.
    fn of_columns(raw: &[u8], w: u32, cols: (u32, u32)) -> Self {
        let h = raw.len() / (w as usize * 4).max(1);
        let (c0, c1) = (cols.0.min(w), cols.1.min(w).max(cols.0.min(w)));
        let usable = (c1 - c0) as usize;
        let buckets = usable.clamp(1, BUCKETS);
        let mut data = Vec::with_capacity(h * buckets);
        for row in raw.chunks_exact(w as usize * 4).take(h) {
            let row = row.as_chunks::<4>().0;
            for b in 0..buckets {
                let x0 = c0 as usize + b * usable / buckets;
                let x1 = (c0 as usize + (b + 1) * usable / buckets)
                    .max(x0 + 1)
                    .min(w as usize);
                let x0 = x0.min(x1.saturating_sub(1));
                let px = row.get(x0..x1).unwrap_or_default();
                let sum: u32 = px.iter().map(|p| luma(p) as u32).sum();
                data.push((sum / (x1 - x0).max(1) as u32) as u8);
            }
        }
        Self { buckets, data }
    }

    fn row(&self, y: u32) -> &[u8] {
        let b = self.buckets;
        self.data
            .get(y as usize * b..(y as usize + 1) * b)
            .unwrap_or_default()
    }

    fn height(&self) -> u32 {
        (self.data.len() / self.buckets) as u32
    }
}

/// Rows `rows` of a buffer of `len`-byte rows (empty when out of range).
fn rows_of(data: &[u8], rows: std::ops::Range<usize>, len: usize) -> &[u8] {
    data.get(rows.start * len..rows.end * len)
        .unwrap_or_default()
}

/// Copy row `s` of `src` over row `d` of `dst` (rows `len` bytes long);
/// nothing happens when either row is out of range.
fn copy_row(dst: &mut [u8], d: usize, src: &[u8], s: usize, len: usize) {
    if let (Some(to), Some(from)) = (
        dst.get_mut(d * len..(d + 1) * len),
        src.get(s * len..(s + 1) * len),
    ) {
        to.copy_from_slice(from);
    }
}

fn row_diff(a: &[u8], b: &[u8]) -> u32 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u32).sum()
}

/// Two rows count as "the same" for static-band detection.
fn rows_equal(a: &[u8], b: &[u8]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 2)
}

/// Rows (per frame) that must overlap the canvas for a match.
const MIN_OVERLAP: u32 = 32;
/// A placement must overlap at least this many rows that carry content
/// (blank rows match anything).
const MIN_INFORMATIVE_ROWS: u32 = 8;
/// A profile row whose buckets span less than this is blank.
const INFORMATIVE_SPAN: u8 = 12;
/// Candidates closer than this to the best one are its neighbours, not rivals.
const RIVAL_DISTANCE: u32 = 6;
/// Below this share of the frame overlapping, a match must also be clearly
/// better than every rival placement.
const UNIQUE_BELOW: f32 = 1.0 / 3.0;
/// Upper bound of row comparisons per located frame (keeps a frame of a
/// blank page against a long canvas from taking seconds).
const SEARCH_BUDGET: i64 = 4_000_000;
/// An unconfirmed canvas row is replaced by a newer frame's row when they
/// differ by more than this (mean per bucket). Rows of different content
/// differ by ~90; a hover highlight by ~13.
const REPAIR_DIFF: u32 = 24;

/// Rows this close to the mouse pointer count as edge rows: the element
/// under the pointer is highlighted, and that must not become the "best"
/// view of every row that passes the pointer.
const POINTER_RADIUS: u32 = 48;

/// How well frame row `r` shows its content, for choosing which frame each
/// result row is taken from: the distance from the nearer edge of the
/// scrolling band `top..bottom` (0 outside it, and near the pointer).
///
/// Things that float at a fixed place on screen near the edges (a "scroll to
/// bottom" button, the shadow of a sticky bar, a cookie banner) are only
/// kept where no frame showed that part of the page more centrally.
fn row_quality(r: u32, top: u32, bottom: u32, pointer: Option<u32>) -> u16 {
    if r < top || r >= bottom || pointer.is_some_and(|pr| pr.abs_diff(r) < POINTER_RADIUS) {
        return 0;
    }
    ((r - top).min(bottom - 1 - r) + 1).min(u16::MAX as u32) as u16
}
/// A static strip at the side must be at least this wide to be cut off
/// (narrower ones are window borders and the like).
const MIN_SIDE_PANEL: u32 = 16;

/// Columns used for matching inside `c0..c1`: without the trailing strip
/// (scrollbar) when there is room.
fn matched_columns(c0: u32, c1: u32, ignore_trailing: u32) -> (u32, u32) {
    if c1.saturating_sub(c0) > ignore_trailing * 4 {
        (c0, c1 - ignore_trailing)
    } else {
        (c0, c1)
    }
}

/// Luma of the RGB(A) pixel at the start of `p` (0 for a short slice).
fn luma(p: &[u8]) -> i32 {
    match p {
        [r, g, b, ..] => (*r as i32 * 77 + *g as i32 * 150 + *b as i32 * 29) >> 8,
        _ => 0,
    }
}

/// Horizontal bands a frame is split into for [`vote_columns`]: a sidebar
/// stays put over the whole height, a floating element (an input box, a
/// button) only in one band.
const VOTE_BANDS: usize = 6;
/// Bands in which a column must have stayed put to count as a sidebar.
const SIDEBAR_BANDS: usize = 3;

/// Per band of rows: accumulated mean difference (in place, shifted with
/// the content).
type ColumnVotes = [(f32, f32); VOTE_BANDS];

/// Per column and band, add the mean difference between `new` and `old` in
/// place and shifted by the content movement `d`: a part that stayed put (a
/// sidebar) differs only when shifted, a scrolling one only in place. Rows
/// `r0..r1` of `new` are compared with rows `r` and `r + d` of `old`.
fn vote_columns(
    old: &RgbaImage,
    new: &RgbaImage,
    d: i64,
    (r0, r1): (u32, u32),
    votes: &mut [ColumnVotes],
) {
    let w = new.width() as usize;
    let (o, n) = (old.as_raw(), new.as_raw());
    let span = (r1 - r0).max(1) as usize;
    let rows: Vec<(usize, usize)> = (r0..r1)
        .step_by(4)
        .filter(|&r| {
            let ro = r as i64 + d;
            ro >= r0 as i64 && ro < r1 as i64
        })
        .map(|r| (r as usize, (r - r0) as usize * VOTE_BANDS / span))
        .collect();
    if rows.len() < 8 {
        return;
    }
    let mut count = [0i32; VOTE_BANDS];
    for &(_, b) in &rows {
        if let Some(c) = count.get_mut(b) {
            *c += 1;
        }
    }
    for (x, vote) in votes.iter_mut().enumerate().take(w) {
        let mut sums = [(0i32, 0i32); VOTE_BANDS];
        for &(r, b) in &rows {
            let ro = (r as i64 + d) as usize;
            let px = |raw: &[u8], y: usize| luma(raw.get((y * w + x) * 4..).unwrap_or_default());
            let v = px(n, r);
            if let Some(s) = sums.get_mut(b) {
                s.0 += (v - px(o, r)).abs();
                s.1 += (v - px(o, ro)).abs();
            }
        }
        for ((v, s), c) in vote.iter_mut().zip(sums).zip(count) {
            if c > 0 {
                v.0 += s.0 as f32 / c as f32;
                v.1 += s.1 as f32 / c as f32;
            }
        }
    }
}

/// The columns that scroll, from per-column votes: static strips at the left
/// and right (a sidebar that does not scroll with the page) are left out.
/// `None` when nothing is known to move yet.
fn scrolling_columns(votes: &[ColumnVotes]) -> Option<(u32, u32)> {
    // Accumulated mean differences: a part that stayed put matches in place
    // and not shifted, a scrolling one the other way round. Blank parts
    // match both ways and stay undecided.
    let stayed = |&(same, shifted): &(f32, f32)| shifted >= 1.0 && same * 4.0 <= shifted;
    let is_moving = |v: &ColumnVotes| {
        let (same, shifted) = v.iter().fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        same >= 3.0 && shifted * 4.0 <= same
    };
    // A sidebar stays put over most of the height, not in one band only
    // (the edge of a floating input box).
    let is_static =
        |v: &ColumnVotes| !is_moving(v) && v.iter().filter(|b| stayed(b)).count() >= SIDEBAR_BANDS;
    let first = votes.iter().position(is_moving)?;
    let last = votes.iter().rposition(is_moving)?;
    let left = votes
        .get(..first)
        .unwrap_or_default()
        .iter()
        .rposition(is_static)
        .map_or(0, |x| x + 1) as u32;
    let right = votes
        .get(last + 1..)
        .unwrap_or_default()
        .iter()
        .position(is_static)
        .map_or(votes.len(), |x| last + 1 + x) as u32;
    let left = if left >= MIN_SIDE_PANEL { left } else { 0 };
    let w = votes.len() as u32;
    let right = if w - right >= MIN_SIDE_PANEL {
        right
    } else {
        w
    };
    Some((left, right))
}

/// Profile buckets (column groups) to match a frame pair on: those that
/// changed between the two frames. A bucket that is identical at the same
/// place in every content row did not scroll (a sidebar, a fixed panel) and
/// would only make every shifted placement look wrong. Falls back to all
/// buckets when (almost) nothing changed.
fn moving_buckets(a: &Profiles, b: &Profiles, top: u32, bottom: u32) -> Vec<usize> {
    let n = a.buckets.min(b.buckets);
    let moving: Vec<usize> = (0..n)
        .filter(|&i| {
            (top..bottom).any(|r| match (a.row(r).get(i), b.row(r).get(i)) {
                (Some(x), Some(y)) => x.abs_diff(*y) > 2,
                _ => false,
            })
        })
        .collect();
    if moving.len() >= 4.min(n) {
        moving
    } else {
        (0..n).collect()
    }
}

fn informative_in(row: &[u8], active: &[usize]) -> bool {
    let (lo, hi) = active
        .iter()
        .filter_map(|&i| row.get(i))
        .fold((u8::MAX, 0u8), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    hi.saturating_sub(lo) >= INFORMATIVE_SPAN
}

/// Static rows shared by two frames at the same position: (header, footer),
/// each capped at `max_static_fraction` of the frame. `None` if every row is
/// the same (nothing moved).
fn static_bands(a: &Profiles, b: &Profiles, opts: &StitchOptions) -> Option<(u32, u32)> {
    let h = a.height().min(b.height());
    let header = (0..h)
        .take_while(|&y| rows_equal(a.row(y), b.row(y)))
        .count() as u32;
    if header == h {
        return None;
    }
    let footer = (0..h)
        .rev()
        .take_while(|&y| rows_equal(a.row(y), b.row(y)))
        .count() as u32;
    let cap = ((h as f32 * opts.max_static_fraction) as u32).min(h);
    Some((header.min(cap), footer.min(cap)))
}

/// Result of matching two equally sized frames (used to decide the axis of
/// a Panoramic capture).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Match {
    Same,
    Moved,
    None,
}

/// Whether the content moved up from `a` to `b` (vertical orientation).
fn match_profiles(a: &Profiles, b: &Profiles, opts: &StitchOptions) -> Match {
    let h = a.height().min(b.height());
    if h == 0 {
        return Match::None;
    }
    let Some((top, footer)) = static_bands(a, b, opts) else {
        return Match::Same;
    };
    let bottom = h - footer;
    let mid = bottom.saturating_sub(top);
    let min_overlap = (mid / 10).max(8);
    if mid <= min_overlap {
        return Match::None;
    }
    let buckets = a.buckets as f32;
    let cost_of = |dy: u32, limit: u64| -> Option<u64> {
        let mut sum = 0u64;
        for y in top..bottom - dy {
            sum += row_diff(a.row(y + dy), b.row(y)) as u64;
            if sum > limit {
                return None;
            }
        }
        Some(sum)
    };
    let norm = |sum: u64, dy: u32| sum as f32 / ((mid - dy) as f32 * buckets);
    let still = cost_of(0, u64::MAX).map_or(f32::MAX, |s| norm(s, 0));
    let mut best: Option<f32> = None;
    for dy in 1..=mid - min_overlap {
        let bound = best.map_or(opts.max_cost, |c| c.min(opts.max_cost));
        let limit = (bound * (mid - dy) as f32 * buckets) as u64;
        if let Some(sum) = cost_of(dy, limit) {
            let c = norm(sum, dy);
            if best.is_none_or(|bc| c < bc) {
                best = Some(c);
            }
        }
    }
    match best {
        Some(c) if still <= c + 0.05 && still <= opts.max_cost => Match::Same,
        Some(c) if c <= opts.max_cost => Match::Moved,
        _ if still <= opts.max_cost => Match::Same,
        _ => Match::None,
    }
}

fn transpose(img: &RgbaImage) -> RgbaImage {
    // rotate90 (clockwise) maps the right edge to the bottom edge, so content
    // moving left becomes content moving up.
    imageops::rotate90(img)
}

fn untranspose(img: &RgbaImage) -> RgbaImage {
    imageops::rotate270(img)
}

/// Incremental stitcher: push frames as they are captured, then [`finish`](Stitcher::finish).
///
/// Every frame is located in the whole stitched canvas (not just against the
/// previous frame), searching outwards from the last position. So scrolling
/// back, or jumping by almost a full frame (Page Down), keeps tracking, and
/// the result grows at whichever end the view moves past: down (right) as
/// well as up (left). A frame that cannot be placed (a fast flick) leaves the
/// stitcher [lost](Stitcher::is_lost) until the user scrolls back to content
/// that overlaps what has been captured.
pub struct Stitcher {
    opts: StitchOptions,
    /// Resolved direction (`Auto` until the first movement).
    direction: Direction,
    /// First frame in its original orientation (needed while `Auto`).
    first: RgbaImage,
    /// Canvas in vertical orientation: the first frame's header, the content,
    /// then the latest placed frame's static footer (`footer` rows).
    canvas: Vec<u8>,
    /// Profile rows of `canvas` (`buckets` values per canvas row).
    canvas_profiles: Vec<u8>,
    buckets: usize,
    width: u32,
    footer: u32,
    /// Last placed frame and the canvas row its first row lies on.
    prev: RgbaImage,
    prev_profiles: Profiles,
    pos: u32,
    /// The last movement (rows): where the next frame is expected.
    velocity: i64,
    /// Per canvas row: [`row_quality`] of the frame row it was taken from.
    quality: Vec<u16>,
    /// The mouse pointer in the next frame (frame pixels), if over it.
    pointer: Option<(u32, u32)>,
    /// Canvas rows added by the last append; the next frame may correct them.
    fresh: std::ops::Range<u32>,
    /// Per column of the oriented frame: accumulated mean difference (in
    /// place, shifted with the content), see [`vote_columns`].
    votes: Vec<ColumnVotes>,
    /// Columns that scroll (the result is cut to these) and the columns
    /// matched on (the same, without the scrollbar strip).
    sides: (u32, u32),
    cols: (u32, u32),
    lost: bool,
    frames: u32,
    full: bool,
    /// It is full for want of memory, not at its maximum length.
    out_of_memory: bool,
    /// [`make_room`]; a test puts one here that fails.
    make_room: fn(&mut Vec<u8>, usize) -> bool,
}

/// Have `v` hold up to `len` items, some more in steps of an eighth; false
/// (and `v` as it was) when there is no memory for it. Growing on its own a
/// vector doubles: up to three times a long capture while it is copied, and
/// the program ends when that does not fit
/// (`a_long_capture_takes_little_more_memory_than_its_pixels`).
fn make_room<T>(v: &mut Vec<T>, len: usize) -> bool {
    if len <= v.capacity() {
        return true;
    }
    let more = len.saturating_sub(v.len());
    v.try_reserve_exact(more.max(v.len() / 8)).is_ok() || v.try_reserve_exact(more).is_ok()
}

impl Stitcher {
    pub fn new(first: RgbaImage, opts: StitchOptions) -> Self {
        let direction = opts.direction;
        let oriented = if direction == Direction::Horizontal {
            transpose(&first)
        } else {
            first.clone()
        };
        let prev_profiles = Profiles::new(&oriented, opts.ignore_trailing);
        let (w, h) = oriented.dimensions();
        Self {
            votes: vec![[(0.0, 0.0); VOTE_BANDS]; w as usize],
            sides: (0, w),
            cols: matched_columns(0, w, opts.ignore_trailing),
            opts,
            direction,
            canvas: oriented.as_raw().clone(),
            canvas_profiles: prev_profiles.data.clone(),
            buckets: prev_profiles.buckets,
            width: oriented.width(),
            footer: 0,
            prev: oriented,
            prev_profiles,
            pos: 0,
            velocity: 0,
            quality: (0..h).map(|r| row_quality(r, 0, h, None)).collect(),
            pointer: None,
            fresh: 0..0,
            lost: false,
            first,
            frames: 1,
            full: false,
            out_of_memory: false,
            make_room,
        }
    }

    /// Where the mouse pointer is in the frames pushed next (frame pixels),
    /// `None` when it is not over them. Rows near it are taken from other
    /// frames where possible, so a hover highlight is not copied along.
    /// Applies to the first frame too while no other has been pushed.
    pub fn set_pointer(&mut self, pointer: Option<(u32, u32)>) {
        self.pointer = pointer;
        if self.frames == 1 && self.length() == self.prev.height() {
            let h = self.prev.height();
            let pr = self.pointer_row();
            self.quality = (0..h).map(|r| row_quality(r, 0, h, pr)).collect();
        }
    }

    /// The pointer's row in the oriented frame.
    fn pointer_row(&self) -> Option<u32> {
        let (x, y) = self.pointer?;
        Some(if self.direction == Direction::Horizontal {
            x
        } else {
            y
        })
    }

    /// Frames accepted so far (including the first).
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// Current size of the stitched result (in its final orientation).
    pub fn size(&self) -> (u32, u32) {
        let len = self.length();
        match self.direction {
            Direction::Horizontal => (len, self.width),
            _ => (self.width, len),
        }
    }

    /// Length along the scroll axis.
    pub fn length(&self) -> u32 {
        (self.canvas.len() / (self.width as usize * 4).max(1)) as u32
    }

    pub fn direction(&self) -> Direction {
        self.direction
    }

    /// The maximum length has been reached; further frames are refused.
    pub fn is_full(&self) -> bool {
        self.full
    }

    /// There was no memory to go on: the result ends before the maximum
    /// length.
    pub fn is_out_of_memory(&self) -> bool {
        self.out_of_memory
    }

    /// The last frame could not be placed: the view is somewhere the
    /// stitcher has not seen (scrolled too far at once). Scrolling back to
    /// overlap the captured content resumes tracking.
    pub fn is_lost(&self) -> bool {
        self.lost
    }

    /// Canvas row where the content ends (the footer follows).
    fn content_end(&self) -> u32 {
        self.length() - self.footer
    }

    pub fn push(&mut self, frame: &RgbaImage) -> Push {
        if self.full {
            return Push::Full;
        }
        if self.direction == Direction::Auto {
            if frame.dimensions() != self.first.dimensions() {
                return Push::NoMatch;
            }
            // Try both axes, both ways (the first move may go up or left);
            // commit to the axis that matches with movement.
            let either_way = |a: &Profiles, b: &Profiles| match match_profiles(a, b, &self.opts) {
                Match::None => match_profiles(b, a, &self.opts),
                m => m,
            };
            let v = either_way(
                &self.prev_profiles,
                &Profiles::new(frame, self.opts.ignore_trailing),
            );
            if v == Match::Same {
                return Push::Duplicate;
            }
            let (tf, tn) = (transpose(&self.first), transpose(frame));
            let pf = Profiles::new(&tf, self.opts.ignore_trailing);
            let hm = either_way(&pf, &Profiles::new(&tn, self.opts.ignore_trailing));
            let pick_h = match (v, hm) {
                (Match::Moved, _) => false,
                (_, Match::Moved) => true,
                _ => {
                    self.lost = true;
                    return Push::NoMatch;
                }
            };
            if pick_h {
                self.direction = Direction::Horizontal;
                self.canvas = tf.as_raw().clone();
                self.canvas_profiles = pf.data.clone();
                self.buckets = pf.buckets;
                self.width = tf.width();
                self.votes = vec![[(0.0, 0.0); VOTE_BANDS]; tf.width() as usize];
                self.sides = (0, tf.width());
                self.cols = matched_columns(0, tf.width(), self.opts.ignore_trailing);
                let th = tf.height();
                self.quality = (0..th).map(|r| row_quality(r, 0, th, None)).collect();
                self.prev = tf;
                self.prev_profiles = pf;
                return self.push_oriented(tn);
            }
            self.direction = Direction::Vertical;
            return self.push_oriented(frame.clone());
        }
        let oriented = if self.direction == Direction::Horizontal {
            transpose(frame)
        } else {
            frame.clone()
        };
        self.push_oriented(oriented)
    }

    fn push_oriented(&mut self, frame: RgbaImage) -> Push {
        if frame.dimensions() != self.prev.dimensions() {
            return Push::NoMatch;
        }
        let profiles = Profiles::of_columns(frame.as_raw(), frame.width(), self.cols);
        let Some((top, footer)) = static_bands(&self.prev_profiles, &profiles, &self.opts) else {
            self.lost = false;
            return Push::Duplicate;
        };
        let bottom = frame.height() - footer;
        // The canvas ends with a footer if its last rows are this frame's
        // static rows (known only once two frames have been compared).
        let len = self.length();
        if footer != self.footer && footer <= len {
            let b = self.buckets;
            let tail = self.canvas_profiles.get((len - footer) as usize * b..);
            let ours = profiles.data.get(bottom as usize * b..);
            let (tail, ours) = (tail.unwrap_or_default(), ours.unwrap_or_default());
            if tail
                .chunks(b)
                .zip(ours.chunks(b))
                .all(|(x, y)| rows_equal(x, y))
            {
                self.footer = footer;
            }
        }
        let all: Vec<usize> = (0..self.buckets).collect();
        let located = self.locate(&profiles, top, bottom, &all).or_else(|| {
            // A text-rich part that did not scroll (a sidebar not yet known
            // from earlier frames) spoils every shifted placement: try again
            // on the columns that changed.
            let active = moving_buckets(&self.prev_profiles, &profiles, top, bottom);
            (active.len() < all.len())
                .then(|| self.locate(&profiles, top, bottom, &active))
                .flatten()
        });
        let Some(p) = located else {
            self.lost = true;
            return Push::NoMatch;
        };
        self.lost = false;
        let content_end = self.content_end() as i64;
        // Overlapping content rows of the frame: the canvas header (as many
        // rows as this frame's static header) is not content.
        let r0 = (top as i64).max(top as i64 - p) as u32;
        let r1 = (bottom as i64).min(content_end - p) as u32;
        if self.frames == 1 && self.quality.len() == self.prev.height() as usize {
            // The first frame was scored before its header and footer were
            // known: score it again now that this pair shows them.
            let pr = self.pointer_row();
            for (r, q) in self.quality.iter_mut().enumerate() {
                *q = row_quality(r as u32, top, bottom, pr);
            }
        }
        self.repair_fresh(&frame, &profiles, p, r0, r1);
        let still = p == self.pos as i64;
        if !still {
            let d = p - self.pos as i64;
            self.velocity = d;
            vote_columns(&self.prev, &frame, d, (top, bottom), &mut self.votes);
        }
        self.prev = frame;
        self.prev_profiles = profiles;
        self.update_columns();
        // Every overlapping row this frame shows more centrally replaces
        // what the canvas has.
        let pr = self.pointer_row();
        for r in r0..r1 {
            let c = (p + r as i64) as usize;
            let q = row_quality(r, top, bottom, pr);
            if self.quality.get(c).is_some_and(|&old| q > old) {
                self.copy_rows_from_prev(p, c as u32..c as u32 + 1);
                if let Some(old) = self.quality.get_mut(c) {
                    *old = q;
                }
            }
        }
        if p < 0 {
            // Scrolled above the start: insert the revealed rows under the header.
            let add = self.insert_above(top, bottom, (-p) as u32);
            self.pos = 0;
            self.frames += 1;
            return Push::Prepended(add);
        }
        let p = p as u32;
        self.pos = p;
        if p + bottom <= content_end as u32 {
            if still {
                return Push::Duplicate;
            }
            self.frames += 1;
            return Push::Known;
        }
        let add = self.append_below(p, top, bottom, footer);
        self.frames += 1;
        Push::Appended(add)
    }

    /// Cut static side strips once the votes show them, and match on the
    /// scrolling columns only from then on.
    fn update_columns(&mut self) {
        let Some(sides) = scrolling_columns(&self.votes) else {
            return;
        };
        if sides == self.sides {
            return;
        }
        self.sides = sides;
        let cols = matched_columns(sides.0, sides.1, self.opts.ignore_trailing);
        if cols == self.cols {
            return;
        }
        self.cols = cols;
        let w = self.width;
        self.prev_profiles = Profiles::of_columns(self.prev.as_raw(), w, cols);
        self.buckets = self.prev_profiles.buckets;
        self.canvas_profiles = Profiles::of_columns(&self.canvas, w, cols).data;
    }

    /// Overwrite canvas rows `rows` with `prev`'s rows (placed at canvas row `p`).
    fn copy_rows_from_prev(&mut self, p: i64, rows: std::ops::Range<u32>) {
        let stride = self.width as usize * 4;
        let b = self.buckets;
        for c in rows {
            let r = (c as i64 - p) as usize;
            let ci = c as usize;
            copy_row(&mut self.canvas, ci, self.prev.as_raw(), r, stride);
            copy_row(
                &mut self.canvas_profiles,
                ci,
                &self.prev_profiles.data,
                r,
                b,
            );
        }
    }

    /// Memory for a canvas of `rows` rows. Without it the capture ends here,
    /// full, and keeps what it has
    /// (`a_capture_there_is_no_memory_to_grow_keeps_what_it_has`).
    fn room_for_rows(&mut self, rows: usize) -> bool {
        let bytes = rows * self.width as usize * 4;
        // A horizontal capture is copied once more at the end (`finish`).
        let copy = self.direction != Direction::Horizontal
            || bytes <= self.canvas.capacity()
            || (self.make_room)(&mut Vec::new(), bytes);
        let room = copy
            && (self.make_room)(&mut self.canvas, bytes)
            && make_room(&mut self.canvas_profiles, rows * self.buckets)
            && make_room(&mut self.quality, rows);
        self.full |= !room;
        self.out_of_memory |= !room;
        room
    }

    /// Room left under `max_length`; sets `full` when `want` rows do not fit.
    fn take_room(&mut self, want: u32) -> u32 {
        let room = self.opts.max_length.saturating_sub(self.length());
        if want >= room {
            self.full = true;
        }
        want.min(room)
    }

    /// Replace the footer with the rows of `prev` (placed at canvas row `p`)
    /// below the content end, then `prev`'s own footer.
    fn append_below(&mut self, p: u32, top: u32, bottom: u32, footer: u32) -> u32 {
        let content_end = self.content_end();
        let want = p + bottom - content_end;
        // The new footer replaces the old one.
        let add = {
            let room = self.opts.max_length.saturating_sub(content_end + footer);
            if want >= room {
                self.full = true;
            }
            want.min(room)
        };
        let rows = content_end + add + (self.prev.height() - bottom);
        if !self.room_for_rows(rows as usize) {
            self.fresh = content_end..content_end;
            return 0;
        }
        let stride = self.width as usize * 4;
        let b = self.buckets;
        let from = (content_end - p) as usize;
        let to = from + add as usize;
        let raw = self.prev.as_raw();
        self.canvas.truncate(content_end as usize * stride);
        let h = self.prev.height() as usize;
        self.canvas
            .extend_from_slice(rows_of(raw, from..to, stride));
        // When the length cap cut the new rows short, the canvas no longer
        // ends with this frame; keep the footer anyway so the result looks
        // complete.
        self.canvas
            .extend_from_slice(rows_of(raw, bottom as usize..h, stride));
        let pd = &self.prev_profiles.data;
        self.canvas_profiles.truncate(content_end as usize * b);
        self.canvas_profiles
            .extend_from_slice(rows_of(pd, from..to, b));
        self.canvas_profiles
            .extend_from_slice(rows_of(pd, bottom as usize..h, b));
        let pr = self.pointer_row();
        let h = self.prev.height();
        self.quality.truncate(content_end as usize);
        self.quality
            .extend((from as u32..to as u32).map(|r| row_quality(r, top, bottom, pr)));
        self.quality.extend((bottom..h).map(|_| 0));
        self.footer = footer;
        self.fresh = content_end..content_end + add;
        add
    }

    /// Insert the `n` content rows of `prev` that lie above the canvas
    /// content (frame rows `top..top + n`) right below the `top` header rows.
    fn insert_above(&mut self, top: u32, bottom: u32, n: u32) -> u32 {
        let add = self.take_room(n);
        if !self.room_for_rows((self.length() + add) as usize) {
            self.fresh = top..top;
            return 0;
        }
        // Keep the rows closest to the existing content when capped.
        let (from, to) = ((top + n - add) as usize, (top + n) as usize);
        let stride = self.width as usize * 4;
        let b = self.buckets;
        let at = top as usize;
        let rows = rows_of(self.prev.as_raw(), from..to, stride).to_vec();
        self.canvas.splice(at * stride..at * stride, rows);
        let profs = rows_of(&self.prev_profiles.data, from..to, b).to_vec();
        self.canvas_profiles.splice(at * b..at * b, profs);
        let pr = self.pointer_row();
        let q: Vec<u16> = (from as u32..to as u32)
            .map(|r| row_quality(r, top, bottom, pr))
            .collect();
        self.quality.splice(at..at, q);
        self.fresh = top..top + add;
        add
    }

    /// Where the content rows `top..bottom` of a frame lie in the canvas: the
    /// canvas row of the frame's first row, negative when the frame shows
    /// content above the canvas. Candidates are tried outwards from the
    /// position the last movement predicts, so on ties that one wins.
    fn locate(&self, prof: &Profiles, top: u32, bottom: u32, active: &[usize]) -> Option<i64> {
        let b = self.buckets;
        let content_end = self.content_end() as i64;
        let band = bottom.checked_sub(top)?;
        let min_overlap = MIN_OVERLAP.min(band / 2).max(4);
        if band < min_overlap || content_end < (top + min_overlap) as i64 {
            return None;
        }
        // Lowest / highest position that still overlaps `min_overlap` rows.
        let min_p = -((band - min_overlap) as i64);
        let max_p = content_end - (top + min_overlap) as i64;
        // informative_before[r]: content rows of the frame above row r.
        let mut informative_before = Vec::with_capacity(bottom as usize + 1);
        let mut n = 0;
        for r in 0..=bottom {
            informative_before.push(n);
            if r >= top && r < bottom && informative_in(prof.row(r), active) {
                n += 1;
            }
        }
        // Content rows of the frame in `r0..r1`.
        let informative = |r0: u32, r1: u32| match (
            informative_before.get(r1 as usize),
            informative_before.get(r0 as usize),
        ) {
            (Some(a), Some(b)) => a - b,
            _ => 0,
        };
        let enough = |r0: u32, r1: u32| {
            r1 >= r0 + min_overlap && informative(r0, r1) >= MIN_INFORMATIVE_ROWS
        };
        let max_cost = self.opts.max_cost;
        let budget = std::cell::Cell::new(SEARCH_BUDGET);
        // Mean cost of placing the frame at `p`, or `None` above `limit`.
        let cost_at = |p: i64, limit: f32| -> Option<(f32, u32)> {
            let r0 = (top as i64).max(top as i64 - p) as u32;
            let r1 = (bottom as i64).min(content_end - p) as u32;
            if !enough(r0, r1) {
                return None;
            }
            // Rows added by the last frame are not confirmed yet (that grab
            // may have been torn); match on the older rows when they are at
            // least half of the overlap. (Scoring one placement on a small
            // part only lets a uniform area "match" at the wrong offset.)
            let f0 = (self.fresh.start as i64 - p).clamp(r0 as i64, r1 as i64) as u32;
            let f1 = (self.fresh.end as i64 - p).clamp(r0 as i64, r1 as i64) as u32;
            let half = (r1 - r0).div_ceil(2);
            let (r0, r1) = if f0 == f1 {
                (r0, r1)
            } else if f0 - r0 >= half && f0 - r0 >= r1 - f1 && enough(r0, f0) {
                (r0, f0)
            } else if r1 - f1 >= half && enough(f1, r1) {
                (f1, r1)
            } else {
                (r0, r1)
            };
            let rows = r1 - r0;
            // Normalise by the rows that carry content: on a mostly blank
            // screen, averaging over every row would dilute a mismatch of
            // the text rows until unrelated content "matched".
            let weight = informative(r0, r1).max(1) as f32 * active.len() as f32;
            let lim = (limit * weight) as u64;
            let mut sum = 0u64;
            for r in r0..r1 {
                budget.set(budget.get() - 1);
                let c = (p + r as i64) as usize;
                let (cr, fr) = (rows_of(&self.canvas_profiles, c..c + 1, b), prof.row(r));
                sum += active
                    .iter()
                    .map(|&i| match (cr.get(i), fr.get(i)) {
                        (Some(x), Some(y)) => x.abs_diff(*y) as u64,
                        _ => 0,
                    })
                    .sum::<u64>();
                if sum > lim {
                    return None;
                }
            }
            Some((sum as f32 / weight, rows))
        };
        let pos = self.pos as i64;
        // Search outwards from where the last movement would put the frame:
        // on ties (an area of identical rows) the expected movement wins.
        let center = (pos + self.velocity).clamp(min_p, max_p.max(min_p));
        // (position, cost) of every candidate under the bound.
        let mut found: Vec<(i64, f32)> = Vec::new();
        let mut best: Option<(i64, f32, u32)> = None;
        'search: for d in 0.. {
            let fwd = Some(center + d).filter(|&p| p <= max_p);
            let back = Some(center - d).filter(|&p| d > 0 && p >= min_p);
            if center + d > max_p && center - d < min_p {
                break;
            }
            for p in [fwd, back].into_iter().flatten() {
                if budget.get() <= 0 {
                    break 'search;
                }
                // Anything worse than twice the best (plus noise) can neither
                // win nor make the best ambiguous.
                let limit = best.map_or(max_cost, |(_, c, _)| max_cost.min(c * 2.0 + 1.0));
                let Some((c, rows)) = cost_at(p, limit) else {
                    continue;
                };
                found.push((p, c));
                // Staying put needs a clearly better rival to lose (a small
                // animated element can make a still frame differ a little).
                let margin = match best {
                    Some((bp, ..)) if bp == pos => 0.05,
                    _ => 1e-4,
                };
                if best.is_none_or(|(_, bc, _)| c + margin < bc) {
                    best = Some((p, c, rows));
                }
            }
        }
        let (p, c, rows) = best?;
        if (rows as f32) < band as f32 * UNIQUE_BELOW {
            let rival = found
                .iter()
                .filter(|f| f.0.abs_diff(p) > RIVAL_DISTANCE as u64)
                .map(|f| f.1)
                .fold(f32::MAX, f32::min);
            if rival < c * 2.0 + 1.0 {
                return None;
            }
        }
        Some(p)
    }

    /// Rows added by the previous frame are not confirmed (that grab may have
    /// been torn or caught a repaint): where the newly placed frame (at
    /// canvas row `p`, overlapping content rows `r0..r1`) shows clearly
    /// different content there, its rows win. Small differences (a hover
    /// highlight under the pointer) are left alone, so they are not copied
    /// into the result at every frame position.
    fn repair_fresh(&mut self, frame: &RgbaImage, prof: &Profiles, p: i64, r0: u32, r1: u32) {
        let b = self.buckets;
        let stride = self.width as usize * 4;
        for r in r0..r1 {
            let c = p + r as i64;
            if c < self.fresh.start as i64 || c >= self.fresh.end as i64 {
                continue;
            }
            let (ci, ri) = (c as usize, r as usize);
            let old = rows_of(&self.canvas_profiles, ci..ci + 1, b);
            if row_diff(old, prof.row(r)) <= REPAIR_DIFF * b as u32 {
                continue;
            }
            copy_row(&mut self.canvas, ci, frame.as_raw(), ri, stride);
            copy_row(&mut self.canvas_profiles, ci, &prof.data, ri, b);
        }
    }

    /// The stitched image in its final orientation.
    pub fn finish(self) -> RgbaImage {
        let len = self.length();
        let mut canvas = self.canvas;
        // The room left over would stay as long as the image does. Without
        // memory it does: giving it back may take a second copy.
        if self.direction != Direction::Horizontal && !self.out_of_memory {
            canvas.shrink_to_fit();
        }
        let mut img = RgbaImage::from_raw(self.width, len, canvas).unwrap_or_default();
        if self.sides != (0, self.width) {
            let first = if self.direction == Direction::Horizontal {
                transpose(&self.first)
            } else {
                self.first
            };
            show_static_sides_once(&mut img, &first, self.sides, self.footer);
        }
        if self.direction == Direction::Horizontal {
            untranspose(&img)
        } else {
            img
        }
    }
}

/// The columns outside `sides` did not scroll (a sidebar next to a chat):
/// every append copied them along, so they repeat down `img`. Lay them out
/// like the window stretched to the full length instead: as the first frame
/// showed them at the top, the bottom `footer` rows as the last frame showed
/// them (already in `img`), and the strip's main colour in between.
fn show_static_sides_once(img: &mut RgbaImage, first: &RgbaImage, sides: (u32, u32), footer: u32) {
    let (w, len) = img.dimensions();
    let body = len.saturating_sub(footer);
    let top = first.height().saturating_sub(footer).min(body);
    for (x0, x1) in [(0, sides.0), (sides.1, w)] {
        if x0 >= x1 {
            continue;
        }
        let fill = main_colour(first, x0..x1, 0..top);
        for y in 0..body {
            for x in x0..x1 {
                let px = if y < top {
                    *first.get_pixel(x, y)
                } else {
                    fill
                };
                img.put_pixel(x, y, px);
            }
        }
    }
}

/// The most frequent colour in a region (its background).
fn main_colour(
    img: &RgbaImage,
    xs: std::ops::Range<u32>,
    ys: std::ops::Range<u32>,
) -> image::Rgba<u8> {
    let mut counts = std::collections::HashMap::<[u8; 4], u32>::new();
    for y in ys.step_by(2) {
        for x in xs.clone().step_by(2) {
            *counts.entry(img.get_pixel(x, y).0).or_default() += 1;
        }
    }
    let best = counts.into_iter().max_by_key(|&(c, n)| (n, c));
    image::Rgba(best.map_or([255, 255, 255, 255], |(c, _)| c))
}

/// Stitch a finished sequence of frames. Frames that do not match are skipped.
pub fn stitch(frames: &[RgbaImage], opts: StitchOptions) -> Option<RgbaImage> {
    let (first, rest) = frames.split_first()?;
    let mut s = Stitcher::new(first.clone(), opts);
    for f in rest {
        if s.push(f) == Push::Full {
            break;
        }
    }
    Some(s.finish())
}

/// Progress of an [`auto_scroll`] run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoProgress {
    pub frames: u32,
    pub width: u32,
    pub height: u32,
}

/// What [`auto_scroll`] should do after a progress report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Continue,
    /// Finish now and keep what was stitched so far.
    Stop,
    /// Abort and discard everything.
    Cancel,
}

/// Why an automatic scrolling capture ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoEnd {
    /// The view stopped moving after it had moved: the end was reached.
    Reached,
    /// The view never moved: it was already at the end, or the window does
    /// not react to synthetic wheel input (e.g. it runs elevated).
    NoMovement,
    /// Frames repeatedly could not be placed (the content changes while
    /// scrolling, or the steps are too large for this window).
    Lost,
    /// The maximum length was reached.
    Full,
    /// There was no memory for a longer image.
    OutOfMemory,
    /// `max_steps` scroll steps were taken.
    MaxSteps,
    /// The caller asked to stop ([`Control::Stop`]).
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoScrollOptions {
    pub stitch: StitchOptions,
    /// Wheel notches for the first scroll; adapted afterwards so each step
    /// moves roughly `target_fraction` of the frame.
    pub initial_notches: i32,
    pub max_notches: i32,
    pub target_fraction: f32,
    /// Give up after this many scroll steps.
    pub max_steps: u32,
    /// After a scroll, the view is grabbed every `settle_poll` until two grabs
    /// in a row are (nearly) identical (smooth scrolling has finished) and
    /// differ from the view before the scroll, at most `settle_polls` times.
    pub settle_poll: Duration,
    pub settle_polls: u32,
    /// A view that has not changed after this many grabs did not scroll
    /// (the end of the page): stop waiting.
    pub idle_polls: u32,
    /// At the apparent end, wait this long once and try again: pages that
    /// load more content as you scroll need a moment.
    pub end_wait: Duration,
}

impl Default for AutoScrollOptions {
    fn default() -> Self {
        Self {
            stitch: StitchOptions::default(),
            initial_notches: 3,
            max_notches: 15,
            target_fraction: 0.6,
            max_steps: 400,
            settle_poll: Duration::from_millis(40),
            settle_polls: 15,
            idle_polls: 5,
            end_wait: Duration::from_millis(700),
        }
    }
}

/// Automatic scrolling, one step at a time, on a [`Stitcher`] the caller
/// owns: the caller can interleave its own (manual) frames or stop at any
/// point and still keep the stitcher.
///
/// All I/O goes through closures: `grab` captures the region (same size
/// every time), `scroll(n)` sends `n` wheel notches (positive = down /
/// right, negative = back) and returns at once, `sleep` waits.
pub struct AutoScroller {
    opts: AutoScrollOptions,
    /// Frame length along the scroll axis.
    frame_len: u32,
    notches: i32,
    /// The latest grab (what the view showed before the next scroll).
    last: RgbaImage,
    dupes: u32,
    fails: u32,
    steps: u32,
    moved: bool,
    waited_at_end: bool,
}

impl AutoScroller {
    /// `first` is the frame the stitcher was started with.
    pub fn new(first: &RgbaImage, opts: AutoScrollOptions) -> Self {
        let frame_len = match opts.stitch.direction {
            Direction::Horizontal => first.width(),
            _ => first.height(),
        };
        Self {
            notches: opts.initial_notches.clamp(1, opts.max_notches.max(1)),
            opts,
            frame_len,
            last: first.clone(),
            dupes: 0,
            fails: 0,
            steps: 0,
            moved: false,
            waited_at_end: false,
        }
    }

    /// The caller pushed a frame of its own (e.g. the user scrolled): later
    /// steps compare against it.
    pub fn saw(&mut self, frame: &RgbaImage) {
        self.last = frame.clone();
        self.dupes = 0;
    }

    /// Scroll once, wait for the view to settle and push the frame.
    /// `Some(end)` means the capture is complete.
    pub fn step<E>(
        &mut self,
        st: &mut Stitcher,
        grab: &mut impl FnMut() -> Result<RgbaImage, E>,
        scroll: &mut impl FnMut(i32),
        sleep: &mut impl FnMut(Duration),
    ) -> Result<Option<AutoEnd>, E> {
        if let Some(end) = full(st) {
            return Ok(Some(end));
        }
        if self.steps >= self.opts.max_steps {
            return Ok(Some(AutoEnd::MaxSteps));
        }
        self.steps += 1;
        scroll(self.notches);
        let f = self.settle(grab, sleep)?;
        let pushed = st.push(&f);
        self.last = f;
        match pushed {
            Push::Appended(n) => {
                self.dupes = 0;
                self.fails = 0;
                self.moved = true;
                // Adapt the step size: pixels per notch from this step.
                let per_notch = n as f32 / self.notches as f32;
                if per_notch >= 1.0 {
                    let want =
                        (self.frame_len as f32 * self.opts.target_fraction / per_notch) as i32;
                    self.notches = want.clamp(1, self.opts.max_notches.max(1));
                }
            }
            Push::Duplicate => {
                self.dupes += 1;
                if !self.waited_at_end {
                    // The end, or more is loading: one more try after a pause.
                    self.waited_at_end = true;
                    sleep(self.opts.end_wait);
                    return Ok(None);
                }
                if self.dupes >= 2 {
                    return Ok(Some(if self.moved {
                        AutoEnd::Reached
                    } else {
                        AutoEnd::NoMovement
                    }));
                }
            }
            // Moved, but backwards: keep going from there.
            Push::Known | Push::Prepended(_) => self.moved = true,
            Push::NoMatch => {
                self.fails += 1;
                if self.fails >= 3 {
                    return Ok(Some(AutoEnd::Lost));
                }
                // Scrolled too far (or content changed): go back, take smaller steps.
                scroll(-self.notches);
                self.notches = (self.notches / 2).max(1);
                self.last = self.settle(grab, sleep)?;
            }
            Push::Full => return Ok(Some(full(st).unwrap_or(AutoEnd::Full))),
        }
        Ok(full(st))
    }

    /// Grab until the view has finished moving: two identical grabs in a
    /// row that differ from the view before the scroll. A view that does not
    /// move at all (or keeps animating) is returned after `settle_polls`.
    fn settle<E>(
        &self,
        grab: &mut impl FnMut() -> Result<RgbaImage, E>,
        sleep: &mut impl FnMut(Duration),
    ) -> Result<RgbaImage, E> {
        settle_after(&self.last, &self.opts, grab, sleep)
    }
}

/// Why `st` takes no more, when it does not.
fn full(st: &Stitcher) -> Option<AutoEnd> {
    st.is_full().then_some(if st.is_out_of_memory() {
        AutoEnd::OutOfMemory
    } else {
        AutoEnd::Full
    })
}

/// Grab until the view has finished moving after a scroll from `last`:
/// two identical grabs in a row that differ from `last`. A view that does
/// not move at all (or keeps animating) is returned after `settle_polls`.
fn settle_after<E>(
    last: &RgbaImage,
    opts: &AutoScrollOptions,
    grab: &mut impl FnMut() -> Result<RgbaImage, E>,
    sleep: &mut impl FnMut(Duration),
) -> Result<RgbaImage, E> {
    sleep(opts.settle_poll);
    let mut cur = grab()?;
    let mut moved = !nearly_same(&cur, last);
    for i in 1..opts.settle_polls.max(1) {
        // Wheel input shows within a few frames; if nothing has changed
        // by now, nothing will (the end of the page).
        if !moved && i >= opts.idle_polls {
            return Ok(cur);
        }
        sleep(opts.settle_poll);
        let next = grab()?;
        moved |= !nearly_same(&next, last);
        if moved && nearly_same(&next, &cur) {
            return Ok(next);
        }
        cur = next;
    }
    Ok(cur)
}

/// Two grabs differ in no more than a few pixels: a blinking text cursor or
/// a small animation, not movement.
fn nearly_same(a: &RgbaImage, b: &RgbaImage) -> bool {
    if a.dimensions() != b.dimensions() {
        return false;
    }
    let allowed = ((a.width() * a.height()) as usize / 2000).max(16);
    let mut differing = 0;
    for (p, q) in a
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_raw().as_chunks::<4>().0)
    {
        if p != q {
            differing += 1;
            if differing > allowed {
                return false;
            }
        }
    }
    true
}

/// Drive a complete automatic scrolling capture (see [`AutoScroller`]).
///
/// `progress` is told about every step and decides whether to go on:
/// [`Control::Stop`] ends early with what was stitched so far,
/// [`Control::Cancel`] discards it (the function then returns `Ok(None)`).
pub fn auto_scroll<E>(
    mut grab: impl FnMut() -> Result<RgbaImage, E>,
    mut scroll: impl FnMut(i32),
    mut sleep: impl FnMut(Duration),
    mut progress: impl FnMut(AutoProgress) -> Control,
    opts: AutoScrollOptions,
) -> Result<Option<(RgbaImage, AutoEnd)>, E> {
    let first = grab()?;
    let mut auto = AutoScroller::new(&first, opts);
    let mut st = Stitcher::new(
        first,
        StitchOptions {
            direction: if opts.stitch.direction == Direction::Auto {
                Direction::Vertical
            } else {
                opts.stitch.direction
            },
            ..opts.stitch
        },
    );
    let report = |st: &Stitcher| {
        let (width, height) = st.size();
        AutoProgress {
            frames: st.frames(),
            width,
            height,
        }
    };
    let mut control = progress(report(&st));
    let end = loop {
        match control {
            Control::Continue => {}
            Control::Stop => break AutoEnd::Stopped,
            Control::Cancel => return Ok(None),
        }
        if let Some(end) = auto.step(&mut st, &mut grab, &mut scroll, &mut sleep)? {
            break end;
        }
        control = progress(report(&st));
    };
    Ok(Some((st.finish(), end)))
}

/// Limits of [`auto_scroll_both`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BothOptions {
    /// Each column's vertical pass (its `stitch.max_length` caps the height).
    pub column: AutoScrollOptions,
    /// The result stops growing to the right at this width.
    pub max_width: u32,
    /// The result stops growing to the right before it has more pixels.
    pub max_pixels: u64,
    /// Each step to the right moves about this fraction of the view.
    pub step_fraction: f32,
}

impl Default for BothOptions {
    fn default() -> Self {
        Self {
            column: AutoScrollOptions::default(),
            max_width: 30_000,
            max_pixels: 200_000_000,
            step_fraction: 0.5,
        }
    }
}

/// Wheel steps a return to the top may take before it gives up.
const MAX_RETURN_STEPS: u32 = 400;
/// Smaller steps to the right tried after one that went too far.
const MAX_STEP_RETRIES: u32 = 4;

/// Drive an automatic capture of a view that scrolls both ways (the whole
/// scrolling area): the view goes to the top, each column is captured with a
/// vertical pass ([`auto_scroll`]), the view goes back to the top and moves
/// right by about [`BothOptions::step_fraction`] of its width, until it no
/// longer moves right. Columns are placed side by side at the offsets
/// measured between their top frames.
///
/// `scroll(n, horizontal)` sends `n` wheel notches (positive = down or
/// right) and returns at once; the other closures are as for
/// [`auto_scroll`]. `Ok(None)` means cancelled.
pub fn auto_scroll_both<E>(
    mut grab: impl FnMut() -> Result<RgbaImage, E>,
    mut scroll: impl FnMut(i32, bool),
    mut sleep: impl FnMut(Duration),
    mut progress: impl FnMut(AutoProgress) -> Control,
    opts: BothOptions,
) -> Result<Option<(RgbaImage, AutoEnd)>, E> {
    let settle = opts.column;
    let mut view = to_top(&mut grab, &mut scroll, &mut sleep, &settle)?;
    let view_width = view.width().max(1);
    let mut columns: Vec<(u32, RgbaImage)> = Vec::new();
    let mut frames = 0;
    let mut x = 0u32;
    let mut notches = settle.initial_notches.clamp(1, settle.max_notches.max(1));
    let mut moved_any = false;
    let end = loop {
        let height_so_far = columns.iter().map(|(_, c)| c.height()).max().unwrap_or(0);
        let column = auto_scroll(
            &mut grab,
            |n| scroll(n, false),
            &mut sleep,
            |p| {
                progress(AutoProgress {
                    frames: frames + p.frames,
                    width: x + p.width,
                    height: height_so_far.max(p.height),
                })
            },
            settle,
        )?;
        let Some((image, column_end)) = column else {
            return Ok(None);
        };
        frames += 1;
        moved_any |= column_end != AutoEnd::NoMovement;
        let height = height_so_far.max(image.height());
        let width = x.saturating_add(image.width());
        if !columns.is_empty()
            && (width > opts.max_width || u64::from(width) * u64::from(height) > opts.max_pixels)
        {
            break AutoEnd::Full;
        }
        // Without memory for this column there is none for the next, nor for a
        // copy of this one.
        if column_end == AutoEnd::OutOfMemory && columns.is_empty() {
            return Ok(Some((image, column_end)));
        }
        columns.push((x, image));
        if matches!(column_end, AutoEnd::Stopped | AutoEnd::OutOfMemory) {
            break column_end;
        }
        // Back to the top of this column, then one step to the right.
        view = to_top(&mut grab, &mut scroll, &mut sleep, &settle)?;
        let mut step = None;
        for _ in 0..MAX_STEP_RETRIES {
            scroll(notches, true);
            let next = settle_after(&view, &settle, &mut grab, &mut sleep)?;
            let mut measure = Stitcher::new(
                view.clone(),
                StitchOptions {
                    direction: Direction::Horizontal,
                    ..settle.stitch
                },
            );
            match measure.push(&next) {
                Push::Appended(n) => {
                    let per_notch = n as f32 / notches as f32;
                    if per_notch >= 1.0 {
                        let want = view_width as f32 * opts.step_fraction / per_notch;
                        notches = (want as i32).clamp(1, settle.max_notches.max(1));
                    }
                    step = Some(n);
                    break;
                }
                // Too far for the frames to overlap: back, and smaller steps.
                Push::NoMatch => {
                    scroll(-notches, true);
                    view = settle_after(&next, &settle, &mut grab, &mut sleep)?;
                    notches = (notches / 2).max(1);
                }
                // It did not move right: the right end.
                Push::Duplicate | Push::Known | Push::Prepended(_) | Push::Full => break,
            }
        }
        let Some(n) = step else {
            break if moved_any {
                AutoEnd::Reached
            } else {
                AutoEnd::NoMovement
            };
        };
        moved_any = true;
        x = x.saturating_add(n);
        if progress(AutoProgress {
            frames,
            width: x,
            height,
        }) == Control::Cancel
        {
            return Ok(None);
        }
    };
    Ok(Some(join(columns, end, make_room)))
}

/// The columns side by side, each at its offset. Without memory for that the
/// first one alone, as after a vertical capture: asking for the image all the
/// same ended the program, and everything captured was lost
/// (`columns_there_is_no_memory_to_join_leave_the_first`).
fn join(
    columns: Vec<(u32, RgbaImage)>,
    end: AutoEnd,
    make_room: fn(&mut Vec<u8>, usize) -> bool,
) -> (RgbaImage, AutoEnd) {
    let width = columns
        .iter()
        .map(|(x, c)| x.saturating_add(c.width()))
        .max()
        .unwrap_or(0);
    let height = columns.iter().map(|(_, c)| c.height()).max().unwrap_or(0);
    let bytes = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    let mut pixels = Vec::new();
    if make_room(&mut pixels, bytes) {
        pixels.resize(bytes, 0);
        if let Some(mut out) = RgbaImage::from_raw(width, height, pixels) {
            for (x, c) in &columns {
                imageops::replace(&mut out, c, i64::from(*x), 0);
            }
            return (out, end);
        }
    }
    let first = columns.into_iter().next();
    (
        first.map(|(_, c)| c).unwrap_or_default(),
        AutoEnd::OutOfMemory,
    )
}

/// Scroll up until the view stops moving; the view at the top.
fn to_top<E>(
    grab: &mut impl FnMut() -> Result<RgbaImage, E>,
    scroll: &mut impl FnMut(i32, bool),
    sleep: &mut impl FnMut(Duration),
    opts: &AutoScrollOptions,
) -> Result<RgbaImage, E> {
    let mut view = grab()?;
    for _ in 0..MAX_RETURN_STEPS {
        scroll(-opts.max_notches.max(1), false);
        let next = settle_after(&view, opts, grab, sleep)?;
        if nearly_same(&next, &view) {
            return Ok(next);
        }
        view = next;
    }
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A deterministic, non-repeating "document": text-like noise lines.
    fn page(w: u32, h: u32, seed: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let line = y / 7;
            let mut v = (line.wrapping_mul(2654435761) ^ seed.wrapping_mul(0x9E37_79B9)) >> 7;
            v ^= (x / 5).wrapping_mul(40503) ^ line.wrapping_mul(97);
            v = v.wrapping_mul(2246822519) >> 13;
            let ink = if y % 7 < 5 && v.is_multiple_of(3) {
                30
            } else {
                240
            };
            Rgba([
                ink,
                (ink as u32 + (y % 13)) as u8,
                (ink as u32 + (x % 11)) as u8,
                255,
            ])
        })
    }

    fn crop(img: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> RgbaImage {
        imageops::crop_imm(img, x, y, w, h).to_image()
    }

    /// Frames of a viewport `vh` tall scrolled by `steps`, with optional
    /// sticky header/footer bands painted on top.
    fn frames_with_bands(
        doc: &RgbaImage,
        vh: u32,
        offsets: &[u32],
        header: u32,
        footer: u32,
    ) -> Vec<RgbaImage> {
        let w = doc.width();
        offsets
            .iter()
            .map(|&o| {
                let mut f = crop(doc, 0, o, w, vh);
                for y in 0..header {
                    for x in 0..w {
                        f.put_pixel(x, y, Rgba([200, 30, 30, 255]));
                    }
                }
                for y in vh - footer..vh {
                    for x in 0..w {
                        f.put_pixel(x, y, Rgba([(x % 255) as u8, 90, 200, 255]));
                    }
                }
                f
            })
            .collect()
    }

    #[test]
    fn stitches_plain_vertical_scroll() {
        let doc = page(200, 1000, 1);
        let offsets = [0, 120, 250, 400, 520, 700];
        let frames: Vec<_> = offsets
            .iter()
            .map(|&o| crop(&doc, 0, o, 200, 300))
            .collect();
        let out = stitch(&frames, StitchOptions::default()).unwrap();
        assert_eq!(out.dimensions(), (200, 1000));
        assert_eq!(out, doc);
    }

    #[test]
    fn duplicates_are_ignored_and_reported() {
        let doc = page(160, 600, 2);
        let a = crop(&doc, 0, 0, 160, 200);
        let mut s = Stitcher::new(a.clone(), StitchOptions::default());
        assert_eq!(s.push(&a), Push::Duplicate);
        assert_eq!(s.push(&crop(&doc, 0, 50, 160, 200)), Push::Appended(50));
        assert_eq!(s.push(&crop(&doc, 0, 50, 160, 200)), Push::Duplicate);
        assert_eq!(s.frames(), 2);
        assert_eq!(s.finish(), crop(&doc, 0, 0, 160, 250));
    }

    #[test]
    fn sticky_header_and_footer_appear_once() {
        let doc = page(180, 900, 3);
        let (vh, hdr, ftr) = (300, 40, 30);
        let frames = frames_with_bands(&doc, vh, &[0, 100, 230, 380, 520, 600], hdr, ftr);
        let out = stitch(&frames, StitchOptions::default()).unwrap();
        // header + content from doc rows [hdr, 600 + vh - ftr) + footer
        let content = 600 + vh - ftr - hdr;
        assert_eq!(out.height(), hdr + content + ftr);
        assert_eq!(crop(&out, 0, 0, 180, hdr), crop(&frames[0], 0, 0, 180, hdr));
        assert_eq!(
            crop(&out, 0, hdr, 180, content),
            crop(&doc, 0, hdr, 180, content)
        );
        assert_eq!(
            crop(&out, 0, hdr + content, 180, ftr),
            crop(&frames[5], 0, vh - ftr, 180, ftr)
        );
    }

    #[test]
    fn changing_scrollbar_column_is_ignored() {
        let doc = page(240, 800, 4);
        let offsets = [0u32, 150, 300, 450, 500];
        let frames: Vec<_> = offsets
            .iter()
            .map(|&o| {
                let mut f = crop(&doc, 0, o, 240, 300);
                // A scrollbar thumb at the right edge that moves with the offset.
                for y in 0..300 {
                    for x in 226..240 {
                        let on = y >= o * 300 / 800 && y < o * 300 / 800 + 110;
                        f.put_pixel(
                            x,
                            y,
                            if on {
                                Rgba([120, 120, 120, 255])
                            } else {
                                Rgba([235, 235, 235, 255])
                            },
                        );
                    }
                }
                f
            })
            .collect();
        let out = stitch(&frames, StitchOptions::default()).unwrap();
        assert_eq!(out.height(), 800);
        assert_eq!(crop(&out, 0, 0, 220, 800), crop(&doc, 0, 0, 220, 800));
    }

    #[test]
    fn unrelated_frame_is_rejected() {
        let a = page(150, 200, 5);
        let b = page(150, 200, 99);
        let mut s = Stitcher::new(a, StitchOptions::default());
        assert_eq!(s.push(&b), Push::NoMatch);
        assert_eq!(s.length(), 200);
    }

    #[test]
    fn scrolling_above_the_start_grows_upward() {
        let doc = page(150, 600, 6);
        let mut s = Stitcher::new(crop(&doc, 0, 200, 150, 200), StitchOptions::default());
        assert_eq!(s.push(&crop(&doc, 0, 100, 150, 200)), Push::Prepended(100));
        assert_eq!(s.push(&crop(&doc, 0, 300, 150, 200)), Push::Appended(100));
        assert_eq!(s.push(&crop(&doc, 0, 0, 150, 200)), Push::Prepended(100));
        assert_eq!(s.finish(), crop(&doc, 0, 0, 150, 500));
    }

    #[test]
    fn growing_upward_keeps_the_sticky_header_on_top() {
        let doc = page(180, 1200, 30);
        let (vh, hdr, ftr) = (300, 40, 30);
        // Start in the middle, scroll up to the top, then down past the start.
        let offsets = [500, 380, 250, 100, 0, 180, 360, 540, 720, 900];
        let frames = frames_with_bands(&doc, vh, &offsets, hdr, ftr);
        let out = stitch(&frames, StitchOptions::default()).unwrap();
        let content = 900 + vh - ftr - hdr;
        assert_eq!(out.height(), hdr + content + ftr);
        assert_eq!(crop(&out, 0, 0, 180, hdr), crop(&frames[0], 0, 0, 180, hdr));
        assert_eq!(
            crop(&out, 0, hdr, 180, content),
            crop(&doc, 0, hdr, 180, content)
        );
    }

    #[test]
    fn panoramic_first_move_may_go_left() {
        let doc = page(700, 150, 31);
        let opts = StitchOptions {
            direction: Direction::Auto,
            ignore_trailing: 0,
            ..Default::default()
        };
        let mut s = Stitcher::new(crop(&doc, 400, 0, 250, 150), opts);
        assert_eq!(s.push(&crop(&doc, 250, 0, 250, 150)), Push::Prepended(150));
        assert_eq!(s.direction(), Direction::Horizontal);
        assert_eq!(s.push(&crop(&doc, 100, 0, 250, 150)), Push::Prepended(150));
        assert_eq!(s.push(&crop(&doc, 450, 0, 250, 150)), Push::Appended(50));
        assert_eq!(s.finish(), crop(&doc, 100, 0, 600, 150));
    }

    #[test]
    fn horizontal_stitching() {
        let doc = page(900, 160, 7);
        let frames: Vec<_> = [0u32, 200, 380, 600]
            .iter()
            .map(|&o| crop(&doc, o, 0, 300, 160))
            .collect();
        let opts = StitchOptions {
            direction: Direction::Horizontal,
            ignore_trailing: 0,
            ..Default::default()
        };
        let out = stitch(&frames, opts).unwrap();
        assert_eq!(out, doc);
    }

    #[test]
    fn auto_direction_picks_horizontal_pan() {
        let doc = page(700, 150, 8);
        let opts = StitchOptions {
            direction: Direction::Auto,
            ignore_trailing: 0,
            ..Default::default()
        };
        let mut s = Stitcher::new(crop(&doc, 0, 0, 250, 150), opts);
        assert_eq!(s.push(&crop(&doc, 0, 0, 250, 150)), Push::Duplicate);
        assert_eq!(s.direction(), Direction::Auto);
        assert_eq!(s.push(&crop(&doc, 120, 0, 250, 150)), Push::Appended(120));
        assert_eq!(s.direction(), Direction::Horizontal);
        assert_eq!(s.push(&crop(&doc, 300, 0, 250, 150)), Push::Appended(180));
        assert_eq!(s.push(&crop(&doc, 450, 0, 250, 150)), Push::Appended(150));
        assert_eq!(s.size(), (700, 150));
        assert_eq!(s.finish(), doc);
    }

    #[test]
    fn auto_direction_picks_vertical_scroll() {
        let doc = page(200, 700, 9);
        let opts = StitchOptions {
            direction: Direction::Auto,
            ..Default::default()
        };
        let mut s = Stitcher::new(crop(&doc, 0, 0, 200, 250), opts);
        assert_eq!(s.push(&crop(&doc, 0, 90, 200, 250)), Push::Appended(90));
        assert_eq!(s.direction(), Direction::Vertical);
        assert_eq!(s.finish(), crop(&doc, 0, 0, 200, 340));
    }

    /// A capture of a very long page: every row once, in memory little more than
    /// its pixels while it grows, and only them at the end.
    #[test]
    fn a_long_capture_takes_little_more_memory_than_its_pixels() {
        let doc = page(40, 10_000, 7);
        let opts = StitchOptions {
            max_length: 200_000,
            ignore_trailing: 0,
            ..Default::default()
        };
        let mut s = Stitcher::new(crop(&doc, 0, 0, 40, 1000), opts);
        for o in (700..=9_000).step_by(700).chain([9_000]) {
            s.push(&crop(&doc, 0, o, 40, 1000));
            let (has, needs) = (s.canvas.capacity(), s.canvas.len());
            assert!(has <= needs + needs / 7, "{has} bytes for {needs}");
        }
        let out = s.finish();
        assert_eq!(out.dimensions(), (40, 10_000));
        assert_eq!(out.as_raw().capacity(), out.as_raw().len());
        assert!(out == doc);
    }

    /// Out of memory, the capture ends with what it has, footer included; the
    /// program ended. No vector is asked for more than there can be.
    #[test]
    fn a_capture_there_is_no_memory_to_grow_keeps_what_it_has() {
        assert!(!make_room(&mut vec![0u8; 4], isize::MAX as usize));
        let doc = page(200, 1000, 1);
        for (offsets, size) in [([0, 100, 250], (200, 400)), ([600, 500, 300], (200, 400))] {
            let frames = frames_with_bands(&doc, 300, &offsets, 0, 30);
            let mut s = Stitcher::new(frames[0].clone(), StitchOptions::default());
            assert!(matches!(
                s.push(&frames[1]),
                Push::Appended(100) | Push::Prepended(100)
            ));
            let had = s.canvas.clone();
            s.canvas.reserve(1000);
            let room = s.canvas.capacity();
            s.make_room = |v, len| len <= v.len();
            assert!(matches!(
                s.push(&frames[2]),
                Push::Appended(0) | Push::Prepended(0)
            ));
            assert!(s.is_full());
            assert_eq!(s.push(&frames[2]), Push::Full);
            assert_eq!(full(&s), Some(AutoEnd::OutOfMemory));
            let out = s.finish();
            // Not moved to a smaller block: there may be no memory for that.
            assert_eq!(out.as_raw().capacity(), room);
            assert_eq!(out.dimensions(), size);
            assert!(*out.as_raw() == had);
        }
    }

    #[test]
    fn max_length_caps_the_result() {
        let doc = page(120, 2000, 10);
        let opts = StitchOptions {
            max_length: 500,
            ..Default::default()
        };
        let mut s = Stitcher::new(crop(&doc, 0, 0, 120, 200), opts);
        let mut o = 0;
        let mut last = Push::Duplicate;
        while o < 1800 {
            o += 150;
            last = s.push(&crop(&doc, 0, o, 120, 200));
            if last == Push::Full {
                break;
            }
        }
        assert_eq!(last, Push::Full);
        assert_eq!(s.finish().height(), 500);
    }

    #[test]
    fn whitespace_gaps_do_not_confuse_matching() {
        // Mostly blank page with sparse content blocks.
        let mut doc = RgbaImage::from_pixel(200, 1200, Rgba([255, 255, 255, 255]));
        let text = page(200, 1200, 11);
        for y in 0..1200 {
            if (y / 60) % 3 == 0 {
                for x in 0..200 {
                    doc.put_pixel(x, y, *text.get_pixel(x, y));
                }
            }
        }
        let frames: Vec<_> = [0u32, 170, 333, 500, 690, 900]
            .iter()
            .map(|&o| crop(&doc, 0, o, 200, 300))
            .collect();
        let out = stitch(&frames, StitchOptions::default()).unwrap();
        assert_eq!(out, doc);
    }

    /// A simulated scrollable window over a long page with a sticky header.
    struct Sim {
        doc: RgbaImage,
        vh: u32,
        offset: u32,
        px_per_notch: u32,
        header: u32,
    }

    impl Sim {
        fn grab(&self) -> RgbaImage {
            let mut f = crop(&self.doc, 0, self.offset, self.doc.width(), self.vh);
            for y in 0..self.header {
                for x in 0..f.width() {
                    f.put_pixel(x, y, Rgba([10, 120, 60, 255]));
                }
            }
            f
        }
        fn scroll(&mut self, n: i32) {
            let max = self.doc.height() - self.vh;
            let o = self.offset as i64 + n as i64 * self.px_per_notch as i64;
            self.offset = o.clamp(0, max as i64) as u32;
        }
    }

    #[test]
    fn auto_scroll_reaches_the_end() {
        let doc = page(220, 3000, 12);
        let sim = std::cell::RefCell::new(Sim {
            doc: doc.clone(),
            vh: 400,
            offset: 0,
            px_per_notch: 53,
            header: 0,
        });
        let mut reports = 0;
        let out = auto_scroll::<()>(
            || Ok(sim.borrow().grab()),
            |n| sim.borrow_mut().scroll(n),
            |_| {},
            |_| {
                reports += 1;
                Control::Continue
            },
            AutoScrollOptions::default(),
        )
        .unwrap()
        .unwrap()
        .0;
        assert!(reports > 3);
        assert_eq!(out, doc);
    }

    #[test]
    fn auto_scroll_with_header_and_cancel() {
        let doc = page(220, 2000, 13);
        let sim = std::cell::RefCell::new(Sim {
            doc: doc.clone(),
            vh: 400,
            offset: 0,
            px_per_notch: 120,
            header: 50,
        });
        let out = auto_scroll::<()>(
            || Ok(sim.borrow().grab()),
            |n| sim.borrow_mut().scroll(n),
            |_| {},
            |_| Control::Continue,
            AutoScrollOptions::default(),
        )
        .unwrap()
        .unwrap()
        .0;
        assert_eq!(out.height(), 2000);
        assert_eq!(crop(&out, 0, 50, 220, 1950), crop(&doc, 0, 50, 220, 1950));

        sim.borrow_mut().offset = 0;
        let cancelled = auto_scroll::<()>(
            || Ok(sim.borrow().grab()),
            |n| sim.borrow_mut().scroll(n),
            |_| {},
            |p| {
                if p.frames < 3 {
                    Control::Continue
                } else {
                    Control::Cancel
                }
            },
            AutoScrollOptions::default(),
        )
        .unwrap();
        assert!(cancelled.is_none());

        sim.borrow_mut().offset = 0;
        let stopped = auto_scroll::<()>(
            || Ok(sim.borrow().grab()),
            |n| sim.borrow_mut().scroll(n),
            |_| {},
            |p| {
                if p.frames < 3 {
                    Control::Continue
                } else {
                    Control::Stop
                }
            },
            AutoScrollOptions::default(),
        )
        .unwrap()
        .unwrap()
        .0;
        assert!(stopped.height() > 400 && stopped.height() < 2000);
        assert_eq!(
            crop(&stopped, 0, 50, 220, stopped.height() - 50),
            crop(&doc, 0, 50, 220, stopped.height() - 50)
        );
    }

    #[test]
    fn auto_scroll_recovers_from_overshoot() {
        // Huge notches: the first step overshoots the viewport entirely.
        let doc = page(200, 2500, 14);
        let sim = std::cell::RefCell::new(Sim {
            doc: doc.clone(),
            vh: 300,
            offset: 0,
            px_per_notch: 160,
            header: 0,
        });
        let out = auto_scroll::<()>(
            || Ok(sim.borrow().grab()),
            |n| sim.borrow_mut().scroll(n),
            |_| {},
            |_| Control::Continue,
            AutoScrollOptions::default(),
        )
        .unwrap()
        .unwrap()
        .0;
        assert_eq!(out, doc);
    }

    /// A view onto `doc` that scrolls both ways, by whole notches.
    struct Sim2 {
        doc: RgbaImage,
        view: (u32, u32),
        at: (u32, u32),
        px_per_notch: (i64, i64),
    }

    impl Sim2 {
        fn grab(&self) -> RgbaImage {
            crop(&self.doc, self.at.0, self.at.1, self.view.0, self.view.1)
        }
        fn scroll(&mut self, n: i32, horizontal: bool) {
            let (pos, step, max) = if horizontal {
                (
                    self.at.0,
                    self.px_per_notch.0,
                    self.doc.width() - self.view.0,
                )
            } else {
                (
                    self.at.1,
                    self.px_per_notch.1,
                    self.doc.height() - self.view.1,
                )
            };
            let p = (pos as i64 + n as i64 * step).clamp(0, max as i64) as u32;
            if horizontal {
                self.at.0 = p;
            } else {
                self.at.1 = p;
            }
        }
    }

    fn run_both(sim: &std::cell::RefCell<Sim2>) -> (RgbaImage, AutoEnd) {
        auto_scroll_both::<()>(
            || Ok(sim.borrow().grab()),
            |n, h| sim.borrow_mut().scroll(n, h),
            |_| {},
            |_| Control::Continue,
            BothOptions::default(),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn scrolling_both_ways_captures_the_whole_area() {
        // Starts scrolled down: the capture goes to the top first.
        let doc = page(900, 1400, 21);
        let sim = std::cell::RefCell::new(Sim2 {
            doc: doc.clone(),
            view: (300, 360),
            at: (0, 250),
            px_per_notch: (37, 53),
        });
        let (out, end) = run_both(&sim);
        assert_eq!(end, AutoEnd::Reached);
        assert_eq!(out, doc);

        // A view that cannot scroll at all is reported as such.
        let small = page(300, 360, 22);
        let sim = std::cell::RefCell::new(Sim2 {
            doc: small.clone(),
            view: (300, 360),
            at: (0, 0),
            px_per_notch: (37, 53),
        });
        let (out, end) = run_both(&sim);
        assert_eq!(end, AutoEnd::NoMovement);
        assert_eq!(out, small);
    }

    #[test]
    fn columns_there_is_no_memory_to_join_leave_the_first() {
        let doc = page(300, 200, 5);
        let columns = || {
            vec![
                (0, crop(&doc, 0, 0, 200, 200)),
                (100, crop(&doc, 100, 0, 200, 180)),
            ]
        };
        let (out, end) = join(columns(), AutoEnd::Reached, make_room);
        assert_eq!((out.dimensions(), end), ((300, 200), AutoEnd::Reached));
        assert!(crop(&out, 0, 0, 300, 180) == crop(&doc, 0, 0, 300, 180));
        let (out, end) = join(columns(), AutoEnd::Reached, |_, _| false);
        assert_eq!(end, AutoEnd::OutOfMemory);
        assert!(out == crop(&doc, 0, 0, 200, 200));
    }

    #[test]
    fn auto_scroll_respects_max_length() {
        let doc = page(100, 5000, 15);
        let sim = std::cell::RefCell::new(Sim {
            doc,
            vh: 300,
            offset: 0,
            px_per_notch: 40,
            header: 0,
        });
        let opts = AutoScrollOptions {
            stitch: StitchOptions {
                max_length: 1234,
                ..Default::default()
            },
            ..Default::default()
        };
        let out = auto_scroll::<()>(
            || Ok(sim.borrow().grab()),
            |n| sim.borrow_mut().scroll(n),
            |_| {},
            |_| Control::Continue,
            opts,
        )
        .unwrap()
        .unwrap()
        .0;
        assert_eq!(out.height(), 1234);
    }

    // ---- manual scrolling (Panoramic): the user scrolls however they like.

    /// Push the frames of `doc` at `offsets` (viewport `vh` tall); returns the
    /// stitcher and each push's result.
    fn manual(doc: &RgbaImage, vh: u32, offsets: &[u32]) -> (Stitcher, Vec<Push>) {
        let w = doc.width();
        let mut s = Stitcher::new(crop(doc, 0, offsets[0], w, vh), StitchOptions::default());
        let pushes = offsets[1..]
            .iter()
            .map(|&o| s.push(&crop(doc, 0, o, w, vh)))
            .collect();
        (s, pushes)
    }

    #[test]
    fn page_down_jumps_are_followed() {
        // Browsers page by 87.5 % of the view: 38 rows of overlap here.
        let doc = page(240, 1600, 20);
        let (s, pushes) = manual(&doc, 300, &[0, 262, 524, 786, 1048, 1300]);
        assert!(
            pushes.iter().all(|p| matches!(p, Push::Appended(_))),
            "{pushes:?}"
        );
        assert_eq!(s.finish(), doc);
    }

    #[test]
    fn scrolling_back_and_forth_keeps_tracking() {
        let doc = page(240, 1000, 21);
        let (s, pushes) = manual(&doc, 300, &[0, 150, 300, 100, 40, 250, 400, 550, 700]);
        assert_eq!(pushes[2], Push::Known);
        assert_eq!(pushes[3], Push::Known);
        assert_eq!(pushes[4], Push::Known);
        assert_eq!(pushes[5], Push::Appended(100));
        assert_eq!(s.finish(), doc);
    }

    #[test]
    fn a_fast_flick_loses_tracking_until_the_user_scrolls_back() {
        let doc = page(240, 2200, 22);
        let vh = 400;
        let mut s = Stitcher::new(crop(&doc, 0, 0, 240, vh), StitchOptions::default());
        for o in [120, 240] {
            assert!(matches!(
                s.push(&crop(&doc, 0, o, 240, vh)),
                Push::Appended(_)
            ));
        }
        // Flicked far past the captured part (it ends at row 640).
        for o in [1300, 1420, 1000] {
            assert_eq!(s.push(&crop(&doc, 0, o, 240, vh)), Push::NoMatch);
            assert!(s.is_lost());
        }
        // Back to a view that overlaps the captured part: tracking resumes.
        assert_eq!(s.push(&crop(&doc, 0, 500, 240, vh)), Push::Appended(260));
        assert!(!s.is_lost());
        for o in [800, 1100, 1400, 1700, 1800] {
            assert!(matches!(
                s.push(&crop(&doc, 0, o, 240, vh)),
                Push::Appended(_)
            ));
        }
        assert_eq!(s.finish(), doc);
    }

    #[test]
    fn dragging_the_scrollbar_past_the_view_is_recovered() {
        let doc = page(240, 1500, 23);
        let (s, pushes) = manual(&doc, 300, &[0, 50, 1000, 1100, 200, 450, 700, 950, 1200]);
        assert_eq!(pushes[1..3], [Push::NoMatch, Push::NoMatch]);
        assert_eq!(s.finish(), doc);
    }

    #[test]
    fn small_smooth_scroll_steps_are_exact() {
        let doc = page(200, 700, 24);
        let offsets: Vec<u32> = (0..=400).step_by(3).collect();
        let (s, _) = manual(&doc, 300, &offsets);
        assert_eq!(s.finish(), crop(&doc, 0, 0, 200, 699));
    }

    #[test]
    fn a_torn_grab_is_repaired_by_the_next_frame() {
        let doc = page(240, 900, 25);
        let vh = 300;
        let mut s = Stitcher::new(crop(&doc, 0, 0, 240, vh), StitchOptions::default());
        assert_eq!(s.push(&crop(&doc, 0, 100, 240, vh)), Push::Appended(100));
        // Caught mid-repaint: its bottom 40 rows still show other content.
        let mut torn = crop(&doc, 0, 200, 240, vh);
        let other = crop(&doc, 0, 600, 240, 40);
        imageops::replace(&mut torn, &other, 0, (vh - 40) as i64);
        assert_eq!(s.push(&torn), Push::Appended(100));
        for o in [300, 450, 600] {
            assert!(matches!(
                s.push(&crop(&doc, 0, o, 240, vh)),
                Push::Appended(_)
            ));
        }
        // Blank rows of the torn part differ by a few levels at most; every
        // row with different content was replaced.
        let out = s.finish();
        assert_eq!(out.dimensions(), doc.dimensions());
        let worst = out
            .pixels()
            .zip(doc.pixels())
            .map(|(a, b)| {
                a.0.iter()
                    .zip(b.0)
                    .map(|(x, y)| x.abs_diff(y))
                    .max()
                    .unwrap_or(0)
            })
            .max()
            .unwrap_or(0);
        assert!(worst <= 16, "worst pixel difference {worst}");
    }

    #[test]
    fn a_hover_highlight_under_the_cursor_does_not_break_tracking() {
        let doc = page(240, 1200, 26);
        let vh = 300;
        let hover = |o: u32| {
            let mut f = crop(&doc, 0, o, 240, vh);
            // A row highlight that stays under the (still) mouse pointer.
            for y in 140..162 {
                for x in 0..240 {
                    let p = f.get_pixel_mut(x, y);
                    p.0[0] = p.0[0].saturating_sub(25);
                    p.0[1] = p.0[1].saturating_sub(10);
                }
            }
            f
        };
        let mut s = Stitcher::new(hover(0), StitchOptions::default());
        // The pointer sits in the middle of the highlighted row.
        s.set_pointer(Some((120, 151)));
        for o in [90, 200, 330, 470, 600, 750, 900] {
            assert!(matches!(s.push(&hover(o)), Push::Appended(_)), "at {o}");
        }
        let out = s.finish();
        assert_eq!(out.height(), 1200);
        // The highlight is not copied into the result: every row is taken
        // from a frame where it was away from the pointer, except the rows
        // only the last frame shows (under the pointer).
        let differing = (0..1200)
            .filter(|&y| crop(&out, 0, y, 240, 1) != crop(&doc, 0, y, 240, 1))
            .count();
        assert!(differing <= 22, "{differing} rows differ");
    }

    #[test]
    fn lost_frames_against_a_long_mostly_blank_canvas_stay_fast() {
        let mut doc = RgbaImage::from_pixel(400, 9000, Rgba([255, 255, 255, 255]));
        let text = page(400, 9000, 28);
        for y in 0..9000 {
            if y % 300 < 40 {
                for x in 0..400 {
                    doc.put_pixel(x, y, *text.get_pixel(x, y));
                }
            }
        }
        let offsets: Vec<u32> = (0..8000).step_by(200).collect();
        let (mut s, _) = manual(&doc, 500, &offsets);
        assert_eq!(s.length(), 8300);
        let unrelated = page(400, 500, 99);
        let t = std::time::Instant::now();
        assert_eq!(s.push(&unrelated), Push::NoMatch);
        // Bounded by SEARCH_BUDGET; generous for slow machines.
        assert!(
            t.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            t.elapsed()
        );
    }

    // ---- automatic scrolling against a more realistic window.

    /// A window with input latency and smooth scrolling: a scroll sets a
    /// target that the view reaches over several grabs. Optionally the page
    /// loads more content once its end has been shown for a while, or the
    /// window ignores synthetic input altogether.
    struct AnimSim {
        doc: RgbaImage,
        vh: u32,
        offset: u32,
        target: u32,
        px_per_notch: u32,
        /// Grabs after a scroll before the view starts moving.
        latency: u32,
        pending: u32,
        /// Rows of `doc` that exist so far.
        loaded: u32,
        /// Waiting this long at the end loads the rest of `doc`.
        load_after: Duration,
        waited: Duration,
        ignores_input: bool,
        grabs: u32,
        /// A text cursor that blinks (toggles every grab) in the corner.
        blink: bool,
        /// Time waited while the end of the page was on screen.
        waited_at_end: Duration,
    }

    impl AnimSim {
        fn new(doc: RgbaImage, vh: u32) -> Self {
            let loaded = doc.height();
            Self {
                doc,
                vh,
                offset: 0,
                target: 0,
                px_per_notch: 60,
                latency: 1,
                pending: 0,
                loaded,
                load_after: Duration::ZERO,
                waited: Duration::ZERO,
                ignores_input: false,
                grabs: 0,
                blink: false,
                waited_at_end: Duration::ZERO,
            }
        }
        fn grab(&mut self) -> RgbaImage {
            self.grabs += 1;
            if self.pending > 0 {
                self.pending -= 1;
            } else if self.offset != self.target {
                // Ease towards the target: 40 % of the distance per frame.
                let d = self.target as i64 - self.offset as i64;
                let stepped = (d as f32 * 0.4).round() as i64;
                let step = if stepped == 0 { d.signum() } else { stepped };
                self.offset = (self.offset as i64 + step) as u32;
            }
            let mut f = crop(&self.doc, 0, self.offset, self.doc.width(), self.vh);
            if self.blink && self.grabs.is_multiple_of(2) {
                for y in 10..26 {
                    f.put_pixel(5, y, Rgba([0, 0, 0, 255]));
                    f.put_pixel(6, y, Rgba([0, 0, 0, 255]));
                }
            }
            f
        }
        fn scroll(&mut self, n: i32) {
            if self.ignores_input {
                return;
            }
            let max = (self.loaded - self.vh) as i64;
            let t = self.target as i64 + n as i64 * self.px_per_notch as i64;
            self.target = t.clamp(0, max) as u32;
            self.pending = self.latency;
        }
        fn sleep(&mut self, d: Duration) {
            let at_end = self.offset + self.vh >= self.loaded;
            if self.offset + self.vh >= self.doc.height() {
                self.waited_at_end += d;
            }
            if at_end && self.loaded < self.doc.height() {
                self.waited += d;
                if self.waited >= self.load_after {
                    self.loaded = self.doc.height();
                }
            }
        }
    }

    fn run_auto(sim: &std::cell::RefCell<AnimSim>) -> (RgbaImage, AutoEnd) {
        auto_scroll::<()>(
            || Ok(sim.borrow_mut().grab()),
            |n| sim.borrow_mut().scroll(n),
            |d| sim.borrow_mut().sleep(d),
            |_| Control::Continue,
            AutoScrollOptions::default(),
        )
        .unwrap()
        .unwrap()
    }

    #[test]
    fn auto_scroll_waits_for_smooth_scrolling_to_finish() {
        let doc = page(220, 2600, 40);
        let sim = std::cell::RefCell::new(AnimSim::new(doc.clone(), 400));
        sim.borrow_mut().latency = 2;
        let (out, end) = run_auto(&sim);
        assert_eq!(end, AutoEnd::Reached);
        assert_eq!(out, doc);
    }

    #[test]
    fn auto_scroll_waits_once_for_content_that_loads_at_the_end() {
        let doc = page(220, 3000, 41);
        let sim = std::cell::RefCell::new(AnimSim::new(doc.clone(), 400));
        sim.borrow_mut().loaded = 1800;
        sim.borrow_mut().load_after = Duration::from_millis(700);
        let (out, end) = run_auto(&sim);
        assert_eq!(end, AutoEnd::Reached);
        assert_eq!(out, doc);
    }

    #[test]
    fn auto_scroll_reports_a_window_that_does_not_scroll() {
        let doc = page(220, 1500, 42);
        let sim = std::cell::RefCell::new(AnimSim::new(doc.clone(), 400));
        sim.borrow_mut().ignores_input = true;
        let (out, end) = run_auto(&sim);
        assert_eq!(end, AutoEnd::NoMovement);
        assert_eq!(out, crop(&doc, 0, 0, 220, 400));
        // It gives up after a few attempts instead of polling forever.
        assert!(sim.borrow().grabs < 80, "{} grabs", sim.borrow().grabs);
    }

    #[test]
    fn auto_scroller_steps_can_be_mixed_with_manual_frames() {
        // Auto-scroll a bit, the user takes over (scrolls back up and down
        // again), then auto-scroll resumes on the same stitcher.
        let doc = page(220, 2400, 43);
        let sim = std::cell::RefCell::new(AnimSim::new(doc.clone(), 400));
        let first = sim.borrow_mut().grab();
        let mut st = Stitcher::new(first.clone(), StitchOptions::default());
        let mut auto = AutoScroller::new(&first, AutoScrollOptions::default());
        let mut grab = || Ok::<_, ()>(sim.borrow_mut().grab());
        let mut scroll = |n| sim.borrow_mut().scroll(n);
        let mut sleep = |d| sim.borrow_mut().sleep(d);
        for _ in 0..3 {
            assert_eq!(
                auto.step(&mut st, &mut grab, &mut scroll, &mut sleep),
                Ok(None)
            );
        }
        for o in [300, 150, 500, 700] {
            let f = crop(&doc, 0, o, 220, 400);
            st.push(&f);
            auto.saw(&f);
            let mut s = sim.borrow_mut();
            (s.offset, s.target) = (o, o);
        }
        let end = loop {
            if let Some(end) = auto
                .step(&mut st, &mut grab, &mut scroll, &mut sleep)
                .unwrap()
            {
                break end;
            }
        };
        assert_eq!(end, AutoEnd::Reached);
        assert_eq!(st.finish(), doc);
    }

    // ---- pages with parts that do not scroll with the content.

    #[test]
    fn a_sidebar_that_does_not_scroll_appears_once_instead_of_repeated() {
        // Like a chat app: a fixed list on the left, a fixed panel on the
        // right, and only the conversation in between scrolls.
        let content = page(300, 1500, 50);
        let left = page(80, 400, 51);
        let right = page(40, 400, 52);
        let frame = |o: u32| {
            let mut f = RgbaImage::new(420, 400);
            imageops::replace(&mut f, &left, 0, 0);
            imageops::replace(&mut f, &crop(&content, 0, o, 300, 400), 80, 0);
            imageops::replace(&mut f, &right, 380, 0);
            f
        };
        let mut s = Stitcher::new(frame(0), StitchOptions::default());
        for o in [130, 260, 400, 560, 700, 850, 1000, 1100] {
            assert!(matches!(s.push(&frame(o)), Push::Appended(_)), "at {o}");
        }
        assert_eq!(s.size(), (420, 1500));
        let out = s.finish();
        // The whole window, stretched: the conversation in full, the side
        // parts once at the top and their background below.
        assert_eq!(crop(&out, 80, 0, 300, 1500), content);
        assert_eq!(crop(&out, 0, 0, 80, 400), left);
        assert_eq!(crop(&out, 380, 0, 40, 400), right);
        for (x, w) in [(0, 80), (380, 40)] {
            // Below the strip every column continues in one colour: all
            // rows alike, nothing repeated.
            let row = crop(&out, x, 400, w, 1);
            assert!(
                (400..1500).all(|y| crop(&out, x, y, w, 1) == row),
                "side strip at {x} repeats"
            );
        }
    }

    #[test]
    fn the_bottom_of_a_sidebar_stays_at_the_bottom() {
        // A bar across the whole window bottom (input box next to the
        // sidebar's account button) stays put like the sidebar itself.
        let content = page(300, 1500, 55);
        let left = page(80, 400, 56);
        let bar = page(380, 40, 57);
        let frame = |o: u32| {
            let mut f = RgbaImage::new(380, 400);
            imageops::replace(&mut f, &left, 0, 0);
            imageops::replace(&mut f, &crop(&content, 0, o, 300, 400), 80, 0);
            imageops::replace(&mut f, &bar, 0, 360);
            f
        };
        let offsets = [0, 130, 260, 400, 560, 700, 850, 1000, 1100];
        let frames: Vec<_> = offsets.iter().map(|&o| frame(o)).collect();
        let out = stitch(&frames, StitchOptions::default()).unwrap();
        let h = 1100 + 400;
        assert_eq!(out.dimensions(), (380, h));
        assert_eq!(
            crop(&out, 80, 0, 300, h - 40),
            crop(&content, 0, 0, 300, h - 40)
        );
        assert_eq!(crop(&out, 0, 0, 80, 360), crop(&left, 0, 0, 80, 360));
        assert_eq!(crop(&out, 0, h - 40, 380, 40), bar);
    }

    /// Frames with a sticky footer whose 4-row shadow darkens the content
    /// scrolling behind it.
    fn frames_with_shadowed_footer(doc: &RgbaImage, vh: u32, offsets: &[u32]) -> Vec<RgbaImage> {
        let ftr = 30;
        frames_with_bands(doc, vh, offsets, 0, ftr)
            .into_iter()
            .map(|mut f| {
                for y in vh - ftr - 4..vh - ftr {
                    for x in 0..f.width() {
                        let p = f.get_pixel_mut(x, y);
                        for c in p.0.iter_mut().take(3) {
                            *c = c.saturating_sub(40);
                        }
                    }
                }
                f
            })
            .collect()
    }

    #[test]
    fn a_sticky_footer_shadow_does_not_leave_a_line_at_every_seam() {
        let doc = page(200, 1200, 53);
        for offsets in [
            vec![0, 100, 230, 380, 520, 700, 900],
            (0..=900).step_by(6).collect::<Vec<u32>>(),
        ] {
            let vh = 300;
            let frames = frames_with_shadowed_footer(&doc, vh, &offsets);
            let out = stitch(&frames, StitchOptions::default()).unwrap();
            // Content rows end where the last frame's footer starts; only the
            // last frame's own shadow (4 rows) may remain, right above it.
            let content = 900 + vh - 30;
            assert_eq!(out.height(), content + 30);
            assert_eq!(
                crop(&out, 0, 0, 200, content - 4),
                crop(&doc, 0, 0, 200, content - 4),
                "steps {:?}",
                &offsets[..3]
            );
        }
    }

    #[test]
    fn a_floating_button_near_the_bottom_appears_only_once() {
        // Like the "scroll to bottom" button of a chat app: a small element
        // at a fixed place on screen above the sticky input bar; it covers
        // part of the width only, so it is not a static band.
        let doc = page(240, 1400, 54);
        let (vh, ftr) = (360, 40);
        let frame = |o: u32| {
            let mut f = frames_with_bands(&doc, vh, &[o], 0, ftr).remove(0);
            for y in vh - ftr - 70..vh - ftr - 30 {
                for x in 100..140 {
                    f.put_pixel(x, y, Rgba([250, 250, 250, 255]));
                }
            }
            f
        };
        for offsets in [
            vec![0, 150, 300, 450, 600, 750, 900, 1040],
            (0..=1040).step_by(8).collect::<Vec<u32>>(),
        ] {
            let frames: Vec<_> = offsets.iter().map(|&o| frame(o)).collect();
            let out = stitch(&frames, StitchOptions::default()).unwrap();
            let content = 1040 + vh - ftr;
            assert_eq!(out.height(), content + ftr);
            // Only the last view keeps the button (70 rows above its footer).
            assert_eq!(
                crop(&out, 0, 0, 240, content - 70),
                crop(&doc, 0, 0, 240, content - 70),
                "steps {:?}",
                &offsets[..3]
            );
        }
    }

    #[test]
    fn a_chat_window_keeps_its_sidebar_once_without_input_box_pieces() {
        // Sidebar (x 0..80): chat entries at the top, a divider and an
        // account row at its bottom, a border line at x 79. Conversation
        // text (x 120..340) with blank margins; a floating input box
        // (x 100..360) whose edges stand still while the text scrolls.
        let (w, vh) = (400u32, 400u32);
        let bg = Rgba([250, 249, 245, 255]);
        let text = page(220, 2000, 60);
        let entries = page(70, 220, 61);
        let account = page(60, 24, 62);
        let frame = |o: u32| {
            let mut f = RgbaImage::from_pixel(w, vh, bg);
            imageops::replace(&mut f, &entries, 4, 10);
            for x in 0..79 {
                f.put_pixel(x, 330, Rgba([200, 200, 200, 255]));
            }
            imageops::replace(&mut f, &account, 8, 350);
            for y in 0..vh {
                f.put_pixel(79, y, Rgba([210, 210, 205, 255]));
            }
            // Conversation; the input box covers it at rows 330..390.
            imageops::replace(&mut f, &crop(&text, 0, o, 220, 330), 120, 0);
            for y in 330..390 {
                for x in 100..360 {
                    let edge = x == 100 || x == 359 || y == 330 || y == 389;
                    f.put_pixel(x, y, if edge { Rgba([180, 180, 180, 255]) } else { bg });
                }
            }
            f
        };
        let offsets: Vec<u32> = (0..=1500).step_by(150).collect();
        let frames: Vec<_> = offsets.iter().map(|&o| frame(o)).collect();
        let out = stitch(&frames, StitchOptions::default()).unwrap();
        let h = out.height();
        let last = frames.last().unwrap();
        // The whole conversation.
        assert_eq!(
            crop(&out, 120, 0, 220, 1500 + 300),
            crop(&text, 0, 0, 220, 1800)
        );
        // Rows 330..400 do not move at all (divider, account row, input
        // box): a bar across the window bottom, kept once at the bottom.
        assert_eq!(crop(&out, 0, h - 70, w, 70), crop(last, 0, vh - 70, w, 70));
        // The sidebar above it once at the top, as first seen, then its
        // background: nothing repeated. (Columns 0..72: the entries span
        // 4..74; blank columns next to them are not known to be sidebar.)
        assert_eq!(crop(&out, 0, 0, 72, 330), crop(&frames[0], 0, 0, 72, 330));
        let below = *out.get_pixel(0, 400);
        assert!((400..h - 70).all(|y| (0..72).all(|x| *out.get_pixel(x, y) == below)));
        // No piece of the input box in the middle.
        for x in [100, 359] {
            assert!(
                (330..h - 75).all(|y| *out.get_pixel(x, y) == bg),
                "input box edge at {x}"
            );
        }
    }

    #[test]
    fn auto_scroll_stops_soon_after_the_end_even_with_a_blinking_cursor() {
        let doc = page(220, 2000, 63);
        let sim = std::cell::RefCell::new(AnimSim::new(doc.clone(), 400));
        sim.borrow_mut().blink = true;
        let (out, end) = run_auto(&sim);
        assert_eq!(end, AutoEnd::Reached);
        assert_eq!(out.height(), 2000);
        // Grabbing takes time too (~30 ms each); the waiting itself stays short.
        let waited = sim.borrow().waited_at_end;
        assert!(
            waited < Duration::from_millis(1200),
            "waited {waited:?} at the end"
        );
    }
}
