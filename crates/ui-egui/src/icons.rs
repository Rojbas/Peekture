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
            pen.circle_fill(0.5, 0.5, 0.42, red);
            pen.circle_fill(0.5, 0.5, 0.16, Color32::WHITE);
        }
        Icon::Library => {
            pen.rect(0.12, 0.18, 0.42, 0.46, 2);
            pen.rect(0.58, 0.18, 0.88, 0.46, 2);
            pen.rect(0.12, 0.56, 0.42, 0.84, 2);
            pen.rect(0.58, 0.56, 0.88, 0.84, 2);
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
            pen.rect(0.3, 0.12, 0.85, 0.7, 2);
            pen.line(&[
                (0.18, 0.3),
                (0.15, 0.3),
                (0.15, 0.88),
                (0.7, 0.88),
                (0.7, 0.82),
            ]);
        }
        Icon::More => {
            for x in [0.25, 0.5, 0.75] {
                pen.circle_fill(x, 0.5, 0.07, color);
            }
        }
        Icon::Undo => {
            pen.line(&[
                (0.2, 0.42),
                (0.65, 0.42),
                (0.8, 0.52),
                (0.8, 0.7),
                (0.65, 0.8),
                (0.4, 0.8),
            ]);
            pen.line(&[(0.35, 0.25), (0.18, 0.42), (0.35, 0.58)]);
        }
        Icon::Redo => {
            pen.line(&[
                (0.8, 0.42),
                (0.35, 0.42),
                (0.2, 0.52),
                (0.2, 0.7),
                (0.35, 0.8),
                (0.6, 0.8),
            ]);
            pen.line(&[(0.65, 0.25), (0.82, 0.42), (0.65, 0.58)]);
        }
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
        Icon::Properties => {
            for (y, x) in [(0.25, 0.35), (0.5, 0.65), (0.75, 0.45)] {
                pen.line(&[(0.12, y), (0.88, y)]);
                pen.circle_fill(x, y, 0.08, color);
            }
        }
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
        Icon::Cursor => cursor_shape(&pen, color),
        Icon::Tag => {
            // A luggage tag pointing left, with its hole.
            pen.closed(&[
                (0.12, 0.5),
                (0.42, 0.18),
                (0.88, 0.18),
                (0.88, 0.82),
                (0.42, 0.82),
            ]);
            pen.circle_fill(0.4, 0.5, 0.07, color);
        }
        Icon::Assets => {
            // Three stacked shapes: a circle on two squares.
            pen.circle(0.5, 0.28, 0.16);
            pen.rect(0.12, 0.52, 0.44, 0.84, 2);
            pen.rect(0.56, 0.52, 0.88, 0.84, 2);
        }
        Icon::Favorites => star(&pen, 0.5, 0.52, 0.42, color),
        Icon::Edit => {
            // A pencil over a square.
            pen.line(&[
                (0.45, 0.2),
                (0.15, 0.2),
                (0.15, 0.85),
                (0.8, 0.85),
                (0.8, 0.55),
            ]);
            pen.line(&[(0.38, 0.62), (0.82, 0.18)]);
            pen.line(&[(0.38, 0.62), (0.34, 0.68)]);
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
            pen.circle(0.5, 0.5, 0.38);
            pen.line(&[(0.5, 0.3), (0.5, 0.7)]);
            pen.line(&[(0.3, 0.5), (0.7, 0.5)]);
        }
        Icon::Zoom => {
            pen.circle(0.42, 0.42, 0.28);
            pen.line(&[(0.62, 0.62), (0.88, 0.88)]);
        }
        Icon::Gear => {
            pen.circle(0.5, 0.5, 0.14);
            pen.circle(0.5, 0.5, 0.3);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                let (s, c) = a.sin_cos();
                pen.line(&[
                    (0.5 + 0.3 * c, 0.5 + 0.3 * s),
                    (0.5 + 0.42 * c, 0.5 + 0.42 * s),
                ]);
            }
        }
    }
}

fn dashed_rect(pen: &Pen, x0: f32, y0: f32, x1: f32, y1: f32) {
    let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)];
    for w in corners.windows(2) {
        let a = pen.p(w[0].0, w[0].1);
        let b = pen.p(w[1].0, w[1].1);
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
            pen.line(&[(0.5, 0.1), (0.5, 0.9)]);
            pen.line(&[(0.1, 0.5), (0.9, 0.5)]);
            for (a, b, d) in [
                ((0.38, 0.22), (0.5, 0.1), (0.62, 0.22)),
                ((0.38, 0.78), (0.5, 0.9), (0.62, 0.78)),
            ] {
                pen.line(&[a, b, d]);
            }
            pen.line(&[(0.22, 0.38), (0.1, 0.5), (0.22, 0.62)]);
            pen.line(&[(0.78, 0.38), (0.9, 0.5), (0.78, 0.62)]);
        }
        Tool::Selection => dashed_rect(pen, 0.12, 0.2, 0.88, 0.8),
        Tool::Arrow => {
            pen.line(&[(0.18, 0.82), (0.72, 0.28)]);
            pen.fill(&[(0.85, 0.15), (0.48, 0.3), (0.7, 0.52)], c);
        }
        Tool::Text => {
            pen.line(&[(0.2, 0.22), (0.8, 0.22)]);
            pen.line(&[(0.5, 0.22), (0.5, 0.85)]);
            pen.line(&[(0.38, 0.85), (0.62, 0.85)]);
        }
        Tool::Callout => {
            pen.closed(&[
                (0.15, 0.18),
                (0.85, 0.18),
                (0.85, 0.65),
                (0.45, 0.65),
                (0.25, 0.85),
                (0.3, 0.65),
                (0.15, 0.65),
            ]);
        }
        Tool::Shape => {
            pen.rect(0.1, 0.25, 0.6, 0.75, 1);
            pen.circle(0.65, 0.5, 0.25);
        }
        Tool::Stamp => star(pen, 0.5, 0.52, 0.42, c),
        Tool::Fill => {
            pen.closed(&[(0.2, 0.45), (0.5, 0.15), (0.8, 0.45), (0.5, 0.75)]);
            pen.fill(&[(0.2, 0.45), (0.8, 0.45), (0.5, 0.75)], c);
            pen.circle_fill(0.85, 0.75, 0.07, c);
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
            pen.circle(0.25, 0.75, 0.12);
            pen.circle(0.25, 0.3, 0.12);
            pen.line(&[(0.35, 0.68), (0.9, 0.22)]);
            pen.line(&[(0.35, 0.37), (0.9, 0.78)]);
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
