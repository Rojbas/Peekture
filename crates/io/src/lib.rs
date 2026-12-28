//! File formats.
//!
//! `.peekture` is Peekture's editable capture format: a tiny chunked
//! container holding `doc.json` (objects, effects, metadata), `base.png`
//! (the capture pixels) and one `img/<id>.png` per floating image object.
//!
//! ```text
//! "PEEKTURE" u32le(version) u32le(count) { u32le(name_len) name u64le(len) bytes }*
//! ```

use image::{ImageFormat, RgbaImage};
use peekture_doc::{CaptureMeta, Document, ObjectKind, Unknown};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::io::{Cursor, Read, Seek, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const MAGIC: &[u8; 8] = b"PEEKTURE";
/// The version of the format. Raise it with a change that this version cannot
/// read, or reads wrongly: a new name in a list (a kind of object or effect, a
/// stamp, a shape) or a new meaning of a value. No file saved after that opens
/// in an older Peekture. A new value of an object, a style, an effect or the
/// document that may be missing needs none: an older Peekture keeps it
/// ([`peekture_doc::Unknown`]), though not in a copy of the object. Files of
/// every version stay readable (`a_file_of_version_1_opens_as_it_was`).
const VERSION: u32 = 1;
pub const EXTENSION: &str = "peekture";

#[derive(Debug, thiserror::Error)]
pub enum IoError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
    #[error("invalid document: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not a Peekture file")]
    BadMagic,
    #[error("it was made with a newer version of Peekture; update Peekture to open it")]
    Newer,
    #[error("missing entry {0}")]
    Missing(String),
    #[error("unsupported export format: {0}")]
    Format(String),
    #[error("too large: {0}")]
    TooLarge(String),
    /// Exported all the same, it would be blank.
    #[error("{0}")]
    Undrawable(String),
}

pub type Result<T> = std::result::Result<T, IoError>;

/// Most bytes decoding one image may allocate: an image of
/// [`MAX_PIXELS`](peekture_engine::commands::MAX_PIXELS) as RGBA, plus room for
/// the decoder. The image crate's own default (512 MB) would refuse long
/// scrolling captures that Peekture itself made; no limit at all would let a
/// crafted header claim any size.
const MAX_DECODE: u64 = peekture_engine::commands::MAX_PIXELS * 4 + 256 * 1024 * 1024;

fn limits() -> image::Limits {
    let mut l = image::Limits::default();
    l.max_alloc = Some(MAX_DECODE);
    l
}

/// Decode an image (format from its bytes) within [`MAX_DECODE`] and the
/// size Peekture allows ([`decode_within`]).
pub fn decode(bytes: &[u8]) -> Result<RgbaImage> {
    decode_within(image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?)
}

/// Decode an image file (format from its contents) as [`decode`] does.
pub fn decode_file(path: &Path) -> Result<RgbaImage> {
    decode_within(image::ImageReader::open(path)?.with_guessed_format()?)
}

/// Decode as RGBA: refused from its header when it has more pixels than
/// Peekture allows ([`size_allowed`](peekture_engine::commands::size_allowed)).
/// [`MAX_DECODE`] counts the decoder's bytes, so a grey image (one byte a
/// pixel) of four times the pixels passed it, and its RGBA copy then took
/// four times the memory unchecked. Converted in place when it is RGBA
/// already, not copied (`a_grey_image_too_large_as_rgba_is_refused_from_its_header`).
fn decode_within<R: std::io::BufRead + std::io::Seek>(
    mut r: image::ImageReader<R>,
) -> Result<RgbaImage> {
    use image::ImageDecoder;
    r.limits(limits());
    let decoder = r.into_decoder()?;
    let (w, h) = decoder.dimensions();
    if !peekture_engine::commands::size_allowed(u64::from(w), u64::from(h)) {
        return Err(IoError::TooLarge(peekture_engine::commands::size_problem(
            u64::from(w),
            u64::from(h),
        )));
    }
    Ok(image::DynamicImage::from_decoder(decoder)?.into_rgba8())
}

fn png_bytes(img: &RgbaImage) -> Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// Most pixels all the images of one `.peekture` file may have together:
/// twice the largest one image may have.
const MAX_FILE_PIXELS: u64 = 2 * peekture_engine::commands::MAX_PIXELS;

/// Longest `.peekture` file that is read: all its images with nothing
/// saved by packing them, and its objects.
const MAX_FILE_BYTES: u64 = MAX_FILE_PIXELS * 4 + (512 << 20);

/// Most objects and effects a file may have: far more than the program can
/// be used with, few enough to be held.
const MAX_OBJECTS: usize = 1_000_000;
const MAX_EFFECTS: usize = 10_000;

/// The bytes of a `.peekture` file, unless it is longer than `max`.
fn read_at_most(path: &Path, max: u64) -> Result<Vec<u8>> {
    let len = std::fs::metadata(path)?.len();
    if len > max {
        return Err(IoError::TooLarge(format!(
            "the file has {} MB; at most {} MB can be opened",
            len >> 20,
            max >> 20
        )));
    }
    Ok(std::fs::read(path)?)
}

/// An image file's width and height from its header, without decoding it;
/// for a `.peekture` file its image's, reading no more than that header.
/// `None` when it is neither.
pub fn file_dimensions(path: &Path) -> Option<(u32, u32)> {
    if is_peekture(path) {
        return base_dimensions(std::fs::File::open(path).ok()?).ok();
    }
    image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// What a `.peekture` file says about its capture.
pub struct Summary {
    pub meta: CaptureMeta,
    pub width: u32,
    pub height: u32,
}

/// Most bytes of `doc.json` that [`summary`] reads: long freehand lines
/// take a few megabytes.
const MAX_SUMMARY: u64 = 64 * 1024 * 1024;

/// The [`Summary`] of a `.peekture` file from its first entries, without
/// reading its images: quick for a folder of thousands, and safe for a file
/// that only has the name.
pub fn summary(path: &Path) -> Result<Summary> {
    summary_from(std::fs::File::open(path)?)
}

/// The start of an entry: its name, at most 1024 bytes of it, and its length.
fn entry_start(r: &mut impl Read) -> Result<(Vec<u8>, u64)> {
    let mut number = [0u8; 4];
    r.read_exact(&mut number)?;
    let mut name = Vec::new();
    let name_len = u64::from(u32::from_le_bytes(number));
    r.by_ref().take(name_len.min(1024)).read_to_end(&mut name)?;
    let mut len = [0u8; 8];
    r.read_exact(&mut len)?;
    Ok((name, u64::from_le_bytes(len)))
}

/// Pass over `len` bytes.
fn skip<R: Read + Seek>(r: &mut std::io::BufReader<R>, len: u64) -> Result<()> {
    let len =
        i64::try_from(len).map_err(|_| IoError::Io(std::io::ErrorKind::UnexpectedEof.into()))?;
    Ok(r.seek_relative(len)?)
}

/// How much of an image tells its size.
const IMAGE_HEADER: u64 = 64 * 1024;

fn base_dimensions(r: impl Read + Seek) -> Result<(u32, u32)> {
    let mut r = std::io::BufReader::new(r);
    for _ in 0..read_header(&mut r)? {
        let (name, len) = entry_start(&mut r)?;
        if name == b"base.png" {
            let mut data = Vec::new();
            r.take(len.min(IMAGE_HEADER)).read_to_end(&mut data)?;
            return dimensions(&data);
        }
        skip(&mut r, len)?;
    }
    Err(IoError::Missing("base.png".into()))
}

fn summary_from(r: impl Read + Seek) -> Result<Summary> {
    // The objects are skipped, not built.
    #[derive(serde::Deserialize)]
    struct Head {
        meta: CaptureMeta,
    }
    let mut r = std::io::BufReader::new(r);
    let count = read_header(&mut r)?;
    let (mut meta, mut size) = (None, None);
    // Both come first in the files Peekture writes.
    for _ in 0..count.min(16) {
        let (name, len) = entry_start(&mut r)?;
        let most = match name.as_slice() {
            b"doc.json" if len > MAX_SUMMARY => {
                return Err(IoError::TooLarge("its doc.json".into()));
            }
            b"doc.json" => len,
            b"base.png" => len.min(IMAGE_HEADER),
            _ => 0,
        };
        let mut data = Vec::new();
        r.by_ref().take(most).read_to_end(&mut data)?;
        match name.as_slice() {
            b"doc.json" => meta = Some(serde_json::from_slice::<Head>(&data)?.meta),
            b"base.png" => size = Some(dimensions(&data)?),
            _ => {}
        }
        if let (Some(meta), Some((width, height))) = (&mut meta, size) {
            return Ok(Summary {
                meta: std::mem::take(meta),
                width,
                height,
            });
        }
        skip(&mut r, len.saturating_sub(most))?;
    }
    Err(IoError::Missing("doc.json or base.png".into()))
}

/// An image's width and height from its header, without decoding it.
fn dimensions(bytes: &[u8]) -> Result<(u32, u32)> {
    Ok(image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_dimensions()?)
}

/// Serialize a document to `.peekture` bytes. A number that is not finite (a
/// bug) is saved as its default: JSON has none, the `null` written for it did
/// not read back, and the whole file was lost
/// (`a_document_with_numbers_that_are_not_finite_saves_a_file_that_opens`).
///
/// A document whose file could not be opened again is refused, so that it is
/// not taken for saved (`what_is_too_large_to_open_is_not_saved`).
pub fn to_bytes(doc: &Document) -> Result<Vec<u8>> {
    to_bytes_within(doc, MAX_FILE_PIXELS, MAX_FILE_BYTES)
}

fn to_bytes_within(doc: &Document, most_pixels: u64, most_bytes: u64) -> Result<Vec<u8>> {
    let mut doc = doc.clone();
    if peekture_engine::commands::numbers_finite(&mut doc) {
        log::warn!("saving: numbers that are not finite were set to their defaults");
    }
    let doc = &doc;
    let images: Vec<_> = doc
        .objects
        .iter()
        .filter_map(|o| match &o.kind {
            ObjectKind::Image { pixels, .. } => Some((format!("img/{}.png", o.id), pixels)),
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    out.write_all(MAGIC)?;
    out.write_all(&VERSION.to_le_bytes())?;
    out.write_all(&((2 + images.len()) as u32).to_le_bytes())?;
    // Each entry is encoded and appended in turn: all of them encoded first
    // and then copied out held the file twice. Too long a file is given up
    // before it takes the memory.
    let start = |out: &mut Vec<u8>, name: &str, len: usize| -> Result<()> {
        let more = 4 + name.len() + 8 + len;
        if (out.len() as u64).saturating_add(more as u64) > most_bytes {
            let most = most_bytes >> 20;
            return Err(IoError::TooLarge(format!(
                "its file would have more than {most} MB"
            )));
        }
        out.write_all(&(name.len() as u32).to_le_bytes())?;
        out.write_all(name.as_bytes())?;
        out.write_all(&(len as u64).to_le_bytes())?;
        Ok(())
    };
    let json = if doc.unknown.is_empty() {
        serde_json::to_vec_pretty(doc)?
    } else {
        serde_json::to_vec_pretty(&with_unknown(doc)?)?
    };
    for (name, data) in [("doc.json", json), ("base.png", png_bytes(&doc.base)?)] {
        start(&mut out, name, data.len())?;
        out.write_all(&data)?;
    }
    // Copies of a picture are encoded once: where in the file the first is.
    let mut written: HashMap<_, std::ops::Range<usize>> = HashMap::new();
    let mut total = pixels_of(doc.base.dimensions());
    for (name, pixels) in &images {
        if let Some(at) = written.get(&Arc::as_ptr(pixels)) {
            start(&mut out, name, at.len())?;
            out.extend_from_within(at.clone());
            continue;
        }
        let data = png_bytes(pixels)?;
        start(&mut out, name, data.len())?;
        written.insert(Arc::as_ptr(pixels), out.len()..out.len() + data.len());
        out.write_all(&data)?;
        total = total.saturating_add(pixels_of(pixels.dimensions()));
    }
    // Pictures pasted one by one may be equal too: counted as when opened.
    if total > most_pixels {
        let entries = entries(&out)?;
        pixels_together(
            doc.base.dimensions(),
            &pictures(doc, &entries)?.different,
            most_pixels,
        )?;
    }
    Ok(out)
}

fn pixels_of((w, h): (u32, u32)) -> u64 {
    u64::from(w) * u64::from(h)
}

/// The pictures of a file's Image objects.
struct Pictures<'a> {
    /// The different ones. Copies of one picture count, and are decoded,
    /// once: they are one in memory, so any number of them can be made and
    /// saved (`copies_of_a_picture_are_one_when_opened`).
    different: Vec<&'a [u8]>,
    /// Which of them an object with this id shows.
    by_id: HashMap<u64, usize>,
}

fn pictures<'a>(doc: &Document, entries: &HashMap<String, &'a [u8]>) -> Result<Pictures<'a>> {
    let mut different = Vec::new();
    let mut by_id = HashMap::new();
    let mut by_content = HashMap::new();
    for o in &doc.objects {
        // Each entry is looked at once, however many objects name it: a small
        // file with a hundred thousand of them took hours
        // (`many_objects_of_one_id_look_at_their_picture_once`).
        if !matches!(o.kind, ObjectKind::Image { .. }) || by_id.contains_key(&o.id) {
            continue;
        }
        let name = format!("img/{}.png", o.id);
        let png = *entries.get(&name).ok_or(IoError::Missing(name))?;
        let nth = *by_content.entry(png).or_insert_with(|| {
            different.push(png);
            different.len() - 1
        });
        by_id.insert(o.id, nth);
    }
    Ok(Pictures { different, by_id })
}

