//! The card over the canvas that says how far text recognition is, with a bar
//! and Cancel, and then for a few seconds what came of it. Only its own area
//! takes the mouse, and it reads no keys: Escape belongs to the canvas or to
//! what covers it. Dialogs and menus lie over the card.

use crate::theme::Palette;
use egui::{Align2, Color32, Context, Rect, RichText, Ui, vec2};

/// Seconds a run takes before its card shows: a short one must not flicker.
const DELAY: f64 = 0.3;
/// Seconds a message stays, from when it is first seen: a result, and one that
/// says that nothing came of it, and why.
const STAYS: f64 = 5.0;
const WARNING_STAYS: f64 = 15.0;
const WIDTH: f32 = 300.0;
/// Room between the card and the canvas edge.
const MARGIN: f32 = 16.0;
/// Room round what is on the card.
const PADDING: i8 = 12;
/// These where there are things not to cover: a small canvas has no more room
/// beside a crop box's buttons and top handle.
const TIGHT_WIDTH: f32 = 230.0;
const TIGHT_MARGIN: f32 = 8.0;
const TIGHT_PADDING: i8 = 8;
/// How high the card is until it was drawn once.
const HEIGHT: f32 = 76.0;

/// Where the card may lie, as parts of the way across and down the canvas: the
/// first is its place, the others are for when that covers something.
const SPOTS: [egui::Vec2; 11] = [
    vec2(0.5, 1.0),
    vec2(0.5, 0.0),
    vec2(0.25, 0.0),
    vec2(0.75, 0.0),
    vec2(0.0, 0.0),
    vec2(1.0, 0.0),
    vec2(0.5, 0.5),
    vec2(0.0, 0.5),
    vec2(1.0, 0.5),
    vec2(0.0, 1.0),
    vec2(1.0, 1.0),
];

/// The canvas, as the card needs it.
pub struct Canvas<'a> {
    pub rect: Rect,
    /// What the card must not cover, the most important first: the Crop tool's
    /// buttons and handles.
    pub keep_clear: &'a [Rect],
}

/// How far a run is.
pub struct Progress {
    pub text: String,
    /// The part done, 0 to 1. `None` where nothing can be counted: the bar moves.
    pub part: Option<f32>,
}

struct Note {
    text: String,
    /// The capture it is about, by tab id. It goes when another is shown.
    tab: Option<u64>,
    /// `None` until it is seen: not in the Library.
    until: Option<f64>,
    stays: f64,
}

#[derive(Default)]
pub struct Card {
    /// Where it lies, one of [`SPOTS`].
    at: egui::Vec2,
    busy_since: Option<f64>,
    note: Option<Note>,
}

impl Card {
    /// Shows `text` for a few seconds: about the capture `tab`, or whatever
    /// capture is shown.
    pub fn say(&mut self, text: impl Into<String>, tab: Option<u64>) {
        self.note = Some(Note {
            text: text.into(),
            tab,
            until: None,
            stays: STAYS,
        });
    }

    /// The same for a longer time: what was asked for was not done.
    pub fn warn(&mut self, text: impl Into<String>, tab: Option<u64>) {
        self.say(text, tab);
        if let Some(n) = &mut self.note {
            n.stays = WARNING_STAYS;
        }
    }

    /// The message shown, if any.
    pub fn said(&self) -> Option<&str> {
        self.note.as_ref().map(|n| n.text.as_str())
    }

    /// The user starts a run: what the last one said is over.
    pub fn restart(&mut self) {
        *self = Self {
            at: self.at,
            ..Self::default()
        };
    }

    /// Shows a run without the wait before it.
    pub fn show_at_once(&mut self) {
        self.busy_since = Some(f64::NEG_INFINITY);
    }

