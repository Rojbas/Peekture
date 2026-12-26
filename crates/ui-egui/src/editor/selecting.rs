//! The Selection tool on the canvas and in the side panel: its shapes, how
//! each is drawn, and what it leaves behind.

use super::canvas::{Xf, square_from};
use super::canvas_keys::CanvasKeys;
use super::{Drag, Editor, align, props};
use crate::icons::Icon;
use crate::theme::{self, Palette};
use egui::{
    Color32, Key, Modifiers, Painter, Pos2, RichText, Sense, Shape, Stroke, StrokeKind, Ui, pos2,
    vec2,
};
use peekture_doc::{Pt, Rect, RgbaImage};
use peekture_engine::Mark;
use peekture_engine::edges::snap_box;
use peekture_engine::lift::{self, LiftFill, LiftShape, MAX_POINTS, SelectShape, SelectionOptions};
use std::sync::Arc;

/// Screen distance (points) from its first corner within which a click closes
/// a polygon, and from the last one within which it is the same click again.
const CLOSE: f32 = 8.0;
const AGAIN: f32 = 4.0;

#[derive(Default)]
pub struct Selecting {
    /// From the settings each frame; what the panel changes goes back there.
    options: SelectionOptions,
    /// The corners of the polygon being drawn. Undo takes back the last one;
    /// any other command, another tool or another capture drops them (`an_unfinished_polygon_is_dropped`).
    polygon: Vec<Pt>,
    /// The selection made last, to make it again with another fill.
    last: Option<Last>,
}

#[derive(Clone)]
struct Last {
    tab: u64,
    /// The history right after it: nothing was changed since.
    mark: Mark,
    piece: u64,
    shape: LiftShape,
}

impl Selecting {
    pub fn options(&self) -> SelectionOptions {
        self.options
    }

    pub fn set_options(&mut self, options: SelectionOptions) {
        self.options = options;
        if options.shape != SelectShape::Polygon {
            self.drop_polygon();
        }
    }

    pub fn drop_polygon(&mut self) {
        self.polygon.clear();
    }

    /// Take back the last corner; false when no polygon is open.
    pub fn take_back(&mut self) -> bool {
        self.polygon.pop().is_some()
    }

    pub fn polygon_open(&self) -> bool {
        !self.polygon.is_empty()
    }
}

// ------------------------------------------------------------------ canvas

/// A press on the image with the Selection tool, on nothing that is picked.
pub fn press(ed: &mut Editor, p: Pt) {
    ed.clear_selection();
    let ellipse = ed.selecting.options.shape == SelectShape::Ellipse;
    let boxed = ellipse || ed.selecting.options.shape == SelectShape::Rectangle;
    let seen = (boxed && ed.selecting.options.snap)
        .then(|| seen(ed))
        .flatten();
    match ed.selecting.options.shape {
        SelectShape::Rectangle | SelectShape::Ellipse => {
            ed.drag = Drag::Select {
                start: p,
                area: Rect::new(p, p),
                ellipse,
                seen,
            };
        }
        SelectShape::Lasso => ed.drag = Drag::Lasso { points: vec![p] },
        SelectShape::Polygon => ed.selecting.polygon = vec![p],
    }
}

/// The image as it shows: not an edge that a redaction hides. Drawn once, at
/// the press; without memory for that, nothing snaps.
fn seen(ed: &mut Editor) -> Option<Arc<RgbaImage>> {
    let plain = ed.doc()?.objects.is_empty();
    (plain || ed.room_for(2 * ed.image_bytes())).then_some(())?;
    ed.doc().map(lift::seen)
}

/// A press while a polygon is open is its next corner, whatever is under it;
/// on the first one, or on the last one again (a double-click), it closes
/// the shape. False when none is open.
pub fn polygon_press(ed: &mut Editor, p: Pt, scale: f32) -> bool {
    let points = &mut ed.selecting.polygon;
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return false;
    };
    let on = |q: &Pt, near: f32| p.distance(*q) * scale <= near;
    let closes = points.len() >= 3 && on(first, CLOSE);
    if closes || on(last, AGAIN) {
        close_polygon(ed);
    } else if points.len() < MAX_POINTS {
        points.push(p);
    } else {
        ed.set_status("The shape cannot have more corners: press Enter to close it");
    }
    true
}

