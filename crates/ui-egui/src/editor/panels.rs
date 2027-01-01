//! Right-hand panel: Quick Styles, Tool Properties and Effects.

use super::{Editor, props, selecting, to_texture};
use crate::dropdown::dropdown;
use crate::icons::{self, EffectIcon, Icon};
use crate::settings::{QUICK_STYLES_HEIGHT, Settings};
use crate::theme::Palette;
use egui::{Color32, RichText, TextureOptions, Ui, pos2, vec2};
use peekture_doc::{
    ArrowCap, BlurMode, CalloutShape, CalloutTail, Color, Effect, Object, ObjectKind, Pt, Rect,
    ShapeKind, StampKind, StepLabel, Style,
};
use peekture_engine::Tool;
use peekture_engine::commands::{MAX_FONT_SIZE, MAX_INTENSITY, MAX_WIDTH};
use std::hash::{Hash, Hasher};

/// Quick Style tile side and gap.
pub const QS_TILE: f32 = 56.0;
pub const QS_GAP: f32 = 4.0;
/// Width of one full row of Quick Styles (4 tiles at a 60 px pitch).
pub const QUICK_STYLE_ROW_WIDTH: f32 = 4.0 * QS_TILE + 3.0 * QS_GAP;
/// The right panel has a fixed width, like the reference app's (260 px at 100 %):
/// one row of Quick Styles plus the panel margins and a little air.
pub const PANEL_WIDTH: f32 = 260.0;
const _: () = assert!(QUICK_STYLE_ROW_WIDTH + 2.0 * props::PANEL_MARGIN <= PANEL_WIDTH);

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum RightTab {
    #[default]
    Properties,
    Effects,
}

/// The right panel: Quick Styles and Tool Properties, or Effects. Which one
/// is chosen in the status bar (like the reference app's Effects / Properties toggle).
pub fn show(ui: &mut Ui, ed: &mut Editor, settings: &mut Settings, tab: RightTab) {
    ed.selecting.set_options(settings.selection);
    match tab {
        RightTab::Properties if crate::redact_panel::is_shown(ed) => {
            crate::redact_panel::show(ui, ed);
        }
        RightTab::Properties if crate::ocr_ui::is_reading(ed) => {
            let style = settings.style_for(Tool::Blur);
            crate::redact_panel::show_reading(ui, ed, style);
        }
        // No outer scroll for Properties: a scrollbar that comes and goes
        // changes the width every frame and makes the centered rows jitter.
        // The Quick Styles grid and the Tool Properties rows scroll on their own.
        RightTab::Properties => properties(ui, ed, settings),
        RightTab::Effects => {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| effects(ui, ed));
        }
    }
    settings.selection = ed.selecting.options();
    // Close a coalesced style edit once the mouse is released.
    if ed.style_edit_before.is_some() && !ui.input(|i| i.pointer.any_down()) {
        ed.end_style_edit();
    }
}

// ----------------------------------------------------------- properties

fn properties(ui: &mut Ui, ed: &mut Editor, settings: &mut Settings) {
    let tool = ed.target_tool();
    let has_style = tool.has_style() || ed.selected.is_some();
    if tool.milestone().is_some() || (!has_style && tool != Tool::CutOut) {
        // No Quick Styles: the tool's name heads its controls instead.
        props::header(ui, tool.name(), None);
    }
    if let Some(m) = tool.milestone() {
        ui.label(crate::roadmap::by_milestone(m).hover());
        return;
    }

    match tool {
        Tool::CutOut => {
            cut_out_styles(ui, ed);
            return;
        }
        Tool::GrabText => {
            crate::ocr_ui::grab_text_panel(ui, ed);
            return;
        }
        Tool::Selection if ed.selected.is_none() => {
            selecting::panel(ui, ed);
            return;
        }
        Tool::Move if ed.selected.is_none() => {
            ui.label("Click an object to select it. Drag to move, drag handles to resize. Drag the squares around the image to make it larger or smaller; Shift keeps the proportions, Ctrl changes the opposite side too.");
            return;
        }
        _ => {}
    }

    if !has_style {
        ui.label(
            RichText::new(tool.description())
                .small()
                .color(Palette::get(ui.ctx()).text_dim),
        );
        return;
    }
    let mut style = match ed.selected_object() {
        Some(o) => o.style.clone(),
        None => settings.style_for(tool),
    };
    without_size(tool, &mut style);
    if tool == Tool::Highlight
        && let Some(o) = ed.selected_object()
    {
        // What it is, whatever its style says (that of an old file nothing).
        style.freehand = matches!(o.kind, ObjectKind::Highlight { .. });
    }
    let orig = style.clone();

    let saved = built_in_styles(tool, &style).contains(&style)
        || custom_styles(settings, tool, &style).contains(&style);
    // The headers, the splitter room and the bands below it stack without
    // gaps (the headers touch all the way up); the content inside keeps the
    // normal spacing.
    let spacing = ui.spacing().item_spacing;
    ui.spacing_mut().item_spacing.y = 0.0;
    if props::header_with_add(
        ui,
        "Quick Styles",
        !saved,
        "Add the current style to Quick Styles",
    ) {
        settings
            .custom_quick_styles
            .entry(tool)
            .or_default()
            .push(style.clone());
    }
    // The Tool Properties header is the splitter, remembered in the
    // settings: all the way up it touches the Quick Styles header, all the
    // way down it sits at the bottom of the panel: it covers the properties
    // (cut off, not moved) and pushes the Select All band down.
    let width = ui.max_rect().width();
    let avail = (ui.available_height() - props::HEADER_HEIGHT).max(0.0);
    let band_height = actions_height(tool);
    let room = splitter_room(settings.quick_styles_height, avail, band_height);
    let dragged = settings.quick_styles_height != QUICK_STYLES_HEIGHT;
    let top = ui.cursor().top();
    // A child that does not grow the panel: what does not fit is cut off,
    // so the header sits exactly `shown` below the Quick Styles header.
    let mut used = 0.0;
    if room >= 1.0 {
        let area = egui::Rect::from_min_size(ui.cursor().min, vec2(width, room));
        let mut qs = ui.new_child(egui::UiBuilder::new().max_rect(area));
        qs.set_clip_rect(qs.clip_rect().intersect(area));
        qs.spacing_mut().item_spacing = spacing;
        qs.add_space(6.0);
        // Sizes of the eraser and how dark the rest is: no theme changes them.
        if !matches!(tool, Tool::Eraser | Tool::Spotlight) {
            theme_row(&mut qs);
        }
        let grid = room - (qs.cursor().top() - top);
        // Whole rows until the splitter is dragged; then it shows as
        // much as it uncovers, part of a row included.
        quick_styles(&mut qs, ed, settings, tool, &mut style, grid, !dragged);
        used = (qs.min_rect().bottom() - top).clamp(0.0, room);
    }
    // Until it is dragged, the header follows the styles of the tool; once
    // dragged, it stays where it was left (blank below a short grid).
    let shown = if dragged { room } else { used };
    ui.add_space(shown);
    let drag = props::header_drag(
        ui,
        "Tool Properties",
        "Settings of the current tool, or of the selected objects. Drag this header up or down to show fewer or more Quick Styles.",
    );
    // The header follows the pointer exactly: it keeps the point where it
    // was grabbed under the pointer, without drifting at either end.
    let grab_id = ui.id().with("splitter-grab");
    if drag.drag_started()
        && let Some(p) = drag.interact_pointer_pos()
    {
        ui.data_mut(|d| d.insert_temp(grab_id, p.y - drag.rect.top()));
    }
    if drag.dragged() {
        let grab = ui.data(|d| d.get_temp::<f32>(grab_id));
        if let (Some(grab), Some(p)) = (grab, drag.interact_pointer_pos()) {
            let h = (p.y - grab - top).clamp(0.0, avail);
            // The default height means "never dragged" (whole rows, the
            // header following the styles): a drag that lands on it exactly
            // must not switch back to that, or the header jumps.
            settings.quick_styles_height = if h == QUICK_STYLES_HEIGHT {
                h - 0.01
            } else {
                h
            };
        }
    }
    let before_props = style.clone();
    // "Select All (Tool)" is a band at the bottom of the panel, as in
    // The reference app; the properties take the room between it and the header and
    // scroll when they need more (the scroll bar floats over the content,
    // so it cannot shift the centred rows).
    let below = egui::Rect::from_min_max(
        ui.cursor().min,
        pos2(ui.cursor().min.x + width, ui.max_rect().bottom()),
    );
    // The header pushes the band down once it meets the band's line; the
    // panel bottom cuts it off.
    let band = egui::Rect::from_min_size(
        pos2(
            below.left(),
            (below.bottom() - band_height).max(below.top()),
        ),
        vec2(width, band_height),
    );
    let props_area =
        egui::Rect::from_min_max(below.min + vec2(0.0, 6.0), pos2(below.right(), band.top()));
    // Children that never widen the panel (an open "Advanced" group once
    // did): anything too wide is cut off.
    if props_area.height() >= 1.0 {
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(props_area));
        ui.set_clip_rect(ui.clip_rect().intersect(props_area));
        ui.spacing_mut().item_spacing = spacing;
        ui.spacing_mut().scroll = egui::style::ScrollStyle::floating();
        egui::ScrollArea::vertical()
            .id_salt("tool-properties")
            .auto_shrink([false, false])
            .show(&mut ui, |ui| {
                ui.set_max_width(props_area.width());
                tool_properties(ui, ed, tool, &mut style);
            });
    }
    if below.height() >= 1.0 {
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(band));
        // The band's line runs from panel edge to panel edge.
        let clip = below.expand2(vec2(props::PANEL_MARGIN, 0.0));
        ui.set_clip_rect(ui.clip_rect().intersect(clip));
        ui.spacing_mut().item_spacing = spacing;
        if tool == Tool::Blur {
            blur_actions(&mut ui, ed);
        } else if !paints_the_image(tool) {
            select_all_band(&mut ui, ed, tool, band);
        }
    }
    if style != before_props {
        ed.edited_style_tool = Some(tool);
    }

    if style != orig {
        // The tool keeps the style within the ranges a command may set: a
        // resized object's 500 px width must not become every new arrow's.
        let mut for_tool = style.clone();
        peekture_engine::commands::style_into_range(&mut for_tool);
        if tool == Tool::Step {
            for_tool.font_size = settings.style_for(tool).font_size;
        }
        if ed.selected.is_some() {
            // A changed stroke is no wish to draw the next mark freehand.
            for_tool.freehand = settings.style_for(tool).freehand;
        }
        settings.tool_styles.insert(tool, for_tool);
        if ed.selected.is_some() {
            ed.begin_style_edit();
        }
        if let (Some(id), Some(i)) = (ed.selected, ed.active)
            && let Some(t) = ed.tabs.get_mut(i)
        {
            {
                // Apply to every selected object of the same kind. A Quick
                // Style is a whole style and replaces each one's; a property
                // changes only that property, each object keeping its other
                // settings (`a_property_changes_only_that_property_on_every_selected_object`).
                let quick = (before_props != orig).then_some(&before_props);
                let ids: Vec<u64> = std::iter::once(id)
                    .chain(ed.extra.iter().copied())
                    .collect();
                let image = t.doc.bounds();
                for oid in ids {
                    if let Some(o) = t.doc.get_mut(oid)
                        && (oid == id || super::tool_for_kind(&o.kind) == Some(tool))
                    {
                        let own = quick.unwrap_or(&o.style);
                        let mut new = own.with_changes(&before_props, &style);
                        if tool == Tool::Step {
                            new.font_size = o.style.font_size;
                        }
                        let was = o.style.clone();
                        o.set_style(new);
                        o.settle_lens(Some(&was), image);
                    }
                }
                t.previewed();
            }
        }
    }
}

