//! Filling a hole in the image from what is around it, made for screenshots:
//! flat areas and gradients continue exactly, a line or the edge of a panel
//! that runs through the hole is drawn on, and letters that touch its edge
//! do not smear into it.
//!
//! 1. The pixels round the hole are read: past a soft edge (the rim of a
//!    button that was not selected with it), and without letters, which stand
//!    out from most of the pixels near them.
//! 2. A plane (a colour with an even change across and down) is fitted to
//!    them, those that do not belong to it left out.
//! 3. When most rows (or columns) have the same colour at both ends, each is
//!    drawn across from end to end.
//! 4. What is left is the plane plus the differences to it round the hole,
//!    spread evenly inwards (Laplace's equation, solved from coarse to fine).

#![allow(
    clippy::indexing_slicing,
    reason = "pixel loops over grids whose size the indices are bounded by; \
              `hostile_holes_do_not_panic` runs every shape at every edge"
)]

use image::{Rgba, RgbaImage};
use rayon::prelude::*;

/// Cells of the grid the differences are worked out on: up to about 700 × 700
/// one cell a pixel, a larger hole shares cells (the differences are smooth).
const MAX_CELLS: usize = 1 << 19;
/// Memory for that grid, the coarser ones, the runs and the pixels round the
/// hole.
pub const GRID_BYTES: u64 = 320 << 20;

/// Channels that differ by no more than this are the same colour.
const SAME: f32 = 8.0;
/// Within this of the plane a pixel belongs to it, but for noise.
const ON_PLANE: f32 = 2.5;
/// A soft edge is at most this wide, each pixel this far from the next.
const RIM: usize = 3;
const RIM_STEP: f32 = 3.0;
/// A line runs on for this many pixels; a letter does not.
const RUN: usize = 8;
/// Pixels around the hole that are looked at.
pub const REACH: u32 = (RIM + RUN + 1) as u32;
/// Runs and samples kept at most: a shape like a comb has one a pixel
/// (`a_comb_takes_bounded_memory`).
const MAX_KEPT: usize = 1 << 20;

/// A pixel, premultiplied: transparent ones have no colour to mix in.
type Px = [f32; 4];

fn premultiplied(p: Rgba<u8>) -> Px {
    let [r, g, b, a] = p.0.map(f32::from);
    [r * a / 255.0, g * a / 255.0, b * a / 255.0, a]
}

fn straight(p: Px) -> Rgba<u8> {
    let a = p[3].clamp(0.0, 255.0);
    if a < 0.5 {
        return Rgba([0; 4]);
    }
    // The cast holds it within 0 and 255; `round` is slow for every pixel.
    let more = 255.0 / a;
    let c = |v: f32| (v * more + 0.5) as u8;
    Rgba([c(p[0]), c(p[1]), c(p[2]), (a + 0.5) as u8])
}

fn mix(a: Px, b: Px, t: f32) -> Px {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// `a` with `t` of it gone to `b`.
pub fn mixed(a: Rgba<u8>, b: Rgba<u8>, t: f32) -> Rgba<u8> {
    straight(mix(premultiplied(a), premultiplied(b), t))
}

/// The largest difference of a channel.
fn apart(a: Px, b: Px) -> f32 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Of the image.
    Other,
    /// To be filled.
    Hole,
    /// Filled.
    Done,
    /// Beside the hole, of the colour most pixels there have: not a soft edge,
    /// also where a letter begins right behind it.
    Plain,
    /// Beside the hole, with that colour behind a soft edge.
    Rim,
    /// Beside the hole, but of something that ends at it: a letter, say.
    Stray,
}

/// What shows in a part of the image, from `(x, y)` on.
pub struct Shown {
    pub x: u32,
    pub y: u32,
    pub pixels: RgbaImage,
}

/// The hole and a pixel around it, where the image has one.
struct Area<'a> {
    img: &'a mut RgbaImage,
    /// Read instead of the image, where it reaches.
    shown: Option<&'a Shown>,
    x0: u32,
    y0: u32,
    w: usize,
    h: usize,
    state: Vec<State>,
}

type Step = (i64, i64);

