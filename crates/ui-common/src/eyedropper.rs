//! The eyedropper's hand-over, shared by the colour popup (Editor) and the
//! desktop picker overlay (capture): the control asks for a colour
//! ([`start_eyedropper`]), the canvas or the overlay samples a click
//! ([`eyedropper_target`], [`finish_eyedropper`]) and the control takes it
//! on its next frame ([`take_picked`]). Also the chip that names the colour
//! under the pointer ([`paint_pick_chip`]).

use egui::{Align2, Color32, FontId, Id, Rect, Stroke, StrokeKind, pos2, vec2};
use peekture_doc::Color;

fn dropper_id() -> Id {
    Id::new("peekture-eyedropper")
}

/// The control `target` waits for a colour picked on the canvas.
pub fn start_eyedropper(ctx: &egui::Context, target: Id) {
    ctx.data_mut(|d| {
        d.insert_temp(dropper_id(), target);
        d.insert_temp(screen_request_id(), true);
    });
}

fn screen_request_id() -> Id {
    Id::new("peekture-eyedropper-screen")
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
