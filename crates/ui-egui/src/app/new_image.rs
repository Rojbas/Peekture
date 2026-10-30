//! File ▸ New Image…: a small window of its own (the system's title bar and
//! close button), modal: the main window is dimmed and takes no input until
//! it is closed or the image is created. Laid out like the reference app's dialog
//! (measured at 100 %): right-aligned labels before 60 px fields, a Canvas
//! colour button, and Create / Cancel under a line.

use crate::editor::props;
use crate::theme::Palette;
use egui::{Align, Align2, Color32, FontId, Frame, Rect, Sense, Stroke, Ui, pos2, vec2};

/// The reference app's dialog is 278 px wide.
const WIDTH: f32 = 278.0;
/// Labels end here; the fields start 6 px after them.
const LABEL_RIGHT: f32 = 137.0;
const FIELD_LEFT: f32 = 143.0;
const FIELD: egui::Vec2 = egui::Vec2::new(60.0, 20.0);
const FOOTER_HEIGHT: f32 = 46.0;
const BUTTON: egui::Vec2 = egui::Vec2::new(83.0, 24.0);
pub const MAX_SIDE: u32 = 20000;

/// What the person chose.
pub enum Outcome {
    Create,
    Cancel,
}

/// The window's body height: the rows, then the footer.
const HEIGHT: f32 = 19.0 + 20.0 + 8.0 + 20.0 + 3.0 + 28.0 + 18.0 + FOOTER_HEIGHT;

/// Whether the New Image window is a modal dialog of the main window yet.
fn attached_id() -> egui::Id {
    egui::Id::new("snapcraft-new-image-attached")
}

/// Shows the New Image window, centred on the main window and modal, as a
/// Windows dialog is: the main window (`owner`, its raw handle) takes no
/// input, and a click on it makes Windows flash the dialog. Elsewhere, and
/// until the dialog is attached, a dim backdrop blocks the main window and
/// a click on it brings the window back to the front.
pub fn window(
    ctx: &egui::Context,
    owner: Option<isize>,
    w: &mut u32,
    h: &mut u32,
    color: &mut Color32,
) -> Option<Outcome> {
    let id = egui::ViewportId::from_hash_of("snapcraft-new-image");
    let embedded = ctx.embed_viewports();
    let mut attached = ctx.data(|d| d.get_temp::<bool>(attached_id()).unwrap_or(false));
    if !embedded
        && !attached
        && let Some(owner) = owner
        && snapcraft_capture::make_modal(owner, "New Image")
    {
        attached = true;
        ctx.data_mut(|d| d.insert_temp(attached_id(), true));
    }
    // Drawn inside the main window (tests, offscreen snapshots) the window
    // would sit under the backdrop, so there is none then.
    if !embedded && !attached {
        egui::Modal::new(egui::Id::new("snapcraft-new-image-blocker"))
            .frame(Frame::NONE)
            .show(ctx, |_| {});
        if ctx.input(|i| i.pointer.any_pressed()) {
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::Focus);
        }
    }
    let mut builder = egui::ViewportBuilder::default()
        .with_title("New Image")
        .with_inner_size([WIDTH, HEIGHT])
        .with_resizable(false)
        .with_minimize_button(false)
        .with_maximize_button(false);
    // Centred on the main window (attaching centres it exactly, frame included).
    if let Some(main) = ctx.input(|i| i.viewport().outer_rect) {
        builder = builder.with_position(main.center() - vec2(WIDTH, HEIGHT) / 2.0);
    }
    let mut outcome = None;
    ctx.show_viewport_immediate(id, builder, |ui, _| {
        if ui
            .ctx()
            .input(|i| i.viewport().close_requested() || i.key_pressed(egui::Key::Escape))
        {
            outcome = Some(Outcome::Cancel);
        }
        let pal = Palette::get(ui.ctx());
        egui::CentralPanel::default()
            .frame(Frame::new().fill(pal.header))
            .show(ui, |ui| {
                if let Some(o) = show(ui, w, h, color) {
                    outcome = Some(o);
                }
            });
    });
    if outcome.is_some() {
        release(ctx, owner);
    }
    outcome
}

/// Gives the main window its input back once New Image is closed (also
/// when the dialog is replaced or dropped without an outcome).
pub fn release(ctx: &egui::Context, owner: Option<isize>) {
    if ctx.data(|d| d.get_temp::<bool>(attached_id()).unwrap_or(false)) {
        ctx.data_mut(|d| d.remove::<bool>(attached_id()));
        if let Some(owner) = owner {
            snapcraft_capture::end_modal(owner);
        }
    }
}

