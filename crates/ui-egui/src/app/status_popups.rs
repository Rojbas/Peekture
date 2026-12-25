//! The status bar's Zoom and Image Size popovers, laid out like the reference app's
//! (measured at 100 %): a light grey card centred over its button, a tail
//! pointing down at it, buttons, sliders and number boxes at fixed places.

use super::new_image::dialog_button;
use crate::editor::props;
use crate::editor::props::number_field;
use crate::icons::{self, Icon};
use crate::roadmap;
use crate::theme::{self, Palette};
use egui::{Align2, Color32, FontId, Id, Rect, Response, Sense, Stroke, Ui, Vec2, pos2, vec2};

/// Which popover is open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Which {
    Zoom,
    Size,
}

fn open_id() -> Id {
    Id::new("status-popover")
}

pub fn is_open(ctx: &egui::Context, which: Which) -> bool {
    ctx.data(|d| d.get_temp::<Which>(open_id())) == Some(which)
}

/// Is either popover open?
pub fn any_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<Which>(open_id())).is_some()
}

/// Open `which`, or close it when it is already open.
pub fn toggle(ctx: &egui::Context, which: Which) {
    if is_open(ctx, which) {
        close(ctx);
    } else {
        ctx.data_mut(|d| d.insert_temp(open_id(), which));
    }
}

pub fn close(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Which>(open_id()));
}

/// The tail: 18 px wide where it leaves the card, its tip 10 px below it.
const TAIL: Vec2 = Vec2::new(9.0, 10.0);
/// Between the tail's tip and the button's top.
const TAIL_GAP: f32 = 5.0;
/// The reference app's segments are 110 px wide.
const SEGMENT_W: f32 = 110.0;

/// A status-bar dropdown as the reference app draws it: a segment the bar's height and
/// at least 110 px wide, its content (an optional icon, the text, ▾ `gap`
/// after it) centred. While its popover is open the segment is lighter and
/// the arrow points up.
pub fn segment(ui: &mut Ui, icon: Option<Icon>, text: &str, gap: f32, open: bool) -> Response {
    let pal = Palette::get(ui.ctx());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(12.0), pal.text);
    // The magnifier is 12 px, the text 20 px after it.
    let icon_w = if icon.is_some() { 12.0 + 20.0 } else { 0.0 };
    let content = icon_w + galley.size().x + gap + 7.0;
    let size = vec2(
        (content + 24.0).max(SEGMENT_W),
        ui.available_height().max(24.0),
    );
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, text));
    let p = ui.painter();
    if open {
        p.rect_filled(rect, 0, open_fill(ui));
    } else if resp.hovered() {
        p.rect_filled(rect, 0, pal.hover);
    }
    let mut x = (rect.center().x - content / 2.0).round();
    let cy = rect.center().y;
    if let Some(icon) = icon {
        let r = Rect::from_center_size(pos2(x + 6.0, cy), vec2(12.0, 12.0));
        icons::paint_weight(p, r, icon, pal.icon, 1.8);
        x += icon_w;
    }
    let text_min = pos2(x, cy - galley.size().y / 2.0);
    x += galley.size().x + gap + 3.5;
    p.galley(text_min, galley, pal.text);
    let (tip, base) = if open { (-2.0, 2.0) } else { (2.0, -2.0) };
    p.add(egui::Shape::convex_polygon(
        vec![
            pos2(x - 3.5, cy + base),
            pos2(x + 3.5, cy + base),
            pos2(x, cy + tip),
        ],
        pal.icon,
        Stroke::NONE,
    ));
    resp
}

/// The open segment's fill: a touch lighter than the bar's hover grey.
fn open_fill(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Palette::get(ui.ctx()).selected
    } else {
        Color32::from_rgb(248, 249, 250)
    }
}

