//! Hand-drawn vector icons (clean-room: no third-party icon assets).
//!
//! Every icon is drawn in a unit square and scaled to the target rect. One
//! style throughout: rounded outlines with a soft tint of the same colour
//! inside ("duotone"), so an icon reads the same in both themes and turns
//! blue as a whole when its tool is selected.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};
use peekture_engine::Tool;
use peekture_engine::lift::SelectShape;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Tool(Tool),
    /// The outline of a shape of the Selection tool.
    Select(SelectShape),
    /// A row of the Effects panel.
    Effect(EffectIcon),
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
    /// A dashed frame round an object (Select All).
    Stack,
    /// A line of text partly covered, with a sparkle (Smart Redact).
    SmartRedact,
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
    /// A pipette (the colour picker's eyedropper).
    Eyedropper,
}

/// The rows of the Effects panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectIcon {
    Border,
    Edges,
    CaptureInfo,
    Perspective,
    PageCurl,
    Shadow,
    Filters,
    ColorAdjust,
    ColorReplace,
    SpotlightMagnify,
    Watermark,
}

type Pt = (f32, f32);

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
    /// The soft fill inside an outline.
    fn tint(&self) -> Color32 {
        self.color.gamma_multiply(0.24)
    }
    /// An open line with round ends.
    fn line(&self, pts: &[Pt]) {
        self.thick(pts, 1.0);
    }
    fn closed(&self, pts: &[Pt]) {
        let v: Vec<Pos2> = pts.iter().map(|(x, y)| self.p(*x, *y)).collect();
        self.painter.add(Shape::closed_line(v, self.s()));
    }
    fn fill(&self, pts: &[Pt], c: Color32) {
        let v: Vec<Pos2> = pts.iter().map(|(x, y)| self.p(*x, *y)).collect();
        self.painter.add(Shape::convex_polygon(v, c, Stroke::NONE));
    }
    /// Fills a shape every point of which can be seen from `center` (a
    /// heart, a drop, a bubble): one triangle fan, so a translucent tint
    /// never doubles up where pieces would overlap.
    fn fan(&self, center: Pt, pts: &[Pt], c: Color32) {
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(self.p(center.0, center.1), c);
        for (x, y) in pts {
            mesh.colored_vertex(self.p(*x, *y), c);
        }
        let n = pts.len() as u32;
        for i in 0..n {
            mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
        }
        self.painter.add(mesh);
    }
    /// Tint inside, outline round: the house style.
    fn duo(&self, center: Pt, pts: &[Pt]) {
        self.fan(center, pts, self.tint());
        self.closed(pts);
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
    fn rect_duo(&self, x0: f32, y0: f32, x1: f32, y1: f32, r: u8) {
        self.rect_fill(x0, y0, x1, y1, r, self.tint());
        self.rect(x0, y0, x1, y1, r);
    }
    fn circle(&self, x: f32, y: f32, r: f32) {
        self.painter
            .circle_stroke(self.p(x, y), r * self.rect.width(), self.s());
    }
    fn circle_fill(&self, x: f32, y: f32, r: f32, c: Color32) {
        self.painter
            .circle_filled(self.p(x, y), r * self.rect.width(), c);
    }
    fn circle_duo(&self, x: f32, y: f32, r: f32) {
        self.circle_fill(x, y, r, self.tint());
        self.circle(x, y, r);
    }
    /// A line `k` times as thick as the pen's, with round ends.
    fn thick(&self, pts: &[Pt], k: f32) {
        let v: Vec<Pos2> = pts.iter().map(|(x, y)| self.p(*x, *y)).collect();
        let w = self.w * k;
        for end in [v.first(), v.last()].into_iter().flatten() {
            self.painter.circle_filled(*end, w / 2.0, self.color);
        }
        self.painter.add(Shape::line(v, Stroke::new(w, self.color)));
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
    /// The same pen in another colour.
    fn with(&self, color: Color32) -> Pen<'_> {
        Pen {
            painter: self.painter,
            rect: self.rect,
            color,
            w: self.w,
        }
    }
}

