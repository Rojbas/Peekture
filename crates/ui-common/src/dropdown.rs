//! Drop-downs: a field with the current choice and a ▾, and the list that
//! opens right under it, as wide as the field, with flat rows from edge to
//! edge. egui's own `ComboBox` is banned in `clippy.toml`.

use crate::theme::{Palette, field_colors};
use egui::containers::menu::{MenuState, SubMenu};
use egui::{
    Align2, Color32, FocusDirection, Id, InnerResponse, Key, LayerId, Modifiers, PointerButton,
    Popup, Pos2, Rect, Response, ScrollArea, Sense, Stroke, StrokeKind, Style, TextStyle,
    TextWrapMode, Ui, WidgetInfo, WidgetText, WidgetType, pos2, vec2,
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
                if let Some(row) = move_keys(ui, &resp, true) {
                    ui.scroll_to_rect(row, None);
                }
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
    room_beside(window, field, 9.0).clamp(ROW, MAX_HEIGHT)
}

/// The height free under `field` or, where that is no room for three rows,
/// over it, less `around`.
fn room_beside(window: Rect, field: Rect, around: f32) -> f32 {
    let under = window.bottom() - field.bottom() - around;
    let over = field.top() - window.top() - around;
    if under >= 3.0 * ROW {
        under
    } else {
        under.max(over)
    }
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

/// An accent edge round the row or the picture `resp` the keyboard is on.
pub fn focus_mark(ui: &Ui, rect: Rect, resp: &Response) {
    if resp.has_focus() {
        let edge = Stroke::new(1.0, Palette::get(ui.ctx()).accent);
        ui.painter().rect_stroke(rect, 0, edge, StrokeKind::Inside);
    }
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

/// The open list of a field or a button, from [`list`], [`picture_list`],
/// [`menu`] or [`context_menu`].
#[must_use = "call `show`"]
pub struct List {
    popup: Popup<'static>,
    field: Response,
    /// The field gets the focus back after a pick with the keyboard.
    focus_back: bool,
    /// Arrow up from the first row goes back to the field.
    up_to_field: bool,
    /// A list higher than the window has room for scrolls.
    scrolls: bool,
}

impl List {
    /// Show the list while it is open. Enter or Space on one of its rows
    /// closes it and puts the focus back on the field (after a [`menu`],
    /// nowhere): egui closes a list only for a click of the pointer
    /// (`enter_and_space_pick_a_row_and_close_the_list`,
    /// `enter_on_a_row_of_a_menu_closes_it`).
    pub fn show<R>(self, rows: impl FnOnce(&mut Ui) -> R) -> Option<InnerResponse<R>> {
        let Self {
            popup,
            field,
            focus_back,
            up_to_field,
            scrolls,
        } = self;
        // Less the menu's margins, its border and a little of its shadow.
        let window = field.ctx.content_rect();
        let height = scrolls.then(|| room_beside(window, field.rect, 20.0).max(ROW));
        popup.show(|ui| {
            let submenu = open_submenu(ui);
            let inner = match height {
                None => {
                    let inner = rows(ui);
                    move_keys(ui, &field, up_to_field);
                    inner
                }
                Some(height) => {
                    // An area is 400 points high at first.
                    ui.set_max_height(height);
                    // Without the pointer on it nothing told that there is more.
                    ui.spacing_mut().scroll.dormant_handle_opacity = 0.6;
                    let area = ScrollArea::vertical().max_height(height);
                    area.show(ui, |ui| {
                        let inner = rows(ui);
                        if let Some(row) = move_keys(ui, &field, up_to_field) {
                            ui.scroll_to_rect(row, None);
                        }
                        inner
                    })
                    .inner
                }
            };
            if picked_by_key(ui, submenu) {
                ui.close();
                // Else it goes with the row, on the next frame: a dialog that the
                // row opens now must not take the Enter for its own.
                if focus_back {
                    field.request_focus();
                }
            }
            inner
        })
    }

    /// Centred under the button.
    pub fn centered(mut self) -> Self {
        self.popup = self.popup.align(egui::RectAlign::BOTTOM);
        self
    }

    /// For a menu that may be higher than the window: it ran past the bottom
    /// edge (`the_more_menu_scrolls_in_a_low_window`).
    pub fn scrolling(mut self) -> Self {
        self.scrolls = true;
        self
    }
}

/// The keys that move the focus, for the open popup `ui` of `field`: call it
/// after the rows. Returns the row the focus came to.
pub fn move_keys(ui: &Ui, field: &Response, up_to_field: bool) -> Option<Rect> {
    let rows = rows(ui);
    let came =
        |(id, _): &&(Id, Rect)| ui.memory(|m| m.has_focus(*id) && !m.had_focus_last_frame(*id));
    tab_into(ui, field, &rows)
        .or_else(|| arrow_keys(ui, field, up_to_field, &rows))
        .or_else(|| rows.iter().find(came).map(|(_, rect)| *rect))
}

/// The controls of the open popup `ui`, its submenu included.
fn rows(ui: &Ui) -> Vec<(Id, Rect)> {
    let menu = ui.layer_id();
    let submenu = open_submenu(ui).map(|id| LayerId::new(menu.order, id));
    ui.ctx().viewport(|v| {
        let layers = std::iter::once(menu).chain(submenu);
        layers
            .flat_map(|l| v.this_pass.widgets.get_layer(l))
            .filter(|w| w.enabled && w.sense.senses_click() && w.sense.is_focusable())
            .map(|w| (w.id, w.rect))
            .collect()
    })
}

/// Tab goes to the first row, Shift+Tab to the last, when the focus is on
/// nothing in the popup: opened with the mouse, Tab went to the menu bar
/// (`tab_goes_into_a_popup_opened_with_the_mouse`). From `field` or a row
/// egui goes the right way itself.
fn tab_into(ui: &Ui, field: &Response, rows: &[(Id, Rect)]) -> Option<Rect> {
    let had = |id: Id| ui.memory(|m| m.had_focus_last_frame(id));
    if had(field.id) || rows.iter().any(|(id, _)| had(*id)) {
        return None;
    }
    let (next, back) = ui.input_mut(|i| {
        let back = i.consume_key(Modifiers::SHIFT, Key::Tab);
        (i.consume_key(Modifiers::NONE, Key::Tab), back)
    });
    let (id, row) = *match (next, back) {
        (true, _) => rows.first(),
        (_, true) => rows.last(),
        _ => None,
    }?;
    // Not where egui would go, or went.
    ui.memory_mut(|m| {
        m.move_focus(FocusDirection::None);
        m.request_focus(id);
    });
    ui.ctx().request_repaint();
    Some(row)
}

/// An arrow key goes from row to row of the open list `ui`, its submenu
/// included, and from the first row back to `field`; returns the new row. From
/// `field`, or from nothing (opened with the mouse), down is the first row and
/// up the last, wherever the list opened
/// (`arrow_down_goes_to_the_first_row_of_a_menu_over_its_button`). egui
/// goes to whatever is nearest, also to a field hidden under the list
/// (`arrow_keys_stay_in_the_open_list`). In a text box they move the cursor.
fn arrow_keys(ui: &Ui, field: &Response, up_to_field: bool, rows: &[(Id, Rect)]) -> Option<Rect> {
    if ui.ctx().text_edit_focused() {
        return None;
    }
    let focused = ui.memory(|m| m.focused()).unwrap_or(field.id);
    let from = if focused == field.id {
        field.rect
    } else {
        rows.iter().find(|(id, _)| *id == focused)?.1
    };
    let arrows = [
        (Key::ArrowUp, vec2(0.0, -1.0)),
        (Key::ArrowDown, vec2(0.0, 1.0)),
        (Key::ArrowLeft, vec2(-1.0, 0.0)),
        (Key::ArrowRight, vec2(1.0, 0.0)),
    ];
    let (key, way) = arrows
        .into_iter()
        .find(|(key, _)| ui.input_mut(|i| i.consume_key(Modifiers::NONE, *key)))?;
    // The way from `from` to `to`: along the arrow, and to its side.
    let steps = |to: Rect| {
        let d = to.center() - from.center();
        (d.dot(way), d.dot(way.rot90()).abs())
    };
    let nearest = rows
        .iter()
        .filter(|(id, rect)| {
            let (along, aside) = steps(*rect);
            *id != focused && along > 0.0 && aside <= along
        })
        .min_by(|a, b| {
            let far = |(along, aside): (f32, f32)| along + 2.0 * aside;
            far(steps(a.1)).total_cmp(&far(steps(b.1)))
        });
    let next = match key {
        Key::ArrowDown if focused == field.id => rows.first(),
        Key::ArrowUp if focused == field.id => rows.last(),
        _ => nearest,
    }
    .copied();
    // Not where egui would go.
    ui.memory_mut(|m| m.move_focus(FocusDirection::None));
    let (id, row) = next
        .or_else(|| (up_to_field && steps(field.rect).0 > 0.0).then_some((field.id, field.rect)))?;
    ui.memory_mut(|m| m.request_focus(id));
    // A consumed key asks for no frame.
    ui.ctx().request_repaint();
    Some(row)
}

fn open_submenu(ui: &Ui) -> Option<Id> {
    MenuState::from_ui(ui, |state, _| state.open_item)
}

/// Was a row of the list `ui` picked with the keyboard? Call it after the
/// rows, with the submenu open before them. The row of a submenu picks
/// nothing: the key just opened the submenu, or closed it, and the list
/// stays (`enter_on_a_submenu_keeps_the_list_open`).
fn picked_by_key(ui: &Ui, submenu_before: Option<Id>) -> bool {
    let Some((row, layer)) = key_click(ui) else {
        return false;
    };
    let menu = ui.layer_id();
    if layer != menu {
        // A row of the submenu picks as one of the menu does.
        return submenu_before.is_some_and(|id| layer == LayerId::new(menu.order, id));
    }
    let submenu = Some(SubMenu::id_from_widget_id(row));
    submenu != submenu_before && submenu != open_submenu(ui)
}

/// The control of the popup `ui` that Enter or Space just clicked. The field
/// has the focus when the key opened the popup: not a control of it.
pub fn clicked_by_key(ui: &Ui) -> Option<Id> {
    let (id, layer) = key_click(ui)?;
    (layer == ui.layer_id()).then_some(id)
}

/// The control that Enter or Space just clicked, and its layer.
fn key_click(ui: &Ui) -> Option<(Id, LayerId)> {
    let focused = ui.memory(|m| m.focused())?;
    let r = ui.ctx().read_response(focused)?;
    let clicked = r.clicked() && !r.clicked_by(PointerButton::Primary);
    clicked.then_some((focused, r.layer_id))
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
        focus_back: true,
        up_to_field: true,
        scrolls: false,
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
        focus_back: true,
        up_to_field: true,
        scrolls: false,
    }
}

/// The menu of a button, with egui's look. A row picked with the keyboard
/// leaves the focus nowhere: the keys are the canvas's again.
pub fn menu(button: &Response) -> List {
    List {
        popup: Popup::menu(button).sense(Sense::CLICK),
        field: button.clone(),
        focus_back: false,
        up_to_field: true,
        scrolls: false,
    }
}

/// A button of the menu bar with its menu; returns the button. egui's own
/// (`Ui::menu_button`) stays open after Enter on a row: only submenus use it.
pub fn menu_button(ui: &mut Ui, label: &str, rows: impl FnOnce(&mut Ui)) -> Response {
    let button = ui.button(label);
    menu(&button).show(rows);
    button
}

/// The menu a right-click on `on` opens, in place of egui's
/// (`Response::context_menu`), which stays open after Enter on a row
/// (`enter_on_a_row_of_a_context_menu_closes_it`).
pub fn context_menu(on: &Response, rows: impl FnOnce(&mut Ui)) {
    let menu = List {
        popup: Popup::context_menu(on).sense(Sense::CLICK),
        field: on.clone(),
        focus_back: false,
        // The canvas or a card: with the focus there, keys would not be the
        // canvas's once the menu is closed.
        up_to_field: false,
        scrolls: false,
    };
    menu.show(rows);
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
