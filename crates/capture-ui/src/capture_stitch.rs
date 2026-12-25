//! Scrolling and Panoramic capture: worker threads around
//! [`peekture_engine::stitch`], plus the Panoramic control panel.
//!
//! The capture flow ([`crate::capture`]) owns the root window; these jobs
//! only grab, scroll and stitch, and report progress through atomics.

use egui::{Color32, Context, RichText, vec2};
use image::RgbaImage;
use peekture_capture::PxRect;
use peekture_engine::commands::{MAX_PIXELS, MAX_SIDE};
use peekture_engine::stitch::{
    AutoEnd, AutoProgress, AutoScrollOptions, BothOptions, Control, Direction, Push, StitchOptions,
    Stitcher, auto_scroll, auto_scroll_both,
};
use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

/// How long a scrolling or Panoramic capture of `rect` may grow: as long as
/// the Editor can take ([`MAX_PIXELS`], [`MAX_SIDE`]), so a long page is not
/// cut at an arbitrary length. The larger side of the frame is the cross
/// size either way the capture goes.
fn max_length(rect: PxRect) -> u32 {
    let cross = u64::from(rect.width.max(rect.height).max(1));
    let len = (MAX_PIXELS / cross).min(u64::from(MAX_SIDE));
    u32::try_from(len).unwrap_or(MAX_SIDE)
}

/// Scroll steps before an automatic capture gives up: high enough that the
/// length, not the count, ends a long page (moving the mouse stops it early).
const MAX_SCROLL_STEPS: u32 = 5_000;

/// Time for our overlay to disappear before the first grab.
const HIDE_DELAY: Duration = Duration::from_millis(450);
/// Panoramic grab interval.
const PANO_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Default)]
pub struct Progress {
    pub frames: AtomicU32,
    pub width: AtomicU32,
    pub height: AtomicU32,
    /// The view ran ahead of what has been stitched (Panoramic).
    pub lost: AtomicBool,
    stop: AtomicBool,
    cancel: AtomicBool,
}

impl Progress {
    fn set(&self, frames: u32, (w, h): (u32, u32)) {
        self.frames.store(frames, Ordering::Relaxed);
        self.width.store(w, Ordering::Relaxed);
        self.height.store(h, Ordering::Relaxed);
    }

    pub fn summary(&self) -> String {
        if self.lost.load(Ordering::Relaxed) {
            return "Lost track: scroll back a little".into();
        }
        format!(
            "{} frames · {} × {} px",
            self.frames.load(Ordering::Relaxed),
            self.width.load(Ordering::Relaxed),
            self.height.load(Ordering::Relaxed)
        )
    }
}

/// A finished capture.
pub struct Stitched {
    pub image: RgbaImage,
    /// It ends where the memory did, not where the user or the page did.
    pub out_of_memory: bool,
}

/// `Ok(None)` means cancelled.
pub type JobResult = Result<Option<Stitched>, String>;

/// A running Scrolling or Panoramic capture.
pub struct Job {
    pub progress: Arc<Progress>,
    rx: Receiver<JobResult>,
}

impl Job {
    fn spawn(ctx: &Context, work: impl FnOnce(&Progress) -> JobResult + Send + 'static) -> Self {
        let progress = Arc::new(Progress::default());
        let (tx, rx) = channel();
        let (p, ctx) = (progress.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = work(&p);
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        Self { progress, rx }
    }

    /// The result, once the worker is done.
    pub fn poll(&self) -> Option<JobResult> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err("capture worker stopped unexpectedly".into()))
            }
        }
    }

    /// Finish and keep what has been stitched so far.
    pub fn stop(&self) {
        self.progress.stop.store(true, Ordering::Relaxed);
    }

    pub fn cancel(&self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

/// Which way an automatic scrolling capture goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollAxis {
    Vertical,
    Horizontal,
    /// Both ways: the whole scrolling area.
    Both,
}

impl ScrollAxis {
    /// What the arrow for this way says when the pointer is on it.
    pub fn tooltip(self) -> &'static str {
        match self {
            ScrollAxis::Vertical => "Capture Vertical Scrolling Area",
            ScrollAxis::Horizontal => "Capture Horizontal Scrolling Area",
            ScrollAxis::Both => "Capture Entire Scrolling Area",
        }
    }
}

/// Where the wheel input for an automatic scroll goes: on the scrollbar
/// strip of `rect` (the right edge for vertical scrolling, the bottom edge
/// for horizontal, the corner between them for both), which is ignored
/// while matching (see [`StitchOptions::ignore_trailing`]), so hover effects
/// and tooltips of the content do not end up in the frames. Inset from the
/// edge so a window's border never receives it.
fn wheel_point(rect: PxRect, axis: ScrollAxis) -> (i32, i32) {
    let inset_x = 12.min(rect.width as i32 / 2);
    let inset_y = 12.min(rect.height as i32 / 2);
    let right = rect.x + rect.width as i32 - inset_x;
    let bottom = rect.y + rect.height as i32 - inset_y;
    match axis {
        ScrollAxis::Vertical => (right, rect.y + rect.height as i32 / 2),
        ScrollAxis::Horizontal => (rect.x + rect.width as i32 / 2, bottom),
        ScrollAxis::Both => (right, bottom),
    }
}