/// A step's size is set on the image, not here: a Quick Style neither has one
/// nor changes it (`a_quick_style_leaves_the_size_of_a_step`).
fn without_size(tool: Tool, style: &mut Style) {
    if tool == Tool::Step {
        style.font_size = tool.default_style().font_size;
    }
}

/// The Quick Styles the user added, as [`built_in_styles`].
fn custom_styles(settings: &Settings, tool: Tool, now: &Style) -> Vec<Style> {
    let mut all = settings
        .custom_quick_styles
        .get(&tool)
        .cloned()
        .unwrap_or_default();
    for s in &mut all {
        without_size(tool, s);
        if tool == Tool::Highlight {
            s.freehand = now.freehand;
        }
    }
    all
}

/// Height of the Select All band at the panel's bottom: a line along its
/// top and the button in its middle (the reference app's band is 90 px).
const SELECT_ALL_BAND: f32 = 90.0;

/// Room between the buttons under the Actions header.
const ACTIONS_GAP: f32 = 12.0;
/// Room above them, and as much below.
const ACTIONS_PADDING: f32 = 18.0;

/// Whether the tool changes the image itself: it leaves no objects to select.
fn paints_the_image(tool: Tool) -> bool {
    matches!(tool, Tool::Eraser | Tool::Fill)
}

/// Height of the band at the panel's bottom: Select All, or the Blur tool's
/// Actions (a header and two buttons); none where there is nothing to select.
fn actions_height(tool: Tool) -> f32 {
    if tool == Tool::Blur {
        props::HEADER_HEIGHT + 2.0 * (ACTIONS_PADDING + SELECT_ALL_HEIGHT) + ACTIONS_GAP
    } else if paints_the_image(tool) {
        0.0
    } else {
        SELECT_ALL_BAND
    }
}

/// The Blur tool's Actions: Smart Redact, which starts at once, over Select
/// All.
fn blur_actions(ui: &mut Ui, ed: &mut Editor) {
    ui.spacing_mut().item_spacing.y = 0.0;
    props::header(ui, "Actions", None);
    ui.add_space(ACTIONS_PADDING - props::HEADER_GAP);
    ui.vertical_centered(|ui| {
        let busy = crate::ocr_ui::busy_label(ed);
        let can = ed.active.is_some() && busy.is_none();
        let icon = crate::icons::Icon::SmartRedact;
        let button = action_button(ui, busy.unwrap_or("Smart Redact"), icon, can);
        if button.clicked() {
            ed.chosen = Some("image.smartRedact");
        }
        button.on_hover_ui(|ui| {
            ui.label("Find email addresses, phone numbers and more in the image, and blur them");
            if !ed.ocr.models.present() {
                ui.label(crate::ocr_ui::FIRST_USE);
            }
        });
        ui.add_space(ACTIONS_GAP);
        select_all_of_kind(ui, ed, Tool::Blur);
    });
}

/// The Select All band: its top line runs panel edge to edge.
fn select_all_band(ui: &mut Ui, ed: &mut Editor, tool: Tool, band: egui::Rect) {
    let pal = Palette::get(ui.ctx());
    let edge = band.expand2(vec2(props::PANEL_MARGIN, 0.0));
    ui.painter().hline(
        edge.x_range(),
        band.top() + 0.5,
        egui::Stroke::new(1.0, pal.border),
    );
    ui.add_space(((band.height() - SELECT_ALL_HEIGHT) / 2.0).floor());
    ui.vertical_centered(|ui| select_all_of_kind(ui, ed, tool));
}

/// "Select all arrows" — select every object made with this tool so its
/// properties can be changed at once.
fn select_all_of_kind(ui: &mut Ui, ed: &mut Editor, tool: Tool) {
    let ids: Vec<u64> = ed
        .doc()
        .map(|d| {
            d.objects
                .iter()
                .filter(|o| super::tool_for_kind(&o.kind) == Some(tool))
                .map(|o| o.id)
                .collect()
        })
        .unwrap_or_default();
    let all_selected = !ids.is_empty() && ids.iter().all(|id| ed.is_selected(*id));
    let label = format!("Select All ({})", tool.name());
    let icon = crate::icons::Icon::Stack;
    if action_button(ui, &label, icon, !ids.is_empty() && !all_selected)
        .on_hover_text(format!("Select every {} to edit them at once", tool.name()))
        .clicked()
    {
        ed.select_many(&ids);
    }
}

/// The reference app's Select All button is 220 × 34.
const SELECT_ALL_HEIGHT: f32 = 34.0;

