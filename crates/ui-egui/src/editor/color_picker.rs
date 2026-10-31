//! The colour popup behind every colour control, laid out like the reference app's
//! (measured at 100 %): eight swatches and "no colour", the eyedropper, a
//! saturation/brightness square beside a hue bar, Mode and the value
//! fields, then My Colors (kept in the settings: "+" adds the current
//! colour, a right-click removes one).
//!
//! The eyedropper hands over to the canvas: the control asks for a colour
//! ([`start_eyedropper`]), the canvas samples a click ([`eyedropper_target`],
//! [`finish_eyedropper`]) and the control takes it on its next frame
//! ([`take_picked`]), so the change goes through the usual style path.

use super::props;
use crate::theme::Palette;
use egui::{
    Align2, Color32, FontId, Id, Mesh, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
    pos2, vec2,
};
use snapcraft_doc::Color;

/// Popup width; the layout below is measured from its top-left corner.
pub const WIDTH: f32 = 212.0;
const MARGIN: f32 = 9.0;
const SWATCH: f32 = 20.0;
const PITCH: f32 = 24.0;
/// Tiles per row of My Colors, the "+" included.
const PER_ROW: usize = 8;
/// Most colours My Colors keeps: three rows with the "+".
pub const MAX_MY_COLORS: usize = 3 * PER_ROW - 1;

/// Two rows of four: light, grey, red, blue; dark, dark grey, green, yellow.
const SWATCHES: [Color; 8] = [
    Color::WHITE,
    Color::rgb(164, 164, 164),
    Color::RED,
    Color::BLUE,
    Color::BLACK,
    Color::rgb(68, 68, 68),
    Color::GREEN,
    Color::YELLOW,
];

const fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
    Rect {
        min: pos2(x0, y0),
        max: pos2(x1, y1),
    }
}

const NONE_TILE: Rect = rect(129.0, 34.0, 149.0, 54.0);
const DROPPER: Rect = rect(158.0, 10.0, 203.0, 57.0);
const SV: Rect = rect(MARGIN, 68.0, 149.0, 189.0);
const HUE: Rect = rect(172.0, 68.0, 188.0, 189.0);
const MODE: Rect = rect(10.0, 200.0, 55.0, 218.0);
const HEX: Rect = rect(141.0, 200.0, 203.0, 220.0);
/// The opacity bar and its percentage, under the value row.
const ALPHA: Rect = rect(62.0, 231.0, 151.0, 245.0);
const ALPHA_FIELD: Rect = rect(162.0, 228.0, 203.0, 248.0);
const BAND: Rect = rect(0.0, 258.0, WIDTH, 283.0);
const MY_TOP: f32 = 293.0;

/// How the value row shows the colour; Mode switches through them.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    Hex,
    Rgb,
    Hsb,
}

impl Mode {
    fn next(self) -> Self {
        match self {
            Mode::Hex => Mode::Rgb,
            Mode::Rgb => Mode::Hsb,
            Mode::Hsb => Mode::Hex,
        }
    }
}

fn mode_id() -> Id {
    Id::new("snapcraft-color-mode")
}

fn my_colors_id() -> Id {
    Id::new("snapcraft-my-colors")
}

/// My Colors as the app last handed them over (see [`set_my_colors`]),
/// in the order they were added.
pub fn my_colors(ctx: &egui::Context) -> Vec<Color> {
    ctx.data(|d| d.get_temp::<Vec<Color>>(my_colors_id()))
        .unwrap_or_default()
}

/// The app puts the saved My Colors here each frame and reads them back
/// with [`my_colors`] afterwards.
pub fn set_my_colors(ctx: &egui::Context, colors: &[Color]) {
    ctx.data_mut(|d| d.insert_temp(my_colors_id(), colors.to_vec()));
}

/// `c` added at the end of `list`, where the "+" was (once: a colour
/// already there stays put); past the limit the oldest goes.
pub fn add_my_color(list: &mut Vec<Color>, c: Color) {
    if list.contains(&c) {
        return;
    }
    list.push(c);
    if list.len() > MAX_MY_COLORS {
        list.remove(0);
    }
}

fn dropper_id() -> Id {
    Id::new("snapcraft-eyedropper")
}

/// The control `target` waits for a colour picked on the canvas.
pub fn start_eyedropper(ctx: &egui::Context, target: Id) {
    ctx.data_mut(|d| {
        d.insert_temp(dropper_id(), target);
        d.insert_temp(screen_request_id(), true);
    });
}

fn screen_request_id() -> Id {
    Id::new("snapcraft-eyedropper-screen")
}

/// True once after [`start_eyedropper`]: the app then picks over the whole
/// desktop (`CaptureController::start_color_pick`); where it cannot (tests,
/// the control channel) the canvas picks from the image instead.
pub fn take_screen_request(ctx: &egui::Context) -> bool {
    let asked = ctx
        .data(|d| d.get_temp::<bool>(screen_request_id()))
        .unwrap_or(false);
    if asked {
        ctx.data_mut(|d| d.remove::<bool>(screen_request_id()));
    }
    asked
}