/// The outline of a rounded rectangle, clockwise from its top-left corner;
/// `tail` (three points, right to left) is put into the bottom edge.
fn rounded(x0: f32, y0: f32, x1: f32, y1: f32, r: f32, tail: &[Pt]) -> Vec<Pt> {
    let mut v = arc(x0 + r, y0 + r, r, 180.0, 270.0, 4);
    v.extend(arc(x1 - r, y0 + r, r, 270.0, 360.0, 4));
    v.extend(arc(x1 - r, y1 - r, r, 0.0, 90.0, 4));
    v.extend_from_slice(tail);
    v.extend(arc(x0 + r, y1 - r, r, 90.0, 180.0, 4));
    v
}

/// Points round a circle from `from` to `to` degrees (y down: clockwise).
fn arc(cx: f32, cy: f32, r: f32, from: f32, to: f32, n: usize) -> Vec<Pt> {
    (0..=n)
        .map(|i| {
            let a = (from + (to - from) * i as f32 / n as f32).to_radians();
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

/// Paint `icon` inside `rect` using `color`.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    paint_weight(painter, rect, icon, color, 1.0);
}

/// The editor toolbar's line weight (see [`paint_weight`]); other windows use it
/// to look like the editor.
pub const BOLD: f32 = 1.3;

/// [`paint`] with lines `weight` times as thick (bolder toolbar icons).
pub fn paint_weight(painter: &Painter, rect: Rect, icon: Icon, color: Color32, weight: f32) {
    let side = rect.width().min(rect.height());
    let rect = Rect::from_center_size(rect.center(), vec2(side, side));
    let pen = Pen {
        painter,
        rect,
        color,
        w: (side / 14.0).max(1.3) * weight,
    };
    // Rounded corners in pixels, in proportion to the icon.
    let r = (side / 7.0).clamp(1.0, 8.0) as u8;
    let red = Color32::from_rgb(226, 54, 45);
    match icon {
        Icon::Tool(t) => tool_icon(&pen, t, r),
        Icon::Capture => {
            // A viewfinder: four corners round a red shutter dot.
            corners(&pen, 0.1, 0.9, 0.24);
            pen.circle_fill(0.5, 0.5, 0.2, red);
        }
        Icon::Library => {
            // Four rounded tiles, the first one solid.
            for (i, (x, y)) in [(0.1, 0.1), (0.54, 0.1), (0.1, 0.54), (0.54, 0.54)]
                .into_iter()
                .enumerate()
            {
                if i == 0 {
                    pen.rect_fill(x, y, x + 0.36, y + 0.36, r, color);
                } else {
                    pen.rect_duo(x, y, x + 0.36, y + 0.36, r);
                }
            }
        }
        Icon::Share => {
            // An arrow leaving an open box, up and to the right.
            pen.line(&[
                (0.44, 0.14),
                (0.14, 0.14),
                (0.14, 0.86),
                (0.86, 0.86),
                (0.86, 0.56),
            ]);
            pen.line(&[(0.44, 0.56), (0.86, 0.14)]);
            pen.line(&[(0.58, 0.14), (0.86, 0.14), (0.86, 0.42)]);
        }
        Icon::CopyAll | Icon::Clipboard => {
            // The original behind at the top left, the copy tinted in front.
            pen.line(&[
                (0.66, 0.24),
                (0.66, 0.12),
                (0.12, 0.12),
                (0.12, 0.66),
                (0.24, 0.66),
            ]);
            pen.rect_duo(0.34, 0.34, 0.88, 0.88, r);
        }
        Icon::Stack => {
            // Select All: a dashed frame round two objects.
            dashed_rect(&pen, 0.06, 0.06, 0.94, 0.94);
            pen.rect_duo(0.24, 0.24, 0.56, 0.56, r);
            pen.circle_duo(0.62, 0.62, 0.15);
        }
        Icon::Select(shape) => {
            let points = match shape {
                SelectShape::Rectangle => {
                    dashed_rect(&pen, 0.08, 0.14, 0.92, 0.86);
                    return;
                }
                SelectShape::Ellipse => arc(0.5, 0.5, 0.42, 0.0, 360.0, 48),
                SelectShape::Polygon => vec![
                    (0.3, 0.12),
                    (0.92, 0.3),
                    (0.7, 0.9),
                    (0.36, 0.6),
                    (0.08, 0.72),
                    (0.3, 0.12),
                ],
                // A loop that a hand draws, with its end trailing off.
                SelectShape::Lasso => (0..=48)
                    .map(|i| {
                        let t = i as f32 / 48.0;
                        let a = t * std::f32::consts::TAU + 2.2;
                        let r = 0.36 + 0.07 * (3.0 * a).sin();
                        (0.5 + (r + 0.05) * a.cos(), 0.46 + r * 0.82 * a.sin())
                    })
                    .chain([(0.2, 0.84), (0.27, 0.95)])
                    .collect(),
            };
            let points: Vec<Pos2> = points.into_iter().map(|(x, y)| pen.p(x, y)).collect();
            let (dash, gap) = (pen.w * 2.0, pen.w * 1.5);
            painter.extend(Shape::dashed_line(&points, pen.s(), dash, gap));
        }
        Icon::SmartRedact => {
            pen.line(&[(0.08, 0.24), (0.52, 0.24)]);
            pen.rect_fill(0.08, 0.42, 0.62, 0.66, 1, color);
            pen.line(&[(0.72, 0.54), (0.92, 0.54)]);
            pen.line(&[(0.08, 0.84), (0.74, 0.84)]);
            sparkle(&pen, 0.8, 0.22, 0.17);
        }
        Icon::More => {
            for x in [0.2, 0.5, 0.8] {
                pen.circle_fill(x, 0.5, 0.085, color);
            }
        }
        Icon::Undo => turn_arrow(&pen, false),
        Icon::Redo => turn_arrow(&pen, true),
        Icon::Region => {
            pen.rect_fill(0.15, 0.2, 0.85, 0.8, 0, pen.tint());
            dashed_rect(&pen, 0.15, 0.2, 0.85, 0.8);
            pen.line(&[(0.5, 0.05), (0.5, 0.35)]);
            pen.line(&[(0.35, 0.2), (0.65, 0.2)]);
        }
        Icon::Window => {
            pen.rect_duo(0.1, 0.18, 0.9, 0.82, r);
            pen.line(&[(0.1, 0.34), (0.9, 0.34)]);
            pen.circle_fill(0.2, 0.26, 0.03, color);
            pen.circle_fill(0.29, 0.26, 0.03, color);
        }
        Icon::Fullscreen => {
            pen.rect_duo(0.1, 0.15, 0.9, 0.72, r);
            pen.line(&[(0.35, 0.88), (0.65, 0.88)]);
            pen.line(&[(0.5, 0.72), (0.5, 0.88)]);
        }
        Icon::Scrolling => {
            pen.rect_duo(0.2, 0.1, 0.65, 0.9, r);
            pen.line(&[(0.82, 0.25), (0.82, 0.75)]);
            pen.line(&[(0.74, 0.35), (0.82, 0.25), (0.9, 0.35)]);
            pen.line(&[(0.74, 0.65), (0.82, 0.75), (0.9, 0.65)]);
        }
        Icon::Panoramic => {
            pen.rect_duo(0.08, 0.3, 0.92, 0.7, r);
            pen.line(&[
                (0.2, 0.62),
                (0.4, 0.45),
                (0.55, 0.58),
                (0.68, 0.48),
                (0.82, 0.62),
            ]);
        }
        Icon::Video => {
            pen.rect(0.1, 0.25, 0.65, 0.75, r);
            pen.closed(&[(0.65, 0.42), (0.9, 0.28), (0.9, 0.72), (0.65, 0.58)]);
        }
        Icon::Image => {
            pen.rect_duo(0.1, 0.18, 0.9, 0.82, r);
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
            pen.circle_duo(0.5, 0.5, 0.36);
            pen.line(&[(0.5, 0.05), (0.5, 0.3)]);
            pen.line(&[(0.5, 0.7), (0.5, 0.95)]);
            pen.line(&[(0.05, 0.5), (0.3, 0.5)]);
            pen.line(&[(0.7, 0.5), (0.95, 0.5)]);
        }
        Icon::Effect(e) => effect_icon(&pen, e, r),
        Icon::Effects => {
            // Sparkles.
            sparkle(&pen, 0.42, 0.58, 0.36);
            sparkle(&pen, 0.8, 0.2, 0.16);
            pen.circle_fill(0.84, 0.66, 0.06, color);
        }
        Icon::Properties => {
            // Three sliders.
            for (y, knob) in [(0.22, 0.66), (0.5, 0.34), (0.78, 0.58)] {
                pen.line(&[(0.08, y), (knob - 0.11, y)]);
                pen.line(&[(knob + 0.11, y), (0.92, y)]);
                pen.circle_duo(knob, y, 0.11);
            }
        }
        Icon::Gear => gear(&pen),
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
            pen.rect(0.15, 0.15, 0.85, 0.85, r);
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
            pen.line(&arc(0.52, 0.5, 0.36, 200.0, 500.0, 20));
            pen.fill(&[(0.02, 0.36), (0.28, 0.33), (0.13, 0.58)], color);
            pen.line(&[(0.52, 0.28), (0.52, 0.52), (0.68, 0.62)]);
        }
        Icon::Cursor => cursor_shape(&pen, color),
        Icon::Tag => {
            // A tag pointing up-left, tinted, with its hole.
            let pts = [
                (0.1, 0.1),
                (0.5, 0.1),
                (0.92, 0.52),
                (0.52, 0.92),
                (0.1, 0.5),
            ];
            pen.duo((0.45, 0.45), &pts);
            pen.circle_fill(0.3, 0.3, 0.07, color);
        }
        Icon::Assets => {
            // A cube, its top face tinted.
            let c = (0.5, 0.5);
            pen.fill(&[(0.5, 0.1), (0.86, 0.3), c, (0.14, 0.3)], pen.tint());
            pen.closed(&[
                (0.5, 0.1),
                (0.86, 0.3),
                (0.86, 0.7),
                (0.5, 0.9),
                (0.14, 0.7),
                (0.14, 0.3),
            ]);
            pen.line(&[(0.14, 0.3), c, (0.86, 0.3)]);
            pen.line(&[c, (0.5, 0.9)]);
        }
        Icon::Favorites => {
            // A heart.
            let pts: Vec<Pt> = (0..48)
                .map(|i| {
                    let t = i as f32 / 48.0 * std::f32::consts::TAU;
                    let x = 16.0 * t.sin().powi(3);
                    let y = -(13.0 * t.cos()
                        - 5.0 * (2.0 * t).cos()
                        - 2.0 * (3.0 * t).cos()
                        - (4.0 * t).cos());
                    (0.5 + x / 16.0 * 0.42, 0.52 + (y - 2.5) / 29.0 * 0.8)
                })
                .collect();
            // Drawn open from the notch, so its join gets round ends, not a spike.
            pen.fan((0.5, 0.5), &pts, pen.tint());
            let mut outline = pts;
            outline.extend(outline.first().copied());
            pen.line(&outline);
        }
        Icon::Edit => {
            // A pencil over a page.
            pen.line(&[
                (0.5, 0.12),
                (0.12, 0.12),
                (0.12, 0.88),
                (0.88, 0.88),
                (0.88, 0.5),
            ]);
            pencil(&pen, 0.36, 0.64, 0.86, 0.14, 0.11);
        }
        Icon::Eyedropper => pipette(&pen),
        Icon::Back => pen.line(&[(0.62, 0.18), (0.3, 0.5), (0.62, 0.82)]),
        Icon::Reset => {
            // Most of a circle, open at the top right, with an arrowhead
            // pointing clockwise at its upper end.
            pen.line(&arc(0.5, 0.52, 0.32, -75.0, -375.0, 20));
            pen.line(&[(0.47, 0.05), (0.6, 0.21), (0.4, 0.28)]);
        }
        Icon::Create => {
            // A tinted rounded square with a plus.
            pen.rect_duo(0.08, 0.08, 0.92, 0.92, r.saturating_add(1));
            pen.thick(&[(0.5, 0.3), (0.5, 0.7)], 1.1);
            pen.thick(&[(0.3, 0.5), (0.7, 0.5)], 1.1);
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

/// Four corner brackets of the square `lo`…`hi`, each `len` long.
fn corners(pen: &Pen, lo: f32, hi: f32, len: f32) {
    pen.line(&[(lo, lo + len), (lo, lo), (lo + len, lo)]);
    pen.line(&[(hi - len, lo), (hi, lo), (hi, lo + len)]);
    pen.line(&[(hi, hi - len), (hi, hi), (hi - len, hi)]);
    pen.line(&[(lo + len, hi), (lo, hi), (lo, hi - len)]);
}

/// A four-pointed sparkle, solid.
fn sparkle(pen: &Pen, cx: f32, cy: f32, r: f32) {
    let k = r * 0.22;
    for (dx, dy) in [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)] {
        pen.fill(
            &[
                (cx + dx * r, cy + dy * r),
                (cx + dy * k, cy - dx * k),
                (cx - dy * k, cy + dx * k),
            ],
            pen.color,
        );
    }
    pen.fill(
        &[(cx, cy - k), (cx + k, cy), (cx, cy + k), (cx - k, cy)],
        pen.color,
    );
}

/// A five-pointed star, filled: a pentagon and its five points.
fn solid_star(pen: &Pen, cx: f32, cy: f32, r: f32, c: Color32) {
    let at = |i: usize, rr: f32| {
        let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
        (cx + a.cos() * rr, cy + a.sin() * rr)
    };
    let inner = r * 0.45;
    let pentagon: Vec<Pt> = (0..5).map(|k| at(2 * k + 1, inner)).collect();
    pen.fill(&pentagon, c);
    for k in 0..5 {
        pen.fill(
            &[at(2 * k + 9, inner), at(2 * k, r), at(2 * k + 1, inner)],
            c,
        );
    }
}

/// Undo (`redo` false) or Redo: a line that rises, turns over the top and
/// runs back, ending in an open arrowhead.
fn turn_arrow(pen: &Pen, redo: bool) {
    let m = |x: f32| if redo { 1.0 - x } else { x };
    let mut pts = vec![(m(0.84), 0.86), (m(0.84), 0.56)];
    pts.extend(
        arc(0.56, 0.56, 0.28, 0.0, -90.0, 10)
            .into_iter()
            .map(|(x, y)| (m(x), y)),
    );
    pts.push((m(0.18), 0.28));
    pen.thick(&pts, 1.1);
    pen.thick(&[(m(0.36), 0.1), (m(0.18), 0.28), (m(0.36), 0.46)], 1.1);
}

/// A gear outline, tinted, with its hole.
fn gear(pen: &Pen) {
    pen.circle_duo(0.5, 0.5, 0.3);
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        let (s, c) = a.sin_cos();
        pen.thick(
            &[
                (0.5 + 0.32 * c, 0.5 + 0.32 * s),
                (0.5 + 0.44 * c, 0.5 + 0.44 * s),
            ],
            1.5,
        );
    }
    pen.circle(0.5, 0.5, 0.11);
}

/// A pencil from its tip `(x0, y0)` to its end `(x1, y1)`, `half` wide.
fn pencil(pen: &Pen, x0: f32, y0: f32, x1: f32, y1: f32, half: f32) {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len = (dx * dx + dy * dy).sqrt().max(1e-3);
    let (ux, uy) = (dx / len, dy / len);
    let (nx, ny) = (-uy * half, ux * half);
    // Where the sharpened tip meets the body.
    let (bx, by) = (x0 + ux * half * 2.2, y0 + uy * half * 2.2);
    let body = [
        (bx + nx, by + ny),
        (x1 + nx, y1 + ny),
        (x1 - nx, y1 - ny),
        (bx - nx, by - ny),
    ];
    pen.fill(&body, pen.tint());
    pen.closed(&[body[0], body[1], body[2], body[3], (x0, y0)]);
    pen.fill(&[(x0, y0), body[0], body[3]], pen.color);
    let (fx, fy) = (x1 - ux * half * 2.0, y1 - uy * half * 2.0);
    pen.line(&[(fx + nx, fy + ny), (fx - nx, fy - ny)]);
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

/// A tinted bulb, a collar across the neck, a slim glass tube down to a point at
/// the bottom left.
fn pipette(pen: &Pen) {
    pen.circle_duo(0.76, 0.24, 0.14);
    pen.thick(&[(0.5, 0.32), (0.68, 0.5)], 1.5);
    pen.duo(
        (0.38, 0.62),
        &[
            (0.62, 0.47),
            (0.24, 0.85),
            (0.1, 0.9),
            (0.15, 0.76),
            (0.53, 0.38),
        ],
    );
}

/// The outline of what circles of radius `r` around `centers` have in common.
fn common(centers: &[Pt], r: f32) -> Vec<Pt> {
    let mut pts: Vec<Pt> = centers
        .iter()
        .flat_map(|(x, y)| arc(*x, *y, r, 0.0, 354.0, 59))
        .filter(|p| {
            let inside = |c: &Pt| (p.0 - c.0).hypot(p.1 - c.1) <= r + 1e-4;
            centers.iter().all(inside)
        })
        .collect();
    let n = pts.len().max(1) as f32;
    let (x, y) = pts.iter().fold((0.0, 0.0), |s, p| (s.0 + p.0, s.1 + p.1));
    let angle = |p: &Pt| (p.1 - y / n).atan2(p.0 - x / n);
    pts.sort_by(|a, b| angle(a).total_cmp(&angle(b)));
    pts
}

fn effect_icon(pen: &Pen, e: EffectIcon, r: u8) {
    let c = pen.color;
    match e {
        EffectIcon::Border => {
            // A picture in a thick frame.
            let ring = [
                (0.13, 0.13),
                (0.87, 0.13),
                (0.87, 0.87),
                (0.13, 0.87),
                (0.13, 0.13),
            ];
            pen.thick(&ring, 2.0);
            pen.rect_fill(0.32, 0.32, 0.68, 0.68, 0, pen.tint());
        }
        EffectIcon::Edges => {
            // A page torn off at the bottom.
            let pts = [
                (0.14, 0.1),
                (0.86, 0.1),
                (0.86, 0.74),
                (0.74, 0.88),
                (0.62, 0.72),
                (0.5, 0.88),
                (0.38, 0.72),
                (0.26, 0.88),
                (0.14, 0.74),
            ];
            pen.duo((0.5, 0.4), &pts);
        }
        EffectIcon::CaptureInfo => {
            // A picture with its line of details below.
            pen.rect_duo(0.08, 0.08, 0.92, 0.68, r);
            pen.line(&[
                (0.18, 0.56),
                (0.38, 0.32),
                (0.52, 0.48),
                (0.64, 0.38),
                (0.82, 0.56),
            ]);
            pen.line(&[(0.08, 0.9), (0.6, 0.9)]);
        }
        EffectIcon::Perspective => {
            // A picture turned away to the right.
            let pts = [(0.12, 0.08), (0.88, 0.27), (0.88, 0.73), (0.12, 0.92)];
            pen.duo((0.45, 0.5), &pts);
            pen.line(&[(0.5, 0.18), (0.5, 0.82)]);
        }
        EffectIcon::PageCurl => {
            // A page with its lower right corner lifted.
            let page = [
                (0.14, 0.1),
                (0.86, 0.1),
                (0.86, 0.52),
                (0.5, 0.9),
                (0.14, 0.9),
            ];
            pen.duo((0.4, 0.4), &page);
            pen.fill(&[(0.86, 0.52), (0.56, 0.56), (0.5, 0.9)], c);
        }
        EffectIcon::Shadow => {
            // A sheet and its shadow, down to the right.
            let shade = c.gamma_multiply(0.45);
            pen.rect_fill(0.74, 0.28, 0.92, 0.92, 0, shade);
            pen.rect_fill(0.28, 0.74, 0.74, 0.92, 0, shade);
            pen.rect(0.1, 0.1, 0.7, 0.7, r);
        }
        EffectIcon::Filters => {
            // Three coloured glasses over each other, mixing where they meet.
            let [red, yellow, blue] = [(0.5, 0.34), (0.34, 0.63), (0.66, 0.63)];
            for (glasses, color) in [
                (&[red][..], Color32::from_rgb(236, 72, 72)),
                (&[yellow], Color32::from_rgb(250, 200, 40)),
                (&[blue], Color32::from_rgb(70, 170, 245)),
                (&[red, yellow], Color32::from_rgb(245, 135, 30)),
                (&[yellow, blue], Color32::from_rgb(70, 180, 90)),
                (&[red, blue], Color32::from_rgb(150, 85, 215)),
                (&[red, yellow, blue], Color32::WHITE),
            ] {
                pen.fill(&common(glasses, 0.29), color);
            }
        }
        EffectIcon::ColorAdjust => {
            // A sun, half of it filled: brightness and contrast.
            pen.circle(0.5, 0.5, 0.21);
            pen.fan((0.5, 0.5), &arc(0.5, 0.5, 0.21, -90.0, 90.0, 12), c);
            for i in 0..8 {
                let (s, k) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                let at = |r: f32| (0.5 + k * r, 0.5 + s * r);
                pen.line(&[at(0.34), at(0.44)]);
            }
        }
        EffectIcon::ColorReplace => pipette(pen),
        EffectIcon::SpotlightMagnify => {
            // A magnifier with a light in it.
            pen.circle_duo(0.42, 0.42, 0.3);
            pen.thick(&[(0.65, 0.65), (0.9, 0.9)], 1.5);
            sparkle(pen, 0.42, 0.42, 0.18);
        }
        EffectIcon::Watermark => {
            // A letter on a picture, drawn as lines: sharp at every size.
            pen.rect(0.06, 0.06, 0.94, 0.94, r);
            let mut top = arc(0.5, 0.41, 0.15, 200.0, 360.0, 10);
            top.push((0.65, 0.74));
            pen.thick(&top, 1.2);
            let mut bowl = vec![(0.65, 0.5)];
            bowl.extend(arc(0.47, 0.62, 0.12, 270.0, 90.0, 10));
            bowl.push((0.65, 0.66));
            pen.thick(&bowl, 1.2);
        }
    }
}

fn tool_icon(pen: &Pen, t: Tool, r: u8) {
    let c = pen.color;
    match t {
        Tool::Move => {
            // A move cross with a small object at its bottom-right corner.
            pen.rect_duo(0.62, 0.62, 0.96, 0.96, r.saturating_sub(1));
            let (cx, cy) = (0.4, 0.4);
            for (dx, dy) in [(0.0, -1.0), (0.0, 1.0), (-1.0, 0.0), (1.0, 0.0)] {
                let at = |d: f32, side: f32| (cx + dx * d - dy * side, cy + dy * d + dx * side);
                pen.line(&[(cx, cy), at(0.22, 0.0)]);
                pen.fill(&[at(0.36, 0.0), at(0.2, 0.12), at(0.2, -0.12)], c);
            }
        }
        Tool::Selection => {
            dashed_rect(pen, 0.14, 0.14, 0.86, 0.86);
            for (x, y) in [(0.14, 0.14), (0.86, 0.14), (0.86, 0.86), (0.14, 0.86)] {
                pen.rect_fill(x - 0.08, y - 0.08, x + 0.08, y + 0.08, 1, c);
            }
        }
        Tool::Arrow => {
            // Pointing up and to the right.
            pen.thick(&[(0.16, 0.84), (0.6, 0.4)], 1.2);
            pen.fill(&[(0.88, 0.12), (0.46, 0.22), (0.78, 0.54)], c);
        }
        Tool::Text => {
            // A "T" on a tinted card.
            pen.rect_fill(0.08, 0.08, 0.92, 0.92, r, pen.tint());
            pen.thick(&[(0.27, 0.27), (0.73, 0.27)], 1.15);
            pen.thick(&[(0.5, 0.27), (0.5, 0.75)], 1.15);
        }
        Tool::Callout => {
            // A tinted speech bubble with three dots, its tail at the bottom left.
            let tail = [(0.46, 0.7), (0.22, 0.92), (0.3, 0.7)];
            let pts = rounded(0.08, 0.1, 0.92, 0.7, 0.16, &tail);
            pen.duo((0.5, 0.42), &pts);
            for x in [0.32, 0.5, 0.68] {
                pen.circle_fill(x, 0.4, 0.055, c);
            }
        }
        Tool::Shape => {
            // A square and a circle overlapping it.
            pen.rect_duo(0.06, 0.06, 0.6, 0.6, r);
            pen.circle_duo(0.64, 0.64, 0.3);
        }
        Tool::Stamp => {
            // A sticker with a star, its corner peeling.
            let pts = [(0.1, 0.1), (0.9, 0.1), (0.9, 0.6), (0.6, 0.9), (0.1, 0.9)];
            pen.duo((0.45, 0.45), &pts);
            pen.fill(&[(0.9, 0.6), (0.6, 0.9), (0.62, 0.62)], c);
            solid_star(pen, 0.42, 0.44, 0.22, c);
        }
        Tool::Fill => {
            // A drop.
            let mut pts = vec![(0.5, 0.08)];
            pts.extend(arc(0.5, 0.62, 0.28, -30.0, 210.0, 24));
            pen.duo((0.5, 0.6), &pts);
            pen.line(&arc(0.5, 0.62, 0.16, 100.0, 160.0, 6));
        }
        Tool::Blur => {
            // A tinted card of soft pixels.
            pen.rect(0.08, 0.08, 0.92, 0.92, r);
            for (i, y) in [0.18, 0.4, 0.62].iter().enumerate() {
                for (j, x) in [0.18, 0.4, 0.62].iter().enumerate() {
                    let a = 0.9 - 0.35 * ((i + j) % 3) as f32;
                    pen.rect_fill(*x, *y, *x + 0.2, *y + 0.2, 1, c.gamma_multiply(a));
                }
            }
        }
        Tool::Step => {
            // A numbered list: a solid 1, then a tinted badge.
            pen.circle_fill(0.24, 0.28, 0.17, c);
            pen.with(pen_bg(c)).text(0.24, 0.28, "1", 0.26);
            pen.thick(&[(0.52, 0.28), (0.9, 0.28)], 1.1);
            pen.circle_duo(0.24, 0.74, 0.14);
            pen.thick(&[(0.52, 0.74), (0.8, 0.74)], 1.1);
        }
        Tool::Magnify => {
            pen.circle_duo(0.42, 0.42, 0.3);
            pen.thick(&[(0.64, 0.64), (0.88, 0.88)], 1.5);
            pen.line(&[(0.42, 0.3), (0.42, 0.54)]);
            pen.line(&[(0.3, 0.42), (0.54, 0.42)]);
        }
        Tool::Spotlight => {
            // A dimmed card with one bright spot.
            pen.rect_fill(0.08, 0.14, 0.92, 0.86, r, pen.tint());
            pen.rect(0.08, 0.14, 0.92, 0.86, r);
            pen.circle(0.5, 0.5, 0.2);
            sparkle(pen, 0.5, 0.5, 0.12);
        }
        Tool::Crop => {
            pen.rect_fill(0.28, 0.28, 0.72, 0.72, 0, pen.tint());
            pen.line(&[(0.28, 0.08), (0.28, 0.72), (0.92, 0.72)]);
            pen.line(&[(0.08, 0.28), (0.72, 0.28), (0.72, 0.92)]);
        }
        Tool::CutOut => {
            // Scissors: two tinted rings, the blades crossing above them.
            pen.thick(&[(0.38, 0.62), (0.7, 0.08)], 1.1);
            pen.thick(&[(0.62, 0.62), (0.3, 0.08)], 1.1);
            pen.circle_duo(0.27, 0.77, 0.14);
            pen.circle_duo(0.73, 0.77, 0.14);
            pen.circle_fill(0.5, 0.42, 0.05, c);
        }
        Tool::Pen => pencil(pen, 0.12, 0.88, 0.86, 0.14, 0.11),
        Tool::Highlight => {
            pen.thick(&[(0.1, 0.88), (0.56, 0.88)], 2.2);
            pencil(pen, 0.2, 0.72, 0.88, 0.1, 0.13);
        }
        Tool::Eraser => {
            // A tilted block, its working end solid.
            let pts = [(0.1, 0.6), (0.46, 0.22), (0.84, 0.56), (0.48, 0.92)];
            pen.fill(&pts, pen.tint());
            pen.fill(&[(0.1, 0.6), (0.29, 0.4), (0.67, 0.74), (0.48, 0.92)], c);
            pen.closed(&pts);
            pen.line(&[(0.62, 0.92), (0.92, 0.92)]);
        }
        Tool::Line => {
            pen.line(&[(0.27, 0.73), (0.73, 0.27)]);
            pen.circle_duo(0.2, 0.8, 0.1);
            pen.circle_duo(0.8, 0.2, 0.1);
        }
        Tool::MagicWand => {
            pen.thick(&[(0.12, 0.88), (0.56, 0.44)], 1.4);
            sparkle(pen, 0.74, 0.26, 0.22);
            sparkle(pen, 0.34, 0.2, 0.1);
            pen.circle_fill(0.84, 0.62, 0.05, c);
        }
        Tool::GrabText => {
            corners(pen, 0.08, 0.92, 0.2);
            pen.line(&[(0.3, 0.38), (0.7, 0.38)]);
            pen.line(&[(0.3, 0.52), (0.7, 0.52)]);
            pen.line(&[(0.3, 0.66), (0.56, 0.66)]);
        }
        Tool::Simplify => {
            pen.rect(0.1, 0.15, 0.9, 0.85, r);
            pen.rect_fill(0.2, 0.3, 0.55, 0.4, 1, c);
            pen.rect_fill(0.2, 0.5, 0.8, 0.58, 1, pen.tint());
            pen.rect_fill(0.2, 0.66, 0.7, 0.74, 1, pen.tint());
        }
        Tool::SmartMove => {
            dashed_rect(pen, 0.1, 0.1, 0.6, 0.6);
            pen.rect_duo(0.42, 0.42, 0.9, 0.9, r);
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