/// Show the card of `size` over `anchor` (the button's rectangle) and fill
/// it with `add`, which gets the card's rectangle. Escape or a click
/// outside the card and the button closes it, but only the open list (Units)
/// when there is one (`escape_closes_the_units_list_before_its_popover`).
fn card(ui: &Ui, name: &str, anchor: Rect, size: Vec2, add: impl FnOnce(&mut Ui, Rect)) {
    let ctx = ui.ctx().clone();
    let pal = Palette::get(&ctx);
    let screen = ctx.content_rect();
    let bottom = anchor.top() - TAIL_GAP - TAIL.y;
    // Not `clamp`: in a window narrower than the card its bounds cross and it
    // panics (`the_status_popovers_open_in_a_tiny_window`).
    let left = (anchor.center().x - size.x / 2.0)
        .round()
        .min(screen.right() - 4.0 - size.x)
        .max(screen.left() + 4.0);
    let rect = Rect::from_min_size(pos2(left, bottom - size.y), size);
    // A menu of the card (Units) counts as part of it. Read before the card is
    // drawn: the same click or Escape closes the menu there.
    let menu_open = egui::Popup::is_any_open(&ctx);
    egui::Area::new(Id::new(("status-popover-card", name)))
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .show(&ctx, |ui| {
            ui.set_min_size(size);
            ui.set_clip_rect(screen);
            let p = ui.painter();
            p.add(
                egui::epaint::Shadow {
                    offset: [0, 2],
                    blur: 8,
                    spread: 0,
                    color: Color32::from_black_alpha(if ui.visuals().dark_mode { 90 } else { 30 }),
                }
                .as_shape(rect, 3),
            );
            p.rect(
                rect,
                3,
                pal.header,
                Stroke::new(1.0, pal.selected),
                egui::StrokeKind::Inside,
            );
            // The tail, over the card's bottom border.
            let tip = pos2(anchor.center().x.round(), rect.bottom() + TAIL.y);
            let (l, r) = (
                pos2(tip.x - TAIL.x, rect.bottom() - 1.0),
                pos2(tip.x + TAIL.x, rect.bottom() - 1.0),
            );
            p.add(egui::Shape::convex_polygon(
                vec![l, r, tip],
                pal.header,
                Stroke::NONE,
            ));
            let edge = Stroke::new(1.0, pal.selected);
            p.line_segment([l + vec2(0.0, 0.5), tip], edge);
            p.line_segment([r + vec2(0.0, 0.5), tip], edge);
            // Swallow clicks on the card's background.
            ui.interact(rect, Id::new(("status-popover-bg", name)), Sense::click());
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            add(ui, rect);
        });
    let tail = Rect::from_min_max(
        pos2(anchor.center().x - TAIL.x, rect.bottom()),
        pos2(anchor.center().x + TAIL.x, rect.bottom() + TAIL.y),
    );
    let (clicked, at, escape) = ctx.input(|i| {
        (
            i.pointer.any_pressed(),
            i.pointer.interact_pos(),
            i.key_pressed(egui::Key::Escape),
        )
    });
    let outside = at.is_some_and(|p| !rect.contains(p) && !tail.contains(p) && !anchor.contains(p));
    if !menu_open && (escape || (clicked && outside)) {
        close(&ctx);
    }
}

/// What the Zoom popover asks for.
#[derive(Default)]
pub struct ZoomChange {
    pub fit: bool,
    /// The new zoom (1.0 = 100 %).
    pub zoom: Option<f32>,
}

/// Zoom: Zoom to Fit and Actual Size, a zoom slider with its percentage,
/// and Always shrink to fit. 244 × 90 px in the reference app.
pub fn zoom(ui: &Ui, anchor: Rect, zoom: f32, shrink_to_fit: &mut bool) -> ZoomChange {
    let mut out = ZoomChange::default();
    card(ui, "zoom", anchor, vec2(244.0, 90.0), |ui, c| {
        let at =
            |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(c.min + vec2(x, y), vec2(w, h));
        if dialog_button(ui, at(8.0, 8.0, 110.0, 22.0), "Zoom to Fit", false).clicked() {
            out.fit = true;
        }
        if dialog_button(ui, at(126.0, 8.0, 110.0, 22.0), "Actual Size", false).clicked() {
            out.zoom = Some(1.0);
        }
        let pal = Palette::get(ui.ctx());
        ui.painter().text(
            c.min + vec2(10.0, 47.5),
            Align2::LEFT_CENTER,
            "Zoom",
            FontId::proportional(12.0),
            pal.text,
        );
        // The slider is logarithmic, 5 % to 1600 %.
        let range = 5f32.ln()..=1600f32.ln();
        let shown_v = (zoom * 100.0).clamp(5.0, 1600.0).ln();
        let mut v = shown_v;
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(at(42.0, 38.0, 143.0, 20.0)),
            |ui| {
                props::rail_slider(ui, "Zoom", &mut v, &range, 0.0001, 143.0);
            },
        );
        if v != shown_v {
            out.zoom = Some(v.exp() / 100.0);
        }
        let mut pct = (zoom * 100.0).round() as u32;
        let shown = pct;
        number_field(
            ui,
            at(188.0, 38.0, 48.0, 20.0),
            Id::new("status-zoom-percent"),
            &mut pct,
            "%",
            5..=1600,
            true,
        );
        if pct != shown {
            out.zoom = Some(pct as f32 / 100.0);
        }
        // "Always shrink to fit", centred.
        let row = at(0.0, 64.0, 244.0, 20.0);
        let w = ui
            .painter()
            .layout_no_wrap(
                "Always shrink to fit".into(),
                FontId::proportional(12.0),
                pal.text,
            )
            .size()
            .x
            + 22.0;
        let cb = Rect::from_center_size(row.center(), vec2(w, 20.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(cb), |ui| {
            theme::checkbox(ui, shrink_to_fit, "Always shrink to fit");
        });
    });
    out
}