/// The control waiting for the eyedropper, if one is.
pub fn eyedropper_target(ctx: &egui::Context) -> Option<Id> {
    ctx.data(|d| d.get_temp::<Id>(dropper_id()))
}

pub fn cancel_eyedropper(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Id>(dropper_id()));
}

/// The canvas picked `c`: the waiting control takes it next frame.
pub fn finish_eyedropper(ctx: &egui::Context, c: Color) {
    if let Some(target) = eyedropper_target(ctx) {
        cancel_eyedropper(ctx);
        ctx.data_mut(|d| d.insert_temp(target.with("picked"), c));
        ctx.request_repaint();
    }
}

/// The colour the eyedropper picked for `target`, once.
pub fn take_picked(ctx: &egui::Context, target: Id) -> Option<Color> {
    let id = target.with("picked");
    let c = ctx.data(|d| d.get_temp::<Color>(id))?;
    ctx.data_mut(|d| d.remove::<Color>(id));
    Some(c)
}

/// `new` in place of `c`, keeping the opacity `c` had (opaque when it was
/// "no colour"): the swatches, the square and the eyedropper give colours,
/// the opacity is the style's or the hex field's business.
pub fn apply_keeping_alpha(c: &mut Color, new: Color) {
    *c = new.with_alpha(if c.a == 0 { 255 } else { c.a });
}

/// Hue (degrees), saturation and brightness (0–1) of `c`.
pub fn to_hsv(c: Color) -> [f32; 3] {
    let [r, g, b] = [c.r, c.g, c.b].map(|v| v as f32 / 255.0);
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let h = if d <= 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max <= 0.0 { 0.0 } else { d / max };
    [h, s, max]
}

