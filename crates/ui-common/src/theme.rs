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
    /// The Capture Window, behind its white fields.
    pub capture_bg: Color32,
    /// A flat button at rest: seen on the white workspace.
    pub button_flat: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub border: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    /// Text and marks drawn on an `accent` fill (white on blue; dark on dark mode's light blue).
    pub on_accent: Color32,
    pub capture_red: Color32,
    pub hover: Color32,
    pub icon: Color32,
    /// Section header bands in the side panel ("Quick Styles", …).
    pub header: Color32,
    /// Background of the selected toolbar button.
    pub selected: Color32,
    /// The bar under the selected tool, over the toolbar's accent line.
    pub tool_marker: Color32,
}

impl Palette {
    pub fn get(ctx: &Context) -> Palette {
        if ctx.global_style().visuals.dark_mode {
            Self::DARK
        } else {
            Self::LIGHT
        }
    }

    /// White throughout, with grey lines between the parts.
    pub const LIGHT: Palette = Palette {
        chrome: Color32::WHITE,
        toolbar: Color32::WHITE,
        panel: Color32::WHITE,
        canvas_bg: Color32::WHITE,
        tray: Color32::WHITE,
        capture_bg: Color32::from_rgb(244, 245, 246),
        button_flat: Color32::from_rgb(244, 245, 246),
        text: Color32::from_rgb(34, 36, 38),
        text_dim: Color32::from_rgb(95, 99, 104),
        border: Color32::from_rgb(209, 212, 213),
        accent: Color32::from_rgb(8, 122, 203),
        accent_soft: Color32::from_rgb(225, 238, 248),
        on_accent: Color32::WHITE,
        capture_red: Color32::from_rgb(214, 43, 36),
        hover: Color32::from_rgb(238, 240, 241),
        icon: Color32::from_rgb(58, 63, 68),
        header: Color32::from_rgb(239, 240, 241),
        selected: Color32::from_rgb(226, 228, 229),
        tool_marker: Color32::from_rgb(117, 214, 255),
    };

    pub const DARK: Palette = Palette {
        chrome: Color32::from_rgb(38, 39, 43),
        toolbar: Color32::from_rgb(45, 46, 51),
        panel: Color32::from_rgb(42, 43, 47),
        canvas_bg: Color32::from_rgb(28, 29, 32),
        tray: Color32::from_rgb(34, 35, 39),
        capture_bg: Color32::from_rgb(28, 29, 32),
        button_flat: Color32::from_rgb(34, 35, 39),
        text: Color32::from_rgb(232, 233, 236),
        text_dim: Color32::from_rgb(176, 179, 186),
        border: Color32::from_rgb(62, 64, 70),
        accent: Color32::from_rgb(64, 156, 255),
        accent_soft: Color32::from_rgb(40, 62, 92),
        on_accent: Color32::from_rgb(18, 20, 24),
        capture_red: Color32::from_rgb(218, 46, 38),
        hover: Color32::from_rgb(58, 60, 66),
        icon: Color32::from_rgb(220, 222, 226),
        header: Color32::from_rgb(52, 54, 60),
        selected: Color32::from_rgb(64, 66, 72),
        tool_marker: Color32::from_rgb(117, 214, 255),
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
    v.selection.stroke = Stroke::new(1.0, p.on_accent);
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

/// Fill of entry fields and tiles in the dark theme.
pub const FIELD_DARK: Color32 = Color32::from_gray(58);

/// Fill and border of an entry field: white with a darker border in the
/// light theme, like the reference app's.
pub fn field_colors(ui: &egui::Ui) -> (Color32, Color32) {
    if ui.visuals().dark_mode {
        (FIELD_DARK, Palette::DARK.border)
    } else {
        (Color32::WHITE, Color32::from_rgb(163, 169, 170))
    }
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
        Color32::from_rgb(100, 110, 111)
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

/// A check box in our look: an accent box with a white tick when on.
/// egui's own `checkbox`/`Checkbox` are banned in `clippy.toml`.
pub struct Checkbox<'a> {
    checked: &'a mut bool,
    text: egui::WidgetText,
}

impl<'a> Checkbox<'a> {
    pub fn new(checked: &'a mut bool, text: impl Into<egui::WidgetText>) -> Self {
        Self {
            checked,
            text: text.into(),
        }
    }
}

impl egui::Widget for Checkbox<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let mut resp = choice(ui, self.text, *self.checked, false);
        if resp.clicked() {
            *self.checked = !*self.checked;
            resp.mark_changed();
        }
        resp
    }
}

/// A radio button in our look; egui's own are banned in `clippy.toml`.
pub struct RadioButton {
    selected: bool,
    text: egui::WidgetText,
}

