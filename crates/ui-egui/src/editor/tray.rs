//! Recent Captures tray: thumbnails of open captures along the bottom.

use super::{Editor, to_texture};
use crate::dates::Dates;
use crate::settings::TraySize;
use crate::theme::Palette;
use crate::thumbs::{Key, Source};
use egui::{
    Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, TextureOptions, Ui, pos2, vec2,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Close(usize),
    /// Close these captures (several picked).
    CloseMany(Vec<usize>),
    /// Paste capture `src` into the active capture as a layer.
    Combine(usize),
    CloseAll,
    /// Close every capture but these.
    CloseOthers(Vec<usize>),
    Copy(usize),
    /// Paste into this capture.
    Paste(usize),
    Rename(usize),
    Duplicate(usize),
    Delete(usize),
    /// Move these captures' files to the Recycle Bin.
    DeleteMany(Vec<usize>),
    OpenLocation(usize),
    Details(usize),
    Size(TraySize),
    Library,
}

/// Thumbnails are rendered at this size and shown smaller as needed.
const THUMB_W: f32 = 160.0;
const THUMB_H: f32 = 88.0;
const GAP: f32 = 6.0;

fn ensure_thumb(ctx: &egui::Context, ed: &mut Editor, i: usize) {
    let Some(tab) = ed.tabs.get_mut(i) else {
        return;
    };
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
    // Made by the worker, small, off the UI thread: drawn here it froze the
    // window for as long as a large capture took to draw
    // (`the_tray_and_the_library_make_thumbnails_off_the_ui_thread`). The old
    // thumbnail stays until the new one arrives ([`accept_thumbnail`]).
    let key = Key::Tab {
        id: tab.id,
        version: tab.version,
    };
    let doc = tab.doc.clone();
    tab.thumb_updated = Some(std::time::Instant::now());
    // Text being typed or objects dragged: the old thumbnail stays.
    if Some(i) == ed.active && (ed.text_edit.is_some() || ed.cache.live.is_some()) {
        return;
    }
    if let Some(t) = ed.thumbnailer(ctx)
        && !t.pending(&key)
    {
        // Twice the shown size, for sharp thumbnails on high-DPI screens.
        let max = ((2.0 * THUMB_W) as u32, (2.0 * THUMB_H) as u32);
        t.request(key, Source::Doc(doc), max);
    }
}

/// Show a thumbnail the worker made for the capture `id` at `version`,
/// unless the capture is closed or shows a newer one already.
pub fn accept_thumbnail(
    ctx: &egui::Context,
    ed: &mut Editor,
    id: u64,
    version: u64,
    img: &image::RgbaImage,
) {
    let Some(tab) = ed.tabs.iter_mut().find(|t| t.id == id) else {
        return;
    };
    if tab.thumb.as_ref().is_some_and(|(v, _)| *v >= version) || version > tab.version {
        return;
    }
    let tex = to_texture(ctx, &format!("thumb-{id}"), img, TextureOptions::LINEAR);
    tab.thumb = Some((version, tex));
}

/// "PNG", "JPG", "PEEK" (editable) … from the file type; none for
/// captures that are not saved yet.
fn type_badge(path: Option<&std::path::Path>) -> Option<String> {
    let ext = path?.extension()?.to_string_lossy().to_uppercase();
    match ext.as_str() {
        "PEEKTURE" => Some("PEEK".into()),
        "JPEG" => Some("JPG".into()),
        "TIFF" => Some("TIF".into()),
        _ => Some(ext),
    }
}

/// Hover text: name, file size, date, dimensions.
fn details(tab: &super::Tab, dates: &Dates) -> String {
    let mut s = format!("Name: {}", tab.title());
    if let Some(meta) = tab.path.as_ref().and_then(|p| std::fs::metadata(p).ok()) {
        s += &format!("\nSize: {:.2} KB", meta.len() as f64 / 1024.0);
        if let Ok(t) = meta.modified() {
            let t = peekture_library::time::local(t);
            s += &format!("\nDate: {}", dates.date_and_time(&t));
        }
    }
    s += &format!(
        "\nDimensions: {} × {}\nDrag onto the canvas to combine",
        tab.doc.width(),
        tab.doc.height()
    );
    s
}

