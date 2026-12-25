//! Reading order for detected text (recursive XY-cut).
//!
//! Screenshots have columns (sidebars, panels, two-column layouts), so
//! sorting by y alone interleaves unrelated text. XY-cut splits a block at
//! its widest empty band — a horizontal gap between rows, or a vertical
//! gutter between columns — and recurses: top before bottom, left before
//! right. A block whose boxes all share one row (a menu bar, a toolbar) is
//! emitted as a single line, left to right. The boxes have some room around
//! their text, so those of two close lines may overlap: that alone puts them
//! on no row together (`same_row`).

use crate::TextLine;
use peekture_geom::Rect;

/// Vertical gutters narrower than this many line heights are word or item
/// spacing, not columns.
const MIN_COLUMN_GAP: f32 = 1.5;

pub fn reading_order(lines: Vec<TextLine>) -> Vec<TextLine> {
    let mut out = Vec::with_capacity(lines.len());
    cut(lines, &mut out, 0);
    out
}

fn cut(items: Vec<TextLine>, out: &mut Vec<TextLine>, depth: u32) {
    if items.len() <= 1 {
        out.extend(items);
        return;
    }
    if one_row(&items) {
        out.push(merge_row(items));
        return;
    }
    let line_h = median_height(&items);
    let y_gap = widest_gap(&items, |r| (r.min.y, r.max.y)).filter(|g| g.1 > 0.0);
    let x_gap =
        widest_gap(&items, |r| (r.min.x, r.max.x)).filter(|g| g.1 >= MIN_COLUMN_GAP * line_h);
    let split = match (y_gap, x_gap) {
        (Some(y), Some(x)) if x.1 > y.1 => Some((x.0, true)),
        (Some(y), _) => Some((y.0, false)),
        (None, Some(x)) => Some((x.0, true)),
        (None, None) => None,
    };
    match split {
        Some((at, vertical)) if depth < 64 => {
            let (first, second): (Vec<_>, Vec<_>) = items.into_iter().partition(|l| {
                let c = l.rect.center();
                if vertical { c.x < at } else { c.y < at }
            });
            // An indented line over one that is not has no column of its own.
            let (first, second) = if vertical && is_above(&second, &first) {
                (second, first)
            } else {
                (first, second)
            };
            cut(first, out, depth + 1);
            cut(second, out, depth + 1);
        }
        // Overlapping boxes, no clean cut: lines close to each other.
        _ => out.extend(rows(items).into_iter().map(merge_row)),
    }
}

/// Whether two boxes side by side are on one row: the middle of one is level
/// with some of the other. A small label beside a big value is, and so is the
/// next word of a skewed line; the line below is not, however close.
fn same_row(a: &Rect, b: &Rect) -> bool {
    (a.min.y..=a.max.y).contains(&b.center().y) || (b.min.y..=b.max.y).contains(&a.center().y)
}

/// True if one horizontal line crosses every box, and each is on the row of
/// the one before it.
fn one_row(items: &[TextLine]) -> bool {
    let top = items.iter().map(|l| l.rect.min.y).fold(f32::MIN, f32::max);
    let bottom = items.iter().map(|l| l.rect.max.y).fold(f32::MAX, f32::min);
    let mut by_x: Vec<&Rect> = items.iter().map(|l| &l.rect).collect();
    by_x.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
    top < bottom
        && by_x
            .windows(2)
            .all(|w| matches!(w, [a, b] if same_row(a, b)))
}

/// The rows `items` are on, from the top. Each box goes on the row whose last
/// one is most level with it, so a skewed row stays together.
fn rows(mut items: Vec<TextLine>) -> Vec<Vec<TextLine>> {
    items.sort_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x));
    let mut rows: Vec<(Rect, Vec<TextLine>)> = Vec::new();
    for item in items {
        let off = |last: &Rect| (last.center().y - item.rect.center().y).abs();
        let row = rows
            .iter_mut()
            .filter(|(last, _)| same_row(last, &item.rect))
            .min_by(|(a, _), (b, _)| off(a).total_cmp(&off(b)));
        match row {
            Some((last, row)) => {
                *last = item.rect;
                row.push(item);
            }
            None => rows.push((item.rect, vec![item])),
        }
    }
    let top = |row: &[TextLine]| row.first().map_or(0.0, |l| l.rect.center().y);
    rows.sort_by(|(_, a), (_, b)| top(a).total_cmp(&top(b)));
    rows.into_iter().map(|(_, row)| row).collect()
}