/// The reference app's Select All button: white, bordered and lifted by a soft shadow,
/// with an icon before its bold label; Smart Redact's is the same.
fn action_button(
    ui: &mut Ui,
    label: &str,
    icon: crate::icons::Icon,
    enabled: bool,
) -> egui::Response {
    let pal = crate::theme::Palette::get(ui.ctx());
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(220.0, SELECT_ALL_HEIGHT), sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    let p = ui.painter();
    let shadow = egui::epaint::Shadow {
        offset: [0, 2],
        blur: 8,
        spread: 0,
        color: egui::Color32::from_black_alpha(if enabled { 45 } else { 20 }),
    };
    p.add(shadow.as_shape(rect, 3));
    let fill = if enabled && resp.hovered() {
        pal.hover
    } else {
        props::field_bg(ui)
    };
    p.rect(
        rect,
        3,
        fill,
        egui::Stroke::new(1.0, pal.border),
        egui::StrokeKind::Inside,
    );
    let color = if enabled { pal.text } else { pal.text_dim };
    let font = egui::FontId::proportional(13.0);
    let text_w = p
        .layout_no_wrap(label.to_owned(), font.clone(), color)
        .size()
        .x;
    let left = rect.center().x - (16.0 + 8.0 + text_w) / 2.0;
    let at =
        egui::Rect::from_center_size(egui::pos2(left + 8.0, rect.center().y), vec2(16.0, 16.0));
    crate::icons::paint(p, at, icon, color);
    props::bold_text(
        p,
        egui::pos2(left + 24.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        13.0,
        color,
    );
    resp
}

fn collapsing(ui: &mut Ui, title: &str, open: bool, add: impl FnOnce(&mut Ui)) {
    egui::CollapsingHeader::new(RichText::new(title).strong())
        .default_open(open)
        .show(ui, add);
}

// ----------------------------------------------------------- quick styles

fn sample_object(tool: Tool, style: &Style, w: f32, h: f32) -> Option<Object> {
    let mut s = style.clone();
    // Scale the style down to the tile so heads, caps and shadows stay inside.
    s.width = s.width.min(h * 0.08).max(1.0);
    s.start_size = s.start_size.clamp(1.0, 2.6);
    s.end_size = s.end_size.clamp(1.0, 2.6);
    // Not `clamp`: on a low tile its bounds cross and it panics
    // (`a_sample_fits_any_tile`).
    s.font_size = s.font_size.max(10.0).min(h * 0.34);
    if tool == Tool::Callout {
        // Small enough to fit the small sample box with its padding.
        s.font_size = h * 0.3;
    }
    let pad = (h * 0.14).max(5.0);
    let r = Rect::from_xywh(pad, pad, w - pad * 2.0, h - pad * 2.0);
    let kind = match tool {
        Tool::Arrow => ObjectKind::Arrow {
            a: Pt::new(w - pad, pad),
            b: Pt::new(pad, h - pad),
        },
        Tool::Line => ObjectKind::Line {
            a: Pt::new(pad, h - pad),
            b: Pt::new(w - pad, pad),
        },
        Tool::Shape => ObjectKind::Shape { rect: r },
        Tool::Text => ObjectKind::Text {
            rect: Rect::from_xywh(4.0, 8.0, w - 8.0, h - 12.0),
            text: "Aa".into(),
        },
        Tool::Callout if s.callout.tail() == CalloutTail::Direction => ObjectKind::Callout {
            rect: Rect::from_xywh(w * 0.08, h * 0.2, w * 0.84, h * 0.6),
            tail: Pt::new(w, h * 0.5),
            text: "A".into(),
            extra_tails: Vec::new(),
        },
        Tool::Callout => ObjectKind::Callout {
            rect: Rect::from_xywh(w * 0.12, h * 0.12, w * 0.76, h * 0.54),
            tail: Pt::new(w * 0.26, h * 0.86),
            text: "A".into(),
            extra_tails: Vec::new(),
        },
        Tool::Step => {
            s.font_size = 13.0;
            ObjectKind::Step {
                center: Pt::new(w * 0.5, h * 0.5),
                number: 1,
                turn: peekture_doc::Object::STEP_TURN,
                stretch: None,
            }
        }
        Tool::Stamp => {
            let side = h - 8.0;
            ObjectKind::Stamp {
                rect: Rect::from_center(Pt::new(w * 0.5, h * 0.5), side * 0.5, side * 0.5),
            }
        }
        Tool::Pen => ObjectKind::Pen {
            points: (0..12)
                .map(|i| {
                    Pt::new(
                        pad + i as f32 * (w - 2.0 * pad) / 11.0,
                        h * 0.5 + (i as f32 * 0.9).sin() * h * 0.25,
                    )
                })
                .collect(),
        },
        Tool::Highlight if !s.freehand => ObjectKind::HighlightArea {
            rect: Rect::from_xywh(w * 0.12, h * 0.15, w * 0.76, h * 0.7),
        },
        Tool::Highlight => {
            s.width = style.width.min(h - 10.0);
            ObjectKind::Highlight {
                points: vec![Pt::new(pad, h * 0.5), Pt::new(w - pad, h * 0.5)],
            }
        }
        Tool::Fill => {
            s.stroke = Color::TRANSPARENT;
            ObjectKind::Shape { rect: r }
        }
        Tool::Blur => {
            // As on an area 90 px high: at full strength the stronger ones
            // are one flat colour on something this small.
            s.intensity = style.intensity * h / 90.0;
            ObjectKind::Blur {
                rect: Rect::from_xywh(w * 0.12, h * 0.15, w * 0.76, h * 0.7),
            }
        }
        Tool::Spotlight => {
            s.width = on_scene(style, h);
            ObjectKind::Spotlight {
                rect: Rect::from_center(Pt::new(w * 0.5, h * 0.5), w * 0.3, h * 0.3),
                corners: Vec::new(),
            }
        }
        Tool::Magnify => {
            s.width = on_scene(style, h);
            let side = h * 0.36;
            if s.lens_apart {
                let (part, lens) = (Pt::new(w * 0.24, h * 0.24), h * 0.29);
                ObjectKind::Magnify {
                    rect: Rect::from_center(Pt::new(w * 0.67, h * 0.67), lens, lens),
                    source: Some(Rect::from_center(part, 1.0, 1.0)),
                }
            } else {
                ObjectKind::Magnify {
                    rect: Rect::from_center(Pt::new(w * 0.5, h * 0.5), side, side),
                    source: None,
                }
            }
        }
        _ => return None,
    };
    s.shadow = false;
    Some(Object {
        id: 0,
        cut: false,
        kind,
        style: s,
    })
}

/// An outline's width on a picture `h` high, thin enough to leave the scene to
/// be seen.
fn on_scene(style: &Style, h: f32) -> f32 {
    (style.width / 4.0).min(2.0) * h * 0.045
}

/// The style draws in white only, so its swatch needs a dark backdrop.
fn pale(tool: Tool, s: &Style) -> bool {
    let white = |c: Color| c.a > 0 && c.r.min(c.g).min(c.b) > 230;
    let none = |c: Color| c.a == 0 || white(c);
    match tool {
        Tool::Shape => white(s.stroke) && none(s.fill),
        Tool::Text => white(s.text_color) && none(s.fill),
        _ => false,
    }
}

fn style_label(tool: Tool, s: &Style) -> String {
    match tool {
        Tool::Blur => match s.blur {
            BlurMode::Gaussian => format!("Blur {}", s.intensity as i32),
            BlurMode::Pixelate => format!("Pixel {}", s.intensity as i32),
            BlurMode::Solid => "Solid".into(),
        },
        Tool::Spotlight => {
            let shape = if s.shape == ShapeKind::Ellipse {
                "○"
            } else {
                "□"
            };
            format!("{shape} {}%", (s.dim * 100.0) as i32)
        }
        Tool::Magnify => format!(
            "{}% {}{}",
            (s.zoom * 100.0).round(),
            if s.shape == ShapeKind::Rectangle {
                "□"
            } else {
                "○"
            },
            if s.lens_apart { " Beside" } else { "" }
        ),
        Tool::Eraser => format!("{} px", s.width.round()),
        _ => String::new(),
    }
}

fn hash_styles(v: &[Style]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(v).unwrap_or_default().hash(&mut h);
    h.finish()
}

/// "Theme: [Basic ▾]" above the Quick Styles, a white field as in the reference app,
/// with a line under the row; more style themes come later.
fn theme_row(ui: &mut Ui) {
    let planned = crate::roadmap::TEMPLATES;
    ui.horizontal(|ui| {
        props::field_style(ui);
        ui.label("Theme:");
        dropdown(ui, "qs-theme", "Basic", ui.available_width(), |ui| {
            let _ = ui.selectable_label(true, "Basic");
            planned.menu_item(ui, "More Themes", "");
        });
    });
    ui.add_space(6.0);
    let pal = crate::theme::Palette::get(ui.ctx());
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
    let line = line.expand2(vec2(props::PANEL_MARGIN, 0.0));
    ui.painter().hline(
        line.x_range(),
        line.center().y,
        egui::Stroke::new(1.0, pal.border),
    );
    ui.add_space(6.0);
}

/// Below this the property rows are left out (only in a tiny window, or
/// with the splitter dragged down). It is also the room the properties keep
/// in a short window until the splitter is dragged.
const PROPERTIES_MIN_HEIGHT: f32 = 150.0;

/// Room between the Quick Styles and Tool Properties headers, out of
/// `avail`: as dragged (`stored`), from none (the headers touch) to all of
/// it (no properties). Until the splitter is dragged, a short panel shrinks
/// it so the properties keep their room above the band, `band` high.
fn splitter_room(stored: f32, avail: f32, band: f32) -> f32 {
    if stored == QUICK_STYLES_HEIGHT {
        let keep = PROPERTIES_MIN_HEIGHT + band - SELECT_ALL_BAND;
        stored.min((avail - keep).max(0.0))
    } else {
        stored.clamp(0.0, avail)
    }
}

/// The built-in Quick Styles of `tool`. The highlighter's keep to a rectangle or
/// a stroke, as `now`: they are colours
/// (`a_colour_of_the_highlighter_keeps_how_it_draws`).
fn built_in_styles(tool: Tool, now: &Style) -> Vec<Style> {
    let mut styles = tool.quick_styles();
    if tool == Tool::Highlight {
        styles.iter_mut().for_each(|s| s.freehand = now.freehand);
    }
    styles
}

fn quick_styles(
    ui: &mut Ui,
    ed: &mut Editor,
    settings: &mut Settings,
    tool: Tool,
    style: &mut Style,
    room: f32,
    whole_rows: bool,
) {
    let builtin = built_in_styles(tool, style);
    let custom = custom_styles(settings, tool, style);
    let mut all: Vec<Style> = builtin.iter().chain(custom.iter()).cloned().collect();
    // A style that is not in the list yet is shown as a faded, temporary
    // swatch; its small "+" adds it permanently. So is a selected object's
    // style: one that resizing the image changed was never edited here, and
    // could not be added (`a_selected_objects_new_style_can_be_added`).
    // Not for an object whose tool has no Quick Styles (an image layer): its
    // swatch would be blank.
    let pending = (ed.edited_style_tool == Some(tool)
        || (ed.selected.is_some() && !builtin.is_empty()))
        && !all.contains(style);
    if pending {
        all.push(style.clone());
    }
    // Four swatches per row, sized to the panel (quantized so textures are reused).
    // Fixed tile size: the panel cannot get narrower than four of these
    // (see QUICK_STYLE_ROW_WIDTH), so tiles never shrink.
    let gap = QS_GAP;
    let w = QS_TILE;
    let h = w; // square tiles
    // The style is drawn small in the middle of its tile, like the reference app.
    let inner = (w * 0.74).round();
    let ctx = ui.ctx().clone();
    // Drawn in screen pixels: anew at another scale
    // (`the_style_pictures_are_as_sharp_as_the_screen`).
    let scale = ctx.pixels_per_point();
    let key = hash_styles(&all) ^ (w as u64).rotate_left(32) ^ u64::from(scale.to_bits());
    let needs = ed.swatches.get(&tool).is_none_or(|(k, _)| *k != key);
    if needs {
        let ppp = scale;
        let tex: Vec<_> = all
            .iter()
            .enumerate()
            .map(|(i, s)| {
                // Callouts are drawn at twice the size and shown smaller: their
                // fixed text padding would leave no room for the "A" otherwise.
                // The scene is drawn larger still and made smaller: smooth edges.
                let scene = matches!(tool, Tool::Spotlight | Tool::Magnify);
                let k = match tool {
                    Tool::Callout => 2.0,
                    _ if scene => 4.0,
                    _ => 1.0,
                };
                let o = sample_object(tool, s, inner * ppp * k, inner * ppp * k)?;
                let (pw, ph) = ((inner * ppp * k) as u32, (inner * ppp * k) as u32);
                let img = if scene {
                    let below = if tool == Tool::Spotlight {
                        demo_scene(pw, ph)
                    } else {
                        demo_page(pw, ph, &o)
                    };
                    let large = peekture_render::render_style_swatch_on(&o, &below);
                    let side = ((inner * ppp) as u32).max(1);
                    image::imageops::thumbnail(&large, side, side)
                } else if tool == Tool::Blur {
                    peekture_render::render_style_swatch_on(&o, &demo_backdrop(pw, ph))
                } else {
                    peekture_render::render_style_swatch(&o, pw, ph)
                };
                Some(to_texture(
                    &ctx,
                    &format!("swatch-{tool:?}-{i}"),
                    &img,
                    TextureOptions::LINEAR,
                ))
            })
            .collect::<Vec<_>>()
            .into_iter()
            .flatten()
            .collect();
        ed.swatches.insert(tool, (key, tex));
    }
    let textures = ed
        .swatches
        .get(&tool)
        .map(|(_, t)| t.clone())
        .unwrap_or_default();
    let pal = Palette::get(ui.ctx());
    enum Action {
        Remove(usize),
        MoveFirst(usize),
        Keep,
    }
    let mut action = None;
    // Up to three rows are visible, fewer in a short window so that Tool
    // Properties keeps its room; further rows scroll inside this grid only.
    let rows = all.len().div_ceil(4).max(1) as f32;
    let full = rows * h + (rows - 1.0) * gap + 1.0;
    let pitch = h + gap;
    // Whole rows unless asked otherwise: a sliver of a row looks broken.
    let room = if whole_rows {
        ((room + gap) / pitch).floor() * pitch - gap + 1.0
    } else {
        room
    };
    let max_h = room.min(full);
    if max_h < 1.0 {
        return;
    }
    // The grid starts at the panel's left margin; when there are more styles
    // than fit, a thin grey scroll bar is always shown right of it, like
    // The reference app's. Grid and bar fill the panel's width exactly, whatever the
    // splitter does (wider would widen the panel).
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            let bar = (width - (4.0 * w + 3.0 * gap + 1.0)).max(2.0);
            ui.spacing_mut().scroll = egui::style::ScrollStyle {
                bar_width: bar,
                bar_inner_margin: 0.0,
                bar_outer_margin: 0.0,
                dormant_background_opacity: 0.0,
                active_background_opacity: 0.0,
                interact_background_opacity: 0.0,
                dormant_handle_opacity: 1.0,
                active_handle_opacity: 1.0,
                interact_handle_opacity: 1.0,
                ..egui::style::ScrollStyle::solid()
            };
            ui.set_width(width);
            egui::ScrollArea::vertical()
                .id_salt(("quick-styles", tool))
                .min_scrolled_height(max_h)
                .max_height(max_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(gap, gap);
                        // Exactly four swatches per row.
                        ui.set_max_width(4.0 * w + 3.0 * gap + 1.0);
                        for (i, s) in all.iter().enumerate() {
                            let is_pending = pending && i == all.len() - 1;
                            let is_custom = !is_pending && i >= builtin.len();
                            let selected = s == style;
                            let (rect, resp) =
                                ui.allocate_exact_size(vec2(w, h), egui::Sense::click());
                            let bg = if resp.hovered() && !selected {
                                pal.hover
                            } else {
                                pal.panel // same color as the panel behind it
                            };
                            let p = ui.painter();
                            p.rect_filled(
                                rect,
                                6,
                                if is_pending {
                                    bg.gamma_multiply(0.6)
                                } else {
                                    bg
                                },
                            );
                            if pale(tool, s) {
                                // White ink would vanish on the panel: show it on grey.
                                p.rect_filled(
                                    rect.shrink((w - inner) / 2.0 - 3.0),
                                    5,
                                    Color32::from_gray(110),
                                );
                            }
                            let tint = if is_pending {
                                Color32::from_white_alpha(110)
                            } else {
                                Color32::WHITE
                            };
                            match textures.get(i) {
                                Some(t) => {
                                    let at = rect.shrink((w - inner) / 2.0);
                                    let all = egui::Rect::from_min_max(
                                        egui::pos2(0.0, 0.0),
                                        egui::pos2(1.0, 1.0),
                                    );
                                    let scene = matches!(tool, Tool::Spotlight | Tool::Magnify);
                                    let round = if scene { 4 } else { 0 };
                                    p.add(
                                        egui::epaint::RectShape::filled(at, round, tint)
                                            .with_texture(t.id(), all),
                                    );
                                }
                                None if tool == Tool::Eraser => {
                                    // The brush over its size. The circle's
                                    // area follows the size, up to 200 px.
                                    let ink =
                                        pal.text.gamma_multiply(if is_pending { 0.5 } else { 1.0 });
                                    let t = (s.width / 200.0).clamp(0.0, 1.0).sqrt();
                                    let r = (h * 0.3 * t).max(1.0);
                                    let c = rect.center() - vec2(0.0, h * 0.13);
                                    if r < 2.5 {
                                        p.circle_filled(c, r, ink);
                                    } else {
                                        let fill =
                                            ink.gamma_multiply(0.3 * s.opacity.clamp(0.0, 1.0));
                                        p.circle(c, r, fill, egui::Stroke::new(1.5, ink));
                                    }
                                    // Clear of the "+" of one not saved yet.
                                    let (x, align) = if is_pending {
                                        (rect.left() + 3.0, egui::Align2::LEFT_BOTTOM)
                                    } else {
                                        (c.x, egui::Align2::CENTER_BOTTOM)
                                    };
                                    let label = style_label(tool, s);
                                    let label = if is_pending {
                                        label.trim_end_matches(" px")
                                    } else {
                                        &label
                                    };
                                    p.text(
                                        egui::pos2(x, rect.bottom() - 4.0),
                                        align,
                                        label,
                                        egui::FontId::proportional(10.5),
                                        ink,
                                    );
                                    resp.widget_info(|| {
                                        egui::WidgetInfo::selected(
                                            egui::WidgetType::Button,
                                            true,
                                            selected,
                                            style_label(tool, s),
                                        )
                                    });
                                }
                                None => {
                                    p.text(
                                        rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        style_label(tool, s),
                                        egui::FontId::proportional(11.0),
                                        Color32::from_gray(50).gamma_multiply(if is_pending {
                                            0.5
                                        } else {
                                            1.0
                                        }),
                                    );
                                }
                            }
                            if is_pending {
                                // Dashed outline marks the swatch as not saved yet.
                                let pts = [
                                    rect.left_top(),
                                    rect.right_top(),
                                    rect.right_bottom(),
                                    rect.left_bottom(),
                                    rect.left_top(),
                                ];
                                for (a, b) in pts.iter().zip(pts.iter().skip(1)) {
                                    p.extend(egui::Shape::dashed_line(
                                        &[*a, *b],
                                        egui::Stroke::new(1.0, pal.accent),
                                        4.0,
                                        3.0,
                                    ));
                                }
                                // Small "+" (a quarter of the swatch) in the bottom-right corner.
                                let side = h * 0.4;
                                let plus = egui::Rect::from_min_size(
                                    rect.right_bottom() - vec2(side + 2.0, side + 2.0),
                                    vec2(side, side),
                                );
                                let pr = ui.interact(
                                    plus,
                                    ui.id().with(("qs-add", tool)),
                                    egui::Sense::click(),
                                );
                                let pc = if pr.hovered() {
                                    pal.accent
                                } else {
                                    pal.accent.gamma_multiply(0.85)
                                };
                                ui.painter().circle_filled(plus.center(), side * 0.5, pc);
                                crate::icons::paint(
                                    ui.painter(),
                                    plus.shrink(side * 0.22),
                                    crate::icons::Icon::Plus,
                                    Color32::WHITE,
                                );
                                pr.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::WidgetType::Button,
                                        true,
                                        "Add this style to Quick Styles",
                                    )
                                });
                                if pr.on_hover_text("Add this style to Quick Styles").clicked() {
                                    action = Some(Action::Keep);
                                }
                                crate::dropdown::focus_mark(ui, rect.shrink(3.0), &resp);
                                resp.on_hover_text(
                                    "Current style (not saved) — click + to keep it",
                                );
                                continue;
                            }
                            // Borderless tiles like the reference app; only the selected style gets an outline.
                            if selected {
                                ui.painter().rect_stroke(
                                    rect,
                                    6,
                                    egui::Stroke::new(2.0, pal.accent),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            // The others say what they are where they are drawn.
                            if !matches!(tool, Tool::Eraser | Tool::Spotlight) {
                                resp.widget_info(|| {
                                    let kind = egui::WidgetType::Button;
                                    egui::WidgetInfo::selected(kind, true, selected, "Quick Style")
                                });
                            }
                            // Inside the outline of the selected one.
                            crate::dropdown::focus_mark(ui, rect.shrink(3.0), &resp);
                            let resp = resp.on_hover_text(if is_custom {
                                "Your style — right-click for options"
                            } else {
                                "Quick Style"
                            });
                            if resp.clicked() {
                                *style = s.clone();
                            }
                            crate::dropdown::context_menu(&resp, |ui| {
                                if ui.button("Apply").clicked() {
                                    *style = s.clone();
                                }
                                if is_custom {
                                    if ui.button("Move to front").clicked() {
                                        action = Some(Action::MoveFirst(i - builtin.len()));
                                    }
                                    ui.separator();
                                    if ui.button("Remove from Quick Styles").clicked() {
                                        action = Some(Action::Remove(i - builtin.len()));
                                    }
                                } else {
                                    ui.label(egui::RichText::new("Built-in style").small());
                                }
                            });
                        }
                    });
                });
        });
    });
    let list = settings.custom_quick_styles.entry(tool).or_default();
    match action {
        Some(Action::Keep) => list.push(style.clone()),
        Some(Action::Remove(i)) if i < list.len() => {
            list.remove(i);
        }
        Some(Action::MoveFirst(i)) if i < list.len() => {
            let s = list.remove(i);
            list.insert(0, s);
        }
        _ => {}
    }
}

