//! Library view: browse, search and reopen every capture.

use crate::editor::to_texture;
use crate::multi_select::MultiSelect;
use crate::theme::Palette;
use egui::{
    Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui,
    pos2, vec2,
};
use snapcraft_library::Library;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Default)]
pub struct LibraryView {
    pub query: String,
    thumbs: HashMap<PathBuf, Option<TextureHandle>>,
    /// The picked captures (click, Ctrl+click, Shift+click, Ctrl+A).
    pub selected: MultiSelect<PathBuf>,
}

pub enum LibraryAction {
    /// Open these captures in the editor (the last one is shown).
    Open(Vec<PathBuf>),
    /// Delete these captures from the Library.
    Delete(Vec<PathBuf>),
    RevealFolder,
}

const CARD: f32 = 168.0;

impl LibraryView {
    pub fn invalidate(&mut self, p: &PathBuf) {
        self.thumbs.remove(p);
    }

    pub fn show(&mut self, ui: &mut Ui, lib: Option<&Library>) -> Option<LibraryAction> {
        let pal = Palette::get(ui.ctx());
        let mut action = None;
        let Some(lib) = lib else {
            ui.centered_and_justified(|ui| ui.label("The library folder could not be opened."));
            return None;
        };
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
        // Keys, unless a text field (the search box) has them: Ctrl+A picks
        // every capture shown, Enter opens the picked ones, Delete deletes
        // them, Esc lets go of them.
        if !ui.ctx().text_edit_focused() && !modal_open(ui.ctx()) {
            let (all, open, delete, none) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::A),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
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
        let ctx = ui.ctx().clone();
        let mut loaded_this_frame = 0;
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
                        if !self.thumbs.contains_key(&path) && loaded_this_frame < 3 {
                            loaded_this_frame += 1;
                            let tex = snapcraft_io::load(&path).ok().map(|doc| {
                                let img = snapcraft_render::render(&doc, &Default::default()).image;
                                let (w, h) = img.dimensions();
                                let s = (CARD * 1.5 / w.max(h) as f32).min(1.0);
                                let small = image::imageops::thumbnail(
                                    &img,
                                    ((w as f32 * s) as u32).max(1),
                                    ((h as f32 * s) as u32).max(1),
                                );
                                to_texture(
                                    &ctx,
                                    &format!("lib-{}", e.file),
                                    &small,
                                    TextureOptions::LINEAR,
                                )
                            });
                            self.thumbs.insert(path.clone(), tex);
                        } else if !self.thumbs.contains_key(&path) {
                            ctx.request_repaint();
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
                            e.created.format("%b %d, %Y  %H:%M").to_string(),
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
                        if resp.clicked() {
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
                        resp.context_menu(|ui| {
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
        action
    }
}

/// A dialog is open over the Library: its keys are the dialog's.
fn modal_open(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.top_modal_layer().is_some())
}
