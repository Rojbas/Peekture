//! What Smart Redact found, in the side panel: a switch for each kind, the type
//! and the colour of all the redactions, own words, Remove and Done. It is
//! there from the click on, its controls disabled while the text is read
//! ([`show_reading`]).
//!
//! Everything found is redacted when the panel opens. All that is done in it is
//! one undo step: each change takes that step back and makes it anew. This only
//! works while nothing else has changed the capture, so any other edit, undo or
//! redo ends the panel, and leaves the redactions as they are
//! ([`end_if_changed`]).

use crate::dropdown::{dropdown, focus_mark};
use crate::editor::{Drag, Editor, color_picker, props};
use crate::ocr_ui::Read;
use crate::theme::{self, Palette};
use egui::{Key, Modifiers, RichText, Ui, vec2};
use peekture_doc::{BlurMode, Color, ObjectKind, Rect, Style};
use peekture_engine::{Mark, Tool};
use peekture_ocr::{MatchKind, RedactOptions, Redaction, cover};

/// The rows, by name; the custom text last.
const ROWS: [(MatchKind, &str); 7] = [
    (MatchKind::Card, "Credit card numbers"),
    (MatchKind::Email, "Email addresses"),
    (MatchKind::Ip, "IP addresses"),
    (MatchKind::Phone, "Phone numbers"),
    (MatchKind::Address, "Postal addresses"),
    (MatchKind::Url, "URLs"),
    (MatchKind::Keyword, "Custom text"),
];

const TYPES: [(BlurMode, &str); 3] = [
    (BlurMode::Solid, "Solid"),
    (BlurMode::Gaussian, "Blur"),
    (BlurMode::Pixelate, "Pixelate"),
];

const HELP: &str = "Everything found is redacted at once. Switch a kind off to leave it readable, and on again to redact it. A word that belongs to two kinds stays redacted while one of them is on. Your own words are redacted as you type them. Text recognition can miss something: look the image over before you share it.";

/// Longest custom text, in bytes: its words are looked for on the UI thread.
pub(crate) const MAX_WORDS: usize = 10_000;

#[derive(Clone, PartialEq)]
struct Row {
    kind: MatchKind,
    name: &'static str,
    count: usize,
    on: bool,
}

/// A Smart Redact the user has not finished choosing from.
pub(crate) struct Review {
    /// The capture's [`crate::editor::Tab::id`].
    tab: u64,
    /// The tool then: picking another one ends the panel, which is in the
    /// place of its properties. Not the Blur tool, which a click on a
    /// redaction picks.
    tool: Tool,
    /// The history before the step of this panel, and as this panel left it.
    before: Mark,
    now: Mark,
    /// The redactions in the document, by object id.
    ids: Vec<u64>,
    /// The text of the capture: own words are looked for in it again.
    read: Read,
    /// Boxes in the document, with the margin round the text.
    found: Vec<Redaction>,
    rows: Vec<Row>,
    style: Style,
    /// The custom text.
    words: String,
}

impl Review {
    /// How many of the items found are redacted.
    pub fn redacted(&self) -> usize {
        self.rows.iter().filter(|r| r.on).map(|r| r.count).sum()
    }

    /// Redacts what is switched on, in place of what this panel redacted
    /// before: one undo step, or none where nothing is left. The capture shown
    /// must be this one's, unchanged since. False when the step also made the
    /// canvas larger, round an object that was over its edge already: the boxes
    /// are elsewhere now, and the panel must end
    /// (`no_panel_where_the_canvas_grew`).
    fn apply(&mut self, ed: &mut Editor) -> bool {
        let ids = std::mem::take(&mut self.ids);
        if ids.iter().any(|id| ed.is_selected(*id)) {
            ed.clear_selection();
        }
        let Some(t) = ed.active.and_then(|i| ed.tabs.get_mut(i)) else {
            return false;
        };
        t.history.roll_back_to(self.before);
        t.doc.objects.retain(|o| !ids.contains(&o.id));
        t.version += 1;
        let bounds = t.doc.bounds();
        // The step lies beneath an open text box (`Editor::add_objects`).
        if let Some(te) = &mut ed.text_edit {
            te.before.objects.retain(|o| !ids.contains(&o.id));
        }
        let on = |f: &&Redaction| self.rows.iter().any(|r| r.on && r.kind == f.kind);
        // Each as strong as its text needs, whole: also where the image
        // cuts it off.
        let blurs: Vec<_> = cover(self.found.iter().filter(on))
            .into_iter()
            .map(|r| {
                let style = crate::ocr_ui::hiding(&self.style, r.height());
                (r.intersect(&bounds), style)
            })
            .filter(|(r, _)| !r.is_empty())
            .map(|(rect, style)| (ObjectKind::Blur { rect }, style))
            .collect();
        let n = blurs.len();
        if n > 0 {
            ed.add_objects("Smart Redact", blurs);
        }
        let Some(t) = ed.tab() else { return false };
        self.ids = t.doc.objects.iter().rev().take(n).map(|o| o.id).collect();
        self.now = t.history.mark();
        t.doc.bounds() == bounds
    }