/// Lift what the polygon holds; with fewer than three corners it stays open.
/// So it does when memory is short.
fn close_polygon(ed: &mut Editor) {
    if ed.selecting.polygon.len() < 3 {
        return;
    }
    let shape = LiftShape::Polygon(ed.selecting.polygon.clone());
    if finish(ed, shape) {
        ed.selecting.drop_polygon();
    }
}

/// The keys of an open polygon: Enter closes it, Backspace takes back its
/// last corner, Escape drops it. True when one of them was pressed.
pub fn keys(ed: &mut Editor, keys: &CanvasKeys) -> bool {
    if !ed.selecting.polygon_open() || !matches!(ed.drag, Drag::None) {
        return false;
    }
    let mut used = false;
    for key in &keys.pressed {
        match key {
            Key::Escape => ed.selecting.drop_polygon(),
            Key::Enter => close_polygon(ed),
            Key::Backspace => {
                ed.selecting.take_back();
            }
            _ => continue,
        }
        used = true;
    }
    used
}

/// The pointer at `p` with the button held: the box or the freehand line
/// follows. `snap` is how far (document px) an edge attracts, 0 with Alt.
pub fn drag(ed: &mut Editor, p: Pt, mods: Modifiers, snap: f32, scale: f32) {
    let snaps = ed.selecting.options.snap && !mods.shift && !mods.command;
    let mut others = Vec::new();
    if snaps && let Some(d) = ed.doc() {
        others.extend(d.objects.iter().filter_map(align::outline));
    }
    match &mut ed.drag {
        Drag::Select {
            start,
            area,
            ellipse,
            seen,
        } => {
            // As for a shape drawn: Shift keeps the sides equal, Ctrl grows
            // the box from its centre.
            let q = if mods.shift {
                square_from(*start, p)
            } else {
                p
            };
            let from = if mods.command {
                *start * 2.0 - q
            } else {
                *start
            };
            *area = Rect::from_points(from, q);
            if let (true, Some(seen)) = (snaps, seen) {
                *area = snap_box(seen, &others, *area, snap, *ellipse);
            }
            if *ellipse {
                let whole = |p: Pt| Pt::new(p.x.round(), p.y.round());
                *area = Rect::new(whole(area.min), whole(area.max));
            }
        }
        Drag::Lasso { points } => {
            // A point per pixel on screen is all a hand draws.
            if points.last().is_none_or(|l| l.distance(p) * scale >= 1.0) {
                points.push(p);
            }
            if points.len() >= MAX_POINTS {
                // Every other one: a coarser line, but all of it.
                let mut i = 0;
                points.retain(|_| {
                    i += 1;
                    i % 2 == 1
                });
            }
        }
        _ => {}
    }
}

/// The button was let go: lift what was drawn. A click selects nothing.
pub fn release(ed: &mut Editor, drag: Drag) {
    let shape = match drag {
        Drag::Select { area, ellipse, .. } if ellipse => LiftShape::Ellipse(area),
        Drag::Select { area, .. } => LiftShape::Rect(area),
        Drag::Lasso { points } => LiftShape::Polygon(points),
        _ => return,
    };
    let area = match &shape {
        LiftShape::Rect(r) | LiftShape::Ellipse(r) => *r,
        LiftShape::Polygon(p) => {
            let boxes = p.iter().map(|p| Rect::new(*p, *p));
            boxes.reduce(|a, b| a.union(&b)).unwrap_or_default()
        }
    };
    if area.width() >= 2.0 && area.height() >= 2.0 {
        finish(ed, shape);
    }
}

fn room(ed: &mut Editor, shape: &LiftShape) -> bool {
    let need = lift::room(ed.image_bytes(), shape, ed.selecting.options.fill);
    ed.room_for(need)
}

