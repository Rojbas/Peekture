//! The capture inbox, `<data>/inbox/`: where a finished capture waits for the
//! Editor. The capture flow puts each capture there ([`Inbox::put`]); the
//! Editor takes them out oldest first ([`Inbox::pending`]), adds them to the
//! Library, then deletes them ([`Pending::remove`]). So the Library has one
//! writer, the Editor, even once capturing runs in its own program, and a
//! capture survives an Editor that is closed or crashes before taking it:
//! the next Editor start picks it up.
//!
//! A capture is two files with one stem: `<stem>.json` ([`Meta`]), written
//! first, then `<stem>.png`. Both are written with `write_atomic`, so each is
//! either absent or complete, and the PNG's arrival is what makes a capture
//! visible. Stems sort by time.
//!
//! The files are input like any other: the sidecar is size-capped, a missing
//! or broken one means default options, and the image is decoded within the
//! same memory bound as any opened file (`peekture_io::decode_file`): long
//! scrolling captures pass, a crafted header claiming any size does not. A
//! PNG that cannot be read is set aside (`.png.unreadable`) so it is neither
//! retried forever nor deleted.

use crate::settings::ShareTarget;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Longest sidecar read.
const MAX_META: u64 = 64 * 1024;
/// A sidecar without its image this old is debris from a crash between the
/// two writes.
const ORPHAN_AGE: Duration = Duration::from_secs(60);

/// What the capture flow asked for, besides the pixels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    /// The captured window or program, when known.
    pub source: Option<String>,
    /// Bring the Editor to the front with the capture.
    pub preview_in_editor: bool,
    pub share: ShareTarget,
    /// Grab Text: the Editor opens the image and shows the text recognised
    /// in it.
    pub grab_text: bool,
}

impl Default for Meta {
    fn default() -> Self {
        Self {
            source: None,
            preview_in_editor: true,
            share: ShareTarget::None,
            grab_text: false,
        }
    }
}

impl Meta {
    /// What a finished capture with these options asks of the Editor.
    pub fn of(options: &crate::settings::CaptureOptions, source: Option<String>) -> Self {
        Self {
            source,
            preview_in_editor: options.preview_in_editor,
            share: options.share,
            grab_text: options.mode == crate::settings::CaptureMode::GrabText,
        }
    }

    /// The capture should bring the Editor up (start it if needed): to show
    /// it, export it, or show its text.
    pub fn wants_editor(&self) -> bool {
        self.preview_in_editor || self.share == ShareTarget::File || self.grab_text
    }

    /// The image itself goes to the clipboard when asked: not for Grab
    /// Text, whose text is what is copied.
    pub fn copies_image(&self, options: &crate::settings::CaptureOptions) -> bool {
        !self.grab_text && (options.copy_to_clipboard || self.share == ShareTarget::Clipboard)
    }
}

pub struct Inbox {
    dir: PathBuf,
}

/// A capture waiting in the inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    png: PathBuf,
    meta: PathBuf,
}

impl Inbox {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Store a capture; returns its image file.
    pub fn put(&self, image: &RgbaImage, meta: &Meta) -> std::io::Result<PathBuf> {
        static N: AtomicU32 = AtomicU32::new(0);
        std::fs::create_dir_all(&self.dir)?;
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let n = N.fetch_add(1, Ordering::SeqCst);
        let stem = format!("{millis:016}-{}-{n:04}", std::process::id());
        let json = serde_json::to_vec(meta).map_err(std::io::Error::other)?;
        let meta_path = self.dir.join(format!("{stem}.json"));
        peekture_io::write_atomic(&meta_path, &json).map_err(std::io::Error::other)?;
        let png = self.dir.join(format!("{stem}.png"));
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .map_err(std::io::Error::other)?;
        if let Err(e) = peekture_io::write_atomic(&png, &bytes) {
            std::fs::remove_file(&meta_path).ok();
            return Err(std::io::Error::other(e));
        }
        Ok(png)
    }

    /// The waiting captures, oldest first. Also clears sidecars left without
    /// an image by a crash.
    pub fn pending(&self) -> Vec<Pending> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for path in entries.flatten().map(|e| e.path()) {
            let ext = path.extension().and_then(|e| e.to_str());
            if ext == Some("png") {
                out.push(Pending {
                    meta: path.with_extension("json"),
                    png: path,
                });
            } else if ext == Some("json") && !path.with_extension("png").exists() {
                let old = std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > ORPHAN_AGE);
                if old {
                    std::fs::remove_file(&path).ok();
                }
            }
        }
        out.sort_by(|a, b| a.png.cmp(&b.png));
        out
    }
}

impl Pending {
    pub fn image_path(&self) -> &Path {
        &self.png
    }

    /// The capture and its options (defaults when the sidecar is missing or
    /// broken).
    pub fn read(&self) -> Result<(RgbaImage, Meta), String> {
        let meta = read_meta(&self.meta).unwrap_or_default();
        let image = peekture_io::decode_file(&self.png).map_err(|e| e.to_string())?;
        Ok((image, meta))
    }

