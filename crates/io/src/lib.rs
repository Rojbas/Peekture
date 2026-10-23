//! File formats.
//!
//! `.snapcraft` is SnapCraft's editable capture format: a tiny chunked
//! container holding `doc.json` (objects, effects, metadata), `base.png`
//! (the capture pixels) and one `img/<id>.png` per floating image object.
//!
//! ```text
//! "SNAPCRFT" u32le(version) u32le(count) { u32le(name_len) name u64le(len) bytes }*
//! ```

use image::{ImageFormat, RgbaImage};
use snapcraft_doc::{Document, ObjectKind};
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::sync::Arc;

const MAGIC: &[u8; 8] = b"SNAPCRFT";
const VERSION: u32 = 1;
pub const EXTENSION: &str = "snapcraft";

#[derive(Debug, thiserror::Error)]
pub enum IoError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
    #[error("invalid document: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not a SnapCraft file")]
    BadMagic,
    #[error("unsupported SnapCraft file version {0}")]
    Version(u32),
    #[error("missing entry {0}")]
    Missing(String),
    #[error("unsupported export format: {0}")]
    Format(String),
}

pub type Result<T> = std::result::Result<T, IoError>;

fn png_bytes(img: &RgbaImage) -> Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// Serialize a document to `.snapcraft` bytes.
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

/// Parse `.snapcraft` bytes.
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
    doc.base = Arc::new(image::load_from_memory(get("base.png")?)?.to_rgba8());
    for o in &mut doc.objects {
        let id = o.id;
        if let ObjectKind::Image { pixels, .. } = &mut o.kind {
            let img = image::load_from_memory(get(&format!("img/{id}.png"))?)?.to_rgba8();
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
        std::fs::rename(&tmp, path)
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

/// Open any supported file: `.snapcraft` documents or raster images.
pub fn open(path: &Path) -> Result<Document> {
    if is_snapcraft(path) {
        return load(path);
    }
    let img = image::open(path)?.to_rgba8();
    let mut doc = Document::new(img);
    doc.meta.source = path.file_name().map(|n| n.to_string_lossy().into_owned());
    Ok(doc)
}

pub fn is_snapcraft(path: &Path) -> bool {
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
    "snapcraft",
    "png",
    "jpg",
    "jpeg",
    "gif",
    "bmp",
    "webp",
    "tif",
    "tiff",
    "ico",
];

/// Flatten with effects and write a raster image; format from the extension.
pub fn export(doc: &Document, path: &Path) -> Result<()> {
    let img = snapcraft_render::render(doc, &Default::default()).image;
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
    use snapcraft_doc::{Effect, Pt, Rect, Style};

    #[test]
    fn atomic_writes_replace_the_file_and_leave_no_temporary() {
        let dir = std::env::temp_dir().join(format!("snapcraft-atomic-{}", std::process::id()));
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
            from_bytes(b"NOTSNAPCxxxxxxxx"),
            Err(IoError::BadMagic)
        ));
        assert!(from_bytes(b"SNAP").is_err());
    }
}