/// The pixels of a base of `base` and these pictures, by their headers,
/// unless they are more than one file may have.
fn pixels_together(base: (u32, u32), pictures: &[&[u8]], most: u64) -> Result<u64> {
    let mut total = pixels_of(base);
    for png in pictures {
        total = total.saturating_add(pixels_of(dimensions(png)?));
    }
    if total > most {
        return Err(IoError::TooLarge(format!(
            "its images add up to {} megapixels; at most {} in one file",
            total / 1_000_000,
            most / 1_000_000
        )));
    }
    Ok(total)
}

/// Read the start of a `.peekture` file: how many entries follow.
fn read_header(r: &mut impl Read) -> Result<u32> {
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(IoError::BadMagic);
    }
    let mut number = [0u8; 4];
    r.read_exact(&mut number)?;
    if u32::from_le_bytes(number) > VERSION {
        return Err(IoError::Newer);
    }
    r.read_exact(&mut number)?;
    Ok(u32::from_le_bytes(number))
}

/// Parse `.peekture` bytes.
/// The entries of `.peekture` bytes by name, as views of the bytes.
fn entries(bytes: &[u8]) -> Result<HashMap<String, &[u8]>> {
    let mut r = Cursor::new(bytes);
    let mut u32b = [0u8; 4];
    let mut u64b = [0u8; 8];
    let count = read_header(&mut r)?;
    let mut entries = HashMap::new();
    for _ in 0..count {
        r.read_exact(&mut u32b)?;
        let name_len = u32::from_le_bytes(u32b) as usize;
        if name_len > bytes.len() {
            return Err(IoError::Io(std::io::ErrorKind::UnexpectedEof.into()));
        }
        let mut name = vec![0u8; name_len];
        r.read_exact(&mut name)?;
        r.read_exact(&mut u64b)?;
        let len = u64::from_le_bytes(u64b) as usize;
        // A view of the file's bytes, not a copy: each entry was held twice.
        let at = r.position() as usize;
        let data = at
            .checked_add(len)
            .and_then(|end| bytes.get(at..end))
            .ok_or_else(|| IoError::Io(std::io::ErrorKind::UnexpectedEof.into()))?;
        r.set_position((at + len) as u64);
        entries.insert(String::from_utf8_lossy(&name).into_owned(), data);
    }
    Ok(entries)
}

pub fn from_bytes(bytes: &[u8]) -> Result<Document> {
    from_bytes_checked(bytes, |_| true)
}

/// [`load`], decoding only when `allow` agrees to the memory it takes (the
/// file and its images, from their headers): for work in the background,
/// such as a Library thumbnail, which must not take the memory the open
/// captures need.
pub fn load_checked(path: &Path, allow: impl Fn(u64) -> bool) -> Result<Document> {
    // Before the file itself is read (`a_file_there_is_no_room_for_is_not_read`).
    let len = std::fs::metadata(path)?.len();
    if !allow(len) {
        return Err(IoError::TooLarge(format!(
            "the file ({} MB) needs more memory than is free",
            len >> 20
        )));
    }
    from_bytes_checked(&read_at_most(path, MAX_FILE_BYTES)?, allow)
}

/// The document in `json`, with what this version does not know of it.
fn read_document(json: &[u8]) -> Result<Document> {
    /// More only a crafted file has.
    const MOST: usize = 10_000;
    // To read a file again as plain values takes many times its memory: not
    // one of absurd size.
    let small = json.len() as u64 <= MAX_SUMMARY;
    // Each place once: a name repeated in a file was as many copies of its
    // value (`a_repeated_unknown_name_is_kept_once`).
    let mut places = BTreeSet::new();
    let mut from = serde_json::Deserializer::from_slice(json);
    let mut doc: Document = serde_ignored::deserialize(&mut from, |p| {
        if small && places.len() < MOST {
            let mut keys = Vec::new();
            keys_to(&p, &mut keys);
            places.insert(keys);
        }
    })?;
    from.end()?;
    if !places.is_empty() {
        match serde_json::from_slice(json) {
            Ok(all) => {
                let unknown = places.iter().filter_map(|p| unknown_at(&all, p));
                doc.unknown = Arc::new(unknown.collect());
            }
            Err(e) => log::warn!("what a newer version added is not kept: {e}"),
        }
    }
    Ok(doc)
}

/// The keys and positions that lead to `place`.
fn keys_to(place: &serde_ignored::Path, keys: &mut Vec<String>) {
    use serde_ignored::Path;
    match place {
        Path::Root => {}
        Path::Seq { parent, index } => {
            keys_to(parent, keys);
            keys.push(index.to_string());
        }
        Path::Map { parent, key } => {
            keys_to(parent, keys);
            keys.push(key.clone());
        }
        Path::Some { parent }
        | Path::NewtypeStruct { parent }
        | Path::NewtypeVariant { parent } => keys_to(parent, keys),
    }
}