    /// Looks for the custom text again. Its row is switched on as soon as
    /// there is a hit, and stays off once the user switched it off.
    fn look_again(&mut self, bounds: Rect) {
        let opts = RedactOptions {
            keywords: self.words.clone(),
            ..Default::default()
        };
        let hits = self.read.find(&opts, bounds);
        for row in &mut self.rows {
            if row.kind == MatchKind::Keyword {
                row.on = !hits.is_empty() && (row.on || row.count == 0);
                row.count = hits.len();
            }
        }
        self.found.retain(|f| f.kind != MatchKind::Keyword);
        self.found.extend(hits);
    }
}

/// A black box, which leaves nothing of the text, whatever the Blur tool does.
fn start_style(mut style: Style) -> Style {
    style.fill = Color::BLACK;
    style.blur = BlurMode::Solid;
    style
}

/// Redacts all of `found` in the capture `tab`, which must be shown, and opens
/// the panel, on what was `read` there. False where there can be none: the
/// redactions are made all the same.
pub(crate) fn open(
    ed: &mut Editor,
    tab: u64,
    read: Read,
    found: Vec<Redaction>,
    opts: &RedactOptions,
    style: Style,
) -> bool {
    let Some(t) = ed.tab().filter(|t| t.id == tab) else {
        return false;
    };
    let before = t.history.mark();
    let count = |kind| found.iter().filter(|f| f.kind == kind).count();
    let rows = ROWS
        .into_iter()
        // Own words can be typed at any time.
        .filter(|(kind, _)| *kind == MatchKind::Keyword || opts.looks_for(*kind))
        .map(|(kind, name)| Row {
            kind,
            name,
            count: count(kind),
            on: count(kind) > 0,
        })
        .collect();
    let mut review = Review {
        tab,
        tool: ed.tool,
        before,
        now: before,
        ids: Vec::new(),
        read,
        found,
        rows,
        style: start_style(style),
        words: opts.keywords.clone(),
    };
    let any = !review.found.is_empty();
    // Nothing found leaves no trace.
    let stays = !any || review.apply(ed);
    if ed.ocr.panel_hidden || !stays {
        return false;
    }
    ed.ocr.review = Some(review);
    // Not over the Effects with nothing to see.
    ed.ocr.show_review = any;
    true
}

/// Ends the panel, with the redactions left as they are, once its capture was
/// changed by anything else (its boxes and its undo step are no more what the
/// switches take them for: `any_other_edit_ends_the_panel`) or closed, or
/// another tool was picked there.
pub(crate) fn end_if_changed(ed: &mut Editor) {
    let shown = ed.tab().map(|t| t.id);
    let Some(r) = &mut ed.ocr.review else {
        return;
    };
    let shown = shown == Some(r.tab);
    if shown && ed.tool == Tool::Blur {
        r.tool = Tool::Blur;
    }
    let same = ed
        .tabs
        .iter()
        .any(|t| t.id == r.tab && t.history.mark() == r.now && (!shown || ed.tool == r.tool));
    if !same {
        ed.ocr.review = None;
    }
}

/// Whether the panel is for the capture shown.
pub(crate) fn is_shown(ed: &mut Editor) -> bool {
    end_if_changed(ed);
    let shown = ed.tab().map(|t| t.id);
    ed.ocr.review.as_ref().is_some_and(|r| Some(r.tab) == shown)
}

/// Room for the buttons under the rest.
const BUTTONS: f32 = 50.0;

enum End {
    Remove,
    Done,
}

pub(crate) fn show(ui: &mut Ui, ed: &mut Editor) {
    // Taken: a panic while a change is applied ends the panel, as nobody knows
    // then how far it came.
    let Some(mut r) = ed.ocr.review.take() else {
        return;
    };
    let was = (r.rows.clone(), r.style.clone(), r.words.clone());
    let mut end = form(ui, &mut r.rows, &mut r.style, &mut r.words, false);
    deselect_while_typing(ui, ed);
    if escape(ui, ed) {
        end = Some(End::Done);
    }
    if matches!(end, Some(End::Remove)) {
        r.rows.iter_mut().for_each(|row| row.on = false);
    }
    let typed = r.words != was.2;
    if !matches!(ed.drag, Drag::None | Drag::Pan) {
        // Not into the middle of a drag, which has the document from before it.
        if typed || (&r.rows, &r.style) != (&was.0, &was.1) {
            (r.rows, r.style, r.words) = was;
            end = None;
        }
    } else {
        let mut changed = (&r.rows, &r.style) != (&was.0, &was.1);
        if typed && let Some(bounds) = ed.doc().map(|d| d.bounds()) {
            // For the next run too.
            ed.ocr.redact.keywords.clone_from(&r.words);
            // In this frame, however long the text is: a save or a copy may
            // come in the next one (`a_typed_word_is_covered_in_what_is_saved`).
            let found = r.found.clone();
            r.look_again(bounds);
            changed |= found != r.found;
        }
        if changed {
            if !r.apply(ed) {
                end = Some(End::Done);
            }
            ui.ctx().request_repaint();
        }
    }
    if end.is_none() {
        ed.ocr.review = Some(r);
    } else {
        // The tool's properties are in its place.
        ui.ctx().request_repaint();
    }
}