/// The opaque colour of hue `h` (degrees), saturation and brightness (0–1).
pub fn from_hsv([h, s, v]: [f32; 3]) -> Color {
    let h = h.rem_euclid(360.0) / 60.0;
    let (s, v) = (s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let u = |f: f32| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color::rgb(u(r), u(g), u(b))
}

/// Named colours for the eyedropper's label (common web colour names).
const NAMES: [(&str, u32); 57] = [
    ("Black", 0x000000),
    ("Charcoal", 0x36454F),
    ("Dark Grey", 0x404040),
    ("Grey", 0x808080),
    ("Silver", 0xC0C0C0),
    ("Light Grey", 0xD3D3D3),
    ("White", 0xFFFFFF),
    ("Ivory", 0xFFFFF0),
    ("Red", 0xFF0000),
    ("Crimson", 0xDC143C),
    ("Dark Red", 0x8B0000),
    ("Maroon", 0x800000),
    ("Tomato", 0xFF6347),
    ("Coral", 0xFF7F50),
    ("Salmon", 0xFA8072),
    ("Orange", 0xFFA500),
    ("Dark Orange", 0xFF8C00),
    ("Amber", 0xFFBF00),
    ("Gold", 0xFFD700),
    ("Yellow", 0xFFFF00),
    ("Light Yellow", 0xFFFFE0),
    ("Cream", 0xFFFDD0),
    ("Beige", 0xF5F5DC),
    ("Tan", 0xD2B48C),
    ("Chocolate", 0xD2691E),
    ("Brown", 0x8B4513),
    ("Olive", 0x808000),
    ("Olive Green", 0x6B8E23),
    ("Lime", 0x00FF00),
    ("Light Green", 0x90EE90),
    ("Mint", 0x98FF98),
    ("Green", 0x008000),
    ("Forest Green", 0x228B22),
    ("Dark Green", 0x006400),
    ("Teal", 0x008080),
    ("Turquoise", 0x40E0D0),
    ("Cyan", 0x00FFFF),
    ("Light Cyan", 0xE0FFFF),
    ("Pale Blue", 0xCFE8F0),
    ("Sky Blue", 0x87CEEB),
    ("Light Blue", 0xADD8E6),
    ("Azure", 0x007FFF),
    ("Dodger Blue", 0x1E90FF),
    ("Steel Blue", 0x4682B4),
    ("Royal Blue", 0x4169E1),
    ("Blue", 0x0000FF),
    ("Navy", 0x000080),
    ("Midnight Blue", 0x191970),
    ("Indigo", 0x4B0082),
    ("Violet", 0x8F00FF),
    ("Purple", 0x800080),
    ("Lavender", 0xE6E6FA),
    ("Plum", 0xDDA0DD),
    ("Magenta", 0xFF00FF),
    ("Hot Pink", 0xFF69B4),
    ("Pink", 0xFFC0CB),
    ("Rose", 0xFF007F),
];

/// The colour's name for the eyedropper's label: the named colour it is
/// ("White"), or the nearest one ("Close to Crimson").
pub fn color_name(c: Color) -> String {
    let d = |rgb: u32| {
        let [_, r, g, b] = rgb.to_be_bytes();
        let sq = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
        // "Redmean": red counts more in reddish colours, blue in bluish
        // ones, roughly as the eye weighs them (scaled by 256).
        let mean = (i32::from(c.r) + i32::from(r)) / 2;
        (512 + mean) * sq(c.r, r) + 1024 * sq(c.g, g) + (767 - mean) * sq(c.b, b)
    };
    match NAMES.iter().min_by_key(|(_, rgb)| d(*rgb)) {
        // Within about 32 steps per channel: that colour (the list is sparse,
        // so a tighter range calls nearly everything "Close to").
        Some((name, rgb)) if d(*rgb) <= 9 * 256 * 32 * 32 => (*name).to_owned(),
        Some((name, _)) => format!("Close to {name}"),
        None => String::new(),
    }
}

/// The eyedropper's label beside the pointer at `at`: the colour, its hex
/// value and name on a dark chip, kept inside `area`.
pub fn paint_pick_chip(p: &egui::Painter, area: Rect, at: egui::Pos2, c: Color) {
    let hex = c.with_alpha(255).to_hex();
    let name = color_name(c);
    let font = FontId::proportional(12.0);
    let w = p
        .layout_no_wrap(hex.clone(), font.clone(), Color32::WHITE)
        .size()
        .x
        .max(
            p.layout_no_wrap(name.clone(), font.clone(), Color32::WHITE)
                .size()
                .x,
        );
    let size = vec2(38.0 + w + 8.0, 36.0);
    let mut min = at + vec2(16.0, 16.0);
    if min.x + size.x > area.right() {
        min.x = at.x - 16.0 - size.x;
    }
    if min.y + size.y > area.bottom() {
        min.y = at.y - 16.0 - size.y;
    }
    let chip = Rect::from_min_size(min, size);
    p.add(
        egui::epaint::Shadow {
            offset: [0, 2],
            blur: 8,
            spread: 0,
            color: Color32::from_black_alpha(80),
        }
        .as_shape(chip, 5),
    );
    p.rect_filled(chip, 5, Color32::from_rgb(51, 51, 51));
    let sw = Rect::from_min_size(chip.min + vec2(7.0, 7.0), vec2(22.0, 22.0));
    p.rect_filled(sw, 2, to32(c.with_alpha(255)));
    p.rect_stroke(sw, 2, Stroke::new(1.5, Color32::WHITE), StrokeKind::Inside);
    p.text(
        pos2(sw.right() + 8.0, chip.top() + 11.0),
        Align2::LEFT_CENTER,
        hex,
        font.clone(),
        Color32::WHITE,
    );
    p.text(
        pos2(sw.right() + 8.0, chip.bottom() - 11.0),
        Align2::LEFT_CENTER,
        name,
        font,
        Color32::WHITE,
    );
}

fn to32(c: Color) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

/// The popup's height with `ctx`'s My Colors (one more row per eight).
pub fn popup_height(ctx: &egui::Context) -> f32 {
    let rows = (my_colors(ctx).len() + 1).div_ceil(PER_ROW).max(1) as f32;
    MY_TOP + rows * PITCH - (PITCH - SWATCH) + MARGIN
}

/// Opens the colour popup under `resp` (a colour control) and returns true
/// when `c` changed. `allow_none` offers "no colour"; `dropper` offers the
/// eyedropper (not from a window of its own: it picks on the canvas).
pub fn show_popup(
    resp: &Response,
    align: egui::RectAlign,
    c: &mut Color,
    allow_none: bool,
    dropper: bool,
) -> bool {
    let pal = Palette::get(&resp.ctx);
    let frame = egui::Frame::new()
        .fill(pal.header)
        .stroke(Stroke::new(1.0, pal.selected))
        .corner_radius(4)
        .shadow(resp.ctx.global_style().visuals.popup_shadow);
    let mut changed = false;
    let shown = egui::Popup::menu(resp)
        .align(align)
        .gap(8.0)
        .width(WIDTH)
        .frame(frame)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            changed = popup(ui, c, allow_none, dropper.then_some(resp.id));
        });
    // A notch pointing at the control, as the reference app's popups have.
    if let Some(shown) = shown {
        let r = shown.response.rect;
        if r.top() >= resp.rect.bottom() {
            let x = resp
                .rect
                .center()
                .x
                .clamp(r.left() + 12.0, r.right() - 12.0);
            let p = resp.ctx.layer_painter(shown.response.layer_id);
            let (l, t, rt) = (
                pos2(x - 7.0, r.top() + 1.0),
                pos2(x, r.top() - 6.0),
                pos2(x + 7.0, r.top() + 1.0),
            );
            p.add(Shape::convex_polygon(
                vec![l, t, rt],
                pal.header,
                Stroke::NONE,
            ));
            p.line(vec![l, t, rt], Stroke::new(1.0, pal.selected));
        }
    }
    changed
}