/// Lift `shape` and select the piece. False when memory is short.
fn finish(ed: &mut Editor, shape: LiftShape) -> bool {
    if !room(ed, &shape) {
        return false;
    }
    let fill = ed.selecting.options.fill;
    let mut piece = None;
    ed.edit("Selection", |d| piece = lift::lift(d, &shape, fill));
    if piece.is_none() {
        ed.set_status("The shape holds no whole pixel of the image");
    }
    ed.extra.clear();
    ed.selected = piece;
    ed.selecting.last = piece.zip(ed.tab()).map(|(piece, t)| Last {
        tab: t.id,
        mark: t.history.mark(),
        piece,
        shape,
    });
    true
}

/// The fill was changed with a piece just lifted: people draw first and look
/// at the panel then. It is lifted again with the new one, still one undo
/// step (`the_fill_changes_for_the_piece_just_lifted`).
fn refill(ed: &mut Editor) {
    let Some(last) = ed.selecting.last.clone() else {
        return;
    };
    let untouched = ed
        .tab()
        .is_some_and(|t| t.id == last.tab && t.history.mark() == last.mark);
    if untouched && ed.selection() == [last.piece] && room(ed, &last.shape) {
        ed.undo();
        // Refused, for want of memory, or first asked about: the piece is
        // still there, and lifting again would take another out of the hole
        // (`the_fill_stays_when_undo_is_refused`).
        if ed.tab().is_some_and(|t| t.history.mark() != last.mark) {
            finish(ed, last.shape);
        } else {
            ed.pending_slow = None;
            ed.set_status("Too little memory to fill it anew: the next selection is filled so");
        }
    }
}

/// The outline of the shape being drawn.
pub fn draw(painter: &Painter, ed: &Editor, xf: Xf, pal: &Palette) {
    let line = |points: &[Pos2]| dashed_line(painter, points, Color32::WHITE, Color32::BLACK);
    match &ed.drag {
        Drag::Select { area, ellipse, .. } => {
            let r = xf.rect_to_screen(*area);
            let mut points = if *ellipse {
                let n = (r.width().max(r.height()) as usize).clamp(32, 512);
                let round = lift::ellipse(*area, n);
                round.into_iter().map(|p| xf.to_screen(p)).collect()
            } else {
                vec![r.min, r.right_top(), r.max, r.left_bottom()]
            };
            points.extend(points.first().copied());
            line(&points);
        }
        Drag::Lasso { points } => {
            let ends = points.iter().chain(points.first());
            line(&ends.map(|p| xf.to_screen(*p)).collect::<Vec<_>>());
        }
        Drag::None if ed.selecting.polygon_open() => {
            let polygon = &ed.selecting.polygon;
            let mut points: Vec<Pos2> = polygon.iter().map(|p| xf.to_screen(*p)).collect();
            let corners = points.clone();
            let pointer = painter.ctx().pointer_hover_pos();
            let pointer = pointer.filter(|p| painter.clip_rect().contains(*p));
            let closes = corners.len() >= 3
                && (corners.first().zip(pointer)).is_some_and(|(a, b)| a.distance(b) <= CLOSE);
            points.extend(if closes {
                corners.first().copied()
            } else {
                pointer
            });
            line(&points);
            for (i, c) in corners.into_iter().enumerate() {
                let (r, fill) = match (i, closes) {
                    (0, true) => (5.5, pal.accent),
                    (0, false) => (4.0, Color32::WHITE),
                    _ => (2.5, Color32::WHITE),
                };
                painter.circle(c, r, fill, Stroke::new(1.0, pal.accent));
            }
        }
        _ => {}
    }
}

/// `points` joined by a line of `b` with dashes of `a` that run on round the
/// corners. Only the dashes on screen are drawn: zoomed in, there are
/// millions (`only_the_dashes_on_screen_are_drawn`).
fn dashed_line(painter: &Painter, points: &[Pos2], a: Color32, b: Color32) {
    moving_dashes(painter, points, 1.0, 0.0, a, b);
}

/// The same in a line `width` wide, the dashes moved on by `by`.
pub(super) fn moving_dashes(
    painter: &Painter,
    points: &[Pos2],
    width: f32,
    by: f64,
    a: Color32,
    b: Color32,
) {
    painter.add(Shape::line(points.to_vec(), Stroke::new(width, b)));
    let seen = painter.clip_rect().expand(2.0);
    painter.extend(dashes(seen, points, by).map(|s| {
        let stroke = Stroke::new(width, a);
        Shape::LineSegment { points: s, stroke }
    }));
}

