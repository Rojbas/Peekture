//! Editor tool catalog: names, shortcuts, default styles and Quick Styles.

use serde::{Deserialize, Serialize};
use snapcraft_doc::{ArrowCap, BlurMode, CalloutShape, Color, ShapeKind, StampKind, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tool {
    Move,
    Selection,
    Arrow,
    Text,
    Callout,
    Shape,
    Stamp,
    Fill,
    Blur,
    Step,
    Magnify,
    Spotlight,
    Crop,
    CutOut,
    Pen,
    Highlight,
    Eraser,
    Line,
    MagicWand,
    GrabText,
    Simplify,
    SmartMove,
}

const TEAL: Color = Color::rgb(0, 170, 160);
const GOLD: Color = Color::rgb(245, 180, 40);

const PALETTE: [Color; 8] = [
    Color::RED,
    Color::ORANGE,
    Color::YELLOW,
    Color::GREEN,
    Color::BLUE,
    Color::PURPLE,
    Color::BLACK,
    Color::WHITE,
];

impl Tool {
    pub const ALL: [Tool; 22] = [
        Tool::Move,
        Tool::Selection,
        Tool::Arrow,
        Tool::Text,
        Tool::Callout,
        Tool::Shape,
        Tool::Stamp,
        Tool::Fill,
        Tool::Blur,
        Tool::Step,
        Tool::Magnify,
        Tool::Spotlight,
        Tool::Crop,
        Tool::CutOut,
        Tool::Pen,
        Tool::Highlight,
        Tool::Eraser,
        Tool::Line,
        Tool::MagicWand,
        Tool::GrabText,
        Tool::Simplify,
        Tool::SmartMove,
    ];

    /// Tools shown in the toolbar by default (the rest live under "More").
    pub const DEFAULT_TOOLBAR: [Tool; 10] = [
        Tool::Arrow,
        Tool::Text,
        Tool::Callout,
        Tool::Shape,
        Tool::Stamp,
        Tool::Fill,
        Tool::Move,
        Tool::Selection,
        Tool::Blur,
        Tool::Step,
    ];

    pub fn name(&self) -> &'static str {
        match self {
            Tool::Move => "Move",
            Tool::Selection => "Selection",
            Tool::Arrow => "Arrow",
            Tool::Text => "Text",
            Tool::Callout => "Callout",
            Tool::Shape => "Shape",
            Tool::Stamp => "Stamp",
            Tool::Fill => "Fill",
            Tool::Blur => "Blur",
            Tool::Step => "Step",
            Tool::Magnify => "Magnify",
            Tool::Spotlight => "Spotlight",
            Tool::Crop => "Crop",
            Tool::CutOut => "Cut Out",
            Tool::Pen => "Pen",
            Tool::Highlight => "Highlight",
            Tool::Eraser => "Eraser",
            Tool::Line => "Line",
            Tool::MagicWand => "Magic Wand",
            Tool::GrabText => "Grab Text",
            Tool::Simplify => "Simplify",
            Tool::SmartMove => "Smart Move",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Tool::Move => "Select, move and resize objects",
            Tool::Selection => "Select an area of the image to move, copy or delete",
            Tool::Arrow => "Draw arrows to point things out",
            Tool::Text => "Add text",
            Tool::Callout => "Add text inside a speech bubble",
            Tool::Shape => "Draw rectangles, ellipses and triangles",
            Tool::Stamp => "Insert stamps such as check marks and icons",
            Tool::Fill => "Fill an area of the image with color",
            Tool::Blur => "Blur or pixelate sensitive information",
            Tool::Step => "Add numbered steps",
            Tool::Magnify => "Zoom in on part of the image",
            Tool::Spotlight => "Dim everything except an area",
            Tool::Crop => "Remove unwanted areas from the edges",
            Tool::CutOut => "Remove a horizontal or vertical section and join the rest",
            Tool::Pen => "Draw freehand",
            Tool::Highlight => "Highlight areas with a translucent marker",
            Tool::Eraser => "Erase pixels of the image",
            Tool::Line => "Draw straight lines",
            Tool::MagicWand => "Select areas of similar color",
            Tool::GrabText => "Copy text from the image (OCR)",
            Tool::Simplify => "Turn the capture into simplified graphics",
            Tool::SmartMove => "Make elements of the capture movable",
        }
    }

    /// Single-key shortcut while the canvas has focus.
    pub fn shortcut(&self) -> Option<char> {
        Some(match self {
            Tool::Move => 'V',
            Tool::Selection => 'M',
            Tool::Arrow => 'A',
            Tool::Text => 'T',
            Tool::Callout => 'O',
            Tool::Shape => 'U',
            Tool::Stamp => 'S',
            Tool::Fill => 'F',
            Tool::Blur => 'B',
            Tool::Step => 'N',
            Tool::Magnify => 'Z',
            Tool::Spotlight => 'G',
            Tool::Crop => 'C',
            Tool::CutOut => 'X',
            Tool::Pen => 'P',
            Tool::Highlight => 'H',
            Tool::Eraser => 'E',
            Tool::Line => 'L',
            _ => return None,
        })
    }

    /// The milestone a tool that is shown but not built yet is scheduled
    /// for (see the Roadmap in the README); `None` for working tools.
    pub fn milestone(&self) -> Option<u8> {
        match self {
            Tool::MagicWand | Tool::Simplify | Tool::SmartMove => Some(4),
            _ => None,
        }
    }

    pub fn implemented(&self) -> bool {
        self.milestone().is_none()
    }

    /// Tools whose style is meaningful (shows Quick Styles / properties).
    pub fn has_style(&self) -> bool {
        !matches!(
            self,
            Tool::Move
                | Tool::Selection
                | Tool::Crop
                | Tool::CutOut
                | Tool::MagicWand
                | Tool::GrabText
                | Tool::Simplify
                | Tool::SmartMove
        )
    }

    pub fn default_style(&self) -> Style {
        let base = Style::default();
        match self {
            Tool::Arrow => Style {
                stroke: Color::RED,
                width: 8.0,
                ..base
            },
            Tool::Line => Style {
                stroke: Color::RED,
                width: 6.0,
                end_cap: ArrowCap::None,
                ..base
            },
            Tool::Text => Style {
                stroke: Color::TRANSPARENT,
                text_color: Color::RED,
                font_size: 28.0,
                bold: true,
                shadow: false,
                width: 0.0,
                ..base
            },
            Tool::Callout => Style {
                stroke: Color::RED,
                fill: Color::RED,
                text_color: Color::WHITE,
                width: 3.0,
                font_size: 22.0,
                bold: true,
                ..base
            },
            Tool::Shape => Style {
                stroke: Color::RED,
                width: 6.0,
                ..base
            },
            Tool::Stamp => Style {
                shadow: true,
                ..base
            },
            Tool::Fill => Style {
                fill: Color::YELLOW,
                intensity: 24.0,
                ..base
            },
            Tool::Blur => Style {
                blur: BlurMode::Gaussian,
                intensity: 10.0,
                shadow: false,
                ..base
            },
            Tool::Step => Style {
                stroke: Color::WHITE,
                fill: Color::RED,
                text_color: Color::WHITE,
                font_size: 22.0,
                width: 4.0,
                ..base
            },
            Tool::Magnify => Style {
                stroke: Color::BLACK,
                width: 4.0,
                zoom: 2.0,
                shape: ShapeKind::Ellipse,
                shadow: false,
                ..base
            },
            Tool::Spotlight => Style {
                stroke: Color::TRANSPARENT,
                width: 0.0,
                dim: 0.6,
                shape: ShapeKind::Rectangle,
                shadow: false,
                ..base
            },
            Tool::Pen => Style {
                stroke: Color::RED,
                width: 5.0,
                shadow: false,
                ..base
            },
            Tool::Highlight => Style {
                stroke: Color::YELLOW,
                width: 24.0,
                opacity: 1.0,
                shadow: false,
                ..base
            },
            Tool::Eraser => Style {
                width: 20.0,
                ..base
            },
            _ => base,
        }
    }

    /// Built-in Quick Styles for the tool.
    pub fn quick_styles(&self) -> Vec<Style> {
        let d = self.default_style();
        let colors = |f: &dyn Fn(Color) -> Style| PALETTE.iter().map(|c| f(*c)).collect::<Vec<_>>();
        match self {
            Tool::Arrow => {
                let mut v = colors(&|c| Style {
                    stroke: c,
                    ..d.clone()
                });
                v.push(Style {
                    start_cap: ArrowCap::Arrow,
                    ..d.clone()
                });
                v.push(Style {
                    end_cap: ArrowCap::Circle,
                    ..d.clone()
                });
                v.push(Style {
                    dashed: true,
                    width: 5.0,
                    ..d.clone()
                });
                v.push(Style {
                    stroke: Color::BLUE,
                    width: 4.0,
                    shadow: false,
                    ..d.clone()
                });
                v
            }
            Tool::Line | Tool::Pen => colors(&|c| Style {
                stroke: c,
                ..d.clone()
            }),
            Tool::Shape => {
                // Rows: outlined rectangles; ellipses + rounded rectangles; solid / plain.
                let four = [Color::RED, Color::PURPLE, TEAL, GOLD];
                let mut v: Vec<Style> = four
                    .iter()
                    .map(|c| Style {
                        stroke: *c,
                        ..d.clone()
                    })
                    .collect();
                v.extend(four.iter().enumerate().map(|(i, c)| Style {
                    stroke: *c,
                    shape: if i < 2 {
                        ShapeKind::Ellipse
                    } else {
                        ShapeKind::RoundedRectangle
                    },
                    ..d.clone()
                }));
                v.push(Style {
                    fill: Color::BLACK,
                    stroke: Color::BLACK,
                    shadow: false,
                    ..d.clone()
                });
                v.push(Style {
                    fill: Color::WHITE,
                    stroke: Color::WHITE,
                    shadow: false,
                    ..d.clone()
                });
                v.push(Style {
                    stroke: Color::BLACK,
                    ..d.clone()
                });
                v.push(Style {
                    stroke: Color::rgb(235, 235, 235),
                    ..d.clone()
                });
                v
            }
            Tool::Text => {
                let mut v = colors(&|c| Style {
                    text_color: c,
                    ..d.clone()
                });
                v.push(Style {
                    fill: Color::YELLOW,
                    text_color: Color::BLACK,
                    ..d.clone()
                });
                v.push(Style {
                    fill: Color::BLACK,
                    text_color: Color::WHITE,
                    ..d.clone()
                });
                v
            }
            Tool::Callout => {
                // Rows: one pointer; two pointers; arrow-shaped.
                let four = [Color::RED, Color::GREEN, Color::BLUE, Color::YELLOW];
                let mut v = Vec::new();
                for (shape, tails) in [
                    (CalloutShape::Rounded, 1),
                    (CalloutShape::Rounded, 2),
                    (CalloutShape::Arrow, 1),
                ] {
                    v.extend(four.iter().map(|c| Style {
                        fill: *c,
                        stroke: *c,
                        text_color: if *c == Color::YELLOW {
                            Color::BLACK
                        } else {
                            Color::WHITE
                        },
                        callout: shape,
                        callout_tails: tails,
                        ..d.clone()
                    }));
                }
                v
            }
            Tool::Step => colors(&|c| Style {
                fill: c,
                text_color: if c == Color::WHITE || c == Color::YELLOW {
                    Color::BLACK
                } else {
                    Color::WHITE
                },
                ..d.clone()
            }),
            Tool::Stamp => StampKind::ALL
                .iter()
                .map(|k| Style {
                    stamp: *k,
                    ..d.clone()
                })
                .collect(),
            Tool::Fill => colors(&|c| Style {
                fill: c,
                ..d.clone()
            }),
            Tool::Blur => vec![
                Style {
                    blur: BlurMode::Gaussian,
                    intensity: 6.0,
                    ..d.clone()
                },
                Style {
                    blur: BlurMode::Gaussian,
                    intensity: 14.0,
                    ..d.clone()
                },
                Style {
                    blur: BlurMode::Pixelate,
                    intensity: 8.0,
                    ..d.clone()
                },
                Style {
                    blur: BlurMode::Pixelate,
                    intensity: 16.0,
                    ..d.clone()
                },
                Style {
                    blur: BlurMode::Solid,
                    fill: Color::BLACK,
                    ..d.clone()
                },
                Style {
                    blur: BlurMode::Solid,
                    fill: Color::WHITE,
                    ..d.clone()
                },
            ],
            Tool::Highlight => [
                Color::YELLOW,
                Color::GREEN,
                Color::rgb(255, 120, 200),
                Color::rgb(80, 200, 255),
            ]
            .iter()
            .map(|c| Style {
                stroke: *c,
                ..d.clone()
            })
            .collect(),
            Tool::Spotlight => vec![
                Style {
                    dim: 0.4,
                    ..d.clone()
                },
                Style {
                    dim: 0.6,
                    ..d.clone()
                },
                Style {
                    dim: 0.8,
                    ..d.clone()
                },
                Style {
                    shape: ShapeKind::Ellipse,
                    ..d.clone()
                },
                Style {
                    stroke: Color::RED,
                    width: 4.0,
                    ..d.clone()
                },
            ],
            Tool::Magnify => vec![
                Style {
                    zoom: 1.5,
                    ..d.clone()
                },
                Style {
                    zoom: 2.0,
                    ..d.clone()
                },
                Style {
                    zoom: 3.0,
                    ..d.clone()
                },
                Style {
                    shape: ShapeKind::Rectangle,
                    ..d.clone()
                },
                Style {
                    stroke: Color::RED,
                    ..d.clone()
                },
            ],
            Tool::Eraser => vec![
                Style {
                    width: 8.0,
                    ..d.clone()
                },
                Style {
                    width: 20.0,
                    ..d.clone()
                },
                Style {
                    width: 48.0,
                    ..d.clone()
                },
            ],
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for t in Tool::ALL {
            if let Some(c) = t.shortcut() {
                assert!(seen.insert(c), "duplicate shortcut {c}");
            }
        }
    }

    #[test]
    fn styled_tools_have_quick_styles() {
        for t in Tool::ALL
            .iter()
            .filter(|t| t.has_style() && t.implemented())
        {
            assert!(!t.quick_styles().is_empty(), "{t:?}");
        }
    }
}