impl Area<'_> {
    /// None in the hole and off the image.
    fn read(&self, x: i64, y: i64) -> Option<Px> {
        let state = match (usize::try_from(x), usize::try_from(y)) {
            (Ok(x), Ok(y)) if x < self.w && y < self.h => self.state[y * self.w + x],
            _ => State::Other,
        };
        let x = u32::try_from(x + i64::from(self.x0)).ok()?;
        let y = u32::try_from(y + i64::from(self.y0)).ok()?;
        let own = || self.img.get_pixel_checked(x, y);
        let p = match (state, self.shown) {
            (State::Hole, _) => None,
            (State::Done, _) | (_, None) => own(),
            (_, Some(s)) => {
                let at = x.checked_sub(s.x).zip(y.checked_sub(s.y));
                at.and_then(|(x, y)| s.pixels.get_pixel_checked(x, y))
                    .or_else(own)
            }
        };
        p.map(|p| premultiplied(*p))
    }

    fn is_hole(&self, x: usize, y: usize) -> bool {
        self.state[y * self.w + x] == State::Hole
    }

    /// The colour at `(x, y)` beside the hole, looking away from it: past a
    /// soft edge, the colour behind. And whether it runs on, as a line or a
    /// panel through the hole does and a letter does not.
    fn outward(&self, x: usize, y: usize, (dx, dy): Step) -> (Px, bool) {
        let at = |k: usize| {
            let k = k as i64;
            self.read(x as i64 + dx * k, y as i64 + dy * k)
        };
        let first = at(0).unwrap_or_default();
        let state = self.state[y * self.w + x];
        if matches!(state, State::Done | State::Plain) {
            return (first, true);
        }
        let (mut color, mut from) = (first, 0);
        for k in 1..=RIM {
            let (Some(c), Some(next)) = (at(k), at(k + 1)) else {
                break;
            };
            if apart(color, c) <= RIM_STEP {
                break;
            }
            color = c;
            if apart(c, next) <= RIM_STEP {
                from = k;
                break;
            }
        }
        if from == 0 {
            color = first;
        }
        let same = |k: usize| at(from + k).is_none_or(|p| apart(p, color) <= SAME);
        let behind = state == State::Rim && from > 0;
        (color, behind || (1..=RUN).all(same))
    }

    /// The directions away from the hole at `(x, y)`, a pixel next to it.
    fn away(&self, x: usize, y: usize) -> impl Iterator<Item = Step> {
        let next = [
            (x > 0 && self.is_hole(x - 1, y), (1, 0)),
            (x + 1 < self.w && self.is_hole(x + 1, y), (-1, 0)),
            (y > 0 && self.is_hole(x, y - 1), (0, 1)),
            (y + 1 < self.h && self.is_hole(x, y + 1), (0, -1)),
        ];
        next.into_iter().filter(|n| n.0).map(|n| n.1)
    }

    /// The pixels next to the hole, without the stray ones; of very many,
    /// some.
    fn around(&self) -> Vec<Sample> {
        let w = self.w;
        let row = |y: usize| self.state.chunks_exact(w).nth(y).unwrap_or(&[]);
        let hole = |row: &[State], x: usize| row.get(x) == Some(&State::Hole);
        let beside = |y: usize| {
            let (above, own, below) = (row(y.wrapping_sub(1)), row(y), row(y + 1));
            own.iter().enumerate().filter_map(move |(x, s)| {
                let open = !matches!(s, State::Hole | State::Stray);
                let next = open
                    && (hole(own, x.wrapping_sub(1))
                        || hole(own, x + 1)
                        || hole(above, x)
                        || hole(below, x));
                next.then_some(x)
            })
        };
        let rows = (0..self.h).into_par_iter();
        let count: usize = rows.clone().map(|y| beside(y).count()).sum();
        let every = count.div_ceil(MAX_KEPT).max(1);
        let sample = |x: usize, y: usize| {
            let first = self.read(x as i64, y as i64).unwrap_or_default();
            let mut out = Sample {
                x,
                y,
                first,
                color: first,
                runs_on: false,
            };
            for step in self.away(x, y) {
                let (color, runs_on) = self.outward(x, y, step);
                out.runs_on |= runs_on;
                if color != first {
                    out.color = color;
                }
            }
            out
        };
        rows.flat_map_iter(|y| {
            let kept = beside(y).filter(move |x| (x + y * 7) % every == 0);
            kept.map(move |x| sample(x, y))
        })
        .collect()
    }

    /// Mark the pixels of `around` that have the colour of most of those near
    /// them, and those that stand out and do not run on: letters. Near, as
    /// the hole may lie across several areas.
    fn sort_out(&mut self, around: &[Sample]) {
        const CELL: usize = 16;
        let (cw, ch) = (self.w.div_ceil(CELL), self.h.div_ceil(CELL));
        let mut cells = vec![Vec::new(); cw * ch];
        for (i, s) in around.iter().enumerate() {
            cells[s.y / CELL * cw + s.x / CELL].push(i);
        }
        let median = |mut v: Vec<f32>| {
            let middle = v.len() / 2;
            if v.is_empty() {
                return 0.0;
            }
            *v.select_nth_unstable_by(middle, f32::total_cmp).1
        };
        let usual = |colors: &[Px]| -> Px {
            std::array::from_fn(|k| median(colors.iter().map(|p| p[k]).collect()))
        };
        let of_cell = |c: usize| {
            let (cx, cy) = (c % cw, c / cw);
            let mut near = Vec::new();
            if !cells[c].is_empty() {
                for y in cy.saturating_sub(1)..(cy + 2).min(ch) {
                    for x in cx.saturating_sub(1)..(cx + 2).min(cw) {
                        near.extend(cells[y * cw + x].iter().map(|i| around[*i].color));
                    }
                }
            }
            let most = usual(&near);
            // In a photo or a steep gradient nothing is out of place.
            let spread = median(near.iter().map(|p| apart(*p, most)).collect());
            let most_off = SAME.max(spread * 3.0);
            let state = move |i: &usize| {
                let s: &Sample = &around[*i];
                let off = apart(s.color, most);
                if apart(s.first, most) <= RIM_STEP {
                    Some((*i, State::Plain))
                } else if off <= RIM_STEP {
                    Some((*i, State::Rim))
                } else {
                    (!s.runs_on && off > most_off).then_some((*i, State::Stray))
                }
            };
            cells[c].iter().filter_map(state)
        };
        let states: Vec<_> = (0..cells.len())
            .into_par_iter()
            .flat_map_iter(of_cell)
            .collect();
        for (i, state) in states {
            let s = &around[i];
            self.state[s.y * self.w + s.x] = state;
        }
    }
}

