//! Reference-style Tool Properties widgets: picture tiles with a popup
//! (Fill / Outline / Color / Shape / Shadow), labelled slider rows with a
//! number box, and visual line-style / arrow-cap pickers.

use super::color_picker;
use crate::dropdown;
use crate::theme::Palette;
pub use crate::theme::field_colors;
use egui::{
    Align2, Color32, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};
use peekture_doc::{ArrowCap, BlurMode, CalloutShape, CalloutTail, Color, ShapeKind};

pub const TILE: egui::Vec2 = egui::Vec2::new(47.0, 47.0);
/// Side of the square option cells in dropdowns.
const OPT: f32 = 40.0;
/// Narrowest label column of a property row; a longer label widens it for
/// every row of the panel (see `label_column`).
const LABEL_W: f32 = 52.0;
/// Property rows are this tall, `ROW_GAP` apart (the reference app's are 28 px apart).
const ROW_HEIGHT: f32 = 20.0;
const ROW_GAP: f32 = 8.0;
/// Width of the number box at the end of a slider row.
const VALUE_W: f32 = 47.0;
const LABEL_SIZE: f32 = 12.0;

fn to32(c: Color) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

/// Side panel margin; header bands reach over it to the panel edges.
pub const PANEL_MARGIN: f32 = 10.0;
pub const HEADER_HEIGHT: f32 = 34.0;
/// Room a [`header`] leaves below itself.
pub const HEADER_GAP: f32 = 6.0;

/// A header band across the whole panel with a centered title (like
/// The reference app's panel headers) and an optional help text behind a "?" button.
pub fn header(ui: &mut Ui, title: &str, help: Option<&str>) {
    let rect = header_band(ui, title, false);
    if let Some(help) = help {
        let q = Rect::from_center_size(
            rect.right_center() - vec2(PANEL_MARGIN + 6.0, 0.0),
            vec2(22.0, 22.0),
        );
        let r = ui.interact(q, ui.id().with(("help", title)), Sense::hover());
        help_mark(ui, q);
        r.on_hover_text(help);
    }
    ui.add_space(HEADER_GAP);
}

/// A [`header`] with a "+" button at its right end; true when clicked.
/// Nothing is added below it (the panel's splitter starts right there).
pub fn header_with_add(ui: &mut Ui, title: &str, enabled: bool, tip: &str) -> bool {
    let rect = header_band(ui, title, false);
    if !enabled {
        // Shown only while there is something to add.
        return false;
    }
    let pal = Palette::get(ui.ctx());
    let b = Rect::from_center_size(
        rect.right_center() - vec2(PANEL_MARGIN + 6.0, 0.0),
        vec2(22.0, 22.0),
    );
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let r = ui.interact(b, ui.id().with(("header-add", title)), sense);
    if r.hovered() && enabled {
        ui.painter().rect_filled(b, 4, pal.hover);
    }
    let color = if enabled {
        pal.icon
    } else {
        pal.text_dim.gamma_multiply(0.5)
    };
    crate::icons::paint(ui.painter(), b.shrink(5.0), crate::icons::Icon::Plus, color);
    let clicked = r.clicked();
    r.on_hover_text(if enabled {
        tip
    } else {
        "This style is already in Quick Styles"
    });
    clicked
}

/// A header that can be dragged up and down (a splitter), like the reference app's
/// Tool Properties header; `help` is its tooltip. Nothing is added below it.
pub fn header_drag(ui: &mut Ui, title: &str, help: &str) -> egui::Response {
    let rect = header_band(ui, title, true);
    let pal = Palette::get(ui.ctx());
    let r = ui
        .interact(rect, ui.id().with(("header-drag", title)), Sense::drag())
        .on_hover_cursor(egui::CursorIcon::ResizeVertical);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, title));
    if r.hovered() || r.dragged() {
        ui.painter().line_segment(
            [rect.left_top(), rect.right_top()],
            Stroke::new(2.0, pal.accent),
        );
    }
    // No tooltip over the header while it is being dragged.
    if r.dragged() {
        r
    } else {
        r.on_hover_text(help)
    }
}

/// The reference app's "?" button: a white disc with a thin border.
fn help_mark(ui: &Ui, q: Rect) {
    let pal = Palette::get(ui.ctx());
    let p = ui.painter();
    p.circle(
        q.center(),
        10.0,
        ui.visuals().extreme_bg_color,
        Stroke::new(1.0, pal.border),
    );
    p.text(
        q.center(),
        Align2::CENTER_CENTER,
        "?",
        FontId::proportional(13.0),
        pal.text,
    );
}

/// A header under other panel content (Tool Properties under Cut Out's Quick
/// Styles), with the line along its top. Nothing is added below it.
pub fn header_below(ui: &mut Ui, title: &str) {
    header_band(ui, title, true);
}

/// Paint the band and its bold, centred title; returns the band rect (panel
/// edge to edge). `top_line`: a line along its top too, as the reference app draws it
/// where the band follows other content (the Quick Styles).
fn header_band(ui: &mut Ui, title: &str, top_line: bool) -> Rect {
    let pal = Palette::get(ui.ctx());
    let (row, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), HEADER_HEIGHT), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, title));
    let rect = row.expand2(vec2(PANEL_MARGIN, 0.0));
    let p = ui.painter();
    p.rect_filled(rect, 0, pal.header);
    p.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0, pal.border),
    );
    if top_line {
        p.hline(
            rect.x_range(),
            rect.top() + 0.5,
            Stroke::new(1.0, pal.border),
        );
    }
    bold_text(
        p,
        rect.center(),
        Align2::CENTER_CENTER,
        title,
        16.0,
        pal.text,
    );
    rect
}

/// Text drawn twice, half a pixel apart: a bold look without a bold font.
pub fn bold_text(
    p: &egui::Painter,
    at: Pos2,
    align: Align2,
    text: &str,
    size: f32,
    color: Color32,
) {
    for dx in [0.0, 0.6] {
        p.text(
            at + vec2(dx, 0.0),
            align,
            text,
            FontId::proportional(size),
            color,
        );
    }
}

/// A thin line between groups of properties, panel edge to edge.
pub fn group_separator(ui: &mut Ui) {
    let pal = Palette::get(ui.ctx());
    ui.add_space(4.0);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [
            row.left_center() - vec2(PANEL_MARGIN, 0.0),
            row.right_center() + vec2(PANEL_MARGIN, 0.0),
        ],
        Stroke::new(1.0, pal.border),
    );
    ui.add_space(4.0);
}

