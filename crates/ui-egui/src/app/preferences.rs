//! Edit ▸ Preferences…, laid out like the reference app's (measured at 100 %): a title
//! band with a close button, a row of tabs, options under section titles
//! that run into a line, and OK / Cancel at the bottom right. The options
//! are edited on a copy: OK applies them, Cancel, ×, Esc and a click
//! outside drop them.

use super::new_image::dialog_button;
use crate::dropdown::dropdown;
use crate::editor::props;
use crate::settings::{DateFormat, Settings, TimeFormat, TraySize};
use crate::theme::{Palette, ThemeChoice};
use egui::{Align2, FontId, Frame, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

const WIDTH: f32 = 518.0;
const TITLE_HEIGHT: f32 = 33.0;
const TABS_HEIGHT: f32 = 29.0;
/// Room for the longest tab, so switching tabs does not resize the dialog.
const BODY_HEIGHT: f32 = 286.0;
const FOOTER_HEIGHT: f32 = 48.0;
/// Left and right margin of the options.
const MARGIN: f32 = 19.0;
/// Fields start here (from the options' left edge), after the labels.
const FIELD_X: f32 = 157.0;
const FIELD_WIDTH: f32 = 125.0;
const ROW_HEIGHT: f32 = 22.0;
const BUTTON: egui::Vec2 = egui::Vec2::new(80.0, 24.0);
const TEXT_SIZE: f32 = 12.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    General,
    Editor,
    Library,
}

impl Tab {
    const ALL: [Tab; 3] = [Tab::General, Tab::Editor, Tab::Library];

    fn name(self) -> &'static str {
        match self {
            Tab::General => "General",
            Tab::Editor => "Editor",
            Tab::Library => "Library",
        }
    }
}

/// The options the dialog edits, copied out of [`Settings`].
#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub tab: Tab,
    theme: ThemeChoice,
    show_tool_labels: bool,
    show_tray: bool,
    tray_size: TraySize,
    show_side_panel: bool,
    shrink_to_fit: bool,
    auto_save_to_library: bool,
    date_format: DateFormat,
    time_format: TimeFormat,
    check_for_updates: bool,
}

impl Prefs {
    pub fn of(s: &Settings) -> Self {
        Self {
            tab: Tab::default(),
            theme: s.theme,
            show_tool_labels: s.show_tool_labels,
            show_tray: s.show_tray,
            tray_size: s.tray_size,
            show_side_panel: s.show_side_panel,
            shrink_to_fit: s.shrink_to_fit,
            auto_save_to_library: s.auto_save_to_library,
            date_format: s.date_format,
            time_format: s.time_format,
            check_for_updates: s.check_for_updates,
        }
    }

    pub fn apply(&self, s: &mut Settings) {
        s.theme = self.theme;
        s.show_tool_labels = self.show_tool_labels;
        s.show_tray = self.show_tray;
        s.tray_size = self.tray_size;
        s.show_side_panel = self.show_side_panel;
        s.shrink_to_fit = self.shrink_to_fit;
        s.auto_save_to_library = self.auto_save_to_library;
        s.date_format = self.date_format;
        s.time_format = self.time_format;
        s.check_for_updates = self.check_for_updates;
    }
}

pub enum Outcome {
    Ok,
    Cancel,
}

/// What the dialog shows but does not change.
pub struct Facts<'a> {
    /// The capture hotkey, spelled for people ("Print Screen").
    pub hotkey: &'a str,
    /// Where the Library and settings live.
    pub data_folder: &'a str,
}

