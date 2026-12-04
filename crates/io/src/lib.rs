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
use peekture_doc::{Document, ObjectKind};
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::sync::Arc;

const MAGIC: &[u8; 8] = b"PEEKTURE";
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
    #[error("unsupported Peekture file version {0}")]
    Version(u32),
    #[error("missing entry {0}")]
    Missing(String),
    #[error("unsupported export format: {0}")]
    Format(String),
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

/// Decode an image (format from its bytes) within [`MAX_DECODE`].
pub fn decode(bytes: &[u8]) -> Result<RgbaImage> {
    let mut r = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    r.limits(limits());
    Ok(r.decode()?.to_rgba8())
}

/// Decode an image file (format from its contents) within [`MAX_DECODE`].
pub fn decode_file(path: &Path) -> Result<RgbaImage> {
    let mut r = image::ImageReader::open(path)?.with_guessed_format()?;
    r.limits(limits());
    Ok(r.decode()?.to_rgba8())
}

fn png_bytes(img: &RgbaImage) -> Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// Serialize a document to `.peekture` bytes.
pub fn to_bytes(doc: &Document) -> Result<Vec<u8>> {
    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("doc.json".into(), serde_json::to_vec_pretty(doc)?),
        ("base.png".into(), png_bytes(&doc.base)?),
    ];
    for o in &doc.objects {
        if let ObjectKind::Image { pixels, .. } = &o.kind {
            entries.push((format!("img/{}.png", o.id), png_bytes(pixels)?));
        }
    }
    let mut out = Vec::new();
    out.write_all(MAGIC)?;
    out.write_all(&VERSION.to_le_bytes())?;
    out.write_all(&(entries.len() as u32).to_le_bytes())?;
    for (name, data) in entries {
        out.write_all(&(name.len() as u32).to_le_bytes())?;
        out.write_all(name.as_bytes())?;
        out.write_all(&(data.len() as u64).to_le_bytes())?;
        out.write_all(&data)?;
    }
    Ok(out)
}

/// Parse `.peekture` bytes.
pub fn from_bytes(bytes: &[u8]) -> Result<Document> {
    let mut r = Cursor::new(bytes);
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err(IoError::BadMagic);
    }
    let mut u32b = [0u8; 4];
    let mut u64b = [0u8; 8];
    r.read_exact(&mut u32b)?;
    let version = u32::from_le_bytes(u32b);
    if version > VERSION {
        return Err(IoError::Version(version));
    }
    r.read_exact(&mut u32b)?;
    let count = u32::from_le_bytes(u32b);
    let mut entries = std::collections::HashMap::new();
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
        if len > bytes.len() {
            return Err(IoError::Io(std::io::ErrorKind::UnexpectedEof.into()));
        }
        let mut data = vec![0u8; len];
        r.read_exact(&mut data)?;
        entries.insert(String::from_utf8_lossy(&name).into_owned(), data);
    }
    let get = |n: &str| entries.get(n).ok_or_else(|| IoError::Missing(n.to_owned()));
    let mut doc: Document = serde_json::from_slice(get("doc.json")?)?;
    doc.base = Arc::new(decode(get("base.png")?)?);
    for o in &mut doc.objects {
        let id = o.id;
        if let ObjectKind::Image { pixels, .. } = &mut o.kind {
            let img = decode(get(&format!("img/{id}.png"))?)?;
            *pixels = Arc::new(img);
        }
    }
    Ok(doc)
}

pub fn save(doc: &Document, path: &Path) -> Result<()> {
    write_atomic(path, &to_bytes(doc)?)
}

/// Write `bytes` to `path` so that a crash or power cut leaves either the old
/// file or the complete new one: write a temporary file next to it, flush it
/// to disk, rename it over `path`, then flush the folder so the rename sticks.
/// On Windows it may wait up to [`HELD_FOR_AT_MOST`] for a file another
/// program holds ([`rename_when_free`]).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| IoError::Io(std::io::ErrorKind::InvalidInput.into()))?;
    let mut tmp_name = name.to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    let written = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        rename_when_free(&tmp, path)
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

/// How long [`rename_when_free`] waits for a file another program holds.
const HELD_FOR_AT_MOST: std::time::Duration = std::time::Duration::from_millis(1500);

/// Rename `from` over `to`, waiting a little while another program holds
/// `to`. On Windows a sync client (OneDrive, Dropbox), a virus scanner or
/// the search indexer opens a file it has just seen change without letting
/// it be replaced, for a moment; renaming over it then fails with access
/// denied or a sharing violation, and saving failed
/// (`a_file_held_for_a_moment_is_still_saved`).
fn rename_when_free(from: &Path, to: &Path) -> std::io::Result<()> {
    // `std::fs::rename` already replaces with POSIX semantics where Windows
    // has them; that does not help against a holder that did not share
    // delete, so waiting is the way.
    let start = std::time::Instant::now();
    let mut pause = std::time::Duration::from_millis(10);
    loop {
        match std::fs::rename(from, to) {
            Err(e)
                if held_by_another(&e) && !never_free(to) && start.elapsed() < HELD_FOR_AT_MOST =>
            {
                std::thread::sleep(pause);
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
    from_bytes(&std::fs::read(path)?)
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

/// Flatten with effects and write a raster image; format from the extension.
pub fn export(doc: &Document, path: &Path) -> Result<()> {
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
        assert!(err.to_lowercase().contains("limit"), "{err}");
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
        // Shared for reading only, as a sync client opens it.
        let hold = || {
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&path)
                .unwrap()
        };
        let held = hold();
        let holder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        let start = Instant::now();
        write_atomic(&path, b"new").unwrap();
        assert!(start.elapsed() >= Duration::from_millis(250), "never held?");
        holder.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(!dir.join("a.png.tmp").exists());

        let held = hold();
        assert!(write_atomic(&path, b"newer").is_err());
        drop(held);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(!dir.join("a.png.tmp").exists());

        // A read-only file or a folder never frees up: the error comes at once.
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&path, perms.clone()).unwrap();
        std::fs::create_dir_all(dir.join("folder.png")).unwrap();
        for target in [path.clone(), dir.join("folder.png")] {
            let start = Instant::now();
            assert!(write_atomic(&target, b"x").is_err());
            assert!(
                start.elapsed() < Duration::from_millis(500),
                "{target:?} waited"
            );
        }
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&path, perms).unwrap();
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
        assert!(!dir.join("a.png.tmp").exists());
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

    #[test]
    fn rejects_garbage() {
        assert!(matches!(
            from_bytes(b"NOTPEEKTxxxxxxxx"),
            Err(IoError::BadMagic)
        ));
        assert!(from_bytes(b"PEEK").is_err());
    }
}
