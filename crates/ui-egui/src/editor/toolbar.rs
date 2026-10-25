//! The Editor's top toolbar: Capture button, view switch, tool strip,
//! "More" overflow and the Copy All / Share buttons.

use super::Editor;
use super::canvas::select_tool;
use crate::icons::{self, Icon};
use crate::settings::Settings;
use crate::theme::Palette;
use egui::{Align, Align2, Color32, FontId, Layout, Response, Sense, Stroke, Ui, vec2};
use snapcraft_engine::Tool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainView {
    Library,
    Editor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarAction {
    Capture,
    NewImage,
    NewFromClipboard,
    Undo,
    Redo,
    CopyAll,
    ShareFile,
    ShareClipboard,
    ShareLibraryFolder,
    CustomizeToolbar,
}

const SHARE_WIDTH: f32 = 84.0;
const COPY_ALL_WIDTH: f32 = 76.0;
const RIGHT_MARGIN: f32 = 6.0;
/// Room kept free at the right edge for Copy All and Share, with a gap
/// between them and the tool strip.
const RIGHT_BUTTONS_WIDTH: f32 = RIGHT_MARGIN + SHARE_WIDTH + COPY_ALL_WIDTH + 16.0;

/// A flat "icon + label" button for the status bar.
pub fn bar_button(ui: &mut Ui, icon: Icon, label: &str, enabled: bool) -> Response {
    bar_button_ex(ui, icon, label, enabled, true)
}

/// [`bar_button`] with only its icon when `show_label` is off (narrow windows);
/// the label stays its accessible name.
pub fn bar_button_ex(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    enabled: bool,
    show_label: bool,
) -> Response {
    let pal = Palette::get(ui.ctx());
    let font = FontId::proportional(13.0);
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), pal.text)
        .size()
        .x;
    let size = if show_label {
        vec2(8.0 + 16.0 + 6.0 + text_w + 8.0, 28.0)
    } else {
        vec2(32.0, 28.0)
    };
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let color = if enabled {
        pal.text
    } else {
        pal.text_dim.gamma_multiply(0.7)
    };
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 4, pal.hover);
    }
    let icon_rect =
        egui::Rect::from_center_size(rect.left_center() + vec2(16.0, 0.0), vec2(16.0, 16.0));
    icons::paint(ui.painter(), icon_rect, icon, color);
    if show_label {
        ui.painter().text(
            rect.left_center() + vec2(30.0, 0.0),
            Align2::LEFT_CENTER,
            label,
            font,
            color,
        );
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    resp
}

/// One half of a two-way switch (Effects | Properties): white when chosen.
pub fn segment_button(ui: &mut Ui, icon: Icon, label: &str, selected: bool) -> Response {
    let pal = Palette::get(ui.ctx());
    let font = FontId::proportional(13.0);
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), pal.text)
        .size()
        .x;
    let size = vec2(10.0 + 16.0 + 6.0 + text_w + 12.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    // The reference app's way: the selected one is a raised white button (border and a
    // soft shadow), the other one flat until hovered.
    if selected {
        let shadow = egui::epaint::Shadow {
            offset: [0, 1],
            blur: 3,
            spread: 0,
            color: Color32::from_black_alpha(40),
        };
        ui.painter().add(shadow.as_shape(rect, 3));
        ui.painter().rect(
            rect,
            3,
            ui.visuals().extreme_bg_color,
            Stroke::new(1.0, pal.border),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 3, pal.hover);
    }
    let icon_rect =
        egui::Rect::from_center_size(rect.left_center() + vec2(18.0, 0.0), vec2(16.0, 16.0));
    icons::paint(ui.painter(), icon_rect, icon, pal.icon);
    ui.painter().text(
        rect.left_center() + vec2(32.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        font,
        pal.text,
    );
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label)
    });
    resp
}

/// How many tools (button widths `widths`, in order) fit into `room`,
/// keeping `reserve` free for More and whatever follows it.
fn visible_tools(room: f32, widths: &[f32], reserve: f32) -> usize {
    let mut used = reserve;
    widths
        .iter()
        .take_while(|w| {
            used += **w;
            used <= room
        })
        .count()
}