/// Automatic scrolling capture of `rect`: wheel-scroll the window under it
/// along `axis` until the end is reached, waiting for every scroll to finish
/// before the frame is taken. Moving the mouse during the capture stops it
/// early (keeping what was captured so far).
pub fn start_scrolling(ctx: &Context, rect: PxRect, axis: ScrollAxis) -> Job {
    let ctx2 = ctx.clone();
    Job::spawn(ctx, move |progress| {
        std::thread::sleep(HIDE_DELAY);
        let (cx, cy) = wheel_point(rect, axis);
        let restore = peekture_capture::cursor_position();
        let scrolled = Cell::new(false);
        let grab = || peekture_capture::capture_region(rect).map_err(|e| e.to_string());
        let scroll = |n: i32, horizontal: bool| {
            if let Err(e) = peekture_capture::scroll_at(cx, cy, n, horizontal) {
                log::warn!("scrolling failed: {e}");
            }
            scrolled.set(true);
        };
        let report = |p: AutoProgress| {
            progress.set(p.frames, (p.width, p.height));
            ctx2.request_repaint();
            if progress.cancel.load(Ordering::Relaxed) {
                return Control::Cancel;
            }
            let user_moved = scrolled.get()
                && peekture_capture::cursor_position()
                    .is_some_and(|(x, y)| (x - cx).abs() + (y - cy).abs() > 24);
            if user_moved || progress.stop.load(Ordering::Relaxed) {
                return Control::Stop;
            }
            Control::Continue
        };
        let column = |direction| AutoScrollOptions {
            stitch: StitchOptions {
                direction,
                max_length: max_length(rect),
                ..Default::default()
            },
            max_steps: MAX_SCROLL_STEPS,
            ..Default::default()
        };
        let result = match axis {
            ScrollAxis::Vertical | ScrollAxis::Horizontal => {
                let horizontal = axis == ScrollAxis::Horizontal;
                let direction = if horizontal {
                    Direction::Horizontal
                } else {
                    Direction::Vertical
                };
                auto_scroll(
                    grab,
                    |n| scroll(n, horizontal),
                    std::thread::sleep,
                    report,
                    column(direction),
                )
            }
            ScrollAxis::Both => auto_scroll_both(
                grab,
                scroll,
                std::thread::sleep,
                report,
                BothOptions {
                    column: column(Direction::Vertical),
                    max_width: MAX_SIDE,
                    max_pixels: MAX_PIXELS,
                    ..Default::default()
                },
            ),
        };
        if let Some((x, y)) = restore {
            peekture_capture::set_cursor_position(x, y);
        }
        match result? {
            None => Ok(None),
            Some((_, AutoEnd::NoMovement)) => Err(NOT_SCROLLING.into()),
            Some((image, end)) => {
                log::info!("scrolling capture ({axis:?}) ended: {end:?}");
                Ok(Some(Stitched {
                    image,
                    out_of_memory: end == AutoEnd::OutOfMemory,
                }))
            }
        }
    })
}

const NOT_SCROLLING: &str = "Nothing scrolled. The area is already at its end, or the window \
     ignores automatic scrolling (for example when it runs as administrator). \
     Use Panoramic capture and scroll it yourself.";