/// The Image Size popover's state: width and height in pixels or percent,
/// the aspect-ratio lock and whether Advanced is open.
#[derive(Clone, Copy)]
pub struct SizeEdit {
    /// The capture (tab id) it was opened for.
    tab: u64,
    percent: bool,
    w: u32,
    h: u32,
    lock: bool,
    advanced: bool,
}

impl SizeEdit {
    pub fn new(tab: u64, w: u32, h: u32, lock: bool) -> Self {
        Self {
            tab,
            percent: false,
            w,
            h,
            lock,
            advanced: false,
        }
    }
}

fn size_state_id() -> Id {
    Id::new("image-size-popup")
}

/// The capture (tab id) whose size is being edited.
pub fn size_of(ctx: &egui::Context) -> Option<u64> {
    ctx.data(|d| d.get_temp::<SizeEdit>(size_state_id()))
        .map(|s| s.tab)
}

/// Start editing the `w` × `h` image of capture `tab`, the aspect ratio locked or not as the
/// user last left it (`the_aspect_ratio_lock_is_remembered`).
pub fn reset_size(ctx: &egui::Context, tab: u64, w: u32, h: u32, lock: bool) {
    ctx.data_mut(|d| d.insert_temp(size_state_id(), SizeEdit::new(tab, w, h, lock)));
}