/// A big icon-over-label button with a fixed size (Capture Window tabs).
pub fn big_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    selected: bool,
    enabled: bool,
    show_label: bool,
) -> Response {
    let pal = Palette::get(ui.ctx());
    let size = if show_label {
        vec2(56.0, 54.0)
    } else {
        vec2(40.0, 40.0)
    };
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    // Custom-painted, so name it for screen readers and UI snapshots.
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, 4, pal.selected);
    } else if resp.hovered() && enabled {
        p.rect_filled(rect, 4, pal.hover);
    }
    let color = if !enabled {
        pal.text_dim.gamma_multiply(0.6)
    } else if selected {
        pal.accent
    } else {
        pal.icon
    };
    let icon_rect = if show_label {
        egui::Rect::from_center_size(rect.center_top() + vec2(0.0, 18.0), vec2(24.0, 24.0))
    } else {
        egui::Rect::from_center_size(rect.center(), vec2(24.0, 24.0))
    };
    icons::paint(p, icon_rect, icon, color);
    if show_label {
        p.text(
            rect.center_bottom() - vec2(0.0, 9.0),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.0),
            if enabled { pal.text } else { pal.text_dim },
        );
    }
    resp
}

/// Two kinds of toolbar buttons, like the reference app's: the larger ones at the left
/// (Editor, Library, Capture, …) and the compact tool buttons.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Main,
    Tool,
}

impl Kind {
    fn font(self) -> FontId {
        match self {
            Kind::Main => FontId::proportional(14.0),
            Kind::Tool => FontId::proportional(12.0),
        }
    }
    fn icon(self) -> f32 {
        match self {
            Kind::Main => 20.0,
            Kind::Tool => 24.0,
        }
    }
}

const BUTTON_HEIGHT: f32 = 56.0;
/// Tool buttons hang lower than the main ones, like the reference app's: their hover
/// and selection tile starts this far below the top.
const TOOL_TILE_TOP: f32 = 8.0;
/// Room between the tools and More, as in the reference app.
const MORE_GAP: f32 = 14.0;

/// Width of a toolbar button: its label (or icon) plus padding. The tool
/// strip's buttons all share the width of the widest of them.
fn button_width(ui: &Ui, kind: Kind, label: &str, show_label: bool) -> f32 {
    if !show_label {
        return 36.0;
    }
    if kind == Kind::Tool
        && let Some(w) = ui.data(|d| d.get_temp::<f32>(tool_width_id()))
    {
        return w;
    }
    natural_width(ui, kind, label)
}

fn tool_width_id() -> egui::Id {
    egui::Id::new("snapcraft-tool-strip-width")
}

/// A button just wide enough for its label.
fn natural_width(ui: &Ui, kind: Kind, label: &str) -> f32 {
    let w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), kind.font(), egui::Color32::BLACK)
        .size()
        .x;
    (w + if kind == Kind::Main { 16.0 } else { 8.0 }).max(40.0)
}

/// A toolbar button as wide as its label: icon above, label below. The
/// selected one is grey with an accent line along its bottom.
fn toolbar_button(
    ui: &mut Ui,
    kind: Kind,
    icon: Icon,
    label: &str,
    selected: bool,
    enabled: bool,
    show_label: bool,
) -> Response {
    let pal = Palette::get(ui.ctx());
    let w = button_width(ui, kind, label, show_label);
    let h = if show_label { BUTTON_HEIGHT } else { 36.0 };
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let p = ui.painter();
    let tile = if kind == Kind::Tool && show_label {
        egui::Rect::from_min_max(rect.min + vec2(0.0, TOOL_TILE_TOP), rect.max)
    } else {
        rect
    };
    if selected {
        p.rect_filled(tile, 0, pal.selected);
        if kind == Kind::Tool {
            p.line_segment(
                [rect.left_bottom(), rect.right_bottom()],
                egui::Stroke::new(2.0, pal.accent),
            );
        }
    } else if resp.hovered() && enabled {
        p.rect_filled(tile, 0, pal.hover);
    }
    let color = if !enabled {
        pal.text_dim.gamma_multiply(0.6)
    } else if selected && kind == Kind::Tool {
        pal.accent
    } else {
        pal.icon
    };
    let s = kind.icon();
    let icon_rect = if show_label {
        let top = if kind == Kind::Main { 9.0 } else { 17.0 };
        egui::Rect::from_min_size(
            egui::pos2(rect.center().x - s / 2.0, rect.top() + top),
            vec2(s, s),
        )
    } else {
        egui::Rect::from_center_size(rect.center(), vec2(s, s))
    };
    icons::paint_weight(p, icon_rect, icon, color, 1.3);
    if show_label {
        let text = if !enabled {
            pal.text_dim
        } else if selected && kind == Kind::Tool {
            pal.accent
        } else {
            pal.text
        };
        let y = if kind == Kind::Main { 41.0 } else { 49.0 };
        p.text(
            egui::pos2(rect.center().x, rect.top() + y),
            Align2::CENTER_CENTER,
            label,
            kind.font(),
            text,
        );
    }
    resp
}