/// A row of tiles spread evenly across the panel, like the reference app's: two tiles
/// sit a tile's width apart, four close together. The number of tiles is
/// counted in the previous frame (egui lays out in one pass).
#[track_caller]
pub fn tile_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    // One remembered count per call site (not per screen position): rows of
    // different tools at the same height used to share it, so switching tools
    // padded a row too much and widened the panel.
    let site = std::panic::Location::caller();
    let id = ui.make_persistent_id(("tile-row", site.file(), site.line(), site.column()));
    let prev: usize = ui.data(|d| d.get_temp(id)).unwrap_or(1);
    // Never wraps: the panel minimum width always fits a row, and wrapping
    // made the row flip between one and two lines while resizing.
    ui.horizontal(|ui| {
        let n = prev.max(1) as f32;
        let avail = ui.available_width();
        let gap = ((avail - n * TILE.x) / (n + 1.0)).clamp(6.0, TILE.x);
        ui.spacing_mut().item_spacing = vec2(gap, 4.0);
        let pad = ((avail - n * TILE.x - (n - 1.0) * gap) / 2.0)
            .max(0.0)
            .floor();
        let start = ui.cursor().left();
        ui.add_space(pad);
        add(ui);
        let width = ui.min_rect().right() - start - pad;
        let count = ((width + gap) / (TILE.x + gap)).round().max(1.0) as usize;
        if count != prev {
            ui.data_mut(|d| d.insert_temp(id, count));
            ui.ctx().request_repaint();
        }
    });
    ui.add_space(5.0);
}

/// Caption above a framed tile with a ▾ below; returns the tile response
/// and the rect the caller paints the preview into.
fn tile_frame(ui: &mut Ui, caption: &str, id: &str) -> (Response, Rect) {
    let pal = Palette::get(ui.ctx());
    let tile_bg = tile_bg(ui);
    let total = vec2(TILE.x, TILE.y + 18.0);
    let (rect, _) = ui.allocate_exact_size(total, Sense::hover());
    let cap_rect = Rect::from_min_size(rect.min, vec2(TILE.x, 14.0));
    ui.painter().text(
        cap_rect.center(),
        Align2::CENTER_CENTER,
        caption,
        FontId::proportional(11.5),
        pal.text_dim,
    );
    let tile = Rect::from_min_size(rect.min + vec2(0.0, 16.0), TILE);
    let resp = ui.interact(tile, ui.id().with(("tile", id)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, caption));
    let bg = if resp.hovered() { pal.hover } else { tile_bg };
    tile_shadow(ui, tile);
    ui.painter().rect_filled(tile, 4, bg);
    ui.painter()
        .rect_stroke(tile, 4, Stroke::new(1.0, pal.border), StrokeKind::Inside);
    dropdown::focus_mark(ui, tile, &resp);
    // ▾ indicator
    let c = pos2(tile.center().x, tile.max.y - 6.0);
    ui.painter().add(Shape::convex_polygon(
        vec![
            c + vec2(-4.0, -2.0),
            c + vec2(4.0, -2.0),
            c + vec2(0.0, 2.5),
        ],
        pal.text,
        Stroke::NONE,
    ));
    // Square preview centered above the ▾ marker.
    let side = (tile.height() - 20.0).min(tile.width() - 16.0);
    let preview = Rect::from_center_size(
        pos2(tile.center().x, tile.min.y + 6.0 + side / 2.0),
        vec2(side, side),
    );
    (resp, preview)
}

