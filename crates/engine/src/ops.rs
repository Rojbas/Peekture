//! Image operations on a [`Document`]. Each function mutates the document in
//! place; callers record history before calling.

use image::{Rgba, RgbaImage, imageops};
use peekture_doc::{Color, Document, Object, ObjectKind, Pt, Rect, ShapeKind, Style};
use std::collections::VecDeque;
use std::sync::Arc;

pub(crate) fn rgba(c: Color) -> Rgba<u8> {
    Rgba(c.to_array())
}

/// Crop the canvas to `rect`. Objects keep their place on the image; those
/// of which nothing shows in it are deleted, and those that reach out of it
/// are cut off at its edge (`a_crop_keeps_the_objects_it_cuts`). The canvas
/// so stays the size of `rect` until one of these is moved.
pub fn crop(doc: &mut Document, rect: Rect) -> bool {
    let Some(bounds) = rect.to_pixel_bounds(doc.width(), doc.height()) else {
        return false;
    };
    let (x, y, w, h) = bounds;
    // The whole image: nothing to cut, and the auto-fit floor stays
    // (`an_edit_that_changes_nothing_is_no_step`).
    if bounds == (0, 0, doc.width(), doc.height()) {
        return true;
    }
    keep_within(
        doc,
        &Rect::from_xywh(x as f32, y as f32, w as f32, h as f32),
    );
    cut_canvas(doc, bounds);
    true
}

/// The canvas becomes `area`: delete the objects of which nothing shows
/// there and mark those that reach out of it as cut off. A magnifier that
/// loses pixels it enlarges becomes part of the image, or its lens would go
/// empty (`a_lens_keeps_its_picture_when_its_source_is_cropped_away`).
fn keep_within(doc: &mut Document, area: &Rect) {
    let image = doc.bounds();
    let loses = |o: &&Object| {
        let part = o.lens_part().map(|p| p.intersect(&image));
        part.is_some_and(|p| !p.is_empty() && !(area.contains(p.min) && area.contains(p.max)))
            && peekture_render::shows_in(o, area)
    };
    let lost: Vec<u64> = doc.objects.iter().filter(loses).map(|o| o.id).collect();
    flatten_objects(doc, &lost);
    doc.objects.retain_mut(|o| {
        o.cut = !within(o, area);
        !o.cut || peekture_render::shows_in(o, area)
    });
}

/// A copy of an object that a crop cut off is cut off too, where it now lies
/// on the image of `doc`. One that would be nowhere to be seen is placed
/// anew: the canvas grows around it
/// (`a_copy_of_a_cut_object_is_cut_too_and_always_shows` in `peekture-ui`).
pub fn cut_copy(doc: &Document, o: &mut Object) {
    let image = doc.bounds();
    o.cut = o.cut
        && !within(o, &image)
        && overlap(&o.outer_bounds(), &image)
        && peekture_render::shows_in(o, &image);
}

/// Whether `o` lies in `area` with all that makes the canvas grow around it.
fn within(o: &Object, area: &Rect) -> bool {
    let r = visible_bounds(o);
    area.contains(r.min) && area.contains(r.max)
}

/// The part `(x, y, w, h)` of the canvas is the canvas.
fn cut_canvas(doc: &mut Document, (x, y, w, h): (u32, u32, u32, u32)) {
    doc.original = None;
    let cropped = imageops::crop_imm(&*doc.base, x, y, w, h).to_image();
    doc.base = Arc::new(cropped);
    doc.translate_objects(Pt::new(-(x as f32), -(y as f32)));
}

/// Resample the image to `w`×`h`, scaling annotations to match.
pub fn resize(doc: &mut Document, w: u32, h: u32) {
    resize_with(doc, w, h, LANCZOS_REACH, |img, w, h| {
        imageops::resize(img, w, h, imageops::FilterType::Lanczos3)
    });
}

/// How many pixels a pixel reaches when resampled with Lanczos3: of the
/// result when shrinking, of the source when enlarging.
const LANCZOS_REACH: f32 = 3.0;

/// A picture of `doc` as exported, at most `max_w` × `max_h` (never
/// enlarged), made small rather than rendered at full size and shrunk: the
/// document is resized first (the base by an area average, image objects to
/// their size on it), so no full-size copy is made. The effects are those
/// the export draws ([`peekture_render::effects_drawn`]) and count in the
/// size. Text, arrowheads and shadows have minimum sizes, so they look a
/// little heavier than in the export shrunk (`a_thumbnail_is_small_and_looks_like_the_export`).
pub fn thumbnail(doc: &Document, max_w: u32, max_h: u32) -> RgbaImage {
    let d = small_copy(doc, max_w, max_h);
    let out = peekture_render::render(&d, &Default::default()).image;
    // Shadows grow by a blur that is capped, so not quite in proportion.
    let (ow, oh) = out.dimensions();
    if ow > max_w.max(1) || oh > max_h.max(1) {
        let k =
            (f64::from(max_w.max(1)) / f64::from(ow)).min(f64::from(max_h.max(1)) / f64::from(oh));
        let (kw, kh) = (
            ((f64::from(ow) * k) as u32).max(1),
            ((f64::from(oh) * k) as u32).max(1),
        );
        return imageops::thumbnail(&out, kw, kh);
    }
    out
}

/// The document [`thumbnail`] draws: scaled to fit, the effects the export
/// leaves out left out, and each image object's pixels shrunk to the size
/// it is drawn at (a pasted 4000×3000 image would otherwise be drawn from
/// its full pixels into a thumbnail: `a_thumbnail_shrinks_image_objects`).
fn small_copy(doc: &Document, max_w: u32, max_h: u32) -> Document {
    let (w, h) = (doc.width(), doc.height());
    let mut d = doc.clone();
    d.effects = peekture_render::effects_drawn(u64::from(w), u64::from(h), &doc.effects);
    let (fw, fh) = peekture_render::effects_size(u64::from(w), u64::from(h), &d.effects);
    let s = (max_w.max(1) as f64 / fw.max(1) as f64)
        .min(max_h.max(1) as f64 / fh.max(1) as f64)
        .min(1.0);
    let tw = ((f64::from(w) * s).round() as u32).max(1);
    let th = ((f64::from(h) * s).round() as u32).max(1);
    // An area average reaches no further than the pixels it covers.
    resize_with(&mut d, tw, th, 0.0, imageops::thumbnail);
    for o in &mut d.objects {
        if let ObjectKind::Image { rect, pixels } = &mut o.kind {
            let r = rect.normalized();
            let iw = (r.width().ceil().max(1.0) as u32).min(pixels.width());
            let ih = (r.height().ceil().max(1.0) as u32).min(pixels.height());
            if (iw, ih) != pixels.dimensions() && iw > 0 && ih > 0 {
                *pixels = Arc::new(imageops::thumbnail(&**pixels, iw, ih));
            }
        }
    }
    d
}

/// What of the image, in whole pixels, `o` hides as a filled rectangle that
/// lets nothing through: people cover text with those too, not only with a
/// blur. Beneath an outline with gaps it hides nothing.
pub(crate) fn hidden_by(o: &Object, w: u32, h: u32) -> Option<PixelBox> {
    let (ObjectKind::Shape { rect }, s) = (&o.kind, &o.style) else {
        return None;
    };
    if s.shape != ShapeKind::Rectangle || s.fill.a < 255 || s.opacity < 1.0 {
        return None;
    }
    let mut o = Object {
        kind: ObjectKind::Shape {
            rect: rect.normalized(),
        },
        ..o.clone()
    };
    o.align_to_pixels();
    let outline = s.stroke.a > 0 && s.width > 0.0;
    // Thinner than a pixel, it lets some of the image through.
    let thickness = s
        .width
        .min(o.bounds().width().min(o.bounds().height()) / 2.0);
    let gaps = outline && (s.stroke.a < 255 || s.dashed || s.dotted || thickness < 1.0);
    let r = if gaps {
        o.bounds().expand(-(thickness / 2.0).ceil())
    } else {
        o.bounds()
    };
    (r.min.x < r.max.x && r.min.y < r.max.y)
        .then(|| r.to_pixel_bounds(w, h))
        .flatten()
}

/// A part (x, y, width, height) of an image.
type PixelBox = (u32, u32, u32, u32);

/// `img` with each pixel in `hidden` replaced by the nearest one straight
/// beside, above or below that is in none of them.
fn without_hidden(img: &RgbaImage, hidden: &[(PixelBox, Color)]) -> RgbaImage {
    let over = |x: i64, y: i64| {
        hidden.iter().map(|(b, _)| b).find(|(bx, by, w, h)| {
            (0..i64::from(*w)).contains(&(x - i64::from(*bx)))
                && (0..i64::from(*h)).contains(&(y - i64::from(*by)))
        })
    };
    // From x, y on in one direction, past every box in the way.
    let free = |mut x: i64, mut y: i64, dx: i64, dy: i64| loop {
        let at = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
        let pixel = img.get_pixel_checked(at.0, at.1)?;
        let Some(&(bx, by, w, h)) = over(x, y) else {
            return Some((at, *pixel));
        };
        let past = |from: u32, len: u32, step: i64| match step {
            1 => i64::from(from) + i64::from(len),
            _ => i64::from(from) - 1,
        };
        if dx != 0 {
            x = past(bx, w, dx);
        } else {
            y = past(by, h, dy);
        }
    };
    let mut out = img.clone();
    for ((x0, y0, w, h), color) in hidden {
        let (xs, ys) = (*x0..x0.saturating_add(*w), *y0..y0.saturating_add(*h));
        let ends = |from: u32, len: u32| (i64::from(from) - 1, i64::from(from) + i64::from(len));
        let ((left, right), (top, bottom)) = (ends(*x0, *w), ends(*y0, *h));
        let columns: Vec<_> = xs
            .clone()
            .map(i64::from)
            .map(|x| [free(x, top, 0, -1), free(x, bottom, 0, 1)])
            .collect();
        for y in ys {
            let at = i64::from(y);
            let row = [free(left, at, -1, 0), free(right, at, 1, 0)];
            for (x, column) in xs.clone().zip(&columns) {
                let near = row.iter().chain(column).flatten();
                let nearest = near.min_by_key(|((a, b), _)| a.abs_diff(x) + b.abs_diff(y));
                out.put_pixel(x, y, nearest.map_or(rgba(*color), |(_, p)| *p));
            }
        }
    }
    out
}

/// [`resize`] with the base resampled by `resample`, whose kernel reaches
/// `reach` pixels (see [`LANCZOS_REACH`]).
///
/// The image around a filled rectangle is resampled without what that hides
/// ([`hidden_by`]): none of it gets past the edge, where a sliver of the text
/// showed. The rectangle, which may as well be decoration,
/// need not grow for that as a blur does
/// (`a_filled_rectangle_still_covers_its_text_after_resizing`). A thumbnail
/// goes without: its pixels take from no others.
fn resize_with(
    doc: &mut Document,
    w: u32,
    h: u32,
    reach: f32,
    resample: impl Fn(&RgbaImage, u32, u32) -> RgbaImage,
) {
    if w == 0 || h == 0 || (w, h) == (doc.width(), doc.height()) {
        return;
    }
    doc.original = None;
    let sx = w as f32 / doc.width() as f32;
    let sy = h as f32 / doc.height() as f32;
    let hiding = |doc: &Document, w: u32, h: u32| -> Vec<(PixelBox, Color)> {
        let hides = |o: &Object| Some((hidden_by(o, w, h)?, o.style.fill));
        let objects = doc.objects.iter().filter(|_| reach > 0.0);
        objects.filter_map(hides).collect()
    };
    let mut img = resample(&doc.base, w, h);
    let hidden = hiding(doc, doc.width(), doc.height());
    let around = (!hidden.is_empty()).then(|| resample(&without_hidden(&doc.base, &hidden), w, h));
    doc.scale_sizes(sx, sy);
    if let Some(mut around) = around {
        for ((x, y, w, h), _) in hiding(doc, w, h) {
            let part = imageops::crop_imm(&img, x, y, w, h);
            imageops::replace(&mut around, &*part, i64::from(x), i64::from(y));
        }
        img = around;
    }
    doc.base = Arc::new(img);
    let spread = Pt::new(reach * sx.max(1.0), reach * sy.max(1.0));
    let canvas = doc.bounds();
    for o in &mut doc.objects {
        o.cover_resampled(spread, canvas);
    }
}

/// Grow (positive) or shrink (negative) each canvas side, filling new area
/// with `fill`. Objects keep their place on the image.
fn resize_canvas(
    doc: &mut Document,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    fill: Color,
) -> bool {
    let nw = i64::from(doc.width()) + i64::from(left) + i64::from(right);
    let nh = i64::from(doc.height()) + i64::from(top) + i64::from(bottom);
    if (left, top, right, bottom) == (0, 0, 0, 0) {
        return false;
    }
    // Never past the size Peekture allows: placing objects at the edge again
    // and again grew the canvas a third at a time without limit
    // (`the_canvas_never_grows_past_the_size_allowed`).
    if nw <= 0 || nh <= 0 || !peekture_doc::size_allowed(nw as u64, nh as u64) {
        return false;
    }
    let mut img = RgbaImage::from_pixel(nw as u32, nh as u32, rgba(fill));
    imageops::replace(&mut img, &*doc.base, left as i64, top as i64);
    doc.base = Arc::new(img);
    doc.translate_objects(Pt::new(left as f32, top as f32));
    true
}

/// Image ▸ Canvas Size: grow or shrink each side with the canvas color.
/// The result becomes the new "original" area. With a negative side, the
/// objects outside it are deleted and those reaching out are cut off, as in
/// a [`crop`].
pub fn expand_canvas(doc: &mut Document, left: i32, top: i32, right: i32, bottom: i32) {
    let fill = doc.canvas_color;
    let mut d = doc.clone();
    if [left, top, right, bottom].iter().any(|side| *side < 0) {
        keep_within(&mut d, &canvas_area(doc, left, top, right, bottom));
    }
    if resize_canvas(&mut d, left, top, right, bottom, fill) {
        d.original = None;
        *doc = d;
    }
}

/// The canvas with each side moved out by so much, on the image as it is.
fn canvas_area(doc: &Document, left: i32, top: i32, right: i32, bottom: i32) -> Rect {
    let b = doc.bounds();
    Rect::new(
        Pt::new(b.min.x - left as f32, b.min.y - top as f32),
        Pt::new(b.max.x + right as f32, b.max.y + bottom as f32),
    )
}

/// Share of the image's side past its edge where a new object may start (see
/// [`placement_area`]).
pub const PLACE_SHARE: f32 = 1.0 / 3.0;
/// The least of it, in pixels, so small captures keep room for a callout
/// beside them.
pub const PLACE_MIN: f32 = 100.0;

