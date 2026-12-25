//! What Smart Redact found, in the side panel: a switch for each kind, the type
//! and the colour of all the redactions, Remove and Done.
//!
//! Everything found is redacted when the panel opens. All that is done in it is
//! one undo step: each change takes that step back and makes it anew. This only
//! works while nothing else has changed the capture, so any other edit, undo or
//! redo ends the panel, and leaves the redactions as they are
//! ([`end_if_changed`]).

use crate::dropdown::{dropdown, focus_mark};
use crate::editor::{Drag, Editor, color_picker, props};
use crate::theme::{self, Palette};
use egui::{Key, Modifiers, RichText, Ui, vec2};
use peekture_doc::{BlurMode, Color, ObjectKind, Style};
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
    (BlurMode::Gaussian, "Blur"),
    (BlurMode::Pixelate, "Pixelate"),
    (BlurMode::Solid, "Solid"),
];

const HELP: &str = "Everything found is redacted already. Switch a kind off to leave it readable, and on again to redact it. A word that belongs to two kinds stays redacted while one of them is on. Text recognition can miss something: look the image over before you share it.";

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
    /// Boxes in the document, with the margin round the text.
    found: Vec<Redaction>,
    rows: Vec<Row>,
    style: Style,
}

impl Review {
    /// How many of the items found are redacted.
    pub fn redacted(&self) -> usize {
        self.rows.iter().filter(|r| r.on).map(|r| r.count).sum()
    }

    /// Redacts what is switched on, in place of what this panel redacted
    /// before: one undo step, or none where nothing is left. The capture shown
    /// must be this one's, unchanged since.
    fn apply(&mut self, ed: &mut Editor) {
        let ids = std::mem::take(&mut self.ids);
        if ids.iter().any(|id| ed.is_selected(*id)) {
            ed.clear_selection();
        }
        let Some(t) = ed.active.and_then(|i| ed.tabs.get_mut(i)) else {
            return;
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
        if let Some(t) = ed.tab() {
            self.ids = t.doc.objects.iter().rev().take(n).map(|o| o.id).collect();
            self.now = t.history.mark();
        }
    }
}

/// Redacts all of `found` in the capture `tab`, which must be shown, and opens
/// the panel. False where there can be none: the redactions are made all the
/// same.
pub(crate) fn open(
    ed: &mut Editor,
    tab: u64,
    found: Vec<Redaction>,
    opts: &RedactOptions,
    mut style: Style,
) -> bool {
    let Some(t) = ed.tab().filter(|t| t.id == tab) else {
        return false;
    };
    let (before, size) = (t.history.mark(), (t.doc.width(), t.doc.height()));
    // As the Blur tool's: black until a colour is chosen.
    if style.blur != BlurMode::Solid {
        style.fill = Color::BLACK;
    }
    let count = |kind| found.iter().filter(|f| f.kind == kind).count();
    let rows = ROWS
        .into_iter()
        .filter(|(kind, _)| opts.looks_for(*kind))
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
        found,
        rows,
        style,
    };
    review.apply(ed);
    // The step also made the canvas larger, round an object that was over its
    // edge already: the boxes are elsewhere now
    // (`no_panel_where_the_canvas_grew`).
    let grew = ed.doc().map(|d| (d.width(), d.height())) != Some(size);
    if ed.ocr.panel_hidden || grew {
        return false;
    }
    ed.ocr.review = Some(review);
    ed.ocr.show_review = true;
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

/// Room for the buttons under the rows.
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
    let was = (r.rows.clone(), r.style.clone());
    props::header(ui, "Smart Redact", Some(HELP));
    ui.scope(|ui| {
        ui.spacing_mut().scroll = egui::style::ScrollStyle::floating();
        let room = (ui.available_height() - BUTTONS).max(0.0);
        egui::ScrollArea::vertical()
            .id_salt("smart-redact")
            .max_height(room)
            .min_scrolled_height(0.0)
            .auto_shrink([false, true])
            .show(ui, |ui| found_ui(ui, &mut r));
    });
    ui.add_space(12.0);
    let mut end = None;
    ui.horizontal(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let size = vec2((ui.available_width() - gap) / 2.0, 28.0);
        let remove = ui
            .add_sized(size, egui::Button::new("Remove"))
            .on_hover_text("Take all these redactions back");
        if remove.clicked() {
            end = Some(End::Remove);
        }
        let done = ui
            .add_sized(size, egui::Button::new("Done"))
            .on_hover_text("Keep the image as it is now (Esc)");
        if done.clicked() {
            end = Some(End::Done);
        }
    });
    if escape(ui, ed) {
        end = Some(End::Done);
    }
    if matches!(end, Some(End::Remove)) {
        r.rows.iter_mut().for_each(|row| row.on = false);
    }
    if (&r.rows, &r.style) != (&was.0, &was.1) {
        // Not into the middle of a drag, which has the document from before it.
        if matches!(ed.drag, Drag::None | Drag::Pan) {
            r.apply(ed);
            ui.ctx().request_repaint();
        } else {
            (r.rows, r.style) = was;
            end = None;
        }
    }
    if end.is_none() {
        ed.ocr.review = Some(r);
    } else {
        // The tool's properties are in its place.
        ui.ctx().request_repaint();
    }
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

fn found_ui(ui: &mut Ui, r: &mut Review) {
    let pal = Palette::get(ui.ctx());
    let kind = TYPES.iter().find(|(k, _)| *k == r.style.blur);
    props::row(ui, "Type", |ui| {
        let width = ui.available_width();
        dropdown(
            ui,
            "redact-type",
            kind.map_or("", |(_, name)| *name),
            width,
            |ui| {
                for (k, name) in TYPES {
                    ui.selectable_value(&mut r.style.blur, k, name);
                }
            },
        );
    });
    // The other types have none: there all the same, so that nothing moves.
    ui.add_enabled_ui(r.style.blur == BlurMode::Solid, |ui| {
        props::row(ui, "Color", |ui| {
            props::color_button(ui, "redact-color", &mut r.style.fill, false);
        });
    });
    // A see-through colour hides nothing.
    r.style.fill.a = 255;
    props::group_separator(ui);
    ui.add_space(4.0);
    // Bold as the headers are: drawn twice (`props::bold_text`).
    let text = "What is switched on is redacted.";
    let at = ui.label(text).rect.min + vec2(0.6, 0.0);
    let (font, color) = (egui::TextStyle::Body.resolve(ui.style()), pal.text);
    ui.painter()
        .text(at, egui::Align2::LEFT_TOP, text, font, color);
    ui.add_space(6.0);
    for row in &mut r.rows {
        row_ui(ui, row);
    }
}

/// "Phone numbers (3)" and its switch, disabled where there are none.
fn row_ui(ui: &mut Ui, row: &mut Row) {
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
                    let text = format!("{} ({})", row.name, row.count);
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
    use egui_kittest::{Harness, kittest::Queryable};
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

    /// The panel alone in a window.
    fn window() -> Harness<'static, Editor> {
        let ui = |ui: &mut Ui, ed: &mut Editor| {
            if is_shown(ed) {
                show(ui, ed);
            }
        };
        let mut h = Harness::builder()
            .with_size(vec2(280.0, 600.0))
            .build_ui_state(ui, redacted());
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
    }
}
