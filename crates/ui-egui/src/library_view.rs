//! Library view: browse, search and reopen every capture.

use crate::editor::{Editor, to_texture};
use crate::multi_select::MultiSelect;
use crate::theme::Palette;
use crate::thumbs::{Key, Source};
use egui::{
    Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui,
    pos2, vec2,
};
use peekture_doc::Document;
use peekture_library::Library;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct LibraryView {
    pub query: String,
    /// Each card's thumbnail: `None` when it could not be made (not asked
    /// for again until the file changes).
    thumbs: HashMap<PathBuf, Option<TextureHandle>>,
    /// Bumped when a card's file is saved, renamed or deleted, so a
    /// thumbnail made from it before arrives out of date and is dropped.
    generation: HashMap<PathBuf, u64>,
    /// The picked captures (click, Ctrl+click, Shift+click, Ctrl+A).
    pub selected: MultiSelect<PathBuf>,
}

pub enum LibraryAction {
    /// Open these captures in the editor (the last one is shown).
    Open(Vec<PathBuf>),
    /// Put this capture on the clipboard.
    Copy(PathBuf),
    /// Delete these captures from the Library.
    Delete(Vec<PathBuf>),
    RevealFolder,
}

const CARD: f32 = 168.0;

impl LibraryView {
    pub fn invalidate(&mut self, p: &Path) {
        self.thumbs.remove(p);
        *self.generation.entry(p.to_path_buf()).or_default() += 1;
    }

    /// How many cards show a thumbnail.
    pub fn thumbnails(&self) -> usize {
        self.thumbs.values().filter(|t| t.is_some()).count()
    }

    fn key(&self, path: &Path) -> Key {
        Key::File {
            path: path.to_path_buf(),
            generation: self.generation.get(path).copied().unwrap_or(0),
        }
    }

    /// A thumbnail the worker made for the card `path`: shown, unless the
    /// file changed since it was asked for.
    pub fn accept(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        generation: u64,
        img: Option<image::RgbaImage>,
    ) {
        if self.key(&path)
            != (Key::File {
                path: path.clone(),
                generation,
            })
        {
            return;
        }
        let tex = img.map(|img| {
            to_texture(
                ctx,
                &format!("lib-{}", path.display()),
                &img,
                TextureOptions::LINEAR,
            )
        });
        self.thumbs.insert(path, tex);
    }