struct Sample {
    x: usize,
    y: usize,
    /// What is there, and what counts: past a soft edge.
    first: Px,
    color: Px,
    runs_on: bool,
}

/// A colour that changes evenly across and down.
#[derive(Clone, Copy)]
struct Plane {
    /// The middle and the half size of the area it was fitted on.
    mid: [f32; 2],
    half: [f32; 2],
    base: Px,
    across: Px,
    down: Px,
}

impl Plane {
    fn at(&self, x: f32, y: f32) -> Px {
        let u = (x - self.mid[0]) / self.half[0];
        let v = (y - self.mid[1]) / self.half[1];
        std::array::from_fn(|i| self.base[i] + self.across[i] * u + self.down[i] * v)
    }

    fn off(&self, s: &Sample) -> f32 {
        apart(self.at(s.x as f32, s.y as f32), s.color)
    }

    /// The least-squares plane through `samples`, level in a direction they
    /// tell nothing about.
    fn through<'s>(
        samples: impl Iterator<Item = &'s Sample>,
        (w, h): (usize, usize),
    ) -> Option<Self> {
        let mid = [w as f32 / 2.0, h as f32 / 2.0];
        let half = [mid[0].max(1.0), mid[1].max(1.0)];
        // Sums of 1, u, v, uu, uv, vv and, per channel, c, cu, cv.
        let mut m = [0f64; 6];
        let mut c = [[0f64; 3]; 4];
        for s in samples {
            let u = f64::from((s.x as f32 - mid[0]) / half[0]);
            let v = f64::from((s.y as f32 - mid[1]) / half[1]);
            for (m, add) in m.iter_mut().zip([1.0, u, v, u * u, u * v, v * v]) {
                *m += add;
            }
            for (c, color) in c.iter_mut().zip(s.color) {
                let color = f64::from(color);
                c[0] += color;
                c[1] += color * u;
                c[2] += color * v;
            }
        }
        let n = m[0];
        if n < 1.0 {
            return None;
        }
        let (mu, mv) = (m[1] / n, m[2] / n);
        // About the mean; the last term keeps a direction with no spread level.
        let level = 1e-6 * n;
        let uu = m[3] - n * mu * mu + level;
        let uv = m[4] - n * mu * mv;
        let vv = m[5] - n * mv * mv + level;
        let det = uu * vv - uv * uv;
        let mut p = Self {
            mid,
            half,
            base: [0.0; 4],
            across: [0.0; 4],
            down: [0.0; 4],
        };
        for (i, c) in c.iter().enumerate() {
            let mean = c[0] / n;
            let (cu, cv) = (c[1] - mean * n * mu, c[2] - mean * n * mv);
            let (a, d) = ((cu * vv - cv * uv) / det, (cv * uu - cu * uv) / det);
            p.across[i] = a as f32;
            p.down[i] = d as f32;
            p.base[i] = (mean - a * mu - d * mv) as f32;
        }
        Some(p)
    }

    /// The plane most of `samples` are on; none when they are on no plane.
    /// Each round leaves out those farther off than most.
    fn of_most(samples: &[Sample], size: (usize, usize)) -> Option<Self> {
        let mut plane = Self::through(samples.iter(), size)?;
        for _ in 0..12 {
            let mut off: Vec<f32> = samples.iter().map(|s| plane.off(s)).collect();
            let (_, median, _) = off.select_nth_unstable_by(samples.len() / 2, f32::total_cmp);
            let keep = (*median * 2.0).max(ON_PLANE);
            plane = Self::through(samples.iter().filter(|s| plane.off(s) <= keep), size)?;
        }
        let on = samples.iter().filter(|s| plane.off(s) <= ON_PLANE).count();
        (on * 10 >= samples.len() * 7).then_some(plane)
    }
}

/// Fill the pixels of `img` in the box `(x, y, w, h)` that `cover` covers,
/// also in part (all, without it), from those around them. Where something
/// lies over the image near the hole, `shown` is what is to be seen there:
/// the pixels beneath a redaction must not come out in the fill
/// (`what_a_redaction_hides_does_not_show_in_the_fill`). False, with nothing
/// changed, when the image has none around them.
pub fn fill(
    img: &mut RgbaImage,
    shown: Option<&Shown>,
    (x, y, w, h): (u32, u32, u32, u32),
    cover: Option<&[u8]>,
) -> bool {
    let (iw, ih) = img.dimensions();
    if w == 0 || h == 0 || x.saturating_add(w) > iw || y.saturating_add(h) > ih {
        return false;
    }
    let (x0, y0) = (x.saturating_sub(1), y.saturating_sub(1));
    let (aw, ah) = (
        ((x + w + 1).min(iw) - x0) as usize,
        ((y + h + 1).min(ih) - y0) as usize,
    );
    let mut state = vec![State::Other; aw * ah];
    let (left, top) = ((x - x0) as usize, (y - y0) as usize);
    let lines = state.par_chunks_exact_mut(aw).skip(top).take(h as usize);
    lines.enumerate().for_each(|(row, line)| {
        for (i, s) in line.iter_mut().skip(left).take(w as usize).enumerate() {
            if cover.is_none_or(|c| c.get(row * w as usize + i).is_some_and(|c| *c > 0)) {
                *s = State::Hole;
            }
        }
    });
    let mut a = Area {
        img,
        shown,
        x0,
        y0,
        w: aw,
        h: ah,
        state,
    };
    let around = a.around();
    if around.is_empty() {
        return false;
    }
    let plane = Plane::of_most(&around, (aw, ah));
    a.sort_out(&around);
    drop(around);
    draw_across(&mut a, plane);
    spread(&mut a);
    true
}