/// Shows the dialog over the app; `Some` once it is closed.
pub fn show(ctx: &egui::Context, prefs: &mut Prefs, facts: &Facts) -> Option<Outcome> {
    let pal = Palette::get(ctx);
    let frame = Frame::new()
        .fill(pal.header)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(6)
        .shadow(egui::epaint::Shadow {
            offset: [0, 4],
            blur: 18,
            spread: 0,
            color: egui::Color32::from_black_alpha(60),
        });
    let mut outcome = None;
    let modal = egui::Modal::new(egui::Id::new("peekture-preferences"))
        .frame(frame)
        .show(ctx, |ui| outcome = body(ui, prefs, facts));
    // A click outside while a list is open closes only the list: cancelling
    // too dropped the edits
    // (`a_click_outside_preferences_closes_an_open_list_first`).
    let closes_list = modal.any_popup_open && modal.backdrop_response.clicked();
    if outcome.is_none() && !closes_list && modal.should_close() {
        outcome = Some(Outcome::Cancel);
    }
    outcome
}

fn body(ui: &mut Ui, prefs: &mut Prefs, facts: &Facts) -> Option<Outcome> {
    let pal = Palette::get(ui.ctx());
    let mut outcome = None;
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    ui.set_width(WIDTH);
    let line = Stroke::new(1.0, pal.border);

    // Title band: the name centred, × at the right.
    let (title, _) = ui.allocate_exact_size(vec2(WIDTH, TITLE_HEIGHT), Sense::hover());
    ui.painter().text(
        title.center(),
        Align2::CENTER_CENTER,
        "Peekture Preferences",
        FontId::proportional(13.0),
        pal.text,
    );
    let close = Rect::from_center_size(
        pos2(title.right() - 22.0, title.center().y),
        vec2(26.0, 24.0),
    );
    if close_button(ui, close).clicked() {
        outcome = Some(Outcome::Cancel);
    }
    ui.painter()
        .hline(title.x_range(), title.bottom() - 0.5, line);

    // Tabs.
    let (strip, _) = ui.allocate_exact_size(vec2(WIDTH, TABS_HEIGHT), Sense::hover());
    let mut x = strip.left();
    for tab in Tab::ALL {
        let galley = ui.painter().layout_no_wrap(
            tab.name().to_owned(),
            FontId::proportional(13.0),
            pal.text,
        );
        let r = Rect::from_min_size(
            pos2(x, strip.top()),
            vec2(galley.size().x + 24.0, TABS_HEIGHT - 1.0),
        );
        x = r.right();
        let resp = ui.interact(r, ui.id().with(("prefs-tab", tab.name())), Sense::click());
        let on = prefs.tab == tab;
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, on, tab.name())
        });
        if resp.clicked() {
            prefs.tab = tab;
        }
        if on {
            ui.painter().rect_filled(r, 0, pal.selected);
        } else if resp.hovered() {
            ui.painter().rect_filled(r, 0, pal.hover);
        }
        ui.painter()
            .galley(r.center() - galley.size() / 2.0, galley, pal.text);
    }
    ui.painter()
        .hline(strip.x_range(), strip.bottom() - 0.5, line);

    // The options of the tab.
    let (area, _) = ui.allocate_exact_size(vec2(WIDTH, BODY_HEIGHT), Sense::hover());
    let inner = Rect::from_min_max(
        pos2(area.left() + MARGIN, area.top() + 14.0),
        pos2(area.right() - MARGIN, area.bottom()),
    );
    // A child that leaves the cursor alone: `area` already took the room.
    let mut options = ui.new_child(UiBuilder::new().max_rect(inner));
    options.style_mut().override_font_id = Some(FontId::proportional(TEXT_SIZE));
    options.spacing_mut().item_spacing = vec2(6.0, 4.0);
    match prefs.tab {
        Tab::General => general(&mut options, prefs, facts),
        Tab::Editor => editor(&mut options, prefs),
        Tab::Library => library(&mut options, prefs, facts),
    }

    // Footer: a line, then OK and Cancel at the right.
    let (foot, _) = ui.allocate_exact_size(vec2(WIDTH, FOOTER_HEIGHT), Sense::hover());
    ui.painter().hline(foot.x_range(), foot.top() + 0.5, line);
    let cancel = Rect::from_min_size(
        pos2(foot.right() - 10.0 - BUTTON.x, foot.top() + 12.0),
        BUTTON,
    );
    let ok = cancel.translate(vec2(-(BUTTON.x + 8.0), 0.0));
    if dialog_button(ui, ok, "OK", true).clicked() {
        outcome = Some(Outcome::Ok);
    }
    if dialog_button(ui, cancel, "Cancel", false).clicked() {
        outcome = Some(Outcome::Cancel);
    }
    outcome
}

