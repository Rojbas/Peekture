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

    pub fn to_array(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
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
    /// Corners anywhere, for a spotlight ([`crate::ObjectKind::Spotlight`]);
    /// without any, a hexagon.
    Polygon,
    /// A raindrop, for a step ([`crate::ObjectKind::Step`]); a shape draws
    /// it as an ellipse.
    Drop,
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
    // The aliases are shapes of files saved before there was this list.
    #[serde(alias = "RoundedBent")]
    Rounded,
    #[serde(alias = "RectangleBent")]
    Rectangle,
    Oval,
    /// Box with fully rounded ends.
    Pill,
    /// Box whose pointer comes out of a corner.
    Corner,
    /// Box that points with a line and an arrowhead.
    ArrowPointer,
    /// Oval with a dashed outline.
    Whisper,
    Cloud,
    /// With a row of bubbles as the pointer.
    CloudThought,
    #[serde(alias = "RoundedThought")]
    OvalThought,
    /// An arrow; the others differ in the back end and the shaft.
    #[serde(alias = "PointedBox")]
    Arrow,
    NotchedArrow,
    /// The shaft gets thinner towards the head.
    TaperedArrow,
    TaperedNotchedArrow,
    /// Tapered a little, with soft corners.
    SoftArrow,
    /// With a round back end.
    RoundArrow,
    DoubleArrow,
    /// Without a pointer.
    RoundedBox,
    RectangleBox,
    OvalBox,
    CloudBox,
    /// Page with its corner folded over ([`Style::fold`]).
    Page,
    #[serde(alias = "Shout")]
    Burst,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BlurMode {
    Gaussian,
    Pixelate,
    Solid,
}

/// How a Step badge shows its number: 1, 2, 3 / A, B, C / a, b, c /
/// I, II, III / i, ii, iii.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StepLabel {
    #[default]
    Numbers,
    UpperLetters,
    LowerLetters,
    UpperRoman,
    LowerRoman,
}

impl StepLabel {
    pub const ALL: [StepLabel; 5] = [
        StepLabel::Numbers,
        StepLabel::UpperLetters,
        StepLabel::LowerLetters,
        StepLabel::UpperRoman,
        StepLabel::LowerRoman,
    ];

    /// The first three labels, as the choice is shown ("A, B, C").
    pub fn name(&self) -> &'static str {
        match self {
            StepLabel::Numbers => "1, 2, 3",
            StepLabel::UpperLetters => "A, B, C",
            StepLabel::LowerLetters => "a, b, c",
            StepLabel::UpperRoman => "I, II, III",
            StepLabel::LowerRoman => "i, ii, iii",
        }
    }

    /// Step `n` in this style. Letters run on as spreadsheet columns do
    /// (Z, AA, AB, …); Roman numerals stop at 3999, beyond which (and
    /// for 0, which neither has) the plain number shows.
    pub fn format(&self, n: u32) -> String {
        match self {
            StepLabel::Numbers => n.to_string(),
            StepLabel::UpperLetters => letters(n).unwrap_or_else(|| n.to_string()),
            StepLabel::LowerLetters => letters(n)
                .map(|s| s.to_lowercase())
                .unwrap_or_else(|| n.to_string()),
            StepLabel::UpperRoman => roman(n).unwrap_or_else(|| n.to_string()),
            StepLabel::LowerRoman => roman(n)
                .map(|s| s.to_lowercase())
                .unwrap_or_else(|| n.to_string()),
        }
    }

    /// The number of a step labelled `text` in this style, the other way
    /// round of [`Self::format`]; digits are a number in every style, capitals
    /// and small letters are alike. `None` for anything else, and from a
    /// million on.
    pub fn parse(&self, text: &str) -> Option<u32> {
        let n = if text.bytes().all(|b| b.is_ascii_digit()) {
            text.parse().ok()?
        } else {
            let upper = text.to_ascii_uppercase();
            match self {
                StepLabel::Numbers => return None,
                StepLabel::UpperLetters | StepLabel::LowerLetters => {
                    upper.bytes().try_fold(0u32, |n, b| {
                        let digit = b.is_ascii_uppercase().then(|| u32::from(b - b'A') + 1)?;
                        n.checked_mul(26)?.checked_add(digit)
                    })?
                }
                StepLabel::UpperRoman | StepLabel::LowerRoman => {
                    (1..=3999).find(|n| roman(*n).as_ref() == Some(&upper))?
                }
            }
        };
        (n < 1_000_000).then_some(n)
    }
}