    /// The Library, with `ed` for its thumbnail worker and the captures
    /// open in it (a card whose file is open is drawn from the open copy:
    /// no second load of a capture the editor holds).
    pub fn show(
        &mut self,
        ui: &mut Ui,
        lib: Option<&Library>,
        ed: &mut Editor,
    ) -> Option<LibraryAction> {
        let pal = Palette::get(ui.ctx());
        let mut action = None;
        let Some(lib) = lib else {
            ui.centered_and_justified(|ui| ui.label("The library folder could not be opened."));
            return None;
        };
        // Before the search box, which gives up the focus on Enter.
        let focused = ui.memory(|m| m.focused());
        let typing = ui.ctx().text_edit_focused();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            ui.heading("Library");
            ui.add_space(16.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Search by name, app or tag")
                    .desired_width(260.0),
            );
            let count = match self.selected.len() {
                0 => format!("{} captures", lib.entries().len()),
                n => format!("{} captures, {n} selected", lib.entries().len()),
            };
            ui.label(egui::RichText::new(count).color(pal.text_dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                if ui.button("Open Library Folder").clicked() {
                    action = Some(LibraryAction::RevealFolder);
                }
            });
        });
        ui.separator();
        let entries: Vec<_> = lib.search(&self.query).into_iter().cloned().collect();
        let order: Vec<PathBuf> = entries.iter().map(|e| lib.path_of(e)).collect();
        // Captures that were deleted or no longer match leave the selection.
        self.selected.retain(|p| order.contains(p));
        // Keys, unless a text field (the search box) has them, or a dialog or
        // a menu is over the Library: Ctrl+A picks every capture shown, Enter
        // opens the picked ones, Delete deletes them, Esc lets go of them.
        // Enter on a focused button is the button's
        // (`library_keys_under_a_card_menu_leave_the_picks_alone`).
        if !typing && !ed.covered {
            let (all, open, delete, none) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::A),
                    focused.is_none() && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Delete),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                )
            });
            if all {
                self.selected.select_all(&order);
            }
            if none {
                self.selected.clear();
            }
            if open && !self.selected.is_empty() {
                action = Some(LibraryAction::Open(self.selected.items().to_vec()));
            }
            if delete && !self.selected.is_empty() {
                action = Some(LibraryAction::Delete(self.selected.items().to_vec()));
            }
        }
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let ctx = ui.ctx().clone();
        // Cards in view still without a thumbnail, in card order: the
        // worker makes them in this order, and drops queued ones no longer in
        // view. Loaded and drawn here, three a frame, a large capture froze
        // the window (`the_tray_and_the_library_make_thumbnails_off_the_ui_thread`).
        let mut wanted: Vec<PathBuf> = Vec::new();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(12.0, 12.0);
                    for (e, path) in entries.iter().zip(&order) {
                        let path = path.clone();
                        let (rect, resp) =
                            ui.allocate_exact_size(vec2(CARD, CARD + 34.0), Sense::click());
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        if !self.thumbs.contains_key(&path) {
                            wanted.push(path.clone());
                        }
                        let selected = self.selected.contains(&path);
                        resp.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Button,
                                true,
                                selected,
                                format!("Capture {}", e.file),
                            )
                        });
                        let p = ui.painter();
                        p.rect_filled(
                            rect,
                            8,
                            if selected {
                                pal.accent_soft
                            } else if resp.hovered() {
                                pal.hover
                            } else {
                                pal.panel
                            },
                        );
                        p.rect_stroke(
                            rect,
                            8,
                            if selected {
                                Stroke::new(2.0, pal.accent)
                            } else {
                                Stroke::new(1.0, pal.border)
                            },
                            StrokeKind::Inside,
                        );
                        crate::dropdown::focus_mark(ui, rect.shrink(3.0), &resp);
                        let img_area = Rect::from_min_size(
                            rect.min + vec2(8.0, 8.0),
                            vec2(CARD - 16.0, CARD - 16.0),
                        );
                        if let Some(Some(tex)) = self.thumbs.get(&path) {
                            let sz = tex.size_vec2();
                            let s = (img_area.width() / sz.x)
                                .min(img_area.height() / sz.y)
                                .min(1.0);
                            let r = Rect::from_center_size(img_area.center(), sz * s);
                            p.image(
                                tex.id(),
                                r,
                                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        }
                        p.text(
                            pos2(rect.min.x + 8.0, rect.max.y - 26.0),
                            Align2::LEFT_CENTER,
                            crate::dates::Dates::get(ui.ctx()).date_and_time(&e.created),
                            FontId::proportional(12.0),
                            pal.text,
                        );
                        let sub = format!(
                            "{}×{}  {}",
                            e.width,
                            e.height,
                            e.source.clone().unwrap_or_default()
                        );
                        let sub: String = sub.chars().take(28).collect();
                        p.text(
                            pos2(rect.min.x + 8.0, rect.max.y - 11.0),
                            Align2::LEFT_CENTER,
                            sub,
                            FontId::proportional(11.0),
                            pal.text_dim,
                        );
                        // Enter on a card the keyboard is on opens it, and
                        // the others picked with it.
                        if resp.has_focus() && !ed.covered && enter {
                            if !selected {
                                self.selected.select_only(path.clone());
                            }
                            action = Some(LibraryAction::Open(self.selected.items().to_vec()));
                        } else if resp.clicked() {
                            let m = crate::multi_select::click_modifiers(ui.ctx());
                            self.selected
                                .click(path.clone(), &order, m.command, m.shift);
                        }
                        if resp.double_clicked() {
                            self.selected.select_only(path.clone());
                            action = Some(LibraryAction::Open(vec![path.clone()]));
                        }
                        if resp.secondary_clicked() {
                            // A right-click outside the selection picks that one.
                            self.selected.context(&path);
                        }
                        let picked = self.selected.items().to_vec();
                        crate::dropdown::context_menu(&resp, |ui| {
                            let n = picked.len();
                            let (open, delete) = if n > 1 {
                                (
                                    format!("Open {n} in Editor"),
                                    format!("Delete {n} Captures"),
                                )
                            } else {
                                ("Open in Editor".to_owned(), "Delete".to_owned())
                            };
                            if ui.button(open).clicked() {
                                action = Some(LibraryAction::Open(picked.clone()));
                            }
                            if let [one] = &picked[..]
                                && ui.button("Copy").clicked()
                            {
                                action = Some(LibraryAction::Copy(one.clone()));
                            }
                            if ui.button(delete).clicked() {
                                action = Some(LibraryAction::Delete(picked.clone()));
                            }
                        });
                    }
                    if entries.is_empty() {
                        ui.label(
                            egui::RichText::new(
                                "No captures yet. Click Capture to take your first one.",
                            )
                            .color(pal.text_dim),
                        );
                    }
                });
            });
        self.request_thumbnails(&ctx, ed, &wanted);
        action
    }

    fn request_thumbnails(&self, ctx: &egui::Context, ed: &mut Editor, wanted: &[PathBuf]) {
        let open: Vec<(PathBuf, Document)> = wanted
            .iter()
            .filter_map(|p| {
                let t = ed.tabs.iter().find(|t| t.path.as_ref() == Some(p))?;
                Some((p.clone(), t.doc.clone()))
            })
            .collect();
        let Some(t) = ed.thumbnailer(ctx) else {
            return;
        };
        t.retain_files(wanted);
        let side = (CARD * 1.5) as u32;
        for p in wanted {
            let key = self.key(p);
            if t.pending(&key) {
                continue;
            }
            let source = match open.iter().find(|(q, _)| q == p) {
                Some((_, doc)) => Source::Doc(doc.clone()),
                None => Source::File(p.clone()),
            };
            t.request(key, source, (side, side));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A thumbnail asked for before the card's file was saved, renamed or
    /// deleted arrives out of date and is not shown; the one asked for
    /// after is.
    #[test]
    fn a_thumbnail_from_before_a_save_is_dropped() {
        let ctx = egui::Context::default();
        let mut v = LibraryView::default();
        let p = PathBuf::from("card.peekture");
        let img = || Some(image::RgbaImage::new(4, 4));
        v.invalidate(&p);
        v.accept(&ctx, p.clone(), 0, img());
        assert_eq!(v.thumbnails(), 0, "out of date");
        v.accept(&ctx, p.clone(), 1, img());
        assert_eq!(v.thumbnails(), 1);
    }
}
