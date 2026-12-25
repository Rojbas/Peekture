//! A capture and its file in the list of a dialog: a long path is cut in the
//! middle, whole on hover, instead of widening the dialog.

use egui::{Color32, Label, RichText, TextStyle, Ui};

/// The lines are no wider.
const WIDTH: f32 = 420.0;

/// `title`, and under it `path` followed by `after`.
pub fn show(ui: &mut Ui, title: &str, path: &str, after: &str) {
    ui.scope(|ui| {
        ui.set_max_width(WIDTH);
        ui.add(Label::new(RichText::new(title).strong()).truncate());
        let font = TextStyle::Body.resolve(ui.style());
        let painter = ui.painter().clone();
        let fits = |s: &str| {
            let line = painter.layout_no_wrap(s.to_owned(), font.clone(), Color32::WHITE);
            line.size().x <= WIDTH
        };
        let dim = ui.visuals().weak_text_color();
        let line = |s: String| Label::new(RichText::new(s).color(dim));
        match cut(path, |p| fits(&format!("{p}{after}"))) {
            None => ui.add(line(format!("{path}{after}"))),
            Some(short) => ui
                .add(line(format!("{short}{after}")).extend())
                .on_hover_text(path),
        };
    });
}

/// `path` with its middle left out so that it `fits`, or none when it does as
/// it is. More is kept of its end, which has the file's name.
fn cut(path: &str, fits: impl Fn(&str) -> bool) -> Option<String> {
    if fits(path) {
        return None;
    }
    let chars: Vec<char> = path.chars().collect();
    let keep = |n: usize| -> String {
        let head = n / 3;
        let tail = chars.len().saturating_sub(n - head);
        let (head, tail) = (chars.iter().take(head), chars.iter().skip(tail));
        head.chain(std::iter::once(&'…')).chain(tail).collect()
    };
    // The most characters that fit, between `fit` and `over`.
    let (mut fit, mut over) = (0, chars.len());
    while over - fit > 1 {
        let n = fit.midpoint(over);
        if fits(&keep(n)) {
            fit = n;
        } else {
            over = n;
        }
    }
    Some(keep(fit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_path_loses_its_middle() {
        let fits = |max: usize| move |s: &str| s.chars().count() <= max;
        assert_eq!(cut("C:/a/b.png", fits(10)), None);
        let long = "C:/Users/someone/Pictures/Ümläute/2026/shot.peekture";
        let short = cut(long, fits(24)).unwrap();
        assert_eq!(short, "C:/User…26/shot.peekture");
        assert_eq!(cut(long, fits(0)).unwrap(), "…");
        assert_eq!(cut("ab", fits(1)).unwrap(), "…");
    }
}
