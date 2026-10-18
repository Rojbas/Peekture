use serde::{Deserialize, Serialize};

/// Straight (non-premultiplied) sRGB color.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const RED: Color = Color::rgb(232, 52, 44);
    pub const ORANGE: Color = Color::rgb(245, 130, 32);
    pub const YELLOW: Color = Color::rgb(255, 214, 0);
    pub const GREEN: Color = Color::rgb(46, 170, 80);
    pub const BLUE: Color = Color::rgb(28, 117, 224);
    pub const PURPLE: Color = Color::rgb(140, 72, 210);
    pub const GRAY: Color = Color::rgb(128, 128, 128);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    pub fn is_transparent(&self) -> bool {
        self.a == 0
    }

    pub fn to_array(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }

    pub fn from_array(c: [u8; 4]) -> Self {
        Self::rgba(c[0], c[1], c[2], c[3])
    }

    /// `#RRGGBB` or `#RRGGBBAA`.
    pub fn to_hex(&self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        let s = s.trim().trim_start_matches('#');
        let p = |i: usize| u8::from_str_radix(s.get(i..i + 2)?, 16).ok();
        match s.len() {
            6 => Some(Self::rgb(p(0)?, p(2)?, p(4)?)),
            8 => Some(Self::rgba(p(0)?, p(2)?, p(4)?, p(6)?)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ArrowCap {
    None,
    Arrow,
    Circle,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShapeKind {
    Rectangle,
    RoundedRectangle,
    Ellipse,
    Triangle,
}

/// How a callout pointer is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PointerStyle {
    /// Classic speech-bubble wedge.
    Wedge,
    /// A line with an arrowhead.
    Arrow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CalloutShape {
    Rounded,
    Rectangle,
    Oval,
    /// Box with fully rounded ends.
    Pill,
    /// Box with an arrow point instead of a tail.
    Arrow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BlurMode {
    Gaussian,
    Pixelate,
    Solid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StampKind {
    Check,
    Cross,
    Star,
    Warning,
    Info,
    Question,
    Heart,
    Pin,
}

impl StampKind {
    pub const ALL: [StampKind; 8] = [
        StampKind::Check,
        StampKind::Cross,
        StampKind::Star,
        StampKind::Warning,
        StampKind::Info,
        StampKind::Question,
        StampKind::Heart,
        StampKind::Pin,
    ];

    pub fn name(&self) -> &'static str {
        match self {
            StampKind::Check => "Check",
            StampKind::Cross => "Cross",
            StampKind::Star => "Star",
            StampKind::Warning => "Warning",
            StampKind::Info => "Info",
            StampKind::Question => "Question",
            StampKind::Heart => "Heart",
            StampKind::Pin => "Pin",
        }
    }
}

/// Visual properties of an annotation. One struct for every tool keeps
/// Quick Styles and the properties panel uniform; each tool reads the
/// fields that make sense for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub stroke: Color,
    pub fill: Color,
    pub width: f32,
    /// 0..=1
    pub opacity: f32,
    pub shadow: bool,
    /// Shadow direction as a cell of a 3×3 grid: each component -1, 0 or 1
    /// ((0,0) = soft glow around the object).
    pub shadow_dir: [i8; 2],
    pub dashed: bool,
    pub dotted: bool,

    pub text_color: Color,
    pub font_family: String,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,

    pub start_cap: ArrowCap,
    pub end_cap: ArrowCap,
    /// Arrow-head size relative to the line width.
    pub start_size: f32,
    pub end_size: f32,

    pub shape: ShapeKind,
    pub callout: CalloutShape,
    /// Number of pointers a new callout starts with (1 or 2).
    pub callout_tails: u8,
    pub pointer: PointerStyle,
    pub blur: BlurMode,
    /// Blur radius / pixel block size.
    pub intensity: f32,
    /// Spotlight dim amount 0..=1.
    pub dim: f32,
    /// Magnify zoom factor.
    pub zoom: f32,
    pub stamp: StampKind,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            stroke: Color::RED,
            fill: Color::TRANSPARENT,
            width: 6.0,
            opacity: 1.0,
            shadow: true,
            shadow_dir: [1, 1],
            dashed: false,
            dotted: false,
            text_color: Color::BLACK,
            font_family: "Segoe UI".to_owned(),
            font_size: 24.0,
            bold: false,
            italic: false,
            start_cap: ArrowCap::None,
            end_cap: ArrowCap::Arrow,
            start_size: 3.0,
            end_size: 3.0,
            shape: ShapeKind::Rectangle,
            callout: CalloutShape::Rounded,
            callout_tails: 1,
            pointer: PointerStyle::Wedge,
            blur: BlurMode::Gaussian,
            intensity: 12.0,
            dim: 0.6,
            zoom: 2.0,
            stamp: StampKind::Check,
        }
    }
}

impl Style {
    /// A filled shape style (used by tests and as a building block).
    pub fn default_for_fill() -> Self {
        Self {
            fill: Color::RED,
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        let c = Color::rgba(1, 2, 255, 128);
        assert_eq!(Color::from_hex(&c.to_hex()), Some(c));
        assert_eq!(Color::from_hex("#FF0000"), Some(Color::rgb(255, 0, 0)));
        assert_eq!(Color::from_hex("xyz"), None);
    }
}
