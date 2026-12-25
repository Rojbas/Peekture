//! Text shaping and rasterization (cosmic-text).

use crate::pixels::blend_premul;
use cosmic_text::{
    Align, Attrs, Buffer, CacheKey, Family, FontSystem, Metrics, Shaping, SwashCache, SwashImage,
    Weight,
};
use peekture_doc::{Color, Rect, Style};
use std::sync::{Mutex, OnceLock};
use tiny_skia::{Pixmap, Transform};

/// Process-wide font database + glyph cache. Loading system fonts is slow,
/// so it happens once, lazily.
pub struct TextEngine {
    fonts: FontSystem,
    cache: GlyphCache,
}

impl TextEngine {
    pub fn global() -> &'static Mutex<TextEngine> {
        static ENGINE: OnceLock<Mutex<TextEngine>> = OnceLock::new();
        ENGINE.get_or_init(|| {
            Mutex::new(TextEngine {
                fonts: FontSystem::new(),
                cache: GlyphCache::new(GLYPH_CACHE_BUDGET),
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

/// The memory the glyph cache keeps, in bytes: the pixels of the cached
/// glyphs plus [`GLYPH_ENTRY_BYTES`] each. Without a bound every glyph
/// ever drawn (each font, size, zoom and subpixel position, up to
/// `MAX_GLYPH_PX`) stayed until the program exited
/// (`the_glyph_cache_stays_within_its_budget`). A 16 px glyph takes a few
/// hundred bytes, so normal text stays far below it and keeps its hits.
const GLYPH_CACHE_BUDGET: usize = 64 << 20;

/// What a cache entry costs besides its pixels: its key and image record.
const GLYPH_ENTRY_BYTES: usize = size_of::<CacheKey>() + size_of::<Option<SwashImage>>();

/// cosmic-text's glyph cache, kept within a memory budget. A glyph that
/// does not fit empties the cache of the others, which come back as they
/// are drawn again; a glyph larger than the whole budget (a huge stamp)
/// is drawn and not kept. The pixels drawn are the same either way.
pub(crate) struct GlyphCache {
    swash: SwashCache,
    /// What the cached entries cost, [`glyph_entry_bytes`] summed.
    bytes: usize,
    budget: usize,
    /// The most bytes one glyph is drawn with ([`MAX_GLYPH_BYTES`]).
    largest: usize,
}

impl GlyphCache {
    fn new(budget: usize) -> Self {
        GlyphCache {
            swash: SwashCache::new(),
            bytes: 0,
            budget,
            largest: MAX_GLYPH_BYTES,
        }
    }

    /// About the bytes the picture of `key` takes, from its outline.
    fn glyph_bytes(&mut self, fonts: &mut FontSystem, key: CacheKey) -> usize {
        use cosmic_text::Command;
        let size = f32::from_bits(key.font_size_bits);
        let color = fonts
            .get_font(key.font_id, key.font_weight)
            .is_some_and(|f| {
                let f = f.as_swash();
                f.color_palettes().next().is_some() || f.color_strikes().next().is_some()
            });
        let outline = self.swash.get_outline_commands_uncached(fonts, key);
        let mut x = (f32::INFINITY, f32::NEG_INFINITY);
        let mut y = x;
        for c in outline.iter().flatten() {
            let points: &[_] = match c {
                Command::MoveTo(a) | Command::LineTo(a) => &[*a],
                Command::QuadTo(a, b) => &[*a, *b],
                Command::CurveTo(a, b, c) => &[*a, *b, *c],
                Command::Close => &[],
            };
            for p in points {
                x = (x.0.min(p.x), x.1.max(p.x));
                y = (y.0.min(p.y), y.1.max(p.y));
            }
        }
        let area = if x.0 <= x.1 {
            (x.1 - x.0 + 1.0) * (y.1 - y.0 + 1.0)
        } else if color {
            // A picture, not an outline (some emoji): a little over the size.
            size * size * 2.0
        } else {
            0.0
        };
        (area * if color { 4.0 } else { 1.0 }) as usize
    }

    /// [`SwashCache::with_pixels`], then keeps the cache within its budget.
    fn with_pixels<F: FnMut(i32, i32, cosmic_text::Color)>(
        &mut self,
        fonts: &mut FontSystem,
        key: CacheKey,
        base: cosmic_text::Color,
        f: F,
    ) {
        let cached = self.swash.image_cache.contains_key(&key);
        // Looked at before it is drawn, which takes the memory. Below 1024 px
        // no glyph comes near.
        if !cached
            && f32::from_bits(key.font_size_bits) > 1024.0
            && self.glyph_bytes(fonts, key) > self.largest
        {
            return;
        }
        self.swash.with_pixels(fonts, key, base, f);
        if cached {
            return;
        }
        let n = self
            .swash
            .image_cache
            .get(&key)
            .map_or(0, glyph_entry_bytes);
        // Bounded memory: `the_glyph_cache_stays_within_its_budget`; a glyph
        // over the budget leaves the others alone:
        // `cached_glyphs_are_hits_and_a_glyph_over_the_budget_is_not_kept`.
        if n > self.budget {
            self.swash.image_cache.remove(&key);
        } else if self.bytes.saturating_add(n) > self.budget {
            self.swash.image_cache.retain(|k, _| *k == key);
            // The map's slots are memory too: they shrink with it.
            self.swash.image_cache.shrink_to_fit();
            self.bytes = n;
        } else {
            self.bytes = self.bytes.saturating_add(n);
        }
    }
}

/// What one cached glyph costs: its pixels and [`GLYPH_ENTRY_BYTES`].
fn glyph_entry_bytes(image: &Option<SwashImage>) -> usize {
    GLYPH_ENTRY_BYTES.saturating_add(image.as_ref().map_or(0, |i| i.data.capacity()))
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

/// The most memory one glyph is drawn with: four times a square of
/// [`MAX_GLYPH_PX`], or that square in colour. Past it (a ligature many times
/// wider than the font size) the glyph is left out
/// (`a_glyph_that_takes_too_much_memory_is_left_out`).
const MAX_GLYPH_BYTES: usize = 4 * (MAX_GLYPH_PX * MAX_GLYPH_PX) as usize;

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

#[cfg(test)]
mod tests {
    use super::*;

    /// What `cache` really holds, summed from its entries.
    fn held(cache: &GlyphCache) -> usize {
        cache
            .swash
            .image_cache
            .values()
            .map(glyph_entry_bytes)
            .sum()
    }

    /// The glyph keys of `text` at `size` px, laid out by the global engine.
    fn keys(eng: &mut TextEngine, text: &str, size: f32) -> Vec<CacheKey> {
        let style = Style {
            font_size: size,
            ..Style::default()
        };
        let buffer = eng.layout(text, &style, None, Align::Left);
        buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter())
            .map(|g| g.physical((0.0, 0.0), 1.0).cache_key)
            .collect()
    }

    /// Draws `key` through `cache`, returning the number of pixels drawn.
    fn draw(cache: &mut GlyphCache, fonts: &mut FontSystem, key: CacheKey) -> usize {
        let mut pixels = 0;
        cache.with_pixels(fonts, key, cosmic_text::Color::rgb(0, 0, 0), |_, _, _| {
            pixels += 1;
        });
        pixels
    }

    #[test]
    fn the_glyph_cache_stays_within_its_budget() {
        let budget = 256 << 10;
        let mut cache = GlyphCache::new(budget);
        let mut eng = TextEngine::global()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut drawn = 0;
        for size in (20..300).step_by(7) {
            for key in keys(&mut eng, "Wg", size as f32) {
                drawn += draw(&mut cache, &mut eng.fonts, key);
                assert!(cache.bytes <= budget, "{} bytes at {size} px", cache.bytes);
                assert_eq!(cache.bytes, held(&cache), "at {size} px");
            }
        }
        // Several budgets' worth went through it, so it did evict.
        assert!(drawn > 4 * budget, "only {drawn} pixels drawn");
    }

    #[test]
    fn an_evicting_cache_draws_the_same_pixels_as_an_unbounded_one() {
        let mut eng = TextEngine::global()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut small = GlyphCache::new(32 << 10);
        let mut unbounded = GlyphCache::new(usize::MAX);
        let mut evictions = 0;
        let color = cosmic_text::Color::rgb(10, 20, 30);
        // Twice over, so the second pass draws hits from the unbounded
        // cache and glyphs rasterised again after eviction from the small one.
        for _ in 0..2 {
            for size in (12..160).step_by(9) {
                for key in keys(&mut eng, "W g\u{e9}", size as f32) {
                    let mut a = Vec::new();
                    let before = small.bytes;
                    small.with_pixels(&mut eng.fonts, key, color, |x, y, c| a.push((x, y, c)));
                    evictions += usize::from(small.bytes < before);
                    let mut b = Vec::new();
                    unbounded.with_pixels(&mut eng.fonts, key, color, |x, y, c| b.push((x, y, c)));
                    assert_eq!(a, b, "at {size} px");
                    assert_eq!(small.bytes, held(&small));
                }
            }
        }
        assert!(evictions > 2, "{evictions} evictions");
    }

    /// The memory a glyph takes is known before it is drawn, wide and coloured
    /// ones included, whichever fonts are installed.
    #[test]
    fn a_glyph_that_takes_too_much_memory_is_left_out() {
        let mut eng = TextEngine::global()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cache = GlyphCache::new(usize::MAX);
        for text in ["W", "i", "\u{fdfd}", "\u{1f600}"] {
            for key in keys(&mut eng, text, 1100.0) {
                let guess = cache.glyph_bytes(&mut eng.fonts, key);
                assert!(draw(&mut cache, &mut eng.fonts, key) > 0, "{text}");
                let image = cache.swash.image_cache[&key].as_ref().unwrap();
                let real = image.data.len();
                assert!(guess >= real * 9 / 10, "{text}: {guess}, takes {real}");
                assert!(guess <= real * 5, "{text}: {guess}, takes {real}");

                let mut small = GlyphCache::new(usize::MAX);
                small.largest = guess - 1;
                assert_eq!(draw(&mut small, &mut eng.fonts, key), 0, "{text}");
                assert!(small.swash.image_cache.is_empty(), "{text}: rasterised");
            }
        }
        // The largest letters there are, are drawn.
        for key in keys(&mut eng, "W", MAX_GLYPH_PX) {
            assert!(cache.glyph_bytes(&mut eng.fonts, key) <= MAX_GLYPH_BYTES);
        }
    }

    #[test]
    fn cached_glyphs_are_hits_and_a_glyph_over_the_budget_is_not_kept() {
        let mut eng = TextEngine::global()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cache = GlyphCache::new(64 << 10);
        let small = keys(&mut eng, "ab", 16.0);
        assert_eq!(small.len(), 2);
        for &key in &small {
            draw(&mut cache, &mut eng.fonts, key);
        }
        let (bytes, entries) = (cache.bytes, cache.swash.image_cache.len());
        assert_eq!(entries, 2);
        // Drawn again: the same pixels, from the cache.
        for &key in &small {
            let fresh = draw(&mut GlyphCache::new(64 << 10), &mut eng.fonts, key);
            assert_eq!(draw(&mut cache, &mut eng.fonts, key), fresh);
        }
        assert_eq!(
            (cache.bytes, cache.swash.image_cache.len()),
            (bytes, entries)
        );
        // A 400 px "W" (well over 64 KB of coverage) is drawn, not kept,
        // and does not push the small glyphs out.
        let big = keys(&mut eng, "W", 400.0);
        let key = big.first().copied().expect("a glyph");
        assert!(draw(&mut cache, &mut eng.fonts, key) > 64 << 10);
        assert!(!cache.swash.image_cache.contains_key(&key));
        assert_eq!(
            (cache.bytes, cache.swash.image_cache.len()),
            (bytes, entries)
        );
        assert_eq!(cache.bytes, held(&cache));
    }
}