/// The value that `keys` lead to in the document `all`. An object is noted by
/// its id, and an effect by its kind and how many of that are before it, as
/// either may move in its list; other lists hold only points.
fn unknown_at(all: &Value, keys: &[String]) -> Option<Unknown> {
    let (mut at, mut object, mut path) = (all, None, Vec::<String>::new());
    for key in keys {
        if let Value::Array(list) = at {
            let i = key.parse::<usize>().ok()?;
            at = list.get(i)?;
            match path.as_slice() {
                [list] if list == "objects" => {
                    object = Some(at.get("id")?.as_u64()?);
                    path.clear();
                }
                [name] if name == "effects" => {
                    let kind = at.as_object()?.keys().next()?;
                    let before = list.iter().take(i).filter(|e| e.get(kind).is_some());
                    path.push(before.count().to_string());
                }
                _ => return None,
            }
            continue;
        }
        let mut map = at.as_object()?;
        if !map.contains_key(key) {
            // The kind of an object or effect, which `keys` leave out.
            let (kind, of_kind) = map.iter().next().filter(|_| map.len() == 1)?;
            path.push(kind.clone());
            map = of_kind.as_object()?;
        }
        at = map.get(key)?;
        path.push(key.clone());
    }
    Some(Unknown {
        object,
        path,
        json: at.to_string(),
    })
}

/// `doc` as it is saved, with the values its file had beyond what this version
/// knows, as far as what they belong to is still there.
fn with_unknown(doc: &Document) -> Result<Value> {
    let mut all = serde_json::to_value(doc)?;
    let index: HashMap<u64, usize> = doc.objects.iter().map(|o| o.id).zip(0..).collect();
    for u in doc.unknown.iter() {
        let mut at = match u.object {
            None => Some(&mut all),
            Some(id) => index
                .get(&id)
                .and_then(|i| all.get_mut("objects")?.get_mut(*i)),
        };
        let Some((key, way)) = u.path.split_last() else {
            continue;
        };
        let mut way = way.iter();
        while let Some(step) = way.next() {
            at = at.and_then(|v| match v {
                Value::Array(list) => {
                    let (nth, kind) = (step.parse().ok()?, way.next()?);
                    list.iter_mut().filter_map(|v| v.get_mut(kind)).nth(nth)
                }
                v => v.get_mut(step),
            });
        }
        if let Some(Value::Object(map)) = at
            && !map.contains_key(key)
        {
            map.insert(key.clone(), serde_json::from_str(&u.json)?);
        }
    }
    Ok(all)
}

fn from_bytes_checked(bytes: &[u8], allow: impl Fn(u64) -> bool) -> Result<Document> {
    let entries = entries(bytes)?;
    let get = |n: &str| {
        entries
            .get(n)
            .copied()
            .ok_or_else(|| IoError::Missing(n.to_owned()))
    };
    // Counted before they are built: in memory an object takes many times
    // what it takes in the file (`a_file_with_too_many_objects_is_refused`).
    #[derive(serde::Deserialize)]
    struct Count {
        objects: Vec<serde::de::IgnoredAny>,
        effects: Vec<serde::de::IgnoredAny>,
    }
    let json = get("doc.json")?;
    let n: Count = serde_json::from_slice(json)?;
    for (n, max, what) in [
        (n.objects.len(), MAX_OBJECTS, "objects"),
        (n.effects.len(), MAX_EFFECTS, "effects"),
    ] {
        if n > max {
            return Err(IoError::TooLarge(format!(
                "it has {n} {what}; at most {max} in one file"
            )));
        }
    }
    let mut doc = read_document(json)?;
    // Numbers too big for f32 read as infinity, which saves as `null`.
    peekture_engine::commands::numbers_into_range(&mut doc);
    // All its images together, from their headers before any is decoded:
    // each one alone may be as large as allowed, but many such would add up
    // to many gigabytes (`a_file_whose_images_add_up_too_large_is_refused`).
    let Pictures { different, by_id } = pictures(&doc, &entries)?;
    let base = dimensions(get("base.png")?)?;
    let total = pixels_together(base, &different, MAX_FILE_PIXELS)?;
    if !allow((bytes.len() as u64).saturating_add(total.saturating_mul(4))) {
        return Err(IoError::TooLarge(format!(
            "its images ({} megapixels) need more memory than is free",
            total / 1_000_000
        )));
    }
    doc.base = Arc::new(decode(get("base.png")?)?);
    doc.take_outlines_inside();
    let decoded = different.into_iter().map(|png| decode(png).map(Arc::new));
    let decoded = decoded.collect::<Result<Vec<_>>>()?;
    for o in &mut doc.objects {
        if let ObjectKind::Image { pixels, .. } = &mut o.kind {
            let picture = by_id.get(&o.id).and_then(|nth| decoded.get(*nth));
            let missing = || IoError::Missing(format!("img/{}.png", o.id));
            *pixels = picture.cloned().ok_or_else(missing)?;
        }
    }
    // Last: its images are found by the ids it was saved with.
    doc.repair_ids();
    Ok(doc)
}

pub fn save(doc: &Document, path: &Path) -> Result<()> {
    write_atomic(path, &to_bytes(doc)?)
}

/// Whether renaming `from` to `to` would hit another file. A name that only
/// changes the case of its own is not taken, though a file system that ignores
/// case finds a file there: `from` itself.
pub fn name_taken(from: &Path, to: &Path) -> bool {
    let itself = || matches!((from.canonicalize(), to.canonicalize()), (Ok(a), Ok(b)) if a == b);
    to.exists() && !itself()
}

/// Write `bytes` to `path` so that a crash or power cut leaves either the old
/// file or the complete new one: write a temporary file next to it
/// ([`create_temporary`]), flush it to disk, rename it over `path`, then flush
/// the folder so the rename sticks.
/// On Windows it may wait up to [`HELD_FOR_AT_MOST`] for a file another
/// program holds ([`rename_when_free`]).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_with(path, bytes, &|tmp| std::fs::File::create_new(tmp))
}

/// [`write_atomic`] with the temporary file made by `create`, which must fail
/// where a file exists: `path` gets the permissions it gives that file.
pub fn write_atomic_with(path: &Path, bytes: &[u8], create: Create) -> Result<()> {
    write_waiting(path, bytes, create, &mut pauses())
}

pub type Create<'a> = &'a dyn Fn(&Path) -> std::io::Result<std::fs::File>;

/// Create a temporary file next to `path`, under a name no other writer has:
/// two of one file wrote into each other's, and a file of the user's could be
/// hit (`writers_of_one_file_keep_apart`). The name is not made from that of
/// `path`, which can be as long as the file system allows.
fn create_temporary(
    path: &Path,
    count: &AtomicU64,
    create: Create,
) -> std::io::Result<(std::path::PathBuf, std::fs::File)> {
    loop {
        let n = count.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!(".peekture-{}-{n}.tmp", std::process::id()));
        match create(&tmp) {
            // Left by a crash of a process with the same id.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            created => return created.map(|f| (tmp, f)),
        }
    }
}

fn write_waiting(path: &Path, bytes: &[u8], create: Create, wait: Wait) -> Result<()> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    if path.file_name().is_none() {
        return Err(IoError::Io(std::io::ErrorKind::InvalidInput.into()));
    }
    let (tmp, mut f) = create_temporary(path, &COUNT, create)?;
    let written = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        rename_when_free(&tmp, path, wait)
    })();
    if let Err(e) = written {
        std::fs::remove_file(&tmp).ok();
        return Err(e.into());
    }
    if let Some(dir) = path.parent() {
        sync_dir(dir).ok();
    }
    Ok(())
}

/// Read a file, waiting up to [`HELD_FOR_AT_MOST`] while it is there but cannot
/// be read: another program holds it.
pub fn read_when_free(path: &Path) -> std::io::Result<Vec<u8>> {
    wait_while(
        || std::fs::read(path),
        |e| e.kind() != std::io::ErrorKind::NotFound && !path.is_dir(),
        &mut pauses(),
    )
}

/// Waits for the time given and returns how long the waiting has taken since its
/// start. A test has its own: how busy the machine is then decides nothing.
type Wait<'a> = &'a mut dyn FnMut(std::time::Duration) -> std::time::Duration;

/// The real [`Wait`]. Its time starts with the first wait: writing the file
/// first can take longer than all the waiting may
/// (`the_time_to_wait_starts_with_the_waiting`).
fn pauses() -> impl FnMut(std::time::Duration) -> std::time::Duration {
    let mut start = None;
    move |pause| {
        let start = *start.get_or_insert_with(std::time::Instant::now);
        std::thread::sleep(pause);
        start.elapsed()
    }
}

/// How long [`wait_while`] waits for a file another program holds.
const HELD_FOR_AT_MOST: std::time::Duration = std::time::Duration::from_millis(1500);

/// Rename `from` over `to`, waiting a little while another program holds
/// `to`. On Windows a sync client (OneDrive, Dropbox), a virus scanner or
/// the search indexer opens a file it has just seen change without letting
/// it be replaced, for a moment; renaming over it then fails with access
/// denied or a sharing violation, and saving failed
/// (`a_file_held_for_a_moment_is_still_saved`).
fn rename_when_free(from: &Path, to: &Path, wait: Wait) -> std::io::Result<()> {
    // `std::fs::rename` already replaces with POSIX semantics where Windows
    // has them; that does not help against a holder that did not share
    // delete, so waiting is the way.
    wait_while(
        || std::fs::rename(from, to),
        |e| held_by_another(e) && !never_free(to),
        wait,
    )
}

/// Try `act` again, for up to [`HELD_FOR_AT_MOST`], while `held` says that
/// its error may pass.
fn wait_while<T>(
    act: impl Fn() -> std::io::Result<T>,
    held: impl Fn(&std::io::Error) -> bool,
    wait: Wait,
) -> std::io::Result<T> {
    let mut waited = std::time::Duration::ZERO;
    let mut pause = std::time::Duration::from_millis(10);
    loop {
        match act() {
            Err(e) if held(&e) && waited < HELD_FOR_AT_MOST => {
                waited = wait(pause);
                pause = (pause * 2).min(std::time::Duration::from_millis(200));
            }
            done => return done,
        }
    }
}