/// A dash and the gap after it.
pub(super) const PERIOD: f64 = 9.0;

fn dashes(seen: egui::Rect, points: &[Pos2], by: f64) -> impl Iterator<Item = [Pos2; 2]> {
    const DASH: f64 = 5.0;
    let mut before = -by;
    let sides = points.iter().zip(points.iter().skip(1));
    sides.flat_map(move |(p, q)| {
        let long = f64::from((*q - *p).length());
        let start = before;
        if !(long.is_finite() && long > 0.0) {
            return Vec::new();
        }
        before += long;
        if !seen.intersects(egui::Rect::from_two_pos(*p, *q)) {
            return Vec::new();
        }
        let way = (*q - *p) / long as f32;
        let at = |c: Pos2| f64::from((c - *p).dot(way));
        let ends = [
            seen.left_top(),
            seen.right_top(),
            seen.left_bottom(),
            seen.right_bottom(),
        ]
        .map(at);
        let from = ends.iter().copied().fold(long, f64::min).max(0.0);
        let to = ends.iter().copied().fold(0.0, f64::max).min(long);
        let mut out = Vec::new();
        let mut dash = ((start + from) / PERIOD).floor() * PERIOD - start;
        while dash < to {
            let (a, b) = (dash.max(from), (dash + DASH).min(to));
            if a < b {
                out.push([*p + way * a as f32, *p + way * b as f32]);
            }
            dash += PERIOD;
        }
        out
    })
}

// ------------------------------------------------------------------- panel

/// The tool's properties, with nothing selected.
pub fn panel(ui: &mut Ui, ed: &mut Editor) {
    options_ui(ui, ed);
    props::group_separator(ui);
    let how = if ed.selecting.options.shape == SelectShape::Polygon {
        "Click the corners of an area, then double-click, press Enter or click the first corner to close it. Backspace takes back a corner, Esc drops the shape."
    } else {
        "Drag to select part of the image."
    };
    ui.label(how);
    ui.label("The selection becomes a movable layer; press Delete to remove it, Ctrl+C to copy.");
}

/// The shapes, Snap to object and Background fill.
pub fn options_ui(ui: &mut Ui, ed: &mut Editor) {
    let mut o = ed.selecting.options;
    ui.add_space(4.0);
    props::tile_row(ui, |ui| {
        for shape in SelectShape::ALL {
            if shape_tile(ui, shape, o.shape == shape).clicked() {
                o.shape = shape;
            }
        }
    });
    props::group_separator(ui);
    let boxed = matches!(o.shape, SelectShape::Rectangle | SelectShape::Ellipse);
    ui.add_enabled(
        boxed,
        theme::Checkbox::new(&mut o.snap, "Snap to object"),
    )
    .on_hover_text(
        "The edges of the box go to the edges of buttons, pictures and windows near them. Hold Alt to place them freely.",
    )
    .on_disabled_hover_text("Only a rectangle or an ellipse snaps");
    props::group_separator(ui);
    ui.label("Background fill");
    let was = o.fill;
    ui.horizontal(|ui| {
        let mut auto = o.fill == LiftFill::AutoFill;
        let pal = Palette::get(ui.ctx());
        let side = |ui: &mut Ui, text: &str, on: bool| {
            let color = if on { pal.text } else { pal.text_dim };
            let label = egui::Label::new(RichText::new(text).color(color));
            // The mouse may click the words too; Tab stops at the switch only.
            ui.add(label.selectable(false).sense(Sense::CLICK))
        };
        if (side(ui, "Transparent", !auto))
            .on_hover_text("Nothing is left where the selection was (the canvas color, if one is set in Effects)")
            .clicked()
        {
            auto = false;
        }
        let switch = theme::toggle_switch(ui, &mut auto, true);
        crate::dropdown::focus_mark(ui, switch.rect.expand(2.0), &switch);
        // The switch has no name of its own.
        let kind = egui::WidgetType::Checkbox;
        switch.widget_info(|| {
            egui::WidgetInfo::selected(kind, true, auto, "Background fill: Auto Fill")
        });
        if (side(ui, "Auto Fill", auto))
            .on_hover_text("What is around the selection is continued where it was")
            .clicked()
        {
            auto = true;
        }
        o.fill = if auto {
            LiftFill::AutoFill
        } else {
            LiftFill::Transparent
        };
    });
    ed.selecting.set_options(o);
    if o.fill != was {
        refill(ed);
    }
}