/// Image Size: Units, Width and Height with the aspect-ratio lock between
/// them, Advanced (Resolution and Resampling, Milestone 2), Apply and
/// Cancel. 190 px wide; 150 px tall, 206 with Advanced open. Returns the
/// new size in pixels when Apply is pressed.
pub fn size(
    ui: &Ui,
    anchor: Rect,
    tab: u64,
    w0: u32,
    h0: u32,
    lock: &mut bool,
) -> Option<(u32, u32)> {
    let ctx = ui.ctx().clone();
    let mut s = ctx
        .data(|d| d.get_temp::<SizeEdit>(size_state_id()))
        .unwrap_or_else(|| SizeEdit::new(tab, w0, h0, *lock));
    let mut out = None;
    let height = if s.advanced { 206.0 } else { 150.0 };
    card(ui, "size", anchor, vec2(190.0, height), |ui, c| {
        let pal = Palette::get(ui.ctx());
        let font = FontId::proportional(12.0);
        let at =
            |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(c.min + vec2(x, y), vec2(w, h));
        let label = |ui: &Ui, right: f32, cy: f32, text: &str, ink: Color32| {
            ui.painter().text(
                c.min + vec2(right, cy),
                Align2::RIGHT_CENTER,
                text,
                font.clone(),
                ink,
            )
        };
        let (fw, fh) = (w0.max(1) as f32, h0.max(1) as f32);

        // Units.
        label(ui, 62.0, 17.5, "Units:", pal.text);
        let units = at(68.0, 8.0, 114.0, 20.0);
        let ur = units_button(ui, units, if s.percent { "Percent" } else { "Pixels" });
        // Read before the list is drawn: the Enter that picks a row closes it there.
        let list_open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&ur));
        crate::dropdown::list(&ur).show(|ui| {
            ui.style_mut().override_font_id = Some(font.clone());
            ui.set_min_width(ui.available_width());
            let before = s.percent;
            for (percent, name) in [(false, "Pixels"), (true, "Percent")] {
                if ui.selectable_label(s.percent == percent, name).clicked() {
                    s.percent = percent;
                }
            }
            if s.percent != before {
                // Same size, other unit.
                let conv = |v: u32, full: f32| -> u32 {
                    let v = v as f32;
                    let r = if s.percent {
                        v * 100.0 / full
                    } else {
                        v * full / 100.0
                    };
                    r.round().max(1.0) as u32
                };
                s.w = conv(s.w, fw);
                s.h = conv(s.h, fh);
            }
        });

        // Width and Height.
        let (unit, max) = if s.percent {
            ("%", 1000)
        } else {
            ("px", super::new_image::MAX_SIDE)
        };
        label(ui, 89.0, 45.5, "Width:", pal.text);
        label(ui, 89.0, 73.5, "Height:", pal.text);
        let (w_before, h_before) = (s.w, s.h);
        number_field(
            ui,
            at(95.0, 36.0, 87.0, 20.0),
            Id::new("image-size-w"),
            &mut s.w,
            unit,
            1..=max,
            true,
        );
        number_field(
            ui,
            at(95.0, 64.0, 87.0, 20.0),
            Id::new("image-size-h"),
            &mut s.h,
            unit,
            1..=max,
            true,
        );
        if s.lock {
            let keep = |v: u32, from: f32, to: f32| -> u32 {
                if s.percent {
                    v
                } else {
                    ((v as f32) * to / from).round().clamp(1.0, max as f32) as u32
                }
            };
            if s.w != w_before {
                s.h = keep(s.w, fw, fh);
            } else if s.h != h_before {
                s.w = keep(s.h, fh, fw);
            }
        }
        if lock_button(ui, c, s.lock).clicked() {
            s.lock = !s.lock;
            *lock = s.lock;
        }

        // Advanced: a line with the title in the middle.
        let sep_y = c.top() + 102.5;
        let galley = ui
            .painter()
            .layout_no_wrap("Advanced".into(), font.clone(), pal.text);
        let tw = galley.size().x + 4.0 + 7.0;
        let tr = Rect::from_center_size(pos2(c.center().x, sep_y), vec2(tw + 8.0, 18.0));
        let line = Stroke::new(1.0, pal.border);
        ui.painter()
            .hline(c.left() + 8.0..=tr.left() - 2.0, sep_y, line);
        ui.painter()
            .hline(tr.right() + 2.0..=c.right() - 8.0, sep_y, line);
        let adv = ui.interact(tr, Id::new("image-size-advanced"), Sense::click());
        adv.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Advanced"));
        let tx = tr.left() + 4.0;
        ui.painter().galley(
            pos2(tx, sep_y - galley.size().y / 2.0),
            galley,
            if adv.hovered() { pal.accent } else { pal.text },
        );
        let ax = tx + tw - 3.5;
        let (tip, base) = if s.advanced { (-2.0, 2.0) } else { (2.0, -2.0) };
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                pos2(ax - 3.5, sep_y + base),
                pos2(ax + 3.5, sep_y + base),
                pos2(ax, sep_y + tip),
            ],
            pal.icon,
            Stroke::NONE,
        ));
        if adv.clicked() {
            s.advanced = !s.advanced;
        }

        let mut buttons_y = 120.0;
        if s.advanced {
            // Resolution and resampling need image DPI (Milestone 2).
            let planned = roadmap::PRINTING;
            label(ui, 89.0, 125.5, "Resolution:", pal.text_dim);
            let mut dpi = 72;
            number_field(
                ui,
                at(95.0, 116.0, 87.0, 20.0),
                Id::new("image-size-dpi"),
                &mut dpi,
                "dpi",
                72..=72,
                false,
            )
            .on_disabled_hover_text(planned.hover());
            label(ui, 134.0, 154.5, "Use resampling", pal.text_dim);
            let mut on = true;
            ui.scope_builder(
                egui::UiBuilder::new().max_rect(at(140.0, 145.0, 38.0, 20.0)),
                |ui| {
                    theme::toggle_switch(ui, &mut on, false).on_hover_text(planned.hover());
                },
            );
            buttons_y = 176.0;
        }
        // Enter applies from a number box (which has just given up the focus)
        // or from nowhere. In an open list, or on Units, Cancel or another
        // control, it belongs to that
        // (`enter_on_units_or_in_its_list_does_not_resize`).
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter))
            && !list_open
            && ui.memory(|m| m.focused().is_none());
        if dialog_button(ui, at(7.0, buttons_y, 84.0, 22.0), "Apply", true).clicked() || enter {
            let (w, h) = if s.percent {
                (fw * s.w as f32 / 100.0, fh * s.h as f32 / 100.0)
            } else {
                (s.w as f32, s.h as f32)
            };
            out = Some((w.round().max(1.0) as u32, h.round().max(1.0) as u32));
            close(ui.ctx());
        }
        if dialog_button(ui, at(99.0, buttons_y, 83.0, 22.0), "Cancel", false).clicked() {
            close(ui.ctx());
        }
    });
    ctx.data_mut(|d| d.insert_temp(size_state_id(), s));
    out
}

