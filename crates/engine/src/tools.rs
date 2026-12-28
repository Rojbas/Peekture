//! Editor tool catalog: names, shortcuts, default styles and Quick Styles.

use peekture_doc::{
    ArrowCap, BlurMode, CalloutShape, Color, ObjectKind, PointerStyle, ShapeKind, StampKind,
    StepLabel, Style,
};
use serde::{Deserialize, Serialize};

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

/// Colours of the "Starter" Quick Styles, one column each.
const STARTER: [Color; 4] = [Color::RED, Color::GREEN, Color::BLUE, Color::YELLOW];

/// Text colour on a `c` background.
fn on(c: Color) -> Color {
    if c == Color::YELLOW || c == Color::WHITE {
        Color::BLACK
    } else {
        Color::WHITE
    }
}

/// Text colour `c` on white, darkened where it would not read.
fn ink(c: Color) -> Color {
    if c == Color::YELLOW { Color::BLACK } else { c }
}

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

    /// The order of the More menu, as in the reference app; it stays the same whichever
    /// tool was used last.
    pub const MORE_ORDER: [Tool; 22] = [
        Tool::Selection,
        Tool::Blur,
        Tool::Simplify,
        Tool::MagicWand,
        Tool::Crop,
        Tool::CutOut,
        Tool::Pen,
        Tool::Line,
        Tool::Highlight,
        Tool::Step,
        Tool::Eraser,
        Tool::Magnify,
        Tool::Spotlight,
        Tool::GrabText,
        Tool::SmartMove,
        Tool::Move,
        Tool::Arrow,
        Tool::Text,
        Tool::Callout,
        Tool::Shape,
        Tool::Stamp,
        Tool::Fill,
    ];

    /// Tools shown in the toolbar by default (the rest live under "More").
    pub const DEFAULT_TOOLBAR: [Tool; 7] = [
        Tool::Arrow,
        Tool::Text,
        Tool::Callout,
        Tool::Shape,
        Tool::Stamp,
        Tool::Fill,
        Tool::Move,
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
                width: 10.0,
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
                opacity: 0.75,
                shadow: false,
                ..base
            },
            Tool::Eraser => Style {
                width: 25.0,
                ..base
            },
            _ => base,
        }
    }

    /// Built-in Quick Styles for the tool: the "Starter" set, one row per
    /// kind in red, green, blue and yellow, then a black-and-white row.
    pub fn quick_styles(&self) -> Vec<Style> {
        let d = self.default_style();
        let colors = |f: &dyn Fn(Color) -> Style| PALETTE.iter().map(|c| f(*c)).collect::<Vec<_>>();
        // One row of the Starter set: the same kind in each Starter colour.
        let row = |f: &dyn Fn(Color) -> Style| STARTER.iter().map(|c| f(*c)).collect::<Vec<_>>();
        match self {
            Tool::Arrow => [
                row(&|c| Style {
                    stroke: c,
                    ..d.clone()
                }),
                row(&|c| Style {
                    stroke: c,
                    width: 5.0,
                    start_cap: ArrowCap::Circle,
                    start_size: 2.0,
                    ..d.clone()
                }),
                row(&|c| Style {
                    stroke: c,
                    width: 5.0,
                    dashed: true,
                    ..d.clone()
                }),
            ]
            .concat(),
            Tool::Line => [
                row(&|c| Style {
                    stroke: c,
                    ..d.clone()
                }),
                row(&|c| Style {
                    stroke: c,
                    dashed: true,
                    ..d.clone()
                }),
                row(&|c| Style {
                    stroke: c,
                    dotted: true,
                    ..d.clone()
                }),
            ]
            .concat(),
            Tool::Pen => [
                row(&|c| Style {
                    stroke: c,
                    ..d.clone()
                }),
                row(&|c| Style {
                    stroke: c,
                    width: 10.0,
                    ..d.clone()
                }),
            ]
            .concat(),
            Tool::Shape => {
                let mut v = [
                    row(&|c| Style {
                        stroke: c,
                        ..d.clone()
                    }),
                    row(&|c| Style {
                        stroke: c,
                        shape: ShapeKind::RoundedRectangle,
                        ..d.clone()
                    }),
                    row(&|c| Style {
                        stroke: c,
                        shape: ShapeKind::Ellipse,
                        ..d.clone()
                    }),
                    row(&|c| Style {
                        stroke: c,
                        fill: c.with_alpha(70),
                        width: 3.0,
                        ..d.clone()
                    }),
                ]
                .concat();
                for (fill, stroke) in [
                    (Color::BLACK, Color::BLACK),
                    (Color::WHITE, Color::WHITE),
                    (Color::TRANSPARENT, Color::BLACK),
                    (Color::TRANSPARENT, Color::WHITE),
                ] {
                    v.push(Style {
                        fill,
                        stroke,
                        shadow: false,
                        ..d.clone()
                    });
                }
                v
            }
            Tool::Text => {
                let mut v = [
                    row(&|c| Style {
                        text_color: c,
                        ..d.clone()
                    }),
                    row(&|c| Style {
                        fill: c,
                        text_color: on(c),
                        ..d.clone()
                    }),
                ]
                .concat();
                for (fill, text_color) in [
                    (Color::TRANSPARENT, Color::BLACK),
                    (Color::TRANSPARENT, Color::WHITE),
                    (Color::BLACK, Color::WHITE),
                    (Color::WHITE, Color::BLACK),
                ] {
                    v.push(Style {
                        fill,
                        text_color,
                        ..d.clone()
                    });
                }
                v
            }
            Tool::Callout => {
                let filled = |c: Color| Style {
                    fill: c,
                    stroke: c,
                    text_color: on(c),
                    ..d.clone()
                };
                // White box with a coloured outline and coloured text.
                let outlined = |c: Color| Style {
                    fill: Color::WHITE,
                    stroke: c,
                    text_color: ink(c),
                    ..d.clone()
                };
                let mut v = [
                    // Speech box.
                    row(&filled),
                    // Two pointers.
                    row(&|c| Style {
                        callout_tails: 2,
                        ..filled(c)
                    }),
                    // Arrow box.
                    row(&|c| Style {
                        callout: CalloutShape::Arrow,
                        ..filled(c)
                    }),
                    // Pill.
                    row(&|c| Style {
                        callout: CalloutShape::Pill,
                        ..filled(c)
                    }),
                    // Dashed outline.
                    row(&|c| Style {
                        dashed: true,
                        ..outlined(c)
                    }),
                    // Plain box with an arrow pointer.
                    row(&|c| Style {
                        callout: CalloutShape::Rectangle,
                        pointer: PointerStyle::Arrow,
                        ..filled(c)
                    }),
                    // Outlined box.
                    row(&|c| Style {
                        callout: CalloutShape::Rectangle,
                        ..outlined(c)
                    }),
                    // Oval.
                    row(&|c| Style {
                        callout: CalloutShape::Oval,
                        ..filled(c)
                    }),
                    // Folded page, thought and burst.
                    row(&|c| Style {
                        callout: CalloutShape::Page,
                        ..filled(c)
                    }),
                    row(&|c| Style {
                        callout: CalloutShape::CloudThought,
                        ..outlined(c)
                    }),
                    row(&|c| Style {
                        callout: CalloutShape::Burst,
                        ..filled(c)
                    }),
                ]
                .concat();
                v.extend([
                    filled(Color::BLACK),
                    Style {
                        callout: CalloutShape::Rectangle,
                        ..outlined(Color::BLACK)
                    },
                    Style {
                        dashed: true,
                        ..outlined(Color::BLACK)
                    },
                    filled(Color::GRAY),
                ]);
                v
            }
            Tool::Step => {
                let mut v = [
                    row(&|c| Style {
                        fill: c,
                        text_color: on(c),
                        ..d.clone()
                    }),
                    row(&|c| Style {
                        fill: Color::WHITE,
                        stroke: c,
                        text_color: ink(c),
                        ..d.clone()
                    }),
                    // Rounded squares with letters: the other shapes and labels.
                    row(&|c| Style {
                        fill: c,
                        text_color: on(c),
                        step_shape: ShapeKind::RoundedRectangle,
                        step_label: StepLabel::UpperLetters,
                        ..d.clone()
                    }),
                ]
                .concat();
                for (fill, stroke, text_color) in [
                    (Color::BLACK, Color::WHITE, Color::WHITE),
                    (Color::WHITE, Color::BLACK, Color::BLACK),
                    (Color::PURPLE, Color::WHITE, Color::WHITE),
                    (Color::ORANGE, Color::WHITE, Color::WHITE),
                ] {
                    v.push(Style {
                        fill,
                        stroke,
                        text_color,
                        ..d.clone()
                    });
                }
                v
            }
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
            // A row of blurs, softer and softer, and a row of pixel sizes,
            // coarser and coarser. The second blur is the tool's default.
            Tool::Blur => [
                (BlurMode::Gaussian, [5.0, 10.0, 18.0, 30.0]),
                (BlurMode::Pixelate, [6.0, 10.0, 16.0, 26.0]),
            ]
            .into_iter()
            .flat_map(|(blur, strengths)| strengths.map(|i| (blur, i)))
            .map(|(blur, intensity)| Style {
                blur,
                intensity,
                ..d.clone()
            })
            .collect(),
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
                    shape: ShapeKind::Polygon,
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
                Style {
                    lens_apart: true,
                    ..d.clone()
                },
            ],
            // Eight sizes, from one pixel to a broad wipe.
            Tool::Eraser => [1.0, 5.0, 10.0, 25.0, 50.0, 100.0, 150.0, 200.0]
                .iter()
                .map(|w| Style {
                    width: *w,
                    ..d.clone()
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// Tool that creates objects of this kind (for the properties panel).
pub fn tool_for_kind(k: &ObjectKind) -> Option<Tool> {
    Some(match k {
        ObjectKind::Arrow { .. } => Tool::Arrow,
        ObjectKind::Line { .. } => Tool::Line,
        ObjectKind::Shape { .. } => Tool::Shape,
        ObjectKind::Text { .. } => Tool::Text,
        ObjectKind::Callout { .. } => Tool::Callout,
        ObjectKind::Step { .. } => Tool::Step,
        ObjectKind::Stamp { .. } => Tool::Stamp,
        ObjectKind::Pen { .. } => Tool::Pen,
        ObjectKind::Highlight { .. } | ObjectKind::HighlightArea { .. } => Tool::Highlight,
        ObjectKind::Blur { .. } => Tool::Blur,
        ObjectKind::Spotlight { .. } => Tool::Spotlight,
        ObjectKind::Magnify { .. } => Tool::Magnify,
        ObjectKind::Image { .. } => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_more_menu_lists_every_tool_once() {
        let mut more = Tool::MORE_ORDER.to_vec();
        more.sort_by_key(|t| Tool::ALL.iter().position(|a| a == t));
        assert_eq!(more, Tool::ALL);
    }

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
    fn starter_sets_have_full_rows() {
        assert_eq!(Tool::Arrow.quick_styles().len(), 12);
        assert_eq!(Tool::Callout.quick_styles().len(), 48);
        for t in [Tool::Line, Tool::Pen, Tool::Shape, Tool::Text, Tool::Step] {
            assert_eq!(t.quick_styles().len() % 4, 0, "{t:?}");
        }
    }

    #[test]
    fn blur_quick_styles_are_a_row_of_blurs_and_a_row_of_pixel_sizes() {
        let v = Tool::Blur.quick_styles();
        assert_eq!(v.len(), 8);
        for (row, mode) in v.chunks(4).zip([BlurMode::Gaussian, BlurMode::Pixelate]) {
            assert!(row.iter().all(|s| s.blur == mode));
            assert!(row.windows(2).all(|p| p[0].intensity < p[1].intensity));
        }
        assert!(v.contains(&Tool::Blur.default_style()));
    }

    #[test]
    fn the_default_arrow_is_a_thick_quick_style() {
        let d = Tool::Arrow.default_style();
        assert_eq!((d.width, d.shadow), (10.0, true));
        assert_eq!(Tool::Arrow.quick_styles().first(), Some(&d));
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