/// Where a new object may start: the image and a band around it,
/// [`PLACE_SHARE`] of its width to the sides and of its height above and
/// below (at least [`PLACE_MIN`]). From there it may be drawn, and later
/// moved and resized, as far as the canvas can grow
/// (`only_the_start_of_an_object_must_be_near_the_image`).
pub fn placement_area(doc: &Document) -> Rect {
    let b = doc.bounds();
    let dx = (b.width() * PLACE_SHARE).max(PLACE_MIN);
    let dy = (b.height() * PLACE_SHARE).max(PLACE_MIN);
    Rect::new(
        Pt::new(b.min.x - dx, b.min.y - dy),
        Pt::new(b.max.x + dx, b.max.y + dy),
    )
}

/// Exactly what is visible of `o`: the object with its outline, plus its
/// drop shadow on the sides the shadow falls towards. No spare margin, so an
/// object on the border leaves the canvas alone.
fn visible_bounds(o: &Object) -> Rect {
    let mut r = o.outer_bounds();
    if o.style.shadow {
        let [dx, dy] = o.style.shadow_dir;
        let reach = peekture_render::SHADOW_REACH;
        match dx.signum() {
            1 => r.max.x += reach,
            -1 => r.min.x -= reach,
            _ => {}
        }
        match dy.signum() {
            1 => r.max.y += reach,
            -1 => r.min.y -= reach,
            _ => {}
        }
    }
    r
}

/// How much [`fit_canvas_to_objects`] would grow each side (left, top, right,
/// bottom), without doing it: `None` when it would leave the canvas alone. An
/// object a crop cut off stays cut: an edit of it or another one brought back
/// what was cropped away (`a_cropped_image_is_as_large_as_the_box_and_stays_so`
/// in `peekture-ui`).
pub fn fit_canvas_growth(doc: &Document) -> Option<(i32, i32, i32, i32)> {
    let original = doc.original.unwrap_or_else(|| doc.bounds());
    let content = doc
        .objects
        .iter()
        .filter(|o| !o.cut)
        .map(visible_bounds)
        .fold(original, |a, b| a.union(&b));
    let b = doc.bounds();
    let left = (b.min.x - content.min.x.floor()) as i32;
    let top = (b.min.y - content.min.y.floor()) as i32;
    let right = (content.max.x.ceil() - b.max.x) as i32;
    let bottom = (content.max.y.ceil() - b.max.y) as i32;
    ((left, top, right, bottom) != (0, 0, 0, 0)).then_some((left, top, right, bottom))
}

/// Reference-style auto-fit: the canvas grows (with transparent pixels) so every
/// annotation fits, and shrinks back when they move inwards again — but never
/// below the original capture area. Returns the (left, top, right, bottom)
/// change in pixels (negative = shrunk) if anything changed.
pub fn fit_canvas_to_objects(doc: &mut Document) -> Option<(i32, i32, i32, i32)> {
    let (left, top, right, bottom) = fit_canvas_growth(doc)?;
    let original = doc.original.unwrap_or_else(|| doc.bounds());
    if !resize_canvas(doc, left, top, right, bottom, Color::TRANSPARENT) {
        return None;
    }
    let moved = original.translate(Pt::new(left as f32, top as f32));
    doc.original = (moved != doc.bounds()).then_some(moved);
    Some((left, top, right, bottom))
}

/// Flatten annotations into the pixels.
pub fn flatten(doc: &mut Document) {
    if doc.objects.is_empty() {
        return;
    }
    let img = peekture_render::flatten(doc);
    doc.base = Arc::new(img);
    doc.objects.clear();
    // Everything flattened is now image: the whole canvas becomes original.
    doc.original = None;
}

/// Flatten the objects in `ids` into the pixels; the image looks the same
/// afterwards. The pixels are beneath every object, so what lies beneath a
/// flattened object goes with it, and so on down: left editable, a text
/// came out on top of the blur that hid it
/// (`what_lies_beneath_a_flattened_object_goes_with_it`). All other objects
/// stay editable. Returns the flattened ones.
pub fn flatten_objects(doc: &mut Document, ids: &[u64]) -> Vec<u64> {
    let size = (doc.width(), doc.height());
    let (mut flat, mut drawn) = (Vec::new(), Vec::<peekture_render::Drawn>::new());
    for o in doc.objects.iter().rev() {
        let r = peekture_render::drawn_bounds(o, size);
        if ids.contains(&o.id) || drawn.iter().any(|above| above.meets(&r)) {
            flat.push(o.id);
            drawn.push(r);
        }
    }
    flat.reverse();
    if flat.is_empty() {
        return flat;
    }
    let mut only = doc.clone();
    only.objects.retain(|o| flat.contains(&o.id));
    doc.base = Arc::new(peekture_render::flatten(&only));
    doc.objects.retain(|o| !flat.contains(&o.id));
    doc.original = None;
    flat
}

/// Whether any of `a` lies over `b`.
fn overlap(a: &Rect, b: &Rect) -> bool {
    a.min.x < b.max.x && a.max.x > b.min.x && a.min.y < b.max.y && a.max.y > b.min.y
}

/// Ids of the objects that lie over `area` with their `part`.
pub(crate) fn drawn_in(doc: &Document, area: &Rect, part: impl Fn(&Object) -> Rect) -> Vec<u64> {
    let over = doc.objects.iter().filter(|o| overlap(&part(o), area));
    over.map(|o| o.id).collect()
}

/// Ids of objects whose bounds overlap `r`: those a box drawn around them
/// selects. What shows of an object may reach further
/// ([`peekture_render::drawn_bounds`]).
pub fn objects_overlapping(doc: &Document, r: Rect) -> Vec<u64> {
    let r = r.normalized();
    doc.objects
        .iter()
        .filter(|o| !o.bounds().intersect(&r).is_empty())
        .map(|o| o.id)
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Cw90,
    Ccw90,
    Half,
}

pub fn rotate(doc: &mut Document, r: Rotation) {
    doc.original = None;
    flatten(doc);
    let img = match r {
        Rotation::Cw90 => imageops::rotate90(&*doc.base),
        Rotation::Ccw90 => imageops::rotate270(&*doc.base),
        Rotation::Half => imageops::rotate180(&*doc.base),
    };
    doc.base = Arc::new(img);
}

pub fn flip(doc: &mut Document, horizontal: bool) {
    doc.original = None;
    flatten(doc);
    let img = if horizontal {
        imageops::flip_horizontal(&*doc.base)
    } else {
        imageops::flip_vertical(&*doc.base)
    };
    doc.base = Arc::new(img);
}

fn close(a: Rgba<u8>, b: Rgba<u8>, tol: i32) -> bool {
    a.0.iter()
        .zip(b.0)
        .all(|(x, y)| (*x as i32 - y as i32).abs() <= tol)
}

/// Bounding box, in `img`, of the pixels in its part `(x, y, w, h)` that
/// differ from the top-left one of that part.
fn content_bounds(img: &RgbaImage, (x, y, w, h): (u32, u32, u32, u32), tol: i32) -> Option<Rect> {
    let bg = *img.get_pixel_checked(x, y)?;
    let mut found: Option<Rect> = None;
    for y in y..y.saturating_add(h) {
        let differs = |x: &u32| {
            img.get_pixel_checked(*x, y)
                .is_some_and(|p| !close(*p, bg, tol))
        };
        let mut row = x..x.saturating_add(w);
        if let Some(first) = row.find(differs) {
            let last = row.rfind(differs).unwrap_or(first);
            let r = Rect::from_xywh(first as f32, y as f32, (last + 1 - first) as f32, 1.0);
            found = Some(found.map_or(r, |f| f.union(&r)));
        }
    }
    found
}

/// Remove uniform borders around the content (Image ▸ Trim). It looks at the
/// image alone, without what the canvas grew by around objects
/// (`trimming_a_grown_canvas_takes_the_border_of_the_image`), so unlike a
/// crop, which the user draws, it deletes and cuts no object on the border;
/// the canvas grows back around it
/// (`trimming_keeps_the_objects_on_the_border`). Around one a crop cut off it
/// does not: what shows of that counts as content, or it was nowhere to be
/// seen (`trimming_leaves_what_shows_of_a_cut_object`).
pub fn trim(doc: &mut Document) -> bool {
    let image = doc.original.unwrap_or_else(|| doc.bounds());
    let pixels = |r: Rect| r.to_pixel_bounds(doc.width(), doc.height());
    // Trimmed already, with the canvas grown around objects: every further
    // Trim was a step that changed nothing
    // (`an_edit_that_changes_nothing_is_no_step`).
    let Some(whole) = pixels(image) else {
        return false;
    };
    let part = content_bounds(&doc.base, whole, 8)
        .map(|content| {
            let cut = doc.objects.iter().filter(|o| o.cut).map(visible_bounds);
            // What a magnifier enlarges stays too.
            cut.chain(doc.objects.iter().filter_map(Object::lens_part))
                .map(|r| r.intersect(&image))
                .filter(|r| !r.is_empty())
                .fold(content, |a, b| a.union(&b))
        })
        .and_then(pixels)
        .filter(|p| *p != whole);
    match part {
        Some(part) => {
            cut_canvas(doc, part);
            true
        }
        None => false,
    }
}

/// How Cut Out joins the two parts: edge to edge, or with a see-through gap
/// between edges shaped like the reference app's (sizes measured on its output), so the
/// cut stays visible. Every shape but Fade casts a soft shadow into the gap.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Seam {
    #[default]
    Straight,
    /// Both parts fade out into a narrow gap.
    Fade,
    /// Ragged, torn-paper edges.
    Tear,
    /// Triangular teeth, the two edges mirrored.
    Sharktooth,
    /// A long, gentle wave.
    Wave,
    /// Slanted teeth with a rounded tip.
    Saw,
}

impl Seam {
    pub const ALL: [Seam; 6] = [
        Seam::Straight,
        Seam::Fade,
        Seam::Tear,
        Seam::Sharktooth,
        Seam::Wave,
        Seam::Saw,
    ];
    /// Shadow under the first part: offset (right, down), blur and opacity.
    const SHADOW_OFFSET: (i64, i64) = (3, 4);
    const SHADOW_SIGMA: f32 = 2.5;
    const SHADOW_OPACITY: f32 = 0.63;
    /// Fade: the see-through middle and the ramp either side of it.
    const FADE_CORE: f32 = 17.0;
    const FADE_RAMP: f32 = 18.5;

    pub fn name(self) -> &'static str {
        match self {
            Seam::Straight => "Straight",
            Seam::Fade => "Fade",
            Seam::Tear => "Tear",
            Seam::Sharktooth => "Sharktooth",
            Seam::Wave => "Wave",
            Seam::Saw => "Saw",
        }
    }

    /// Distance between the middle lines of the two edges, in pixels.
    pub fn gap(self) -> f32 {
        match self {
            Seam::Straight => 0.0,
            Seam::Fade => Self::FADE_CORE + 2.0 * Self::FADE_RAMP,
            Seam::Tear => 51.0,
            Seam::Sharktooth => 59.0,
            Seam::Wave | Seam::Saw => 69.0,
        }
    }

    /// How far an edge swings to either side of its middle line.
    pub fn amplitude(self) -> f32 {
        match self {
            Seam::Straight | Seam::Fade => 0.0,
            Seam::Tear => 9.0,
            Seam::Sharktooth => 7.0,
            Seam::Wave => 13.0,
            Seam::Saw => 4.5,
        }
    }

    /// Length of one tooth or wave along the cut, in pixels (0: no pattern).
    pub fn period(self) -> f32 {
        match self {
            Seam::Sharktooth => 31.0,
            Seam::Wave => 280.0,
            Seam::Saw => 41.0,
            Seam::Straight | Seam::Fade | Seam::Tear => 0.0,
        }
    }

    /// Where the first and the second part end, `along` pixels along the cut:
    /// offsets from the cut line towards the second part. `seed` picks the
    /// random pattern of a tear (see [`random_seed`]); other shapes ignore it.
    pub fn edges(self, along: f32, seed: u32) -> (f32, f32) {
        let half = self.gap() / 2.0;
        let a = self.amplitude();
        let t = if self.period() > 0.0 {
            (along / self.period()).rem_euclid(1.0)
        } else {
            0.0
        };
        let (first, second) = match self {
            Seam::Straight | Seam::Fade => (0.0, 0.0),
            Seam::Tear => (torn(along, seed), torn(along, seed ^ 0x7f4a_9e37)),
            Seam::Sharktooth => {
                // Triangle wave; the teeth of the two edges face each other.
                let f = 1.0 - 4.0 * (t - 0.5).abs();
                (f, -f)
            }
            Seam::Wave => {
                let f = (t * std::f32::consts::TAU).sin();
                (f, f)
            }
            Seam::Saw => {
                // A slow ramp, then a quick rounded drop back.
                let f = if t < 0.8 {
                    -1.0 + 2.0 * t / 0.8
                } else {
                    ((t - 0.8) / 0.2 * std::f32::consts::PI).cos()
                };
                (f, f)
            }
        };
        (first * a - half, second * a + half)
    }

    /// How far from the cut line the seam changes pixels, shadow included.
    fn reach(self) -> f32 {
        let shadow = if self.casts_shadow() {
            Self::SHADOW_OFFSET.1.max(Self::SHADOW_OFFSET.0) as f32 + 3.0 * Self::SHADOW_SIGMA
        } else {
            0.0
        };
        (self.gap() / 2.0 + self.amplitude() + shadow + 1.0).ceil()
    }

    fn casts_shadow(self) -> bool {
        !matches!(self, Seam::Straight | Seam::Fade)
    }
}

/// A fresh seed for [`Seam::edges`]: every tear gets its own random pattern.
pub fn random_seed() -> u32 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() ^ d.as_secs() as u32);
    let mut h = nanos ^ COUNTER.fetch_add(0x9e37_79b9, Ordering::Relaxed);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^ (h >> 15)
}

/// A torn-paper edge, like the reference app's: long flat stretches that step up or
/// down over a few pixels, with a fine jagged edge on top. `seed` picks the
/// edge; the result is within ±1.
fn torn(along: f32, seed: u32) -> f32 {
    let lattice = |i: i64| {
        let mut h = (i as u32).wrapping_mul(0x2c1b_3c6d) ^ seed.wrapping_mul(0x297a_2d39);
        h ^= h >> 15;
        h = h.wrapping_mul(0x8525_7f3b);
        h ^= h >> 13;
        (h & 0xffff) as f32 / 32767.5 - 1.0
    };
    // `sharp` near 1 holds each lattice value and changes only at the end
    // of its cell (a step); 0 joins them with straight lines.
    let noise = |x: f32, sharp: f32| {
        let i = x.floor();
        let f = ((x - i - sharp) / (1.0 - sharp)).clamp(0.0, 1.0);
        let i = i as i64;
        lattice(i) * (1.0 - f) + lattice(i + 1) * f
    };
    0.6 * noise(along / 41.0, 0.85)
        + 0.25 * noise(along / 9.0 + 31.0, 0.5)
        + 0.15 * noise(along / 2.0 + 77.0, 0.0)
}

