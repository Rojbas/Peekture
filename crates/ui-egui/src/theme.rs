//! Look & feel: a clean, reference-like light theme plus a dark variant.

use egui::{Color32, Context, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Visuals};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeChoice {
    #[default]
    Light,
    Dark,
    /// Follow the operating system's light / dark setting.
    System,
}

impl ThemeChoice {
    /// Whether this choice currently means the dark theme. `System` asks the
    /// operating system and falls back to light when it does not say.
    pub fn is_dark(self, ctx: &Context) -> bool {
        match self {
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
            ThemeChoice::System => ctx.system_theme() == Some(egui::Theme::Dark),
        }
    }
}

/// Semantic colors used by custom-painted widgets.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub chrome: Color32,
    pub toolbar: Color32,
    pub panel: Color32,
    pub canvas_bg: Color32,
    pub tray: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub border: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub capture_red: Color32,
    pub hover: Color32,
    pub icon: Color32,
    /// Section header bands in the side panel ("Quick Styles", …).
    pub header: Color32,
    /// Background of the selected toolbar button.
    pub selected: Color32,
}

impl Palette {
    pub fn get(ctx: &Context) -> Palette {
        if ctx.global_style().visuals.dark_mode {
            Self::DARK
        } else {
            Self::LIGHT
        }
    }

    /// White chrome around a light grey canvas (the reference app 2026 look).
    pub const LIGHT: Palette = Palette {
        chrome: Color32::WHITE,
        toolbar: Color32::WHITE,
        panel: Color32::WHITE,
        canvas_bg: Color32::from_rgb(244, 245, 246),
        tray: Color32::from_rgb(244, 245, 246),
        text: Color32::from_rgb(34, 36, 38),
        text_dim: Color32::from_rgb(107, 112, 117),
        border: Color32::from_rgb(209, 212, 213),
        accent: Color32::from_rgb(8, 122, 203),
        accent_soft: Color32::from_rgb(225, 238, 248),
        capture_red: Color32::from_rgb(226, 54, 45),
        hover: Color32::from_rgb(238, 240, 241),
        icon: Color32::from_rgb(58, 63, 68),
        header: Color32::from_rgb(239, 240, 241),
        selected: Color32::from_rgb(226, 228, 229),
    };

    pub const DARK: Palette = Palette {
        chrome: Color32::from_rgb(38, 39, 43),
        toolbar: Color32::from_rgb(45, 46, 51),
        panel: Color32::from_rgb(42, 43, 47),
        canvas_bg: Color32::from_rgb(28, 29, 32),
        tray: Color32::from_rgb(34, 35, 39),
        text: Color32::from_rgb(232, 233, 236),
        text_dim: Color32::from_rgb(160, 163, 170),
        border: Color32::from_rgb(62, 64, 70),
        accent: Color32::from_rgb(64, 156, 255),
        accent_soft: Color32::from_rgb(40, 62, 92),
        capture_red: Color32::from_rgb(232, 64, 54),
        hover: Color32::from_rgb(58, 60, 66),
        icon: Color32::from_rgb(220, 222, 226),
        header: Color32::from_rgb(52, 54, 60),
        selected: Color32::from_rgb(64, 66, 72),
    };
}

pub fn apply(ctx: &Context, dark: bool) {
    let (mut v, p) = if dark {
        (Visuals::dark(), Palette::DARK)
    } else {
        (Visuals::light(), Palette::LIGHT)
    };
    v.panel_fill = p.chrome;
    v.window_fill = p.panel;
    v.extreme_bg_color = if dark {
        Color32::from_rgb(30, 31, 34)
    } else {
        Color32::WHITE
    };
    v.selection.bg_fill = p.accent;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.hyperlink_color = p.accent;
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
    v.widgets.hovered.weak_bg_fill = p.hover;
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(5);
    }
    let theme = if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    };
    ctx.set_theme(theme);
    ctx.set_visuals_of(theme, v);
    ctx.style_mut_of(theme, |s| {
        s.spacing.item_spacing = egui::vec2(6.0, 5.0);
        s.spacing.button_padding = egui::vec2(8.0, 4.0);
        s.spacing.interact_size.y = 24.0;
        s.text_styles
            .insert(TextStyle::Body, FontId::new(13.5, FontFamily::Proportional));
        s.text_styles.insert(
            TextStyle::Button,
            FontId::new(13.5, FontFamily::Proportional),
        );
        s.text_styles.insert(
            TextStyle::Small,
            FontId::new(11.0, FontFamily::Proportional),
        );
        s.text_styles.insert(
            TextStyle::Heading,
            FontId::new(17.0, FontFamily::Proportional),
        );
    });
}

/// Try to use the system UI font (Segoe UI on Windows) for the interface.
pub fn install_system_font(ctx: &Context) {
    let candidates = [
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "/System/Library/Fonts/SFNS.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ];
    let Some(bytes) = candidates.iter().find_map(|p| std::fs::read(p).ok()) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "system-ui".into(),
        std::sync::Arc::new(egui::FontData::from_owned(bytes)),
    );
    if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
        list.insert(0, "system-ui".into());
    }
    ctx.set_fonts(fonts);
}

/// A menu entry from "Label\tShortcut": the shortcut is drawn right-aligned
/// in its own column (a plain tab only adds a gap).
pub fn menu_item(text: impl Into<String>) -> egui::Button<'static> {
    let text: String = text.into();
    match text.split_once('\t') {
        Some((label, shortcut)) => {
            egui::Button::new(label.to_owned()).shortcut_text(shortcut.to_owned())
        }
        None => egui::Button::new(text),
    }
}

/// An on/off switch (a pill with a sliding knob), for option lists.
pub fn toggle_switch(ui: &mut egui::Ui, on: &mut bool, enabled: bool) -> egui::Response {
    let pal = Palette::get(ui.ctx());
    let size = egui::vec2(38.0, 20.0);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, mut resp) = ui.allocate_exact_size(size, sense);
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let off = if ui.visuals().dark_mode {
        Color32::from_gray(90)
    } else {
        Color32::from_rgb(176, 186, 196)
    };
    let mut track = lerp_color(off, pal.accent, t);
    if !enabled {
        track = track.gamma_multiply(0.45);
    }
    let r = rect.height() / 2.0;
    ui.painter().rect_filled(rect, r, track);
    let x = egui::lerp(rect.left() + r..=rect.right() - r, t);
    ui.painter()
        .circle_filled(egui::pos2(x, rect.center().y), r - 3.0, Color32::WHITE);
    let value = *on;
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, value, ""));
    resp
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}
