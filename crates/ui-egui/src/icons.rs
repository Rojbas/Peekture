//! Hand-drawn vector icons (clean-room: no third-party icon assets).
//!
//! Every icon is drawn in a unit square and scaled to the target rect.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};
use snapcraft_engine::Tool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Tool(Tool),
    Capture,
    Library,
    Share,
    CopyAll,
    More,
    Undo,
    Redo,
    Region,
    Window,
    Fullscreen,
    Scrolling,
    Video,
    Image,
    AllInOne,
    Effects,
    Properties,
    Plus,
    Close,
    Save,
    Open,
    Clipboard,
    Folder,
    Panoramic,
    Menu,
    Timer,
    /// Stacked cards (Select All).
    Stack,
    /// A clock with an arrow running back round it (Hide Recent).
    History,
    Cursor,
    Tag,
    Assets,
    Favorites,
    Create,
    Zoom,
    Gear,
    Back,
    /// A circular arrow: back to the defaults.
    Reset,
    Edit,
}

struct Pen<'a> {
    painter: &'a Painter,
    rect: Rect,
    color: Color32,
    w: f32,
}

impl Pen<'_> {
    fn p(&self, x: f32, y: f32) -> Pos2 {
        pos2(
            self.rect.left() + x * self.rect.width(),
            self.rect.top() + y * self.rect.height(),
        )
    }
    fn s(&self) -> Stroke {
        Stroke::new(self.w, self.color)
    }
    fn line(&self, pts: &[(f32, f32)]) {
        let v: Vec<Pos2> = pts.iter().map(|(x, y)| self.p(*x, *y)).collect();
        self.painter.add(Shape::line(v, self.s()));
    }
    fn closed(&self, pts: &[(f32, f32)]) {
        let v: Vec<Pos2> = pts.iter().map(|(x, y)| self.p(*x, *y)).collect();
        self.painter.add(Shape::closed_line(v, self.s()));
    }
    fn fill(&self, pts: &[(f32, f32)], c: Color32) {
        let v: Vec<Pos2> = pts.iter().map(|(x, y)| self.p(*x, *y)).collect();
        self.painter.add(Shape::convex_polygon(v, c, Stroke::NONE));
    }
    fn rect(&self, x0: f32, y0: f32, x1: f32, y1: f32, r: u8) {
        self.painter.rect_stroke(
            Rect::from_two_pos(self.p(x0, y0), self.p(x1, y1)),
            r,
            self.s(),
            StrokeKind::Middle,
        );
    }
    fn rect_fill(&self, x0: f32, y0: f32, x1: f32, y1: f32, r: u8, c: Color32) {
        self.painter
            .rect_filled(Rect::from_two_pos(self.p(x0, y0), self.p(x1, y1)), r, c);
    }
    fn circle(&self, x: f32, y: f32, r: f32) {
        self.painter
            .circle_stroke(self.p(x, y), r * self.rect.width(), self.s());
    }
    fn circle_fill(&self, x: f32, y: f32, r: f32, c: Color32) {
        self.painter
            .circle_filled(self.p(x, y), r * self.rect.width(), c);
    }
    /// A line `k` times as thick as the pen's.
    fn thick(&self, pts: &[(f32, f32)], k: f32) {
        let v: Vec<Pos2> = pts.iter().map(|(x, y)| self.p(*x, *y)).collect();
        self.painter
            .add(Shape::line(v, Stroke::new(self.w * k, self.color)));
    }
    fn text(&self, x: f32, y: f32, t: &str, size: f32) {
        self.painter.text(
            self.p(x, y),
            egui::Align2::CENTER_CENTER,
            t,
            egui::FontId::proportional(size * self.rect.height()),
            self.color,
        );
    }
}

/// Paint `icon` inside `rect` using `color`.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    paint_weight(painter, rect, icon, color, 1.0);
}