/// Cut Out: remove the horizontal (`vertical == false`) or vertical band
/// `[from, to)` and join the remaining parts along `seam`. A shaped seam
/// does not change the size: its gap takes the pixels either side of the
/// cut line.
pub fn cut_out(
    doc: &mut Document,
    vertical: bool,
    from: f32,
    to: f32,
    seam: Seam,
    seed: u32,
) -> bool {
    doc.original = None;
    let (w, h) = (doc.width(), doc.height());
    let limit = if vertical { w } else { h };
    let a = from.min(to).round().clamp(0.0, limit as f32) as u32;
    let b = from.max(to).round().clamp(0.0, limit as f32) as u32;
    // A band across the whole image leaves its first row or column: an
    // image cannot be empty.
    let a = if a == 0 && b >= limit { 1.min(b) } else { a };
    let band = b - a;
    if band == 0 || limit <= 1 {
        return false;
    }
    // Objects overlapping the band, or the seam beside it, are cut too:
    // flatten them first.
    let reach = if seam == Seam::Straight {
        0.0
    } else {
        seam.reach()
    };
    let (lo, hi) = (a as f32 - reach, b as f32 + reach);
    let band_rect = if vertical {
        Rect::from_xywh(lo, 0.0, hi - lo, h as f32)
    } else {
        Rect::from_xywh(0.0, lo, w as f32, hi - lo)
    };
    // With their shadows and outlines, which would lie elsewhere after the
    // cut. The dimming of a spotlight is everywhere before and after.
    let hit = drawn_in(doc, &band_rect, |o| match o.kind {
        ObjectKind::Spotlight { .. } => o.outer_bounds(),
        _ => peekture_render::drawn_bounds(o, (w, h)).all,
    });
    flatten_objects(doc, &hit);
    let src = &*doc.base;
    let mut img = if vertical {
        let mut out = RgbaImage::new(w - band, h);
        imageops::replace(
            &mut out,
            &imageops::crop_imm(src, 0, 0, a, h).to_image(),
            0,
            0,
        );
        imageops::replace(
            &mut out,
            &imageops::crop_imm(src, b, 0, w - b, h).to_image(),
            a as i64,
            0,
        );
        out
    } else {
        let mut out = RgbaImage::new(w, h - band);
        imageops::replace(
            &mut out,
            &imageops::crop_imm(src, 0, 0, w, a).to_image(),
            0,
            0,
        );
        imageops::replace(
            &mut out,
            &imageops::crop_imm(src, 0, b, w, h - b).to_image(),
            0,
            a as i64,
        );
        out
    };
    if seam != Seam::Straight {
        cut_seam_gap(&mut img, vertical, a as f32, seam, seed);
    }
    doc.base = Arc::new(img);
    let shift = if vertical {
        Pt::new(-(band as f32), 0.0)
    } else {
        Pt::new(0.0, -(band as f32))
    };
    for o in &mut doc.objects {
        let c = o.bounds().center();
        let pos = if vertical { c.x } else { c.y };
        if pos >= b as f32 {
            o.translate(shift);
        }
    }
    true
}

/// Open the gap of a Cut Out seam at `at`: pixels between the two shaped
/// edges become see-through (anti-aliased), Fade ramps both parts out
/// towards white, and the shaped seams get a soft shadow below and right of
/// the first part.
fn cut_seam_gap(img: &mut RgbaImage, vertical: bool, at: f32, seam: Seam, seed: u32) {
    let (w, h) = img.dimensions();
    let (along_len, across_len) = if vertical { (h, w) } else { (w, h) };
    let reach = seam.reach();
    let lo = (at - reach).max(0.0) as u32;
    let hi = ((at + reach).ceil() as u32).min(across_len);
    for along in 0..along_len {
        let (first, second) = seam.edges(along as f32 + 0.5, seed);
        for across in lo..hi {
            let c = across as f32 - at;
            // How much of the pixel stays (Fade: and how far it fades to white).
            let keep = if seam == Seam::Fade {
                let d = (c + 0.5).abs() - Seam::FADE_CORE / 2.0;
                (d / Seam::FADE_RAMP).clamp(0.0, 1.0)
            } else {
                let in_first = (first - c).clamp(0.0, 1.0);
                let in_second = (c + 1.0 - second).clamp(0.0, 1.0);
                in_first.max(in_second)
            };
            if keep >= 1.0 {
                continue;
            }
            let (x, y) = if vertical {
                (across, along)
            } else {
                (along, across)
            };
            let Some(p) = img.get_pixel_mut_checked(x, y) else {
                continue;
            };
            let [r, g, b, alpha] = p.0;
            let alpha = (alpha as f32 * keep).round() as u8;
            p.0 = if seam == Seam::Fade {
                let white = |v: u8| (v as f32 * keep + 255.0 * (1.0 - keep)).round() as u8;
                [white(r), white(g), white(b), alpha]
            } else {
                [r, g, b, alpha]
            };
        }
    }
    if seam.casts_shadow() {
        seam_shadow(img, vertical, lo, hi);
    }
}

/// A soft drop shadow of the strip `[lo, hi)` across the cut, falling only
/// where the image is (partly) see-through: into the seam's gap.
fn seam_shadow(img: &mut RgbaImage, vertical: bool, lo: u32, hi: u32) {
    let (w, h) = img.dimensions();
    let (dx, dy) = Seam::SHADOW_OFFSET;
    // The strip, plus room for the offset and the blur before it.
    let pad = (dx.max(dy) as f32 + 3.0 * Seam::SHADOW_SIGMA).ceil() as u32;
    let start = lo.saturating_sub(pad);
    let (sx, sy, sw, sh) = if vertical {
        (start, 0, hi.saturating_sub(start), h)
    } else {
        (0, start, w, hi.saturating_sub(start))
    };
    if sw == 0 || sh == 0 {
        return;
    }
    let alpha = image::GrayImage::from_fn(sw, sh, |x, y| {
        image::Luma([img.get_pixel_checked(sx + x, sy + y).map_or(0, |p| p.0[3])])
    });
    let soft = imageops::blur(&alpha, Seam::SHADOW_SIGMA);
    let from = lo - start;
    for y in 0..sh {
        for x in 0..sw {
            let across = if vertical { x } else { y };
            if across < from {
                continue;
            }
            let (cx, cy) = (x as i64 - dx, y as i64 - dy);
            let cast = if cx < 0 || cy < 0 {
                0.0
            } else {
                soft.get_pixel_checked(cx as u32, cy as u32)
                    .map_or(0.0, |p| p.0[0] as f32 / 255.0)
            } * Seam::SHADOW_OPACITY;
            let Some(p) = img.get_pixel_mut_checked(sx + x, sy + y) else {
                continue;
            };
            let [r, g, b, a] = p.0;
            let a = a as f32 / 255.0;
            if a >= 1.0 || cast <= 0.0 {
                continue;
            }
            // The pixel over a black shadow.
            let out = a + cast * (1.0 - a);
            let ch = |v: u8| (v as f32 * a / out).round() as u8;
            p.0 = [ch(r), ch(g), ch(b), (out * 255.0).round() as u8];
        }
    }
}

/// Flood fill on the base pixels starting at `p` (Fill tool).
pub fn flood_fill(doc: &mut Document, p: Pt, color: Color, tolerance: i32) -> bool {
    let (w, h) = (doc.width(), doc.height());
    if p.x < 0.0 || p.y < 0.0 || p.x >= w as f32 || p.y >= h as f32 {
        return false;
    }
    let (sx, sy) = (p.x as u32, p.y as u32);
    let target = *doc.base.get_pixel(sx, sy);
    let fill = rgba(color);
    if close(target, fill, 0) {
        return false;
    }
    let img = doc.base_mut();
    let mut seen = vec![false; (w * h) as usize];
    let mut q = VecDeque::from([(sx, sy)]);
    if let Some(s) = seen.get_mut((sy * w + sx) as usize) {
        *s = true;
    }
    while let Some((x, y)) = q.pop_front() {
        img.put_pixel(x, y, fill);
        let neighbors = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        for (nx, ny) in neighbors {
            if nx < w && ny < h {
                let Some(s) = seen.get_mut((ny * w + nx) as usize) else {
                    continue;
                };
                if !*s && close(*img.get_pixel(nx, ny), target, tolerance) {
                    *s = true;
                    q.push_back((nx, ny));
                }
            }
        }
    }
    true
}

/// The eraser's brush: radius in image pixels, how much of the canvas
/// colour it lays down (opacity 0..=1) and whether its edge is soft.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EraserBrush {
    pub radius: f32,
    pub opacity: f32,
    pub antialias: bool,
}

impl EraserBrush {
    /// Whether it erases single pixels.
    pub fn one_pixel(&self) -> bool {
        self.radius < 0.75
    }
}

/// One eraser stroke: how strongly each pixel has been erased so far, so a
/// stroke that passes a pixel twice does not erase it twice (with an
/// opacity below 100 %, it would darken where the stroke overlaps itself).
#[derive(Clone, Debug, Default)]
pub struct EraseStroke {
    width: u32,
    coverage: Vec<u8>,
}

impl EraseStroke {
    pub fn new(doc: &Document) -> Self {
        let (w, h) = (doc.width(), doc.height());
        Self {
            width: w,
            coverage: vec![0; (w as usize) * (h as usize)],
        }
    }
}