/// A stretch of hole along a row or a column.
struct Run {
    line: usize,
    from: usize,
    to: usize,
    /// The colours at its ends, when it has two.
    ends: Option<(Px, Px)>,
    /// Both ends are of the same thing.
    same: bool,
}

/// `(x, y)` of the `i`th pixel of a line.
fn along(rows: bool, line: usize, i: usize) -> (usize, usize) {
    if rows { (i, line) } else { (line, i) }
}

fn on_plane(plane: Option<Plane>, (x, y): (usize, usize), color: Px) -> Option<Plane> {
    plane.filter(|p| apart(p.at(x as f32, y as f32), color) <= ON_PLANE)
}

/// The stretches of hole along the rows or the columns; none when there are
/// too many to keep.
fn runs(a: &Area, plane: Option<Plane>, rows: bool) -> Vec<Run> {
    let (lines, len) = if rows { (a.h, a.w) } else { (a.w, a.h) };
    // Columns are walked side by side: down each on its own, every pixel
    // would be fetched anew.
    const BLOCK: usize = 64;
    let block = if rows { 1 } else { BLOCK };
    let stretches = |b: usize| {
        let first = b * block;
        let mut open = vec![None; block.min(lines - first)];
        let mut out = Vec::new();
        let mut see = |k: usize, i: usize, hole: bool| match (open[k], hole) {
            (None, true) => open[k] = Some(i),
            (Some(from), false) => {
                out.push((first + k, from, i));
                open[k] = None;
            }
            _ => {}
        };
        if rows {
            for i in 0..len {
                see(0, i, a.is_hole(i, first));
            }
            see(0, len, false);
        } else {
            for i in 0..=len {
                for k in 0..block.min(lines - first) {
                    see(k, i, i < len && a.is_hole(first + k, i));
                }
            }
        }
        out.sort_unstable();
        out
    };
    let blocks = (0..lines.div_ceil(block)).into_par_iter();
    let found = std::sync::atomic::AtomicUsize::new(0);
    let all: Vec<_> = blocks
        .flat_map_iter(|b| {
            use std::sync::atomic::Ordering::Relaxed;
            if found.load(Relaxed) > MAX_KEPT {
                return Vec::new();
            }
            let out = stretches(b);
            found.fetch_add(out.len(), Relaxed);
            out
        })
        .collect();
    if found.into_inner() > MAX_KEPT {
        return Vec::new();
    }
    let step: Step = if rows { (1, 0) } else { (0, 1) };
    let with_ends = |(line, from, to): (usize, usize, usize)| {
        let mut run = Run {
            line,
            from,
            to,
            ends: None,
            same: false,
        };
        if from > 0 && to < len {
            let (p, q) = (along(rows, line, from - 1), along(rows, line, to));
            // A letter tells nothing about the row it ends.
            let state = |(x, y): (usize, usize)| a.state[y * a.w + x];
            if state(p) == State::Stray || state(q) == State::Stray {
                return run;
            }
            let (first, first_on) = a.outward(p.0, p.1, (-step.0, -step.1));
            let (last, last_on) = a.outward(q.0, q.1, step);
            run.ends = Some((first, last));
            let level = on_plane(plane, p, first).is_some() && on_plane(plane, q, last).is_some();
            run.same = level || (apart(first, last) <= SAME && first_on && last_on);
        }
        run
    };
    all.into_par_iter().map(with_ends).collect()
}

/// How much of `runs` joins two ends of the same colour, 0 to 1; none when
/// that is too little to go by.
fn agreement(runs: &[Run]) -> Option<f64> {
    let sum = |keep: fn(&&Run) -> bool| {
        let lengths = runs.iter().filter(keep).map(|r| (r.to - r.from) as f64);
        lengths.sum::<f64>()
    };
    let all = sum(|_| true);
    let (two, same) = (sum(|r| r.ends.is_some()), sum(|r| r.same));
    (two > 0.0 && two * 2.0 >= all && same >= two * 0.85).then(|| same / two)
}

/// Draw rows or columns from end to end, whichever agree better. Where the
/// ends differ they are left out, and the hole there is filled from the lines
/// beside it.
fn draw_across(a: &mut Area, plane: Option<Plane>) {
    let (rows, columns) = (runs(a, plane, true), runs(a, plane, false));
    let (runs, rows) = match (agreement(&rows), agreement(&columns)) {
        (Some(r), Some(c)) if c > r => (columns, false),
        (Some(_), _) => (rows, true),
        (None, Some(_)) => (columns, false),
        (None, None) => return,
    };
    for r in runs.iter().filter(|r| r.ends.is_some() && !r.same) {
        for i in [r.from - 1, r.to] {
            let (x, y) = along(rows, r.line, i);
            a.state[y * a.w + x] = State::Stray;
        }
    }
    // Each line's own runs.
    let lines = if rows { a.h } else { a.w };
    let mut of_line = vec![0..0; lines];
    for (i, r) in runs.iter().enumerate() {
        let own = &mut of_line[r.line];
        *own = if own.end == 0 { i } else { own.start }..i + 1;
    }
    let color = |x: usize, y: usize| {
        let (line, i) = if rows { (y, x) } else { (x, y) };
        let own = &runs[of_line[line].clone()];
        let r = own.get(own.partition_point(|r| r.to <= i))?;
        let (first, last) = r.ends.filter(|_| r.same)?;
        // On the plane, the plane itself: noise at the ends would be a streak.
        let level = on_plane(plane, along(rows, line, r.from - 1), first).and(on_plane(
            plane,
            along(rows, line, r.to),
            last,
        ));
        Some(match level {
            Some(p) => p.at(x as f32, y as f32),
            None => {
                let steps = (r.to - r.from + 1) as f32;
                mix(first, last, (i - r.from + 1) as f32 / steps)
            }
        })
    };
    paint(a, (0, 0, a.w, a.h), |y| move |x| color(x, y));
}