/// [`paint`] with lines `weight` times as thick (bolder toolbar icons).
pub fn paint_weight(painter: &Painter, rect: Rect, icon: Icon, color: Color32, weight: f32) {
    let side = rect.width().min(rect.height());
    let rect = Rect::from_center_size(rect.center(), vec2(side, side));
    let pen = Pen {
        painter,
        rect,
        color,
        w: (side / 13.0).max(1.3) * weight,
    };
    let red = Color32::from_rgb(226, 54, 45);
    match icon {
        Icon::Tool(t) => tool_icon(&pen, t),
        Icon::Capture => {
            pen.circle_fill(0.5, 0.5, 0.44, Color32::from_gray(205));
            pen.circle_fill(0.5, 0.5, 0.33, red);
        }
        Icon::Library => {
            // Nine solid squares.
            for y in [0.14, 0.4, 0.66] {
                for x in [0.14, 0.4, 0.66] {
                    pen.rect_fill(x, y, x + 0.2, y + 0.2, 1, color);
                }
            }
        }
        Icon::Share => {
            pen.line(&[(0.5, 0.62), (0.5, 0.12)]);
            pen.line(&[(0.3, 0.3), (0.5, 0.12), (0.7, 0.3)]);
            pen.line(&[
                (0.25, 0.48),
                (0.15, 0.48),
                (0.15, 0.88),
                (0.85, 0.88),
                (0.85, 0.48),
                (0.75, 0.48),
            ]);
        }
        Icon::CopyAll | Icon::Clipboard => {
            // The copy in front at the bottom right, the original behind.
            pen.rect(0.32, 0.3, 0.88, 0.88, 2);
            pen.line(&[
                (0.7, 0.24),
                (0.7, 0.12),
                (0.12, 0.12),
                (0.12, 0.7),
                (0.24, 0.7),
            ]);
        }
        Icon::Stack => {
            // Three cards fanned out, the front one solid.
            let bg = pen_bg(color);
            for (x, y) in [(0.42, 0.08), (0.26, 0.2), (0.1, 0.32)] {
                pen.rect_fill(x - 0.03, y - 0.03, x + 0.51, y + 0.63, 2, bg);
                pen.rect_fill(x, y, x + 0.48, y + 0.6, 2, color);
            }
        }
        Icon::More => {
            for x in [0.25, 0.5, 0.75] {
                pen.circle_fill(x, 0.5, 0.07, color);
            }
        }
        Icon::Undo => curved_arrow(&pen, false),
        Icon::Redo => curved_arrow(&pen, true),
        Icon::Region => {
            dashed_rect(&pen, 0.15, 0.2, 0.85, 0.8);
            pen.line(&[(0.5, 0.05), (0.5, 0.35)]);
            pen.line(&[(0.35, 0.2), (0.65, 0.2)]);
        }
        Icon::Window => {
            pen.rect(0.1, 0.18, 0.9, 0.82, 3);
            pen.line(&[(0.1, 0.34), (0.9, 0.34)]);
            pen.circle_fill(0.2, 0.26, 0.03, color);
            pen.circle_fill(0.29, 0.26, 0.03, color);
        }
        Icon::Fullscreen => {
            pen.rect(0.1, 0.15, 0.9, 0.72, 2);
            pen.line(&[(0.35, 0.88), (0.65, 0.88)]);
            pen.line(&[(0.5, 0.72), (0.5, 0.88)]);
        }
        Icon::Scrolling => {
            pen.rect(0.2, 0.1, 0.65, 0.9, 2);
            pen.line(&[(0.82, 0.25), (0.82, 0.75)]);
            pen.line(&[(0.74, 0.35), (0.82, 0.25), (0.9, 0.35)]);
            pen.line(&[(0.74, 0.65), (0.82, 0.75), (0.9, 0.65)]);
        }
        Icon::Panoramic => {
            pen.rect(0.08, 0.3, 0.92, 0.7, 2);
            pen.line(&[
                (0.2, 0.62),
                (0.4, 0.45),
                (0.55, 0.58),
                (0.68, 0.48),
                (0.82, 0.62),
            ]);
        }
        Icon::Video => {
            pen.rect(0.1, 0.25, 0.65, 0.75, 3);
            pen.closed(&[(0.65, 0.42), (0.9, 0.28), (0.9, 0.72), (0.65, 0.58)]);
        }
        Icon::Image => {
            pen.rect(0.1, 0.18, 0.9, 0.82, 3);
            pen.line(&[
                (0.15, 0.75),
                (0.4, 0.48),
                (0.58, 0.65),
                (0.7, 0.55),
                (0.88, 0.74),
            ]);
            pen.circle_fill(0.68, 0.36, 0.07, color);
        }
        Icon::AllInOne => {
            pen.circle(0.5, 0.5, 0.36);
            pen.line(&[(0.5, 0.05), (0.5, 0.3)]);
            pen.line(&[(0.5, 0.7), (0.5, 0.95)]);
            pen.line(&[(0.05, 0.5), (0.3, 0.5)]);
            pen.line(&[(0.7, 0.5), (0.95, 0.5)]);
        }
        Icon::Effects => {
            pen.line(&[(0.2, 0.85), (0.65, 0.4)]);
            star(&pen, 0.68, 0.32, 0.2, color);
            pen.circle_fill(0.25, 0.3, 0.05, color);
            pen.circle_fill(0.85, 0.75, 0.05, color);
        }
        Icon::Properties | Icon::Gear => gear(&pen, color),
        Icon::Plus => {
            pen.line(&[(0.5, 0.18), (0.5, 0.82)]);
            pen.line(&[(0.18, 0.5), (0.82, 0.5)]);
        }
        Icon::Close => {
            pen.line(&[(0.25, 0.25), (0.75, 0.75)]);
            pen.line(&[(0.75, 0.25), (0.25, 0.75)]);
        }
        Icon::Save => {
            pen.closed(&[
                (0.15, 0.12),
                (0.72, 0.12),
                (0.88, 0.28),
                (0.88, 0.88),
                (0.15, 0.88),
            ]);
            pen.rect(0.3, 0.12, 0.65, 0.35, 1);
            pen.rect(0.28, 0.55, 0.72, 0.88, 1);
        }
        Icon::Open | Icon::Folder => {
            pen.closed(&[
                (0.1, 0.22),
                (0.38, 0.22),
                (0.46, 0.32),
                (0.9, 0.32),
                (0.9, 0.82),
                (0.1, 0.82),
            ]);
        }
        Icon::Menu => {
            pen.rect(0.15, 0.15, 0.85, 0.85, 2);
            for y in [0.35, 0.5, 0.65] {
                pen.line(&[(0.3, y), (0.7, y)]);
            }
        }
        Icon::Timer => {
            pen.circle(0.5, 0.55, 0.35);
            pen.line(&[(0.5, 0.55), (0.5, 0.35)]);
            pen.line(&[(0.5, 0.55), (0.65, 0.62)]);
            pen.line(&[(0.4, 0.1), (0.6, 0.1)]);
        }
        Icon::History => {
            let pts: Vec<(f32, f32)> = (0..=20)
                .map(|i| {
                    let a = (200.0 + 300.0 * i as f32 / 20.0).to_radians();
                    (0.52 + 0.36 * a.cos(), 0.5 + 0.36 * a.sin())
                })
                .collect();
            pen.line(&pts);
            pen.fill(&[(0.02, 0.36), (0.28, 0.33), (0.13, 0.58)], color);
            pen.line(&[(0.52, 0.28), (0.52, 0.52), (0.68, 0.62)]);
        }
        Icon::Cursor => cursor_shape(&pen, color),
        Icon::Tag => {
            // A luggage tag pointing left, with its hole.
            pen.fill(
                &[
                    (0.12, 0.5),
                    (0.42, 0.18),
                    (0.88, 0.18),
                    (0.88, 0.82),
                    (0.42, 0.82),
                ],
                color,
            );
            pen.circle_fill(0.42, 0.5, 0.07, pen_bg(color));
        }
        Icon::Assets => {
            // Three stacked shapes: a circle on two squares.
            pen.circle_fill(0.5, 0.28, 0.17, color);
            pen.rect_fill(0.1, 0.52, 0.45, 0.87, 2, color);
            pen.rect_fill(0.55, 0.52, 0.9, 0.87, 2, color);
        }
        Icon::Favorites => solid_star(&pen, 0.5, 0.54, 0.46, color),
        Icon::Edit => {
            // A solid square with a pencil across it.
            pen.rect_fill(0.1, 0.18, 0.82, 0.9, 3, color);
            let cut = Pen {
                color: pen_bg(color),
                ..pen
            };
            cut.thick(&[(0.3, 0.7), (0.78, 0.22)], 2.6);
            pen.thick(&[(0.36, 0.64), (0.9, 0.1)], 1.2);
            pen.fill(&[(0.26, 0.74), (0.3, 0.6), (0.4, 0.7)], pen_bg(color));
        }
        Icon::Back => pen.line(&[(0.62, 0.18), (0.3, 0.5), (0.62, 0.82)]),
        Icon::Reset => {
            // Most of a circle, open at the top right, with an arrowhead
            // pointing clockwise at its upper end.
            let pts: Vec<(f32, f32)> = (0..=20)
                .map(|i| {
                    let a = (-75.0 - 300.0 * i as f32 / 20.0).to_radians();
                    (0.5 + 0.32 * a.cos(), 0.52 + 0.32 * a.sin())
                })
                .collect();
            pen.line(&pts);
            pen.line(&[(0.47, 0.05), (0.6, 0.21), (0.4, 0.28)]);
        }
        Icon::Create => {
            pen.circle_fill(0.5, 0.5, 0.42, color);
            let plus = Pen {
                color: pen_bg(color),
                ..pen
            };
            plus.thick(&[(0.5, 0.28), (0.5, 0.72)], 1.3);
            plus.thick(&[(0.28, 0.5), (0.72, 0.5)], 1.3);
        }
        Icon::Zoom => {
            pen.circle(0.42, 0.42, 0.28);
            pen.line(&[(0.62, 0.62), (0.88, 0.88)]);
        }
    }
}