pub fn checker(painter: &egui::Painter, r: Rect) {
    let n = 4;
    let (cw, ch) = (r.width() / n as f32, r.height() / n as f32);
    painter.rect_filled(r, 0, Color32::WHITE);
    for y in 0..n {
        for x in 0..n {
            if (x + y) % 2 == 1 {
                let c =
                    Rect::from_min_size(r.min + vec2(x as f32 * cw, y as f32 * ch), vec2(cw, ch));
                painter.rect_filled(c, 0, Color32::from_gray(205));
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ColorTile {
    /// Filled swatch (checkerboard when empty).
    Fill,
    /// Hollow frame in the outline color.
    Outline,
    /// Solid color square.
    Solid,
}

pub fn color_tile(ui: &mut Ui, caption: &str, c: &mut Color, kind: ColorTile, allow_none: bool) {
    let (resp, r) = tile_frame(ui, caption, caption);
    if let Some(picked) = color_picker::take_picked(ui.ctx(), resp.id) {
        color_picker::apply_keeping_alpha(c, picked);
    }
    dropper_highlight(ui, &resp);
    let p = ui.painter();
    match kind {
        ColorTile::Fill => {
            checker(p, r);
            p.rect_filled(r, 0, to32(*c));
            p.rect_stroke(
                r,
                0,
                Stroke::new(1.0, Color32::from_gray(150)),
                StrokeKind::Inside,
            );
        }
        ColorTile::Outline => {
            p.rect_filled(r, 0, Color32::WHITE);
            if c.a == 0 {
                p.line_segment(
                    [r.left_bottom(), r.right_top()],
                    Stroke::new(1.5, Color32::RED),
                );
            } else {
                p.rect_stroke(
                    r.shrink(1.0),
                    0,
                    Stroke::new(5.0, to32(*c)),
                    StrokeKind::Inside,
                );
            }
            p.rect_stroke(
                r,
                0,
                Stroke::new(1.0, Color32::from_gray(150)),
                StrokeKind::Inside,
            );
        }
        ColorTile::Solid => {
            checker(p, r);
            p.rect_filled(r, 2, to32(*c));
            p.rect_stroke(
                r,
                2,
                Stroke::new(1.0, Color32::from_gray(150)),
                StrokeKind::Inside,
            );
        }
    }
    color_picker::show_popup(&resp, egui::RectAlign::BOTTOM, c, allow_none);
}

/// A small "[color ▾]" button opening the color popup (the reference app's compact
/// color pickers next to the font or the pointer).
pub fn color_button(ui: &mut Ui, id: &str, c: &mut Color, allow_none: bool) {
    let size = vec2(VALUE_W, ROW_HEIGHT);
    color_button_sized(ui, id, c, allow_none, size, false, true);
}

/// The larger, raised colour button of the reference app's dialogs (New Image's
/// "Canvas"): 60 × 28 with a soft shadow, the same popup as the tools'
/// but without the eyedropper (it picks on the editor's canvas).
/// Its popup is a window of its own, so it can reach past the small dialog.
pub fn color_button_large(ui: &mut Ui, id: &str, c: &mut Color, allow_none: bool) {
    color_button_sized(ui, id, c, allow_none, vec2(60.0, 28.0), true, false);
}

fn color_button_sized(
    ui: &mut Ui,
    id: &str,
    c: &mut Color,
    allow_none: bool,
    size: egui::Vec2,
    raised: bool,
    dropper: bool,
) {
    let pal = Palette::get(ui.ctx());
    // Only the control below is clicked: Tab stopped at the room for it too.
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    if raised {
        tile_shadow(ui, r);
    }
    let resp = ui.interact(r, ui.id().with(("color-button", id)), Sense::click());
    if let Some(picked) = color_picker::take_picked(ui.ctx(), resp.id) {
        color_picker::apply_keeping_alpha(c, picked);
    }
    let p = ui.painter();
    p.rect_filled(
        r,
        3,
        if resp.hovered() {
            pal.hover
        } else {
            tile_bg(ui)
        },
    );
    p.rect_stroke(r, 3, Stroke::new(1.0, pal.border), StrokeKind::Inside);
    dropdown::focus_mark(ui, r, &resp);
    let sw = Rect::from_min_size(
        r.min + vec2(4.0, ((r.height() - 12.0) / 2.0).floor()),
        vec2(r.width() - 20.0, 12.0),
    );
    checker(p, sw);
    p.rect_filled(sw, 0, to32(*c));
    p.rect_stroke(
        sw,
        0,
        Stroke::new(1.0, Color32::from_gray(120)),
        StrokeKind::Inside,
    );
    let tip = pos2(r.right() - 8.0, r.center().y);
    p.add(Shape::convex_polygon(
        vec![
            tip + vec2(-4.0, -2.0),
            tip + vec2(4.0, -2.0),
            tip + vec2(0.0, 3.0),
        ],
        pal.icon,
        Stroke::NONE,
    ));
    dropper_highlight(ui, &resp);
    if dropper {
        color_picker::show_popup(&resp, egui::RectAlign::BOTTOM_END, c, allow_none);
    } else {
        // In a dialog (no eyedropper there): a window that may leave it.
        color_picker::show_popup_window(&resp, c, allow_none);
    }
}

/// An accent frame round the colour control the eyedropper is picking for.
fn dropper_highlight(ui: &Ui, resp: &Response) {
    if color_picker::eyedropper_target(ui.ctx()) == Some(resp.id) {
        let pal = Palette::get(ui.ctx());
        ui.painter().rect_stroke(
            resp.rect.expand(1.0),
            4,
            Stroke::new(2.0, pal.accent),
            StrokeKind::Outside,
        );
    }
}

fn paint_shape(p: &egui::Painter, r: Rect, kind: ShapeKind, stroke: Stroke) {
    match kind {
        ShapeKind::Rectangle => {
            p.rect_stroke(r, 0, stroke, StrokeKind::Inside);
        }
        ShapeKind::RoundedRectangle => {
            p.rect_stroke(r, 6, stroke, StrokeKind::Inside);
        }
        ShapeKind::Ellipse => {
            p.add(Shape::ellipse_stroke(
                r.center(),
                r.size() / 2.0 - vec2(1.0, 1.0),
                stroke,
            ));
        }
        ShapeKind::Triangle => {
            p.add(Shape::closed_line(
                vec![
                    pos2(r.center().x, r.min.y),
                    r.right_bottom(),
                    r.left_bottom(),
                ],
                stroke,
            ));
        }
        ShapeKind::Polygon => {
            let area = peekture_doc::Rect::from_xywh(r.min.x, r.min.y, r.width(), r.height());
            let corners = peekture_doc::Object::polygon_corners(area, &[]);
            let corners = corners.into_iter().map(|c| pos2(c.x, c.y));
            p.add(Shape::closed_line(corners.collect(), stroke));
        }
        ShapeKind::Drop => {
            // Point and circle together as wide as the tile.
            let radius = r.width() / 2.6;
            let center = peekture_doc::Pt::new(r.max.x - radius, r.center().y);
            let badge = peekture_doc::Badge {
                center,
                half: peekture_doc::Pt::new(radius, radius),
                angle: 0.0,
                left: true,
                shape: kind,
            };
            let (tip, from, span) = badge.drop();
            let round = (0..=24).map(|i| {
                let p = badge.round(from + span * i as f32 / 24.0);
                pos2(p.x, p.y)
            });
            let line = std::iter::once(pos2(tip.x, tip.y)).chain(round);
            p.add(Shape::closed_line(line.collect(), stroke));
        }
    }
}

pub fn shape_tile(ui: &mut Ui, caption: &str, kind: &mut ShapeKind, options: &[ShapeKind]) {
    let named: Vec<(ShapeKind, &str)> = options.iter().map(|k| (*k, shape_name(*k))).collect();
    shape_tile_named(ui, caption, kind, &named);
}

/// A shape's name in the shape menu.
fn shape_name(k: ShapeKind) -> &'static str {
    match k {
        ShapeKind::Rectangle => "Rectangle",
        ShapeKind::RoundedRectangle => "Rounded Rectangle",
        ShapeKind::Ellipse => "Ellipse",
        ShapeKind::Triangle => "Triangle",
        ShapeKind::Polygon => "Polygon",
        ShapeKind::Drop => "Raindrop",
    }
}

/// [`shape_tile`] with a name of its own for each shape (Step: "Circle").
pub fn shape_tile_named(
    ui: &mut Ui,
    caption: &str,
    kind: &mut ShapeKind,
    options: &[(ShapeKind, &str)],
) {
    choice_tile(ui, caption, kind, options, |p, r, k, ink| {
        paint_shape(p, r, k, Stroke::new(1.5, ink));
    });
}

/// What the Blur tool does to the pixels: soft, in blocks, or covered.
pub fn blur_tile(ui: &mut Ui, mode: &mut BlurMode) {
    let options = [
        (BlurMode::Gaussian, "Blur"),
        (BlurMode::Pixelate, "Pixelate"),
        (BlurMode::Solid, "Solid"),
    ];
    choice_tile(ui, "Type", mode, &options, |p, r, k, ink| match k {
        BlurMode::Gaussian => {
            // A spot fading out: discs of the same faint ink on each other.
            for i in 1..=6 {
                let radius = r.width() / 2.0 * i as f32 / 6.0;
                p.circle_filled(r.center(), radius, ink.gamma_multiply(0.22));
            }
        }
        BlurMode::Pixelate => {
            let side = r.width() / 3.0;
            for (i, tone) in [0.25, 0.8, 0.45, 0.9, 0.5, 0.2, 0.4, 0.25, 0.7]
                .into_iter()
                .enumerate()
            {
                let at = vec2((i % 3) as f32, (i / 3) as f32) * side;
                let cell = Rect::from_min_size(r.min + at, vec2(side, side));
                p.rect_filled(cell, 0, ink.gamma_multiply(tone));
            }
        }
        BlurMode::Solid => {
            p.rect_filled(r, 0, ink);
        }
    });
}

/// Where a magnifier shows what it enlarges: over it, or beside it.
pub fn lens_tile(ui: &mut Ui, apart: &mut bool) {
    let options = [(false, "In Place"), (true, "Beside")];
    choice_tile(ui, "Type", apart, &options, |p, r, apart, ink| {
        let line = Stroke::new(1.5, ink);
        if !apart {
            p.circle_stroke(r.center(), r.width() * 0.45, line);
            return;
        }
        let part = peekture_doc::Rect::from_center(
            peekture_doc::Pt::new(r.left() + r.width() * 0.15, r.top() + r.width() * 0.15),
            r.width() * 0.13,
            r.width() * 0.13,
        );
        let lens = peekture_doc::Rect::from_center(
            peekture_doc::Pt::new(r.right() - r.width() * 0.3, r.bottom() - r.width() * 0.3),
            r.width() * 0.3,
            r.width() * 0.3,
        );
        let at = |q: peekture_doc::Pt| pos2(q.x, q.y);
        for c in [part, lens] {
            p.circle_stroke(at(c.center()), c.width() / 2.0, line);
        }
        if let Some((a, b)) = peekture_doc::lens_link(part, lens, ShapeKind::Ellipse) {
            p.line_segment([at(a), at(b)], line);
        }
    });
}

/// A tile showing one of `options`, each drawn by `paint`; a click opens
/// them all to choose from.
fn choice_tile<T: Copy + PartialEq>(
    ui: &mut Ui,
    caption: &str,
    value: &mut T,
    options: &[(T, &str)],
    paint: impl Fn(&egui::Painter, Rect, T, Color32),
) {
    let (resp, r) = tile_frame(ui, caption, caption);
    paint(ui.painter(), r, *value, ui.visuals().text_color());
    dropdown::picture_list(&resp).show(|ui| {
        ui.horizontal(|ui| {
            for (k, name) in options {
                let (rr, re) = option(ui, name, *k == *value);
                paint(ui.painter(), rr.shrink(7.0), *k, ui.visuals().text_color());
                if re.clicked() {
                    *value = *k;
                    ui.close();
                }
            }
        });
    });
}

/// One picture of a `picture_list`, called `name`: its place and back.
fn option(ui: &mut Ui, name: &str, selected: bool) -> (Rect, Response) {
    let pal = Palette::get(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(vec2(OPT, OPT), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    let back = if selected {
        pal.accent_soft
    } else if resp.hovered() || resp.has_focus() {
        pal.hover
    } else {
        tile_bg(ui)
    };
    ui.painter().rect_filled(r, 4, back);
    dropdown::focus_mark(ui, r, &resp);
    (r, resp.on_hover_text(name))
}

/// Columns of the list of callout shapes.
const CALLOUT_COLUMNS: usize = 4;

/// The callout shapes, drawn by the renderer in the text colour at the
/// size of an option (`OPT`), for the shape's tile and list.
fn callout_pictures(ui: &Ui) -> Vec<egui::TextureHandle> {
    let ink = ui.visuals().text_color();
    let ppp = ui.ctx().pixels_per_point();
    // One set at a time: a change of theme or scale replaces it.
    type Pictures = ((Color32, u32), Vec<egui::TextureHandle>);
    let id = egui::Id::new("callout-pictures");
    let look = (ink, ppp.to_bits());
    if let Some((_, done)) = ui
        .data(|d| d.get_temp::<Pictures>(id))
        .filter(|(l, _)| *l == look)
    {
        return done;
    }
    let side = (CALLOUT_PICTURE * ppp).round() as u32;
    let pictures: Vec<_> = CalloutShape::ALL
        .into_iter()
        .map(|k| {
            let image = callout_picture(k, ink, side, 1.3 * ppp);
            super::to_texture(ui.ctx(), k.name(), &image, egui::TextureOptions::LINEAR)
        })
        .collect();
    ui.data_mut(|d| d.insert_temp::<Pictures>(id, (look, pictures.clone())));
    pictures
}

/// `shape` in `ink`, all of it, as large as fits `side` × `side` pixels.
fn callout_picture(shape: CalloutShape, ink: Color32, side: u32, line: f32) -> image::RgbaImage {
    use peekture_doc::{Object, ObjectKind, Pt, Rect, Style, callout_tip};
    // Drawn larger and scaled down: the renderer keeps pointers and bubbles
    // from getting too small for a canvas, not for a picture.
    const LARGER: u32 = 4;
    let (w, h, tail) = match shape {
        CalloutShape::Pill => (100.0, 56.0, (24.0, 84.0)),
        CalloutShape::Corner => (100.0, 62.0, (90.0, 90.0)),
        CalloutShape::ArrowPointer => (100.0, 62.0, (24.0, 100.0)),
        CalloutShape::Oval | CalloutShape::Whisper => (100.0, 76.0, (6.0, 98.0)),
        CalloutShape::CloudThought | CalloutShape::OvalThought => (100.0, 64.0, (12.0, 92.0)),
        CalloutShape::RoundArrow | CalloutShape::SoftArrow => (100.0, 74.0, (0.0, 0.0)),
        CalloutShape::Page => (84.0, 100.0, (0.0, 0.0)),
        CalloutShape::Burst | CalloutShape::DoubleArrow => (100.0, 82.0, (0.0, 0.0)),
        k if k.tail() == CalloutTail::Direction => (100.0, 94.0, (0.0, 0.0)),
        k if k.tail() == CalloutTail::None => (100.0, 70.0, (0.0, 0.0)),
        _ => (100.0, 68.0, (22.0, 100.0)),
    };
    let rect = Rect::from_xywh(0.0, 0.0, w, h);
    let tail = if shape.tail() == CalloutTail::Direction {
        callout_tip(rect, Pt::new(1.0, 0.0))
    } else {
        Pt::new(tail.0, tail.1)
    };
    let mut o = Object {
        id: 0,
        cut: false,
        kind: ObjectKind::Callout {
            rect,
            tail,
            text: String::new(),
            extra_tails: Vec::new(),
        },
        style: Style {
            callout: shape,
            stroke: Color::rgb(ink.r(), ink.g(), ink.b()),
            fill: Color::TRANSPARENT,
            width: line * LARGER as f32,
            shadow: false,
            ..Default::default()
        },
    };
    // The outline is outside the shape, and a pixel stays free at the edge.
    let large = (side * LARGER) as f32;
    let room = large - 2.0 * (o.style.width + LARGER as f32);
    let b = o.bounds();
    let k = room / b.width().max(b.height());
    let middle = Pt::new(large * 0.5, large * 0.5);
    o.for_each_point_mut(|p| *p = middle + (*p - b.center()) * k);
    let drawn = peekture_render::render_style_swatch(&o, side * LARGER, side * LARGER);
    let filter = image::imageops::FilterType::Triangle;
    let mut small = image::imageops::resize(&drawn, side, side, filter);
    // Scaling mixes in the black of the empty pixels.
    for p in small.pixels_mut() {
        p.0 = [ink.r(), ink.g(), ink.b(), p.0[3]];
    }
    small
}

/// Side of a picture of a callout shape, in points.
const CALLOUT_PICTURE: f32 = 30.0;

pub fn callout_tile(ui: &mut Ui, kind: &mut CalloutShape) {
    let (resp, r) = tile_frame(ui, "Shape", "callout-shape");
    let pictures = callout_pictures(ui);
    let paint = |p: &egui::Painter, at: egui::Pos2, k: CalloutShape| {
        let i = CalloutShape::ALL.iter().position(|a| *a == k);
        if let Some(t) = i.and_then(|i| pictures.get(i)) {
            let size = vec2(CALLOUT_PICTURE, CALLOUT_PICTURE);
            let r = Rect::from_center_size(at, size);
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            p.image(t.id(), r, uv, Color32::WHITE);
        }
    };
    paint(ui.painter(), r.center(), *kind);
    dropdown::picture_list(&resp).show(|ui| {
        egui::Grid::new("callout-shapes")
            .spacing(vec2(4.0, 4.0))
            .show(ui, |ui| {
                for (i, k) in CalloutShape::ALL.into_iter().enumerate() {
                    let (rr, re) = option(ui, k.name(), k == *kind);
                    paint(ui.painter(), rr.center(), k);
                    if re.clicked() {
                        *kind = k;
                        ui.close();
                    }
                    if (i + 1) % CALLOUT_COLUMNS == 0 {
                        ui.end_row();
                    }
                }
            });
    });
}

/// Shadow tile: a 3×3 grid; the checked cell is the shadow direction. The
/// caption ("Shadow ▾") opens a menu with on/off.
pub fn shadow_tile(ui: &mut Ui, on: &mut bool, dir: &mut [i8; 2]) {
    let pal = Palette::get(ui.ctx());
    let total = vec2(TILE.x, TILE.y + 18.0);
    let (rect, _) = ui.allocate_exact_size(total, Sense::hover());
    let cap_rect = Rect::from_min_size(rect.min, vec2(TILE.x, 14.0));
    let cap = ui.interact(cap_rect, ui.id().with("shadow-cap"), Sense::click());
    cap.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Shadow ▾"));
    let cap_col = if cap.hovered() || cap.has_focus() {
        pal.accent
    } else {
        pal.text_dim
    };
    ui.painter().text(
        cap_rect.center() - vec2(5.0, 0.0),
        Align2::CENTER_CENTER,
        "Shadow",
        FontId::proportional(11.5),
        cap_col,
    );
    let t = cap_rect.center() + vec2(22.0, 0.0);
    ui.painter().add(Shape::convex_polygon(
        vec![
            t + vec2(-3.5, -2.0),
            t + vec2(3.5, -2.0),
            t + vec2(0.0, 2.5),
        ],
        cap_col,
        Stroke::NONE,
    ));
    dropdown::menu(&cap).centered().show(|ui| {
        if crate::theme::radio(ui, !*on, "No shadow").clicked() {
            *on = false;
        }
        if crate::theme::radio(ui, *on, "Drop shadow").clicked() {
            *on = true;
        }
    });
    let grid = Rect::from_min_size(rect.min + vec2(0.0, 16.0), TILE);
    tile_shadow(ui, grid);
    ui.painter().rect_filled(grid, 4, tile_bg(ui));
    ui.painter()
        .rect_stroke(grid, 4, Stroke::new(1.0, pal.border), StrokeKind::Inside);
    let (cw, ch) = (grid.width() / 3.0, grid.height() / 3.0);
    // The reference app's empty 3 × 3 grid: thin light lines between the cells.
    let line = Stroke::new(
        1.0,
        if ui.visuals().dark_mode {
            pal.border
        } else {
            Color32::from_gray(224)
        },
    );
    for k in 1..3 {
        let x = (grid.left() + k as f32 * cw).round() + 0.5;
        let y = (grid.top() + k as f32 * ch).round() + 0.5;
        ui.painter().vline(x, grid.y_range().shrink(1.0), line);
        ui.painter().hline(grid.x_range().shrink(1.0), y, line);
    }
    for gy in 0..3i8 {
        for gx in 0..3i8 {
            let cell = Rect::from_min_size(
                grid.min + vec2(gx as f32 * cw, gy as f32 * ch),
                vec2(cw, ch),
            )
            .shrink(1.5);
            let resp = ui.interact(cell, ui.id().with(("shadow-cell", gx, gy)), Sense::click());
            let checked = *on && dir[0] == gx - 1 && dir[1] == gy - 1;
            if checked {
                ui.painter().rect_filled(cell, 2, pal.accent);
            } else if resp.hovered() {
                ui.painter().rect_filled(cell, 2, pal.hover);
            }
            if checked {
                let c = cell.center();
                ui.painter().add(Shape::line(
                    vec![
                        c + vec2(-4.0, 0.0),
                        c + vec2(-1.0, 3.0),
                        c + vec2(4.0, -3.0),
                    ],
                    Stroke::new(2.0, Color32::WHITE),
                ));
            }
            let tip = if gx == 1 && gy == 1 {
                "Glow (no offset)".to_owned()
            } else {
                "Shadow direction".to_owned()
            };
            if resp.on_hover_text(tip).clicked() {
                if checked {
                    *on = false;
                } else {
                    *on = true;
                    *dir = [gx - 1, gy - 1];
                }
            }
        }
    }
}

/// "Label  ——o———  [ 42 ]", the reference app's way: a thin rail, darker left of a
/// round white thumb, and a white number box. Ranges of ten or more step by
/// whole numbers; smaller ones (a zoom factor) by tenths. The unit
/// (`suffix`) shows in the box's tooltip, as the reference app shows bare numbers.
pub fn slider_row(
    ui: &mut Ui,
    label: &str,
    v: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
    enabled: bool,
) {
    let step = if range.end() - range.start() >= 10.0 {
        1.0
    } else {
        0.1
    };
    ui.add_enabled_ui(enabled, |ui| {
        row(ui, label, |ui| {
            // Fill exactly the space left in the row (never more, or the side
            // panel would grow every frame).
            let w = middle_width(ui);
            rail_slider(ui, label, v, &range, step, w);
            value_box(ui, v, &range, step, suffix);
        });
    });
}

/// The width of the middle one of a row's three: what the label before it and
/// a number box or colour button after it leave, so all rows line up
/// (`the_rows_of_a_step_line_up`).
pub fn middle_width(ui: &Ui) -> f32 {
    (ui.available_width() - VALUE_W - ui.spacing().item_spacing.x - 1.0).max(30.0)
}

/// The slider of a `slider_row` (also the status bar's zoom slider).
pub fn rail_slider(
    ui: &mut Ui,
    label: &str,
    v: &mut f32,
    range: &std::ops::RangeInclusive<f32>,
    step: f32,
    width: f32,
) {
    let pal = Palette::get(ui.ctx());
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::click_and_drag());
    let (lo, hi) = (*range.start(), *range.end());
    let r = 6.5; // thumb radius
    let (x0, x1) = (rect.left() + r, rect.right() - r);
    let snap = |x: f32| ((x / step).round() * step).clamp(lo, hi);
    if let Some(p) = resp.interact_pointer_pos()
        && (resp.dragged() || resp.clicked())
    {
        let t = ((p.x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
        let nv = snap(lo + t * (hi - lo));
        if nv != *v {
            *v = nv;
            resp.mark_changed();
        }
    }
    if resp.has_focus() {
        let d = ui.input(|i| {
            i.num_presses(egui::Key::ArrowRight) as f32 - i.num_presses(egui::Key::ArrowLeft) as f32
        });
        if d != 0.0 {
            *v = snap(*v + d * step);
            resp.mark_changed();
        }
    }
    resp.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), *v as f64, label));
    let t = ((*v - lo) / (hi - lo).max(f32::EPSILON)).clamp(0.0, 1.0);
    let cx = x0 + t * (x1 - x0);
    let cy = rect.center().y;
    let dark = ui.visuals().dark_mode;
    let (rail, done) = if dark {
        (Color32::from_gray(78), Color32::from_gray(160))
    } else {
        (Color32::from_gray(212), Color32::from_gray(120))
    };
    let p = ui.painter();
    let rail_rect = Rect::from_min_max(pos2(x0, cy - 2.0), pos2(x1, cy + 2.0));
    p.rect_filled(rail_rect, 2, rail);
    p.rect_filled(
        Rect::from_min_max(rail_rect.min, pos2(cx, rail_rect.max.y)),
        2,
        done,
    );
    // The reference app's thumb: a light grey disc lifted by a soft shadow.
    let thumb = if dark {
        Color32::from_gray(215)
    } else {
        Color32::from_gray(240)
    };
    let shadow = egui::epaint::Shadow {
        offset: [0, 1],
        blur: 3,
        spread: 0,
        color: Color32::from_black_alpha(60),
    };
    p.add(shadow.as_shape(
        Rect::from_center_size(pos2(cx, cy), vec2(2.0 * r, 2.0 * r)),
        r as u8,
    ));
    let rim = if resp.hovered() || resp.dragged() || resp.has_focus() {
        pal.accent
    } else {
        Color32::from_gray(175)
    };
    p.circle(pos2(cx, cy), r, thumb, Stroke::new(1.0, rim));
}

/// The number box of a `slider_row`: white, bordered, the value right-aligned.
fn value_box(
    ui: &mut Ui,
    v: &mut f32,
    range: &std::ops::RangeInclusive<f32>,
    step: f32,
    suffix: &str,
) {
    // Whole numbers show without decimals ("3", not "3.0"), right-aligned
    // as in the reference app (the empty growing atom takes the room on the left).
    let resp = ui.add_sized(
        vec2(VALUE_W, ROW_HEIGHT),
        // A value outside the range stays until the user changes it:
        // resizing the image can leave a 60 px arrow, and clamping it here
        // rewrote it to 40 px just by selecting it
        // (`selecting_an_object_leaves_its_style_alone`).
        crate::theme::drag_value(v, range.clone())
            .prefix(egui::Atom::grow())
            .speed(step)
            // Typed digits are one step, on Enter: each was a step of its
            // own, and Ctrl+Z in the box set the value to the least.
            .update_while_editing(false)
            .custom_formatter(|v, _| {
                if (v - v.round()).abs() < 1e-3 {
                    format!("{v:.0}")
                } else {
                    format!("{v:.1}")
                }
            }),
    );
    if !suffix.trim().is_empty() {
        resp.on_hover_text(suffix.trim());
    }
}

/// The reference app's compact property fields: white boxes and dropdowns with a thin
/// border, 12 px text, rows `ROW_HEIGHT` tall.
pub fn field_style(ui: &mut Ui) {
    let pal = Palette::get(ui.ctx());
    let s = ui.style_mut();
    s.override_font_id = Some(FontId::proportional(LABEL_SIZE));
    s.spacing.interact_size.y = ROW_HEIGHT;
    s.spacing.button_padding.y = 1.0;
    let dark = s.visuals.dark_mode;
    let w = &mut s.visuals.widgets;
    for (v, edge) in [
        (&mut w.inactive, pal.border),
        (&mut w.hovered, pal.accent),
        (&mut w.active, pal.accent),
        (&mut w.open, pal.accent),
    ] {
        v.weak_bg_fill = tile_bg_dark(dark);
        v.bg_fill = v.weak_bg_fill;
        v.bg_stroke = Stroke::new(1.0, edge);
        v.corner_radius = 2.into();
        v.expansion = 0.0;
    }
}

/// Width of the label column of the property rows: the widest label laid out
/// in the previous frame (at least `LABEL_W`), so the sliders of one tool
/// start at the same x however long its labels are, like the reference app's.
fn label_column(ui: &Ui, text_width: f32) -> f32 {
    let id = egui::Id::new("props-label-column");
    let frame = ui.ctx().cumulative_frame_nr();
    // (width used this frame, frame it was measured in, widest seen so far in it)
    let (used, seen_in, widest) = ui
        .data(|d| d.get_temp::<(f32, u64, f32)>(id))
        .unwrap_or((LABEL_W, frame, 0.0));
    let (used, widest) = if seen_in == frame {
        (used, widest.max(text_width))
    } else {
        (widest.max(LABEL_W), text_width)
    };
    if widest.max(LABEL_W) > used + 0.5 {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(id, (used, frame, widest)));
    used
}

/// A row without a label, its widget starting where the sliders do (the reference app's
/// checkboxes under the sliders).
pub fn unlabelled(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let w = ui
        .data(|d| d.get_temp::<(f32, u64, f32)>(egui::Id::new("props-label-column")))
        .map_or(LABEL_W, |t| t.0);
    ui.horizontal(|ui| {
        ui.add_space(w + 6.0 + ui.spacing().item_spacing.x);
        add(ui);
    });
}

/// A labelled row for arbitrary widgets: the label right-aligned in the
/// label column.
pub fn row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        field_style(ui);
        // The item spacing after the row makes up the rest of the gap.
        let below = (ROW_GAP - ui.spacing().item_spacing.y).max(0.0);
        ui.horizontal(|ui| {
            ui.set_min_height(ROW_HEIGHT + below);
            labelled(ui, label, add);
        });
    });
}