/// The colour popup as a borderless window of its own under `resp`, for
/// controls in a small dialog window: an egui popup cannot leave its window,
/// and the dialog keeps its size. A click on the control opens and closes it;
/// Esc or a click elsewhere (the window losing focus) closes it. True when `c`
/// changed.
pub fn show_popup_window(resp: &Response, c: &mut Color, allow_none: bool) -> bool {
    let ctx = &resp.ctx;
    let open_id = resp.id.with("popup-window");
    // (open, focused once, skip a click): it closes on losing focus only
    // after having had it; a press on the control itself closes it that way,
    // and the click that follows must not open it again.
    let (mut open, mut focused, mut skip) = ctx
        .data(|d| d.get_temp::<(bool, bool, bool)>(open_id))
        .unwrap_or_default();
    if resp.clicked() {
        if std::mem::take(&mut skip) {
            open = false;
        } else {
            open = !open;
        }
        focused = false;
    }
    let mut changed = false;
    if open {
        let pal = Palette::get(ctx);
        let size = vec2(WIDTH, popup_height(ctx));
        // Centred under the control, in screen points.
        let origin = ctx
            .input(|i| i.viewport().inner_rect)
            .map_or(egui::Pos2::ZERO, |r| r.min);
        let at = origin + vec2(resp.rect.center().x - WIDTH / 2.0, resp.rect.bottom() + 4.0);
        let builder = egui::ViewportBuilder::default()
            .with_title("SnapCraft Colours")
            .with_decorations(false)
            .with_resizable(false)
            .with_taskbar(false)
            .with_always_on_top()
            .with_active(true)
            .with_position(at)
            .with_inner_size(size);
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of(open_id), builder, |ui, _| {
            let (esc, has_focus, close) = ui.ctx().input(|i| {
                (
                    i.key_pressed(egui::Key::Escape),
                    i.viewport().focused,
                    i.viewport().close_requested(),
                )
            });
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(pal.header)
                        .stroke(Stroke::new(1.0, pal.selected)),
                )
                .show(ui, |ui| {
                    changed = popup(ui, c, allow_none, None);
                });
            match has_focus {
                Some(true) => focused = true,
                Some(false) if focused => {
                    open = false;
                    skip = resp.contains_pointer();
                }
                _ => {}
            }
            if esc || close {
                open = false;
            }
        });
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(open_id, (open, focused, skip)));
    changed
}