fn dashed_rect(pen: &Pen, x0: f32, y0: f32, x1: f32, y1: f32) {
    let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)];
    for (&(ax, ay), &(bx, by)) in corners.iter().zip(corners.iter().skip(1)) {
        let a = pen.p(ax, ay);
        let b = pen.p(bx, by);
        pen.painter.extend(Shape::dashed_line(
            &[a, b],
            pen.s(),
            pen.w * 2.0,
            pen.w * 1.5,
        ));
    }
}

fn star(pen: &Pen, cx: f32, cy: f32, r: f32, c: Color32) {
    let pts: Vec<(f32, f32)> = (0..10)
        .map(|i| {
            let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
            let rr = if i % 2 == 0 { r } else { r * 0.45 };
            (cx + a.cos() * rr, cy + a.sin() * rr)
        })
        .collect();
    // Non-convex: draw as outline + center fill.
    pen.closed(&pts);
    pen.circle_fill(cx, cy, r * 0.35, c);
}

/// A five-pointed star, filled: a pentagon and its five points.
fn solid_star(pen: &Pen, cx: f32, cy: f32, r: f32, c: Color32) {
    let at = |i: usize, rr: f32| {
        let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
        (cx + a.cos() * rr, cy + a.sin() * rr)
    };
    let inner = r * 0.45;
    let pentagon: Vec<(f32, f32)> = (0..5).map(|k| at(2 * k + 1, inner)).collect();
    pen.fill(&pentagon, c);
    for k in 0..5 {
        pen.fill(
            &[at(2 * k + 9, inner), at(2 * k, r), at(2 * k + 1, inner)],
            c,
        );
    }
}