// ----------------------------------------------------------- cut out

/// Cut Out's Quick Styles: every seam across the image, then
/// every seam down it, twelve tiles; its Tool Properties stay empty.
fn cut_out_styles(ui: &mut Ui, ed: &mut Editor) {
    use peekture_engine::ops::Seam;
    let spacing = ui.spacing().item_spacing;
    ui.spacing_mut().item_spacing.y = 0.0;
    props::header(ui, "Quick Styles", None);
    let pal = Palette::get(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(QS_GAP, QS_GAP);
        // Exactly four tiles per row.
        ui.set_max_width(QUICK_STYLE_ROW_WIDTH + 1.0);
        for vertical in [false, true] {
            for seam in Seam::ALL {
                let name = cut_style_name(vertical, seam);
                let selected = ed.cut_vertical == vertical && ed.cut_seam == seam;
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(QS_TILE, QS_TILE), egui::Sense::click());
                resp.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, &name)
                });
                let p = ui.painter();
                if resp.hovered() && !selected {
                    p.rect_filled(rect, 6, pal.hover);
                }
                paint_cut_tile(p, rect.center(), vertical, seam, &pal);
                if selected {
                    p.rect_stroke(
                        rect,
                        6,
                        egui::Stroke::new(2.0, pal.accent),
                        egui::StrokeKind::Inside,
                    );
                }
                crate::dropdown::focus_mark(ui, rect.shrink(3.0), &resp);
                if resp.on_hover_text(&name).clicked() {
                    ed.cut_vertical = vertical;
                    ed.cut_seam = seam;
                }
            }
        }
    });
    // The reference app leaves 13 px under the last row.
    ui.add_space(13.0);
    props::header_below(ui, "Tool Properties");
    ui.spacing_mut().item_spacing = spacing;
}