/// "Library" as a raised white box with its icon, like the reference app's tray.
fn library_button(ui: &mut Ui) -> egui::Response {
    let pal = Palette::get(ui.ctx());
    let font = FontId::proportional(14.0);
    let galley = ui
        .painter()
        .layout_no_wrap("Library".into(), font, pal.text);
    let size = vec2(16.0 + 18.0 + 10.0 + galley.size().x + 20.0, 36.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Library"));
    let p = ui.painter();
    let fill = if resp.hovered() {
        pal.hover
    } else {
        ui.visuals().extreme_bg_color
    };
    let shadow = egui::epaint::Shadow {
        offset: [0, 1],
        blur: 3,
        spread: 0,
        color: Color32::from_black_alpha(35),
    };
    p.add(shadow.as_shape(rect, 3));
    p.rect_filled(rect, 3, fill);
    p.rect_stroke(rect, 3, Stroke::new(1.0, pal.border), StrokeKind::Inside);
    let icon = Rect::from_center_size(rect.left_center() + vec2(25.0, 0.0), vec2(18.0, 18.0));
    crate::icons::paint(p, icon, crate::icons::Icon::Library, pal.icon);
    p.galley(
        pos2(rect.left() + 44.0, rect.center().y - galley.size().y / 2.0),
        galley,
        pal.text,
    );
    resp
}

pub fn show(ui: &mut Ui, ed: &mut Editor, size: TraySize) -> Option<TrayAction> {
    let (tw, th) = size.thumb();
    let cell = vec2(tw + 6.0, th + 6.0);
    let pal = Palette::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let mut action = None;
    // The strip's order (newest first) by tab id, for Shift+click runs.
    let order: Vec<u64> = ed.tabs.iter().rev().map(|t| t.id).collect();
    ed.tray_selection.retain(|id| order.contains(id));
    // Another capture becoming active (a new capture, a switch) starts the
    // selection afresh, as does nothing being picked (all picked closed).
    // Not added back every frame: a right-click on another capture picks
    // that one alone, and its menu offered to close the shown one too
    // (`a_right_click_on_another_capture_acts_on_that_one_alone`).
    let shown_id = egui::Id::new("tray-shown-capture");
    let active = ed.active.and_then(|i| ed.tabs.get(i)).map(|t| t.id);
    let before = ctx.data(|d| d.get_temp::<Option<u64>>(shown_id)).flatten();
    if let Some(active) = active
        && (before != Some(active) || ed.tray_selection.is_empty())
    {
        ed.tray_selection.select_only(active);
    }
    ctx.data_mut(|d| d.insert_temp(shown_id, active));
    // The wheel scrolls the strip sideways, without Shift.
    ui.style_mut().always_scroll_the_only_direction = true;
    egui::ScrollArea::horizontal()
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                // Newest first: captures are appended, so walk them backwards.
                for i in (0..ed.tabs.len()).rev() {
                    ensure_thumb(&ctx, ed, i);
                    let Some(t) = ed.tabs.get(i) else {
                        continue;
                    };
                    let has_file = t.path.is_some();
                    let active = ed.active == Some(i);
                    let id = t.id;
                    let picked = ed.tray_selection.contains(&id);
                    let (rect, resp) = ui.allocate_exact_size(cell, Sense::click_and_drag());
                    let name = format!("{} ({} × {})", t.title(), t.doc.width(), t.doc.height());
                    resp.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::Button,
                            true,
                            active || picked,
                            &name,
                        )
                    });
                    let p = ui.painter();
                    if resp.hovered() && !active {
                        p.rect_filled(rect, 4, pal.hover);
                    }
                    if let Some((_, tex)) = &t.thumb {
                        // The image fills the cell, like the reference app's: centred across,
                        // from its top down, whatever does not fit is cut off.
                        let r = rect.shrink(3.0);
                        let sz = tex.size_vec2();
                        let s = (r.width() / sz.x).max(r.height() / sz.y);
                        let (u, v) = (r.width() / (sz.x * s), r.height() / (sz.y * s));
                        p.image(
                            tex.id(),
                            r,
                            Rect::from_min_max(pos2(0.5 - u / 2.0, 0.0), pos2(0.5 + u / 2.0, v)),
                            Color32::WHITE,
                        );
                        // Where a white one ends on the white tray.
                        p.rect_stroke(r, 0, Stroke::new(1.0, pal.border), StrokeKind::Outside);
                    }
                    if active {
                        p.rect_stroke(rect, 4, Stroke::new(3.0, pal.accent), StrokeKind::Inside);
                    } else if picked {
                        // Picked along with the active one: a lighter frame.
                        p.rect_filled(rect, 4, pal.accent.gamma_multiply(0.12));
                        p.rect_stroke(
                            rect,
                            4,
                            Stroke::new(2.0, pal.accent.gamma_multiply(0.7)),
                            StrokeKind::Inside,
                        );
                    }
                    if let Some(badge) = type_badge(t.path.as_deref()) {
                        // The reference app's badge: an image icon and the type in bold.
                        let galley = p.layout_no_wrap(
                            badge.clone(),
                            FontId::proportional(11.0),
                            Color32::WHITE,
                        );
                        let b = Rect::from_min_size(
                            rect.left_bottom() + vec2(4.0, -galley.size().y - 7.0),
                            galley.size() + vec2(20.0, 2.0),
                        );
                        p.rect_filled(b, 2, Color32::from_black_alpha(190));
                        crate::icons::paint(
                            p,
                            Rect::from_min_size(
                                b.min + vec2(2.0, 1.0),
                                vec2(13.0, b.height() - 2.0),
                            ),
                            crate::icons::Icon::Image,
                            Color32::WHITE,
                        );
                        super::props::bold_text(
                            p,
                            b.min + vec2(16.0, 1.0),
                            Align2::LEFT_TOP,
                            &badge,
                            11.0,
                            Color32::WHITE,
                        );
                    }
                    if t.unsaved() {
                        // Unsaved changes: the reference app's orange disc with a white ✱.
                        let c = rect.left_top() + vec2(7.0, 7.0);
                        p.circle_filled(c, 7.0, Color32::from_rgb(232, 150, 40));
                        for k in 0..3 {
                            let a = k as f32 * std::f32::consts::PI / 3.0;
                            let d = vec2(a.cos(), a.sin()) * 4.0;
                            p.line_segment([c - d, c + d], Stroke::new(1.3, Color32::WHITE));
                        }
                    }
                    // A close "×" in the corner while the pointer is over the cell.
                    if resp.contains_pointer() {
                        let x = Rect::from_center_size(
                            rect.right_top() + vec2(-8.0, 8.0),
                            vec2(14.0, 14.0),
                        );
                        let xr = ui.interact(x, ui.id().with(("tray-close", i)), Sense::click());
                        let fill = if xr.hovered() {
                            pal.capture_red
                        } else {
                            Color32::from_black_alpha(150)
                        };
                        ui.painter().circle_filled(x.center(), 7.0, fill);
                        crate::icons::paint(
                            ui.painter(),
                            x.shrink(3.0),
                            crate::icons::Icon::Close,
                            Color32::WHITE,
                        );
                        if xr.on_hover_text("Close").clicked() {
                            action = Some(TrayAction::Close(i));
                        }
                    }
                    // Only while it is pointed at: `details` asks the disk
                    // about the file.
                    let resp = resp.on_hover_ui(|ui| {
                        ui.set_max_width(ui.spacing().tooltip_width);
                        ui.label(details(t, &Dates::get(ui.ctx())));
                    });
                    if resp.clicked() && action.is_none() {
                        let m = crate::multi_select::click_modifiers(ui.ctx());
                        if m.command || m.shift {
                            // Ctrl/Shift pick more captures; the shown one stays.
                            ed.tray_selection.click(id, &order, m.command, m.shift);
                            if let Some(shown) = ed.active.and_then(|k| ed.tabs.get(k)) {
                                ed.tray_selection.add(shown.id);
                            }
                        } else {
                            ed.activate(i);
                            ed.tray_selection.select_only(id);
                        }
                    }
                    if resp.secondary_clicked() {
                        // A right-click outside the selection picks that one.
                        ed.tray_selection.context(&id);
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
                    if resp.dragged()
                        && !active
                        && let Some(pp) = ctx.pointer_latest_pos()
                    {
                        ctx.set_cursor_icon(egui::CursorIcon::Copy);
                        let layer =
                            egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("tray-drag"));
                        ctx.layer_painter(layer).rect_filled(
                            Rect::from_center_size(pp, vec2(40.0, 30.0)),
                            4,
                            pal.accent.gamma_multiply(0.5),
                        );
                    }
                    let count = ed.tabs.len();
                    // The menu acts on every picked capture (tab indices).
                    let many: Vec<usize> = if ed.tray_selection.contains(&id) {
                        ed.tray_selection
                            .items()
                            .iter()
                            .filter_map(|p| ed.tabs.iter().position(|t| t.id == *p))
                            .collect()
                    } else {
                        vec![i]
                    };
                    let n = many.len();
                    let one = n == 1;
                    let any_file = many
                        .iter()
                        .any(|k| ed.tabs.get(*k).is_some_and(|t| t.path.is_some()));
                    crate::dropdown::context_menu(&resp, |ui| {
                        ui.set_min_width(240.0);
                        let item = |ui: &mut Ui, text: &str, enabled: bool| {
                            ui.add_enabled(enabled, crate::theme::menu_item(text))
                                .clicked()
                        };
                        let mut pick = |a| action = Some(a);
                        if one {
                            if item(ui, "Close\tCtrl+W", true) {
                                pick(TrayAction::Close(i));
                            }
                        } else if item(ui, &format!("Close {n} Captures"), true) {
                            pick(TrayAction::CloseMany(many.clone()));
                        }
                        if item(ui, "Close All", true) {
                            pick(TrayAction::CloseAll);
                        }
                        if item(ui, "Close Other Captures", count > n) {
                            pick(TrayAction::CloseOthers(many.clone()));
                        }
                        ui.separator();
                        // Copy, Paste, Rename, Duplicate act on one capture only.
                        if item(ui, "Copy", one) {
                            pick(TrayAction::Copy(i));
                        }
                        if item(ui, "Paste", one) {
                            pick(TrayAction::Paste(i));
                        }
                        if item(ui, "Rename\tF2", one) {
                            pick(TrayAction::Rename(i));
                        }
                        if item(ui, "Duplicate\tCtrl+Shift+D", one) {
                            pick(TrayAction::Duplicate(i));
                        }
                        if one {
                            if item(ui, "Delete\tCtrl+Del", has_file) {
                                pick(TrayAction::Delete(i));
                            }
                        } else if item(ui, &format!("Delete {n} Captures"), any_file) {
                            pick(TrayAction::DeleteMany(many.clone()));
                        }
                        crate::roadmap::LIBRARY.menu_item(ui, "Pin Item", "Ctrl+Shift+P");
                        ui.separator();
                        if item(ui, "Open File Location", one && has_file) {
                            pick(TrayAction::OpenLocation(i));
                        }
                        if item(ui, "Details", one) {
                            pick(TrayAction::Details(i));
                        }
                        ui.separator();
                        crate::roadmap::TEMPLATES.menu_item(ui, "Apply Template…", "Ctrl+Alt+C");
                        ui.separator();
                        ui.menu_button("Thumbnail Size", |ui| {
                            for s in TraySize::ALL {
                                if crate::theme::radio(ui, s == size, s.name()).clicked() {
                                    pick(TrayAction::Size(s));
                                }
                            }
                        });
                    });
                }
                ui.add_space(4.0);
                let lib = library_button(ui).on_hover_text("Browse all your captures");
                let rect = lib.rect;
                if lib.clicked() {
                    action = Some(TrayAction::Library);
                }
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

#[cfg(test)]
mod tests {
    use super::type_badge;
    use std::path::Path;

    #[test]
    fn badges_name_the_image_type_of_opened_files_only() {
        assert_eq!(
            type_badge(Some(Path::new("a/b.png"))).as_deref(),
            Some("PNG")
        );
        assert_eq!(
            type_badge(Some(Path::new("x.jpeg"))).as_deref(),
            Some("JPG")
        );
        assert_eq!(
            type_badge(Some(Path::new("c.peekture"))).as_deref(),
            Some("PEEK")
        );
        assert_eq!(type_badge(None), None);
    }
}
