//! Reading order for detected text (recursive XY-cut).
//!
//! Screenshots have columns (sidebars, panels, two-column layouts), so
//! sorting by y alone interleaves unrelated text. XY-cut splits a block at
//! its widest empty band — a horizontal gap between rows, or a vertical
//! gutter between columns — and recurses: top before bottom, left before
//! right. A block whose boxes all share one row (a menu bar, a toolbar) is
//! emitted as a single line, left to right.

use crate::TextLine;
use snapcraft_geom::Rect;

/// Vertical gutters narrower than this many line heights are word or item
/// spacing, not columns.
const MIN_COLUMN_GAP: f32 = 1.5;

pub fn reading_order(lines: Vec<TextLine>) -> Vec<TextLine> {
    let mut out = Vec::with_capacity(lines.len());
    cut(lines, &mut out, 0);
    out
}

fn cut(mut items: Vec<TextLine>, out: &mut Vec<TextLine>, depth: u32) {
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
            cut(first, out, depth + 1);
            cut(second, out, depth + 1);
        }
        _ => {
            // Overlapping boxes, no clean cut: fall back to rows by y, then x.
            items.sort_by(|a, b| {
                a.rect
                    .min
                    .y
                    .total_cmp(&b.rect.min.y)
                    .then(a.rect.min.x.total_cmp(&b.rect.min.x))
            });
            out.extend(items);
        }
    }
}

/// True if one horizontal line crosses every box.
fn one_row(items: &[TextLine]) -> bool {
    let top = items.iter().map(|l| l.rect.min.y).fold(f32::MIN, f32::max);
    let bottom = items.iter().map(|l| l.rect.max.y).fold(f32::MAX, f32::min);
    top < bottom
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