/// "Horizontal Sharktooth", or plain "Vertical" for a straight cut.
fn cut_style_name(vertical: bool, seam: peekture_engine::ops::Seam) -> String {
    let dir = if vertical { "Vertical" } else { "Horizontal" };
    match seam {
        peekture_engine::ops::Seam::Straight => dir.to_owned(),
        s => format!("{dir} {}", s.name()),
    }
}

/// A torn paper edge for the Tear tiles, the same on both parts so they
/// read as one sheet ripped apart: sharp teeth of uneven height (−1…1)
/// at `u` (0…1) along the cut. The real tear is random and too fine to
/// read at tile size.
fn ripped(u: f32) -> f32 {
    const TEETH: [f32; 8] = [0.0, 1.0, -0.3, 0.4, -1.0, 0.7, -0.5, 0.2];
    let x = u.clamp(0.0, 1.0) * (TEETH.len() - 1) as f32;
    let i = x.floor() as usize;
    let a = TEETH.get(i).copied().unwrap_or(0.0);
    let b = TEETH.get(i + 1).copied().unwrap_or(a);
    a + (b - a) * (x - i as f32)
}

/// A Cut Out tile: the two parts of a small picture, tinted with the accent,
/// and the cut between them, drawn with the seam's own shape.
fn paint_cut_tile(
    p: &egui::Painter,
    center: egui::Pos2,
    vertical: bool,
    seam: peekture_engine::ops::Seam,
    pal: &Palette,
) {
    use peekture_engine::ops::Seam;
    // A 32 × 26 picture, cut in the middle.
    let (len, depth) = if vertical { (26.0, 32.0) } else { (32.0, 26.0) };
    let (half_gap, swing) = match seam {
        Seam::Straight => (2.5, 0.0),
        Seam::Fade => (3.0, 0.0),
        Seam::Tear => (5.0, 4.0),
        _ => (3.5, 2.0),
    };
    // Enough of the pattern to read at this size.
    let span = match seam {
        Seam::Sharktooth => 4.0 * seam.period(),
        Seam::Saw => 3.0 * seam.period(),
        Seam::Wave => 2.0 * seam.period(),
        _ => 25.0,
    };
    // Normalised edge offsets (−1…1) at `u` (0…1) along the cut.
    let edge = |u: f32| {
        if seam == Seam::Tear {
            let f = ripped(u);
            return (f, f);
        }
        let a = seam.amplitude();
        if a <= 0.0 {
            return (0.0, 0.0);
        }
        let half = seam.gap() / 2.0;
        let (e1, e2) = seam.edges(u * span, 3);
        ((e1 + half) / a, (e2 - half) / a)
    };
    let at = |along: f32, across: f32| {
        let (x, y) = if vertical {
            (across - depth / 2.0, along - len / 2.0)
        } else {
            (along - len / 2.0, across - depth / 2.0)
        };
        center + vec2(x, y)
    };
    let mid = depth / 2.0;
    let steps = (len * 2.0) as usize;
    let edges: Vec<(f32, f32, f32)> = (0..=steps)
        .map(|k| {
            let along = len * k as f32 / steps as f32;
            let (f1, f2) = edge(along / len);
            (
                along,
                mid - half_gap + swing * f1,
                mid + half_gap + swing * f2,
            )
        })
        .collect();
    // The two parts: one mesh each, a strip from the picture's border to the
    // seam (thin rectangles would leave hairline gaps between them), tinted
    // with the accent. Fade: each part fades out towards the cut.
    let fill = pal.accent.gamma_multiply(0.28);
    let faded = if seam == Seam::Fade {
        Color32::TRANSPARENT
    } else {
        fill
    };
    let mut mesh = egui::Mesh::default();
    for (outer, first) in [(0.0, true), (depth, false)] {
        let base = mesh.vertices.len() as u32;
        for e in &edges {
            let seam_at = if first { e.1 } else { e.2 };
            mesh.colored_vertex(at(e.0, outer), fill);
            mesh.colored_vertex(at(e.0, seam_at), faded);
        }
        for k in 0..edges.len().saturating_sub(1) as u32 {
            let i = base + 2 * k;
            mesh.add_triangle(i, i + 1, i + 2);
            mesh.add_triangle(i + 1, i + 3, i + 2);
        }
    }
    p.add(mesh);
    // The cut edges in the accent; no frame round the picture.
    if seam != Seam::Fade {
        for first in [true, false] {
            let line: Vec<egui::Pos2> = edges
                .iter()
                .map(|e| at(e.0, if first { e.1 } else { e.2 }))
                .collect();
            // A tear a little heavier, so its uneven teeth read at this size.
            let w = if seam == Seam::Tear { 1.8 } else { 1.5 };
            p.add(egui::Shape::line(line, egui::Stroke::new(w, pal.accent)));
        }
    }
}

// ----------------------------------------------------------- tool props

/// "Label [colour ▾]": the same colour popup as the tools'.
fn color_row(ui: &mut Ui, label: &str, c: &mut Color, allow_none: bool) {
    props::row(ui, label, |ui| {
        props::color_button(ui, label, c, allow_none);
    });
}

/// An effect setting's row: the tools' slider row, which keeps a value
/// outside the range (a border a resize made wider, corners rounder than a
/// crop's half side) until the user changes it
/// (`the_effects_panel_leaves_the_settings_it_shows_alone`).
fn slider(ui: &mut Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>) {
    props::slider_row(ui, label, v, range, "px", true);
}

/// How many times further the sliders for sizes in pixels go than on a Full
/// HD image, by the long side of the open one: the widest arrow there was,
/// 40 px, is a hairline on an image 8000 px wide
/// (`the_size_sliders_go_further_on_a_large_image`).
fn size_scale(ed: &Editor) -> f32 {
    const FULL_HD: f32 = 1920.0;
    let side = ed.doc().map_or(0, |d| d.width().max(d.height()));
    (side as f32 / FULL_HD).max(1.0)
}

/// The end of a slider that ends at `max` on a Full HD image, never past
/// `limit`, the most a command accepts or the renderer draws.
fn size_max(scale: f32, max: f32, limit: f32) -> f32 {
    (max * scale).round().min(limit)
}

fn font_controls(ui: &mut Ui, ed: &mut Editor, s: &mut Style) {
    if ed.font_families.is_empty() {
        let mut eng = peekture_render::TextEngine::global()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        ed.font_families = eng.families();
    }
    // "Font [family ▾] [text color ▾]", then the size (the reference app's order).
    props::row(ui, "Font", |ui| {
        let gap = ui.spacing().item_spacing.x;
        let width = (ui.available_width() - 46.0 - 2.0 * gap - 8.0).clamp(60.0, 200.0);
        let current = s.font_family.clone();
        dropdown(ui, "font-family", &current, width, |ui| {
            for f in &ed.font_families {
                ui.selectable_value(&mut s.font_family, f.clone(), f);
            }
        });
        props::color_button(ui, "text-color", &mut s.text_color, false);
    });
    let max = size_max(size_scale(ed), 160.0, MAX_FONT_SIZE);
    props::slider_row(ui, "Font Size", &mut s.font_size, 6.0..=max, "", true);
}

/// The folding "Advanced" group of Text and Callout: text style, alignment,
/// opacity, padding, line style. Its open state is remembered per tool.
fn advanced(ui: &mut Ui, id: &str, s: &mut Style) {
    let planned = crate::roadmap::TEMPLATES;
    // Its rows line up with the rows above it, not indented (a zero indent
    // would also take the arrow's room, drawing it over the label).
    egui::CollapsingHeader::new("Advanced")
        .id_salt(("advanced", id))
        .default_open(false)
        .show_unindented(ui, |ui| {
            props::row(ui, "Style", |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.toggle_value(&mut s.bold, RichText::new(" B ").strong())
                    .on_hover_text("Bold");
                ui.toggle_value(&mut s.italic, RichText::new(" I ").italics())
                    .on_hover_text("Italic");
                ui.add_enabled(false, egui::Button::new(RichText::new(" U ").underline()))
                    .on_disabled_hover_text(format!("Underline: {}", planned.hover()));
            });
            planned_row(ui, "Alignment", planned);
            opacity_row(ui, s);
            planned_row(ui, "Padding", planned);
            props::row(ui, "Line Style", |ui| {
                let w = (ui.available_width() - 2.0).clamp(60.0, 220.0);
                props::line_style_picker(ui, &mut s.dashed, &mut s.dotted, w);
            });
            planned_check(ui, "Shaded", planned);
        });
}

/// A property row that a later milestone brings: label and "(Milestone N)".
fn planned_row(ui: &mut Ui, label: &str, planned: crate::roadmap::Planned) {
    let dim = Palette::get(ui.ctx()).text_dim;
    ui.add_enabled_ui(false, |ui| {
        props::row(ui, label, |ui| {
            ui.label(RichText::new(format!("Milestone {}", planned.milestone)).color(dim));
        });
    })
    .response
    .on_disabled_hover_text(planned.hover());
}

/// A disabled checkbox for a later milestone.
fn planned_check(ui: &mut Ui, label: &str, planned: crate::roadmap::Planned) {
    props::unlabelled(ui, |ui| {
        ui.add_enabled(
            false,
            crate::theme::Checkbox::new(&mut false, planned.label(label)),
        )
        .on_disabled_hover_text(planned.hover());
    });
}

