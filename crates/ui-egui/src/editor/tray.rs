//! Recent Captures tray: thumbnails of open captures along the bottom.

use super::{Editor, to_texture};
use crate::theme::Palette;
use egui::{
    Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, TextureOptions, Ui, pos2, vec2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Close(usize),
    Open,
    NewImage,
    FromClipboard,
    /// Paste capture `src` into the active capture as a layer.
    Combine(usize),
}

const THUMB: f32 = 72.0;

fn ensure_thumb(ctx: &egui::Context, ed: &mut Editor, i: usize) {
    let tab = &mut ed.tabs[i];
    if tab.thumb.as_ref().is_some_and(|(v, _)| *v == tab.version) {
        return;
    }
    // Throttle: thumbnails refresh at most once a second, and not mid-drag.
    if tab.thumb.is_some() {
        let recent = tab
            .thumb_updated
            .is_some_and(|t| t.elapsed().as_secs_f32() < 1.0);
        if recent || ctx.input(|i| i.pointer.any_down()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(1000));
            return;
        }
    }
    tab.thumb_updated = Some(std::time::Instant::now());
    let img = snapcraft_render::render(&tab.doc, &Default::default()).image;
    let (w, h) = img.dimensions();
    let s = (THUMB * 2.0 / w.max(h) as f32).min(1.0);
    let small = image::imageops::thumbnail(
        &img,
        ((w as f32 * s) as u32).max(1),
        ((h as f32 * s) as u32).max(1),
    );
    let tex = to_texture(ctx, &format!("thumb-{i}"), &small, TextureOptions::LINEAR);
    tab.thumb = Some((tab.version, tex));
}

pub fn show(ui: &mut Ui, ed: &mut Editor) -> Option<TrayAction> {
    let pal = Palette::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let mut action = None;
    egui::ScrollArea::horizontal()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for i in 0..ed.tabs.len() {
                    ensure_thumb(&ctx, ed, i);
                    let active = ed.active == Some(i);
                    let (rect, resp) = ui.allocate_exact_size(
                        vec2(THUMB + 12.0, THUMB + 12.0),
                        Sense::click_and_drag(),
                    );
                    let p = ui.painter();
                    if active {
                        p.rect_filled(rect, 6, pal.accent_soft);
                        p.rect_stroke(rect, 6, Stroke::new(2.0, pal.accent), StrokeKind::Inside);
                    } else if resp.hovered() {
                        p.rect_filled(rect, 6, pal.hover);
                    }
                    if let Some((_, tex)) = &ed.tabs[i].thumb {
                        let sz = tex.size_vec2();
                        let s = (THUMB / sz.x.max(sz.y)).min(1.0);
                        let r = Rect::from_center_size(rect.center(), sz * s);
                        p.rect_filled(r.expand(1.0), 0, Color32::from_black_alpha(40));
                        p.image(
                            tex.id(),
                            r,
                            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    if ed.tabs[i].dirty {
                        p.circle_filled(rect.right_top() + vec2(-8.0, 8.0), 4.0, pal.accent);
                    }
                    let title = ed.tabs[i].title();
                    let resp = resp.on_hover_text(format!(
                        "{title}\n{} × {} px\nDrag onto the canvas to combine",
                        ed.tabs[i].doc.width(),
                        ed.tabs[i].doc.height()
                    ));
                    if resp.clicked() {
                        ed.activate(i);
                    }
                    if resp.drag_stopped() && !active {
                        // Dropped above the tray → combine into the active capture.
                        if ctx
                            .pointer_latest_pos()
                            .is_some_and(|pp| pp.y < ui.min_rect().top())
                        {
                            action = Some(TrayAction::Combine(i));
                        }
                    }
                    if resp.dragged() && !active {
                        if let Some(pp) = ctx.pointer_latest_pos() {
                            ctx.set_cursor_icon(egui::CursorIcon::Copy);
                            let layer = egui::LayerId::new(
                                egui::Order::Tooltip,
                                egui::Id::new("tray-drag"),
                            );
                            ctx.layer_painter(layer).rect_filled(
                                Rect::from_center_size(pp, vec2(40.0, 30.0)),
                                4,
                                pal.accent.gamma_multiply(0.5),
                            );
                        }
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Close").clicked() {
                            action = Some(TrayAction::Close(i));
                        }
                    });
                }
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(THUMB * 0.6, THUMB + 12.0), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 6, pal.hover);
                }
                crate::icons::paint(
                    ui.painter(),
                    Rect::from_center_size(rect.center(), vec2(22.0, 22.0)),
                    crate::icons::Icon::Plus,
                    pal.icon,
                );
                let resp =
                    resp.on_hover_text("New image, open a file, or paste from the clipboard");
                egui::Popup::menu(&resp).show(|ui| {
                    ui.set_min_width(200.0);
                    if ui.button("New Image…	Ctrl+Shift+N").clicked() {
                        action = Some(TrayAction::NewImage);
                    }
                    if ui.button("Open File…	Ctrl+O").clicked() {
                        action = Some(TrayAction::Open);
                    }
                    if ui.button("New from Clipboard	Ctrl+Shift+V").clicked() {
                        action = Some(TrayAction::FromClipboard);
                    }
                });
                if ed.tabs.is_empty() {
                    ui.painter().text(
                        rect.right_center() + vec2(12.0, 0.0),
                        Align2::LEFT_CENTER,
                        "Recent captures appear here",
                        FontId::proportional(12.0),
                        pal.text_dim,
                    );
                }
            });
        });
    action
}