impl RadioButton {
    pub fn new(selected: bool, text: impl Into<egui::WidgetText>) -> Self {
        Self {
            selected,
            text: text.into(),
        }
    }
}

impl egui::Widget for RadioButton {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        choice(ui, self.text, self.selected, true)
    }
}

/// A number box for `v` that keeps what the user drags or types within
/// `range`, and leaves a value already outside it alone. egui's own
/// `DragValue::range` pulls such a value in as soon as it is shown, and
/// reports a change: a step numbered 1000 became 999 with an undo step
/// just by being selected (`a_step_number_beyond_the_box_survives_being_shown`),
/// a resized border was cut down the same way. Every change is kept in
/// `range` here: egui clamps drags and typed values, but not an arrow-key
/// or screen-reader step, so a box with a whole step (a width at 1 px)
/// stepped below its range (`a_number_box_steps_no_further_than_its_range`).
/// egui writes only a changed value, so the shown one is never touched.
/// Clippy denies `DragValue::range`, `from_get_set` and `Slider::new`
/// elsewhere (`clippy.toml`).
#[allow(clippy::disallowed_methods)]
pub fn drag_value<N: egui::emath::Numeric>(
    v: &mut N,
    range: std::ops::RangeInclusive<N>,
) -> egui::DragValue<'_> {
    let (lo, hi) = (range.start().to_f64(), range.end().to_f64());
    let get_set = move |set: Option<f64>| {
        if let Some(x) = set {
            // `max`/`min`, not `clamp`: a crossed range must not panic.
            *v = N::from_f64(x.max(lo).min(hi));
        }
        v.to_f64()
    };
    let b = egui::DragValue::from_get_set(get_set);
    // As `DragValue::new` sets them for whole numbers.
    let b = if N::INTEGRAL {
        b.max_decimals(0).speed(0.25)
    } else {
        b
    };
    b.range(range).clamp_existing_to_range(false)
}

#[cfg(test)]
mod drag_value_tests {
    use egui::accesskit::{Action, ActionRequest, TreeId};

    /// A step down from the end of the range stays at the end (egui steps
    /// without clamping; an arrow key or a screen reader's Decrement); a
    /// value already outside the range is left alone while shown.
    #[test]
    fn a_number_box_steps_no_further_than_its_range() {
        let ctx = egui::Context::default();
        let id = std::cell::Cell::new(None);
        // A frame, stepping the box down once when `step`.
        let run = |v: &mut f32, step: bool| {
            let mut input = egui::RawInput::default();
            if let (true, Some(target)) = (step, id.get()) {
                input
                    .events
                    .push(egui::Event::AccessKitActionRequest(ActionRequest {
                        action: Action::Decrement,
                        target_tree: TreeId::ROOT,
                        target_node: egui::Id::accesskit_id(&target),
                        data: None,
                    }));
            }
            let mut out = ctx.run_ui(input, |ui| {
                id.set(Some(ui.add(super::drag_value(v, 1.0..=60.0).speed(1.0)).id));
            });
            // Nothing draws here: the font atlas is not uploaded.
            out.textures_delta.clear();
        };
        let mut mid = 30.0;
        run(&mut mid, false);
        run(&mut mid, true);
        assert_eq!(mid, 29.0, "the step reaches the box");
        let mut secs = 1.0;
        run(&mut secs, false);
        run(&mut secs, true);
        assert_eq!(secs, 1.0, "stepped below the range");
        let mut far = 500.0;
        run(&mut far, false);
        run(&mut far, false);
        assert_eq!(far, 500.0, "a value outside the range is kept while shown");
    }
}

pub fn checkbox(
    ui: &mut egui::Ui,
    checked: &mut bool,
    text: impl Into<egui::WidgetText>,
) -> egui::Response {
    ui.add(Checkbox::new(checked, text))
}

pub fn radio(
    ui: &mut egui::Ui,
    selected: bool,
    text: impl Into<egui::WidgetText>,
) -> egui::Response {
    ui.add(RadioButton::new(selected, text))
}

/// A radio button that sets `current` to `value` when clicked.
pub fn radio_value<T: PartialEq>(
    ui: &mut egui::Ui,
    current: &mut T,
    value: T,
    text: impl Into<egui::WidgetText>,
) -> egui::Response {
    let mut resp = radio(ui, *current == value, text);
    if resp.clicked() && *current != value {
        *current = value;
        resp.mark_changed();
    }
    resp
}