fn opacity_row(ui: &mut Ui, s: &mut Style) {
    percent_row(ui, "Opacity", &mut s.opacity, 1.0, 5.0..=100.0);
}

/// A slider row showing `x` as a percentage of `full`. The number is written
/// back only when the user changes it: `x * 100 / 100` is not always `x` in
/// floating point, and a rounded write-back made selecting an object change
/// its style (`selecting_an_object_leaves_its_style_alone`), and showing a
/// watermark change it (`the_effects_panel_leaves_the_settings_it_shows_alone`).
fn percent_row(
    ui: &mut Ui,
    label: &str,
    x: &mut f32,
    full: f32,
    range: std::ops::RangeInclusive<f32>,
) {
    let was = *x / full * 100.0;
    let mut pct = was;
    props::slider_row(ui, label, &mut pct, range, "%", true);
    if pct != was {
        *x = pct / 100.0 * full;
    }
}

fn tool_properties(ui: &mut Ui, ed: &mut Editor, tool: Tool, s: &mut Style) {
    use props::ColorTile::{Fill, Outline, Solid};
    let all_shapes = [
        ShapeKind::Rectangle,
        ShapeKind::RoundedRectangle,
        ShapeKind::Ellipse,
        ShapeKind::Triangle,
    ];
    // For the sliders that set a width.
    let scale = size_scale(ed);
    let width_max = |max| size_max(scale, max, MAX_WIDTH);
    let outline_max = width_max(20.0);
    match tool {
        Tool::Arrow | Tool::Line => {
            props::tile_row(ui, |ui| {
                props::color_tile(ui, "Color", &mut s.stroke, Solid, false);
                props::shadow_tile(ui, &mut s.shadow, &mut s.shadow_dir);
            });
            props::group_separator(ui);
            // Start cap, line, end cap across the panel, as in the reference app.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;
                let w = props::LINE_W.min(ui.available_width() - 2.0 * props::CAP_W - 15.0);
                let used = 2.0 * props::CAP_W + w + 14.0;
                ui.add_space(((ui.available_width() - used) / 2.0).max(0.0).floor());
                props::cap_picker(ui, &mut s.start_cap, false, "start");
                props::line_style_picker(ui, &mut s.dashed, &mut s.dotted, w);
                props::cap_picker(ui, &mut s.end_cap, true, "end");
            });
            ui.add_space(4.0);
            props::slider_row(ui, "Width", &mut s.width, 1.0..=width_max(40.0), "", true);
            opacity_row(ui, s);
            props::slider_row(
                ui,
                "Start Size",
                &mut s.start_size,
                1.0..=8.0,
                "",
                s.start_cap != ArrowCap::None,
            );
            props::slider_row(
                ui,
                "End Size",
                &mut s.end_size,
                1.0..=8.0,
                "",
                s.end_cap != ArrowCap::None,
            );
            planned_check(ui, "Bezier Curve", crate::roadmap::SMART_TOOLS);
        }
        Tool::Shape => {
            props::tile_row(ui, |ui| {
                props::color_tile(ui, "Fill", &mut s.fill, Fill, true);
                props::color_tile(ui, "Outline", &mut s.stroke, Outline, true);
                props::shape_tile(ui, "Shape", &mut s.shape, &all_shapes);
                props::shadow_tile(ui, &mut s.shadow, &mut s.shadow_dir);
            });
            props::group_separator(ui);
            props::slider_row(
                ui,
                "Thickness",
                &mut s.width,
                0.0..=width_max(40.0),
                "",
                true,
            );
            opacity_row(ui, s);
            props::row(ui, "Line Style", |ui| {
                let w = (ui.available_width() - 2.0).clamp(60.0, 220.0);
                props::line_style_picker(ui, &mut s.dashed, &mut s.dotted, w);
            });
        }
        Tool::Text => {
            props::tile_row(ui, |ui| {
                props::color_tile(ui, "Fill", &mut s.fill, Fill, true);
                props::color_tile(ui, "Outline", &mut s.stroke, Outline, true);
                props::shadow_tile(ui, &mut s.shadow, &mut s.shadow_dir);
            });
            props::group_separator(ui);
            font_controls(ui, ed, s);
            props::slider_row(
                ui,
                "Outline Width",
                &mut s.width,
                0.0..=outline_max,
                "",
                true,
            );
            props::group_separator(ui);
            advanced(ui, "text", s);
        }
        Tool::Callout => {
            props::tile_row(ui, |ui| {
                props::color_tile(ui, "Fill", &mut s.fill, Fill, true);
                props::color_tile(ui, "Outline", &mut s.stroke, Outline, true);
                props::callout_tile(ui, &mut s.callout);
                props::shadow_tile(ui, &mut s.shadow, &mut s.shadow_dir);
            });
            props::group_separator(ui);
            font_controls(ui, ed, s);
            props::slider_row(
                ui,
                "Outline Width",
                &mut s.width,
                0.0..=outline_max,
                "",
                true,
            );
            if s.callout.tail() == CalloutTail::Wedge && s.callout != CalloutShape::ArrowPointer {
                props::group_separator(ui);
                props::row(ui, "Pointer Style", |ui| {
                    props::pointer_picker(ui, &mut s.pointer)
                });
                planned_row(ui, "Pointer Color", crate::roadmap::TEMPLATES);
                planned_row(ui, "Pointer Size", crate::roadmap::TEMPLATES);
            }
            props::group_separator(ui);
            advanced(ui, "callout", s);
        }
        Tool::Step => {
            props::tile_row(ui, |ui| {
                props::color_tile(ui, "Fill", &mut s.fill, Fill, true);
                props::color_tile(ui, "Outline", &mut s.stroke, Outline, true);
                props::shape_tile_named(
                    ui,
                    "Shape",
                    &mut s.step_shape,
                    &[
                        (ShapeKind::Ellipse, "Circle"),
                        (ShapeKind::Rectangle, "Square"),
                        (ShapeKind::RoundedRectangle, "Rounded Square"),
                        (ShapeKind::Drop, "Raindrop"),
                    ],
                );
                props::shadow_tile(ui, &mut s.shadow, &mut s.shadow_dir);
            });
            props::group_separator(ui);
            // "Labels [A, B, C ▾] [text color ▾]", like the Font row.
            props::row(ui, "Labels", |ui| {
                let gap = ui.spacing().item_spacing.x;
                let width = (ui.available_width() - 46.0 - 2.0 * gap - 8.0).clamp(60.0, 200.0);
                let current = s.step_label.name();
                dropdown(ui, "step-labels", current, width, |ui| {
                    for l in StepLabel::ALL {
                        ui.selectable_value(&mut s.step_label, l, l.name());
                    }
                });
                props::color_button(ui, "step-text-color", &mut s.text_color, false);
            });
            opacity_row(ui, s);
            step_number(ui, ed);
        }
        Tool::Stamp => {
            ui.horizontal_wrapped(|ui| {
                for k in StampKind::ALL {
                    ui.selectable_value(&mut s.stamp, k, k.name());
                }
            });
            ui.add_space(6.0);
            props::tile_row(ui, |ui| {
                props::shadow_tile(ui, &mut s.shadow, &mut s.shadow_dir)
            });
            props::group_separator(ui);
            opacity_row(ui, s);
        }
        Tool::Pen => {
            props::tile_row(ui, |ui| {
                props::color_tile(ui, "Color", &mut s.stroke, Solid, false);
                props::shadow_tile(ui, &mut s.shadow, &mut s.shadow_dir);
            });
            props::group_separator(ui);
            props::slider_row(
                ui,
                "Width",
                &mut s.width,
                1.0..=width_max(40.0),
                " pt",
                true,
            );
            opacity_row(ui, s);
        }
        Tool::Highlight => {
            props::tile_row(ui, |ui| {
                props::color_tile(ui, "Color", &mut s.stroke, Solid, false)
            });
            props::group_separator(ui);
            // How the next mark is drawn: one already there stays what it is.
            if ed.selected.is_none() {
                props::row(ui, "Freehand", |ui| {
                    crate::theme::toggle_switch(ui, &mut s.freehand, true)
                        .on_hover_text("Draw a stroke instead of a rectangle");
                });
            }
            if s.freehand {
                props::slider_row(
                    ui,
                    "Width",
                    &mut s.width,
                    4.0..=width_max(80.0),
                    " pt",
                    true,
                );
            }
            opacity_row(ui, s);
        }
        Tool::Blur => {
            props::tile_row(ui, |ui| {
                let was = s.blur;
                props::blur_tile(ui, &mut s.blur);
                // Solid covers in black; there is no colour to choose.
                if s.blur != was && s.blur == BlurMode::Solid {
                    s.fill = Color::BLACK;
                }
                props::shape_tile(
                    ui,
                    "Shape",
                    &mut s.shape,
                    &[ShapeKind::Rectangle, ShapeKind::Ellipse],
                );
            });
            if s.blur != BlurMode::Solid {
                props::group_separator(ui);
                props::slider_row(
                    ui,
                    "Intensity",
                    &mut s.intensity,
                    2.0..=size_max(scale, crate::ocr_ui::MAX_BLUR, MAX_INTENSITY),
                    "",
                    true,
                );
            }
        }
        Tool::Spotlight => {
            props::tile_row(ui, |ui| {
                props::color_tile(ui, "Outline", &mut s.stroke, Outline, true);
                props::shape_tile(
                    ui,
                    "Shape",
                    &mut s.shape,
                    &[ShapeKind::Rectangle, ShapeKind::Ellipse, ShapeKind::Polygon],
                );
            });
            props::group_separator(ui);
            // With less, it looks like an empty shape.
            percent_row(ui, "Dim", &mut s.dim, 1.0, 5.0..=100.0);
            props::slider_row(ui, "Thickness", &mut s.width, 0.0..=outline_max, "", true);
            if s.shape == ShapeKind::Polygon && ed.selected.is_none() {
                props::group_separator(ui);
                ui.label(selecting::POLYGON_HELP);
            }
        }
        Tool::Magnify => {
            props::tile_row(ui, |ui| {
                props::color_tile(ui, "Outline", &mut s.stroke, Outline, true);
                props::shape_tile(
                    ui,
                    "Shape",
                    &mut s.shape,
                    &[ShapeKind::Ellipse, ShapeKind::Rectangle],
                );
                props::lens_tile(ui, &mut s.lens_apart);
            });
            props::group_separator(ui);
            percent_row(ui, "Zoom", &mut s.zoom, 1.0, 100.0..=800.0);
            props::slider_row(ui, "Thickness", &mut s.width, 0.0..=outline_max, "", true);
        }
        Tool::Fill => {
            props::tile_row(ui, |ui| {
                props::color_tile(ui, "Color", &mut s.fill, Solid, false)
            });
            props::group_separator(ui);
            props::slider_row(ui, "Tolerance", &mut s.intensity, 0.0..=128.0, "", true);
        }
        Tool::Eraser => {
            props::slider_row(
                ui,
                "Size",
                &mut s.width,
                1.0..=width_max(200.0),
                " px",
                true,
            );
            // Below 100 % it fades the pixels toward the canvas colour.
            opacity_row(ui, s);
            props::unlabelled(ui, |ui| {
                ui.add(crate::theme::Checkbox::new(
                    &mut s.antialias,
                    "Anti-aliasing",
                ))
                .on_hover_text("A soft edge instead of a hard, pixel-sharp one");
            });
        }
        _ => {
            // Image layers (moved selections, pastes).
            props::tile_row(ui, |ui| {
                props::shadow_tile(ui, &mut s.shadow, &mut s.shadow_dir)
            });
            props::group_separator(ui);
            opacity_row(ui, s);
            if ed.tool == Tool::Selection {
                props::group_separator(ui);
                selecting::options_ui(ui, ed);
            }
        }
    }
}

