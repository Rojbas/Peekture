//! The Editor's top toolbar: Capture button, view switch, tool strip,
//! "More" overflow and the Copy All / Share buttons.

use super::Editor;
use super::canvas::select_tool;
use crate::icons::{self, Icon};
use crate::settings::Settings;
use crate::theme::Palette;
use egui::{Align, Align2, Color32, FontId, Layout, Response, Sense, Stroke, Ui, vec2};
use peekture_engine::Tool;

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

const SHARE_WIDTH: f32 = 105.0;
const COPY_ALL_WIDTH: f32 = 76.0;
/// The reference app's Share button ends 5 px from the window edge; the toolbar's frame
/// already keeps 8.
const RIGHT_MARGIN: f32 = -3.0;
/// Top of Copy All and Share, below the toolbar's content top (its frame
/// margin is 4 px): Share is 24 px tall and centred 45 px down.
const RIGHT_BUTTONS_TOP: f32 = 29.0;
/// Room kept free at the right edge for Copy All and Share, with a gap
/// between them and the tool strip.
const RIGHT_BUTTONS_WIDTH: f32 = RIGHT_MARGIN + SHARE_WIDTH + COPY_ALL_WIDTH + 15.0 + 12.0;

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
    let font = FontId::proportional(14.0);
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
    let size = vec2(32.0 + segment_text(ui, label) + 12.0, 28.0);
    let (_, rect) = ui.allocate_space(size);
    segment(ui, rect, Some(icon), label, selected)
}

/// The same in `rect`; without an icon the label is in its middle.
fn segment(
    ui: &mut Ui,
    rect: egui::Rect,
    icon: Option<Icon>,
    label: &str,
    selected: bool,
) -> Response {
    let pal = Palette::get(ui.ctx());
    let font = FontId::proportional(14.0);
    let resp = ui.interact(rect, ui.id().with(("segment", label)), Sense::click());
    // The reference app's way: the selected one is a raised white button (border and a
    // soft shadow), the other one a flat grey box.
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
    } else {
        let fill = if resp.hovered() {
            pal.hover
        } else {
            pal.button_flat
        };
        ui.painter().rect_filled(rect, 3, fill);
    }
    if let Some(icon) = icon {
        let at = rect.left_center() + vec2(18.0, 0.0);
        let icon_rect = egui::Rect::from_center_size(at, vec2(16.0, 16.0));
        icons::paint(ui.painter(), icon_rect, icon, pal.icon);
    }
    crate::dropdown::focus_mark(ui, rect, &resp);
    let (at, align) = if icon.is_some() {
        (rect.left_center() + vec2(32.0, 0.0), Align2::LEFT_CENTER)
    } else {
        (rect.center(), Align2::CENTER_CENTER)
    };
    ui.painter().text(at, align, label, font, pal.text);
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label)
    });
    resp
}

fn segment_text(ui: &Ui, label: &str) -> f32 {
    let font = FontId::proportional(14.0);
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    text.size().x
}

/// Two buttons like [`segment_button`], without icons, equally wide, on a bar as wide as
/// the panel: which of them is chosen, the second or the first. Each comes
/// with its hover text.
pub fn segment_pair(ui: &mut Ui, sides: [(&str, &str); 2], second: &mut bool) {
    const EDGE: f32 = 8.0;
    let pal = Palette::get(ui.ctx());
    let room = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(room, 28.0), Sense::hover());
    let bar = row.shrink2(vec2(EDGE, 0.0));
    ui.painter().rect_filled(bar, 3, pal.button_flat);
    let (left, right) = bar.split_left_right_at_fraction(0.5);
    for (is_second, at, (label, how)) in [(false, left, sides[0]), (true, right, sides[1])] {
        let button = segment(ui, at, None, label, *second == is_second);
        if button.on_hover_text(how).clicked() {
            *second = is_second;
        }
    }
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

/// Width of a toolbar button: its label (or icon) plus padding. Tools are
/// at least `TOOL_MIN_WIDTH` wide, so short labels sit 44 px apart as in
/// The reference app and a long one ("Favorites") gets a little more.
fn button_width(ui: &Ui, kind: Kind, label: &str, show_label: bool) -> f32 {
    if !show_label {
        return 36.0;
    }
    let w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), kind.font(), egui::Color32::BLACK)
        .size()
        .x;
    match kind {
        Kind::Main => (w + 16.0).max(40.0),
        Kind::Tool => (w + 6.0).max(TOOL_MIN_WIDTH),
    }
}

/// Narrowest tool button (the reference app's tools are 44 px apart).
const TOOL_MIN_WIDTH: f32 = 44.0;

/// Layer (and temporary data key holding its y) of the accent line along
/// the toolbar's bottom edge, drawn in app.rs.
pub const TOOLBAR_LINE: &str = "toolbar-line";

