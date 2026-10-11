//! Stitching for Scrolling and Panoramic capture.
//!
//! Frames of the same size are captured while content scrolls. Each new frame
//! is matched against the last accepted one to find how far the content moved
//! (`dy`), and only the newly revealed rows are appended to the canvas.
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
    /// Nothing moved; the frame was ignored.
    Duplicate,
    /// No acceptable overlap with the previous frame (moved too far, moved
    /// backwards, or content changed); the frame was ignored.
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
        let (w, h) = img.dimensions();
        let usable = if w > ignore_trailing * 4 {
            w - ignore_trailing
        } else {
            w
        };
        let buckets = (usable as usize).clamp(1, BUCKETS);
        let mut data = vec![0u8; h as usize * buckets];
        let raw = img.as_raw();
        for y in 0..h as usize {
            let row = &raw[y * w as usize * 4..(y + 1) * w as usize * 4];
            for b in 0..buckets {
                let x0 = b * usable as usize / buckets;
                let x1 = ((b + 1) * usable as usize / buckets).max(x0 + 1);
                let mut sum = 0u32;
                for x in x0..x1 {
                    let p = &row[x * 4..x * 4 + 3];
                    sum += (p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) >> 8;
                }
                data[y * buckets + b] = (sum / (x1 - x0) as u32) as u8;
            }
        }
        Self { buckets, data }
    }

    fn row(&self, y: u32) -> &[u8] {
        let b = self.buckets;
        &self.data[y as usize * b..(y as usize + 1) * b]
    }

    fn height(&self) -> u32 {
        (self.data.len() / self.buckets) as u32
    }
}

fn row_diff(a: &[u8], b: &[u8]) -> u32 {
    a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u32).sum()
}

/// Two rows count as "the same" for static-band detection.
fn rows_equal(a: &[u8], b: &[u8]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 2)
}

/// Result of matching two equally sized frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    /// The frames show the same content.
    Same,
    /// The content moved up by `dy` rows; `footer` rows at the bottom are
    /// static (and `header` rows at the top).
    Moved {
        dy: u32,
        header: u32,
        footer: u32,
    },
    None,
}