/// Units: a light dropdown button with ▾ at the right.
fn units_button(ui: &mut Ui, r: Rect, text: &str) -> Response {
    let pal = Palette::get(ui.ctx());
    let resp = ui.interact(r, Id::new("image-size-units"), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, text));
    crate::dropdown::paint_field(ui, &resp);
    ui.painter().text(
        pos2(r.left() + 8.0, r.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(12.0),
        pal.text,
    );
    resp
}

/// The aspect-ratio lock between Width and Height, with the bracket lines
/// that join it to their labels: a blue tile with a white padlock when on,
/// a bordered one with an open padlock when off.
fn lock_button(ui: &mut Ui, c: Rect, on: bool) -> Response {
    let pal = Palette::get(ui.ctx());
    let tile = Rect::from_min_size(c.min + vec2(27.0, 52.0), vec2(16.0, 16.0));
    let resp = ui.interact(tile.expand(2.0), Id::new("image-size-lock"), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, "Keep aspect ratio")
    });
    let resp = resp.on_hover_text("Keep aspect ratio");
    let p = ui.painter();
    // Brackets: up to Width's label, down to Height's.
    let x = tile.left() + 6.5;
    let line = Stroke::new(1.0, if on { pal.icon } else { pal.border });
    let font = FontId::proportional(12.0);
    let label_left = |text: &str| {
        c.left() + 89.0
            - p.layout_no_wrap(text.into(), font.clone(), pal.text)
                .size()
                .x
            - 2.0
    };
    let (yw, yh) = (c.top() + 45.5, c.top() + 73.5);
    p.line_segment([pos2(x, tile.top()), pos2(x, yw)], line);
    p.line_segment([pos2(x, yw), pos2(label_left("Width:"), yw)], line);
    p.line_segment([pos2(x, tile.bottom()), pos2(x, yh)], line);
    p.line_segment([pos2(x, yh), pos2(label_left("Height:"), yh)], line);
    let (fill, ink) = if on {
        (pal.accent, pal.on_accent)
    } else {
        (props::field_bg(ui), pal.icon)
    };
    p.rect(
        tile,
        3,
        fill,
        if on {
            Stroke::NONE
        } else {
            Stroke::new(1.0, pal.border)
        },
        egui::StrokeKind::Inside,
    );
    // Padlock: a body and a shackle (open: lifted to the right).
    let body = Rect::from_min_size(tile.min + vec2(4.0, 7.5), vec2(8.0, 6.0));
    p.rect_filled(body, 1, ink);
    let sx = if on { 0.0 } else { 2.5 };
    let shackle = Stroke::new(1.5, ink);
    let (l, r) = (body.left() + 1.75 + sx, body.right() - 1.75 + sx);
    let top = tile.top() + 3.0;
    p.line_segment([pos2(l, body.top()), pos2(l, top + 2.0)], shackle);
    p.line_segment(
        [
            pos2(r, if on { body.top() } else { top + 4.0 }),
            pos2(r, top + 2.0),
        ],
        shackle,
    );
    p.add(egui::Shape::line(
        (0..=8)
            .map(|i| {
                let a = std::f32::consts::PI * (1.0 + i as f32 / 8.0);
                pos2(
                    (l + r) / 2.0 + a.cos() * (r - l) / 2.0,
                    top + 2.0 + a.sin() * 2.0,
                )
            })
            .collect(),
        shackle,
    ));
    resp
}