/// The right-aligned label of a `row`, then its widgets.
fn labelled(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    let text = egui::RichText::new(label).size(LABEL_SIZE);
    let galley = egui::WidgetText::from(text.clone()).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let w = label_column(ui, galley.size().x.ceil());
    // Not `add_sized`: it centres the label.
    let right = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(vec2(w, ROW_HEIGHT), right, |ui| {
        ui.set_min_width(w);
        ui.label(text);
    });
    ui.add_space(6.0);
    add(ui);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineStyle {
    Solid,
    Dashed,
    Dotted,
}

/// `bold`: the thick glyph of the closed dropdown, as in the reference app.
fn paint_line(p: &egui::Painter, a: Pos2, b: Pos2, style: LineStyle, color: Color32, bold: bool) {
    let s = Stroke::new(if bold { 4.0 } else { 2.5 }, color);
    match style {
        LineStyle::Solid => {
            p.line_segment([a, b], s);
        }
        LineStyle::Dashed => {
            p.extend(Shape::dashed_line(&[a, b], s, 8.0, 5.0));
        }
        LineStyle::Dotted => {
            p.extend(Shape::dotted_line(&[a, b], color, 6.0, 1.5));
        }
    }
}

/// Visual line-style picker (solid / dashed / dotted).
pub fn line_style_picker(ui: &mut Ui, dashed: &mut bool, dotted: &mut bool, width: f32) {
    let cur = if *dotted {
        LineStyle::Dotted
    } else if *dashed {
        LineStyle::Dashed
    } else {
        LineStyle::Solid
    };
    let (r, resp) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::click());
    let pal = Palette::get(ui.ctx());
    dropdown::paint_field(ui, &resp);
    paint_line(
        ui.painter(),
        r.left_center() + vec2(8.0, 0.0),
        r.right_center() - vec2(22.0, 0.0),
        cur,
        pal.text,
        true,
    );
    dropdown::picture_list(&resp).show(|ui| {
        ui.horizontal(|ui| {
            for s in [LineStyle::Solid, LineStyle::Dashed, LineStyle::Dotted] {
                let name = match s {
                    LineStyle::Solid => "Solid",
                    LineStyle::Dashed => "Dashed",
                    LineStyle::Dotted => "Dotted",
                };
                let (rr, re) = option(ui, name, s == cur);
                paint_line(
                    ui.painter(),
                    rr.left_center() + vec2(6.0, 0.0),
                    rr.right_center() - vec2(6.0, 0.0),
                    s,
                    pal.text,
                    false,
                );
                if re.clicked() {
                    *dashed = s == LineStyle::Dashed;
                    *dotted = s == LineStyle::Dotted;
                    ui.close();
                }
            }
        });
    });
}