/// The reference app's selected (or hovered) tool tile reaches down to the toolbar's
/// accent line, and under the selected tool a 2 px light-blue bar takes the
/// place of the line.
fn tile_to_line(ui: &Ui, tile: egui::Rect, selected: bool) {
    let id = egui::Id::new(TOOLBAR_LINE);
    let Some(line) = ui.data(|d| d.get_temp::<f32>(id)) else {
        return;
    };
    if line <= tile.bottom() {
        return;
    }
    let pal = Palette::get(ui.ctx());
    // On the line's layer, so the bar covers the line.
    let p = ui
        .ctx()
        .layer_painter(egui::LayerId::new(egui::Order::Middle, id));
    let fill = if selected { pal.selected } else { pal.hover };
    let (l, r) = (tile.left(), tile.right());
    p.rect_filled(
        egui::Rect::from_x_y_ranges(l..=r, tile.bottom()..=line),
        0,
        fill,
    );
    if selected {
        p.rect_filled(
            egui::Rect::from_x_y_ranges(l..=r, line - 1.0..=line + 1.0),
            0,
            pal.tool_marker,
        );
    }
}

/// A toolbar button as wide as its label: icon above, label below. The
/// selected tool is a grey tile with its icon in the accent colour.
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
    } else if resp.hovered() && enabled {
        p.rect_filled(tile, 0, pal.hover);
    }
    if kind == Kind::Tool && show_label && (selected || (resp.hovered() && enabled)) {
        tile_to_line(ui, tile, selected);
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
    icons::paint_weight(p, icon_rect, icon, color, icons::BOLD);
    if show_label {
        let text = if enabled { pal.text } else { pal.text_dim };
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
    let w = button_width(ui, Kind::Tool, "More", true);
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
    } else if resp.hovered() && enabled {
        p.rect_filled(tile, 0, pal.hover);
    }
    if selected || (resp.hovered() && enabled) {
        tile_to_line(ui, tile, selected);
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
        crate::dropdown::menu(&create).show(|ui| {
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

        // The Library shows no canvas to draw on
        // (`the_library_shows_no_drawing_tools`).
        if *view == MainView::Editor {
            action = tool_strip(ui, ed, settings, labels).or(action);
        }

        // Copy All and Share sit low in the toolbar, as in the reference app: Share's
        // centre is 45 px below the toolbar's top.
        let row = egui::Rect::from_x_y_ranges(
            ui.max_rect().x_range(),
            ui.max_rect().top() + RIGHT_BUTTONS_TOP
                ..=ui.max_rect().top() + RIGHT_BUTTONS_TOP + 24.0,
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(row)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 15.0;
                ui.add_space(RIGHT_MARGIN);
                let sr = share_button(ui, ed.active.is_some());
                crate::dropdown::menu(&sr).show(|ui| {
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
                if copy_all_button(ui, ed.active.is_some(), ed.copied_at)
                    .on_hover_text("Copy the image with all annotations (Ctrl+Shift+C)")
                    .clicked()
                {
                    action = Some(ToolbarAction::CopyAll);
                }
            },
        );
    });
    action
}

/// Favorites, the tools, More, Undo and Redo, in the middle of the toolbar.
fn tool_strip(
    ui: &mut Ui,
    ed: &mut Editor,
    settings: &mut Settings,
    labels: bool,
) -> Option<ToolbarAction> {
    let mut action = None;
    let editing = ed.active.is_some();
    let (can_undo, can_redo) = ed.tab().map_or((false, false), |t| {
        let can_undo = t.history.can_undo() || ed.undoes_first().is_some();
        (can_undo, t.history.can_redo())
    });
    // The strip (Favorites, tools, More, Undo, Redo) sits between the
    // left buttons and Copy All / Share, centered where there is room.
    // Tools that do not fit move into More. The last tool used from
    // outside the toolbar follows its tools, as in the reference app.
    if editing && !settings.toolbar.contains(&ed.tool) && ed.tool.implemented() {
        settings.recent_tool = Some(ed.tool);
    }
    let recent = settings
        .recent_tool
        .filter(|t| !settings.toolbar.contains(t));
    let strip: Vec<Tool> = settings.toolbar.iter().copied().chain(recent).collect();
    let width = |l: &str| button_width(ui, Kind::Tool, l, labels);
    let widths: Vec<f32> = strip.iter().map(|t| width(t.name())).collect();
    let fixed = ["Favorites", "More", "Undo", "Redo"]
        .map(width)
        .iter()
        .sum::<f32>()
        + 12.0;
    let cur = ui.cursor().min.x + 12.0;
    let limit = ui.max_rect().right() - RIGHT_BUTTONS_WIDTH;
    let visible = visible_tools(limit - cur, &widths, fixed);
    let shown: Vec<Tool> = strip.iter().copied().take(visible).collect();
    let strip_w = widths.iter().take(visible).sum::<f32>() + fixed;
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
    // More ▾: the other tools, each with its icon.
    let more_selected = editing && !shown.contains(&ed.tool);
    let more = more_button(ui, more_selected, editing).on_hover_text("More tools");
    crate::dropdown::menu(&more).scrolling().show(|ui| {
        ui.set_min_width(190.0);
        // Toolbar tools that did not fit, then the others in a fixed
        // order (the last one used included, highlighted).
        let hidden = settings.toolbar.iter().filter(|t| !shown.contains(t));
        let rest = Tool::MORE_ORDER
            .iter()
            .filter(|t| !settings.toolbar.contains(t));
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
    action
}

const MORE_ITEM_WIDTH: f32 = 210.0;

/// One row of the More menu: the tool's icon and name.
fn more_item(ui: &mut Ui, t: Tool, selected: bool) -> Response {
    let pal = Palette::get(ui.ctx());
    let planned = t.milestone().map(crate::roadmap::by_milestone);
    let label = planned.map_or_else(|| t.name().to_owned(), |p| p.label(t.name()));
    let enabled = t.implemented();
    let (rect, resp) = ui.allocate_exact_size(
        // A fixed width: the menu would otherwise grow every frame.
        vec2(MORE_ITEM_WIDTH, 34.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &label));
    if selected {
        ui.painter().rect_filled(rect, 0, pal.selected);
    } else if (resp.hovered() || resp.has_focus()) && enabled {
        ui.painter().rect_filled(rect, 0, pal.hover);
    }
    crate::dropdown::focus_mark(ui, rect, &resp);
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

/// The reference app's Share button: accent fill, a bold label centred on the button
/// and a ▾ near its right edge.
fn share_button(ui: &mut Ui, enabled: bool) -> Response {
    let pal = Palette::get(ui.ctx());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(SHARE_WIDTH, 24.0), sense);
    // Named apart from the Share menu.
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, "Share ▾"));
    let p = ui.painter();
    let fill = if !enabled {
        pal.accent.gamma_multiply(0.5)
    } else if resp.hovered() {
        pal.accent.gamma_multiply(0.85)
    } else {
        pal.accent
    };
    p.rect_filled(rect, 2, fill);
    super::props::bold_text(
        p,
        rect.center(),
        Align2::CENTER_CENTER,
        "Share",
        14.0,
        pal.on_accent,
    );
    // The menu arrow, drawn (the UI font has no "▾").
    let c = rect.right_center() - vec2(11.0, 0.0);
    p.add(egui::Shape::convex_polygon(
        vec![
            c + vec2(-4.0, -2.0),
            c + vec2(4.0, -2.0),
            c + vec2(0.0, 3.0),
        ],
        pal.on_accent,
        egui::Stroke::NONE,
    ));
    resp
}

/// How long the Copy All button shows its tick after a copy.
const COPIED_TICK_SECS: f32 = 1.4;

/// "Copy All": a flat icon + label button. For a moment after a copy
/// (`copied_at`) its icon is a green circle in which a tick draws itself.
fn copy_all_button(ui: &mut Ui, enabled: bool, copied_at: Option<std::time::Instant>) -> Response {
    let pal = Palette::get(ui.ctx());
    let font = FontId::proportional(13.0);
    let tw = ui
        .painter()
        .layout_no_wrap("Copy All".to_owned(), font.clone(), pal.text)
        .size()
        .x;
    let (rect, resp) = ui.allocate_exact_size(
        vec2(COPY_ALL_WIDTH.max(tw + 34.0), 24.0),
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
    let since = copied_at.map(|t| t.elapsed().as_secs_f32());
    match since {
        Some(s) if s < COPIED_TICK_SECS => {
            paint_copied_tick(ui.painter(), icon, s);
            ui.ctx().request_repaint();
        }
        _ => icons::paint(ui.painter(), icon, Icon::CopyAll, color),
    }
    ui.painter().text(
        rect.left_center() + vec2(26.0, 0.0),
        Align2::LEFT_CENTER,
        "Copy All",
        font,
        color,
    );
    resp
}

/// The Copy All confirmation `s` seconds after the copy: the circle pops in,
/// the tick draws itself, and both fade out at the end.
fn paint_copied_tick(p: &egui::Painter, icon: egui::Rect, s: f32) {
    let green = egui::Color32::from_rgb(34, 160, 84);
    let ease = |t: f32| 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
    let fade = 1.0 - ((s - (COPIED_TICK_SECS - 0.3)) / 0.3).clamp(0.0, 1.0);
    let radius = icon.width() / 2.0 * (0.6 + 0.4 * ease(s / 0.15));
    let c = icon.center();
    p.circle_filled(c, radius, green.gamma_multiply(fade));
    // The tick: two strokes, drawn one after the other.
    let k = icon.width() / 16.0;
    let pts = [
        c + vec2(-3.6, 0.2) * k,
        c + vec2(-1.0, 2.8) * k,
        c + vec2(3.8, -2.4) * k,
    ];
    let t = ease((s - 0.1) / 0.35) * 2.0;
    let mut line = vec![pts[0]];
    for (i, (a, b)) in pts.iter().zip(pts.iter().skip(1)).enumerate() {
        let f = (t - i as f32).clamp(0.0, 1.0);
        if f > 0.0 {
            line.push(*a + (*b - *a) * f);
        }
    }
    if line.len() > 1 {
        p.add(egui::Shape::line(
            line,
            egui::Stroke::new(1.8 * k, egui::Color32::WHITE.gamma_multiply(fade)),
        ));
    }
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