/// The popup's body; true when `c` changed. `dropper`: the control the
/// eyedropper picks for (None: no eyedropper here).
pub fn popup(ui: &mut Ui, c: &mut Color, allow_none: bool, dropper: Option<Id>) -> bool {
    let pal = Palette::get(ui.ctx());
    let mut mine = my_colors(ui.ctx());
    let height = popup_height(ui.ctx());
    let (area, _) = ui.allocate_exact_size(vec2(WIDTH, height), Sense::hover());
    // On whole pixels, so the swatches and their rings stay crisp and true.
    let o = area.min.to_vec2().round();
    let at = |r: Rect| r.translate(o);
    let id = ui.id().with("color-picker");
    let before = *c;

    // ---- swatches and "no colour"
    for (i, col) in SWATCHES.iter().enumerate() {
        let r = Rect::from_min_size(
            pos2(
                MARGIN + (i % 4) as f32 * PITCH,
                10.0 + (i / 4) as f32 * PITCH,
            ),
            Vec2::splat(SWATCH),
        );
        let sel = c.a > 0 && col.with_alpha(c.a) == *c;
        if swatch(ui, at(r), id.with(("swatch", i)), *col, sel)
            .on_hover_text(col.to_hex())
            .clicked()
        {
            apply_keeping_alpha(c, *col);
        }
    }
    if allow_none {
        let r = at(NONE_TILE);
        let resp = ui.interact(r, id.with("none"), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "No colour"));
        let resp = resp.on_hover_text("No colour");
        props::checker(ui.painter(), r);
        ring(ui, r, c.a == 0, resp.hovered());
        if resp.clicked() {
            *c = c.with_alpha(0);
        }
    }

    // ---- eyedropper
    let r = at(DROPPER);
    let enabled = dropper.is_some();
    let resp = ui.interact(
        r,
        id.with("dropper"),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, "Eyedropper"));
    raised(ui, r, resp.hovered() && enabled);
    crate::icons::paint(
        ui.painter(),
        r.shrink(8.0),
        crate::icons::Icon::Eyedropper,
        if enabled {
            pal.icon
        } else {
            pal.text_dim.gamma_multiply(0.5)
        },
    );
    if enabled {
        let resp = resp.on_hover_text("Pick a colour from the image (Esc cancels)");
        if resp.clicked()
            && let Some(target) = dropper
        {
            start_eyedropper(ui.ctx(), target);
            ui.close();
        }
    } else {
        resp.on_hover_text("The eyedropper picks from the image in the editor");
    }

    // ---- saturation/brightness square and hue bar
    // Hue, saturation and brightness are kept between frames: a grey has no
    // hue of its own, and the square should not jump back to red.
    let hsv_id = id.with("hsv");
    let mut hsv = match ui.data(|d| d.get_temp::<(Color, [f32; 3])>(hsv_id)) {
        Some((was, hsv)) if was.with_alpha(255) == c.with_alpha(255) => hsv,
        Some((_, [h, ..])) => keep_hue(to_hsv(*c), h),
        None => to_hsv(*c),
    };
    let sv = at(SV);
    let resp = ui.interact(sv, id.with("sv"), Sense::click_and_drag());
    if resp.is_pointer_button_down_on()
        && let Some(p) = resp.interact_pointer_pos()
    {
        hsv[1] = ((p.x - sv.left()) / sv.width()).clamp(0.0, 1.0);
        hsv[2] = (1.0 - (p.y - sv.top()) / sv.height()).clamp(0.0, 1.0);
        apply_keeping_alpha(c, from_hsv(hsv));
    }
    paint_sv(ui, sv, hsv);
    let hue = at(HUE);
    let resp = ui.interact(
        hue.expand2(vec2(4.0, 4.0)),
        id.with("hue"),
        Sense::click_and_drag(),
    );
    if resp.is_pointer_button_down_on()
        && let Some(p) = resp.interact_pointer_pos()
    {
        hsv[0] = (1.0 - (p.y - hue.top()) / hue.height()).clamp(0.0, 1.0) * 360.0;
        apply_keeping_alpha(c, from_hsv(hsv));
    }
    paint_hue(ui, hue, hsv[0]);

    // ---- Mode and the value fields
    let mut mode = ui
        .data(|d| d.get_temp::<Mode>(mode_id()))
        .unwrap_or_default();
    let r = at(MODE);
    let resp = ui
        .interact(r, id.with("mode"), Sense::click())
        .on_hover_text("Show the colour as Hex, RGB or HSB values");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Mode"));
    raised(ui, r, resp.hovered());
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        "Mode",
        FontId::proportional(11.5),
        pal.text,
    );
    if resp.clicked() {
        mode = mode.next();
        ui.data_mut(|d| d.insert_temp(mode_id(), mode));
    }
    match mode {
        Mode::Hex => hex_field(ui, at(HEX), id.with("hex"), c),
        Mode::Rgb => {
            let mut v = [c.r, c.g, c.b].map(u32::from);
            if number_row(ui, o, id.with("rgb"), ["R:", "G:", "B:"], &mut v, [255; 3]) {
                let [r, g, b] = v.map(|x| x.min(255) as u8);
                apply_keeping_alpha(c, Color::rgb(r, g, b));
            }
        }
        Mode::Hsb => {
            let mut v = [
                hsv[0].round() as u32 % 360,
                (hsv[1] * 100.0).round() as u32,
                (hsv[2] * 100.0).round() as u32,
            ];
            if number_row(
                ui,
                o,
                id.with("hsb"),
                ["H:", "S:", "B:"],
                &mut v,
                [359, 100, 100],
            ) {
                hsv = [v[0] as f32, v[1] as f32 / 100.0, v[2] as f32 / 100.0];
                apply_keeping_alpha(c, from_hsv(hsv));
            }
        }
    }

    // ---- Opacity (the reference app has none): drag the bar or type a percentage.
    // Where "no colour" is not offered, it stops at 1 %.
    let min_pct = u32::from(!allow_none);
    let bar = at(ALPHA);
    ui.painter().text(
        pos2(MARGIN + o.x, bar.center().y),
        Align2::LEFT_CENTER,
        "Opacity:",
        FontId::proportional(12.0),
        pal.text,
    );
    let resp = ui.interact(
        bar.expand2(vec2(4.0, 4.0)),
        id.with("alpha"),
        Sense::click_and_drag(),
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, "Opacity"));
    if resp.is_pointer_button_down_on()
        && let Some(p) = resp.interact_pointer_pos()
    {
        let t = ((p.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
        let pct = ((t * 100.0).round() as u32).max(min_pct);
        *c = c.with_alpha(alpha_of(pct));
    }
    paint_alpha(ui, bar, *c);
    let mut pct = percent_of(c.a);
    let before_pct = pct;
    props::number_field(
        ui,
        at(ALPHA_FIELD),
        id.with("alpha-field"),
        &mut pct,
        "%",
        min_pct..=100,
        true,
    );
    if pct != before_pct {
        *c = c.with_alpha(alpha_of(pct));
    }

    // ---- My Colors
    let band = at(BAND);
    ui.painter().rect_filled(band, 0, pal.border);
    ui.painter().text(
        band.center(),
        Align2::CENTER_CENTER,
        "My Colors",
        FontId::proportional(13.0),
        pal.text,
    );
    let tile = |i: usize| {
        at(Rect::from_min_size(
            pos2(
                MARGIN + (i % PER_ROW) as f32 * PITCH,
                MY_TOP + (i / PER_ROW) as f32 * PITCH,
            ),
            Vec2::splat(SWATCH),
        ))
    };
    // "+" comes after the saved colours, as in the reference app.
    let plus = tile(mine.len());
    let can_add = c.a > 0;
    let resp = ui.interact(
        plus,
        id.with("add-mine"),
        if can_add {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, can_add, "Add to My Colors")
    });
    raised(ui, plus, resp.hovered() && can_add);
    crate::icons::paint(
        ui.painter(),
        plus.shrink(4.0),
        crate::icons::Icon::Plus,
        if can_add {
            pal.icon
        } else {
            pal.text_dim.gamma_multiply(0.5)
        },
    );
    let mut mine_changed = false;
    if resp
        .on_hover_text("Add the current colour to My Colors")
        .clicked()
        && can_add
    {
        add_my_color(&mut mine, *c);
        mine_changed = true;
    }
    let mut remove = None;
    for (i, col) in mine.iter().enumerate() {
        let r = tile(i);
        let resp = ui.interact(r, id.with(("mine", i)), Sense::click());
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                true,
                format!("My colour {}", col.to_hex()),
            )
        });
        props::checker(ui.painter(), r);
        ui.painter().rect_filled(r, 2, to32(*col));
        ring(ui, r, *col == *c, resp.hovered());
        let resp = resp.on_hover_text(format!("{} · right-click removes it", col.to_hex()));
        if resp.clicked() {
            *c = *col;
        }
        if resp.secondary_clicked() {
            remove = Some(i);
        }
    }
    if let Some(i) = remove {
        mine.remove(i);
        mine_changed = true;
    }
    if mine_changed {
        set_my_colors(ui.ctx(), &mine);
    }

    if *c != before && c.a > 0 && c.with_alpha(255) != from_hsv(hsv) {
        hsv = keep_hue(to_hsv(*c), hsv[0]);
    }
    ui.data_mut(|d| d.insert_temp(hsv_id, (*c, hsv)));
    *c != before
}