/// Whether `to` refuses to be replaced for good: a folder or a read-only
/// file gives the same "access denied" as a file another program holds,
/// and waiting for it only delays the error.
fn never_free(to: &Path) -> bool {
    std::fs::symlink_metadata(to).is_ok_and(|m| m.is_dir() || m.permissions().readonly())
}

/// Whether `e` says another program has the file open (Windows: access
/// denied, sharing or lock violation). Elsewhere a rename never waits on
/// open files.
fn held_by_another(e: &std::io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

/// Flush a folder's entries (the rename) to disk. Best effort: not every file
/// system allows it, and the data itself is already on disk.
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    #[cfg(windows)]
    let opened = {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_BACKUP_SEMANTICS: needed to open a folder at all.
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(0x0200_0000)
            .open(dir)
    };
    #[cfg(not(windows))]
    let opened = std::fs::File::open(dir);
    opened.and_then(|d| d.sync_all())
}

pub fn load(path: &Path) -> Result<Document> {
    from_bytes(&read_at_most(path, MAX_FILE_BYTES)?)
}

/// Open any supported file: `.peekture` documents or raster images.
pub fn open(path: &Path) -> Result<Document> {
    if is_peekture(path) {
        return load(path);
    }
    let img = decode_file(path)?;
    let mut doc = Document::new(img);
    doc.meta.source = path.file_name().map(|n| n.to_string_lossy().into_owned());
    Ok(doc)
}

pub fn is_peekture(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// Image formats offered by File ▸ Export / Save As.
pub const EXPORT_FORMATS: &[(&str, &[&str])] = &[
    ("PNG", &["png"]),
    ("JPEG", &["jpg", "jpeg"]),
    ("GIF", &["gif"]),
    ("BMP", &["bmp"]),
    ("WebP", &["webp"]),
    ("TIFF", &["tif", "tiff"]),
];

/// Image extensions accepted by File ▸ Open.
pub const OPEN_EXTENSIONS: &[&str] = &[
    "peekture", "png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff", "ico",
];

fn has_known_extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| OPEN_EXTENSIONS.iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// `path` with the extension `ext`, in place of one of a format Peekture
/// knows. Whatever else follows a dot belongs to the name: "v1.2" becomes
/// "v1.2.peekture", not "v1.peekture".
pub fn with_extension(path: &Path, ext: &str) -> std::path::PathBuf {
    let stem = if has_known_extension(path) {
        path.with_extension("")
    } else {
        path.to_path_buf()
    };
    let mut name = stem.into_os_string();
    name.push(".");
    name.push(ext);
    name.into()
}

/// Where an export named `path` goes: the image format it names, or PNG.
pub fn export_path(path: &Path) -> std::path::PathBuf {
    if has_known_extension(path) && !is_peekture(path) {
        path.to_path_buf()
    } else {
        with_extension(path, "png")
    }
}

/// Flatten with effects and write a raster image; format from the extension.
pub fn export(doc: &Document, path: &Path) -> Result<()> {
    if let Some(why) = peekture_render::undrawable(doc) {
        return Err(IoError::Undrawable(why));
    }
    let img = peekture_render::render(doc, &Default::default()).image;
    write_image(&img, path)
}

pub fn write_image(img: &RgbaImage, path: &Path) -> Result<()> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let format = ImageFormat::from_extension(&ext).ok_or_else(|| IoError::Format(ext.clone()))?;
    let mut bytes = Cursor::new(Vec::new());
    match format {
        // No alpha channel: composite on white.
        ImageFormat::Jpeg | ImageFormat::Bmp => {
            flatten_on(img, [255, 255, 255]).write_to(&mut bytes, format)?;
        }
        _ => img.write_to(&mut bytes, format)?,
    }
    write_atomic(path, bytes.get_ref())
}

