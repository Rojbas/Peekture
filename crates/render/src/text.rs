//! Text shaping and rasterization (cosmic-text).

use crate::pixels::blend_premul;
use cosmic_text::{Align, Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use peekture_doc::{Color, Rect, Style};
use std::sync::{Mutex, OnceLock};
use tiny_skia::Pixmap;

/// Process-wide font database + glyph cache. Loading system fonts is slow,
/// so it happens once, lazily.
pub struct TextEngine {
    fonts: FontSystem,
    cache: SwashCache,
}

impl TextEngine {
    pub fn global() -> &'static Mutex<TextEngine> {
        static ENGINE: OnceLock<Mutex<TextEngine>> = OnceLock::new();
        ENGINE.get_or_init(|| {
            Mutex::new(TextEngine {
                fonts: FontSystem::new(),
                cache: SwashCache::new(),
            })
        })
    }

    /// Names of installed font families, sorted and de-duplicated.
    pub fn families(&mut self) -> Vec<String> {
        let mut v: Vec<String> = self
            .fonts
            .db()
            .faces()
            .filter_map(|f| f.families.first().map(|(n, _)| n.clone()))
            .collect();
        v.sort();
        v.dedup();
        v
    }

    fn layout(&mut self, text: &str, style: &Style, width: Option<f32>, align: Align) -> Buffer {
        let size = style.font_size.max(4.0);
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size, size * LINE_HEIGHT));
        buffer.set_size(width, None);
        let mut attrs = Attrs::new().family(Family::Name(&style.font_family));
        if style.bold {
            attrs = attrs.weight(Weight::BOLD);
        }
        if style.italic {
            attrs = attrs.style(cosmic_text::Style::Italic);
        }
        buffer.set_text(text, &attrs, Shaping::Advanced, Some(align));
        buffer.shape_until_scroll(&mut self.fonts, false);
        buffer
    }
}

/// The font file the renderer uses for `style` (family, bold, italic), and
/// the face's index in it: the text editor loads the same face, so text
/// looks the same while it is typed. `None` when no installed font matches.
pub fn font_data(style: &Style) -> Option<(Vec<u8>, u32)> {
    use cosmic_text::fontdb::{
        Family as DbFamily, Query, Stretch, Style as DbStyle, Weight as DbWeight,
    };
    let eng = TextEngine::global()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let db = eng.fonts.db();
    let query = Query {
        families: &[DbFamily::Name(&style.font_family), DbFamily::SansSerif],
        weight: if style.bold {
            DbWeight::BOLD
        } else {
            DbWeight::NORMAL
        },
        stretch: Stretch::Normal,
        style: if style.italic {
            DbStyle::Italic
        } else {
            DbStyle::Normal
        },
    };
    let id = db.query(&query)?;
    db.with_face_data(id, |data, index| (data.to_vec(), index))
}

/// Line height the renderer uses, as a multiple of the font size.
pub const LINE_HEIGHT: f32 = 1.25;

fn buffer_size(buffer: &Buffer) -> (f32, f32) {
    let mut w: f32 = 0.0;
    let mut h: f32 = 0.0;
    for run in buffer.layout_runs() {
        w = w.max(run.line_w);
        h = h.max(run.line_top + run.line_height);
    }
    (w, h)
}

/// Size of `text` laid out with `style`, wrapping at `max_width` if given.
pub fn measure_text(text: &str, style: &Style, max_width: Option<f32>) -> (f32, f32) {
    let mut eng = TextEngine::global()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let buffer = eng.layout(text, style, max_width, Align::Left);
    buffer_size(&buffer)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextAlign {
    TopLeft,
    Center,
}

/// Draw `text` inside `rect` (wrapping to its width) with the style's text color.
pub(crate) fn draw_text(pm: &mut Pixmap, text: &str, rect: Rect, style: &Style, align: TextAlign) {
    draw_text_color(pm, text, rect, style, align, style.text_color);
}

pub(crate) fn draw_text_color(
    pm: &mut Pixmap,
    text: &str,
    rect: Rect,
    style: &Style,
    align: TextAlign,
    color: Color,
) {
    if text.is_empty() || color.a == 0 {
        return;
    }
    let mut guard = TextEngine::global()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let eng = &mut *guard;
    let r = rect.normalized();
    let width = r.width().max(1.0);
    let h_align = if align == TextAlign::Center {
        Align::Center
    } else {
        Align::Left
    };
    let mut buffer = eng.layout(text, style, Some(width), h_align);
    let (_, th) = buffer_size(&buffer);
    // Centered text that does not fit starts at the top, so its beginning
    // stays visible and the overflow is clipped at the bottom.
    let oy = match align {
        TextAlign::TopLeft => r.min.y,
        TextAlign::Center if th > r.height() => r.min.y,
        TextAlign::Center => r.min.y + (r.height() - th) * 0.5,
    };
    // Clip glyphs to the text box (overflowing text is hidden, not spilled).
    let (cx0, cy0) = (r.min.x.floor() as i32, r.min.y.floor() as i32);
    let (cx1, cy1) = (r.max.x.ceil() as i32, r.max.y.ceil() as i32);
    let ox = r.min.x;
    // The colour's own alpha only: the object's opacity is applied to its
    // whole layer, text included (`text_takes_the_object_opacity_once`).
    let alpha = color.a;
    let text_color = cosmic_text::Color::rgba(color.r, color.g, color.b, 255);
    let (pw, ph) = (pm.width() as i32, pm.height() as i32);
    let data = pm.data_mut();
    buffer.draw(
        &mut eng.fonts,
        &mut eng.cache,
        text_color,
        |x, y, w, h, c| {
            let cov = c.a();
            if cov == 0 {
                return;
            }
            let rgba = [c.r(), c.g(), c.b(), alpha];
            let bx = ox.round() as i32 + x;
            let by = oy.round() as i32 + y;
            for yy in by.max(0).max(cy0)..(by + h as i32).min(ph).min(cy1) {
                for xx in bx.max(0).max(cx0)..(bx + w as i32).min(pw).min(cx1) {
                    let i = (yy * pw + xx) as usize * 4;
                    if let Some(px) = data.get_mut(i..i + 4).and_then(|p| p.first_chunk_mut()) {
                        blend_premul(px, rgba, cov);
                    }
                }
            }
        },
    );
}