/// `hsv` with hue `h` when its own hue means nothing (a grey or black).
fn keep_hue(hsv: [f32; 3], h: f32) -> [f32; 3] {
    if hsv[1] <= 0.0 || hsv[2] <= 0.0 {
        [h, hsv[1], hsv[2]]
    } else {
        hsv
    }
}

/// A colour square with a ring when it is the current colour.
fn swatch(ui: &mut Ui, r: Rect, id: Id, c: Color, selected: bool) -> Response {
    let resp = ui.interact(r, id, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, c.to_hex()));
    ui.painter().rect_filled(r, 2, to32(c));
    ring(ui, r, selected, resp.hovered());
    resp
}

/// The thin edge of a colour tile; an accent ring round the current one,
/// a darker edge under the pointer.
fn ring(ui: &Ui, r: Rect, selected: bool, hovered: bool) {
    let pal = Palette::get(ui.ctx());
    let p = ui.painter();
    p.rect_stroke(
        r,
        2,
        Stroke::new(
            1.0,
            Color32::from_black_alpha(if hovered { 110 } else { 40 }),
        ),
        StrokeKind::Inside,
    );
    if selected {
        p.rect_stroke(
            r.expand(1.0),
            3,
            Stroke::new(2.0, pal.accent),
            StrokeKind::Outside,
        );
    }
}

/// The reference app's raised off-white button face with a soft shadow.
fn raised(ui: &Ui, r: Rect, hovered: bool) {
    let pal = Palette::get(ui.ctx());
    props::tile_shadow(ui, r);
    let p = ui.painter();
    p.rect_filled(
        r,
        4,
        if hovered {
            pal.hover
        } else {
            props::field_bg(ui)
        },
    );
    p.rect_stroke(r, 4, Stroke::new(1.0, pal.border), StrokeKind::Inside);
}

/// White at the top left, the hue at the top right, black along the
/// bottom; the ring marks saturation and brightness.
fn paint_sv(ui: &Ui, r: Rect, [h, s, v]: [f32; 3]) {
    const N: usize = 12;
    let mut mesh = Mesh::default();
    for j in 0..=N {
        for i in 0..=N {
            let (x, y) = (i as f32 / N as f32, j as f32 / N as f32);
            mesh.colored_vertex(
                pos2(r.left() + x * r.width(), r.top() + y * r.height()),
                to32(from_hsv([h, x, 1.0 - y])),
            );
        }
    }
    let row = (N + 1) as u32;
    for j in 0..N as u32 {
        for i in 0..N as u32 {
            let a = j * row + i;
            mesh.add_triangle(a, a + 1, a + row);
            mesh.add_triangle(a + 1, a + row + 1, a + row);
        }
    }
    let p = ui.painter();
    p.add(mesh);
    p.rect_stroke(r, 0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Outside);
    let at = pos2(r.left() + s * r.width(), r.top() + (1.0 - v) * r.height());
    p.circle_stroke(at, 7.0, Stroke::new(1.0, Color32::from_black_alpha(90)));
    p.circle_stroke(at, 5.5, Stroke::new(2.0, Color32::WHITE));
}