/// A tile with a shape's dashed outline; the chosen one has an accent edge.
fn shape_tile(ui: &mut Ui, shape: SelectShape, chosen: bool) -> egui::Response {
    let pal = Palette::get(ui.ctx());
    let (r, resp) = ui.allocate_exact_size(props::TILE, Sense::click());
    let kind = egui::WidgetType::RadioButton;
    resp.widget_info(|| egui::WidgetInfo::selected(kind, true, chosen, shape.name()));
    let back = if chosen {
        pal.accent_soft
    } else if resp.hovered() {
        pal.hover
    } else {
        props::tile_bg(ui)
    };
    props::tile_shadow(ui, r);
    let p = ui.painter();
    p.rect_filled(r, 4, back);
    let edge = if chosen {
        Stroke::new(1.5, pal.accent)
    } else {
        Stroke::new(1.0, pal.border)
    };
    p.rect_stroke(r, 4, edge, StrokeKind::Inside);
    crate::dropdown::focus_mark(ui, r, &resp);
    let at = egui::Rect::from_center_size(
        pos2(r.center().x.round(), r.center().y.round()),
        vec2(28.0, 28.0),
    );
    crate::icons::paint(p, at, Icon::Select(shape), pal.text);
    let how = match shape {
        SelectShape::Rectangle => "Rectangle (Shift: square, Ctrl: from its center)",
        SelectShape::Ellipse => "Ellipse (Shift: circle, Ctrl: from its center)",
        SelectShape::Polygon => "Polygon: click its corners",
        SelectShape::Lasso => "Freehand: draw round it",
    };
    resp.on_hover_text(how)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect as ERect, pos2};

    #[test]
    fn only_the_dashes_on_screen_are_drawn() {
        let seen = ERect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 600.0));
        let far = [pos2(-4e6, 300.0), pos2(4e6, 300.0), pos2(4e6, 5e6)];
        let n = dashes(seen, &far, 0.0).count();
        assert!((90..=105).contains(&n), "{n}");
        assert_eq!(dashes(seen, &[pos2(9.0, 9.0)], 0.0).count(), 0);
        let odd = [pos2(f32::NAN, 0.0), pos2(5.0, 5.0), pos2(5.0, 5.0)];
        assert_eq!(dashes(seen, &odd, 0.0).count(), 0);
    }

    /// A freehand line drawn for minutes gets coarser, but keeps its start and
    /// its end.
    #[test]
    fn a_long_freehand_line_keeps_its_ends() {
        let mut ed = Editor {
            drag: Drag::Lasso {
                points: vec![Pt::new(0.0, 0.0)],
            },
            ..Editor::default()
        };
        let far = 3 * MAX_POINTS;
        // Moved on by two points; what leaves at the end comes in at the start.
        let mut moved = dashes(seen, &line[..=18], 2.0).map(|[a, b]| (a.x, b.x));
        assert_eq!(moved.next().map(|(a, _)| a), Some(2.0));
        for i in 1..=far {
            drag(&mut ed, Pt::new(i as f32, 0.0), Modifiers::NONE, 0.0, 1.0);
        }
        let Drag::Lasso { points } = &ed.drag else {
            panic!("no freehand line");
        };
        assert!(points.len() < MAX_POINTS, "{}", points.len());
        assert_eq!(points[0].x, 0.0);
        assert_eq!(points[points.len() - 1].x, far as f32);
    }

    /// Short pieces, as of a freehand line, make dashes and gaps, not one
    /// unbroken line.
    #[test]
    fn dashes_run_on_round_the_corners() {
        let seen = ERect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 600.0));
        let line: Vec<Pos2> = (0..=90).map(|i| pos2(i as f32, 10.0)).collect();
        let drawn: f32 = dashes(seen, &line, 0.0).map(|[a, b]| b.distance(a)).sum();
        assert!((drawn - 50.0).abs() < 0.1, "{drawn}");
    }
}