/// "More" with a small ▾ under its label, like the reference app's.
fn more_button(ui: &mut Ui, selected: bool, enabled: bool) -> Response {
    let pal = Palette::get(ui.ctx());
    let w = button_width(ui, Kind::Tool, "More", true).max(40.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, BUTTON_HEIGHT), sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, "More"));
    let p = ui.painter();
    let tile = egui::Rect::from_min_max(rect.min + vec2(0.0, TOOL_TILE_TOP), rect.max);
    if selected {
        p.rect_filled(tile, 0, pal.selected);
        p.line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            egui::Stroke::new(2.0, pal.accent),
        );
    } else if resp.hovered() && enabled {
        p.rect_filled(tile, 0, pal.hover);
    }
    let color = if enabled { pal.text } else { pal.text_dim };
    p.text(
        egui::pos2(rect.center().x, rect.top() + 29.0),
        Align2::CENTER_CENTER,
        "More",
        Kind::Tool.font(),
        color,
    );
    let c = egui::pos2(rect.center().x, rect.top() + 40.0);
    p.add(egui::Shape::convex_polygon(
        vec![
            c + vec2(-3.5, -2.0),
            c + vec2(3.5, -2.0),
            c + vec2(0.0, 2.0),
        ],
        color,
        egui::Stroke::NONE,
    ));
    resp
}