/// Undo (`redo` false) or Redo: a solid arrowhead and a thick tail curving
/// down and back under it.
fn curved_arrow(pen: &Pen, redo: bool) {
    let m = |x: f32| if redo { 1.0 - x } else { x };
    pen.fill(&[(m(0.04), 0.42), (m(0.4), 0.14), (m(0.4), 0.7)], pen.color);
    let tail: Vec<(f32, f32)> = (0..=12)
        .map(|i| {
            let a = (-90.0 + 80.0 * i as f32 / 12.0).to_radians();
            (m(0.36 + 0.48 * a.cos()), 0.9 + 0.48 * a.sin())
        })
        .collect();
    pen.thick(&tail, 1.9);
}

/// A solid gear with a hole.
fn gear(pen: &Pen, color: Color32) {
    pen.circle_fill(0.5, 0.5, 0.32, color);
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        let (s, c) = a.sin_cos();
        pen.thick(
            &[
                (0.5 + 0.28 * c, 0.5 + 0.28 * s),
                (0.5 + 0.45 * c, 0.5 + 0.45 * s),
            ],
            1.6,
        );
    }
    pen.circle_fill(0.5, 0.5, 0.13, pen_bg(color));
}

fn cursor_shape(pen: &Pen, color: Color32) {
    let pts = [
        (0.3, 0.1),
        (0.3, 0.8),
        (0.46, 0.64),
        (0.58, 0.9),
        (0.68, 0.85),
        (0.56, 0.6),
        (0.78, 0.6),
    ];
    pen.closed(&pts);
    pen.fill(
        &[(0.3, 0.1), (0.3, 0.8), (0.46, 0.64), (0.78, 0.6)],
        color.gamma_multiply(0.35),
    );
}