/// Give each pixel of the hole in the box the colour `of_row` has for it: a
/// row's colours by x.
fn paint<C: Fn(usize) -> Option<Px>>(
    a: &mut Area,
    (x0, y0, w, h): (usize, usize, usize, usize),
    of_row: impl Fn(usize) -> C + Sync,
) {
    let wide = a.img.width() as usize * 4;
    let (left, top) = (a.x0 as usize + x0, a.y0 as usize + y0);
    let rows = a.img.par_chunks_exact_mut(wide).skip(top).take(h);
    let states = a.state.par_chunks_exact_mut(a.w).skip(y0);
    rows.zip(states).enumerate().for_each(|(y, (row, state))| {
        let row = row.as_chunks_mut::<4>().0.iter_mut().skip(left);
        let state = state.iter_mut().skip(x0);
        let color = of_row(y0 + y);
        for (x, (px, state)) in row.zip(state).take(w).enumerate() {
            if *state == State::Hole
                && let Some(c) = color(x0 + x)
            {
                *px = straight(c).0;
                *state = State::Done;
            }
        }
    });
}

/// One size of the grid the differences are spread on.
struct Grid {
    w: usize,
    h: usize,
    value: Vec<Px>,
    fixed: Vec<bool>,
}

impl Grid {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            value: vec![[0.0; 4]; w * h],
            fixed: vec![false; w * h],
        }
    }

    /// Fix each cell `add` puts values into, at their mean.
    fn average(&mut self, add: impl Iterator<Item = (usize, Px)>) {
        let mut count = vec![0f32; self.value.len()];
        for (i, v) in add {
            count[i] += 1.0;
            for (sum, v) in self.value[i].iter_mut().zip(v) {
                *sum += v;
            }
        }
        for ((v, fixed), n) in self.value.iter_mut().zip(&mut self.fixed).zip(count) {
            if n > 0.0 {
                *v = v.map(|v| v / n);
                *fixed = true;
            }
        }
    }

    /// Half the size, each cell the mean of the fixed ones in it.
    fn halved(&self) -> Self {
        let mut out = Self::new(self.w.div_ceil(2), self.h.div_ceil(2));
        let w = out.w;
        let fixed = (0..self.value.len()).filter(|i| self.fixed[*i]);
        out.average(fixed.map(|i| (i / self.w / 2 * w + i % self.w / 2, self.value[i])));
        out
    }

    /// The value at `(x, y)`, in cells from the middle of the first.
    fn at(&self, x: f32, y: f32) -> Px {
        let (x, y) = (
            x.clamp(0.0, (self.w - 1) as f32),
            y.clamp(0.0, (self.h - 1) as f32),
        );
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (tx, ty) = (x - x0 as f32, y - y0 as f32);
        let v = |x: usize, y: usize| self.value[y * self.w + x];
        let (upper, lower) = (mix(v(x0, y0), v(x1, y0), tx), mix(v(x0, y1), v(x1, y1), tx));
        mix(upper, lower, ty)
    }

    /// Start the free cells from a grid of half the size.
    fn start_from(&mut self, coarse: &Self) {
        for y in 0..self.h {
            for x in 0..self.w {
                let i = y * self.w + x;
                if !self.fixed[i] {
                    self.value[i] = coarse.at(x as f32 / 2.0 - 0.25, y as f32 / 2.0 - 0.25);
                }
            }
        }
    }

    /// Bring each free cell to the mean of its neighbours, again and again,
    /// forwards and backwards in turn.
    fn smooth(&mut self, times: usize) {
        let (w, h) = (self.w, self.h);
        #[cfg(test)]
        SMOOTHED.with(|n| n.set(n.get() + times * w * h));
        for pass in 0..times {
            for k in 0..w * h {
                let i = if pass % 2 == 0 { k } else { w * h - 1 - k };
                if self.fixed[i] {
                    continue;
                }
                let (x, y) = (i % w, i / w);
                let mut sum = [0f32; 4];
                let mut n = 0.0;
                let mut add = |i: usize| {
                    for (s, v) in sum.iter_mut().zip(self.value[i]) {
                        *s += v;
                    }
                    n += 1.0;
                };
                if x > 0 {
                    add(i - 1);
                }
                if x + 1 < w {
                    add(i + 1);
                }
                if y > 0 {
                    add(i - w);
                }
                if y + 1 < h {
                    add(i + w);
                }
                if n > 0.0 {
                    self.value[i] = sum.map(|s| s / n);
                }
            }
        }
    }

    /// Spread the fixed cells over the others.
    fn solve(&mut self) {
        if self.w.max(self.h) <= 4 {
            let (mut sum, mut n) = ([0f32; 4], 0f32);
            for (v, _) in self.value.iter().zip(&self.fixed).filter(|(_, f)| **f) {
                sum = std::array::from_fn(|i| sum[i] + v[i]);
                n += 1.0;
            }
            for (v, _) in (self.value.iter_mut().zip(&self.fixed)).filter(|(_, f)| !**f) {
                *v = sum.map(|s| s / n.max(1.0));
            }
            self.smooth(60);
            return;
        }
        let mut coarse = self.halved();
        coarse.solve();
        self.start_from(&coarse);
        drop(coarse);
        self.smooth(if self.value.len() > 1 << 16 { 8 } else { 40 });
    }
}

