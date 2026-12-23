//! Drop-downs: a field with the current choice and a ▾, and the list that
//! opens right under it, as wide as the field, with flat rows from edge to
//! edge. egui's own `ComboBox` is banned in `clippy.toml`.

use crate::theme::{Palette, field_colors};
use egui::containers::menu::{MenuState, SubMenu};
use egui::{
    Align2, Color32, Id, InnerResponse, PointerButton, Popup, Pos2, Rect, Response, ScrollArea,
    Sense, Stroke, StrokeKind, Style, TextStyle, TextWrapMode, Ui, WidgetInfo, WidgetText,
    WidgetType, pos2, vec2,
};

/// Height of a list's rows: six fit under the first field of the Capture
/// Window, which is low.
pub const ROW: f32 = 23.0;
/// A longer list scrolls, and so does one with less room ([`list_height`]).
const MAX_HEIGHT: f32 = 320.0;
/// Between the field's edge and its text.
const PADDING: f32 = 8.0;
/// The ▾ and the room round it, at the right end of the field.
const CARET: f32 = 20.0;

/// A drop-down showing `current`. `rows` fills the list: `selectable_value`,
/// buttons, separators and submenus all come out as its flat rows. `id`
/// tells the drop-downs of one `ui` apart.
pub fn dropdown(
    ui: &mut Ui,
    id: &str,
    current: &str,
    width: f32,
    rows: impl FnOnce(&mut Ui),
) -> Response {
    let id = ui.make_persistent_id(id);
    let size = vec2(width, ui.spacing().interact_size.y);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(rect, id, Sense::click());
    resp.widget_info(|| {
        let mut info = WidgetInfo::new(WidgetType::ComboBox);
        info.enabled = ui.is_enabled();
        info.current_text_value = Some(current.to_owned());
        info
    });
    paint_field(ui, &resp);
    let text = WidgetText::from(current).into_galley(
        ui,
        Some(TextWrapMode::Truncate),
        (width - PADDING - CARET).max(0.0),
        TextStyle::Button,
    );
    let cut = text.elided;
    let room = Rect::from_min_max(rect.min + vec2(PADDING, 0.0), rect.max);
    let at = Align2::LEFT_CENTER.align_size_within_rect(text.size(), room);
    ui.painter()
        .galley(at.min, text, Palette::get(ui.ctx()).text);

    let font = ui.style().override_font_id.clone();
    list(&resp).show(|ui| {
        ui.style_mut().override_font_id = font;
        ui.set_min_width(ui.available_width());
        ScrollArea::vertical()
            .max_height(list_height(ui.ctx().content_rect(), rect))
            .show(ui, |ui| {
                // A row longer than the field widens the list.
                ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
                rows(ui);
            });
    });
    // A long font name does not fit in the field.
    if cut {
        resp.on_hover_text(current)
    } else {
        resp
    }
}

/// How high the rows of `field`'s list may be to fit in `window` under the
/// field, or over it where under it is no room for three rows. Without this a list in the low
/// Capture Window covers its own field
/// (`the_lists_open_clear_of_their_fields_in_the_real_window`).
fn list_height(window: Rect, field: Rect) -> f32 {
    // The gap, and the list's margins and border.
    const AROUND: f32 = 9.0;
    let under = window.bottom() - field.bottom() - AROUND;
    let over = field.top() - window.top() - AROUND;
    let room = if under >= 3.0 * ROW {
        under
    } else {
        under.max(over)
    };
    room.clamp(ROW, MAX_HEIGHT)
}

/// The box of a closed drop-down and its ▾, over all of `resp`: like an
/// entry field, with an accent border while it is pointed at or open.
pub fn paint_field(ui: &Ui, resp: &Response) {
    let pal = Palette::get(ui.ctx());
    let (fill, border) = field_colors(ui);
    let open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(resp));
    let border = if open || resp.hovered() || resp.has_focus() {
        pal.accent
    } else {
        border
    };
    let p = ui.painter();
    p.rect(
        resp.rect,
        2,
        fill,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let right = resp.rect.right_center();
    caret(p, pos2(right.x - CARET / 2.0, right.y), pal.icon);
}