/// Box (or circle) plus label, shared by [`Checkbox`] and [`RadioButton`].
fn choice(ui: &mut egui::Ui, text: egui::WidgetText, on: bool, round: bool) -> egui::Response {
    const MARK: f32 = 16.0;
    let gap = ui.spacing().icon_spacing.max(6.0);
    let galley = text.into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Body,
    );
    let size = egui::vec2(
        MARK + gap + galley.size().x,
        galley.size().y.max(ui.spacing().interact_size.y),
    );
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let kind = if round {
        egui::WidgetType::RadioButton
    } else {
        egui::WidgetType::Checkbox
    };
    let label = galley.text().to_owned();
    resp.widget_info(|| egui::WidgetInfo::selected(kind, ui.is_enabled(), on, &label));
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let pal = Palette::get(ui.ctx());
    let mark = egui::Rect::from_center_size(
        egui::pos2(rect.left() + MARK / 2.0, rect.center().y),
        egui::Vec2::splat(MARK),
    );
    let hot = resp.hovered() && ui.is_enabled();
    let (fill, stroke) = if on {
        (pal.accent, Stroke::new(1.0, pal.accent))
    } else {
        let edge = if hot { pal.accent } else { pal.text_dim };
        (ui.visuals().extreme_bg_color, Stroke::new(1.0, edge))
    };
    let p = ui.painter();
    if round {
        p.circle(mark.center(), MARK / 2.0 - 0.5, fill, stroke);
        if on {
            p.circle_filled(mark.center(), 3.5, pal.on_accent);
        }
    } else {
        p.rect(
            mark.shrink(0.5),
            3.0,
            fill,
            stroke,
            egui::StrokeKind::Inside,
        );
        if on {
            let c = mark.center();
            let tick = [
                c + egui::vec2(-4.0, 0.0),
                c + egui::vec2(-1.0, 3.0),
                c + egui::vec2(4.5, -3.5),
            ];
            p.line(tick.to_vec(), Stroke::new(2.0, pal.on_accent));
        }
    }
    let pos = egui::pos2(mark.right() + gap, rect.center().y - galley.size().y / 2.0);
    p.galley(pos, galley, ui.visuals().text_color());
    resp
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The symbols the interface writes as text. "▸" (in "File ▸ Recover…") has
    /// no glyph, and showed as an empty box.
    #[test]
    fn the_interface_font_has_the_symbols_used() {
        let ctx = Context::default();
        install_system_font(&ctx);
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        let font = egui::FontId::proportional(13.0);
        let missing: String = "“”…—–·×•●■○□"
            .chars()
            .filter(|&c| !ctx.fonts_mut(|f| f.has_glyph(&font, c)))
            .collect();
        assert_eq!(missing, "");
    }

    /// WCAG 2 contrast ratio of two opaque colours.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let lum = |c: Color32| {
            let ch = |v: u8| {
                let s = v as f32 / 255.0;
                if s <= 0.040_45 {
                    s / 12.92
                } else {
                    ((s + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(c.r()) + 0.7152 * ch(c.g()) + 0.0722 * ch(c.b())
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Every text colour is readable (WCAG AA, 4.5:1) on every surface it is
    /// drawn on, and icons and the accent reach 3:1 (non-text contrast).
    #[test]
    fn text_is_readable_on_every_surface() {
        let mut bad = Vec::new();
        for (theme, p, field) in [
            ("light", Palette::LIGHT, Color32::WHITE),
            ("dark", Palette::DARK, Color32::from_rgb(30, 31, 34)),
        ] {
            let surfaces = [
                ("chrome", p.chrome),
                ("toolbar", p.toolbar),
                ("panel", p.panel),
                ("canvas_bg", p.canvas_bg),
                ("tray", p.tray),
                ("capture_bg", p.capture_bg),
                ("button_flat", p.button_flat),
                ("header", p.header),
                ("hover", p.hover),
                ("selected", p.selected),
                ("accent_soft", p.accent_soft),
                ("text field", field),
            ];
            let inks = [
                ("text", p.text, 4.5),
                ("text_dim", p.text_dim, 4.5),
                ("accent", p.accent, 3.0),
                ("icon", p.icon, 3.0),
            ];
            for (ink, color, min) in inks {
                for (surface, bg) in surfaces {
                    let c = contrast(color, bg);
                    if c < min {
                        bad.push(format!("{theme}: {ink} on {surface} {c:.2} < {min}"));
                    }
                }
            }
            for (surface, bg) in [("accent", p.accent), ("capture_red", p.capture_red)] {
                let ink = if surface == "accent" {
                    p.on_accent
                } else {
                    Color32::WHITE
                };
                let c = contrast(ink, bg);
                if c < 4.5 {
                    bad.push(format!("{theme}: label on {surface} {c:.2} < 4.5"));
                }
            }
        }
        assert!(bad.is_empty(), "\n{}", bad.join("\n"));
    }
}