/// 1 → A, 26 → Z, 27 → AA; None for 0.
fn letters(mut n: u32) -> Option<String> {
    if n == 0 {
        return None;
    }
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(char::from(b'A' + u8::try_from(n % 26).unwrap_or(0)));
        n /= 26;
    }
    Some(out.iter().rev().collect())
}

/// 1 → I, 4 → IV, 1999 → MCMXCIX; None for 0 and above 3999.
fn roman(mut n: u32) -> Option<String> {
    if !(1..=3999).contains(&n) {
        return None;
    }
    const DIGITS: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for (value, digits) in DIGITS {
        while n >= value {
            out.push_str(digits);
            n -= value;
        }
    }
    Some(out)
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
    /// Size of a page callout's folded corner, as a part of its shorter side.
    pub fold: f32,
    pub blur: BlurMode,
    /// Blur radius / pixel block size.
    pub intensity: f32,
    /// Spotlight dim amount 0..=1.
    pub dim: f32,
    /// Magnify zoom factor.
    pub zoom: f32,
    /// Magnify: the lens is beside what it enlarges, not over it.
    pub lens_apart: bool,
    pub stamp: StampKind,
    /// Step badges: how the number shows, and the badge's shape (Ellipse:
    /// a circle; Rectangle: a square; RoundedRectangle: a rounded square; Drop:
    /// a circle with a point).
    pub step_label: StepLabel,
    pub step_shape: ShapeKind,
    /// Eraser: a soft (anti-aliased) edge instead of a hard one.
    pub antialias: bool,
    /// Highlighter: a drag draws a stroke, not a rectangle.
    pub freehand: bool,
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
            fold: 0.25,
            blur: BlurMode::Gaussian,
            intensity: 12.0,
            dim: 0.6,
            zoom: 2.0,
            lens_apart: false,
            stamp: StampKind::Check,
            step_label: StepLabel::Numbers,
            step_shape: ShapeKind::Ellipse,
            antialias: true,
            freehand: false,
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

    /// Whether a callout points with a line and an arrowhead.
    pub fn has_arrow_pointer(&self) -> bool {
        self.callout == CalloutShape::ArrowPointer
            || (self.callout.tail() == crate::CalloutTail::Wedge
                && self.pointer == PointerStyle::Arrow)
    }

    /// `self` with the changes from `before` to `after`: each field that
    /// differs between them takes its value from `after`, every other field
    /// keeps its own. A change made in the properties panel for several
    /// selected objects thus changes only that property on each of them
    /// (`a_property_changes_only_that_property_on_every_selected_object`).
    pub fn with_changes(&self, before: &Style, after: &Style) -> Style {
        let mut out = self.clone();
        macro_rules! take {
            ($($f:ident),*) => {
                // Destructured, so a new field cannot be forgotten here.
                let Style { dashed, dotted, $($f),* } = after;
                $(if before.$f != *$f {
                    out.$f = $f.clone();
                })*
                // Dashed and dotted are one choice (the line style): solid, dashed
                // or dotted. Changing it takes both, or a dashed line picked as
                // dotted would end up both.
                if (before.dashed, before.dotted) != (*dashed, *dotted) {
                    out.dashed = *dashed;
                    out.dotted = *dotted;
                }
            };
        }
        take!(
            stroke,
            fill,
            width,
            opacity,
            shadow,
            shadow_dir,
            text_color,
            font_family,
            font_size,
            bold,
            italic,
            start_cap,
            end_cap,
            start_size,
            end_size,
            shape,
            callout,
            callout_tails,
            pointer,
            fold,
            blur,
            intensity,
            dim,
            zoom,
            lens_apart,
            stamp,
            step_label,
            step_shape,
            antialias,
            freehand
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_carry_only_what_changed() {
        let before = Style::default();
        let thick_blue_dotted = Style {
            width: 20.0,
            stroke: Color::BLUE,
            dotted: true,
            ..Style::default()
        };
        // Only the colour changed: the other object keeps its width.
        let recoloured = Style {
            stroke: Color::GREEN,
            ..before.clone()
        };
        let got = thick_blue_dotted.with_changes(&before, &recoloured);
        assert_eq!(
            got,
            Style {
                stroke: Color::GREEN,
                ..thick_blue_dotted.clone()
            }
        );
        // Nothing changed: nothing moves.
        assert_eq!(
            thick_blue_dotted.with_changes(&before, &before),
            thick_blue_dotted
        );
        // A dashed line picked: the dotted one becomes dashed, not both.
        let dashed = Style {
            dashed: true,
            ..before.clone()
        };
        let got = thick_blue_dotted.with_changes(&before, &dashed);
        assert!(got.dashed && !got.dotted, "{got:?}");
        assert_eq!(got.width, 20.0);
    }

    #[test]
    fn step_labels_count_in_every_style() {
        let all = |l: StepLabel| [1, 2, 3, 4, 9, 14, 26, 27, 52, 703, 1999].map(|n| l.format(n));
        assert_eq!(
            all(StepLabel::Numbers),
            [
                "1", "2", "3", "4", "9", "14", "26", "27", "52", "703", "1999"
            ]
        );
        assert_eq!(
            all(StepLabel::UpperLetters),
            ["A", "B", "C", "D", "I", "N", "Z", "AA", "AZ", "AAA", "BXW"]
        );
        assert_eq!(StepLabel::LowerLetters.format(28), "ab");
        assert_eq!(
            all(StepLabel::UpperRoman),
            [
                "I", "II", "III", "IV", "IX", "XIV", "XXVI", "XXVII", "LII", "DCCIII", "MCMXCIX"
            ]
        );
        assert_eq!(StepLabel::LowerRoman.format(14), "xiv");
        // Neither letters nor Roman numerals have a 0; Roman stops at 3999.
        assert_eq!(StepLabel::UpperLetters.format(0), "0");
        assert_eq!(StepLabel::UpperRoman.format(0), "0");
        assert_eq!(StepLabel::UpperRoman.format(4000), "4000");
        assert_eq!(StepLabel::UpperRoman.format(3999), "MMMCMXCIX");
    }

    #[test]
    fn a_label_is_read_back_as_its_number() {
        for style in StepLabel::ALL {
            for n in [0, 1, 4, 26, 27, 703, 3999, 4000, 999_999] {
                assert_eq!(style.parse(&style.format(n)), Some(n), "{style:?} {n}");
            }
            for text in ["", "-1", "1a", "é", "1000000", "99999999999", "ZZZZZZZZZZ"] {
                assert_eq!(style.parse(text), None, "{style:?} {text}");
            }
        }
        assert_eq!(StepLabel::UpperLetters.parse("c"), Some(3));
        assert_eq!(StepLabel::LowerRoman.parse("XIV"), Some(14));
        assert_eq!(StepLabel::UpperRoman.parse("IIII"), None);
        assert_eq!(StepLabel::Numbers.parse("c"), None);
    }

    #[test]
    fn styles_saved_before_step_labels_load_as_circled_numbers() {
        let s: Style = serde_json::from_str(r#"{"font_size": 30.0}"#).unwrap();
        assert!(!s.freehand);
        assert_eq!(s.step_label, StepLabel::Numbers);
        assert_eq!(s.step_shape, ShapeKind::Ellipse);
    }

    #[test]
    fn hex_round_trip() {
        let c = Color::rgba(1, 2, 255, 128);
        assert_eq!(Color::from_hex(&c.to_hex()), Some(c));
        assert_eq!(Color::from_hex("#FF0000"), Some(Color::rgb(255, 0, 0)));
        assert_eq!(Color::from_hex("xyz"), None);
    }
}