/// The hues from red at the top round to red at the bottom; the marker
/// shows the current hue.
fn paint_hue(ui: &Ui, r: Rect, h: f32) {
    const STOPS: usize = 12;
    let mut mesh = Mesh::default();
    for k in 0..=STOPS {
        let t = k as f32 / STOPS as f32;
        let c = to32(from_hsv([360.0 * (1.0 - t), 1.0, 1.0]));
        let y = r.top() + t * r.height();
        mesh.colored_vertex(pos2(r.left(), y), c);
        mesh.colored_vertex(pos2(r.right(), y), c);
    }
    for k in 0..STOPS as u32 {
        let a = 2 * k;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 3, a + 2);
    }
    let pal = Palette::get(ui.ctx());
    let p = ui.painter();
    p.add(mesh);
    p.rect_stroke(r, 0, Stroke::new(1.0, Color32::BLACK), StrokeKind::Outside);
    let y = r.top() + (1.0 - h / 360.0) * r.height();
    let m = Rect::from_center_size(pos2(r.center().x, y), vec2(r.width() + 8.0, 8.0));
    p.rect_filled(m, 1, props::field_bg(ui));
    p.rect_stroke(m, 1, Stroke::new(1.0, pal.border), StrokeKind::Inside);
    p.rect_filled(m.shrink(2.0), 0, to32(from_hsv([h, 1.0, 1.0])));
}

/// Opacity in whole percent for an alpha value, and back.
fn percent_of(a: u8) -> u32 {
    (u32::from(a) * 100 + 127) / 255
}

fn alpha_of(pct: u32) -> u8 {
    u8::try_from((pct.min(100) * 255 + 50) / 100).unwrap_or(u8::MAX)
}

/// The opacity bar: checks showing through the colour from clear at the
/// left to solid at the right; the marker shows the current opacity.
fn paint_alpha(ui: &Ui, r: Rect, c: Color) {
    let p = ui.painter();
    let side = r.height() / 2.0;
    p.rect_filled(r, 0, Color32::WHITE);
    let cols = (r.width() / side).ceil() as usize;
    for row in 0..2 {
        for col in (row % 2..cols).step_by(2) {
            let min = r.min + vec2(col as f32 * side, row as f32 * side);
            let check = Rect::from_min_size(min, Vec2::splat(side)).intersect(r);
            p.rect_filled(check, 0, Color32::from_gray(205));
        }
    }
    let mut mesh = Mesh::default();
    let clear = to32(c.with_alpha(0));
    let solid = to32(c.with_alpha(255));
    mesh.colored_vertex(r.left_top(), clear);
    mesh.colored_vertex(r.right_top(), solid);
    mesh.colored_vertex(r.left_bottom(), clear);
    mesh.colored_vertex(r.right_bottom(), solid);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    p.add(mesh);
    let pal = Palette::get(ui.ctx());
    p.rect_stroke(r, 0, Stroke::new(1.0, pal.border), StrokeKind::Outside);
    let x = r.left() + f32::from(c.a) / 255.0 * r.width();
    let m = Rect::from_center_size(pos2(x, r.center().y), vec2(6.0, r.height() + 6.0));
    p.rect_filled(m, 1, props::field_bg(ui));
    p.rect_stroke(m, 1, Stroke::new(1.0, pal.text_dim), StrokeKind::Inside);
}

/// "Hex: [#RRGGBB]": a 6-digit value keeps the current opacity, 8 digits
/// set it too.
fn hex_field(ui: &mut Ui, field: Rect, id: Id, c: &mut Color) {
    let pal = Palette::get(ui.ctx());
    ui.painter().text(
        pos2(field.left() - 7.0, field.center().y),
        Align2::RIGHT_CENTER,
        "Hex:",
        FontId::proportional(12.0),
        pal.text,
    );
    props::field_box(ui, field);
    let mut buf = ui
        .data(|d| d.get_temp::<String>(id))
        // Empty for "no colour" (its hex would be "#00000000"); the opacity
        // has its own row, so six digits.
        .unwrap_or_else(|| {
            if c.a == 0 {
                String::new()
            } else {
                c.with_alpha(255).to_hex()
            }
        });
    let edit = ui.put(
        field.shrink2(vec2(4.0, 0.0)),
        egui::TextEdit::singleline(&mut buf)
            .id(id.with("edit"))
            .frame(egui::Frame::NONE)
            .horizontal_align(egui::Align::RIGHT)
            .vertical_align(egui::Align::Center)
            .font(FontId::proportional(12.0))
            .text_color(pal.text)
            .char_limit(9),
    );
    if edit.changed()
        && let Some(h) = Color::from_hex(&buf)
    {
        let digits = buf.trim().trim_start_matches('#').len();
        if digits == 8 {
            *c = h;
        } else {
            apply_keeping_alpha(c, h);
        }
    }
    if edit.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, buf));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
}