/// The panel while the text is read, in the `style` it will have: own words can
/// be typed already.
pub(crate) fn show_reading(ui: &mut Ui, ed: &mut Editor, style: Style) {
    let mut rows = ROWS.map(|(kind, name)| Row {
        kind,
        name,
        count: 0,
        on: false,
    });
    let words = &mut ed.ocr.redact.keywords;
    form(ui, &mut rows, &mut start_style(style), words, true);
    deselect_while_typing(ui, ed);
}

/// Nothing is selected while the custom text has the cursor: the panel may end
/// under the typing (a download that fails), and the next Backspace would
/// delete what is selected on the canvas
/// (`the_panel_may_end_under_the_typing`). An open text box keeps its object
/// selected, and the keys from the canvas.
fn deselect_while_typing(ui: &Ui, ed: &mut Editor) {
    if ed.text_edit.is_none() && ui.memory(|m| m.has_focus(words_id())) {
        ed.clear_selection();
    }
}

/// All of the panel. While the text is `reading` it takes nothing but words.
fn form(
    ui: &mut Ui,
    rows: &mut [Row],
    style: &mut Style,
    words: &mut String,
    reading: bool,
) -> Option<End> {
    props::header(ui, "Smart Redact", Some(HELP));
    ui.scope(|ui| {
        ui.spacing_mut().scroll = egui::style::ScrollStyle {
            // In the panel's margin, beside the switches and not over them.
            bar_outer_margin: -props::PANEL_MARGIN,
            ..egui::style::ScrollStyle::floating()
        };
        let room = (ui.available_height() - BUTTONS).max(0.0);
        egui::ScrollArea::vertical()
            .id_salt("smart-redact")
            .max_height(room)
            .min_scrolled_height(0.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.add_enabled_ui(!reading, |ui| style_ui(ui, style));
                rows_ui(ui, rows, reading);
                words_ui(ui, words);
            });
    });
    ui.add_space(12.0);
    let mut end = None;
    ui.horizontal(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let size = vec2((ui.available_width() - gap) / 2.0, 28.0);
        let any = rows.iter().any(|r| r.on);
        for (name, can, what, hint) in [
            ("Remove", any, End::Remove, "Take all these redactions back"),
            (
                "Done",
                !reading,
                End::Done,
                "Keep the image as it is now (Esc)",
            ),
        ] {
            let button = egui::Button::new(name).min_size(size);
            if ui.add_enabled(can, button).on_hover_text(hint).clicked() {
                end = Some(what);
            }
        }
    });
    end
}

/// Escape that nothing else is waiting for: what lies over the editor, a colour
/// being picked, a text box and a drag come first.
fn escape(ui: &Ui, ed: &Editor) -> bool {
    let ctx = ui.ctx();
    !ed.covered
        && ed.text_edit.is_none()
        && matches!(ed.drag, Drag::None)
        && color_picker::eyedropper_target(ctx).is_none()
        && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
}

fn style_ui(ui: &mut Ui, style: &mut Style) {
    let kind = TYPES.iter().find(|(k, _)| *k == style.blur);
    props::row(ui, "Type", |ui| {
        let width = ui.available_width();
        dropdown(
            ui,
            "redact-type",
            kind.map_or("", |(_, name)| *name),
            width,
            |ui| {
                for (k, name) in TYPES {
                    ui.selectable_value(&mut style.blur, k, name);
                }
            },
        );
    });
    // The other types have none: there all the same, so that nothing moves.
    ui.add_enabled_ui(style.blur == BlurMode::Solid, |ui| {
        props::row(ui, "Color", |ui| {
            props::color_button(ui, "redact-color", &mut style.fill, false);
        });
    });
    // A see-through colour hides nothing.
    style.fill.a = 255;
    props::group_separator(ui);
}

fn rows_ui(ui: &mut Ui, rows: &mut [Row], reading: bool) {
    let pal = Palette::get(ui.ctx());
    ui.add_space(4.0);
    // Bold as the headers are: drawn twice (`props::bold_text`).
    let text = if reading {
        "Looking for text to redact"
    } else {
        "What is switched on is redacted."
    };
    let at = ui.label(text).rect.min + vec2(0.6, 0.0);
    let (font, color) = (egui::TextStyle::Body.resolve(ui.style()), pal.text);
    ui.painter()
        .text(at, egui::Align2::LEFT_TOP, text, font, color);
    ui.add_space(6.0);
    for row in rows {
        row_ui(ui, row, reading);
    }
}

fn words_id() -> egui::Id {
    egui::Id::new("smart-redact-words")
}

/// Lines the custom text box grows to before it scrolls.
const CUSTOM_ROWS: f32 = 8.0;