fn tool_icon(pen: &Pen, t: Tool) {
    let c = pen.color;
    match t {
        Tool::Move => {
            // A solid pointer with a small move cross at its foot.
            pen.fill(&[(0.18, 0.04), (0.18, 0.68), (0.36, 0.52)], c);
            pen.fill(&[(0.18, 0.04), (0.36, 0.52), (0.6, 0.48)], c);
            pen.thick(&[(0.7, 0.56), (0.7, 0.96)], 0.9);
            pen.thick(&[(0.5, 0.76), (0.9, 0.76)], 0.9);
            for (a, b, d) in [
                ((0.64, 0.62), (0.7, 0.54), (0.76, 0.62)),
                ((0.64, 0.9), (0.7, 0.98), (0.76, 0.9)),
                ((0.56, 0.7), (0.48, 0.76), (0.56, 0.82)),
                ((0.84, 0.7), (0.92, 0.76), (0.84, 0.82)),
            ] {
                pen.fill(&[a, b, d], c);
            }
        }
        Tool::Selection => dashed_rect(pen, 0.12, 0.2, 0.88, 0.8),
        Tool::Arrow => {
            // Pointing up-left, like the reference app's.
            pen.thick(&[(0.8, 0.8), (0.34, 0.34)], 1.3);
            pen.fill(&[(0.2, 0.2), (0.58, 0.26), (0.26, 0.58)], c);
        }
        Tool::Text => pen.text(0.5, 0.42, "a", 1.15),
        Tool::Callout => {
            // A solid bubble with an "a" in it.
            pen.rect_fill(0.1, 0.12, 0.9, 0.72, 3, c);
            pen.fill(&[(0.55, 0.7), (0.82, 0.7), (0.8, 0.92)], c);
            let inv = Pen {
                color: pen_bg(c),
                ..*pen
            };
            inv.text(0.5, 0.38, "a", 0.62);
        }
        Tool::Shape => {
            // A solid square over a lighter circle.
            pen.circle_fill(0.62, 0.62, 0.3, c.gamma_multiply(0.55));
            pen.rect_fill(0.1, 0.1, 0.62, 0.62, 3, c);
        }
        Tool::Stamp => {
            // A rubber stamp: knob, neck, base and the mark under it.
            pen.circle_fill(0.5, 0.22, 0.15, c);
            pen.rect_fill(0.42, 0.3, 0.58, 0.56, 1, c);
            pen.rect_fill(0.14, 0.54, 0.86, 0.74, 2, c);
            pen.thick(&[(0.14, 0.88), (0.86, 0.88)], 1.2);
        }
        Tool::Fill => {
            // A solid tipped bucket and a drop.
            pen.fill(&[(0.1, 0.48), (0.46, 0.12), (0.8, 0.46), (0.44, 0.82)], c);
            pen.thick(&[(0.46, 0.12), (0.34, 0.02)], 1.0);
            pen.circle_fill(0.86, 0.74, 0.09, c);
            pen.fill(&[(0.78, 0.72), (0.86, 0.54), (0.94, 0.72)], c);
        }
        Tool::Blur => {
            for (i, y) in [0.25, 0.45, 0.65].iter().enumerate() {
                for (j, x) in [0.25, 0.45, 0.65].iter().enumerate() {
                    let a = if (i + j) % 2 == 0 { 255 } else { 90 };
                    let col = Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a);
                    pen.rect_fill(*x - 0.08, *y - 0.08, *x + 0.1, *y + 0.1, 1, col);
                }
            }
        }
        Tool::Step => {
            pen.circle_fill(0.5, 0.5, 0.4, c);
            let inv = Pen {
                color: Color32::WHITE,
                ..*pen
            };
            inv.text(0.5, 0.5, "1", 0.55);
        }
        Tool::Magnify => {
            pen.circle(0.42, 0.42, 0.28);
            pen.line(&[(0.62, 0.62), (0.88, 0.88)]);
            pen.line(&[(0.42, 0.3), (0.42, 0.54)]);
            pen.line(&[(0.3, 0.42), (0.54, 0.42)]);
        }
        Tool::Spotlight => {
            pen.rect_fill(0.08, 0.15, 0.92, 0.85, 2, c.gamma_multiply(0.35));
            pen.circle_fill(0.5, 0.5, 0.24, pen_bg(c));
            pen.circle(0.5, 0.5, 0.24);
        }
        Tool::Crop => {
            pen.line(&[(0.28, 0.08), (0.28, 0.72), (0.92, 0.72)]);
            pen.line(&[(0.08, 0.28), (0.72, 0.28), (0.72, 0.92)]);
        }
        Tool::CutOut => {
            // A solid band with a wavy cut across it.
            pen.rect_fill(0.06, 0.18, 0.94, 0.82, 2, c);
            let wave: Vec<(f32, f32)> = (0..=16)
                .map(|i| {
                    let x = 0.02 + 0.96 * i as f32 / 16.0;
                    (
                        x,
                        0.52 + 0.08 * (x * 4.0 * std::f32::consts::TAU / 2.0).sin(),
                    )
                })
                .collect();
            Pen {
                color: pen_bg(c),
                ..*pen
            }
            .thick(&wave, 1.4);
        }
        Tool::Pen => {
            pen.closed(&[
                (0.2, 0.8),
                (0.25, 0.62),
                (0.7, 0.17),
                (0.83, 0.3),
                (0.38, 0.75),
            ]);
            pen.line(&[(0.62, 0.25), (0.75, 0.38)]);
        }
        Tool::Highlight => {
            pen.rect_fill(
                0.1,
                0.62,
                0.9,
                0.85,
                2,
                Color32::from_rgba_unmultiplied(255, 214, 0, 200),
            );
            pen.closed(&[
                (0.3, 0.62),
                (0.35, 0.45),
                (0.7, 0.1),
                (0.85, 0.25),
                (0.5, 0.6),
            ]);
        }
        Tool::Eraser => {
            pen.closed(&[
                (0.15, 0.6),
                (0.5, 0.25),
                (0.82, 0.55),
                (0.55, 0.82),
                (0.35, 0.82),
            ]);
            pen.line(&[(0.32, 0.43), (0.66, 0.72)]);
            pen.line(&[(0.35, 0.82), (0.9, 0.82)]);
        }
        Tool::Line => pen.line(&[(0.15, 0.85), (0.85, 0.15)]),
        Tool::MagicWand => {
            pen.line(&[(0.15, 0.85), (0.6, 0.4)]);
            star(pen, 0.7, 0.3, 0.2, c);
        }
        Tool::GrabText => {
            pen.rect(0.1, 0.15, 0.9, 0.85, 2);
            pen.text(0.5, 0.5, "Aa", 0.45);
        }
        Tool::Simplify => {
            pen.rect(0.1, 0.15, 0.9, 0.85, 2);
            pen.rect_fill(0.2, 0.3, 0.55, 0.4, 1, c);
            pen.rect_fill(0.2, 0.5, 0.8, 0.58, 1, c);
            pen.rect_fill(0.2, 0.66, 0.7, 0.74, 1, c);
        }
        Tool::SmartMove => {
            dashed_rect(pen, 0.1, 0.1, 0.6, 0.6);
            pen.rect_fill(0.42, 0.42, 0.9, 0.9, 2, c.gamma_multiply(0.6));
        }
    }
}

fn pen_bg(c: Color32) -> Color32 {
    // Light "spot" that contrasts with the icon color.
    if c.r() as u32 + c.g() as u32 + c.b() as u32 > 380 {
        Color32::from_rgb(40, 40, 40)
    } else {
        Color32::WHITE
    }
}