/// Manual (Panoramic) capture of `rect`: grab every ~100 ms while the user
/// scrolls or pans, in either direction and back; the axis is detected from
/// the first movement.
pub fn start_panoramic(ctx: &Context, rect: PxRect) -> Job {
    Job::spawn(ctx, move |progress| {
        let grab = || peekture_capture::capture_region(rect).map_err(|e| e.to_string());
        let opts = StitchOptions {
            direction: Direction::Auto,
            max_length: max_length(rect),
            ..Default::default()
        };
        let mut st = Stitcher::new(grab()?, opts);
        progress.set(st.frames(), st.size());
        loop {
            let t0 = Instant::now();
            if progress.cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            if progress.stop.load(Ordering::Relaxed) {
                break;
            }
            // Rows under the pointer are highlighted by the page; tell the
            // stitcher so it takes them from other frames.
            let pointer = peekture_capture::cursor_position()
                .filter(|&(x, y)| rect.contains(x, y))
                .map(|(x, y)| ((x - rect.x) as u32, (y - rect.y) as u32));
            st.set_pointer(pointer);
            if st.push(&grab()?) == Push::Full {
                break;
            }
            progress.lost.store(st.is_lost(), Ordering::Relaxed);
            progress.set(st.frames(), st.size());
            std::thread::sleep(PANO_INTERVAL.saturating_sub(t0.elapsed()));
        }
        Ok(Some(Stitched {
            out_of_memory: st.is_out_of_memory(),
            image: st.finish(),
        }))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PanelAction {
    Start,
    Stop,
    Cancel,
}

/// The Panoramic control panel, drawn into the (small, borderless,
/// always-on-top) root window. `job` is `None` until Start is pressed.
pub fn panoramic_panel(
    ui: &mut egui::Ui,
    job: Option<&Job>,
    stopping: bool,
) -> Option<PanelAction> {
    let mut action = None;
    let frame = egui::Frame::new()
        .fill(Color32::from_rgb(40, 42, 46))
        .inner_margin(10);
    egui::CentralPanel::default().frame(frame).show(ui, |ui| {
        let white = |t: &str| RichText::new(t).color(Color32::WHITE);
        // The title row drags the borderless window.
        let title = ui
            .add(egui::Label::new(white("Panoramic Capture").strong()).sense(egui::Sense::drag()));
        if title.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        let status = match job {
            None => "Press Start, then scroll or pan slowly.".to_string(),
            Some(_) if stopping => "Stitching…".to_string(),
            Some(j) => j.progress.summary(),
        };
        ui.label(RichText::new(status).color(Color32::from_gray(200)).small());
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let btn = |t: &str, fill| {
                egui::Button::new(white(t))
                    .fill(fill)
                    .min_size(vec2(72.0, 26.0))
            };
            let red = Color32::from_rgb(226, 54, 45);
            let grey = Color32::from_rgb(70, 72, 78);
            match job {
                None => {
                    if ui.add(btn("● Start", red)).clicked() {
                        action = Some(PanelAction::Start);
                    }
                }
                Some(_) => {
                    if ui.add_enabled(!stopping, btn("■ Stop", red)).clicked() {
                        action = Some(PanelAction::Stop);
                    }
                }
            }
            if ui.add(btn("Cancel", grey)).clicked() {
                action = Some(PanelAction::Cancel);
            }
        });
    });
    if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
        action = Some(PanelAction::Cancel);
    }
    if job.is_some() {
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }
    action
}

/// Where to put the Panoramic panel (`size` in physical pixels) so it does
/// not cover `region`: below, above, right or left of it on its monitor, or
/// the monitor's bottom-right corner as a last resort.
pub fn panel_position(region: PxRect, monitor: PxRect, size: (u32, u32)) -> (i32, i32) {
    let (w, h) = (size.0 as i32, size.1 as i32);
    let gap = 12;
    let (mx0, my0) = (monitor.x, monitor.y);
    let (mx1, my1) = (
        monitor.x + monitor.width as i32,
        monitor.y + monitor.height as i32,
    );
    let (rx0, ry0) = (region.x, region.y);
    let (rx1, ry1) = (
        region.x + region.width as i32,
        region.y + region.height as i32,
    );
    let clamp_x = |x: i32| x.clamp(mx0, (mx1 - w).max(mx0));
    let clamp_y = |y: i32| y.clamp(my0, (my1 - h).max(my0));
    let cx = clamp_x(rx0 + (rx1 - rx0 - w) / 2);
    let cy = clamp_y(ry0 + (ry1 - ry0 - h) / 2);
    if ry1 + gap + h <= my1 {
        (cx, ry1 + gap)
    } else if ry0 - gap - h >= my0 {
        (cx, ry0 - gap - h)
    } else if rx1 + gap + w <= mx1 {
        (rx1 + gap, cy)
    } else if rx0 - gap - w >= mx0 {
        (rx0 - gap - w, cy)
    } else {
        (mx1 - w - gap, my1 - h - gap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: PxRect = PxRect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };

    #[test]
    fn long_pages_are_cut_only_by_the_memory_bound() {
        // A full-HD window: about 208 000 px, not the old 30 000.
        assert_eq!(max_length(MON), 208_333);
        let len = u64::from(max_length(MON));
        assert!(len * 1920 <= MAX_PIXELS);
        // A narrow strip: the side limit, not the pixel count, decides.
        let strip = PxRect {
            width: 40,
            height: 30,
            ..MON
        };
        assert_eq!(max_length(strip), MAX_SIDE);
    }

    fn overlaps(a: PxRect, (x, y): (i32, i32), (w, h): (u32, u32)) -> bool {
        a.intersect(&PxRect {
            x,
            y,
            width: w,
            height: h,
        })
        .is_some()
    }

    #[test]
    fn panel_goes_below_above_or_beside_the_region() {
        let size = (300, 110);
        let small = PxRect {
            x: 600,
            y: 200,
            width: 500,
            height: 400,
        };
        let p = panel_position(small, MON, size);
        assert!(p.1 >= 600 && !overlaps(small, p, size));

        let low = PxRect {
            x: 600,
            y: 600,
            width: 500,
            height: 470,
        };
        let p = panel_position(low, MON, size);
        assert!(p.1 + 110 <= 600 && !overlaps(low, p, size));

        let tall = PxRect {
            x: 100,
            y: 0,
            width: 800,
            height: 1080,
        };
        let p = panel_position(tall, MON, size);
        assert!(p.0 >= 900 && !overlaps(tall, p, size));

        // Full screen: nowhere free, fall back to the corner inside the monitor.
        let p = panel_position(MON, MON, size);
        assert!(p.0 > 1500 && p.1 > 900 && p.0 + 300 <= 1920 && p.1 + 110 <= 1080);
    }
}