/// The number of the selected step, or of the next one: a step just placed is
/// not selected, and the box vanished with every press
/// (`the_number_box_stays_and_sets_the_next_step`).
fn step_number(ui: &mut Ui, ed: &mut Editor) {
    let selected = ed.selected;
    let number = match ed.selected_object().map(|o| &o.kind) {
        Some(ObjectKind::Step { number, .. }) => *number,
        Some(_) => return,
        None => match ed.tab() {
            Some(t) => t.next_step_number(),
            None => return,
        },
    };
    let mut n = number;
    // A box of its own for each: one being typed in when another step is
    // selected would hand its text on to that one.
    ui.push_id(("step-number", selected), |ui| {
        ui.horizontal(|ui| {
            ui.add_sized(vec2(70.0, 20.0), egui::Label::new("Number"));
            // Roman numerals go to 3999; a step numbered beyond the box (the
            // next after 999, or from a file) keeps its number until changed.
            // Set while typing, not on Enter: a press that selects another
            // step takes this box away, and what was typed with it.
            let r = ui.add(crate::theme::drag_value(&mut n, 0..=3999));
            if r.changed() && n != number {
                if let Some(id) = selected {
                    ed.set_step_number(id, n);
                } else if let Some(t) = ed.tab_mut() {
                    t.set_next_step_number(n);
                }
            }
            if !r.has_focus() && !r.dragged() {
                ed.end_number_edit();
            }
        });
    });
}

// ----------------------------------------------------------- effects