/// Three labelled number boxes in the value row ("R [ ] G [ ] B [ ]");
/// true when one of them changed.
fn number_row(
    ui: &mut Ui,
    o: Vec2,
    id: Id,
    labels: [&str; 3],
    v: &mut [u32; 3],
    max: [u32; 3],
) -> bool {
    let pal = Palette::get(ui.ctx());
    let mut changed = false;
    for (k, ((label, v), max)) in labels.into_iter().zip(v.iter_mut()).zip(max).enumerate() {
        // "R: [232]" three times, flush right: label, then a 28 px box.
        let left = 77.0 + k as f32 * 49.0;
        let field = rect(left, HEX.top(), left + 28.0, HEX.bottom()).translate(o);
        ui.painter().text(
            pos2(field.left() - 3.0, field.center().y),
            Align2::RIGHT_CENTER,
            label,
            FontId::proportional(12.0),
            pal.text,
        );
        let before = *v;
        props::number_field(ui, field, id.with(label), v, "", 0..=max, true);
        changed |= *v != before;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trips_every_swatch() {
        for c in SWATCHES {
            assert_eq!(from_hsv(to_hsv(c)), c, "{}", c.to_hex());
        }
        assert_eq!(from_hsv([0.0, 1.0, 1.0]), Color::rgb(255, 0, 0));
        assert_eq!(from_hsv([120.0, 1.0, 1.0]), Color::rgb(0, 255, 0));
        assert_eq!(from_hsv([240.0, 1.0, 0.5]), Color::rgb(0, 0, 128));
        assert_eq!(from_hsv([360.0, 1.0, 1.0]), Color::rgb(255, 0, 0));
        let [h, s, v] = to_hsv(Color::rgb(255, 128, 0));
        assert!((h - 30.1).abs() < 0.2 && (s - 1.0).abs() < 1e-6 && (v - 1.0).abs() < 1e-6);
    }

    #[test]
    fn opacity_percent_round_trips() {
        for pct in 0..=100 {
            assert_eq!(percent_of(alpha_of(pct)), pct);
        }
        assert_eq!(alpha_of(100), 255);
        assert_eq!(alpha_of(0), 0);
        assert_eq!(alpha_of(500), 255);
        assert_eq!(percent_of(128), 50);
    }

    #[test]
    fn colours_get_plain_names() {
        assert_eq!(color_name(Color::WHITE), "White");
        assert_eq!(color_name(Color::BLACK), "Black");
        assert_eq!(color_name(Color::rgb(2, 3, 1)), "Black");
        assert_eq!(color_name(Color::rgb(30, 30, 30)), "Black");
        assert_eq!(color_name(Color::rgb(60, 60, 60)), "Dark Grey");
        assert_eq!(color_name(Color::RED), "Crimson");
        assert_eq!(color_name(Color::rgb(30, 144, 255)), "Dodger Blue");
        assert_eq!(color_name(Color::rgb(207, 233, 239)), "Pale Blue");
    }

    #[test]
    fn my_colors_grow_at_the_end_without_repeats() {
        let mut list = Vec::new();
        for i in 0..30u8 {
            add_my_color(&mut list, Color::rgb(i, 0, 0));
        }
        assert_eq!(list.len(), MAX_MY_COLORS);
        assert_eq!(list.last(), Some(&Color::rgb(29, 0, 0)));
        assert_eq!(
            list.first(),
            Some(&Color::rgb(30 - MAX_MY_COLORS as u8, 0, 0))
        );
        let before = list.clone();
        add_my_color(&mut list, Color::rgb(20, 0, 0));
        assert_eq!(list, before, "a colour already there stays put");
    }

    #[test]
    fn picking_keeps_the_opacity() {
        let mut c = Color::rgba(0, 0, 0, 140);
        apply_keeping_alpha(&mut c, Color::RED);
        assert_eq!(c, Color::RED.with_alpha(140));
        let mut none = Color::TRANSPARENT;
        apply_keeping_alpha(&mut none, Color::BLUE);
        assert_eq!(none, Color::BLUE);
    }

    #[test]
    fn the_eyedropper_hands_the_colour_to_the_waiting_control() {
        let ctx = egui::Context::default();
        let target = Id::new("fill");
        assert_eq!(eyedropper_target(&ctx), None);
        finish_eyedropper(&ctx, Color::RED);
        assert_eq!(take_picked(&ctx, target), None, "nobody asked");
        start_eyedropper(&ctx, target);
        assert_eq!(eyedropper_target(&ctx), Some(target));
        finish_eyedropper(&ctx, Color::GREEN);
        assert_eq!(eyedropper_target(&ctx), None);
        assert_eq!(take_picked(&ctx, target), Some(Color::GREEN));
        assert_eq!(take_picked(&ctx, target), None, "taken once");
        start_eyedropper(&ctx, target);
        cancel_eyedropper(&ctx);
        assert_eq!(eyedropper_target(&ctx), None);
    }
}
