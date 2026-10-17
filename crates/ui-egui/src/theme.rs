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
}

impl Palette {
    pub fn get(ctx: &Context) -> Palette {
        if ctx.global_style().visuals.dark_mode {
            Self::DARK
        } else {
            Self::LIGHT
        }
    }

    /// Cool blue-grey chrome around a near-white canvas.
    pub const LIGHT: Palette = Palette {
        chrome: Color32::from_rgb(232, 239, 245),
        toolbar: Color32::from_rgb(232, 239, 245),
        panel: Color32::from_rgb(231, 240, 245),
        canvas_bg: Color32::from_rgb(248, 251, 255),
        tray: Color32::from_rgb(239, 243, 250),
        text: Color32::from_rgb(33, 37, 43),
        text_dim: Color32::from_rgb(104, 112, 122),
        border: Color32::from_rgb(208, 217, 222),
        accent: Color32::from_rgb(45, 122, 176),
        accent_soft: Color32::from_rgb(212, 229, 242),
        capture_red: Color32::from_rgb(226, 54, 45),
        hover: Color32::from_rgb(218, 228, 236),
        icon: Color32::from_rgb(52, 60, 68),
        header: Color32::from_rgb(208, 217, 224),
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