fn general(ui: &mut Ui, prefs: &mut Prefs, facts: &Facts) {
    field_row(ui, "Color theme:", |ui| {
        let name = |t: ThemeChoice| match t {
            ThemeChoice::Light => "Light",
            ThemeChoice::Dark => "Dark",
            ThemeChoice::System => "System",
        };
        let current = name(prefs.theme);
        dropdown(ui, "prefs-theme", current, FIELD_WIDTH, |ui| {
            for t in [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark] {
                ui.selectable_value(&mut prefs.theme, t, name(t));
            }
        })
        .on_hover_text("System follows the Windows light / dark setting");
    });
    field_row(ui, "Language:", |ui| {
        dropdown(ui, "prefs-language", "English", FIELD_WIDTH, |ui| {
            let _ = ui.selectable_label(true, "English");
        });
    });
    let system = "System follows the regional settings of the computer";
    field_row(ui, "Date format:", |ui| {
        let current = prefs.date_format.name();
        dropdown(ui, "prefs-date", current, FIELD_WIDTH, |ui| {
            for f in DateFormat::ALL {
                ui.selectable_value(&mut prefs.date_format, f, f.name());
            }
        })
        .on_hover_text(system);
    });
    field_row(ui, "Time format:", |ui| {
        let current = prefs.time_format.name();
        dropdown(ui, "prefs-time", current, FIELD_WIDTH, |ui| {
            for f in TimeFormat::ALL {
                ui.selectable_value(&mut prefs.time_format, f, f.name());
            }
        })
        .on_hover_text(system);
    });
    ui.add_space(4.0);
    crate::theme::checkbox(
        ui,
        &mut prefs.show_tool_labels,
        "Show tool names under the toolbar icons",
    );

    section(ui, "Capture");
    field_row(ui, "Capture hotkey:", |ui| {
        read_only_field(ui, facts.hotkey).on_hover_text(
            "Starts a capture from anywhere, also when Peekture is in the background",
        );
    });

    section(ui, "Updates");
    crate::theme::checkbox(
        ui,
        &mut prefs.check_for_updates,
        "Look for a new version of Peekture once a day",
    );
}

fn editor(ui: &mut Ui, prefs: &mut Prefs) {
    section_first(ui, "Recent Captures");
    crate::theme::checkbox(
        ui,
        &mut prefs.show_tray,
        "Show Recent Captures under the canvas",
    );
    field_row(ui, "Thumbnail size:", |ui| {
        ui.add_enabled_ui(prefs.show_tray, |ui| {
            let current = prefs.tray_size.name();
            dropdown(ui, "prefs-tray-size", current, FIELD_WIDTH, |ui| {
                for s in TraySize::ALL {
                    ui.selectable_value(&mut prefs.tray_size, s, s.name());
                }
            });
        });
    });

    section(ui, "Side panel");
    crate::theme::checkbox(
        ui,
        &mut prefs.show_side_panel,
        "Show Quick Styles and Tool Properties",
    );

    section(ui, "Zoom");
    crate::theme::checkbox(
        ui,
        &mut prefs.shrink_to_fit,
        "Always shrink large images to fit the window",
    );
}

fn library(ui: &mut Ui, prefs: &mut Prefs, facts: &Facts) {
    section_first(ui, "Saving");
    crate::theme::checkbox(
        ui,
        &mut prefs.auto_save_to_library,
        "Save every capture to the Library automatically",
    );

    section(ui, "Location");
    let pal = Palette::get(ui.ctx());
    ui.label(egui::RichText::new("The Library, presets and settings are kept in:").color(pal.text));
    ui.add(egui::Label::new(egui::RichText::new(facts.data_folder).color(pal.text_dim)).wrap());
}