pub fn show(
    ui: &mut Ui,
    ed: &mut Editor,
    settings: &mut Settings,
    view: &mut MainView,
) -> Option<ToolbarAction> {
    let pal = Palette::get(ui.ctx());
    let mut action = None;
    let labels = settings.show_tool_labels;
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        // Editor and Library: the two views.
        for (v, icon, name, tip) in [
            (MainView::Editor, Icon::Edit, "Editor", "Editor"),
            (
                MainView::Library,
                Icon::Library,
                "Library",
                "Library — browse all your captures",
            ),
        ] {
            if toolbar_button(ui, Kind::Main, icon, name, *view == v, true, labels)
                .on_hover_text(tip)
                .clicked()
            {
                *view = v;
            }
        }
        let assets = crate::roadmap::TEMPLATES;
        toolbar_button(ui, Kind::Main, Icon::Assets, "Assets", false, false, labels)
            .on_disabled_hover_text(assets.hover());
        if toolbar_button(
            ui,
            Kind::Main,
            Icon::Capture,
            "Capture",
            false,
            true,
            labels,
        )
        .on_hover_text(format!("New capture ({})", settings.capture_hotkey))
        .clicked()
        {
            action = Some(ToolbarAction::Capture);
        }
        let create = toolbar_button(ui, Kind::Main, Icon::Create, "Create", false, true, labels)
            .on_hover_text("New image");
        egui::Popup::menu(&create).show(|ui| {
            ui.set_min_width(230.0);
            if ui
                .add(crate::theme::menu_item("New Image…\tCtrl+N"))
                .clicked()
            {
                action = Some(ToolbarAction::NewImage);
            }
            if ui
                .add(crate::theme::menu_item("New from Clipboard\tCtrl+Shift+N"))
                .clicked()
            {
                action = Some(ToolbarAction::NewFromClipboard);
            }
            crate::roadmap::TEMPLATES.menu_item(ui, "Image from Template…", "Ctrl+Alt+T");
        });

        let editing = *view == MainView::Editor && ed.active.is_some();
        let (can_undo, can_redo) = ed.tab().map_or((false, false), |t| {
            (t.history.can_undo(), t.history.can_redo())
        });
        // The strip (Favorites, tools, More, Undo, Redo) sits between the
        // left buttons and Copy All / Share, centered where there is room.
        // Tools that do not fit move into More.
        // All of them as wide as the widest label among them.
        let uniform = if labels {
            settings
                .toolbar
                .iter()
                .map(|t| t.name())
                .chain(["Favorites", "More", "Undo", "Redo"])
                .map(|l| natural_width(ui, Kind::Tool, l))
                .fold(40.0, f32::max)
        } else {
            36.0
        };
        ui.data_mut(|d| d.insert_temp(tool_width_id(), uniform));
        let widths = vec![uniform; settings.toolbar.len()];
        let fixed = 4.0 * uniform + MORE_GAP + 12.0;
        let cur = ui.cursor().min.x + 12.0;
        let limit = ui.max_rect().right() - RIGHT_BUTTONS_WIDTH;
        let visible = visible_tools(limit - cur, &widths, fixed);
        let shown: Vec<Tool> = settings.toolbar.iter().copied().take(visible).collect();
        let strip_w = widths[..visible].iter().sum::<f32>() + fixed;
        let start = (ui.max_rect().center().x - strip_w / 2.0)
            .min(limit - strip_w)
            .max(cur);
        ui.add_space(start - ui.cursor().min.x);
        let favorites = crate::roadmap::TEMPLATES;
        toolbar_button(
            ui,
            Kind::Tool,
            Icon::Favorites,
            "Favorites",
            false,
            false,
            labels,
        )
        .on_disabled_hover_text(favorites.hover());
        for t in shown.iter().copied() {
            let tip = match t.shortcut() {
                Some(c) => format!("{} ({c}) — {}", t.name(), t.description()),
                None => format!("{} — {}", t.name(), t.description()),
            };
            if toolbar_button(
                ui,
                Kind::Tool,
                Icon::Tool(t),
                t.name(),
                ed.tool == t && editing,
                editing && t.implemented(),
                labels,
            )
            .on_hover_text(tip)
            .clicked()
            {
                select_tool(ed, t);
            }
        }
        ui.add_space(MORE_GAP);
        // More ▾: the other tools, each with its icon.
        let more_selected = editing && !shown.contains(&ed.tool);
        let more = more_button(ui, more_selected, editing).on_hover_text("More tools");
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(190.0);
            let hidden = settings.toolbar.iter().skip(shown.len());
            let rest = Tool::ALL.iter().filter(|t| !settings.toolbar.contains(t));
            for t in hidden.chain(rest) {
                if more_item(ui, *t, ed.tool == *t).clicked() {
                    select_tool(ed, *t);
                }
            }
            ui.separator();
            if ui.button("Customize Toolbar…").clicked() {
                action = Some(ToolbarAction::CustomizeToolbar);
            }
        });
        if toolbar_button(
            ui,
            Kind::Tool,
            Icon::Undo,
            "Undo",
            false,
            editing && can_undo,
            labels,
        )
        .on_hover_text("Undo (Ctrl+Z)")
        .clicked()
        {
            action = Some(ToolbarAction::Undo);
        }
        if toolbar_button(
            ui,
            Kind::Tool,
            Icon::Redo,
            "Redo",
            false,
            editing && can_redo,
            labels,
        )
        .on_hover_text("Redo (Ctrl+Y)")
        .clicked()
        {
            action = Some(ToolbarAction::Redo);
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_space(RIGHT_MARGIN);
            let share = egui::Button::new(
                egui::RichText::new("Share    ")
                    .color(pal.on_accent)
                    .strong(),
            )
            .fill(pal.accent)
            .corner_radius(2)
            .min_size(vec2(SHARE_WIDTH, 28.0));
            let sr = ui.add_enabled(ed.active.is_some(), share);
            // The menu arrow, drawn (the UI font has no "▾").
            let c = sr.rect.right_center() - vec2(14.0, 0.0);
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    c + vec2(-4.0, -2.0),
                    c + vec2(4.0, -2.0),
                    c + vec2(0.0, 3.0),
                ],
                pal.on_accent,
                egui::Stroke::NONE,
            ));
            egui::Popup::menu(&sr).show(|ui| {
                ui.set_min_width(190.0);
                if ui.button("Save to File…").clicked() {
                    action = Some(ToolbarAction::ShareFile);
                }
                if ui.button("Copy to Clipboard").clicked() {
                    action = Some(ToolbarAction::ShareClipboard);
                }
                if ui.button("Show in Library Folder").clicked() {
                    action = Some(ToolbarAction::ShareLibraryFolder);
                }
            });
            if copy_all_button(ui, ed.active.is_some())
                .on_hover_text("Copy the image with all annotations (Ctrl+Shift+C)")
                .clicked()
            {
                action = Some(ToolbarAction::CopyAll);
            }
        });
    });
    action
}