    /// The Editor has the capture: delete both files.
    pub fn remove(&self) {
        std::fs::remove_file(&self.png).ok();
        std::fs::remove_file(&self.meta).ok();
    }

    /// The image cannot be read, or it was opened and is in no other file: keep
    /// it for the user under another name so it is not opened again, and drop
    /// the sidecar.
    pub fn set_aside(&self) {
        let mut name = self.png.clone().into_os_string();
        name.push(".unreadable");
        std::fs::rename(&self.png, PathBuf::from(name)).ok();
        std::fs::remove_file(&self.meta).ok();
    }
}

fn read_meta(path: &Path) -> Option<Meta> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_META + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_META {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("peekture-inbox-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn img(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, image::Rgba([1, 2, 3, 255]))
    }

    #[test]
    fn captures_come_out_oldest_first_with_their_options() {
        let dir = temp("order");
        let inbox = Inbox::new(&dir);
        assert!(
            inbox.pending().is_empty(),
            "a missing folder is an empty inbox"
        );
        let quiet = Meta {
            source: Some("Notepad".into()),
            preview_in_editor: false,
            share: ShareTarget::File,
            grab_text: false,
        };
        inbox.put(&img(3, 2), &Meta::default()).unwrap();
        inbox.put(&img(5, 4), &quiet).unwrap();
        let p = inbox.pending();
        assert_eq!(p.len(), 2);
        let (a, ma) = p[0].read().unwrap();
        let (b, mb) = p[1].read().unwrap();
        assert_eq!((a.dimensions(), ma), ((3, 2), Meta::default()));
        assert_eq!((b.dimensions(), mb), ((5, 4), quiet));
        assert_eq!(b.get_pixel(4, 3), &image::Rgba([1, 2, 3, 255]));
        p[0].remove();
        assert_eq!(inbox.pending(), vec![p[1].clone()]);
        p[1].remove();
        assert!(inbox.pending().is_empty());
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "nothing left behind"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn broken_files_neither_crash_nor_vanish() {
        let dir = temp("broken");
        let inbox = Inbox::new(&dir);
        let png = inbox.put(&img(2, 2), &Meta::default()).unwrap();
        // A broken or oversized sidecar means default options.
        std::fs::write(png.with_extension("json"), "{not json").unwrap();
        assert_eq!(inbox.pending()[0].read().unwrap().1, Meta::default());
        std::fs::write(
            png.with_extension("json"),
            vec![b' '; MAX_META as usize + 10],
        )
        .unwrap();
        assert_eq!(inbox.pending()[0].read().unwrap().1, Meta::default());
        std::fs::remove_file(png.with_extension("json")).unwrap();
        assert_eq!(inbox.pending()[0].read().unwrap().1, Meta::default());
        // A PNG that is not one is set aside, not deleted.
        std::fs::write(&png, b"not a png").unwrap();
        let p = inbox.pending();
        assert!(p[0].read().is_err());
        p[0].set_aside();
        assert!(inbox.pending().is_empty());
        let mut kept = png.into_os_string();
        kept.push(".unreadable");
        assert!(PathBuf::from(kept).exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn grab_text_captures_are_marked_and_bring_the_editor_up() {
        use crate::settings::{CaptureMode, CaptureOptions};
        let quiet = CaptureOptions {
            mode: CaptureMode::GrabText,
            preview_in_editor: false,
            copy_to_clipboard: true,
            ..CaptureOptions::default()
        };
        let m = Meta::of(&quiet, None);
        assert!(m.grab_text);
        assert!(m.wants_editor(), "the text shows in the Editor");
        assert!(!m.copies_image(&quiet), "the text is copied, not the image");
        let region = CaptureOptions {
            mode: CaptureMode::Region,
            ..quiet
        };
        let m = Meta::of(&region, None);
        assert!(!m.grab_text && !m.wants_editor() && m.copies_image(&region));

        // Through the inbox, and from a sidecar written before the flag.
        let dir = temp("grab");
        let inbox = Inbox::new(&dir);
        let png = inbox.put(&img(2, 2), &Meta::of(&quiet, None)).unwrap();
        assert!(inbox.pending()[0].read().unwrap().1.grab_text);
        std::fs::write(
            png.with_extension("json"),
            r#"{"source":null,"preview_in_editor":true,"share":"None"}"#,
        )
        .unwrap();
        assert!(!inbox.pending()[0].read().unwrap().1.grab_text);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn long_scrolling_captures_come_through() {
        let dir = temp("long");
        let inbox = Inbox::new(&dir);
        inbox.put(&img(2, 60_000), &Meta::default()).unwrap();
        let (image, _) = inbox.pending()[0].read().unwrap();
        assert_eq!(image.dimensions(), (2, 60_000));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn fresh_lone_sidecars_wait_for_their_image() {
        let dir = temp("lone");
        std::fs::create_dir_all(&dir).unwrap();
        let lone = dir.join("1-1-1.json");
        std::fs::write(&lone, "{}").unwrap();
        assert!(Inbox::new(&dir).pending().is_empty());
        assert!(lone.exists(), "its image may still be on the way");
        std::fs::remove_dir_all(&dir).ok();
    }
}
