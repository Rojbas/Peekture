//! The Editor's top toolbar: Capture button, view switch, tool strip,
//! "More" overflow and the Copy All / Share buttons.

use super::Editor;
use super::canvas::select_tool;
use crate::icons::{self, Icon};
use crate::settings::Settings;
use crate::theme::Palette;
use egui::{Align, Align2, FontId, Layout, Response, Sense, Ui, vec2};
use snapcraft_engine::Tool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainView {
    Library,
    Editor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarAction {
    Capture,
    CaptureMode(crate::settings::CaptureMode),
    CaptureWindow,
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
    let pal = Palette::get(ui.ctx());
    let font = FontId::proportional(13.0);
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), pal.text)
        .size()
        .x;
    let size = vec2(8.0 + 16.0 + 6.0 + text_w + 8.0, 28.0);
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
    ui.painter().text(
        rect.left_center() + vec2(30.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        font,
        color,
    );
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
    let fill = if selected {
        ui.visuals().extreme_bg_color
    } else if resp.hovered() {
        pal.hover
    } else {
        pal.header
    };
    ui.painter().rect_filled(rect, 3, fill);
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

/// How many of `count` toolbar tools fit into `width`, leaving one slot for More.
fn visible_tools(width: f32, slot: f32, count: usize) -> usize {
    let slots = (width / slot).floor().max(0.0) as usize;
    slots.saturating_sub(1).min(count)
}

/// A big icon-over-label toolbar button.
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
        p.rect_filled(rect, 6, pal.accent_soft);
        p.rect_stroke(
            rect,
            6,
            egui::Stroke::new(1.0, pal.accent),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() && enabled {
        p.rect_filled(rect, 6, pal.hover);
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

/// Radio list of capture delays (shared by the toolbar and the Capture menu).
pub fn delay_menu(ui: &mut Ui, secs: &mut u32) {
    for (v, name) in [
        (0, "No delay"),
        (3, "3 seconds"),
        (5, "5 seconds"),
        (10, "10 seconds"),
        (20, "20 seconds"),
    ] {
        if ui.radio(*secs == v, name).clicked() {
            *secs = v;
            ui.close();
        }
    }
    ui.horizontal(|ui| {
        ui.label("Custom:");
        ui.add(egui::DragValue::new(secs).range(0..=60).suffix(" s"));
    });
}

/// A small "▾" next to a big button, opening `menu` (a split button).
fn menu_arrow(ui: &mut Ui, id: &str, menu: impl FnOnce(&mut Ui)) {
    let pal = Palette::get(ui.ctx());
    let h = ui.available_height().min(54.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(14.0, h), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 3, pal.hover);
    }
    let c = rect.center();
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            c + vec2(-4.0, -2.0),
            c + vec2(4.0, -2.0),
            c + vec2(0.0, 3.0),
        ],
        pal.icon,
        egui::Stroke::NONE,
    ));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, id));
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_min_width(210.0);
        menu(ui);
    });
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
        ui.spacing_mut().item_spacing.x = 2.0;
        // Library, or back to the Editor from the Library.
        let (icon, name, tip) = match view {
            MainView::Editor => (
                Icon::Library,
                "Library",
                "Library — browse all your captures",
            ),
            MainView::Library => (Icon::Back, "Editor", "Back to the Editor"),
        };
        if big_button(ui, icon, name, false, true, labels)
            .on_hover_text(tip)
            .clicked()
        {
            *view = match view {
                MainView::Editor => MainView::Library,
                MainView::Library => MainView::Editor,
            };
        }
        let assets = crate::roadmap::TEMPLATES;
        big_button(ui, Icon::Assets, "Assets", false, false, labels)
            .on_disabled_hover_text(assets.hover());
        // Capture, with the capture types and delay in its ▾ menu.
        let delay = settings.capture.delay_secs;
        let cap_label = if delay == 0 {
            "Capture".to_owned()
        } else {
            format!("Capture {delay}s")
        };
        if big_button(ui, Icon::Capture, &cap_label, false, true, labels)
            .on_hover_text(format!("New capture ({})", settings.capture_hotkey))
            .clicked()
        {
            action = Some(ToolbarAction::Capture);
        }
        menu_arrow(ui, "Capture options", |ui| {
            use crate::settings::CaptureMode as M;
            for m in [
                M::AllInOne,
                M::Region,
                M::Window,
                M::Fullscreen,
                M::Scrolling,
                M::Panoramic,
            ] {
                if ui.button(m.name()).clicked() {
                    action = Some(ToolbarAction::CaptureMode(m));
                }
            }
            ui.separator();
            ui.menu_button(
                if delay == 0 {
                    "Delay: Off".to_owned()
                } else {
                    format!("Delay: {delay} s")
                },
                |ui| delay_menu(ui, &mut settings.capture.delay_secs),
            );
            ui.separator();
            if ui.button("Capture Window…").clicked() {
                action = Some(ToolbarAction::CaptureWindow);
            }
        });
        // Create ▾
        let create =
            big_button(ui, Icon::Create, "Create", false, true, labels).on_hover_text("New image");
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
        // left buttons and Copy All / Share. Tools that do not fit move into More.
        let button_w = if labels { 56.0 } else { 40.0 };
        let slot = button_w + ui.spacing().item_spacing.x;
        // Favorites, Undo, Redo and the separator around them.
        let fixed = 3.0 * slot + 12.0;
        let cur = ui.cursor().min.x;
        let limit = ui.max_rect().right() - RIGHT_BUTTONS_WIDTH;
        let visible = visible_tools(limit - cur - fixed, slot, settings.toolbar.len());
        let shown: Vec<Tool> = settings.toolbar.iter().copied().take(visible).collect();
        // Centered in the toolbar where there is room for that.
        let strip_w = (shown.len() + 1) as f32 * slot + fixed;
        let start = (ui.max_rect().center().x - strip_w / 2.0).min(limit - strip_w);
        if start > cur {
            ui.add_space(start - cur);
        }
        let favorites = crate::roadmap::TEMPLATES;
        big_button(ui, Icon::Favorites, "Favorites", false, false, labels)
            .on_disabled_hover_text(favorites.hover());
        for t in shown.iter().copied() {
            let tip = match t.shortcut() {
                Some(c) => format!("{} ({c}) — {}", t.name(), t.description()),
                None => format!("{} — {}", t.name(), t.description()),
            };
            if big_button(
                ui,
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
        // More ▾
        let more_selected = editing && !shown.contains(&ed.tool);
        let more = big_button(ui, Icon::More, "More", more_selected, editing, labels)
            .on_hover_text("More tools");
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(200.0);
            // Toolbar tools that did not fit come first, in toolbar order.
            let hidden = settings.toolbar.iter().skip(shown.len());
            let rest = Tool::ALL.iter().filter(|t| !settings.toolbar.contains(t));
            for t in hidden.chain(rest) {
                let planned = t.milestone().map(crate::roadmap::by_milestone);
                let label = planned.map_or_else(|| t.name().to_owned(), |p| p.label(t.name()));
                let r = ui.add_enabled(
                    t.implemented(),
                    egui::Button::new(label).selected(ed.tool == *t),
                );
                let r = match planned {
                    Some(p) => r.on_disabled_hover_text(p.hover()),
                    None => r,
                };
                if r.on_hover_text(t.description()).clicked() {
                    select_tool(ed, *t);
                }
            }
            ui.separator();
            if ui.button("Customize Toolbar…").clicked() {
                action = Some(ToolbarAction::CustomizeToolbar);
            }
        });
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        if big_button(ui, Icon::Undo, "Undo", false, editing && can_undo, labels)
            .on_hover_text("Undo (Ctrl+Z)")
            .clicked()
        {
            action = Some(ToolbarAction::Undo);
        }
        if big_button(ui, Icon::Redo, "Redo", false, editing && can_redo, labels)
            .on_hover_text("Redo (Ctrl+Y)")
            .clicked()
        {
            action = Some(ToolbarAction::Redo);
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(RIGHT_MARGIN);
            let share = egui::Button::new(
                egui::RichText::new("Share    ")
                    .color(egui::Color32::WHITE)
                    .strong(),
            )
            .fill(pal.accent)
            .min_size(vec2(SHARE_WIDTH, 32.0));
            let sr = ui.add_enabled(ed.active.is_some(), share);
            // The menu arrow, drawn (the UI font has no "▾").
            let c = sr.rect.right_center() - vec2(14.0, 0.0);
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    c + vec2(-4.0, -2.0),
                    c + vec2(4.0, -2.0),
                    c + vec2(0.0, 3.0),
                ],
                egui::Color32::WHITE,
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
            let copy = egui::Button::new("Copy All").min_size(vec2(COPY_ALL_WIDTH, 32.0));
            if ui
                .add_enabled(ed.active.is_some(), copy)
                .on_hover_text("Copy the image with all annotations (Ctrl+Shift+C)")
                .clicked()
            {
                action = Some(ToolbarAction::CopyAll);
            }
        });
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_that_do_not_fit_move_into_more() {
        // 58 pt per slot: ten tools and More need 638 pt.
        assert_eq!(visible_tools(638.0, 58.0, 10), 10);
        assert_eq!(visible_tools(637.0, 58.0, 10), 9);
        assert_eq!(visible_tools(2000.0, 58.0, 10), 10);
        // More always keeps its slot, even when nothing else fits.
        assert_eq!(visible_tools(58.0, 58.0, 10), 0);
        assert_eq!(visible_tools(-20.0, 58.0, 10), 0);
    }
}