/// A small ▾ around `c`.
fn caret(p: &egui::Painter, c: Pos2, color: Color32) {
    p.add(egui::Shape::convex_polygon(
        vec![
            c + vec2(-4.0, -2.0),
            c + vec2(4.0, -2.0),
            c + vec2(0.0, 2.5),
        ],
        color,
        Stroke::NONE,
    ));
}

/// The open list of a field, from [`list`] or [`picture_list`].
#[must_use = "call `show`"]
pub struct List {
    popup: Popup<'static>,
    field: Response,
}

impl List {
    /// Show the list while it is open. Enter or Space on one of its rows
    /// closes it and puts the focus back on the field: egui closes a list
    /// only for a click of the pointer
    /// (`enter_and_space_pick_a_row_and_close_the_list`).
    pub fn show<R>(self, rows: impl FnOnce(&mut Ui) -> R) -> Option<InnerResponse<R>> {
        let Self { popup, field } = self;
        popup.show(|ui| {
            let submenu = open_submenu(ui);
            let inner = rows(ui);
            if picked_by_key(ui, submenu) {
                ui.close();
                field.request_focus();
            }
            inner
        })
    }
}

fn open_submenu(ui: &Ui) -> Option<Id> {
    MenuState::from_ui(ui, |state, _| state.open_item)
}

/// Was a row of the list `ui` picked with the keyboard? Call it after the
/// rows, with the submenu open before them. The row of a submenu picks
/// nothing: the key just opened the submenu, or closed it, and the list
/// stays (`enter_on_a_submenu_keeps_the_list_open`).
fn picked_by_key(ui: &Ui, submenu_before: Option<Id>) -> bool {
    let Some(focused) = ui.memory(|m| m.focused()) else {
        return false;
    };
    let submenu = Some(SubMenu::id_from_widget_id(focused));
    if submenu == submenu_before || submenu == open_submenu(ui) {
        return false;
    }
    // The field has the focus when the key opened the list: not a row of it.
    ui.ctx().read_response(focused).is_some_and(|row| {
        row.layer_id == ui.layer_id() && row.clicked() && !row.clicked_by(PointerButton::Primary)
    })
}

/// The list under `field`, opened and closed by clicking it.
pub fn list(field: &Response) -> List {
    let pal = Palette::get(&field.ctx);
    let popup = Popup::menu(field)
        // Not focusable, as egui's is: Tab goes from the field to the first row.
        .sense(Sense::CLICK)
        .width(field.rect.width())
        .gap(1.0)
        .style(move |s: &mut Style| {
            list_look(s, pal);
            s.spacing.menu_margin = egui::Margin::symmetric(0, 3);
            s.spacing.item_spacing.y = 0.0;
            s.spacing.interact_size.y = ROW;
            s.spacing.button_padding = vec2(PADDING, 0.0);
        });
    List {
        popup,
        field: field.clone(),
    }
}

/// The same for a choice of pictures, side by side.
pub fn picture_list(field: &Response) -> List {
    let pal = Palette::get(&field.ctx);
    let popup = Popup::menu(field)
        .sense(Sense::CLICK)
        .align(egui::RectAlign::BOTTOM)
        .gap(1.0)
        .style(move |s: &mut Style| {
            list_look(s, pal);
            s.spacing.menu_margin = egui::Margin::same(5);
        });
    List {
        popup,
        field: field.clone(),
    }
}

fn list_look(s: &mut Style, pal: Palette) {
    egui::containers::menu::menu_style(s);
    let v = &mut s.visuals;
    v.menu_corner_radius = 3.into();
    v.window_fill = pal.panel;
    v.window_stroke = Stroke::new(1.0, pal.border);
    v.popup_shadow = egui::epaint::Shadow {
        offset: [0, 2],
        blur: 6,
        spread: 0,
        color: Color32::from_black_alpha(if v.dark_mode { 90 } else { 30 }),
    };
    v.selection.bg_fill = pal.accent_soft;
    v.selection.stroke.color = pal.text;
    let w = &mut v.widgets;
    w.noninteractive.weak_bg_fill = Color32::TRANSPARENT;
    for row in [&mut w.hovered, &mut w.active, &mut w.open] {
        row.weak_bg_fill = pal.hover;
    }
    for row in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        row.corner_radius = 0.into();
        row.expansion = 0.0;
    }
    // The row the keyboard is on, also when it is the selected one.
    w.active.bg_stroke = Stroke::new(1.0, pal.accent);
}