    /// Draws the card on `canvas` (`None` while that is not shown). `busy`:
    /// something runs, though `progress` may belong to a capture not shown.
    /// Whether Cancel was clicked.
    pub fn show(
        &mut self,
        ctx: &Context,
        canvas: Option<Canvas>,
        tab: Option<u64>,
        busy: bool,
        progress: Option<&Progress>,
    ) -> bool {
        let now = ctx.input(|i| i.time);
        let wake_at = |at: f64| {
            // Never in the past, nor in no time at all.
            let wait = std::time::Duration::try_from_secs_f64((at - now).max(0.01));
            ctx.request_repaint_after(wait.unwrap_or_default());
        };
        if !busy {
            self.busy_since = None;
        }
        let shows_from = busy.then(|| *self.busy_since.get_or_insert(now) + DELAY);
        let Some(canvas) = canvas else { return false };
        if let Some(n) = &mut self.note {
            let until = *n.until.get_or_insert(now + n.stays);
            if now >= until || (n.tab.is_some() && n.tab != tab) {
                self.note = None;
            } else {
                wake_at(until);
            }
        }
        let progress = match shows_from {
            Some(from) if now < from => {
                wake_at(from);
                None
            }
            _ => progress,
        };
        if self.note.is_none() && progress.is_none() {
            return false;
        }
        let pal = Palette::get(ctx);
        let id = egui::Id::new("text-recognition-card");
        let (most, margin, padding) = if canvas.keep_clear.is_empty() {
            (WIDTH, MARGIN, PADDING)
        } else {
            (TIGHT_WIDTH, TIGHT_MARGIN, TIGHT_PADDING)
        };
        let room = canvas.rect.shrink(margin);
        let width = most.min(room.width()).max(1.0);
        let last = ctx.memory(|m| m.area_rect(id));
        let place = self.place(
            room,
            canvas.keep_clear,
            vec2(width, last.map_or(HEIGHT, |r| r.height())),
        );
        // At the bottom it grows upwards.
        let (pivot, pos) = if self.at.y == 1.0 {
            (Align2::LEFT_BOTTOM, place.left_bottom())
        } else {
            (Align2::LEFT_TOP, place.left_top())
        };
        egui::Area::new(id)
            .order(egui::Order::Middle)
            .pivot(pivot)
            .fixed_pos(pos)
            .constrain_to(canvas.rect)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(pal.panel)
                    .stroke(egui::Stroke::new(1.0, pal.border))
                    .corner_radius(6)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 2],
                        blur: 8,
                        spread: 0,
                        color: Color32::from_black_alpha(45),
                    })
                    .inner_margin(padding)
                    .show(ui, |ui| {
                        ui.set_width(width - 2.0 * f32::from(padding));
                        if let Some(n) = &self.note {
                            ui.label(RichText::new(&n.text).color(pal.text));
                        }
                        progress.is_some_and(|p| progress_ui(ui, p, &pal, now))
                    })
                    .inner
            })
            .inner
    }

    /// Where in `room` a card of `size` lies. It stays where it was while that is clear,
    /// so as not to jump about while a crop box is adjusted. Where nothing is
    /// clear of all of it, the least important may be covered
    /// (`the_card_leaves_the_crop_buttons_and_handles_free`).
    fn place(&mut self, room: Rect, keep_clear: &[Rect], size: egui::Vec2) -> Rect {
        let at = |spot: egui::Vec2| {
            let free = (room.size() - size).max(egui::Vec2::ZERO);
            Rect::from_min_size(room.min + free * spot, size)
        };
        let clear = |spot: &egui::Vec2, of: &[Rect]| {
            let card = at(*spot).expand(4.0);
            !of.iter().any(|r| r.intersects(card))
        };
        let [home, ..] = SPOTS;
        if keep_clear.is_empty() {
            self.at = home;
        } else if !SPOTS.contains(&self.at) || !clear(&self.at, keep_clear) {
            let spot = (0..=keep_clear.len()).rev().find_map(|n| {
                let most = keep_clear.get(..n)?;
                SPOTS.iter().find(|s| clear(s, most))
            });
            self.at = *spot.unwrap_or(&home);
        }
        at(self.at)
    }
}

/// The text over the bar, Cancel beside it. Whether Cancel was clicked.
fn progress_ui(ui: &mut Ui, progress: &Progress, pal: &Palette, now: f64) -> bool {
    ui.label(RichText::new(&progress.text).color(pal.text));
    // As high as the button: a layout given all the height there is would keep
    // the card as high as it ever was.
    let row = vec2(ui.available_width(), ui.spacing().interact_size.y);
    let layout = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(row, layout, |ui| {
        let cancel = ui.button("Cancel").clicked();
        ui.add_space(4.0);
        let size = vec2(ui.available_width(), 6.0);
        let (bar, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::ProgressIndicator, true, "Progress")
        });
        let at = |part: f32| bar.left() + bar.width() * part.clamp(0.0, 1.0);
        let (from, to) = match progress.part {
            Some(part) => (0.0, part),
            None => {
                // A piece that enters on the left and leaves on the right.
                ui.ctx().request_repaint();
                let head = (now * 0.7).fract() as f32 * 1.3;
                (head - 0.3, head)
            }
        };
        let done = Rect::from_x_y_ranges(at(from)..=at(to), bar.y_range());
        ui.painter().rect_filled(bar, 3, pal.border);
        ui.painter().rect_filled(done, 3, pal.accent);
        cancel
    })
    .inner
}
