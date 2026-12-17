//! Text shaping and rasterization (cosmic-text).

use crate::pixels::blend_premul;
use cosmic_text::{Align, Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use peekture_doc::{Color, Rect, Style};
use std::sync::{Mutex, OnceLock};
use tiny_skia::{Pixmap, Transform};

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

/// The largest glyph drawn, in pixels: 64 MB of coverage for one glyph.
/// Far above the text sizes commands allow (1000), so that a Question
/// stamp drawn several thousand pixels tall on a large image still shows.
const MAX_GLYPH_PX: f32 = 8192.0;

/// The largest text box drawn, in pixels a side: glyph positions stay far
/// inside i32 (far above any image, `MAX_SIDE`).
const MAX_TEXT_BOX_PX: f32 = (1u32 << 30) as f32;

/// Draw `text` inside `rect` (wrapping to its width) with the style's text
/// color. `ts` maps document coordinates to the pixmap (a scale and a
/// move, see [`crate::objects`]).
pub(crate) fn draw_text(
    pm: &mut Pixmap,
    text: &str,
    rect: Rect,
    style: &Style,
    align: TextAlign,
    ts: Transform,
) {
    draw_text_color(pm, text, rect, style, align, style.text_color, ts);
}

/// [`draw_text`] in `color`. The text is laid out at its document size, so
/// it wraps the same at any scale, and its glyphs are drawn at the size
/// `ts` gives them. At scale 1 this is what cosmic-text's `Buffer::draw`
/// does, glyph for glyph.
pub(crate) fn draw_text_color(
    pm: &mut Pixmap,
    text: &str,
    rect: Rect,
    style: &Style,
    align: TextAlign,
    color: Color,
    ts: Transform,
) {
    if text.is_empty() || color.a == 0 {
        return;
    }
    // Each glyph is rasterised whole at its size, not clipped to the
    // pixmap: a file's 1e6-px text or a huge Question stamp asked for a
    // terabyte and aborted (`huge_text_is_not_drawn`). Past the cap it is
    // left out; commands keep text far below it (1000 at most). Decided on
    // the document size (a smaller scale never shows what the export
    // leaves out), and on the pixels when drawn larger.
    let glyph_px = style.font_size.max(4.0) * ts.sx.max(1.0);
    if !glyph_px.is_finite() || glyph_px > MAX_GLYPH_PX {
        return;
    }
    // cosmic-text places glyphs in i32 pixels and overflowed on a
    // centred box 4e9 wide (`far_off_text_is_skipped_not_overflowed`).
    let side = rect.width().abs().max(rect.height().abs()) * ts.sx.max(1.0);
    if !side.is_finite() || side > MAX_TEXT_BOX_PX {
        return;
    }
    let mut guard = TextEngine::global()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let r = rect.normalized();
    let width = r.width().max(1.0);
    let h_align = if align == TextAlign::Center {
        Align::Center
    } else {
        Align::Left
    };
    let buffer = guard.layout(text, style, Some(width), h_align);
    let (_, th) = buffer_size(&buffer);
    // Centered text that does not fit starts at the top, so its beginning
    // stays visible and the overflow is clipped at the bottom.
    let oy = match align {
        TextAlign::TopLeft => r.min.y,
        TextAlign::Center if th > r.height() => r.min.y,
        TextAlign::Center => r.min.y + (r.height() - th) * 0.5,
    };
    let s = ts.sx;
    let map = |x: f32, y: f32| (x.mul_add(s, ts.tx), y.mul_add(s, ts.ty));
    // Clip glyphs to the text box (overflowing text is hidden, not spilled).
    let (x0, y0) = map(r.min.x, r.min.y);
    let (x1, y1) = map(r.max.x, r.max.y);
    let (cx0, cy0) = (x0.floor() as i32, y0.floor() as i32);
    let (cx1, cy1) = (x1.ceil() as i32, y1.ceil() as i32);
    let (ox, oy) = map(r.min.x, oy);
    let (bx, by) = (ox.round() as i32, oy.round() as i32);
    // The colour's own alpha only: the object's opacity is applied to its
    // whole layer, text included (`text_takes_the_object_opacity_once`).
    let alpha = color.a;
    let text_color = cosmic_text::Color::rgba(color.r, color.g, color.b, 255);
    let (pw, ph) = (pm.width() as i32, pm.height() as i32);
    let data = pm.data_mut();
    let mut put = |x: i32, y: i32, c: cosmic_text::Color| {
        let cov = c.a();
        // Saturating: a text box billions of pixels long overflowed i32
        // (`far_off_text_is_skipped_not_overflowed`); a saturated pixel lies
        // outside the clip.
        let (xx, yy) = (bx.saturating_add(x), by.saturating_add(y));
        if cov == 0 || xx < cx0.max(0) || xx >= cx1.min(pw) || yy < cy0.max(0) || yy >= cy1.min(ph)
        {
            return;
        }
        let i = (yy * pw + xx) as usize * 4;
        if let Some(px) = data.get_mut(i..i + 4).and_then(|p| p.first_chunk_mut()) {
            blend_premul(px, [c.r(), c.g(), c.b(), alpha], cov);
        }
    };
    let TextEngine { fonts, cache } = &mut *guard;
    for run in buffer.layout_runs() {
        for glyph in run.glyphs {
            let g = glyph.physical((0., run.line_y * s), s);
            let color = glyph.color_opt.unwrap_or(text_color);
            cache.with_pixels(fonts, g.cache_key, color, |x, y, c| {
                put(g.x.saturating_add(x), g.y.saturating_add(y), c)
            });
        }
    }
}