/// Fill what is left of the hole: the plane through the pixels around it, and
/// their differences to it spread inwards.
fn spread(a: &mut Area) {
    // The box of what is left, with the pixels around it.
    let of_row = |(y, row): (usize, &[State])| {
        let hole = |s: &State| *s == State::Hole;
        let first = row.iter().position(hole)?;
        let last = row.iter().rposition(hole)?;
        Some((first, last, y, y))
    };
    let rows = a.state.par_chunks_exact(a.w).enumerate();
    let both = |a: (usize, usize, usize, usize), b: (usize, usize, usize, usize)| {
        (a.0.min(b.0), a.1.max(b.1), a.2.min(b.2), a.3.max(b.3))
    };
    let Some((x0, x1, y0, y1)) = rows.filter_map(of_row).reduce_with(both) else {
        return;
    };
    let (x0, y0) = (x0.saturating_sub(1), y0.saturating_sub(1));
    let (w, h) = ((x1 + 2).min(a.w) - x0, (y1 + 2).min(a.h) - y0);
    let mut around = a.around();
    if around.is_empty() {
        // Every pixel around it was stray: better those than none.
        for s in &mut a.state {
            if *s == State::Stray {
                *s = State::Other;
            }
        }
        around = a.around();
    }
    for s in &mut around {
        s.x -= x0;
        s.y -= y0;
    }
    let flat = |p: &Plane| around.iter().all(|s| p.off(s) <= ON_PLANE);
    let most = Plane::of_most(&around, (w, h)).filter(|p| flat(p));
    let Some(plane) = most.or_else(|| Plane::through(around.iter(), (w, h))) else {
        return;
    };
    let mut cell = 1;
    while w.div_ceil(cell) * h.div_ceil(cell) > MAX_CELLS {
        cell *= 2;
    }
    // Noise alone is not spread.
    let grid = (!flat(&plane)).then(|| {
        let mut g = Grid::new(w.div_ceil(cell), h.div_ceil(cell));
        let gw = g.w;
        g.average(around.iter().map(|s| {
            let on = plane.at(s.x as f32, s.y as f32);
            let off = std::array::from_fn(|i| s.color[i] - on[i]);
            (s.y / cell * gw + s.x / cell, off)
        }));
        g.solve();
        g
    });
    let middle = |v: usize| (v as f32 + 0.5) / cell as f32 - 0.5;
    paint(a, (x0, y0, w, h), |y| {
        let y = y - y0;
        // The grid at this height, then only across.
        let level = grid.as_ref().map(|g| {
            let columns = (0..g.w).map(|x| g.at(x as f32, middle(y)));
            columns.collect::<Vec<Px>>()
        });
        move |x| {
            let x = x - x0;
            let c = plane.at(x as f32, y as f32);
            let Some(level) = &level else {
                return Some(c);
            };
            let at = middle(x).clamp(0.0, (level.len() - 1) as f32);
            let left = at as usize;
            let next = level[(left + 1).min(level.len() - 1)];
            let off = mix(level[left], next, at - left as f32);
            Some(std::array::from_fn(|i| c[i] + off[i]))
        }
    });
}