fn show(ui: &mut Ui, w: &mut u32, h: &mut u32, color: &mut Color32) -> Option<Outcome> {
    let pal = Palette::get(ui.ctx());
    let mut outcome = None;
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    ui.set_width(WIDTH);
    let left = ui.max_rect().left();

    // Width and Height, then Canvas: rows centred 29, 57 and 83 px under the bar.
    ui.add_space(19.0);
    size_row(ui, left, "Width:", w);
    ui.add_space(8.0);
    size_row(ui, left, "Height:", h);
    ui.add_space(3.0);
    let row = ui.allocate_exact_size(vec2(WIDTH, 28.0), Sense::hover()).0;
    label(ui, row, "Canvas:");
    let mut doc_color = {
        let [r, g, b, a] = color.to_srgba_unmultiplied();
        snapcraft_doc::Color::rgba(r, g, b, a)
    };
    let button = Rect::from_min_size(pos2(left + FIELD_LEFT, row.top()), vec2(60.0, 28.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(button), |ui| {
        props::color_button_large(ui, "new-image-canvas", &mut doc_color, true);
    });
    let [r, g, b, a] = doc_color.to_array();
    *color = Color32::from_rgba_unmultiplied(r, g, b, a);
    ui.add_space(18.0);

    // Footer: a line, then Create and Cancel at the right.
    let (foot, _) = ui.allocate_exact_size(vec2(WIDTH, FOOTER_HEIGHT), Sense::hover());
    ui.painter().hline(
        foot.x_range(),
        foot.top() + 0.5,
        Stroke::new(1.0, pal.border),
    );
    let cancel = Rect::from_min_size(
        pos2(foot.right() - 9.0 - (BUTTON.x + 1.0), foot.top() + 11.0),
        vec2(BUTTON.x + 1.0, BUTTON.y),
    );
    let create = Rect::from_min_size(pos2(cancel.left() - 8.0 - BUTTON.x, cancel.top()), BUTTON);
    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
    if dialog_button(ui, create, "Create", true).clicked() || enter {
        outcome = Some(Outcome::Create);
    }
    if dialog_button(ui, cancel, "Cancel", false).clicked() {
        outcome = Some(Outcome::Cancel);
    }
    outcome
}

/// A right-aligned label ending at [`LABEL_RIGHT`], centred on `row`.
fn label(ui: &Ui, row: Rect, text: &str) {
    let pal = Palette::get(ui.ctx());
    ui.painter().text(
        pos2(row.left() + LABEL_RIGHT, row.center().y),
        Align2::RIGHT_CENTER,
        text,
        FontId::proportional(12.0),
        pal.text,
    );
}

/// "Width: [ 300px]": the number right-aligned, "px" inside the box.
fn size_row(ui: &mut Ui, left: f32, text: &str, value: &mut u32) {
    let row = ui
        .allocate_exact_size(vec2(WIDTH, FIELD.y), Sense::hover())
        .0;
    label(ui, row, text);
    let field = Rect::from_min_size(pos2(left + FIELD_LEFT, row.top()), FIELD);
    let id = ui.id().with(("new-image-size", text));
    number_field(ui, field, id, value, "px", 1..=MAX_SIDE, true);
}

/// A white number box, the number right-aligned and `unit` inside it, as
/// The reference app draws them; `value` changes as soon as the text is a number in
/// `range`. Returns the text edit's response.
pub fn number_field(
    ui: &mut Ui,
    field: Rect,
    id: egui::Id,
    value: &mut u32,
    unit: &str,
    range: std::ops::RangeInclusive<u32>,
    enabled: bool,
) -> egui::Response {
    let pal = Palette::get(ui.ctx());
    let ink = if enabled { pal.text } else { pal.text_dim };
    // White with a darker border in the light theme, like the reference app.
    let (field_fill, field_border) = if ui.visuals().dark_mode {
        (props::field_bg(ui), pal.border)
    } else {
        (Color32::WHITE, Color32::from_rgb(163, 169, 170))
    };
    ui.painter().rect(
        field,
        2,
        field_fill,
        Stroke::new(1.0, field_border),
        egui::StrokeKind::Inside,
    );
    let font = FontId::proportional(12.0);
    let unit_w = ui
        .painter()
        .layout_no_wrap(unit.into(), font.clone(), pal.text_dim)
        .size()
        .x;
    ui.painter().text(
        pos2(field.right() - 4.0, field.center().y),
        Align2::RIGHT_CENTER,
        unit,
        font.clone(),
        ink,
    );
    // The text being typed lives in temporary data until it is a valid number.
    let mut buf = ui
        .data(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| value.to_string());
    let area = Rect::from_min_max(
        field.min + vec2(3.0, 0.0),
        pos2(field.right() - 5.0 - unit_w, field.bottom()),
    );
    let edit = ui
        .add_enabled_ui(enabled, |ui| {
            ui.put(
                area,
                egui::TextEdit::singleline(&mut buf)
                    .id(id.with("edit"))
                    .frame(Frame::NONE)
                    .horizontal_align(Align::RIGHT)
                    .vertical_align(Align::Center)
                    .font(font)
                    .text_color(ink)
                    .char_limit(5),
            )
        })
        .inner;
    if edit.changed() {
        buf.retain(|c| c.is_ascii_digit());
        if let Ok(v) = buf.parse::<u32>()
            && range.contains(&v)
        {
            *value = v;
        }
    }
    if edit.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, buf));
    } else {
        // Left with junk or nothing: it shows the value in use again.
        ui.data_mut(|d| d.remove::<String>(id));
    }
    edit
}

/// The reference app's dialog buttons: the default one blue with white text, the
/// other off-white with a border; both with a soft shadow.
pub fn dialog_button(ui: &mut Ui, r: Rect, text: &str, primary: bool) -> egui::Response {
    let pal = Palette::get(ui.ctx());
    let resp = ui.interact(r, ui.id().with(("new-image-button", text)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
    let p = ui.painter();
    p.add(
        egui::epaint::Shadow {
            offset: [0, 1],
            blur: 6,
            spread: 0,
            color: Color32::from_black_alpha(35),
        }
        .as_shape(r, 4),
    );
    let (fill, ink, border) = if primary {
        let fill = if resp.hovered() {
            pal.accent.gamma_multiply(0.9)
        } else {
            pal.accent
        };
        (fill, pal.on_accent, Stroke::NONE)
    } else {
        let fill = if resp.hovered() {
            pal.hover
        } else {
            props::field_bg(ui)
        };
        (fill, pal.text, Stroke::new(1.0, pal.border))
    };
    p.rect(r, 4, fill, border, egui::StrokeKind::Inside);
    p.text(
        r.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(13.0),
        ink,
    );
    resp
}