/// `bold`: the thick glyph of the closed dropdown, as in the reference app.
fn paint_cap(p: &egui::Painter, r: Rect, cap: ArrowCap, at_end: bool, color: Color32, bold: bool) {
    // Drawn as the canvas draws an arrow (`draw_arrow` in the renderer) at
    // a head size of 2: a thick line, a notched head, round ends.
    let lw = if bold { 7.0 } else { 5.0 };
    let (a, b) = (
        r.left_center() + vec2(4.0, 0.0),
        r.right_center() - vec2(4.0, 0.0),
    );
    let (tip, tail) = if at_end { (b, a) } else { (a, b) };
    let d = vec2(if at_end { 1.0 } else { -1.0 }, 0.0);
    let n = vec2(0.0, 1.0);
    let line = |to: Pos2| p.line_segment([tail, to], Stroke::new(lw, color));
    // Circles and squares are centred on the line's end, as on the canvas.
    let shape_r = lw * 1.06;
    match cap {
        // A headless end is stroked with a round cap: a semicircle.
        // A headless end: a short, thick stub of the line, rounded only at
        // the end itself (the reference app's picture of a plain end).
        ArrowCap::None => {
            let (len, h) = (lw * 2.3, lw * 1.4);
            // Next to the line picker, as the reference app places it.
            let stub = Rect::from_two_pos(tail - n * (h / 2.0), tail + d * len + n * (h / 2.0));
            let (round, square) = (4, 0);
            let corners = if at_end {
                egui::CornerRadius {
                    nw: square,
                    sw: square,
                    ne: round,
                    se: round,
                }
            } else {
                egui::CornerRadius {
                    nw: round,
                    sw: round,
                    ne: square,
                    se: square,
                }
            };
            p.rect_filled(stub, corners, color);
        }
        ArrowCap::Arrow => {
            let (len, half) = (lw * 2.14, lw * 1.2);
            let base = tip - d * len;
            let notch = tip - d * (len * 0.8);
            line(notch + d);
            // One polygon: egui fans it out from its first point, the tip,
            // which covers the notched head exactly (two triangles left a seam).
            p.add(Shape::convex_polygon(
                vec![tip, base + n * half, notch, base - n * half],
                color,
                Stroke::NONE,
            ));
        }
        ArrowCap::Circle => {
            let c = tip - d * shape_r;
            line(c);
            p.circle_filled(c, shape_r, color);
        }
        ArrowCap::Square => {
            let c = tip - d * shape_r;
            line(c);
            p.rect_filled(
                Rect::from_center_size(c, vec2(2.0, 2.0) * shape_r),
                0,
                color,
            );
        }
    }
}