/// Eraser: lay the canvas color along the segment `a`–`b` with a round
/// brush. `original` holds the image as it was when the stroke began; each
/// pixel becomes `original` blended toward the canvas color by the most
/// coverage the stroke has given it.
///
/// Returns the pixel rectangle (x, y, width, height) that may have changed,
/// so the display can refresh just that part. Where nothing changes to see,
/// none, and the pixels stay shared with the undo history: a stroke over
/// nothing is no step (`erasing_nothing_changes_nothing`).
pub fn erase_segment(
    doc: &mut Document,
    original: &RgbaImage,
    stroke: &mut EraseStroke,
    a: Pt,
    b: Pt,
    brush: EraserBrush,
) -> Option<(u32, u32, u32, u32)> {
    let color = doc.canvas_color;
    let (w, h) = (doc.width() as i32, doc.height() as i32);
    if original.dimensions() != (doc.width(), doc.height()) || stroke.width != doc.width() {
        return None;
    }
    let opacity = if brush.opacity.is_finite() {
        brush.opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let r = if brush.radius.is_finite() {
        brush.radius.clamp(0.5, 10_000.0)
    } else {
        1.0
    };
    // A brush of one pixel goes from pixel to pixel, with a hard edge: between
    // them it would miss them all, or half erase several
    // (`a_brush_of_one_pixel_erases_that_pixel`).
    let one = brush.one_pixel();
    let (a, b) = if one {
        let middle = |p: Pt| Pt::new(p.x.floor() + 0.5, p.y.floor() + 0.5);
        (middle(a), middle(b))
    } else {
        (a, b)
    };
    let soft = brush.antialias && !one;
    let bb = Rect::from_points(a, b).expand(r + 1.0);
    let x0 = (bb.min.x.floor() as i32).max(0);
    let y0 = (bb.min.y.floor() as i32).max(0);
    let x1 = (bb.max.x.ceil() as i32).min(w);
    let y1 = (bb.max.y.ceil() as i32).min(h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut changed = false;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = Pt::new(x as f32 + 0.5, y as f32 + 0.5);
            let d = peekture_doc::Pt::distance(p, nearest(p, a, b));
            // Soft edge: a one-pixel ramp centred on the brush's rim.
            let cover = if soft {
                (r + 0.5 - d).clamp(0.0, 1.0)
            } else if d <= r {
                1.0
            } else {
                0.0
            };
            let level = (cover * opacity * 255.0).round() as u8;
            let i = y as usize * stroke.width as usize + x as usize;
            let Some(seen) = stroke.coverage.get_mut(i) else {
                continue;
            };
            if level <= *seen {
                continue;
            }
            *seen = level;
            let (x, y) = (x as u32, y as u32);
            let (Some(orig), Some(now)) = (
                original.get_pixel_checked(x, y),
                doc.base.get_pixel_checked(x, y),
            ) else {
                continue;
            };
            let to = blend_toward(*orig, color, f32::from(level) / 255.0);
            // Transparent is transparent, in whatever colour.
            if *now == to || now.0[3] == 0 && to.0[3] == 0 {
                continue;
            }
            if let Some(px) = doc.base_mut().get_pixel_mut_checked(x, y) {
                *px = to;
                changed = true;
            }
        }
    }
    changed.then_some((x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// `from` moved toward `to` by `t` (0..=1), mixed with premultiplied
/// alpha: erasing toward a transparent canvas fades the pixel out instead
/// of darkening it.
fn blend_toward(from: Rgba<u8>, to: Color, t: f32) -> Rgba<u8> {
    if t >= 1.0 {
        return rgba(to);
    }
    let fa = f32::from(from.0[3]) / 255.0;
    let ta = f32::from(to.a) / 255.0;
    let a = fa + (ta - fa) * t;
    if a <= 0.0 {
        return Rgba([0, 0, 0, 0]);
    }
    let mix = |f: u8, c: u8| {
        let pre = f32::from(f) * fa + (f32::from(c) * ta - f32::from(f) * fa) * t;
        (pre / a).round().clamp(0.0, 255.0) as u8
    };
    Rgba([
        mix(from.0[0], to.r),
        mix(from.0[1], to.g),
        mix(from.0[2], to.b),
        (a * 255.0).round().clamp(0.0, 255.0) as u8,
    ])
}

fn nearest(p: Pt, a: Pt, b: Pt) -> Pt {
    let ab = b - a;
    let len2 = ab.x * ab.x + ab.y * ab.y;
    if len2 <= f32::EPSILON {
        return a;
    }
    let t = (((p.x - a.x) * ab.x + (p.y - a.y) * ab.y) / len2).clamp(0.0, 1.0);
    a + ab * t
}

/// Lift the pixels under `rect` into a movable Image object (Selection tool).
/// The hole is filled with the canvas color. Other shapes: [`crate::lift`].
pub fn lift_selection(doc: &mut Document, rect: Rect) -> Option<u64> {
    use crate::lift::{LiftFill, LiftShape, lift};
    lift(doc, &LiftShape::Rect(rect), LiftFill::Transparent)
}

pub(crate) fn add_picture(doc: &mut Document, rect: Rect, pixels: Arc<RgbaImage>) -> u64 {
    let style = Style {
        shadow: false,
        ..Style::default()
    };
    doc.add(ObjectKind::Image { rect, pixels }, style)
}

/// Empty the whole image: its size, in the canvas color, stays, and so do
/// its effects. The whole of it is then the original area, or the canvas
/// shrank to what it was before it grew around an object.
pub fn clear(doc: &mut Document) {
    let (w, h) = (doc.width(), doc.height());
    doc.base = Arc::new(RgbaImage::from_pixel(w, h, rgba(doc.canvas_color)));
    doc.objects.clear();
    doc.original = None;
}

/// Lift the whole image to be moved (Selection tool): the pixels become an
/// Image object beneath the others, which stay editable. Behind it is the
/// canvas color. Objects a crop cut off become part of the pixels: moved,
/// what was cut off would show. Returns every object, the pixels first.
pub fn lift_everything(doc: &mut Document) -> Vec<u64> {
    let cut: Vec<u64> = (doc.objects.iter().filter(|o| o.cut).map(|o| o.id)).collect();
    flatten_objects(doc, &cut);
    let (pixels, objects) = (doc.base.clone(), std::mem::take(&mut doc.objects));
    clear(doc);
    // Added with the others there, then put beneath them: its id was one of
    // theirs when `next_id` was behind (`the_lifted_image_gets_an_id_of_its_own`).
    doc.objects = objects;
    add_picture(doc, doc.bounds(), pixels);
    doc.objects.rotate_right(1);
    doc.objects.iter().map(|o| o.id).collect()
}

/// Copy the flattened pixels under `rect`.
pub fn copy_region(doc: &Document, rect: Rect) -> Option<RgbaImage> {
    let flat = peekture_render::flatten(doc);
    let (x, y, w, h) = rect.to_pixel_bounds(flat.width(), flat.height())?;
    Some(imageops::crop_imm(&flat, x, y, w, h).to_image())
}

/// Paste an image as a floating object, centered at `at` (or the canvas).
pub fn paste_image(doc: &mut Document, img: RgbaImage, at: Option<Pt>) -> u64 {
    let c = at.unwrap_or_else(|| doc.bounds().center());
    let (w, h) = (img.width() as f32, img.height() as f32);
    add_picture(doc, Rect::from_center(c, w * 0.5, h * 0.5), Arc::new(img))
}

/// The objects of `copy` that become part of its picture when it is pasted
/// into another image: those a crop cut off, as they would show there again,
/// and spotlights that dim, as they would dim all of that image.
fn merged_by_paste(copy: &Document) -> Vec<u64> {
    let dims = |o: &Object| matches!(o.kind, ObjectKind::Spotlight { .. }) && o.style.dim > 0.0;
    copy.objects
        .iter()
        .filter(|o| o.cut || dims(o))
        .map(|o| o.id)
        .collect()
}

fn has_effects(doc: &Document) -> bool {
    !doc.effects.is_empty() || doc.corner_radius > 0.5
}

/// Whether [`paste_document`] draws a new picture for `copy`; otherwise it
/// shares the pixels of the copy.
pub fn paste_draws(copy: &Document) -> bool {
    has_effects(copy) || !merged_by_paste(copy).is_empty()
}

/// Paste a whole capture, centered at `at` (or the canvas): its picture,
/// with the effects around it, as an image object and its objects above it,
/// so that it looks as it did. Objects that would look different on another
/// image are part of the picture (`merged_by_paste`). Returns the new ids,
/// the picture's first.
pub fn paste_document(doc: &mut Document, mut copy: Document, at: Option<Pt>) -> Vec<u64> {
    let merged = merged_by_paste(&copy);
    flatten_objects(&mut copy, &merged);
    let objects = std::mem::take(&mut copy.objects);
    let (pixels, origin) = if has_effects(&copy) {
        let out = peekture_render::render(&copy, &Default::default());
        (Arc::new(out.image), out.origin)
    } else {
        (copy.base, Pt::ZERO)
    };
    let c = at.unwrap_or_else(|| doc.bounds().center());
    let (w, h) = (pixels.width() as f32, pixels.height() as f32);
    // On whole pixels, so that picture and objects stay in place against
    // each other.
    let min = Pt::new((c.x - w * 0.5).round(), (c.y - h * 0.5).round());
    let picture = add_picture(doc, Rect::from_xywh(min.x, min.y, w, h), pixels);
    let mut ids = vec![picture];
    for mut o in objects {
        o.translate(min + origin);
        ids.push(doc.add_copy(o));
    }
    ids
}

/// The blurs (solid ones too) over an image object in `ids` that are not in
/// it themselves: they hide a part of it.
pub fn blurs_over(doc: &Document, ids: &[u64]) -> Vec<u64> {
    let mut pictures = Vec::new();
    let mut blurs = Vec::new();
    for o in &doc.objects {
        match o.kind {
            ObjectKind::Image { .. } if ids.contains(&o.id) => pictures.push(o.bounds()),
            ObjectKind::Blur { .. }
                if !ids.contains(&o.id) && pictures.iter().any(|p| overlap(p, &o.bounds())) =>
            {
                blurs.push(o.id);
            }
            _ => {}
        }
    }
    blurs
}

/// The objects `ids` as they look together, on nothing, with what hides a
/// part of them ([`blurs_over`]): what other programs get of copied ones.
pub fn picture_of(doc: &Document, ids: &[u64]) -> Option<RgbaImage> {
    let blurs = blurs_over(doc, ids);
    let mut only = doc.clone();
    (only.objects).retain(|o| ids.contains(&o.id) || blurs.contains(&o.id));
    only.base = Arc::new(RgbaImage::new(doc.width(), doc.height()));
    let area = (only.objects.iter())
        .filter(|o| ids.contains(&o.id))
        .map(visible_bounds)
        .reduce(|a, b| a.union(&b))?;
    copy_region(&only, area)
}

/// How high a text box must be for its text, inside its outline and the
/// padding; `None` for other objects.
fn text_box_height(o: &Object, style: &Style) -> Option<f32> {
    let ObjectKind::Text { rect, text } = &o.kind else {
        return None;
    };
    let width = Object::text_area(rect, style).width().max(10.0);
    let (_, h) = peekture_render::measure_text(text, style, Some(width));
    Some(h + 2.0 * Object::text_padding(style))
}

/// Make a Text box tall enough for its text. Callouts keep their size: text
/// that does not fit is clipped until the box is resized.
pub fn grow_text_box(o: &mut Object) {
    let Some(high) = text_box_height(o, &o.style) else {
        return;
    };
    if let ObjectKind::Text { rect, .. } = &mut o.kind {
        let r = rect.normalized();
        if high > r.height() {
            *rect = Rect::new(r.min, Pt::new(r.max.x, r.min.y + high + 2.0));
        }
    }
}

/// [`grow_text_box`] after the style was `old`, when the new one needs more
/// room: another colour leaves a box alone that was too low before.
pub fn grow_restyled_text_box(o: &mut Object, old: &Style) {
    if o.style != *old && text_box_height(o, &o.style) > text_box_height(o, old) {
        grow_text_box(o);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::History;
    use crate::commands::{Session, execute_id};
    use peekture_doc::BlurMode;

    /// Objects placed past the edge grow the canvas, but never past the size
    /// Peekture allows: placing them again and again at the edge grew it a
    /// third at a time without limit. Canvas Size is held to it the same way.
    #[test]
    fn the_canvas_never_grows_past_the_size_allowed() {
        let mut d = doc(100, 1);
        d.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(1_500_000.0, 0.0, 10.0, 1.0),
            },
            Style::default(),
        );
        assert_eq!(fit_canvas_to_objects(&mut d), None);
        assert_eq!((d.width(), d.height()), (100, 1));
        expand_canvas(&mut d, 0, 0, i32::MAX, 0);
        assert_eq!((d.width(), d.height()), (100, 1));
    }

    /// A redaction added beneath an open text edit is put in without the
    /// counter of ids: the picture got its id, and a click on one of them
    /// changed the other.
    #[test]
    fn the_lifted_image_gets_an_id_of_its_own() {
        let mut from = doc(10, 10);
        let rect = Rect::from_xywh(1.0, 1.0, 3.0, 3.0);
        for _ in 0..2 {
            from.add(ObjectKind::Shape { rect }, Style::default());
        }
        let mut d = doc(10, 10);
        d.objects.clone_from(&from.objects);
        assert_eq!(lift_everything(&mut d), [3, 1, 2]);
        assert!(matches!(d.objects[0].kind, ObjectKind::Image { .. }));
        assert_eq!(d.objects[1..], from.objects);
    }

    fn doc(w: u32, h: u32) -> Document {
        Document::new(RgbaImage::from_pixel(w, h, Rgba([255, 255, 255, 255])))
    }

    /// A thumbnail fits the size asked for, border included, shows what the
    /// export shows (a red image object, a black border) and keeps no copy
    /// of the document.
    #[test]
    fn a_thumbnail_is_small_and_looks_like_the_export() {
        use peekture_doc::Effect;
        let mut d = doc(400, 300);
        d.effects = vec![Effect::Border {
            width: 20.0,
            color: Color::BLACK,
        }];
        // A large image object drawn small: shrunk to its place first.
        let red = RgbaImage::from_pixel(4000, 3000, Rgba([255, 0, 0, 255]));
        let id = paste_image(&mut d, red, Some(Pt::new(200.0, 150.0)));
        if let Some(ObjectKind::Image { rect, .. }) = d.get_mut(id).map(|o| &mut o.kind) {
            *rect = Rect::from_xywh(100.0, 75.0, 200.0, 150.0);
        }
        let t = thumbnail(&d, 80, 60);
        let (w, h) = t.dimensions();
        assert!(w <= 80 && h <= 60 && w >= 70, "{w}x{h}");
        let px = |x, y| t.get_pixel(x, y).0;
        assert_eq!(px(w / 2, h / 2), [255, 0, 0, 255], "the image object");
        assert_eq!(px(0, 0)[..3], [0, 0, 0], "the border");
        assert_eq!(px(w / 2, 6)[..3], [255, 255, 255], "the image");
        assert_eq!(Arc::strong_count(&d.base), 1, "no copy kept");
        // Never enlarged.
        let small = doc(40, 30);
        assert_eq!(thumbnail(&small, 80, 60).dimensions(), (40, 30));
    }

    /// An image object is drawn into the thumbnail from pixels shrunk to its
    /// place, not from its full size.
    #[test]
    fn a_thumbnail_shrinks_image_objects() {
        let mut d = doc(400, 300);
        let red = RgbaImage::from_pixel(4000, 3000, Rgba([255, 0, 0, 255]));
        let id = paste_image(&mut d, red, Some(Pt::new(200.0, 150.0)));
        if let Some(ObjectKind::Image { rect, .. }) = d.get_mut(id).map(|o| &mut o.kind) {
            *rect = Rect::from_xywh(100.0, 75.0, 200.0, 150.0);
        }
        let small = small_copy(&d, 80, 60);
        let Some(ObjectKind::Image { pixels, .. }) = small.objects.last().map(|o| &o.kind) else {
            panic!("no image object");
        };
        assert_eq!(pixels.dimensions(), (40, 30));
    }

    /// A border too large for the export is left out of the thumbnail too:
    /// scaled down it fits, and would show a frame the export does not.
    #[test]
    fn a_thumbnail_leaves_out_what_the_export_does() {
        use peekture_doc::Effect;
        let mut d = doc(2000, 1000);
        d.effects = vec![Effect::Border {
            width: 50_000.0,
            color: Color::BLACK,
        }];
        let t = thumbnail(&d, 100, 100);
        assert_eq!(t.dimensions(), (100, 50));
        assert_eq!(t.get_pixel(0, 0).0, [255, 255, 255, 255]);
    }

    /// Resizing the image scales the corner radius, the border, shadow and
    /// torn-edge sizes and a blur's strength with it, by the factor that
    /// scales line widths (the geometric mean of the two factors). Colour
    /// settings and a Spotlight's intensity stay as they were.
    #[test]
    fn resizing_scales_effects_corners_and_blur() {
        use peekture_doc::Effect;
        let mut d = doc(100, 80);
        d.corner_radius = 10.0;
        d.effects = vec![
            Effect::Border {
                width: 6.0,
                color: Color::BLACK,
            },
            Effect::Shadow {
                offset: 8.0,
                blur: 16.0,
                color: Color::BLACK,
            },
            Effect::TornEdge {
                size: 14.0,
                top: true,
                right: false,
                bottom: false,
                left: false,
            },
            Effect::ColorAdjust {
                brightness: 0.5,
                contrast: 0.5,
                saturation: 0.5,
            },
        ];
        let style = |intensity| Style {
            intensity,
            ..Style::default()
        };
        let rect = Rect::from_xywh(10.0, 10.0, 20.0, 20.0);
        let blur = d.add(ObjectKind::Blur { rect }, style(6.0));
        let strong = d.add(ObjectKind::Blur { rect }, style(900.0));
        let spot = d.add(
            ObjectKind::Spotlight {
                rect,
                corners: Vec::new(),
            },
            style(6.0),
        );
        let original = d.clone();

        resize(&mut d, 400, 320);
        assert_eq!(d.corner_radius, 40.0);
        assert_eq!(
            d.effects[..3],
            [
                Effect::Border {
                    width: 24.0,
                    color: Color::BLACK
                },
                Effect::Shadow {
                    offset: 32.0,
                    blur: 64.0,
                    color: Color::BLACK
                },
                Effect::TornEdge {
                    size: 56.0,
                    top: true,
                    right: false,
                    bottom: false,
                    left: false
                },
            ]
        );
        assert_eq!(d.effects[3], original.effects[3]);
        let intensity = |d: &Document, id| d.get(id).unwrap().style.intensity;
        assert_eq!(intensity(&d, blur), 24.0);
        assert_eq!(intensity(&d, strong), 3600.0, "beyond what the panel sets");
        assert_eq!(intensity(&d, spot), 6.0, "not a blur");

        // And back: as it was.
        resize(&mut d, 100, 80);
        assert_eq!(d.corner_radius, original.corner_radius);
        assert_eq!(d.effects, original.effects);
        assert_eq!(intensity(&d, blur), 6.0);
        assert_eq!(intensity(&d, strong), 900.0);

        // Four times wider only: by the geometric mean, 2 (the arithmetic
        // one gives 2.5, and a resize and its inverse would not cancel).
        resize(&mut d, 400, 80);
        assert_eq!(d.corner_radius, 20.0);
        assert_eq!(intensity(&d, blur), 12.0);
        let width = |d: &Document| d.get(spot).unwrap().style.width;
        assert_eq!(width(&d), width(&original) * 2.0);
    }

    /// Erases along `segments` in one stroke on a white 40×40 image.
    fn erase(canvas: Color, brush: EraserBrush, segments: &[(Pt, Pt)]) -> RgbaImage {
        let mut d = doc(40, 40);
        d.canvas_color = canvas;
        let original = (*d.base).clone();
        let mut stroke = EraseStroke::new(&d);
        for (a, b) in segments {
            erase_segment(&mut d, &original, &mut stroke, *a, *b, brush);
        }
        (*d.base).clone()
    }

    /// Over the canvas colour, transparent pixels or beside the image.
    #[test]
    fn erasing_nothing_changes_nothing() {
        let brush = EraserBrush {
            radius: 6.0,
            opacity: 0.5,
            antialias: true,
        };
        let clear = Color::rgba(255, 255, 255, 0);
        for (pixel, canvas, at, changes) in [
            ([255, 255, 255, 255], Color::WHITE, 20.0, false),
            ([0, 0, 0, 0], clear, 20.0, false),
            ([255, 255, 255, 255], Color::BLACK, -30.0, false),
            ([255, 255, 255, 255], Color::BLACK, 20.0, true),
        ] {
            let mut d = Document::new(RgbaImage::from_pixel(40, 40, Rgba(pixel)));
            d.canvas_color = canvas;
            let before = d.clone();
            let mut stroke = EraseStroke::new(&d);
            let at = Pt::new(at, at);
            let region = erase_segment(&mut d, &before.base, &mut stroke, at, at, brush);
            assert_eq!(region.is_some(), changes, "{pixel:?} {canvas:?}");
            assert_eq!(!d.same_as(&before), changes, "{pixel:?} {canvas:?}");
        }
    }

    #[test]
    fn a_brush_of_one_pixel_erases_that_pixel() {
        for antialias in [false, true] {
            let brush = EraserBrush {
                radius: 0.5,
                opacity: 1.0,
                antialias,
            };
            let black = |segment| {
                let img = erase(Color::BLACK, brush, &[segment]);
                assert!(img.pixels().all(|p| p.0[0] == 0 || p.0[0] == 255));
                let at = img.enumerate_pixels().filter(|(_, _, p)| p.0[0] == 0);
                at.map(|(x, y, _)| (x, y)).collect::<Vec<_>>()
            };
            // Wherever in the pixel the click is.
            for at in [(20.02, 20.02), (20.5, 20.5), (20.97, 20.03)] {
                let p = Pt::new(at.0, at.1);
                assert_eq!(black((p, p)), [(20, 20)], "{at:?} {antialias}");
            }
            let row = black((Pt::new(5.1, 7.9), Pt::new(8.9, 7.1)));
            assert_eq!(row, [(5, 7), (6, 7), (7, 7), (8, 7)], "{antialias}");
            let slope = black((Pt::new(5.5, 5.5), Pt::new(8.5, 8.5)));
            assert_eq!(slope, [(5, 5), (6, 6), (7, 7), (8, 8)], "{antialias}");
        }
    }

    #[test]
    fn the_eraser_lays_the_canvas_colour_once_per_stroke() {
        let brush = |opacity, antialias| EraserBrush {
            radius: 6.0,
            opacity,
            antialias,
        };
        let c = Pt::new(20.0, 20.0);
        let black = Color::BLACK;
        // Full opacity, hard edge: the canvas colour exactly, inside only.
        let img = erase(black, brush(1.0, false), &[(c, c)]);
        assert_eq!(img.get_pixel(20, 20).0, [0, 0, 0, 255]);
        assert_eq!(img.get_pixel(20, 27).0, [255, 255, 255, 255]);
        // Half opacity: grey; going over the same spot again in the same
        // stroke changes nothing.
        let once = erase(black, brush(0.5, false), &[(c, c)]);
        let twice = erase(
            black,
            brush(0.5, false),
            &[(c, c), (c, Pt::new(21.0, 20.0)), (c, c)],
        );
        assert_eq!(once.get_pixel(20, 20).0, [127, 127, 127, 255]);
        assert_eq!(twice.get_pixel(20, 20), once.get_pixel(20, 20));
        // Soft edge: a pixel on the rim is partly erased, the hard brush
        // takes it or leaves it.
        let soft = erase(black, brush(1.0, true), &[(c, c)]);
        let rim = soft.get_pixel(25, 22).0; // 6.04 px from the centre
        assert!(rim[0] > 0 && rim[0] < 255, "rim {rim:?}");
        // A transparent canvas fades pixels out instead of darkening them.
        let faded = erase(Color::TRANSPARENT, brush(0.5, false), &[(c, c)]);
        assert_eq!(faded.get_pixel(20, 20).0, [255, 255, 255, 127]);
        let gone = erase(Color::TRANSPARENT, brush(1.0, false), &[(c, c)]);
        assert_eq!(gone.get_pixel(20, 20).0, [0, 0, 0, 0]);
        // Hostile brushes and a stale stroke do nothing harmful.
        for r in [f32::NAN, -5.0, f32::INFINITY, 1e9] {
            let b = EraserBrush {
                radius: r,
                opacity: f32::NAN,
                antialias: true,
            };
            erase(black, b, &[(c, Pt::new(f32::MAX, -f32::MAX))]);
        }
        let mut d = doc(10, 10);
        let original = (*d.base).clone();
        let mut stale = EraseStroke::new(&doc(5, 5));
        assert_eq!(
            erase_segment(&mut d, &original, &mut stale, c, c, brush(1.0, true)),
            None
        );
    }

    #[test]
    fn the_canvas_grows_by_what_is_visible_and_no_more() {
        let rect = Rect::from_xywh(40.0, 40.0, 60.0, 60.0);
        let plain = Style {
            shadow: false,
            width: 0.0,
            ..Style::default()
        };

        // No shadow, exactly in the bottom right corner: nothing changes.
        let mut d = doc(100, 100);
        let id = d.add(ObjectKind::Shape { rect }, plain.clone());
        assert_eq!(fit_canvas_to_objects(&mut d), None);
        // Three pixels past the right border: three pixels more, on that side only.
        if let Some(o) = d.get_mut(id) {
            o.translate(Pt::new(3.0, 0.0));
        }
        assert_eq!(fit_canvas_to_objects(&mut d), Some((0, 0, 3, 0)));

        // A shadow adds its reach on the sides it falls towards.
        let reach = peekture_render::SHADOW_REACH as i32;
        for (dir, grow) in [
            ([1, 1], (0, 0, reach, reach)),
            ([1, 0], (0, 0, reach, 0)),
            ([0, 1], (0, 0, 0, reach)),
            ([-1, -1], (0, 0, 0, 0)),
        ] {
            let mut d = doc(100, 100);
            let style = Style {
                shadow: true,
                shadow_dir: dir,
                ..plain.clone()
            };
            d.add(ObjectKind::Shape { rect }, style);
            let expected = (grow != (0, 0, 0, 0)).then_some(grow);
            assert_eq!(fit_canvas_to_objects(&mut d), expected, "shadow {dir:?}");
        }

        // An outline lies inside the rectangle.
        let mut d = doc(100, 100);
        let outlined = Style {
            width: 6.0,
            ..plain
        };
        d.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
            },
            outlined,
        );
        assert_eq!(fit_canvas_to_objects(&mut d), None);
    }

    /// Also in a low box, where the text is drawn nearer to the edge than its
    /// padding: it lay on the outline.
    #[test]
    fn a_text_box_grows_for_a_style_that_needs_more_room() {
        let style = |width, stroke| Style {
            font_size: 12.0,
            width,
            stroke,
            ..Style::default()
        };
        let thin = style(1.0, Color::RED);
        let text = |high: f32| Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Text {
                rect: Rect::from_xywh(10.0, 10.0, 200.0, high),
                text: "Hello".into(),
            },
            style: thin.clone(),
        };
        let mut o = text(40.0);
        o.style = style(20.0, Color::RED);
        grow_restyled_text_box(&mut o, &thin);
        let area = Object::text_area(&o.bounds(), &o.style);
        assert_eq!(area.min, Pt::new(34.0, 34.0), "clear of the outline");
        assert!(area.height() > 12.0);
        let mut low = text(12.0);
        low.style = style(1.0, Color::BLUE);
        grow_restyled_text_box(&mut low, &thin);
        assert_eq!(low.bounds().height(), 12.0);
    }

    /// Text (black and white columns and rows, up to its very edges) under a
    /// blur that fits it tightly, on white: resized and back, nothing of it
    /// shows beside the blur.
    #[test]
    fn a_redaction_still_covers_its_text_after_resizing() {
        let sizes: [&[(u32, u32)]; 5] = [
            &[(100, 80), (200, 160)],
            &[(100, 80), (200, 160), (100, 80), (200, 160)],
            &[(67, 53), (200, 160)],
            &[(300, 240)],
            &[(500, 80), (200, 160)],
        ];
        let boxes = [
            Rect::from_xywh(81.0, 61.0, 38.0, 13.0),
            // At the corner of the image: never past its border.
            Rect::from_xywh(0.0, 0.0, 41.0, 15.0),
        ];
        for mode in [BlurMode::Gaussian, BlurMode::Pixelate, BlurMode::Solid] {
            for text in boxes {
                for steps in sizes {
                    let base = RgbaImage::from_fn(200, 160, |x, y| {
                        let inside = text.contains(Pt::new(x as f32 + 0.5, y as f32 + 0.5));
                        let edge = x + 1 == text.max.x as u32 || y + 1 == text.max.y as u32;
                        let ink = inside && (edge || (x / 2 + y / 3) % 2 == 0);
                        Rgba(if ink { [0, 0, 0, 255] } else { [255; 4] })
                    });
                    let mut d = Document::new(base);
                    let style = Style {
                        blur: mode,
                        intensity: 10.0,
                        ..Style::default()
                    };
                    let id = d.add(ObjectKind::Blur { rect: text }, style);
                    let mut h = History::default();
                    let mut s = Session::new(&mut d, &mut h, Vec::new());
                    for (w, h) in steps {
                        let size = serde_json::json!({ "width": w, "height": h });
                        execute_id(&mut s, "image.resize", &size).unwrap();
                        let covered = s.doc.get(id).unwrap().bounds();
                        assert_eq!(s.doc.bounds().union(&covered), s.doc.bounds());
                        assert_eq!(fit_canvas_growth(s.doc), None);
                        let shown = peekture_render::render(s.doc, &Default::default()).image;
                        for (x, y, p) in shown.enumerate_pixels() {
                            assert!(
                                covered.contains(Pt::new(x as f32 + 0.5, y as f32 + 0.5))
                                    || p.0 == [255; 4],
                                "{mode:?} {text:?} {steps:?}: {p:?} at {x}, {y}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// Text up to the very edges of a filled rectangle, on white: at no size,
    /// also after several, anything of it shows beside the rectangle, which
    /// lies where it did within half a pixel, and the picture is that without
    /// the text. Taken away, the text is there still.
    #[test]
    fn a_filled_rectangle_still_covers_its_text_after_resizing() {
        let sizes: [&[(u32, u32)]; 8] = [
            &[(100, 80)],
            &[(67, 53), (200, 160)],
            &[(150, 120)],
            &[(260, 208)],
            &[(500, 400)],
            &[(1000, 100)],
            &[(20, 16)],
            &[(137, 111), (200, 160), (90, 72), (301, 240), (200, 160)],
        ];
        let r = Rect::from_xywh;
        let texts: [&[Rect]; 4] = [
            &[r(81.0, 61.0, 38.0, 13.0)],
            // At the corner of the image, and across it.
            &[r(0.0, 0.0, 41.0, 15.0)],
            &[r(0.0, 70.0, 200.0, 13.0)],
            // Side by side and overlapping.
            &[
                r(40.0, 50.0, 45.0, 13.0),
                r(85.0, 50.0, 30.0, 13.0),
                r(70.0, 58.0, 30.0, 30.0),
            ],
        ];
        let rectangle = |outline| Style {
            fill: Color::rgb(20, 40, 200),
            stroke: if outline {
                Color::BLACK
            } else {
                Color::TRANSPARENT
            },
            width: 3.0,
            shadow: false,
            ..Style::default()
        };
        for boxes in texts {
            for (steps, outline) in sizes.iter().flat_map(|s| [(s, false), (s, true)]) {
                let hidden = |x: u32, y: u32| {
                    let p = Pt::new(x as f32 + 0.5, y as f32 + 0.5);
                    boxes.iter().any(|b| b.contains(p))
                };
                let white = RgbaImage::from_pixel(200, 160, Rgba([255; 4]));
                let mut text = white.clone();
                for (x, y, p) in text.enumerate_pixels_mut() {
                    if hidden(x, y) && !(x % 5 == 2 && y % 7 == 3) {
                        *p = Rgba([0, 0, 0, 255]);
                    }
                }
                let [mut with, mut without] = [text, white].map(|base| {
                    let mut d = Document::new(base);
                    for rect in boxes {
                        d.add(ObjectKind::Shape { rect: *rect }, rectangle(outline));
                    }
                    d
                });
                for (w, h) in *steps {
                    resize(&mut with, *w, *h);
                    resize(&mut without, *w, *h);
                    for d in [&mut with, &mut without] {
                        d.align_to_pixels();
                    }
                    assert_eq!(with.objects, without.objects);
                    let (a, b) = (picture(&with), picture(&without));
                    let off = a
                        .enumerate_pixels()
                        .find(|(x, y, p)| *p != b.get_pixel(*x, *y));
                    assert!(off.is_none(), "{boxes:?} {steps:?} {w}×{h}: {off:?}");
                    if steps.len() == 1 {
                        let (sx, sy) = (*w as f32 / 200.0, *h as f32 / 160.0);
                        for (o, was) in with.objects.iter().zip(boxes) {
                            let (r, was) = (o.bounds(), was.scale(sx, sy));
                            for (a, b) in [(r.min, was.min), (r.max, was.max)] {
                                assert!((a.x - b.x).abs() <= 0.5 && (a.y - b.y).abs() <= 0.5);
                            }
                        }
                    }
                }
                with.objects.clear();
                let dark = with.base.pixels().filter(|p| p[0] < 100).count();
                // With an outline, too thin once small, nothing is kept of it.
                assert!(dark > 0 || outline, "the text is gone: {boxes:?} {steps:?}");
            }
        }
    }

    /// One that lets the image through hides nothing: that is resampled as
    /// any other part of it.
    #[test]
    fn a_shape_that_hides_nothing_changes_nothing_of_the_resized_image() {
        let base = RgbaImage::from_fn(60, 40, |x, y| {
            Rgba([
                (x * 4) as u8,
                (y * 6) as u8,
                ((x / 3 + y / 2) % 2 * 255) as u8,
                255,
            ])
        });
        let mut plain = Document::new(base);
        let filled = Style {
            fill: Color::BLUE,
            width: 4.0,
            ..Style::default()
        };
        let see_through = [
            Style {
                fill: Color::TRANSPARENT,
                ..filled.clone()
            },
            Style {
                opacity: 0.5,
                ..filled.clone()
            },
            Style {
                shape: ShapeKind::Ellipse,
                ..filled.clone()
            },
        ];
        let docs = see_through.map(|style| {
            let mut d = plain.clone();
            d.add(
                ObjectKind::Shape {
                    rect: Rect::from_xywh(10.0, 10.0, 30.0, 20.0),
                },
                style,
            );
            d
        });
        // A thumbnail, which is made often, does without the work.
        let mut d = plain.clone();
        let rect = Rect::from_xywh(11.0, 11.0, 30.0, 20.0);
        d.add(ObjectKind::Shape { rect }, filled.clone());
        assert!(small_copy(&d, 30, 20).base == small_copy(&plain, 30, 20).base);
        resize(&mut plain, 90, 70);
        for mut d in docs {
            resize(&mut d, 90, 70);
            assert!(d.base == plain.base, "{:?}", d.objects);
        }
        // Between the dashes of an outline it shows: only what is inside is hidden.
        let mut o = Object {
            id: 1,
            cut: false,
            kind: ObjectKind::Shape {
                rect: Rect::from_xywh(10.0, 10.0, 30.0, 20.0),
            },
            style: Style {
                dashed: true,
                stroke: Color::RED,
                ..filled
            },
        };
        assert_eq!(hidden_by(&o, 60, 40), Some((12, 12, 26, 16)));
        o.style.dashed = false;
        o.style.stroke.a = 128;
        assert_eq!(hidden_by(&o, 60, 40), Some((12, 12, 26, 16)));
        o.style.stroke.a = 255;
        assert_eq!(hidden_by(&o, 60, 40), Some((10, 10, 30, 20)));
        // Out of the image, and cut off by its edge.
        assert_eq!(hidden_by(&o, 10, 40), None);
        assert_eq!(hidden_by(&o, 20, 15), Some((10, 10, 10, 5)));
    }

    /// Only resizing the image makes a blur larger: moved or restyled it
    /// keeps its size, and in a thumbnail it only goes to whole pixels.
    #[test]
    fn a_blur_grows_only_with_the_image() {
        let mut d = Document::new(RgbaImage::new(200, 160));
        let rect = Rect::from_xywh(81.0, 61.0, 38.0, 13.0);
        let id = d.add(ObjectKind::Blur { rect }, Style::default());
        let mut h = History::default();
        let mut s = Session::new(&mut d, &mut h, vec![id]);
        for (cmd, p) in [
            ("object.move", serde_json::json!({ "dx": 5, "dy": 3 })),
            (
                "object.setStyle",
                serde_json::json!({ "style": { "intensity": 20 } }),
            ),
        ] {
            execute_id(&mut s, cmd, &p).unwrap();
        }
        assert_eq!(
            d.get(id).unwrap().bounds(),
            rect.translate(Pt::new(5.0, 3.0))
        );
        let small = small_copy(&d, 50, 40);
        let want = Rect::new(Pt::new(21.0, 16.0), Pt::new(31.0, 20.0));
        assert_eq!(small.get(id).unwrap().bounds(), want);
        // Back at its size: 3 px of the small image and 3 more of this one
        // on every side, besides the rounding.
        resize(&mut d, 100, 80);
        resize(&mut d, 200, 160);
        let grown = d.get(id).unwrap().bounds();
        assert_eq!(grown, Rect::new(Pt::new(74.0, 52.0), Pt::new(136.0, 90.0)));
    }

    #[test]
    fn crop_moves_objects() {
        let mut d = doc(100, 100);
        let id = d.add(
            ObjectKind::Step {
                center: Pt::new(50.0, 50.0),
                number: 1,
                turn: peekture_doc::Object::STEP_TURN,
                stretch: None,
            },
            Style::default(),
        );
        assert!(crop(&mut d, Rect::from_xywh(10.0, 20.0, 80.0, 70.0)));
        assert_eq!((d.width(), d.height()), (80, 70));
        let ObjectKind::Step { center, .. } = d.get(id).unwrap().kind else {
            panic!("not a step")
        };
        assert_eq!(center, Pt::new(40.0, 30.0));
    }

    fn picture(d: &Document) -> RgbaImage {
        peekture_render::flatten(d)
    }

    /// Flattening objects, by Flatten or by a Cut Out through them, changes
    /// nothing of the picture: a text under a blur that is flattened came out
    /// on top of it, readable, and a callout on top of the arrow over it.
    /// Dimming by a spotlight stays on what is beneath it.
    #[test]
    fn what_lies_beneath_a_flattened_object_goes_with_it() {
        let rect = Rect::from_xywh;
        let text = |r| ObjectKind::Text {
            rect: r,
            text: "secret".into(),
        };
        let blur = Style {
            blur: BlurMode::Solid,
            shadow: false,
            ..Style::default()
        };
        // A row of objects from the bottom up; the last is cut through (its
        // lower part lies in the band 150 to 170) and the first `n` are
        // flattened with it; the others stay.
        let blurred = vec![
            (text(rect(30.0, 40.0, 120.0, 40.0)), Style::default()),
            (text(rect(200.0, 40.0, 80.0, 40.0)), Style::default()),
            (
                ObjectKind::Blur {
                    rect: rect(20.0, 30.0, 140.0, 130.0),
                },
                blur,
            ),
        ];
        // The arrow lies over the callout, that over the text.
        let chain = vec![
            (text(rect(30.0, 5.0, 80.0, 25.0)), Style::default()),
            (text(rect(200.0, 20.0, 80.0, 30.0)), Style::default()),
            (
                ObjectKind::Callout {
                    rect: rect(40.0, 40.0, 100.0, 50.0),
                    tail: Pt::new(100.0, 110.0),
                    text: "Hi".into(),
                    extra_tails: Vec::new(),
                },
                Style::default(),
            ),
            (
                ObjectKind::Arrow {
                    a: Pt::new(80.0, 70.0),
                    b: Pt::new(80.0, 160.0),
                },
                Style::default(),
            ),
        ];
        let dimmed = vec![
            (text(rect(200.0, 20.0, 80.0, 30.0)), Style::default()),
            (
                ObjectKind::Spotlight {
                    rect: rect(30.0, 60.0, 100.0, 100.0),
                    corners: Vec::new(),
                },
                Style::default(),
            ),
        ];
        for (name, objects, kept) in [
            ("blur", blurred, vec![1]),
            ("chain", chain, vec![1]),
            ("spotlight", dimmed, vec![]),
        ] {
            let mut d = doc(300, 200);
            let ids: Vec<u64> = objects.into_iter().map(|(k, s)| d.add(k, s)).collect();
            let kept: Vec<u64> = kept.into_iter().map(|i: usize| ids[i]).collect();
            let left = |d: &Document| d.objects.iter().map(|o| o.id).collect::<Vec<_>>();
            let before = picture(&d);

            let mut cut = d.clone();
            assert!(cut_out(&mut cut, false, 150.0, 170.0, Seam::Straight, 0));
            assert_eq!(left(&cut), kept, "{name}");
            let after = picture(&cut);
            for (x, y, p) in after.enumerate_pixels() {
                let was = before.get_pixel(x, if y < 150 { y } else { y + 20 });
                assert_eq!(p, was, "{name}: {x}, {y}");
            }

            let mut h = History::default();
            let mut s = Session::new(&mut d, &mut h, vec![*ids.last().unwrap()]);
            let reply = execute_id(&mut s, "image.flatten", &serde_json::json!({})).unwrap();
            let mut flat = ids.clone();
            flat.retain(|id| !kept.contains(id));
            assert_eq!(reply["flattened"], serde_json::json!(flat), "{name}");
            assert_eq!(left(&d), kept, "{name}");
            assert!(picture(&d) == before, "{name}: Flatten changed the picture");
        }
    }

    /// After a crop, and after Canvas Size with the same sides taken off, the
    /// objects that reach out of the box are there still, cut off at the edge;
    /// those outside are gone. What is in the box looks the same, but for a
    /// blur or a magnifier, which has less to draw from. The image has the
    /// size asked for, also after the next edit, and one undo brings
    /// everything back.
    #[test]
    fn a_crop_keeps_the_objects_it_cuts() {
        use Is::{Cut, Gone, Whole};
        #[derive(Clone, Copy, PartialEq, Debug)]
        enum Is {
            Whole,
            Cut,
            Gone,
        }
        let rect = Rect::from_xywh;
        let shape = |x, y, w, h| ObjectKind::Shape {
            rect: rect(x, y, w, h),
        };
        let text = |x, y, w, h| ObjectKind::Text {
            rect: rect(x, y, w, h),
            text: "secret".into(),
        };
        let plain = Style {
            shadow: false,
            ..Style::default()
        };
        let shadow = |dir| Style {
            shadow: true,
            shadow_dir: dir,
            ..Style::default()
        };
        let blur = |mode| Style {
            blur: mode,
            intensity: 12.0,
            ..plain.clone()
        };
        let round = Style {
            shape: peekture_doc::ShapeKind::Ellipse,
            zoom: 2.0,
            ..plain.clone()
        };
        let spot = |r| ObjectKind::Spotlight {
            rect: r,
            corners: Vec::new(),
        };
        let line = |a, b| ObjectKind::Arrow { a, b };
        // The box is 100, 100 to 300, 250.
        let mut cases = vec![
            (
                "arrow over a callout",
                vec![
                    (shape(255.0, 210.0, 30.0, 30.0), plain.clone(), Whole),
                    (
                        ObjectKind::Callout {
                            rect: rect(130.0, 120.0, 100.0, 40.0),
                            tail: Pt::new(150.0, 185.0),
                            text: "Hi".into(),
                            extra_tails: Vec::new(),
                        },
                        shadow([1, 1]),
                        Whole,
                    ),
                    (
                        line(Pt::new(160.0, 140.0), Pt::new(380.0, 140.0)),
                        shadow([1, 1]),
                        Cut,
                    ),
                ],
            ),
            (
                "spotlight outside",
                vec![
                    (text(120.0, 120.0, 90.0, 40.0), plain.clone(), Whole),
                    (spot(rect(10.0, 10.0, 50.0, 50.0)), plain.clone(), Cut),
                    (shape(200.0, 180.0, 30.0, 30.0), plain.clone(), Whole),
                ],
            ),
            (
                "two spotlights",
                vec![
                    (spot(rect(60.0, 120.0, 90.0, 60.0)), plain.clone(), Cut),
                    (spot(rect(140.0, 130.0, 90.0, 60.0)), round.clone(), Whole),
                ],
            ),
            (
                "magnifiers",
                vec![
                    (text(130.0, 130.0, 60.0, 30.0), plain.clone(), Whole),
                    (text(130.0, 200.0, 60.0, 30.0), plain.clone(), Whole),
                    (
                        ObjectKind::Magnify {
                            rect: rect(90.0, 110.0, 130.0, 70.0),
                            source: None,
                        },
                        round.clone(),
                        Cut,
                    ),
                    (
                        ObjectKind::Magnify {
                            rect: rect(120.0, 190.0, 90.0, 50.0),
                            source: None,
                        },
                        round,
                        Whole,
                    ),
                ],
            ),
            (
                "highlighter",
                vec![
                    (text(130.0, 130.0, 60.0, 30.0), plain.clone(), Whole),
                    (
                        ObjectKind::Highlight {
                            points: vec![Pt::new(50.0, 150.0), Pt::new(180.0, 140.0)],
                        },
                        Style {
                            width: 20.0,
                            ..plain.clone()
                        },
                        Cut,
                    ),
                ],
            ),
            (
                "shadows alone",
                vec![
                    (shape(240.0, 150.0, 58.0, 20.0), shadow([1, 0]), Cut),
                    (shape(62.0, 200.0, 34.0, 20.0), shadow([1, 0]), Cut),
                    (shape(120.0, 91.0, 20.0, 8.0), shadow([0, -1]), Cut),
                    // Up to the edge on the side without a shadow.
                    (shape(150.0, 100.0, 20.0, 20.0), shadow([1, 1]), Whole),
                ],
            ),
        ];
        for mode in [BlurMode::Gaussian, BlurMode::Pixelate, BlurMode::Solid] {
            cases.push((
                "blur over texts",
                vec![
                    (text(120.0, 120.0, 70.0, 30.0), plain.clone(), Whole),
                    (text(210.0, 190.0, 70.0, 30.0), plain.clone(), Whole),
                    // Outside the box, but mixed into it by the blur.
                    (shape(55.0, 120.0, 44.0, 40.0), plain.clone(), Gone),
                    (
                        ObjectKind::Blur {
                            rect: rect(50.0, 110.0, 150.0, 60.0),
                        },
                        blur(mode),
                        Cut,
                    ),
                    (shape(10.0, 200.0, 20.0, 20.0), plain.clone(), Gone),
                ],
            ));
        }
        let commands = [
            (
                "image.crop",
                serde_json::json!({ "x": 100, "y": 100, "width": 200, "height": 150 }),
            ),
            (
                "image.canvasSize",
                serde_json::json!({ "left": -100, "top": -100, "right": -100, "bottom": -50 }),
            ),
        ];
        for (name, objects) in cases {
            for (id, params) in &commands {
                let base = RgbaImage::from_fn(400, 300, |x, y| {
                    let v = if (x / 7 + y / 5) % 2 == 0 { 240 } else { 150 };
                    Rgba([v, (x / 2) as u8, 255 - (y / 2) as u8, 255])
                });
                let mut d = Document::new(base);
                let mut kept = Vec::new();
                for (kind, style, stays) in objects.clone() {
                    let id = d.add(kind, style);
                    if stays != Gone {
                        kept.push((id, stays == Cut));
                    }
                }
                assert_eq!(fit_canvas_growth(&d), None, "{name}");
                let before = d.clone();
                let shown = imageops::crop_imm(&picture(&d), 100, 100, 200, 150).to_image();
                let mut h = History::default();
                execute_id(&mut Session::new(&mut d, &mut h, Vec::new()), id, params).unwrap();
                let ids: Vec<_> = d.objects.iter().map(|o| (o.id, o.cut)).collect();
                assert_eq!(ids, kept, "{id}: {name}");
                assert_eq!((d.width(), d.height()), (200, 150));
                if !matches!(name, "magnifiers" | "blur over texts") {
                    for (x, y, p) in picture(&d).enumerate_pixels() {
                        assert_eq!(p, shown.get_pixel(x, y), "{id}: {name} at {x}, {y}");
                    }
                }
                assert_eq!(fit_canvas_to_objects(&mut d), None, "{id}: {name}");
                d.add(shape(20.0, 20.0, 10.0, 10.0), plain.clone());
                assert_eq!(fit_canvas_to_objects(&mut d), None, "{id}: {name}");
                d.remove(d.objects.last().unwrap().id);
                h.undo(&mut d).unwrap();
                assert_eq!(d.objects, before.objects, "{id}: {name}");
                assert!(Arc::ptr_eq(&d.base, &before.base), "{id}: {name}");
            }
        }
    }

    /// Cropped to its lens, or trimmed, a magnifier apart from what it
    /// enlarges shows the same as before; one whose source stays is still an
    /// object.
    #[test]
    fn a_lens_keeps_its_picture_when_its_source_is_cropped_away() {
        let magnified = || {
            let mut d = doc(400, 300);
            let mut base = RgbaImage::from_pixel(400, 300, Rgba([255; 4]));
            for (x, y) in [(150, 150), (260, 200)] {
                imageops::replace(
                    &mut base,
                    &RgbaImage::from_pixel(20, 20, Rgba([9, 99, 9, 255])),
                    x,
                    y,
                );
            }
            d.base = Arc::new(base);
            let kind = ObjectKind::Magnify {
                rect: Rect::from_xywh(200.0, 100.0, 120.0, 120.0),
                source: Some(Rect::from_xywh(20.0, 20.0, 60.0, 60.0)),
            };
            let style = Style {
                zoom: 2.0,
                lens_apart: true,
                ..Style::default()
            };
            d.add(kind, style);
            d
        };
        let shown = |d: &Document, x: u32, y: u32, w: u32, h: u32| {
            imageops::crop_imm(&peekture_render::flatten(d), x, y, w, h).to_image()
        };
        for (x, y, w, h, stays) in [
            (190, 90, 150, 150, false),
            (50, 10, 300, 250, false),
            (10, 10, 330, 250, true),
        ] {
            let mut d = magnified();
            let was = shown(&d, x, y, w, h);
            assert!(crop(
                &mut d,
                Rect::from_xywh(x as f32, y as f32, w as f32, h as f32)
            ));
            assert_eq!(!d.objects.is_empty(), stays, "{x} {y}");
            assert!(shown(&d, 0, 0, w, h) == was, "{x} {y}");
        }
        // The source is in the empty margin.
        let mut d = magnified();
        assert!(trim(&mut d));
        let part = d.objects[0].lens_source().unwrap();
        assert_eq!(d.bounds().intersect(&part), part);
    }

    /// What tells whether an object is in the box is what shows of it, not its
    /// bounds: a frame around the box and a slanted arrow or stroke past its
    /// corner go. They stayed, nowhere to be seen, and with everything
    /// selected and moved the image grew around them.
    #[test]
    fn a_crop_deletes_what_does_not_show_in_the_box() {
        let line = [Pt::new(60.0, 210.0), Pt::new(210.0, 60.0)];
        let over = [Pt::new(60.0, 270.0), Pt::new(270.0, 60.0)];
        let stroke = |p: [Pt; 2]| ObjectKind::Pen { points: p.into() };
        let marked = |p: [Pt; 2]| ObjectKind::Highlight { points: p.into() };
        let area = |x| ObjectKind::HighlightArea {
            rect: Rect::from_xywh(x, 60.0, 100.0, 100.0),
        };
        let arrow = |[a, b]: [Pt; 2]| ObjectKind::Arrow { a, b };
        let frame = ObjectKind::Shape {
            rect: Rect::from_xywh(50.0, 50.0, 300.0, 230.0),
        };
        let style = |fill| Style {
            width: 6.0,
            shadow: false,
            fill,
            ..Style::default()
        };
        for (kind, fill, stays) in [
            (frame.clone(), Color::TRANSPARENT, false),
            (frame, Color::BLUE, true),
            // Marked beside the box, and over its corner.
            (area(50.0), Color::TRANSPARENT, false),
            (area(60.0), Color::TRANSPARENT, true),
            (arrow(line), Color::TRANSPARENT, false),
            (arrow(over), Color::TRANSPARENT, true),
            (stroke(line), Color::TRANSPARENT, false),
            (stroke(over), Color::TRANSPARENT, true),
            (marked(line), Color::TRANSPARENT, false),
            (marked(over), Color::TRANSPARENT, true),
        ] {
            // The box is 150, 150 to 250, 250: `line` passes its corner.
            let mut d = doc(400, 300);
            let id = d.add(kind.clone(), style(fill));
            assert!(crop(&mut d, Rect::from_xywh(150.0, 150.0, 100.0, 100.0)));
            assert_eq!(d.get(id).is_some(), stays, "{kind:?}");
        }
        // The corner of a highlighter's square end, in the box from 60, 60.
        let mut d = doc(400, 300);
        let tip = marked([Pt::new(20.0, 50.0), Pt::new(50.0, 50.0)]);
        let wide = Style {
            width: 24.0,
            ..style(Color::TRANSPARENT)
        };
        let id = d.add(tip, wide);
        let whole = peekture_render::flatten(&d);
        assert_ne!(whole.get_pixel(60, 60), d.base.get_pixel(60, 60));
        assert!(crop(&mut d, Rect::from_xywh(60.0, 60.0, 100.0, 100.0)));
        assert!(d.get(id).is_some(), "the tip shows");
    }

    /// Trim after a crop: what shows of the cut object stays, the rest stays
    /// away, and a second Trim changes nothing, also with the canvas grown
    /// around another object.
    #[test]
    fn trimming_leaves_what_shows_of_a_cut_object() {
        let boxed = |x, y, w, h| ObjectKind::Shape {
            rect: Rect::from_xywh(x, y, w, h),
        };
        let plain = || Style {
            shadow: false,
            ..Style::default()
        };
        for grown in [false, true] {
            let mut d = doc(400, 300);
            for (x, y) in [(60, 60), (99, 99)] {
                d.base_mut().put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
            // Beside the content, from 60, 60 to 100, 100.
            let id = d.add(boxed(150.0, 60.0, 200.0, 60.0), plain());
            assert!(crop(&mut d, Rect::from_xywh(50.0, 50.0, 150.0, 150.0)));
            assert!(trim(&mut d));
            assert_eq!(fit_canvas_to_objects(&mut d), None);
            assert_eq!((d.width(), d.height()), (140, 60));
            if grown {
                // Past the right side: more of the cut one shows there.
                d.add(boxed(130.0, 0.0, 30.0, 10.0), plain());
                assert_eq!(fit_canvas_to_objects(&mut d), Some((0, 0, 20, 0)));
            }
            assert!(!trim(&mut d), "{grown}");
            assert!(d.get(id).unwrap().cut);
        }
    }

    /// Cropped or made smaller with the canvas grown around a see-through
    /// object: what is left looks the same, also beside the image.
    #[test]
    fn a_grown_canvas_is_cut_through_a_see_through_object() {
        let boxed = |x, w| ObjectKind::Shape {
            rect: Rect::from_xywh(x, 40.0, w, 30.0),
        };
        let mut d = doc(200, 120);
        let clear = Style {
            fill: Color::BLUE,
            opacity: 0.5,
            shadow: false,
            ..Style::default()
        };
        d.add(boxed(150.0, 110.0), clear.clone());
        d.add(boxed(-40.0, 60.0), clear);
        assert_eq!(fit_canvas_to_objects(&mut d), Some((40, 0, 60, 0)));
        let shown = imageops::crop_imm(&picture(&d), 20, 10, 250, 100).to_image();
        for (cmd, params) in [
            (
                "image.crop",
                serde_json::json!({ "x": 20, "y": 10, "width": 250, "height": 100 }),
            ),
            (
                "image.canvasSize",
                serde_json::json!({ "left": -20, "top": -10, "right": -30, "bottom": -10 }),
            ),
        ] {
            let mut d = d.clone();
            let mut h = History::default();
            execute_id(&mut Session::new(&mut d, &mut h, Vec::new()), cmd, &params).unwrap();
            assert_eq!(d.objects.len(), 2, "{cmd}");
            assert_eq!(fit_canvas_to_objects(&mut d), None, "{cmd}");
            assert_eq!((d.width(), d.height()), (250, 100), "{cmd}");
            assert!(picture(&d) == shown, "{cmd}");
        }
    }

    /// Canvas Size that takes from one side and adds to another: the picture
    /// that is left does not change, and the size is the one asked for.
    #[test]
    fn a_canvas_cut_on_one_side_and_grown_on_another_has_the_size_asked_for() {
        let mut d = doc(400, 300);
        let mut add = |x: f32, w: f32| {
            let rect = Rect::from_xywh(x, 50.0, w, 40.0);
            d.add(ObjectKind::Shape { rect }, Style::default())
        };
        let (cut, inside, _outside) = (add(200.0, 150.0), add(50.0, 60.0), add(360.0, 20.0));
        let before = picture(&d);
        expand_canvas(&mut d, 30, -20, -100, 10);
        let ids: Vec<u64> = d.objects.iter().map(|o| o.id).collect();
        assert_eq!(ids, [cut, inside]);
        assert_eq!(fit_canvas_to_objects(&mut d), None);
        assert_eq!((d.width(), d.height()), (330, 290));
        let after = picture(&d);
        for (x, y) in (0..300).flat_map(|x| (20..300).map(move |y| (x, y))) {
            assert_eq!(
                after.get_pixel(x + 30, y - 20),
                before.get_pixel(x, y),
                "{x}, {y}"
            );
        }
    }

    /// The canvas grown around an object is see-through beside the image. To
    /// the left or above, that was taken for the border and the white one of
    /// the image stayed; elsewhere it was taken for content.
    #[test]
    fn trimming_a_grown_canvas_takes_the_border_of_the_image() {
        let boxed = |x, y, w, h| ObjectKind::Shape {
            rect: Rect::from_xywh(x, y, w, h),
        };
        for (side, object) in [
            ("left", boxed(-30.0, 35.0, 50.0, 10.0)),
            ("top", boxed(40.0, -30.0, 10.0, 50.0)),
            ("right", boxed(80.0, 35.0, 50.0, 10.0)),
            ("bottom", boxed(40.0, 60.0, 10.0, 50.0)),
            ("every", boxed(-30.0, -30.0, 160.0, 140.0)),
            ("no", boxed(30.0, 35.0, 10.0, 10.0)),
        ] {
            let mut d = doc(100, 80);
            for (x, y) in [(20, 30), (59, 49)] {
                d.base_mut().put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
            let id = d.add(object, Style::default());
            assert_eq!(fit_canvas_to_objects(&mut d).is_some(), side != "no");
            let before = d.clone();
            let mut h = History::default();
            let mut s = Session::new(&mut d, &mut h, Vec::new());
            execute_id(&mut s, "image.trim", &serde_json::json!({})).unwrap();
            assert!(s.changed, "{side}");
            fit_canvas_to_objects(s.doc);
            // The content alone is the image now, the object where it was on it.
            let image = |d: &Document| d.original.unwrap_or_else(|| d.bounds());
            let r = image(s.doc);
            assert_eq!((r.width(), r.height()), (40.0, 20.0), "{side}");
            let corner = |x: f32, y: f32| s.doc.base.get_pixel(x as u32, y as u32).0;
            assert_eq!(corner(r.min.x, r.min.y), [0, 0, 0, 255], "{side}");
            assert_eq!(corner(r.max.x - 1.0, r.max.y - 1.0), [0, 0, 0, 255]);
            let from = |d: &Document, p: Pt| d.get(id).unwrap().bounds().min - p;
            let was = image(&before).min + Pt::new(20.0, 30.0);
            assert_eq!(from(s.doc, r.min), from(&before, was), "{side}");
            // Again: nothing is left to do.
            let mut s = Session::new(&mut d, &mut h, Vec::new());
            execute_id(&mut s, "image.trim", &serde_json::json!({})).unwrap();
            assert!(!s.changed, "{side}");
            h.undo(&mut d).unwrap();
            assert!(d.same_as(&before), "{side}");

            // An image of one colour has no content to trim to.
            let mut d = Document::new(RgbaImage::from_pixel(100, 80, Rgba([255; 4])));
            d.objects.clone_from(&before.objects);
            d.translate_objects(Pt::new(0.0, 0.0) - image(&before).min);
            fit_canvas_to_objects(&mut d);
            let before = d.clone();
            assert!(!trim(&mut d), "{side}");
            assert!(d.same_as(&before), "{side}");
        }
    }

    #[test]
    fn trimming_keeps_the_objects_on_the_border() {
        let mut d = doc(100, 100);
        d.base_mut().put_pixel(50, 50, Rgba([0, 0, 0, 255]));
        d.base_mut().put_pixel(60, 60, Rgba([0, 0, 0, 255]));
        let rect = Rect::from_xywh(5.0, 5.0, 10.0, 10.0);
        let id = d.add(ObjectKind::Shape { rect }, Style::default());
        assert!(trim(&mut d));
        assert_eq!((d.width(), d.height()), (11, 11));
        assert!(d.get(id).is_some());
        assert!(fit_canvas_to_objects(&mut d).is_some());
    }

    #[test]
    fn cutting_from_side_to_side_leaves_one_row() {
        let mut d = doc(100, 60);
        assert!(cut_out(&mut d, false, 0.0, 60.0, Seam::Straight, 0));
        assert_eq!((d.width(), d.height()), (100, 1));
        // Nothing is left to cut after that.
        assert!(!cut_out(&mut d, false, 0.0, 1.0, Seam::Straight, 0));
        let mut d = doc(100, 60);
        assert!(cut_out(&mut d, true, 100.0, 0.0, Seam::Straight, 0));
        assert_eq!((d.width(), d.height()), (1, 60));
    }

    #[test]
    fn cut_out_removes_band() {
        let mut d = doc(100, 80);
        assert!(cut_out(&mut d, false, 10.0, 30.0, Seam::Straight, 0));
        assert_eq!((d.width(), d.height()), (100, 60));
        assert!(cut_out(&mut d, true, 0.0, 50.0, Seam::Straight, 0));
        assert_eq!((d.width(), d.height()), (50, 60));
    }

    #[test]
    fn cut_out_seams_leave_a_shaped_gap() {
        for seam in Seam::ALL.into_iter().filter(|s| *s != Seam::Straight) {
            for vertical in [false, true] {
                // A click: one row (column) goes, the gap opens around it.
                let mut d = doc(300, 300);
                assert!(cut_out(&mut d, vertical, 150.0, 151.0, seam, 0));
                let (w, h) = (d.width(), d.height());
                assert_eq!((w.min(h), w.max(h)), (299, 300), "{seam:?}");
                let px = |along: u32, across: u32| {
                    let (x, y) = if vertical {
                        (across, along)
                    } else {
                        (along, across)
                    };
                    d.base.get_pixel(x, y).0
                };
                // See-through on the cut line, untouched away from it.
                for along in [0, 37, 150, 299] {
                    assert_eq!(px(along, 150)[3], 0, "{seam:?} {vertical}");
                    assert_eq!(px(along, 40), [255; 4], "{seam:?} {vertical}");
                    assert_eq!(px(along, 260), [255; 4], "{seam:?} {vertical}");
                }
                // The shaped seams cast a dark shadow into the gap below
                // (right of) the first part; Fade fades to white instead.
                let (first, _) = seam.edges(100.5, 0);
                let below = (150.0 + first).ceil() as u32;
                let darkest = (below..below + 8)
                    .map(|across| px(100, across))
                    .max_by_key(|p| p[3])
                    .unwrap();
                if seam == Seam::Fade {
                    assert_eq!(&darkest[..3], &[255; 3], "{vertical}");
                } else {
                    assert!(
                        darkest[3] > 30 && darkest[0] < 30,
                        "{seam:?} {vertical}: {darkest:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn seam_edges_follow_their_shape() {
        // Sharktooth teeth face each other, waves run parallel.
        let shark = Seam::Sharktooth;
        let (a, b) = shark.edges(0.0, 0);
        assert_eq!(b - a, shark.gap() + 2.0 * shark.amplitude());
        let (a, b) = shark.edges(shark.period() / 2.0, 0);
        assert_eq!(b - a, shark.gap() - 2.0 * shark.amplitude());
        for along in [0.0, 70.0, 140.0, 333.0] {
            let (a, b) = Seam::Wave.edges(along, 0);
            assert!((b - a - Seam::Wave.gap()).abs() < 1e-3);
        }
        // Tears are ragged but stay within their amplitude.
        let (lo, hi) = (0..2000)
            .map(|i| Seam::Tear.edges(i as f32, 0).0 + Seam::Tear.gap() / 2.0)
            .fold((0.0f32, 0.0f32), |(lo, hi), v| (lo.min(v), hi.max(v)));
        assert!(lo >= -Seam::Tear.amplitude() && hi <= Seam::Tear.amplitude());
        assert!(hi - lo > Seam::Tear.amplitude());
        assert_eq!(Seam::Straight.edges(3.0, 0), (0.0, 0.0));
        // Each seed tears differently; the same seed tears the same way.
        let tear = |seed| -> Vec<f32> {
            (0..200)
                .map(|i| Seam::Tear.edges(i as f32, seed).0)
                .collect()
        };
        assert_ne!(tear(1), tear(2));
        assert_eq!(tear(7), tear(7));
        assert_ne!(random_seed(), random_seed());
    }

    #[test]
    fn a_seam_on_a_tiny_image_does_not_panic() {
        for seam in Seam::ALL {
            for vertical in [false, true] {
                let mut d = doc(3, 3);
                assert!(cut_out(&mut d, vertical, 1.0, 2.0, seam, 0));
            }
        }
    }

    #[test]
    fn trim_finds_content() {
        let mut d = doc(50, 50);
        d.base_mut().put_pixel(20, 30, Rgba([0, 0, 0, 255]));
        assert!(trim(&mut d));
        assert_eq!((d.width(), d.height()), (1, 1));
    }

    #[test]
    fn flood_fill_bounded() {
        let mut d = doc(10, 10);
        for y in 0..10 {
            d.base_mut().put_pixel(5, y, Rgba([0, 0, 0, 255]));
        }
        assert!(flood_fill(&mut d, Pt::new(1.0, 1.0), Color::RED, 10));
        assert_eq!(d.base.get_pixel(0, 9).0, Color::RED.to_array());
        assert_eq!(d.base.get_pixel(8, 8).0, [255, 255, 255, 255]);
    }

    #[test]
    fn expand_and_resize() {
        let mut d = doc(10, 10);
        expand_canvas(&mut d, 5, 5, 5, 5);
        assert_eq!((d.width(), d.height()), (20, 20));
        resize(&mut d, 40, 10);
        assert_eq!((d.width(), d.height()), (40, 10));
    }

    #[test]
    fn cut_out_cuts_through_overlapping_objects_only() {
        let mut d = doc(100, 100);
        let plain = Style {
            shadow: false,
            fill: Color::RED,
            ..Style::default()
        };
        let crossing = d.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(10.0, 10.0, 20.0, 50.0),
            },
            plain.clone(),
        );
        let below = d.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(10.0, 80.0, 10.0, 10.0),
            },
            plain,
        );
        assert!(cut_out(&mut d, false, 30.0, 40.0, Seam::Straight, 0));
        assert!(d.get(crossing).is_none(), "crossing object was flattened");
        assert_eq!(d.base.get_pixel(15, 15).0, Color::RED.to_array());
        let b = d
            .get(below)
            .expect("object outside the band stays editable")
            .bounds();
        assert_eq!(b.min.y, 70.0);
    }

    /// Objects beside a band or a selection, of which only the shadow, the
    /// outline or the dimming reaches into it.
    fn beside(area: Rect) -> [(&'static str, ObjectKind, Style); 3] {
        let plain = Style {
            shadow: false,
            ..Style::default()
        };
        let above = |by: f32| Rect::from_xywh(area.min.x, area.min.y - by - 30.0, 60.0, 30.0);
        [
            (
                "shadow",
                ObjectKind::Shape { rect: above(2.0) },
                Style {
                    shadow: true,
                    shadow_dir: [0, 1],
                    ..Style::default()
                },
            ),
            (
                "callout outline",
                ObjectKind::Callout {
                    rect: above(4.0),
                    tail: Pt::new(area.min.x + 30.0, area.min.y - 60.0),
                    text: String::new(),
                    extra_tails: Vec::new(),
                },
                Style {
                    width: 8.0,
                    stroke: Color::RED,
                    ..plain.clone()
                },
            ),
            (
                "spotlight",
                ObjectKind::Spotlight {
                    rect: above(20.0),
                    corners: Vec::new(),
                },
                plain,
            ),
        ]
    }

    /// The part of a shadow or an outline in the band goes with the band. It
    /// stayed whole, over what came up from below. A spotlight beside the
    /// band dims the same as before and stays editable.
    #[test]
    fn cut_out_cuts_through_a_shadow_and_an_outline() {
        let band = Rect::from_xywh(40.0, 100.0, 300.0, 6.0);
        for (name, kind, style) in beside(band) {
            let mut d = doc(300, 200);
            let id = d.add(kind, style);
            let before = picture(&d);
            assert!(cut_out(&mut d, false, 100.0, 106.0, Seam::Straight, 0));
            assert_eq!(d.get(id).is_some(), name == "spotlight", "{name}");
            for (x, y, p) in picture(&d).enumerate_pixels() {
                let was = before.get_pixel(x, if y < 100 { y } else { y + 6 });
                assert_eq!(p, was, "{name}: {x}, {y}");
            }
        }
    }

    /// Lifting a selection changes nothing of the picture, whatever is beside
    /// it; an object that does not reach into it stays editable.
    #[test]
    fn a_lifted_selection_looks_as_it_did() {
        let area = Rect::from_xywh(60.0, 100.0, 90.0, 40.0);
        for (name, kind, style) in beside(area) {
            let mut d = doc(300, 200);
            let far = d.add(
                ObjectKind::Shape {
                    rect: Rect::from_xywh(240.0, 20.0, 30.0, 30.0),
                },
                Style::default(),
            );
            let id = d.add(kind, style);
            let before = picture(&d);
            let piece = lift_selection(&mut d, area).unwrap();
            assert!(d.get(id).is_none(), "{name}");
            // The dimming lies over the other one too.
            assert_eq!(d.get(far).is_some(), name != "spotlight", "{name}");
            assert!(picture(&d) == before, "{name}");
            let ObjectKind::Image { pixels, .. } = &d.get(piece).unwrap().kind else {
                panic!("not an image")
            };
            let shown = imageops::crop_imm(&before, 60, 100, 90, 40).to_image();
            assert!(**pixels == shown, "{name}");
        }
    }

    #[test]
    fn canvas_shrinks_back_but_not_below_original() {
        let mut d = doc(100, 100);
        let id = d.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(80.0, 80.0, 60.0, 60.0),
            },
            Style {
                shadow: false,
                ..Style::default()
            },
        );
        fit_canvas_to_objects(&mut d);
        assert!(d.width() > 100 && d.height() > 100);
        assert_eq!(
            d.base.get_pixel(d.width() - 1, d.height() - 1).0[3],
            0,
            "extension is transparent"
        );
        // Move the object back inside the original area: canvas returns to 100x100.
        d.get_mut(id).unwrap().translate(Pt::new(-60.0, -60.0));
        fit_canvas_to_objects(&mut d);
        assert_eq!((d.width(), d.height()), (100, 100));
        assert_eq!(d.original, None);
        // Extend to the top-left, then back: the original pixels end up at (0,0) again.
        d.base_mut().put_pixel(0, 0, Rgba([1, 2, 3, 255]));
        d.get_mut(id).unwrap().translate(Pt::new(-80.0, -80.0));
        fit_canvas_to_objects(&mut d);
        assert!(d.width() > 100);
        d.get_mut(id).unwrap().translate(Pt::new(80.0, 80.0));
        fit_canvas_to_objects(&mut d);
        assert_eq!((d.width(), d.height()), (100, 100));
        assert_eq!(d.base.get_pixel(0, 0).0, [1, 2, 3, 255]);
    }

    /// A capture pasted into another image looks as it did, with its border,
    /// shadow and round corners, with what a crop cut off still cut off and
    /// a spotlight that dims it alone. The objects that can stay do.
    #[test]
    fn a_pasted_capture_looks_as_it_did() {
        let shape = |x: f32, y: f32, w: f32, h: f32| ObjectKind::Shape {
            rect: Rect::from_xywh(x, y, w, h),
        };
        // Without a shadow: its end, hardly seen, reaches out of the capture.
        let filled = || Style {
            shadow: false,
            ..Style::default_for_fill()
        };
        let mut plain = Document::new(RgbaImage::from_fn(121, 90, |x, y| {
            Rgba([(x * 2) as u8, (y * 2) as u8, 90, 255])
        }));
        plain.add(shape(20.0, 20.0, 30.0, 20.0), filled());
        let blur = Rect::from_xywh(40.0, 30.0, 30.0, 20.0);
        plain.add(ObjectKind::Blur { rect: blur }, Style::default());
        let step = ObjectKind::Step {
            center: Pt::new(85.0, 60.0),
            number: 7,
            turn: peekture_doc::Object::STEP_TURN,
            stretch: None,
        };
        let small = Style {
            font_size: 8.0,
            ..filled()
        };
        plain.add(step, small);

        let mut effects = plain.clone();
        effects.corner_radius = 12.0;
        effects.effects = vec![
            peekture_doc::Effect::Border {
                width: 5.0,
                color: Color::BLUE,
            },
            peekture_doc::Effect::Shadow {
                offset: 4.0,
                blur: 6.0,
                color: Color::BLACK,
            },
        ];
        let mut cropped = plain.clone();
        cropped.add(shape(80.0, 10.0, 60.0, 10.0), filled());
        let area = Rect::from_xywh(5.0, 5.0, 101.0, 80.0);
        assert!(crop(&mut cropped, area));
        let mut spot = plain.clone();
        let rect = Rect::from_xywh(10.0, 10.0, 50.0, 40.0);
        let dim = Style {
            dim: 0.6,
            ..Style::default()
        };
        spot.add(
            ObjectKind::Spotlight {
                rect,
                corners: Vec::new(),
            },
            dim,
        );
        spot.add(shape(70.0, 20.0, 20.0, 20.0), filled());

        // The last object of each: the picture's, then those kept.
        for (name, copy, kept) in [
            ("plain", plain.clone(), 3),
            ("effects", effects, 3),
            ("cropped", cropped, 3),
            ("spotlight", spot, 1),
        ] {
            let target = || {
                Document::new(RgbaImage::from_fn(400, 300, |x, _| {
                    Rgba([200, (x / 2) as u8, 255, 255])
                }))
            };
            let at = Some(Pt::new(190.3, 140.6));
            let mut want = target();
            let flat = peekture_render::render(&copy, &Default::default()).image;
            paste_image(&mut want, flat, at);
            // On whole pixels, not drawn between them.
            let min = want.objects[0].bounds().min;
            want.translate_objects(Pt::new(min.x.round() - min.x, min.y.round() - min.y));
            let mut got = target();
            let base = copy.base.clone();
            assert_eq!(paste_draws(&copy), name != "plain");
            let ids = paste_document(&mut got, copy, at);
            got.align_to_pixels();
            assert_eq!(ids.len(), 1 + kept, "{name}");
            let order: Vec<u64> = got.objects.iter().map(|o| o.id).collect();
            assert_eq!(ids, order, "{name}");
            assert_eq!(fit_canvas_growth(&got), None, "{name}");
            if let ObjectKind::Image { pixels, .. } = &got.objects[0].kind {
                assert_eq!(Arc::ptr_eq(pixels, &base), name == "plain", "{name}");
            } else {
                panic!("{name}: the picture is not first");
            }
            let (want, got) = (picture(&want), picture(&got));
            for (x, y, p) in want.enumerate_pixels() {
                let q = got.get_pixel(x, y);
                assert!(
                    p.0.iter().zip(&q.0).all(|(a, b)| a.abs_diff(*b) <= 3),
                    "{name} at {x},{y}: {q:?}, not {p:?}"
                );
            }
        }
    }

    #[test]
    fn flatten_keeps_extended_area() {
        // 1×1 canvas, a pasted 50×40 image extends it; flattening must keep it.
        let mut d = doc(1, 1);
        paste_image(
            &mut d,
            RgbaImage::from_pixel(50, 40, Rgba([9, 9, 9, 255])),
            Some(Pt::new(0.0, 0.0)),
        );
        fit_canvas_to_objects(&mut d);
        assert!(d.width() >= 50 && d.height() >= 40);
        let size = (d.width(), d.height());
        flatten(&mut d);
        assert_eq!(fit_canvas_to_objects(&mut d), None);
        assert_eq!((d.width(), d.height()), size);
    }

    #[test]
    fn callout_pointers_add_and_remove() {
        use peekture_doc::{HandleId, Object};
        let mut d = doc(300, 300);
        let id = d.add(
            ObjectKind::Callout {
                rect: Rect::from_xywh(100.0, 100.0, 100.0, 50.0),
                tail: Pt::new(80.0, 220.0),
                text: String::new(),
                extra_tails: Vec::new(),
            },
            Style::default(),
        );
        let o = d.get_mut(id).unwrap();
        for i in 0..10 {
            o.drag_handle(HandleId::AddTail, Pt::new(250.0, 200.0 + i as f32));
        }
        let ObjectKind::Callout { extra_tails, .. } = &o.kind else {
            panic!("not a callout")
        };
        assert_eq!(
            extra_tails.len(),
            Object::MAX_POINTERS - 1,
            "capped at 5 pointers"
        );
        // Drop the second pointer inside the box: it disappears.
        o.drag_handle(HandleId::TailN(1), Pt::new(150.0, 120.0));
        assert!(o.drop_pointer_if_inside(HandleId::TailN(1)));
        let ObjectKind::Callout { extra_tails, .. } = &o.kind else {
            panic!("not a callout")
        };
        assert_eq!(extra_tails.len(), Object::MAX_POINTERS - 2);
    }

    #[test]
    fn canvas_grows_to_fit_objects() {
        let mut d = doc(100, 100);
        let id = d.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(-30.0, 50.0, 40.0, 80.0),
            },
            Style {
                shadow: false,
                ..Style::default()
            },
        );
        assert!(fit_canvas_to_objects(&mut d).is_some());
        let b = d.get(id).unwrap().bounds();
        assert!(d.bounds().contains(b.min) && d.bounds().contains(b.max));
        assert!(
            fit_canvas_to_objects(&mut d).is_none(),
            "second call is a no-op"
        );
    }

    #[test]
    fn lift_selection_creates_image_object() {
        let mut d = doc(20, 20);
        let id = lift_selection(&mut d, Rect::from_xywh(5.0, 5.0, 5.0, 5.0)).unwrap();
        assert!(matches!(d.get(id).unwrap().kind, ObjectKind::Image { .. }));
        assert_eq!(d.base.get_pixel(6, 6).0, [0, 0, 0, 0]);
    }
}