/// Whether all of `a` is higher than all of `b`, with no row in common.
fn is_above(a: &[TextLine], b: &[TextLine]) -> bool {
    let most = |v: &[TextLine], f: fn(&Rect) -> f32| v.iter().map(|l| f(&l.rect)).reduce(f32::max);
    let least = |v: &[TextLine], f: fn(&Rect) -> f32| v.iter().map(|l| f(&l.rect)).reduce(f32::min);
    most(a, |r| r.center().y) < least(b, |r| r.min.y)
        && most(a, |r| r.max.y) < least(b, |r| r.center().y)
}

fn merge_row(mut items: Vec<TextLine>) -> TextLine {
    items.sort_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x));
    let rect = items
        .iter()
        .map(|l| l.rect)
        .reduce(|a, b| a.union(&b))
        .unwrap_or_default();
    TextLine {
        text: items
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        rect,
        words: items.into_iter().flat_map(|l| l.words).collect(),
    }
}

fn median_height(items: &[TextLine]) -> f32 {
    let mut h: Vec<f32> = items.iter().map(|l| l.rect.height()).collect();
    h.sort_by(f32::total_cmp);
    h.get(h.len() / 2).map_or(1.0, |m| m.max(1.0))
}

/// Widest empty interval between the boxes' projections on one axis:
/// returns (cut position, gap size).
fn widest_gap(items: &[TextLine], span: impl Fn(&Rect) -> (f32, f32)) -> Option<(f32, f32)> {
    let mut spans: Vec<(f32, f32)> = items.iter().map(|l| span(&l.rect)).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut best: Option<(f32, f32)> = None;
    let mut reach = spans.first()?.1;
    for &(start, end) in spans.iter().skip(1) {
        if start > reach {
            let gap = start - reach;
            if best.is_none_or(|b| gap > b.1) {
                best = Some(((start + reach) / 2.0, gap));
            }
        }
        reach = reach.max(end);
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(text: &str, x: f32, y: f32, w: f32) -> TextLine {
        TextLine {
            text: text.into(),
            rect: Rect::from_xywh(x, y, w, 16.0),
            words: Vec::new(),
        }
    }

    fn texts(lines: Vec<TextLine>) -> Vec<String> {
        reading_order(lines).into_iter().map(|l| l.text).collect()
    }

    #[test]
    fn menu_bar_becomes_one_line() {
        let got = texts(vec![
            l("Bearbeiten", 70.0, 10.0, 70.0),
            l("Datei", 12.0, 10.0, 40.0),
            l("Hilfe", 310.0, 10.0, 40.0),
        ]);
        assert_eq!(got, ["Datei Bearbeiten Hilfe"]);
    }

    /// `l` with the height `h`.
    fn tall(text: &str, x: f32, y: f32, w: f32, h: f32) -> TextLine {
        TextLine {
            rect: Rect::from_xywh(x, y, w, h),
            ..l(text, x, y, w)
        }
    }

    /// The boxes of two close lines overlap a little: they were joined to one
    /// line, the lower one first if it starts further left.
    #[test]
    fn close_lines_stay_apart() {
        for x in [0.0, 10.0, 20.0] {
            for pitch in [9.0, 12.0, 15.5, 17.0, 24.0] {
                let got = texts(vec![
                    l("under it", x, 10.0 + pitch, 90.0),
                    l("a line", 10.0, 10.0, 80.0),
                ]);
                assert_eq!(got, ["a line", "under it"], "{x} {pitch}");
            }
        }
        // More of them, each with more than one box, and one a little higher.
        let got = texts(vec![
            l("c", 40.0, 39.0, 60.0),
            l("•", 10.0, 38.0, 12.0),
            l("b", 40.0, 24.0, 60.0),
            l("•", 10.0, 24.0, 12.0),
            l("a", 40.0, 9.0, 60.0),
            l("•", 10.0, 10.0, 12.0),
        ]);
        assert_eq!(got, ["• a", "• b", "• c"]);
    }

    /// The end of the upper line is as low as the beginning of the lower one.
    #[test]
    fn close_skewed_lines_stay_apart() {
        let got = texts(vec![
            l("under", 10.0, 22.0, 45.0),
            l("over", 12.0, 10.0, 45.0),
            // Nearly as level with "under" as with "over".
            l("over", 60.0, 15.0, 45.0),
            l("under", 62.0, 27.0, 45.0),
            l("over", 110.0, 20.0, 45.0),
            l("under", 112.0, 32.0, 45.0),
        ]);
        assert_eq!(got, ["over over over", "under under under"]);
    }

    #[test]
    fn close_lines_of_two_columns_are_read_by_column() {
        let got = texts(vec![
            l("right 1", 200.0, 10.0, 80.0),
            l("left 1", 10.0, 10.0, 80.0),
            l("right 2", 200.0, 24.0, 80.0),
            l("left 2", 10.0, 24.0, 80.0),
        ]);
        assert_eq!(got, ["left 1", "left 2", "right 1", "right 2"]);
    }

    #[test]
    fn unlike_boxes_side_by_side_are_one_row() {
        // A small label beside a big value: on its baseline, above it, below.
        for y in [30.0, 6.0, 38.0] {
            let got = texts(vec![
                tall("42 %", 60.0, 10.0, 90.0, 40.0),
                tall("CPU", 10.0, y, 40.0, 14.0),
            ]);
            assert_eq!(got, ["CPU 42 %"], "{y}");
        }
        // A superscript.
        let got = texts(vec![
            tall("2", 62.0, 6.0, 8.0, 10.0),
            l("E = mc", 10.0, 10.0, 50.0),
        ]);
        assert_eq!(got, ["E = mc 2"]);
        // A skewed row, whose ends are hardly level.
        let got = texts(vec![
            l("d", 160.0, 19.0, 40.0),
            l("c", 110.0, 16.0, 40.0),
            l("b", 60.0, 13.0, 40.0),
            l("a", 10.0, 10.0, 40.0),
        ]);
        assert_eq!(got, ["a b c d"]);
    }

    /// The end of a block of code: the space before the upper line is no
    /// column.
    #[test]
    fn an_indented_line_is_read_before_the_one_under_it() {
        for pitch in [14.0, 20.0] {
            let got = texts(vec![
                l("}", 10.0, 10.0 + pitch, 8.0),
                l("return x;", 90.0, 10.0, 80.0),
            ]);
            assert_eq!(got, ["return x;", "}"], "{pitch}");
        }
    }

    #[test]
    fn sidebar_and_columns_are_read_separately() {
        // Layout of a typical app window.
        let got = texts(vec![
            l("Datei", 12.0, 10.0, 40.0),
            l("Bearbeiten", 70.0, 10.0, 70.0),
            l("Übersicht", 24.0, 70.0, 80.0),
            l("Willkommen zurück", 340.0, 80.0, 300.0),
            l("Nachrichten", 24.0, 110.0, 90.0),
            l("Hier ist eine Zusammenfassung", 340.0, 130.0, 500.0),
            l("Offene Aufgaben", 340.0, 200.0, 150.0),
            l("Letzte Dateien", 1100.0, 200.0, 140.0),
            l("Aufgabe eins", 360.0, 240.0, 200.0),
            l("Datei.pptx", 1120.0, 240.0, 120.0),
            l("Status: fertig", 340.0, 1050.0, 200.0),
        ]);
        assert_eq!(
            got,
            [
                "Datei Bearbeiten",
                "Übersicht",
                "Nachrichten",
                "Willkommen zurück",
                "Hier ist eine Zusammenfassung",
                "Offene Aufgaben",
                "Aufgabe eins",
                "Letzte Dateien",
                "Datei.pptx",
                "Status: fertig",
            ]
        );
    }

    #[test]
    fn single_column_is_top_to_bottom() {
        let got = texts(vec![
            l("drei", 10.0, 100.0, 50.0),
            l("eins", 10.0, 10.0, 50.0),
            l("zwei", 10.0, 50.0, 50.0),
        ]);
        assert_eq!(got, ["eins", "zwei", "drei"]);
    }

    #[test]
    fn empty_and_single() {
        assert!(reading_order(Vec::new()).is_empty());
        assert_eq!(texts(vec![l("a", 0.0, 0.0, 10.0)]), ["a"]);
    }
}