/// The custom text, in a framed box that grows a line at a time as entries are
/// added, up to [`CUSTOM_ROWS`] lines, then scrolls.
fn words_ui(ui: &mut Ui, words: &mut String) {
    ui.add_space(8.0);
    let label = ui.label("Custom text (whole words, one per line or comma-separated):");
    // Text rows are whole pixels high: round the same way, or eight lines
    // overflow the box by a fraction of a pixel and show a scroll bar.
    let ppp = ui.ctx().pixels_per_point();
    let line = ((ui.text_style_height(&egui::TextStyle::Body)
        + ui.spacing().extra_text_line_spacing)
        * ppp)
        .ceil()
        / ppp;
    let most = line * CUSTOM_ROWS;
    let (fill, border) = props::field_colors(ui);
    let field = egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, border))
        .corner_radius(2)
        .inner_margin(egui::Margin::symmetric(4, 2))
        .show(ui, |ui| {
            ui.spacing_mut().scroll.bar_outer_margin = 0.0;
            egui::ScrollArea::vertical()
                .id_salt("smart-redact-custom")
                .max_height(most)
                // A scroll area takes no more than what is left of the panel
                // it is in: without this it stopped growing at three lines.
                // The panel scrolls.
                .min_scrolled_height(most)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let out = egui::TextEdit::multiline(&mut Capped(words))
                        // The same while the text is read and after it:
                        // typing goes on.
                        .id(words_id())
                        .hint_text("e.g. password\nProject X")
                        .desired_rows(2)
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::ZERO)
                        .desired_width(ui.available_width())
                        .show(ui);
                    let edit = out.response.response.labelled_by(label.id);
                    let cursor = out.cursor_range.filter(|_| edit.has_focus()).map(|c| {
                        let at = out.galley.pos_from_cursor(c.primary);
                        at.translate(out.galley_pos.to_vec2())
                    });
                    let cursor = cursor.filter(|_| cursor_moved(ui, cursor));
                    if let Some(at) = cursor {
                        ui.scroll_to_rect(at, None);
                    }
                    (edit, cursor)
                })
                .inner
        });
    let (edit, cursor) = &field.inner;
    // The box's own scroll area keeps the cursor in sight within the box; in a
    // low window the box is not all in sight
    // (`the_cursor_in_a_long_custom_text_is_in_sight`).
    if let Some(at) = cursor {
        let r = field.response.rect;
        let y = at.y_range();
        let y = egui::Rangef::new(
            y.min.clamp(r.top(), r.bottom()),
            y.max.clamp(r.top(), r.bottom()),
        );
        ui.scroll_to_rect(egui::Rect::from_x_y_ranges(r.x_range(), y), None);
    }
    // The Escape that left the box ends nothing else: neither the panel nor a
    // text box on the canvas, and no selection.
    if edit.lost_focus() {
        ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    }
}

/// Whether the `cursor` of the custom text is elsewhere than in the last frame,
/// or was: scrolling goes no further than what was there a frame before.
fn cursor_moved(ui: &Ui, cursor: Option<egui::Rect>) -> bool {
    let id = words_id().with("cursor");
    // Not in what is scrolled: scrolling moves it too.
    let top = ui.min_rect().min.to_vec2();
    let at = cursor.map(|c| c.min - top);
    let (last, moved): (Option<egui::Pos2>, bool) = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let moves = at != last;
    if moves {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(id, (at, moves)));
    moves || moved
}

/// A text of [`MAX_WORDS`] bytes at most: of what is pasted, as much as fits.
struct Capped<'a>(&'a mut String);

impl egui::TextBuffer for Capped<'_> {
    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        self.0
    }

    fn insert_text(&mut self, text: &str, at: egui::text::CharIndex) -> usize {
        let room = MAX_WORDS.saturating_sub(self.0.len());
        let fits = text.get(..text.floor_char_boundary(room));
        self.0.insert_text(fits.unwrap_or_default(), at)
    }

    fn delete_char_range(&mut self, range: std::ops::Range<egui::text::CharIndex>) {
        self.0.delete_char_range(range);
    }

    fn type_id(&self) -> std::any::TypeId {
        std::any::TypeId::of::<Capped<'static>>()
    }
}