/// Width of an arrow-cap dropdown.
pub const CAP_W: f32 = 47.0;
/// Width of the line-style dropdown between two cap dropdowns.
pub const LINE_W: f32 = 121.0;

/// Visual arrow-cap dropdown for one end of a line: "[ ➔ ▾ ]".
pub fn cap_picker(ui: &mut Ui, cap: &mut ArrowCap, at_end: bool, id: &str) {
    let pal = Palette::get(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(CAP_W, ROW_HEIGHT), Sense::hover());
    let resp = ui.interact(r, egui::Id::new(("cap-picker", id)), Sense::click());
    dropdown::paint_field(ui, &resp);
    let glyph = Rect::from_min_max(r.min + vec2(3.0, 0.0), pos2(r.max.x - 17.0, r.max.y));
    paint_cap(ui.painter(), glyph, *cap, at_end, pal.text, true);
    let resp = resp.on_hover_text(if at_end { "End" } else { "Start" });
    dropdown::picture_list(&resp).show(|ui| {
        ui.horizontal(|ui| {
            for c in [
                ArrowCap::None,
                ArrowCap::Arrow,
                ArrowCap::Circle,
                ArrowCap::Square,
            ] {
                let (rr, re) = option(ui, &format!("{c:?}"), c == *cap);
                paint_cap(
                    ui.painter(),
                    rr.shrink2(vec2(5.0, 0.0)),
                    c,
                    at_end,
                    pal.text,
                    false,
                );
                if re.clicked() {
                    *cap = c;
                    ui.close();
                }
            }
        });
    });
}