/// "Label:   [field]": the label at the left, the field at [`FIELD_X`].
fn field_row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    let pal = Palette::get(ui.ctx());
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    let text = Rect::from_min_max(row.min, pos2(row.left() + FIELD_X - 6.0, row.bottom()));
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(text)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| ui.label(egui::RichText::new(label).color(pal.text)),
    );
    let field = Rect::from_min_size(
        pos2(row.left() + FIELD_X, row.top() + 1.0),
        vec2(FIELD_WIDTH + 30.0, 20.0),
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(field)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            props::field_style(ui);
            add(ui);
        },
    );
}

/// A field that shows a value which cannot be changed here.
fn read_only_field(ui: &mut Ui, text: &str) -> egui::Response {
    let pal = Palette::get(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(vec2(FIELD_WIDTH, 20.0), Sense::hover());
    ui.painter().rect(
        r,
        2,
        props::field_bg(ui),
        Stroke::new(1.0, pal.border),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        pos2(r.left() + 5.0, r.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(TEXT_SIZE),
        pal.text_dim,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
    resp
}

/// "Title ─────────": a section title running into a line, with room above.
fn section(ui: &mut Ui, title: &str) {
    ui.add_space(12.0);
    section_first(ui, title);
}

/// A section title at the top of a tab.
fn section_first(ui: &mut Ui, title: &str) {
    let pal = Palette::get(ui.ctx());
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let galley =
        ui.painter()
            .layout_no_wrap(title.to_owned(), FontId::proportional(TEXT_SIZE), pal.text);
    let end = row.left() + galley.size().x;
    ui.painter().galley(
        pos2(row.left(), row.center().y - galley.size().y / 2.0),
        galley,
        pal.text,
    );
    ui.painter().hline(
        (end + 6.0)..=row.right(),
        row.center().y + 0.5,
        Stroke::new(1.0, pal.border),
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, title));
}

/// The × of the title band.
fn close_button(ui: &mut Ui, r: Rect) -> egui::Response {
    let pal = Palette::get(ui.ctx());
    let resp = ui.interact(r, ui.id().with("prefs-close"), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close"));
    if resp.hovered() {
        ui.painter().rect_filled(r, 3, pal.hover);
    }
    let c = r.center();
    let d = 5.0;
    let s = Stroke::new(1.2, pal.icon);
    ui.painter()
        .line_segment([c + vec2(-d, -d), c + vec2(d, d)], s);
    ui.painter()
        .line_segment([c + vec2(-d, d), c + vec2(d, -d)], s);
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ok_applies_only_the_dialog_options() {
        let mut s = Settings {
            capture_hotkey: "F9".into(),
            ..Settings::default()
        };
        let mut p = Prefs::of(&s);
        p.theme = ThemeChoice::Dark;
        p.show_tray = !s.show_tray;
        p.tray_size = TraySize::Small;
        p.auto_save_to_library = !s.auto_save_to_library;
        p.check_for_updates = !s.check_for_updates;
        p.date_format = DateFormat::DayDots;
        p.time_format = TimeFormat::Hours12;
        let before = s.clone();
        p.apply(&mut s);
        assert_eq!(s.theme, ThemeChoice::Dark);
        assert_eq!(s.show_tray, !before.show_tray);
        assert_eq!(s.tray_size, TraySize::Small);
        assert_eq!(s.auto_save_to_library, !before.auto_save_to_library);
        assert_eq!(s.check_for_updates, !before.check_for_updates);
        assert_eq!(s.date_format, DateFormat::DayDots);
        assert_eq!(s.time_format, TimeFormat::Hours12);
        assert_eq!(s.capture_hotkey, "F9");
        assert_eq!(Prefs::of(&s).theme, ThemeChoice::Dark);
    }
}