fn effects(ui: &mut Ui, ed: &mut Editor) {
    let planned = crate::roadmap::TEMPLATES;
    props::header(ui, "Quick Effects", None);
    ui.add_enabled(
        false,
        egui::Label::new(planned.label("Ready-made effect sets")),
    )
    .on_disabled_hover_text(planned.hover());
    ui.add_space(8.0);
    props::header(ui, "Effects", None);
    let Some(doc) = ed.doc() else {
        ui.label("Open a capture to apply effects.");
        return;
    };
    let mut fx = doc.effects.clone();
    let mut radius = doc.corner_radius;
    let mut canvas = doc.canvas_color;
    let (fx0, r0, c0) = (fx.clone(), radius, canvas);
    let scale = size_scale(ed);
    let frame_max = size_max(scale, 60.0, MAX_WIDTH);
    // The most the renderer blurs a shadow by.
    let shadow_blur_max = size_max(scale, 60.0, 200.0);

    collapsing(ui, "Canvas", true, |ui| {
        // Up to half the shorter side: then the short sides are fully round.
        let max = (doc.width().min(doc.height()) as f32 / 2.0)
            .floor()
            .max(1.0);
        slider(ui, "Corners", &mut radius, 0.0..=max);
        color_row(ui, "Canvas", &mut canvas, true);
    });

    type Make = fn() -> Effect;
    let catalog: [(&str, Make); 9] = [
        ("Border", || Effect::Border {
            width: 6.0,
            color: Color::rgb(64, 64, 64),
        }),
        ("Shadow", || Effect::Shadow {
            offset: 8.0,
            blur: 16.0,
            color: Color::rgba(0, 0, 0, 140),
        }),
        ("Edges", || Effect::TornEdge {
            size: 14.0,
            top: false,
            right: false,
            bottom: true,
            left: false,
        }),
        ("Grayscale", || Effect::Grayscale),
        ("Sepia", || Effect::Sepia),
        ("Invert", || Effect::Invert),
        ("Color Adjustments", || Effect::ColorAdjust {
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
        }),
        ("Capture Info", || Effect::CaptureInfo {
            text: String::new(),
        }),
        ("Watermark", || Effect::Watermark {
            text: "CONFIDENTIAL".into(),
            opacity: 0.25,
            diagonal: true,
        }),
    ];
    let source = doc.meta.source.clone();
    let captured = doc.meta.captured_at.clone();
    let dates = crate::dates::Dates::get(ui.ctx());
    // Switch an effect on (with its defaults) or off.
    let set = |fx: &mut Vec<Effect>, name: &str, on: bool| {
        let idx = fx.iter().position(|e| e.name() == name);
        match (on, idx) {
            (true, None) => {
                let Some((_, make)) = catalog.iter().find(|(n, _)| *n == name) else {
                    return;
                };
                let mut e = make();
                if let Effect::CaptureInfo { text } = &mut e {
                    let at = captured.as_deref().and_then(peekture_library::time::parse);
                    let shown = at.map(|at| dates.date_and_time(&at)).or(captured.clone());
                    *text = [shown, source.clone()]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join("  ·  ");
                    if text.is_empty() {
                        *text = dates.date_and_time(&peekture_library::time::now());
                    }
                }
                fx.push(e);
            }
            (false, Some(i)) => {
                fx.remove(i);
            }
            _ => {}
        }
    };
    // One row per effect, like the reference app's list; a row opens its settings.
    enum Row {
        One(&'static str, EffectIcon),
        Filters,
        Planned(&'static str, EffectIcon),
    }
    let rows = [
        Row::One("Border", EffectIcon::Border),
        Row::One("Edges", EffectIcon::Edges),
        Row::One("Capture Info", EffectIcon::CaptureInfo),
        Row::Planned("Perspective", EffectIcon::Perspective),
        Row::Planned("Page Curl", EffectIcon::PageCurl),
        Row::One("Shadow", EffectIcon::Shadow),
        Row::Filters,
        Row::One("Color Adjustments", EffectIcon::ColorAdjust),
        Row::Planned("Color Replacement", EffectIcon::ColorReplace),
        Row::Planned("Spotlight & Magnify", EffectIcon::SpotlightMagnify),
        Row::One("Watermark", EffectIcon::Watermark),
    ];
    for row in rows {
        match row {
            Row::Planned(name, icon) => {
                effect_row(ui, icon, &planned.label(name), false, false)
                    .1
                    .on_disabled_hover_text(planned.hover());
            }
            Row::Filters => {
                let names = ["Grayscale", "Sepia", "Invert"];
                let active = names.iter().any(|n| fx.iter().any(|e| e.name() == *n));
                if effect_row(ui, EffectIcon::Filters, "Filters", active, true).0 {
                    ui.indent("filters", |ui| {
                        for n in names {
                            let mut on = fx.iter().any(|e| e.name() == n);
                            if crate::theme::checkbox(ui, &mut on, n).changed() {
                                set(&mut fx, n, on);
                            }
                        }
                    });
                }
            }
            Row::One(name, icon) => {
                let active = fx.iter().any(|e| e.name() == name);
                if !effect_row(ui, icon, name, active, true).0 {
                    continue;
                }
                ui.indent(name, |ui| {
                    let mut on = active;
                    ui.horizontal(|ui| {
                        ui.add_sized(vec2(70.0, 20.0), egui::Label::new("Apply"));
                        if crate::theme::toggle_switch(ui, &mut on, true).changed() {
                            set(&mut fx, name, on);
                        }
                    });
                    let Some(e) = fx.iter_mut().find(|e| e.name() == name) else {
                        return;
                    };
                    match e {
                        Effect::Border { width, color } => {
                            slider(ui, "Width", width, 1.0..=frame_max);
                            color_row(ui, "Color", color, false);
                        }
                        Effect::Shadow {
                            offset,
                            blur,
                            color,
                        } => {
                            slider(ui, "Offset", offset, 0.0..=frame_max);
                            slider(ui, "Blur", blur, 0.0..=shadow_blur_max);
                            color_row(ui, "Color", color, false);
                            let was = f32::from(color.a);
                            let mut a = was;
                            percent_row(ui, "Opacity", &mut a, 255.0, 5.0..=100.0);
                            if a != was {
                                color.a = a.round().clamp(13.0, 255.0) as u8;
                            }
                        }
                        Effect::TornEdge {
                            size,
                            top,
                            right,
                            bottom,
                            left,
                        } => {
                            slider(ui, "Size", size, 4.0..=frame_max);
                            ui.horizontal_wrapped(|ui| {
                                crate::theme::checkbox(ui, top, "Top");
                                crate::theme::checkbox(ui, right, "Right");
                                crate::theme::checkbox(ui, bottom, "Bottom");
                                crate::theme::checkbox(ui, left, "Left");
                            });
                        }
                        Effect::ColorAdjust {
                            brightness,
                            contrast,
                            saturation,
                        } => {
                            // -1 to 1, shown as -100 % to 100 %.
                            for (label, v) in [
                                ("Brightness", brightness),
                                ("Contrast", contrast),
                                ("Saturation", saturation),
                            ] {
                                percent_row(ui, label, v, 1.0, -100.0..=100.0);
                            }
                        }
                        Effect::CaptureInfo { text } => {
                            ui.text_edit_singleline(text);
                        }
                        Effect::Watermark {
                            text,
                            opacity,
                            diagonal,
                        } => {
                            ui.text_edit_singleline(text);
                            crate::theme::checkbox(ui, diagonal, "Diagonal");
                            percent_row(ui, "Opacity", opacity, 1.0, 5.0..=100.0);
                        }
                        _ => {}
                    }
                });
            }
        }
    }

    // The first effect or rounding on a capture with nothing drawn on it
    // needs a rendered copy of it.
    if (fx != fx0 || radius != r0 || canvas != c0) && super::canvas::room_for_first_object(ed) {
        // As with the diamond: Ctrl+Z is for this now, not for the text.
        ed.commit_text_edit();
        ed.begin_style_edit();
        if let Some(t) = ed.tab_mut() {
            t.doc.effects = fx;
            t.doc.corner_radius = radius;
            t.doc.canvas_color = canvas;
            t.previewed();
        }
    }
}

/// A row of the effects list: its icon, on the accent colour when the effect is
/// on, its name and ▾ / ▴; a planned effect has nothing to open. Returns whether
/// it is open, and its response.
fn effect_row(
    ui: &mut Ui,
    icon: EffectIcon,
    name: &str,
    active: bool,
    enabled: bool,
) -> (bool, egui::Response) {
    let pal = Palette::get(ui.ctx());
    let id = ui.id().with(("fx-row", name));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false) && enabled;
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    let p = ui.painter();
    if resp.hovered() && enabled {
        p.rect_filled(rect.expand2(vec2(props::PANEL_MARGIN, 0.0)), 0, pal.hover);
    }
    let color = if enabled { pal.text } else { pal.text_dim };
    // On: the icon lies on the accent colour.
    let at = egui::Rect::from_center_size(rect.left_center() + vec2(12.0, 0.0), vec2(24.0, 24.0));
    if active {
        p.rect_filled(at, 5, pal.accent);
    }
    let ink = if active { pal.on_accent } else { color };
    icons::paint(p, at.shrink(3.0), Icon::Effect(icon), ink);
    p.text(
        rect.left_center() + vec2(32.0, 0.0),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(13.5),
        color,
    );
    if !enabled {
        return (open, resp);
    }
    let c = rect.right_center() - vec2(10.0, 0.0);
    let tri = if open {
        vec![c + vec2(-4.0, 2.0), c + vec2(4.0, 2.0), c + vec2(0.0, -2.5)]
    } else {
        vec![
            c + vec2(-4.0, -2.0),
            c + vec2(4.0, -2.0),
            c + vec2(0.0, 2.5),
        ]
    };
    p.add(egui::Shape::convex_polygon(tri, color, egui::Stroke::NONE));
    (open, resp)
}

/// A mountain with snow on its top, a smaller one, the sun and a meadow: a
/// bright subject in the middle to put a spotlight on.
fn demo_scene(w: u32, h: u32) -> image::RgbaImage {
    image::RgbaImage::from_fn(w.max(1), h.max(1), |x, y| {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        // How far below the slopes of a mountain.
        let under = |top: (f32, f32), steep: f32| v - top.1 - (u - top.0).abs() * steep;
        let peak = under((0.5, 0.3), 1.25);
        // The snow ends in three teeth.
        let snow = 0.15 + 0.05 * (((u - 0.5) * 9.0 + 0.5).rem_euclid(1.0) * 2.0 - 1.0).abs();
        let [r, g, b] = if v > 0.8 {
            [104, 184, 96]
        } else if peak > 0.0 && v - 0.3 < snow {
            [255, 255, 255]
        } else if peak > 0.0 {
            if u < 0.5 {
                [92, 118, 168]
            } else {
                [66, 88, 136]
            }
        } else if under((0.84, 0.48), 1.0) > 0.0 {
            [134, 160, 200]
        } else if (u - 0.24).hypot(v - 0.25) < 0.11 {
            [255, 190, 30]
        } else {
            [150, 208, 250]
        };
        image::Rgba([r, g, b, 255])
    })
}

/// A page of text with one small letter to be read, where magnifier `o`
/// enlarges it: how large it gets tells one zoom from another.
fn demo_page(w: u32, h: u32, o: &Object) -> image::RgbaImage {
    let (wf, hf) = (w as f32, h as f32);
    let at = match &o.kind {
        ObjectKind::Magnify {
            source: Some(part), ..
        } => part.center(),
        _ => Pt::new(wf * 0.5, hf * 0.5),
    };
    let page = image::RgbaImage::from_fn(w.max(1), h.max(1), |x, y| {
        let (x, y) = (x as f32, y as f32);
        let (u, v) = (x / wf, y / hf);
        let letter = (x - at.x).abs() < wf * 0.17 && (y - at.y).abs() < hf * 0.15;
        let line = (v - 0.1).rem_euclid(0.19) < 0.075 && v < 0.95 && u > 0.08 && u < 0.92;
        image::Rgba(if line && !letter {
            [150, 168, 196, 255]
        } else {
            [226, 236, 248, 255]
        })
    });
    let size = hf * 0.24;
    let letter = Object {
        id: 0,
        cut: false,
        // A step without a badge: its number is centred on a point.
        kind: ObjectKind::Step {
            center: at,
            number: 1,
            turn: Object::STEP_TURN,
            stretch: None,
        },
        style: Style {
            step_label: StepLabel::UpperLetters,
            text_color: Color::rgb(20, 60, 140),
            fill: Color::TRANSPARENT,
            stroke: Color::TRANSPARENT,
            font_size: size,
            shadow: false,
            ..Tool::Step.default_style()
        },
    };
    peekture_render::render_style_swatch_on(&letter, &page)
}

/// A tiny fake screenshot (text lines and a picture) to preview blur
/// styles on.
fn demo_backdrop(w: u32, h: u32) -> image::RgbaImage {
    let mut img =
        image::RgbaImage::from_pixel(w.max(1), h.max(1), image::Rgba([250, 250, 252, 255]));
    let (wf, hf) = (w as f32, h as f32);
    let line_h = (hf * 0.09).max(2.0);
    let lengths = [0.55, 0.45, 0.6, 0.35, 0.5];
    for (i, len) in lengths.iter().enumerate() {
        let y0 = (hf * 0.14 + i as f32 * hf * 0.16) as u32;
        let x1 = (wf * 0.08 + wf * len) as u32;
        for y in y0..(y0 + line_h as u32).min(h) {
            for x in (wf * 0.08) as u32..x1.min(w) {
                img.put_pixel(x, y, image::Rgba([60, 64, 72, 255]));
            }
        }
    }
    // A colorful "picture" on the right.
    let (px0, py0, px1, py1) = (
        (wf * 0.68) as u32,
        (hf * 0.18) as u32,
        (wf * 0.92) as u32,
        (hf * 0.82) as u32,
    );
    for y in py0..py1.min(h) {
        for x in px0..px1.min(w) {
            let t = (y - py0) as f32 / (py1 - py0).max(1) as f32;
            img.put_pixel(
                x,
                y,
                image::Rgba([
                    (40.0 + 200.0 * t) as u8,
                    120,
                    (230.0 - 150.0 * t) as u8,
                    255,
                ]),
            );
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At 72 % display scale and below, a tile is so low that the bounds of
    /// the text size crossed, and the side panel panicked every frame.
    #[test]
    fn a_sample_fits_any_tile() {
        for tool in Tool::ALL {
            for side in [0.0, 1.0, 20.0, 29.0, 40.0, 120.0] {
                let Some(o) = sample_object(tool, &Style::default(), side, side) else {
                    continue;
                };
                let size = o.style.font_size;
                let fits = size <= side * 0.34 + 0.01 || tool == Tool::Step;
                assert!(fits, "{tool:?} {side}: {size}");
            }
        }
    }

    #[test]
    fn a_colour_of_the_highlighter_keeps_how_it_draws() {
        let mut now = Tool::Highlight.default_style();
        let mut settings = Settings::default();
        settings
            .custom_quick_styles
            .insert(Tool::Highlight, vec![now.clone()]);
        for freehand in [false, true] {
            now.freehand = freehand;
            let own = custom_styles(&settings, Tool::Highlight, &now);
            assert_eq!(own, [now.clone()]);
            let styles = built_in_styles(Tool::Highlight, &now);
            assert!(styles.contains(&now), "not shown as chosen");
            for s in styles {
                assert_eq!((s.freehand, s.opacity), (freehand, 0.75));
                let kind = sample_object(Tool::Highlight, &s, 60.0, 60.0).unwrap().kind;
                let stroke = matches!(kind, ObjectKind::Highlight { .. });
                assert_eq!(stroke, freehand, "{kind:?}");
            }
        }
    }

    #[test]
    fn the_splitter_goes_all_the_way_up_and_down() {
        // As dragged, from the headers touching to the panel's bottom.
        assert_eq!(splitter_room(176.0, 500.0, SELECT_ALL_BAND), 176.0);
        assert_eq!(splitter_room(0.0, 500.0, SELECT_ALL_BAND), 0.0);
        assert_eq!(splitter_room(900.0, 500.0, SELECT_ALL_BAND), 500.0);
        // Not dragged yet: a short panel keeps room for the properties.
        let d = QUICK_STYLES_HEIGHT;
        assert_eq!(splitter_room(d, 900.0, SELECT_ALL_BAND), d);
        assert_eq!(
            splitter_room(d, 300.0, SELECT_ALL_BAND),
            300.0 - PROPERTIES_MIN_HEIGHT
        );
    }
}