/// One row of the More menu: the tool's icon and name.
fn more_item(ui: &mut Ui, t: Tool, selected: bool) -> Response {
    let pal = Palette::get(ui.ctx());
    let planned = t.milestone().map(crate::roadmap::by_milestone);
    let label = planned.map_or_else(|| t.name().to_owned(), |p| p.label(t.name()));
    let enabled = t.implemented();
    let (rect, resp) = ui.allocate_exact_size(
        vec2(ui.available_width().max(180.0), 34.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &label));
    if selected {
        ui.painter().rect_filled(rect, 0, pal.selected);
    } else if resp.hovered() && enabled {
        ui.painter().rect_filled(rect, 0, pal.hover);
    }
    let color = if !enabled {
        pal.text_dim.gamma_multiply(0.7)
    } else if selected {
        pal.accent
    } else {
        pal.icon
    };
    let icon = egui::Rect::from_center_size(rect.left_center() + vec2(18.0, 0.0), vec2(20.0, 20.0));
    icons::paint(ui.painter(), icon, Icon::Tool(t), color);
    ui.painter().text(
        rect.left_center() + vec2(40.0, 0.0),
        Align2::LEFT_CENTER,
        &label,
        FontId::proportional(13.0),
        if enabled { pal.text } else { pal.text_dim },
    );
    match planned {
        Some(p) => resp.on_disabled_hover_text(p.hover()),
        None => resp.on_hover_text(t.description()),
    }
}

/// "Copy All": a flat icon + label button.
fn copy_all_button(ui: &mut Ui, enabled: bool) -> Response {
    let pal = Palette::get(ui.ctx());
    let font = FontId::proportional(13.0);
    let tw = ui
        .painter()
        .layout_no_wrap("Copy All".to_owned(), font.clone(), pal.text)
        .size()
        .x;
    let (rect, resp) = ui.allocate_exact_size(
        vec2(COPY_ALL_WIDTH.max(tw + 34.0), 28.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, "Copy All"));
    if resp.hovered() && enabled {
        ui.painter().rect_filled(rect, 2, pal.hover);
    }
    let color = if enabled { pal.text } else { pal.text_dim };
    let icon = egui::Rect::from_center_size(rect.left_center() + vec2(12.0, 0.0), vec2(16.0, 16.0));
    icons::paint(ui.painter(), icon, Icon::CopyAll, color);
    ui.painter().text(
        rect.left_center() + vec2(26.0, 0.0),
        Align2::LEFT_CENTER,
        "Copy All",
        font,
        color,
    );
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_that_do_not_fit_move_into_more() {
        let widths = [40.0, 30.0, 50.0];
        // Room for all three plus the reserved 60.
        assert_eq!(visible_tools(180.0, &widths, 60.0), 3);
        assert_eq!(visible_tools(179.0, &widths, 60.0), 2);
        assert_eq!(visible_tools(100.0, &widths, 60.0), 1);
        // The reserve (More, Undo, …) always keeps its room.
        assert_eq!(visible_tools(60.0, &widths, 60.0), 0);
        assert_eq!(visible_tools(-20.0, &widths, 60.0), 0);
    }
}