fn flatten_on(img: &RgbaImage, bg: [u8; 3]) -> image::RgbImage {
    image::RgbImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y).0;
        let a = p[3] as u32;
        let mix = |c: u8, b: u8| ((c as u32 * a + b as u32 * (255 - a)) / 255) as u8;
        image::Rgb([mix(p[0], bg[0]), mix(p[1], bg[1]), mix(p[2], bg[2])])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use peekture_doc::{Effect, Pt, Rect, Style};

    #[test]
    fn a_dot_in_a_name_is_not_an_extension() {
        let own = |p: &str| with_extension(Path::new(p), EXTENSION);
        let export = |p: &str| export_path(Path::new(p));
        for (typed, saved, exported) in [
            ("a/v1.2", "a/v1.2.peekture", "a/v1.2.png"),
            ("shot", "shot.peekture", "shot.png"),
            ("shot.PEEKTURE", "shot.peekture", "shot.png"),
            ("v1.2.png", "v1.2.peekture", "v1.2.png"),
            ("v1.2.Jpg", "v1.2.peekture", "v1.2.Jpg"),
        ] {
            assert_eq!(own(typed), Path::new(saved));
            assert_eq!(export(typed), Path::new(exported));
        }
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut c = !0u32;
        for &b in bytes {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }

    /// A summary reads little of a file, whatever lengths it claims.
    #[test]
    fn a_summary_reads_only_the_start_of_each_entry() {
        struct Counted(Cursor<Vec<u8>>, std::rc::Rc<std::cell::Cell<usize>>);
        impl Read for Counted {
            fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.read(to)?;
                self.1.set(self.1.get() + n);
                Ok(n)
            }
        }
        impl Seek for Counted {
            fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
                self.0.seek(to)
            }
        }
        let file = |entries: &[(&[u8], &[u8])]| {
            let mut out = MAGIC.to_vec();
            out.extend(VERSION.to_le_bytes());
            out.extend((entries.len() as u32).to_le_bytes());
            for (name, data) in entries {
                out.extend((name.len() as u32).to_le_bytes());
                out.extend(*name);
                out.extend((data.len() as u64).to_le_bytes());
                out.extend(*data);
            }
            out
        };
        let read = |bytes: Vec<u8>| {
            let count = std::rc::Rc::new(std::cell::Cell::new(0));
            let summary = summary_from(Counted(Cursor::new(bytes), count.clone()));
            (summary, count.get())
        };
        const BIG: usize = 4 * 1024 * 1024;
        // Objects this version does not know do not matter.
        let json = br#"{"objects": [{"kind": "Later"}], "meta": {"tags": ["a"]}}"#;
        let mut png = png_bytes(&RgbaImage::new(7, 5)).unwrap();
        png.resize(BIG, 0);
        let (summary, bytes) = read(file(&[(b"doc.json", json), (b"base.png", &png)]));
        let summary = summary.unwrap();
        assert_eq!((summary.width, summary.height), (7, 5));
        assert_eq!(summary.meta.tags, ["a"]);
        assert!(bytes < 200_000, "{bytes} of a picture");

        let (summary, bytes) = read(file(&[(&vec![b'n'; BIG], b"")]));
        assert!(summary.is_err());
        assert!(bytes < 200_000, "{bytes} of a name");

        // A file as long as it claims, over the limit.
        let path = std::env::temp_dir().join(format!("peekture-long-{}", std::process::id()));
        let mut start = file(&[(b"doc.json", b"")]);
        let len = start.len() - 8;
        start[len..].copy_from_slice(&(MAX_SUMMARY + 1).to_le_bytes());
        std::fs::write(&path, &start).unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        f.set_len(start.len() as u64 + MAX_SUMMARY + 1).unwrap();
        drop(f);
        let summary = super::summary(&path);
        std::fs::remove_file(&path).ok();
        assert!(matches!(summary, Err(IoError::TooLarge(_))));
    }

    #[test]
    fn a_header_claiming_a_huge_image_is_refused() {
        let mut png = png_bytes(&RgbaImage::new(1, 1)).unwrap();
        // IHDR: length at 8, type at 12, width and height at 16 and 20, CRC
        // (over type and data) at 29.
        png[16..20].copy_from_slice(&900_000u32.to_be_bytes());
        png[20..24].copy_from_slice(&900_000u32.to_be_bytes());
        let crc = crc32(&png[12..29]);
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        let err = decode(&png).unwrap_err().to_string();
        assert!(err.contains("megapixels"), "{err}");
    }

    /// A grey image (one byte a pixel) of 30 000 × 30 000 fits the decoder's
    /// byte limit, but as RGBA it would take 3.6 GB, more than Peekture allows:
    /// it is refused from its header, before any pixel is read.
    #[test]
    fn a_grey_image_too_large_as_rgba_is_refused_from_its_header() {
        let mut png = Vec::new();
        image::GrayImage::new(1, 1)
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        png[16..20].copy_from_slice(&30_000u32.to_be_bytes());
        png[20..24].copy_from_slice(&30_000u32.to_be_bytes());
        let crc = crc32(&png[12..29]);
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        let err = decode(&png).unwrap_err().to_string();
        assert!(err.contains("megapixels"), "{err}");
    }

    /// Three images each as large as one may be (400 MP, from their headers)
    /// add up to 1.2 G pixels: the file is refused before any is decoded.
    #[test]
    fn a_file_whose_images_add_up_too_large_is_refused() {
        let big = |width: u32| {
            let mut big = png_bytes(&RgbaImage::new(1, 1)).unwrap();
            big[16..20].copy_from_slice(&width.to_be_bytes());
            big[20..24].copy_from_slice(&20_000u32.to_be_bytes());
            let crc = crc32(&big[12..29]);
            big[29..33].copy_from_slice(&crc.to_be_bytes());
            big
        };
        let mut doc = Document::new(RgbaImage::new(1, 1));
        let ids: Vec<u64> = (0..3)
            .map(|_| {
                let pixels = Arc::new(RgbaImage::new(1, 1));
                let rect = Rect::from_xywh(0.0, 0.0, 1.0, 1.0);
                doc.add(ObjectKind::Image { rect, pixels }, Style::default())
            })
            .collect();
        let mut entries = vec![
            ("doc.json".to_owned(), serde_json::to_vec(&doc).unwrap()),
            (
                "base.png".to_owned(),
                png_bytes(&RgbaImage::new(1, 1)).unwrap(),
            ),
        ];
        let widths = 19_998..;
        entries.extend(
            ids.iter()
                .zip(widths)
                .map(|(id, w)| (format!("img/{id}.png"), big(w))),
        );
        let err = from_bytes(&container(&entries)).unwrap_err().to_string();
        assert!(err.contains("add up"), "{err}");
    }

    /// Duplicates share their pixels, so nothing stops a user making many; each
    /// counted in full, sixteen of a large photo saved a file that never opened.
    #[test]
    fn copies_of_a_picture_are_one_when_opened() {
        let mut doc = Document::new(RgbaImage::new(4, 4));
        let rect = Rect::from_xywh(0.0, 0.0, 1.0, 1.0);
        let picture = |red| Arc::new(RgbaImage::from_pixel(10, 10, image::Rgba([red, 0, 0, 255])));
        let (one, other) = (picture(1), picture(2));
        for pixels in [&one, &one, &other, &one] {
            let pixels = pixels.clone();
            doc.add(ObjectKind::Image { rect, pixels }, Style::default());
        }
        let bytes = to_bytes_within(&doc, 16 + 200, u64::MAX).unwrap();
        let back = from_bytes_checked(&bytes, |need| {
            assert_eq!(need, bytes.len() as u64 + (16 + 200) * 4);
            true
        });
        let back = back.unwrap();
        assert_eq!(back.objects, doc.objects);
        let pixels: Vec<_> = (back.objects.iter())
            .filter_map(|o| match &o.kind {
                ObjectKind::Image { pixels, .. } => Some(pixels),
                _ => None,
            })
            .collect();
        assert!(Arc::ptr_eq(pixels[0], pixels[1]) && Arc::ptr_eq(pixels[0], pixels[3]));
        assert!(!Arc::ptr_eq(pixels[0], pixels[2]));
    }

    /// Neither too many pixels nor too long a file; equal pictures pasted one
    /// by one count once, as when the file is opened.
    #[test]
    fn what_is_too_large_to_open_is_not_saved() {
        let mut doc = Document::new(RgbaImage::new(4, 4));
        let rect = Rect::from_xywh(0.0, 0.0, 1.0, 1.0);
        for red in [1, 1, 2] {
            let pixels = RgbaImage::from_pixel(10, 10, image::Rgba([red, 0, 0, 255]));
            let pixels = Arc::new(pixels);
            doc.add(ObjectKind::Image { rect, pixels }, Style::default());
        }
        let refused = |r: Result<Vec<u8>>| matches!(r, Err(IoError::TooLarge(_)));
        let bytes = to_bytes_within(&doc, 216, u64::MAX).unwrap();
        assert!(refused(to_bytes_within(&doc, 215, u64::MAX)));
        let len = bytes.len() as u64;
        assert!(to_bytes_within(&doc, 216, len).is_ok());
        assert!(refused(to_bytes_within(&doc, 216, len - 1)));
    }

    /// Hashed for every object, a picture of a few megabytes and many objects
    /// showing it kept the program busy for hours.
    #[test]
    fn many_objects_of_one_id_look_at_their_picture_once() {
        let mut doc = Document::new(RgbaImage::new(1, 1));
        let rect = Rect::from_xywh(0.0, 0.0, 1.0, 1.0);
        let pixels = Arc::new(RgbaImage::new(1, 1));
        let mut png = png_bytes(&pixels).unwrap();
        doc.add(ObjectKind::Image { rect, pixels }, Style::default());
        doc.objects[0].id = 7;
        doc.objects = vec![doc.objects[0].clone(); 200_000];
        // Without it this test does not end: 6 TB to hash.
        png.resize(32 << 20, 0);
        let entries = HashMap::from([("img/7.png".to_owned(), png.as_slice())]);
        let found = pictures(&doc, &entries).unwrap();
        assert_eq!((found.different.len(), found.by_id.len()), (1, 1));
    }

    /// The last ids and step numbers there are left none for the next object:
    /// adding one panicked, or gave it an id already in use. Ids in range stay.
    #[test]
    fn a_file_with_the_last_ids_opens_with_room_for_more() {
        let mut doc = Document::new(RgbaImage::new(4, 4));
        let pixels = Arc::new(RgbaImage::from_pixel(1, 1, image::Rgba([9, 8, 7, 255])));
        let rect = Rect::from_xywh(0.0, 0.0, 1.0, 1.0);
        doc.add(ObjectKind::Image { rect, pixels }, Style::default());
        let (center, number) = (Pt::ZERO, u32::MAX);
        doc.add(
            ObjectKind::Step {
                center,
                number,
                turn: peekture_doc::Object::STEP_TURN,
                stretch: None,
            },
            Style::default(),
        );
        let ids = |d: &Document| d.objects.iter().map(|o| o.id).collect::<Vec<_>>();
        doc.objects[0].id = 77;
        let kept = from_bytes(&to_bytes(&doc).unwrap()).unwrap();
        assert_eq!(ids(&kept), [77, 2]);

        doc.objects[0].id = u64::MAX;
        let mut doc = from_bytes(&to_bytes(&doc).unwrap()).unwrap();
        assert!(matches!(&doc.objects[0].kind,
            ObjectKind::Image { pixels, .. } if pixels.get_pixel(0, 0).0 == [9, 8, 7, 255]));
        for _ in 0..2 {
            let number = doc.next_step_number();
            doc.add(
                ObjectKind::Step {
                    center,
                    number,
                    turn: peekture_doc::Object::STEP_TURN,
                    stretch: None,
                },
                Style::default(),
            );
        }
        assert_eq!(ids(&doc), [1, 2, 3, 4]);
        let mut steps = doc.objects.iter().filter_map(|o| match o.kind {
            ObjectKind::Step { number, .. } => Some(number),
            _ => None,
        });
        let first = steps.next().unwrap();
        assert_eq!(steps.collect::<Vec<_>>(), [first + 1, first + 2]);
    }

    /// Objects sharing an id: a click on one changed another. The first keeps
    /// it, and each its own picture; what a newer version added stays with the
    /// objects it surely belongs to.
    #[test]
    fn objects_of_a_file_with_one_id_get_their_own() {
        let mut doc = Document::new(RgbaImage::new(4, 4));
        let rect = Rect::from_xywh(0.0, 0.0, 1.0, 1.0);
        for i in 0..4 {
            let pixels = Arc::new(RgbaImage::from_pixel(1, 1, image::Rgba([i, 0, 0, 255])));
            doc.add(ObjectKind::Image { rect, pixels }, Style::default());
        }
        let mut json = serde_json::to_value(&doc).unwrap();
        for (i, id) in [7, 5, 7, 7].into_iter().enumerate() {
            json["objects"][i]["id"] = id.into();
            json["objects"][i]["glow"] = i.into();
        }
        json["glow"] = 9.into();
        // Too low, as the ids are: the next object got one in use.
        json["next_id"] = 5.into();
        let mut entries = vec![
            ("doc.json".to_owned(), serde_json::to_vec(&json).unwrap()),
            ("base.png".to_owned(), png_bytes(&doc.base).unwrap()),
        ];
        for id in [5, 7] {
            let picture = RgbaImage::from_pixel(1, 1, image::Rgba([id, 0, 0, 255]));
            entries.push((format!("img/{id}.png"), png_bytes(&picture).unwrap()));
        }
        let mut opened = from_bytes(&container(&entries)).unwrap();
        let ids = |d: &Document| d.objects.iter().map(|o| o.id).collect::<Vec<_>>();
        assert_eq!(ids(&opened), [7, 5, 8, 9]);
        let shown = opened.objects.iter().map(|o| match &o.kind {
            ObjectKind::Image { pixels, .. } => pixels.get_pixel(0, 0).0[0],
            other => panic!("{other:?}"),
        });
        assert_eq!(shown.collect::<Vec<_>>(), [7, 5, 7, 7]);
        let saved = with_unknown(&opened).unwrap();
        assert_eq!(saved["glow"], 9);
        assert_eq!(saved["objects"][1]["glow"], 1);
        assert_eq!(saved.to_string().matches("glow").count(), 2);
        let back = from_bytes(&to_bytes(&opened).unwrap()).unwrap();
        assert_eq!(back.objects, opened.objects);
        assert_eq!(opened.add(ObjectKind::Shape { rect }, Style::default()), 10);
    }

    #[test]
    fn a_file_with_a_next_id_in_use_gives_out_new_ones() {
        let mut doc = Document::new(RgbaImage::new(4, 4));
        let rect = Rect::from_xywh(0.0, 0.0, 1.0, 1.0);
        for _ in 0..2 {
            doc.add(ObjectKind::Shape { rect }, Style::default());
        }
        let mut json = serde_json::to_value(&doc).unwrap();
        json["next_id"] = 1.into();
        let entries = [
            ("doc.json".to_owned(), serde_json::to_vec(&json).unwrap()),
            ("base.png".to_owned(), png_bytes(&doc.base).unwrap()),
        ];
        let opened = from_bytes(&container(&entries)).unwrap();
        assert_eq!(serde_json::to_value(&opened).unwrap()["next_id"], 3);
    }

    /// Whatever number a bug makes infinite or NaN, the work is saved: it was
    /// written as `null`, and the file did not open again. Every other number
    /// is written as it is, also one outside the range of an opened file.
    #[test]
    fn a_document_with_numbers_that_are_not_finite_saves_a_file_that_opens() {
        use peekture_doc::Color;
        let file = include_bytes!("../tests/files/v1.peekture");
        // One of each kind of object and effect.
        let mut doc = from_bytes(file).unwrap();
        doc.objects[0].style.width = 3e7;
        let json = |d: &Document| -> Value {
            serde_json::from_slice(entries(&to_bytes(d).unwrap()).unwrap()["doc.json"]).unwrap()
        };
        let as_it_is: Value = serde_json::from_slice(&serde_json::to_vec(&doc).unwrap()).unwrap();
        assert_eq!(json(&doc), as_it_is);

        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut doc = doc.clone();
            for o in &mut doc.objects {
                o.for_each_point_mut(|p| *p = Pt::new(bad, p.y));
                let s = &mut o.style;
                for x in [
                    &mut s.width,
                    &mut s.opacity,
                    &mut s.font_size,
                    &mut s.start_size,
                    &mut s.end_size,
                    &mut s.fold,
                    &mut s.intensity,
                    &mut s.dim,
                    &mut s.zoom,
                ] {
                    *x = bad;
                }
                match &mut o.kind {
                    ObjectKind::Step { turn, stretch, .. } => {
                        *turn = bad;
                        *stretch = Some(Pt::new(bad, bad));
                    }
                    ObjectKind::Spotlight { corners, .. } => corners.push(Pt::new(bad, bad)),
                    _ => {}
                }
            }
            doc.corner_radius = bad;
            doc.original = Some(Rect::new(Pt::new(bad, 1.0), Pt::new(2.0, bad)));
            let color = Color::BLACK;
            doc.effects = vec![
                Effect::Border { width: bad, color },
                Effect::Shadow {
                    offset: bad,
                    blur: bad,
                    color,
                },
                Effect::TornEdge {
                    size: bad,
                    top: true,
                    right: true,
                    bottom: true,
                    left: true,
                },
                Effect::ColorAdjust {
                    brightness: bad,
                    contrast: bad,
                    saturation: bad,
                },
                Effect::Watermark {
                    text: "x".to_owned(),
                    opacity: bad,
                    diagonal: false,
                },
            ];
            let back = from_bytes(&to_bytes(&doc).unwrap()).unwrap();
            assert_eq!(back.objects.len(), doc.objects.len());
            assert_eq!(back.effects.len(), doc.effects.len());
            // What was fine beside them is kept.
            assert_eq!(back.objects[0].style.stroke, doc.objects[0].style.stroke);
            assert_eq!(
                back.original,
                Some(Rect::new(Pt::new(0.0, 1.0), Pt::new(2.0, 0.0)))
            );
        }
    }

    #[test]
    fn a_file_with_too_many_objects_is_refused() {
        let doc = Document::new(RgbaImage::new(4, 4));
        let json = serde_json::to_string(&doc).unwrap();
        for (what, max) in [("objects", MAX_OBJECTS), ("effects", MAX_EFFECTS)] {
            // Not objects at all: they are counted before they are read.
            let many = vec!["0"; max + 1].join(",");
            let json = json.replace(&format!("\"{what}\":["), &format!("\"{what}\":[{many}"));
            let entries = [
                ("doc.json".to_owned(), json.into_bytes()),
                ("base.png".to_owned(), png_bytes(&doc.base).unwrap()),
            ];
            let err = from_bytes(&container(&entries)).unwrap_err();
            assert!(matches!(err, IoError::TooLarge(_)), "{err}");
            assert!(err.to_string().contains(what), "{err}");
        }
    }

    /// The size of the image is read from its header, wherever in the file it
    /// lies, and a file that is too long is not read.
    #[test]
    fn a_long_file_is_not_read_whole() {
        let mut png = png_bytes(&RgbaImage::new(7, 5)).unwrap();
        png.resize(IMAGE_HEADER as usize * 40, 0);
        let entries = [
            ("img/1.png".to_owned(), vec![0; 3_000_000]),
            ("base.png".to_owned(), png),
        ];
        let bytes = container(&entries);
        let path =
            std::env::temp_dir().join(format!("peekture-size-{}.peekture", std::process::id()));
        // Cut off in the image: only its header is needed.
        std::fs::write(&path, bytes.get(..3_100_000).unwrap()).unwrap();
        let size = file_dimensions(&path);
        let long = read_at_most(&path, 3_000_000);
        let read = read_at_most(&path, 3_100_000);
        std::fs::remove_file(&path).ok();
        assert_eq!(size, Some((7, 5)));
        assert!(matches!(long, Err(IoError::TooLarge(_))));
        assert_eq!(read.unwrap().len(), 3_100_000);
    }

    /// The file was read whole before its size was checked.
    #[test]
    fn a_file_there_is_no_room_for_is_not_read() {
        let path = std::env::temp_dir().join(format!("peekture-room-{}", std::process::id()));
        std::fs::write(&path, b"NOTPEEKTURE").unwrap();
        let asked = std::cell::Cell::new(0);
        let refused = load_checked(&path, |need| {
            asked.set(need);
            false
        });
        let read = load_checked(&path, |_| true);
        std::fs::remove_file(&path).ok();
        assert!(matches!(refused, Err(IoError::TooLarge(_))));
        assert_eq!(asked.get(), 11);
        assert!(matches!(read, Err(IoError::BadMagic)));
    }

    /// `.peekture` bytes holding `entries`, written as [`to_bytes`] does.
    fn container(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
        let mut file = Vec::new();
        file.extend_from_slice(MAGIC);
        file.extend_from_slice(&VERSION.to_le_bytes());
        file.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for (name, data) in entries {
            file.extend_from_slice(&(name.len() as u32).to_le_bytes());
            file.extend_from_slice(name.as_bytes());
            file.extend_from_slice(&(data.len() as u64).to_le_bytes());
            file.extend_from_slice(data);
        }
        file
    }

    /// A number too big for f32 (1e39) read as infinity, was saved back as
    /// `null`, and the saved file then failed to open. Such numbers, and
    /// ones outside what commands allow, now open within range: a style
    /// number in its command's range, or for the width and the font size
    /// (which resizing scales) from 0 to 1e6 (its default when not finite), a
    /// coordinate within `MAX_COORDINATE` (0 when not finite), an effect
    /// setting within a parameter's range. The file saved from it opens
    /// with the same values.
    #[test]
    fn a_file_with_numbers_out_of_range_opens_and_saves_within_range() {
        use peekture_doc::Color;
        use peekture_engine::commands::MAX_COORDINATE;
        let mut doc = Document::new(RgbaImage::from_pixel(8, 8, image::Rgba([9, 99, 199, 255])));
        let rect = Rect::from_xywh(1.0, 1.0, 4.0, 4.0);
        doc.add(ObjectKind::Blur { rect }, Style::default());
        let (a, b) = (Pt::ZERO, Pt::new(3.0, 3.0));
        doc.add(ObjectKind::Arrow { a, b }, Style::default());
        let (text, extra_tails) = ("x".to_owned(), vec![Pt::ZERO]);
        let callout = ObjectKind::Callout {
            rect,
            tail: Pt::ZERO,
            text,
            extra_tails,
        };
        doc.add(callout, Style::default());
        let points = vec![Pt::ZERO, Pt::new(2.0, 2.0)];
        doc.add(ObjectKind::Pen { points }, Style::default());
        let (center, number) = (Pt::new(2.0, 2.0), 1);
        doc.add(
            ObjectKind::Step {
                center,
                number,
                turn: peekture_doc::Object::STEP_TURN,
                stretch: None,
            },
            Style::default(),
        );
        let color = Color::BLACK;
        doc.effects.push(Effect::Border { width: 1.0, color });
        doc.effects.push(Effect::ColorAdjust {
            brightness: 0.0,
            contrast: 0.0,
            saturation: 0.0,
        });
        doc.effects.push(Effect::Shadow {
            offset: 1.0,
            blur: 1.0,
            color,
        });
        doc.original = Some(rect);
        let mut json = serde_json::to_value(&doc).unwrap();
        for (at, v) in [
            ("/objects/0/style/width", 1e39),
            ("/objects/0/style/opacity", -1e39),
            ("/objects/0/style/intensity", 1e9),
            ("/objects/0/style/font_size", 3e38),
            ("/objects/0/style/zoom", 0.0),
            ("/objects/0/style/dim", 1e39),
            ("/objects/0/style/start_size", -3e38),
            ("/objects/0/kind/Blur/rect/min/x", 1e39),
            ("/objects/0/kind/Blur/rect/max/x", 3e38),
            ("/objects/0/kind/Blur/rect/max/y", -1e39),
            ("/objects/1/kind/Arrow/a/x", -3e38),
            // As a 10 × enlargement and a shrink to 3 % leave them.
            ("/objects/1/style/width", 500.0),
            ("/objects/1/style/font_size", 0.72),
            ("/objects/1/style/end_size", 1e39),
            ("/objects/2/style/width", -5.0),
            ("/objects/2/style/fold", 1e9),
            ("/objects/3/kind/Pen/points/1/x", 1e39),
            ("/objects/4/kind/Step/center/y", -1e39),
            ("/objects/4/kind/Step/turn", 1e39),
            ("/effects/2/Shadow/blur", 1e39),
            ("/effects/2/Shadow/offset", -3e38),
            ("/original/min/y", 3e38),
            ("/objects/2/kind/Callout/tail/x", 1e39),
            ("/objects/2/kind/Callout/extra_tails/0/y", -1e39),
            ("/effects/0/Border/width", 1e39),
            ("/effects/1/ColorAdjust/contrast", -1e39),
            ("/effects/1/ColorAdjust/brightness", 5e6),
            ("/corner_radius", 1e39),
            ("/original/max/x", 1e39),
        ] {
            *json.pointer_mut(at).expect(at) = serde_json::json!(v);
        }
        let entries = [
            ("doc.json".to_owned(), serde_json::to_vec(&json).unwrap()),
            ("base.png".to_owned(), png_bytes(&doc.base).unwrap()),
        ];
        let opened = from_bytes(&container(&entries)).unwrap();

        let s = &opened.objects[0].style;
        let defaults = Style::default();
        assert_eq!(
            [s.width, s.opacity, s.intensity, s.font_size, s.zoom],
            [defaults.width, defaults.opacity, 1e6, 1e6, 0.1]
        );
        assert_eq!([s.dim, s.start_size], [defaults.dim, -1e6]);
        let s = &opened.objects[1].style;
        assert_eq!(
            [s.width, s.font_size, s.end_size],
            [500.0, 0.72, defaults.end_size]
        );
        assert!(
            matches!(opened.objects[4].kind, ObjectKind::Step { turn, .. }
                if turn == peekture_doc::Object::STEP_TURN)
        );
        let far = MAX_COORDINATE;
        let ObjectKind::Blur { rect } = opened.objects[0].kind else {
            panic!("{:?}", opened.objects[0].kind);
        };
        assert_eq!([rect.min.x, rect.max.x, rect.max.y], [0.0, far, 0.0]);
        let ObjectKind::Arrow { a, .. } = opened.objects[1].kind else {
            panic!("{:?}", opened.objects[1].kind);
        };
        assert_eq!(a.x, -far);
        let ObjectKind::Callout {
            tail, extra_tails, ..
        } = &opened.objects[2].kind
        else {
            panic!("{:?}", opened.objects[2].kind);
        };
        assert_eq!([tail.x, extra_tails[0].y], [0.0, 0.0]);
        assert_eq!(opened.objects[2].style.width, 0.0);
        assert_eq!(opened.objects[2].style.fold, peekture_doc::MAX_FOLD);
        let ObjectKind::Pen { points } = &opened.objects[3].kind else {
            panic!("{:?}", opened.objects[3].kind);
        };
        assert_eq!(points[1], Pt::new(0.0, 2.0));
        let ObjectKind::Step { center, .. } = opened.objects[4].kind else {
            panic!("{:?}", opened.objects[4].kind);
        };
        assert_eq!(center, Pt::new(2.0, 0.0));
        assert_eq!(
            opened.effects,
            [
                Effect::Border { width: 0.0, color },
                Effect::ColorAdjust {
                    brightness: 1e6,
                    contrast: 0.0,
                    saturation: 0.0
                },
                Effect::Shadow {
                    offset: -1e6,
                    blur: 0.0,
                    color
                }
            ]
        );
        assert_eq!(opened.corner_radius, 0.0);
        assert_eq!(
            opened.original.map(|r| (r.max.x, r.min.y)),
            Some((0.0, far))
        );
        // It renders, and what is saved from it opens with the same values.
        peekture_render::render(&opened, &Default::default());
        let back = from_bytes(&to_bytes(&opened).unwrap()).unwrap();
        assert_eq!(back.objects, opened.objects);
        assert_eq!(back.effects, opened.effects);
        assert_eq!(back.corner_radius, opened.corner_radius);
        assert_eq!(back.original, opened.original);
    }

    #[test]
    fn the_decoder_takes_the_largest_image_commands_allow() {
        // The image crate's default (512 MB) refused long scrolling captures.
        let max_rgba = peekture_engine::commands::MAX_PIXELS * 4;
        assert!(MAX_DECODE >= max_rgba, "{MAX_DECODE} < {max_rgba}");
        let long = RgbaImage::new(3, 70_000);
        let doc = Document::new(long);
        let back = from_bytes(&to_bytes(&doc).unwrap()).unwrap();
        assert_eq!((back.width(), back.height()), (3, 70_000));
    }

    /// A slow disk does not use up the time to wait for a file that is held.
    #[test]
    fn the_time_to_wait_starts_with_the_waiting() {
        use std::time::{Duration, Instant};
        let mut wait = pauses();
        std::thread::sleep(Duration::from_millis(50));
        let start = Instant::now();
        let waited = wait(Duration::from_millis(1));
        assert!(waited <= start.elapsed(), "{waited:?}");
    }

    /// A sync client or virus scanner holds the file for a moment, open
    /// without letting it be replaced: the save waits for it instead of
    /// failing ("Failed to save" in a OneDrive or Dropbox folder). One held
    /// for good still fails, and leaves no temporary file.
    #[cfg(windows)]
    #[test]
    fn a_file_held_for_a_moment_is_still_saved() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::time::{Duration, Instant};
        let dir = std::env::temp_dir().join(format!("peekture-held-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.png");
        std::fs::write(&path, b"old").unwrap();
        let create = |tmp: &Path| std::fs::File::create_new(tmp);
        let files = || std::fs::read_dir(&dir).unwrap().count();
        // Shared for reading only, as a sync client opens it.
        let hold = || {
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&path)
                .unwrap()
        };
        // The time is counted, not measured: the holder lets go after 300 ms
        // of waiting, however long a busy machine takes over them.
        let mut held = Some(hold());
        let (mut tries, mut waited) = (0, Duration::ZERO);
        write_waiting(&path, b"new", &create, &mut |pause| {
            tries += 1;
            waited += pause;
            if waited >= Duration::from_millis(300) {
                held = None;
            }
            waited
        })
        .unwrap();
        assert!(tries > 1 && held.is_none(), "never held?");
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(files(), 1);

        // Held for good: it gives up after the time set, and not much later.
        let held = hold();
        let mut waited = Duration::ZERO;
        let done = write_waiting(&path, b"newer", &create, &mut |pause| {
            assert!(waited < HELD_FOR_AT_MOST, "it goes on");
            waited += pause;
            waited
        });
        assert!(done.is_err() && waited >= HELD_FOR_AT_MOST);
        // The real waiting waits too.
        let start = Instant::now();
        assert!(write_atomic(&path, b"newer").is_err());
        assert!(start.elapsed() >= HELD_FOR_AT_MOST);
        drop(held);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(files(), 1);

        // A read-only file or a folder never frees up: the error comes at once.
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms.clone()).unwrap();
        std::fs::create_dir_all(dir.join("folder.png")).unwrap();
        for target in [path.clone(), dir.join("folder.png")] {
            let done = write_waiting(&target, b"x", &create, &mut |_| panic!("{target:?} waited"));
            assert!(done.is_err());
        }
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// It was written blank, one pixel wide and high, without a word.
    #[test]
    fn an_image_that_cannot_be_drawn_is_not_exported() {
        let path = std::env::temp_dir().join(format!("peekture-blank-{}.png", std::process::id()));
        let layer = ObjectKind::Image {
            rect: peekture_doc::Rect::from_xywh(0.0, 0.0, 9.0, 9.0),
            pixels: Arc::new(RgbaImage::new(0, 9)),
        };
        let mut with_layer = Document::new(RgbaImage::new(20, 10));
        with_layer.add(layer, Default::default());
        for doc in [Document::new(RgbaImage::new(0, 0)), with_layer] {
            let error = export(&doc, &path).unwrap_err().to_string();
            assert!(error.contains("cannot be drawn"), "{error}");
            assert!(!path.exists());
        }
    }

    /// Two writers of one file (a second program, the recovery copy) shared
    /// the temporary `<name>.tmp`, and a file of the user's of that name was lost.
    #[test]
    fn writers_of_one_file_keep_apart() {
        let dir = std::env::temp_dir().join(format!("peekture-writers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.png");
        let users = dir.join("a.png.tmp");
        std::fs::write(&users, b"mine").unwrap();
        std::thread::scope(|s| {
            for byte in 0..4u8 {
                let path = &path;
                s.spawn(move || {
                    for n in 1..=25 {
                        write_atomic(path, &vec![byte; n * 1000]).unwrap();
                    }
                });
            }
        });
        let end = std::fs::read(&path).unwrap();
        assert_eq!(end.len(), 25_000);
        assert!(end.iter().all(|b| Some(b) == end.first()), "mixed");
        assert_eq!(std::fs::read(&users).unwrap(), b"mine");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);

        // A temporary file left by a crash is passed over.
        let new = |tmp: &Path| std::fs::File::create_new(tmp);
        let made = || create_temporary(&path, &AtomicU64::new(0), &new).unwrap().0;
        assert_ne!(made(), made());

        // As long a name as the file system takes.
        let long = dir.join(format!("{}.png", "n".repeat(251)));
        write_atomic(&long, b"long").unwrap();
        assert_eq!(std::fs::read(&long).unwrap(), b"long");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn atomic_writes_replace_the_file_and_leave_no_temporary() {
        let dir = std::env::temp_dir().join(format!("peekture-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.png");
        write_atomic(&path, b"old").unwrap();
        write_atomic(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        sync_dir(&dir).unwrap();
        // A failed write leaves no temporary file either.
        assert!(write_atomic(&dir.join("missing").join("b.png"), b"x").is_err());
        let img = RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 128]));
        write_image(&img, &dir.join("c.jpg")).unwrap();
        assert_eq!(image::open(dir.join("c.jpg")).unwrap().width(), 3);
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(left.len(), 2, "{left:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn container_round_trip() {
        let mut doc = Document::new(RgbaImage::from_pixel(8, 6, image::Rgba([1, 2, 3, 255])));
        doc.add(
            ObjectKind::Arrow {
                a: Pt::ZERO,
                b: Pt::new(5.0, 5.0),
            },
            Style::default(),
        );
        doc.add(
            ObjectKind::Image {
                rect: Rect::from_xywh(0.0, 0.0, 2.0, 2.0),
                pixels: Arc::new(RgbaImage::from_pixel(2, 2, image::Rgba([9, 9, 9, 255]))),
            },
            Style::default(),
        );
        doc.effects.push(Effect::Grayscale);
        let back = from_bytes(&to_bytes(&doc).unwrap()).unwrap();
        assert_eq!(back.objects, doc.objects);
        assert_eq!(*back.base, *doc.base);
        assert_eq!(back.effects, doc.effects);
    }

    /// An object a crop cut off is so in its file; in a file from before
    /// there was such a thing, none is.
    #[test]
    fn a_file_keeps_an_object_cut_off() {
        let mut doc = Document::new(RgbaImage::new(400, 300));
        for x in [50.0, 60.0] {
            let rect = Rect::from_xywh(x, 50.0, 200.0, 40.0);
            doc.add(ObjectKind::Shape { rect }, Style::default());
        }
        let plain = serde_json::to_string(&doc).unwrap();
        assert!(!plain.contains("cut"), "{plain}");
        let area = Rect::from_xywh(0.0, 0.0, 120.0, 100.0);
        assert!(peekture_engine::ops::crop(&mut doc, area));
        let back = from_bytes(&to_bytes(&doc).unwrap()).unwrap();
        assert_eq!(back.objects, doc.objects);
        assert!(back.objects.iter().all(|o| o.cut));
        assert_eq!((back.width(), back.height()), (120, 100));
    }

    /// A file from before outlines lay inside their boxes opens looking as it
    /// did, and one saved since is left alone.
    #[test]
    fn an_old_files_outlines_are_taken_inside() {
        let rect = peekture_doc::Rect::from_xywh(10.0, 10.0, 30.0, 20.0);
        let mut doc = Document::default();
        let style = peekture_doc::Style {
            width: 8.0,
            ..Default::default()
        };
        doc.add(ObjectKind::Shape { rect }, style.clone());
        // Up to the border of the image, which is known once it is decoded.
        doc.base = Arc::new(RgbaImage::new(70, 50));
        let all = doc.bounds();
        doc.add(
            ObjectKind::Spotlight {
                rect: all,
                corners: Vec::new(),
            },
            style,
        );
        let mut bytes = to_bytes(&doc).unwrap();
        assert_eq!(from_bytes(&bytes).unwrap().objects[0].bounds(), rect);
        // The same length, so the entry's stays right.
        let (new, old) = (b"\"outlines_inside\": true", b"\"outlines_inside\":false");
        let at = bytes.windows(new.len()).position(|w| w == new).unwrap();
        bytes[at..at + new.len()].copy_from_slice(old);
        let opened = from_bytes(&bytes).unwrap();
        assert_eq!(opened.objects[0].bounds(), rect.expand(4.0));
        assert_eq!(opened.objects[1].bounds(), all);
    }

    /// Saved by an older Peekture, a file lost what a newer one had added to it.
    #[test]
    fn what_a_file_has_beyond_this_version_is_kept() {
        let mut doc = Document::new(RgbaImage::new(40, 30));
        let rect = Rect::from_xywh(5.0, 5.0, 10.0, 10.0);
        let (gone, kept) = (
            doc.add(ObjectKind::Shape { rect }, Style::default()),
            doc.add(ObjectKind::Blur { rect }, Style::default()),
        );
        let border = Effect::Border {
            width: 2.0,
            color: peekture_doc::Color::BLACK,
        };
        doc.effects = vec![Effect::Grayscale, border.clone(), border];
        let mut json = serde_json::to_value(&doc).unwrap();
        let glow = serde_json::json!({ "size": [1, 2.5], "on": true });
        let places = [
            "",
            "/meta",
            "/objects/0/style",
            "/objects/1",
            "/objects/1/style",
            "/objects/1/kind/Blur",
            "/effects/2/Border",
        ];
        for at in places {
            json.pointer_mut(at).unwrap()["glow"] = glow.clone();
        }
        let file = container(&[
            ("doc.json".to_owned(), serde_json::to_vec(&json).unwrap()),
            ("base.png".to_owned(), png_bytes(&doc.base).unwrap()),
        ]);
        let mut opened = from_bytes(&file).unwrap();
        assert_eq!(opened.unknown.len(), places.len());
        // It stays with what it belongs to, wherever that is now.
        opened.remove(gone);
        opened.effects.remove(0);
        opened.add(ObjectKind::Shape { rect }, Style::default());
        let bytes = to_bytes(&opened).unwrap();
        let saved: Value = serde_json::from_slice(entries(&bytes).unwrap()["doc.json"]).unwrap();
        for at in [
            "/glow",
            "/meta/glow",
            "/objects/0/glow",
            "/objects/0/style/glow",
            "/objects/0/kind/Blur/glow",
            "/effects/1/Border/glow",
        ] {
            assert_eq!(saved.pointer(at), Some(&glow), "{at}");
        }
        assert_eq!(saved["objects"][0]["id"], kept);
        assert_eq!(saved.to_string().matches("glow").count(), 6);
        assert_eq!(from_bytes(&bytes).unwrap().objects, opened.objects);
    }

    /// Each time it was there it took another copy of its value, which may be
    /// most of the file.
    #[test]
    fn a_repeated_unknown_name_is_kept_once() {
        let mut doc = Document::default();
        doc.add(
            ObjectKind::Shape {
                rect: Rect::from_xywh(0.0, 0.0, 1.0, 1.0),
            },
            Style::default(),
        );
        let json = serde_json::to_string(&doc).unwrap();
        let more = r#"{"glow":0,"glow":1,"glow":2,"#;
        let read = read_document(json.replacen('{', more, 1).as_bytes()).unwrap();
        assert_eq!(read.unknown.len(), 1);
        assert_eq!(with_unknown(&read).unwrap()["glow"], 2);
        let many: String = (0..20_000).map(|i| format!(r#""glow{i}":0,"#)).collect();
        let many = json.replacen('{', &format!("{{{many}"), 1);
        assert_eq!(
            read_document(many.as_bytes()).unwrap().unknown.len(),
            10_000
        );

        // Given another id, an object could be taken for the one it was of.
        let far = json.replacen(r#""id":1"#, &format!(r#""id":{},"glow":1"#, u64::MAX), 1);
        let mut read = read_document(far.as_bytes()).unwrap();
        assert_eq!(read.unknown.len(), 1);
        read.repair_ids();
        assert_eq!(read.unknown.len(), 0);
    }

    #[test]
    fn a_file_of_a_newer_version_says_so() {
        let mut bytes = to_bytes(&Document::default()).unwrap();
        bytes[MAGIC.len()] = VERSION as u8 + 1;
        let said = from_bytes(&bytes).unwrap_err().to_string();
        assert!(said.contains("newer version of Peekture"), "{said}");
    }

    /// `files/v1.peekture` has one of each kind of object and effect, and every
    /// name a style can have. It is never made anew: such files are out there.
    #[test]
    fn a_file_of_version_1_opens_as_it_was() {
        /// Whether all of `old` is in `new`, which may have more.
        fn holds(new: &Value, old: &Value) -> bool {
            match (new, old) {
                (Value::Object(new), Value::Object(old)) => old
                    .iter()
                    .all(|(k, v)| new.get(k).is_some_and(|n| holds(n, v))),
                (Value::Array(new), Value::Array(old)) => {
                    new.len() == old.len() && new.iter().zip(old).all(|(n, o)| holds(n, o))
                }
                _ => new == old,
            }
        }
        let file = include_bytes!("../tests/files/v1.peekture");
        let doc = from_bytes(file).unwrap();
        assert_eq!((doc.objects.len(), doc.effects.len()), (37, 9));
        assert_eq!(doc.unknown, Arc::default());
        let bytes = to_bytes(&doc).unwrap();
        let (old, new) = (entries(file).unwrap(), entries(&bytes).unwrap());
        let json = |e: &HashMap<String, &[u8]>| -> Value {
            serde_json::from_slice(e["doc.json"]).unwrap()
        };
        let (old_doc, new_doc) = (json(&old), json(&new));
        assert!(holds(&new_doc, &old_doc), "{old_doc:#}\n{new_doc:#}");
        for image in ["base.png", "img/14.png"] {
            assert_eq!(decode(old[image]).unwrap(), decode(new[image]).unwrap());
        }
    }

    #[test]
    fn rejects_garbage() {
        assert!(matches!(
            from_bytes(b"NOTPEEKTxxxxxxxx"),
            Err(IoError::BadMagic)
        ));
        assert!(from_bytes(b"PEEK").is_err());
    }
}