#[cfg(test)]
thread_local! {
    /// Cells [`Grid::smooth`] went over on this thread.
    static SMOOTHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `img` with a hole in the box, filled; the largest difference in it to
    /// how it was.
    fn refilled(img: &RgbaImage, b: (u32, u32, u32, u32), cover: Option<&[u8]>) -> (RgbaImage, u8) {
        let mut now = img.clone();
        for y in b.1..b.1 + b.3 {
            for x in b.0..b.0 + b.2 {
                let i = ((y - b.1) * b.2 + x - b.0) as usize;
                if cover.is_none_or(|c| c[i] > 0) {
                    now.put_pixel(x, y, Rgba([255, 0, 255, 255]));
                }
            }
        }
        assert!(fill(&mut now, None, b, cover));
        let off = now.pixels().zip(img.pixels());
        let off = off.flat_map(|(a, b)| a.0.into_iter().zip(b.0).map(|(a, b)| a.abs_diff(b)));
        let off = off.max().unwrap();
        (now, off)
    }

    fn disc(w: u32, h: u32) -> Vec<u8> {
        let on = |x: u32, y: u32| {
            let (u, v) = (
                (x as f32 + 0.5) / w as f32 * 2.0 - 1.0,
                (y as f32 + 0.5) / h as f32 * 2.0 - 1.0,
            );
            if u * u + v * v < 1.0 { 255 } else { 0 }
        };
        (0..w * h).map(|i| on(i % w, i / w)).collect()
    }

    const BOX: (u32, u32, u32, u32) = (40, 30, 100, 80);

    #[test]
    fn flat_areas_and_gradients_continue() {
        let img = |f: fn(f32, f32) -> [f32; 3]| {
            RgbaImage::from_fn(200, 150, |x, y| {
                let [r, g, b] = f(x as f32, y as f32).map(|v| v.round() as u8);
                Rgba([r, g, b, 255])
            })
        };
        let round = disc(BOX.2, BOX.3);
        for (name, img, most) in [
            ("flat", img(|_, _| [240.0, 241.0, 242.0]), 0),
            ("across", img(|x, _| [x, 255.0 - x, 90.0]), 1),
            ("down", img(|_, y| [y, 200.0, 250.0 - y]), 1),
            ("slanted", img(|x, y| [x * 0.5 + y, 10.0 + y, 255.0 - x]), 1),
            // Not even: a glow from a corner.
            (
                "glow",
                img(|x, y| [255.0 - (x * x + y * y).sqrt() * 0.8, 80.0, 120.0]),
                6,
            ),
        ] {
            for cover in [None, Some(&round[..])] {
                let (_, off) = refilled(&img, BOX, cover);
                assert!(off <= most, "{name} {}: {off}", cover.is_some());
            }
        }
    }

    /// Noise as of a photo or a JPEG gives no streaks: the fill is even.
    #[test]
    fn noise_is_not_drawn_across() {
        let img = RgbaImage::from_fn(200, 150, |x, y| {
            let n = (x.wrapping_mul(7919) ^ y.wrapping_mul(104_729)) % 5;
            Rgba([198 + n as u8, 198 + n as u8, 198 + n as u8, 255])
        });
        let (now, _) = refilled(&img, BOX, None);
        let (x, y, w, h) = BOX;
        for y in y..y + h {
            for x in x..x + w {
                let v = now.get_pixel(x, y).0[0];
                assert!((199..=201).contains(&v), "{x},{y}: {v}");
            }
        }
    }

    /// Letters that touch the edge of the hole leave nothing in it.
    #[test]
    fn letters_at_the_edge_do_not_smear() {
        let mut img = RgbaImage::from_pixel(200, 150, Rgba([255, 255, 255, 255]));
        let dark = Rgba([20, 20, 20, 255]);
        // Strokes through all four edges, some at the same height at both.
        for (x, y, w, h) in [
            (36, 50, 6, 3),
            (138, 50, 6, 3),
            (30, 70, 12, 9),
            (137, 90, 5, 9),
            (60, 24, 3, 9),
            (90, 105, 12, 8),
        ] {
            for y in y..y + h {
                for x in x..x + w {
                    img.put_pixel(x, y, dark);
                }
            }
        }
        let (now, _) = refilled(&img, BOX, None);
        let (x, y, w, h) = BOX;
        for y in y..y + h {
            for x in x..x + w {
                assert_eq!(now.get_pixel(x, y).0, [255; 4], "{x},{y}");
            }
        }
    }

    /// The hole lies over a sidebar, its border and a page of text.
    #[test]
    fn text_across_two_areas_does_not_smear() {
        let round = disc(BOX.2, BOX.3);
        for (cover, indent, down) in [
            (None, 4, 2),
            (Some(&round[..]), 4, 2),
            (None, 0, 0),
            (Some(&round[..]), 0, 0),
        ] {
            let img = RgbaImage::from_fn(200, 150, |x, y| {
                let ink = (x + y / 15 * indent) % 9 < 3 && (y + down) % 15 < 8 && x > 98;
                Rgba(match x {
                    0..90 => [242, 242, 242, 255],
                    90 => [128, 128, 128, 255],
                    _ if ink => [30, 30, 30, 255],
                    _ => [255; 4],
                })
            });
            let (now, _) = refilled(&img, BOX, cover);
            let (x0, y0, w, h) = BOX;
            for (x, y, p) in now.enumerate_pixels() {
                let at = (x.wrapping_sub(x0), y.wrapping_sub(y0));
                let hole = at.0 < w && at.1 < h;
                let i = (at.1.min(h - 1) * w + at.0.min(w - 1)) as usize;
                if hole && cover.is_none_or(|c| c[i] > 0) {
                    let c = [242, 128, 255][usize::from(x >= 90) + usize::from(x > 90)];
                    assert!(p.0[0].abs_diff(c) <= 1, "{x},{y}: {p:?}");
                }
            }
        }
    }

    /// The rim of a button drawn between pixels, left round the hole.
    #[test]
    fn a_soft_edge_is_not_continued() {
        let (x0, y0, w, h) = BOX;
        for wide in [1, 2] {
            let img = RgbaImage::from_fn(200, 150, |x, y| {
                let near = |v: u32, a: u32, n: u32| (v + wide >= a) && v < a + n + wide;
                let rim = near(x, x0, w) && near(y, y0, h);
                let inner = wide == 2 && (x + 1 >= x0 && x <= x0 + w && y + 1 >= y0 && y <= y0 + h);
                Rgba(match (rim, inner) {
                    (_, true) => [80, 120, 240, 255],
                    (true, _) => [150, 180, 250, 255],
                    _ => [255; 4],
                })
            });
            for cover in [None, Some(vec![255; (w * h) as usize])] {
                let (now, _) = refilled(&img, BOX, cover.as_deref());
                let hole = part_of(&now, BOX);
                assert!(hole.iter().all(|p| p.0 == [255; 4]), "{wide}");
            }
        }
    }

    fn part_of(img: &RgbaImage, (x, y, w, h): (u32, u32, u32, u32)) -> Vec<Rgba<u8>> {
        let part = image::imageops::crop_imm(img, x, y, w, h).to_image();
        part.pixels().copied().collect()
    }

    /// So many that no side of the hole is free of them.
    #[test]
    fn letters_all_round_do_not_smear() {
        let img = RgbaImage::from_fn(200, 150, |x, y| {
            let letter = (x + y * 3) % 23 < 4 && y % 2 == 0;
            Rgba(if letter { [20, 20, 20, 255] } else { [255; 4] })
        });
        let (now, _) = refilled(&img, BOX, None);
        let (x, y, w, h) = BOX;
        let inside = now
            .enumerate_pixels()
            .filter(|(px, py, _)| (x..x + w).contains(px) && (y..y + h).contains(py));
        for (px, py, p) in inside {
            assert_eq!(p.0, [255; 4], "{px},{py}");
        }
    }

    /// The edge of a panel and a thin line through the hole are drawn on,
    /// across or down.
    #[test]
    fn a_line_through_the_hole_goes_on() {
        for down in [false, true] {
            let img = RgbaImage::from_fn(200, 150, |x, y| {
                let at = if down { x } else { y };
                match at {
                    0..60 => Rgba([30, 90, 200, 255]),
                    70 => Rgba([200, 200, 200, 255]),
                    _ => Rgba([250, 250, 250, 255]),
                }
            });
            let (_, off) = refilled(&img, BOX, None);
            assert_eq!(off, 0, "{down}");
            let (_, off) = refilled(&img, BOX, Some(&disc(BOX.2, BOX.3)));
            assert_eq!(off, 0, "{down}, round");
        }
    }

    #[test]
    fn a_transparent_surrounding_stays_transparent() {
        let img = RgbaImage::from_fn(60, 60, |x, _| {
            Rgba(if x < 30 { [0; 4] } else { [200, 10, 10, 255] })
        });
        let (now, off) = refilled(&img, (5, 5, 20, 20), None);
        assert_eq!(off, 0);
        assert_eq!(now.get_pixel(10, 10).0, [0; 4]);
        // Half in, half out: no dark mixed in.
        let (now, _) = refilled(&img, (10, 0, 40, 60), None);
        for p in now.pixels().filter(|p| p.0[3] > 8) {
            assert!(p.0[0] > 180, "{p:?}");
        }
    }

    /// Holes at every edge and corner, one pixel wide, and as large as the
    /// image; those with nothing around them are left alone.
    #[test]
    fn hostile_holes_do_not_panic() {
        for (iw, ih) in [(1, 1), (2, 1), (1, 7), (5, 5), (9, 4)] {
            let img = RgbaImage::from_fn(iw, ih, |x, y| {
                Rgba([(x * 90) as u8, (y * 70) as u8, 9, (x * 60 + y * 31) as u8])
            });
            for x in 0..iw {
                for y in 0..ih {
                    for w in 1..=iw - x {
                        for h in 1..=ih - y {
                            let all = (w, h) == (iw, ih);
                            for cover in [None, Some(disc(w, h)), Some(vec![0; 3])] {
                                let mut now = img.clone();
                                let done = fill(&mut now, None, (x, y, w, h), cover.as_deref());
                                if all && cover.is_none() {
                                    assert!(!done && now == img);
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut img = RgbaImage::new(5, 5);
        for b in [
            (0, 0, 0, 3),
            (3, 3, 3, 1),
            (9, 9, 1, 1),
            (1, 1, u32::MAX, 1),
        ] {
            assert!(!fill(&mut img, None, b, None), "{b:?}");
        }
    }

    #[test]
    fn a_comb_takes_bounded_memory() {
        let mut img = RgbaImage::from_pixel(3000, 2000, Rgba([90, 120, 150, 255]));
        let state = (0..3000 * 2000).map(|i| match i % 3000 % 2 {
            0 => State::Other,
            _ => State::Hole,
        });
        let a = Area {
            state: state.collect(),
            img: &mut img,
            shown: None,
            x0: 0,
            y0: 0,
            w: 3000,
            h: 2000,
        };
        let around = a.around().len();
        assert!((MAX_KEPT / 2..=MAX_KEPT).contains(&around), "{around}");
        assert!(runs(&a, None, true).is_empty());
        assert_eq!(runs(&a, None, false).len(), 1500);
        let was = img.clone();
        let cover: Vec<u8> = (0..3000 * 2000).map(|i| (i % 2) as u8 * 255).collect();
        assert!(fill(&mut img, None, (0, 0, 3000, 2000), Some(&cover)));
        assert!(img == was);
    }

    /// Uneven all round, so the differences are spread. That work is counted,
    /// not timed (a busy machine takes many times as long): it does not grow
    /// with the hole.
    #[test]
    fn a_huge_hole_is_no_more_work_than_a_large_one() {
        for (w, h) in [(3840, 2160), (9000, 6000)] {
            let mut img = RgbaImage::from_fn(w, h, |x, y| {
                Rgba([(x / 9) as u8, (y / 5) as u8, (x * y / 999) as u8, 255])
            });
            SMOOTHED.set(0);
            assert!(fill(&mut img, None, (20, 20, w - 40, h - 40), None));
            let cells = SMOOTHED.get();
            assert!((1..12_000_000).contains(&cells), "{w} x {h}: {cells}");
        }
    }
}