/// Tile background that works in both themes.
pub(super) fn tile_bg(ui: &Ui) -> Color32 {
    tile_bg_dark(ui.visuals().dark_mode)
}

fn tile_bg_dark(dark: bool) -> Color32 {
    if dark {
        crate::theme::FIELD_DARK
    } else {
        // The reference app's tiles and buttons are a touch off white.
        Color32::from_rgb(248, 249, 250)
    }
}

/// The box behind an entry field (`field_colors`).
pub fn field_box(ui: &Ui, field: Rect) {
    let (fill, border) = field_colors(ui);
    ui.painter().rect(
        field,
        2,
        fill,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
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
    field_box(ui, field);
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
    // A child over the field only: `add_enabled_ui` would also take room
    // at the cursor, growing whatever holds the field (the colour popup).
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
    if !enabled {
        child.disable();
    }
    let edit = child.put(
        area,
        egui::TextEdit::singleline(&mut buf)
            .id(id.with("edit"))
            .frame(egui::Frame::NONE)
            .horizontal_align(egui::Align::RIGHT)
            .vertical_align(egui::Align::Center)
            .font(font)
            .text_color(ink)
            // As many digits as the largest value: a fixed 5 cut "100000"
            // to "10000" in Image Size and New Image, whose sides go to a
            // million (`a_size_field_takes_six_digits`).
            .char_limit(range.end().to_string().len()),
    );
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

/// Background of the reference app's tiles and big buttons.
pub fn field_bg(ui: &Ui) -> Color32 {
    tile_bg(ui)
}

/// The soft drop shadow under the reference app's property tiles.
/// The reference app's is all around the tile, a little stronger below it.
pub(super) fn tile_shadow(ui: &Ui, r: Rect) {
    let alpha = if ui.visuals().dark_mode { 90 } else { 40 };
    ui.painter().add(
        egui::epaint::Shadow {
            offset: [0, 1],
            blur: 10,
            spread: 0,
            color: Color32::from_black_alpha(alpha),
        }
        .as_shape(r, 4),
    );
}

/// Callout pointer style: two square options (wedge / arrow).
pub fn pointer_picker(ui: &mut Ui, style: &mut peekture_doc::PointerStyle) {
    use peekture_doc::PointerStyle;
    let pal = Palette::get(ui.ctx());
    for (k, name) in [
        (PointerStyle::Wedge, "Wedge"),
        (PointerStyle::Arrow, "Arrow"),
    ] {
        let (r, resp) = ui.allocate_exact_size(vec2(OPT * 0.8, OPT * 0.8), Sense::click());
        let sel = *style == k;
        ui.painter().rect_filled(
            r,
            4,
            if sel {
                pal.accent_soft
            } else if resp.hovered() {
                pal.hover
            } else {
                tile_bg(ui)
            },
        );
        ui.painter().rect_stroke(
            r,
            4,
            Stroke::new(1.0, if sel { pal.accent } else { pal.border }),
            StrokeKind::Inside,
        );
        let ink = ui.visuals().text_color();
        let (a, b) = (
            r.left_top() + vec2(9.0, 9.0),
            r.right_bottom() - vec2(8.0, 8.0),
        );
        match k {
            PointerStyle::Wedge => {
                ui.painter().add(Shape::convex_polygon(
                    vec![a, a + vec2(9.0, 0.0), b],
                    ink,
                    Stroke::NONE,
                ));
            }
            PointerStyle::Arrow => {
                ui.painter()
                    .line_segment([a, b - vec2(3.0, 3.0)], Stroke::new(2.0, ink));
                ui.painter().add(Shape::convex_polygon(
                    vec![b, b + vec2(-9.0, -2.0), b + vec2(-2.0, -9.0)],
                    ink,
                    Stroke::NONE,
                ));
            }
        }
        if resp.on_hover_text(name).clicked() {
            *style = k;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All of every shape is in its picture, pointer and outline included:
    /// nothing touches the edge, and it is large enough to see.
    #[test]
    fn every_callout_shape_fits_its_picture() {
        for side in [30, 38, 45, 60] {
            for k in CalloutShape::ALL {
                let line = 1.3 * side as f32 / CALLOUT_PICTURE;
                let img = callout_picture(k, Color32::BLACK, side, line);
                let drawn = img.enumerate_pixels().filter(|(_, _, p)| p.0[3] > 40);
                let (mut min, mut max) = ((side, side), (0, 0));
                for (x, y, _) in drawn {
                    min = (min.0.min(x), min.1.min(y));
                    max = (max.0.max(x), max.1.max(y));
                }
                assert!(min.0 >= 1 && min.1 >= 1, "{k:?} {side}: {min:?}");
                assert!(
                    max.0 + 1 < side && max.1 + 1 < side,
                    "{k:?} {side}: {max:?}"
                );
                assert!(
                    max.0 - min.0 > side * 7 / 10,
                    "{k:?} {side}: {min:?} {max:?}"
                );
            }
        }
    }
}