/// "Phone numbers (3)" and its switch, disabled where there are none. No number
/// while the text is `reading`.
fn row_ui(ui: &mut Ui, row: &mut Row, reading: bool) {
    let pal = Palette::get(ui.ctx());
    let some = row.count > 0;
    let color = if some { pal.text } else { pal.text_dim };
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 28.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            ui.push_id(row.name, |ui| {
                let switch = theme::toggle_switch(ui, &mut row.on, some);
                focus_mark(ui, switch.rect.expand(2.0), &switch);
                let layout = egui::Layout::left_to_right(egui::Align::Center);
                ui.with_layout(layout, |ui| {
                    let text = if reading {
                        row.name.to_owned()
                    } else {
                        format!("{} ({})", row.name, row.count)
                    };
                    let label = egui::Label::new(RichText::new(&text).color(color)).truncate();
                    // The mouse may click the name too; Tab stops once.
                    let name = ui.add(label.sense(egui::Sense::CLICK));
                    if some && name.clicked() {
                        row.on = !row.on;
                    }
                    // The switch has no name of its own.
                    let (kind, on) = (egui::WidgetType::Checkbox, row.on);
                    switch.widget_info(|| egui::WidgetInfo::selected(kind, some, on, &text));
                });
            });
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };
    use peekture_doc::{Document, Pt, Rect, RgbaImage};
    use peekture_ocr::{TextLine, Word};
    use serde_json::json;

    const TEXT: [&str; 3] = ["jane@example.org", "+49-30-1234567", "555-123-4567"];

    /// The box of the `i`th word of [`TEXT`].
    fn at(i: u8) -> Rect {
        Rect::from_xywh(20.0, 20.0 + 40.0 * f32::from(i), 120.0, 12.0)
    }

    fn lines() -> Vec<TextLine> {
        (0u8..)
            .zip(TEXT)
            .map(|(i, text)| TextLine {
                text: text.into(),
                rect: at(i),
                words: vec![Word {
                    text: text.into(),
                    rect: at(i),
                }],
            })
            .collect()
    }

    fn editor(tool: Tool) -> Editor {
        let mut ed = Editor::default();
        ed.tool = tool;
        ed.memory = || None;
        ed
    }

    /// A saved capture, and what is on it redacted.
    fn redacted() -> Editor {
        let mut ed = editor(Tool::Blur);
        ed.open(Document::new(RgbaImage::new(400, 300)), None);
        ed.tab_mut().unwrap().mark_saved();
        ed.redact_lines(lines(), "jane");
        crate::ocr_ui::show(&egui::Context::default(), &mut ed);
        assert!(is_shown(&mut ed));
        ed
    }

    /// Which words of [`TEXT`] are covered; nothing else may be.
    fn covered(ed: &Editor) -> Vec<u8> {
        let objects = &ed.doc().unwrap().objects;
        let blur = |r: Rect| ObjectKind::Blur { rect: r };
        let found: Vec<u8> = (0..3)
            .filter(|i| objects.iter().any(|o| o.kind == blur(at(*i).expand(2.0))))
            .collect();
        let blurs = objects.iter();
        let blurs = blurs.filter(|o| matches!(o.kind, ObjectKind::Blur { .. }));
        assert_eq!(blurs.count(), found.len());
        found
    }

    /// As a change in the panel.
    fn change(ed: &mut Editor, f: impl FnOnce(&mut Review)) {
        assert!(is_shown(ed));
        let mut r = ed.ocr.review.take().unwrap();
        f(&mut r);
        r.apply(ed);
        ed.ocr.review = Some(r);
        assert!(is_shown(ed));
    }

    fn switch(ed: &mut Editor, kind: MatchKind, on: bool) {
        change(ed, |r| {
            let row = r.rows.iter_mut().find(|row| row.kind == kind).unwrap();
            assert!(row.count > 0 && row.on != on);
            row.on = on;
        });
    }

    /// The safest one: also when the Blur tool blurs, and the first in the
    /// list.
    #[test]
    fn redactions_are_black_boxes_at_first() {
        assert_eq!(TYPES[0].0, BlurMode::Solid);
        let ed = redacted();
        assert_eq!(Tool::Blur.default_style().blur, BlurMode::Gaussian);
        for o in &ed.doc().unwrap().objects {
            let look = (o.style.blur, o.style.fill);
            assert_eq!(look, (BlurMode::Solid, Color::BLACK));
        }
        let mut own = Tool::Blur.default_style();
        (own.blur, own.fill) = (BlurMode::Solid, Color::WHITE);
        assert_eq!(start_style(own).fill, Color::BLACK);
    }

    #[test]
    fn all_changes_in_the_panel_are_one_undo_step() {
        let mut ed = redacted();
        let r = ed.ocr.review.as_ref().unwrap();
        let counts: Vec<_> = r.rows.iter().map(|r| (r.count, r.on)).collect();
        let (one, two, none) = ((1, true), (2, true), (0, false));
        assert_eq!(counts, [none, one, none, two, none, none, one]);
        assert_eq!(covered(&ed), [0, 1, 2]);
        switch(&mut ed, MatchKind::Phone, false);
        assert_eq!(covered(&ed), [0]);
        switch(&mut ed, MatchKind::Phone, true);
        assert_eq!(covered(&ed), [0, 1, 2]);
        // "jane" is in the address: covered for either.
        switch(&mut ed, MatchKind::Email, false);
        assert_eq!(covered(&ed), [0, 1, 2]);
        switch(&mut ed, MatchKind::Keyword, false);
        assert_eq!(covered(&ed), [1, 2]);
        assert!(ed.tab().unwrap().unsaved());
        change(&mut ed, |r| r.style.blur = BlurMode::Solid);
        let look = |ed: &Editor| {
            let objects = &ed.doc().unwrap().objects;
            let looks: Vec<_> = objects
                .iter()
                .map(|o| (o.style.blur, o.style.fill))
                .collect();
            assert!(looks.iter().all(|l| Some(l) == looks.first()));
            looks[0]
        };
        assert_eq!(look(&ed), (BlurMode::Solid, Color::BLACK));

        ed.undo();
        assert!(!is_shown(&mut ed), "undo closes it");
        assert!(covered(&ed).is_empty());
        let t = ed.tab().unwrap();
        assert!(!t.history.can_undo() && !t.unsaved());
        ed.redo();
        assert_eq!(covered(&ed), [1, 2]);
        assert_eq!(look(&ed), (BlurMode::Solid, Color::BLACK));
        assert!(!is_shown(&mut ed));
    }

    /// With all switched off, as Remove does, nothing has happened: no step,
    /// nothing unsaved.
    #[test]
    fn all_switched_off_leaves_no_trace() {
        let mut ed = redacted();
        change(&mut ed, |r| r.rows.iter_mut().for_each(|r| r.on = false));
        assert!(covered(&ed).is_empty());
        let t = ed.tab().unwrap();
        assert!(!t.history.can_undo() && !t.unsaved());
        switch(&mut ed, MatchKind::Phone, true);
        assert_eq!(covered(&ed), [1, 2]);
        ed.undo();
        assert!(!ed.tab().unwrap().history.can_undo());
    }

    #[test]
    fn any_other_edit_ends_the_panel() {
        let first = |ed: &Editor| ed.doc().unwrap().objects[0].id;
        type Edit = fn(&mut Editor, u64);
        let edits: [(&str, Edit); 9] = [
            ("draw", |ed, _| {
                let rect = Rect::from_xywh(200.0, 200.0, 50.0, 20.0);
                ed.edit("Add Shape", |d| {
                    d.add(ObjectKind::Shape { rect }, Style::default());
                });
            }),
            ("move", |ed, id| {
                ed.edit("Move", |d| {
                    d.get_mut(id).unwrap().translate(Pt::new(30.0, 0.0))
                });
            }),
            ("nudge", |ed, id| {
                ed.select_only(id);
                ed.nudge(Pt::new(1.0, 0.0));
            }),
            ("delete", |ed, id| {
                ed.select_only(id);
                ed.delete_selected();
            }),
            ("crop", |ed, _| {
                let p = json!({ "x": 5, "y": 5, "width": 300, "height": 200 });
                ed.run("image.crop", &p).unwrap();
            }),
            ("rotate", |ed, _| {
                ed.run("image.rotate", &json!({})).unwrap();
            }),
            ("resize", |ed, _| {
                ed.run("image.resize", &json!({ "width": 200 })).unwrap();
            }),
            ("tool", |ed, _| ed.set_tool(Tool::Arrow)),
            ("run", |ed, _| {
                let opts = ed.ocr.redact.clone();
                crate::ocr_ui::smart_redact(ed, &Style::default(), opts).unwrap();
            }),
        ];
        for (what, f) in edits {
            let mut ed = redacted();
            let id = first(&ed);
            f(&mut ed, id);
            let now = ed.doc().unwrap().objects.clone();
            // Turning the image draws them into it.
            assert_eq!(now.is_empty(), what == "rotate", "{what}");
            assert!(!is_shown(&mut ed), "{what}");
            assert_eq!(ed.doc().unwrap().objects, now, "{what}: kept");
        }

        // Closed.
        let mut ed = redacted();
        ed.close(0);
        assert!(!is_shown(&mut ed) && ed.ocr.review.is_none());
    }

    /// Looking at another capture, moving the view, selecting: no edit.
    #[test]
    fn the_panel_is_there_again_with_its_capture() {
        let mut ed = redacted();
        ed.open(Document::new(RgbaImage::new(50, 50)), None);
        ed.set_tool(Tool::Arrow);
        assert!(!is_shown(&mut ed));
        ed.set_tool(Tool::Blur);
        ed.activate(0);
        let id = ed.doc().unwrap().objects[0].id;
        ed.select_only(id);
        ed.tab_mut().unwrap().view.zoom = 3.0;
        switch(&mut ed, MatchKind::Phone, false);
        assert_eq!(covered(&ed), [0]);
        assert_eq!(ed.selected, None, "it was made anew");
        assert!(ed.tabs[1].doc.objects.is_empty());
    }

    /// Types `words` in place of what the box says, as one frame of the panel
    /// does.
    fn type_words(h: &mut Harness<'static, Editor>, words: &str) {
        h.get_by_role(Role::MultilineTextInput).focus();
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.key_press(Key::Delete);
        for c in words.chars() {
            h.event(egui::Event::Text(c.into()));
            h.run_steps(1);
        }
        h.run_steps(2);
    }

    fn row(ed: &Editor, kind: MatchKind) -> (usize, bool) {
        let rows = &ed.ocr.review.as_ref().unwrap().rows;
        let row = rows.iter().find(|r| r.kind == kind).unwrap();
        (row.count, row.on)
    }

    /// Own words are looked for as they are typed, in the text read already:
    /// one undo step with the rest.
    #[test]
    fn typed_words_are_redacted_at_once() {
        use MatchKind::{Email, Keyword, Phone};
        let mut h = window();
        switch(h.state_mut(), Phone, false);
        type_words(&mut h, "");
        assert_eq!(row(h.state(), Keyword), (0, false));
        assert_eq!(covered(h.state()), [0], "the address");
        // Part of a word is none yet.
        type_words(&mut h, "jan");
        assert_eq!(row(h.state(), Keyword), (0, false));
        type_words(&mut h, "jane, 1234567");
        assert_eq!(row(h.state(), Keyword), (2, true));
        assert_eq!(row(h.state(), Phone), (2, false), "its switch stays");
        assert_eq!(covered(h.state()), [0, 1]);
        // As if they had been there from the start.
        let r = h.state().ocr.review.as_ref().unwrap();
        let opts = RedactOptions {
            keywords: r.words.clone(),
            ..h.state().ocr.redact.clone()
        };
        let all = r.read.find(&opts, Rect::from_xywh(0.0, 0.0, 400.0, 300.0));
        let mut found = r.found.clone();
        assert_eq!(found.len(), all.len());
        found.retain(|f| !all.contains(f));
        assert_eq!(found, []);
        // In the address, without the address.
        switch(h.state_mut(), Email, false);
        assert_eq!(covered(h.state()), [0, 1]);
        // Switched off, it stays off.
        switch(h.state_mut(), Keyword, false);
        type_words(&mut h, "jane");
        // (All of it was deleted first: a new hit.)
        assert_eq!(row(h.state(), Keyword), (1, true));
        switch(h.state_mut(), Keyword, false);
        h.event(egui::Event::Text(", 1234567".into()));
        h.run_steps(2);
        assert_eq!(row(h.state(), Keyword), (2, false));
        assert_eq!(covered(h.state()), Vec::<u8>::new());
        switch(h.state_mut(), Keyword, true);
        assert_eq!(covered(h.state()), [0, 1]);
        assert_eq!(h.state().ocr.redact.keywords, "jane, 1234567", "next run");
        h.state_mut().undo();
        let t = h.state().tab().unwrap();
        assert!(t.doc.objects.is_empty() && !t.history.can_undo());
    }

    /// Nothing found, then a word that is there, and deleted again: no undo step,
    /// nothing unsaved. (What could be redone before is gone, as after any edit.)
    #[test]
    fn a_word_typed_and_deleted_leaves_no_step() {
        let mut ed = editor(Tool::Blur);
        ed.open(Document::new(RgbaImage::new(400, 300)), None);
        ed.tab_mut().unwrap().mark_saved();
        ed.redact_lines(lines().split_off(3), "");
        crate::ocr_ui::show(&egui::Context::default(), &mut ed);
        assert!(is_shown(&mut ed), "stays for own words");
        // What was read has the text all the same.
        let mut r = ed.ocr.review.take().unwrap();
        r.read = Read::new(lines());
        ed.ocr.review = Some(r);
        let mut h = window_of(ed);
        let clean = |h: &Harness<'static, Editor>| {
            let t = h.state().tab().unwrap();
            !t.history.can_undo() && !t.unsaved() && t.doc.objects.is_empty()
        };
        let remove = |h: &Harness<'static, Editor>| {
            let node = h.get_by_role_and_label(Role::Button, "Remove");
            !node.accesskit_node().is_disabled()
        };
        assert!(clean(&h) && !remove(&h));
        type_words(&mut h, "jane");
        assert!(!clean(&h) && remove(&h));
        assert_eq!(covered(h.state()), [0]);
        type_words(&mut h, "");
        assert!(clean(&h) && !remove(&h));
        assert!(is_shown(h.state_mut()));
    }

    /// Of what is pasted, as much as fits, in whole letters.
    #[test]
    fn the_custom_text_is_bounded() {
        let mut h = window();
        type_words(&mut h, "ab");
        h.event(egui::Event::Paste("\u{e4}".repeat(MAX_WORDS)));
        h.run_steps(2);
        let words = |h: &Harness<'static, Editor>| h.state().ocr.redact.keywords.clone();
        assert_eq!(words(&h).len(), MAX_WORDS);
        assert!(words(&h).starts_with("ab\u{e4}"));
        h.event(egui::Event::Text("c".into()));
        h.run_steps(2);
        assert_eq!(words(&h).len(), MAX_WORDS);
    }

    /// A script's run may find another tool; a click on a redaction picks Blur.
    #[test]
    fn the_blur_tool_does_not_end_the_panel() {
        let mut ed = editor(Tool::Arrow);
        ed.open(Document::new(RgbaImage::new(400, 300)), None);
        ed.redact_lines(lines(), "");
        crate::ocr_ui::show(&egui::Context::default(), &mut ed);
        assert!(is_shown(&mut ed));
        ed.set_tool(Tool::Blur);
        assert!(is_shown(&mut ed));
        ed.set_tool(Tool::Arrow);
        assert!(!is_shown(&mut ed));
    }

    fn window() -> Harness<'static, Editor> {
        window_of(redacted())
    }

    /// The panel alone in a window.
    fn window_of(ed: Editor) -> Harness<'static, Editor> {
        let ui = |ui: &mut Ui, ed: &mut Editor| {
            if is_shown(ed) {
                show(ui, ed);
            }
        };
        let mut h = Harness::builder()
            .with_size(vec2(280.0, 600.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(ui, ed);
        h.run_steps(3);
        h
    }

    fn a_drag(ed: &Editor) -> Drag {
        Drag::Create {
            before: ed.doc().unwrap().clone(),
            id: 0,
            start: Pt::new(0.0, 0.0),
        }
    }

    /// The drag has the document from before it: a redaction made meanwhile
    /// was in no undo step.
    #[test]
    fn a_switch_does_nothing_during_a_drag() {
        let mut h = window();
        let mut press = |dragging: bool| {
            let drag = a_drag(h.state());
            h.state_mut().drag = if dragging { drag } else { Drag::None };
            h.get_by_role_and_label(Role::CheckBox, "Phone numbers (2)")
                .click();
            h.run_steps(3);
            let on = h.state().ocr.review.as_ref().unwrap().redacted();
            (on, covered(h.state()))
        };
        assert_eq!(press(true), (4, vec![0, 1, 2]));
        assert_eq!(press(false), (2, vec![0]));
    }

    /// Escape ends a drag or the eyedropper first.
    #[test]
    fn escape_is_for_the_panel_last() {
        let mut h = window();
        let escape = |h: &mut Harness<'static, Editor>| {
            h.key_press(Key::Escape);
            h.run_steps(3);
            is_shown(h.state_mut())
        };
        h.state_mut().drag = a_drag(h.state());
        assert!(escape(&mut h), "a drag");
        h.state_mut().drag = Drag::None;
        color_picker::start_eyedropper(&h.ctx, egui::Id::new("elsewhere"));
        assert!(escape(&mut h), "the eyedropper");
        color_picker::cancel_eyedropper(&h.ctx);
        assert!(!escape(&mut h));
        assert_eq!(covered(h.state()), [0, 1, 2]);
    }

    /// Not a see-through one, which would hide nothing.
    #[test]
    fn a_colour_picked_in_the_panel_is_the_redactions() {
        let mut h = window();
        change(h.state_mut(), |r| {
            r.style.blur = BlurMode::Solid;
            r.style.fill = Color::BLACK.with_alpha(100);
        });
        h.run_steps(3);
        // The button is under the list of types, and has no name.
        let types = h.get_by_role(Role::ComboBox).rect();
        let row = h.get_by_label("Color").rect();
        let button = egui::pos2(types.left() + 10.0, row.center().y);
        for pressed in [true, false] {
            h.event(egui::Event::PointerMoved(button));
            h.event(egui::Event::PointerButton {
                pos: button,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            h.run_steps(2);
        }
        h.get_by_label("Eyedropper").click();
        h.run_steps(3);
        assert!(color_picker::eyedropper_target(&h.ctx).is_some());
        color_picker::finish_eyedropper(&h.ctx, Color::RED);
        h.run_steps(3);
        let ed = h.state();
        assert_eq!(covered(ed), [0, 1, 2]);
        let mut objects = ed.doc().unwrap().objects.iter();
        assert!(objects.all(|o| o.style.fill == Color::RED));
    }

    /// The step is beneath an open text box; the text is one of its own.
    #[test]
    fn the_switches_work_while_a_text_box_is_open() {
        let mut ed = editor(Tool::Text);
        ed.open(Document::new(RgbaImage::new(400, 300)), None);
        let rect = Rect::from_xywh(200.0, 200.0, 100.0, 30.0);
        let text = "hi".into();
        let kind = ObjectKind::Text { rect, text };
        let style = Tool::Text.default_style();
        let id = ed.tab_mut().unwrap().doc.add(kind, style);
        ed.begin_text_edit(id);
        ed.redact_lines(lines(), "");
        crate::ocr_ui::show(&egui::Context::default(), &mut ed);
        ed.text_edit.as_mut().unwrap().buffer = "hello".into();
        switch(&mut ed, MatchKind::Phone, false);
        switch(&mut ed, MatchKind::Phone, true);
        switch(&mut ed, MatchKind::Email, false);
        assert_eq!(covered(&ed), [1, 2]);
        ed.commit_text_edit();
        assert!(!is_shown(&mut ed));
        let says = |ed: &Editor| ed.doc().unwrap().get(id).unwrap().text() == Some("hello");
        assert!(says(&ed));
        ed.undo();
        assert_eq!((covered(&ed), says(&ed)), (vec![1, 2], false));
        ed.undo();
        assert!(covered(&ed).is_empty());
        assert!(!ed.tab().unwrap().history.can_undo());
    }

    /// An object over the edge makes the canvas larger with the first edit:
    /// the boxes found are in other places then.
    #[test]
    fn no_panel_where_the_canvas_grew() {
        let mut ed = editor(Tool::Blur);
        let mut doc = Document::new(RgbaImage::new(400, 300));
        let rect = Rect::from_xywh(-50.0, 200.0, 100.0, 30.0);
        doc.add(ObjectKind::Shape { rect }, Style::default());
        ed.open(doc, None);
        ed.redact_lines(lines(), "");
        crate::ocr_ui::show(&egui::Context::default(), &mut ed);
        assert!(ed.doc().unwrap().width() > 400);
        assert_eq!(ed.doc().unwrap().objects.len(), 4);
        assert!(!is_shown(&mut ed));
        assert_eq!(crate::ocr_ui::says(&ed).unwrap(), "3 items redacted");

        // With nothing found it grows at the first word.
        let mut ed = editor(Tool::Blur);
        let mut doc = Document::new(RgbaImage::new(400, 300));
        doc.add(ObjectKind::Shape { rect }, Style::default());
        ed.open(doc, None);
        ed.redact_lines(Vec::new(), "");
        crate::ocr_ui::show(&egui::Context::default(), &mut ed);
        assert!(is_shown(&mut ed));
        ed.ocr.review.as_mut().unwrap().read = Read::new(lines());
        let mut h = window_of(ed);
        h.get_by_role(Role::MultilineTextInput).focus();
        h.run_steps(2);
        h.event(egui::Event::Text("jane".into()));
        h.run_steps(2);
        assert!(h.state().doc().unwrap().width() > 400);
        assert!(!is_shown(h.state_mut()));
        assert_eq!(h.state().doc().unwrap().objects.len(), 2);
    }
}