/// Find how far the content moved up from `a` to `b` (vertical orientation).
fn match_profiles(a: &Profiles, b: &Profiles, opts: &StitchOptions) -> Match {
    let h = a.height().min(b.height());
    if h == 0 {
        return Match::None;
    }
    let cap = ((h as f32 * opts.max_static_fraction) as u32).min(h);
    let header = (0..h)
        .take_while(|&y| rows_equal(a.row(y), b.row(y)))
        .count() as u32;
    if header == h {
        return Match::Same;
    }
    let footer = (0..h)
        .rev()
        .take_while(|&y| rows_equal(a.row(y), b.row(y)))
        .count() as u32;
    let header = header.min(cap);
    let footer = footer.min(cap);
    let top = header;
    let bottom = h - footer;
    let mid = bottom.saturating_sub(top);
    let min_overlap = (mid / 10).max(8);
    if mid <= min_overlap {
        return Match::None;
    }
    let buckets = a.buckets as f32;
    // Score dy = 0 as well: if nothing moved the frames are the "same" even
    // if a small animated element differs.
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

    let mut best: Option<(u32, f32)> = None;
    for dy in 1..=mid - min_overlap {
        let overlap = (mid - dy) as f32;
        let bound = best.map_or(opts.max_cost, |(_, c)| c.min(opts.max_cost));
        let limit = (bound * overlap * buckets) as u64;
        if let Some(sum) = cost_of(dy, limit) {
            let c = norm(sum, dy);
            // Strictly better only: ties keep the smaller offset (larger overlap).
            if best.is_none_or(|(_, bc)| c + 1e-4 < bc) {
                best = Some((dy, c));
            }
        }
    }
    match best {
        Some((_, c)) if still <= c + 0.05 && still <= opts.max_cost => Match::Same,
        Some((dy, c)) if c <= opts.max_cost => Match::Moved { dy, header, footer },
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
pub struct Stitcher {
    opts: StitchOptions,
    /// Resolved direction (`Auto` until the first movement).
    direction: Direction,
    /// First frame in its original orientation (needed while `Auto`).
    first: RgbaImage,
    /// Canvas in vertical orientation; its last rows equal `prev`'s last rows.
    canvas: Vec<u8>,
    width: u32,
    prev: RgbaImage,
    prev_profiles: Profiles,
    frames: u32,
    full: bool,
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
        Self {
            opts,
            direction,
            canvas: oriented.as_raw().clone(),
            width: oriented.width(),
            prev: oriented,
            prev_profiles,
            first,
            frames: 1,
            full: false,
        }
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

    pub fn push(&mut self, frame: &RgbaImage) -> Push {
        if self.full {
            return Push::Full;
        }
        if self.direction == Direction::Auto {
            if frame.dimensions() != self.first.dimensions() {
                return Push::NoMatch;
            }
            // Try both axes; commit to the one that matches with movement.
            let v = match_profiles(
                &self.prev_profiles,
                &Profiles::new(frame, self.opts.ignore_trailing),
                &self.opts,
            );
            if v == Match::Same {
                return Push::Duplicate;
            }
            let (tf, tn) = (transpose(&self.first), transpose(frame));
            let pf = Profiles::new(&tf, self.opts.ignore_trailing);
            let hm = match_profiles(
                &pf,
                &Profiles::new(&tn, self.opts.ignore_trailing),
                &self.opts,
            );
            let pick_h = match (v, hm) {
                (Match::Moved { .. }, Match::Moved { .. }) | (Match::Moved { .. }, _) => false,
                (_, Match::Moved { .. }) => true,
                _ => return Push::NoMatch,
            };
            if pick_h {
                self.direction = Direction::Horizontal;
                self.canvas = tf.as_raw().clone();
                self.width = tf.width();
                self.prev = tf;
                self.prev_profiles = pf;
                return self.push_oriented(tn, Some(hm));
            }
            self.direction = Direction::Vertical;
            return self.push_oriented(frame.clone(), Some(v));
        }
        let oriented = if self.direction == Direction::Horizontal {
            transpose(frame)
        } else {
            frame.clone()
        };
        self.push_oriented(oriented, None)
    }

    fn push_oriented(&mut self, frame: RgbaImage, known: Option<Match>) -> Push {
        if frame.dimensions() != self.prev.dimensions() {
            return Push::NoMatch;
        }
        let profiles = Profiles::new(&frame, self.opts.ignore_trailing);
        let m = known.unwrap_or_else(|| match_profiles(&self.prev_profiles, &profiles, &self.opts));
        let (dy, footer) = match m {
            Match::Same => return Push::Duplicate,
            Match::None => return Push::NoMatch,
            Match::Moved { dy, footer, .. } => (dy, footer),
        };
        let (w, h) = frame.dimensions();
        let stride = w as usize * 4;
        // Drop the previous frame's footer, append the new rows plus the new footer.
        let mut add = dy;
        let room = self.opts.max_length.saturating_sub(self.length());
        if add > room {
            add = room;
            self.full = true;
        }
        self.canvas
            .truncate(self.canvas.len() - footer as usize * stride);
        let from = (h - footer - dy) as usize;
        let to = (h - footer - dy + add) as usize;
        self.canvas
            .extend_from_slice(&frame.as_raw()[from * stride..to * stride]);
        // When the length cap cut the new rows short, the canvas no longer
        // ends with this frame; keep the footer anyway so the result looks
        // complete.
        self.canvas
            .extend_from_slice(&frame.as_raw()[(h - footer) as usize * stride..]);
        self.prev = frame;
        self.prev_profiles = profiles;
        self.frames += 1;
        if self.length() >= self.opts.max_length {
            self.full = true;
        }
        Push::Appended(add)
    }

    /// The stitched image in its final orientation.
    pub fn finish(self) -> RgbaImage {
        let len = self.length();
        let img = RgbaImage::from_raw(self.width, len, self.canvas).expect("canvas size");
        if self.direction == Direction::Horizontal {
            untranspose(&img)
        } else {
            img
        }
    }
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
}

impl Default for AutoScrollOptions {
    fn default() -> Self {
        Self {
            stitch: StitchOptions::default(),
            initial_notches: 3,
            max_notches: 15,
            target_fraction: 0.6,
            max_steps: 400,
        }
    }
}

/// Drive an automatic scrolling capture.
///
/// * `grab` captures the region (same size every time).
/// * `scroll(n)` scrolls the content by `n` wheel notches (positive = down /
///   right, negative = back) and waits for it to settle.
/// * `progress` is told about every step and decides whether to go on:
///   [`Control::Stop`] ends early with what was stitched so far,
///   [`Control::Cancel`] discards it (the function then returns `Ok(None)`).
///
/// Stops when two scroll attempts in a row change nothing (end reached), when
/// the maximum length is hit, or after repeated match failures.
pub fn auto_scroll<E>(
    mut grab: impl FnMut() -> Result<RgbaImage, E>,
    mut scroll: impl FnMut(i32),
    mut progress: impl FnMut(AutoProgress) -> Control,
    opts: AutoScrollOptions,
) -> Result<Option<RgbaImage>, E> {
    let first = grab()?;
    let frame_len = match opts.stitch.direction {
        Direction::Horizontal => first.width(),
        _ => first.height(),
    };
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
    match progress(report(&st)) {
        Control::Continue => {}
        Control::Stop => return Ok(Some(st.finish())),
        Control::Cancel => return Ok(None),
    }
    let mut notches = opts.initial_notches.clamp(1, opts.max_notches.max(1));
    let (mut dupes, mut fails) = (0, 0);
    for _ in 0..opts.max_steps {
        scroll(notches);
        let f = grab()?;
        match st.push(&f) {
            Push::Appended(n) => {
                dupes = 0;
                fails = 0;
                // Adapt step size: pixels per notch from this step.
                let per_notch = n as f32 / notches as f32;
                if per_notch >= 1.0 {
                    let want = (frame_len as f32 * opts.target_fraction / per_notch).floor() as i32;
                    notches = want.clamp(1, opts.max_notches.max(1));
                }
            }
            Push::Duplicate => {
                dupes += 1;
                if dupes >= 2 {
                    break;
                }
            }
            Push::NoMatch => {
                fails += 1;
                if fails >= 3 {
                    break;
                }
                // Scrolled too far (or content changed): go back, take smaller steps.
                scroll(-notches);
                notches = (notches / 2).max(1);
            }
            Push::Full => break,
        }
        match progress(report(&st)) {
            Control::Continue => {}
            Control::Stop => break,
            Control::Cancel => return Ok(None),
        }
        if st.full {
            break;
        }
    }
    Ok(Some(st.finish()))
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
            let ink = if y % 7 < 5 && v % 3 == 0 { 30 } else { 240 };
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
    fn scrolling_back_is_not_appended() {
        let doc = page(150, 600, 6);
        let mut s = Stitcher::new(crop(&doc, 0, 200, 150, 200), StitchOptions::default());
        assert_eq!(s.push(&crop(&doc, 0, 100, 150, 200)), Push::NoMatch);
        assert_eq!(s.push(&crop(&doc, 0, 300, 150, 200)), Push::Appended(100));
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
            |_| {
                reports += 1;
                Control::Continue
            },
            AutoScrollOptions::default(),
        )
        .unwrap()
        .unwrap();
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
            |_| Control::Continue,
            AutoScrollOptions::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(out.height(), 2000);
        assert_eq!(crop(&out, 0, 50, 220, 1950), crop(&doc, 0, 50, 220, 1950));

        sim.borrow_mut().offset = 0;
        let cancelled = auto_scroll::<()>(
            || Ok(sim.borrow().grab()),
            |n| sim.borrow_mut().scroll(n),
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
        .unwrap();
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
            |_| Control::Continue,
            AutoScrollOptions::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(out, doc);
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
            |_| Control::Continue,
            opts,
        )
        .unwrap()
        .unwrap();
        assert_eq!(out.height(), 1234);
    }
}
