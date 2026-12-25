//! The system clipboard, and telling whether it still holds what Peekture
//! copied last.
//!
//! Copied objects, and a copied capture with its objects, stay in the Editor
//! (`Editor::clipboard_objects`, `Editor::clipboard_whole`): other programs
//! get a flat picture at most, as the objects hold what a blur covers.

use peekture_doc::RgbaImage;

/// The system clipboard; one in memory once native windows are off, so that
/// tests leave the user's alone.
#[derive(Default)]
pub(super) struct Clipboard {
    memory: Option<Memory>,
}

#[derive(Default)]
struct Memory {
    image: Option<RgbaImage>,
    changes: u32,
}

impl Clipboard {
    pub fn keep_in_memory(&mut self) {
        self.memory.get_or_insert_default();
    }

    /// The image on it, whoever put it there.
    pub fn image(&self) -> Option<RgbaImage> {
        if let Some(m) = &self.memory {
            return m.image.clone();
        }
        let img = arboard::Clipboard::new().ok()?.get_image().ok()?;
        RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.into_owned())
    }

    pub fn set_image(&mut self, img: &RgbaImage) -> Result<(), String> {
        if let Some(m) = &mut self.memory {
            m.image = Some(img.clone());
            m.changes += 1;
            return Ok(());
        }
        arboard::Clipboard::new()
            .and_then(|mut c| {
                c.set_image(arboard::ImageData {
                    width: img.width() as usize,
                    height: img.height() as usize,
                    bytes: std::borrow::Cow::Borrowed(img.as_raw()),
                })
            })
            .map_err(|e| e.to_string())
    }

    /// Another program copies text.
    #[cfg(test)]
    pub fn hold_text(&mut self) {
        let m = self.memory.get_or_insert_default();
        m.image = None;
        m.changes += 1;
    }

    /// A number that changes with every change of the clipboard, where the
    /// system has one (Windows).
    pub fn changes(&self) -> Option<u32> {
        if let Some(m) = &self.memory {
            return Some(m.changes);
        }
        #[cfg(windows)]
        {
            clipboard_win::seq_num().map(Into::into)
        }
        #[cfg(not(windows))]
        {
            None
        }
    }
}

/// The clipboard as Peekture's last copy left it.
pub(super) struct Copied {
    changes: Option<u32>,
    /// The picture the copy put on it for other programs.
    picture: Option<u64>,
}

impl Copied {
    pub fn now(clipboard: &Clipboard, picture: Option<&RgbaImage>) -> Self {
        Self {
            changes: clipboard.changes(),
            picture: picture.map(fingerprint),
        }
    }

    /// What is on the clipboard since this copy. One that changed but holds
    /// the same picture (a clipboard manager put it back) still holds the copy.
    pub fn since(&self, clipboard: &Clipboard) -> Holds {
        match (self.changes, clipboard.changes()) {
            (Some(then), Some(now)) if then == now => return Holds::Copy,
            (Some(_), Some(_)) => {}
            // Not to be told: an image there may be older than copied objects.
            _ if self.picture.is_none() => return Holds::Copy,
            _ => {}
        }
        match clipboard.image() {
            Some(img) if self.picture == Some(fingerprint(&img)) => Holds::Copy,
            Some(img) => Holds::Image(img),
            None => Holds::NoImage,
        }
    }
}

/// What a paste takes from the clipboard.
pub(super) enum Holds {
    /// What Peekture copied last.
    Copy,
    /// An image of another program.
    Image(RgbaImage),
    /// Nothing, or something else: text, files.
    NoImage,
}

/// A number for the size and every pixel of `img`.
fn fingerprint(img: &RgbaImage) -> u64 {
    const MIX: u64 = 0x9E37_79B9_7F4A_7C15;
    let (words, rest) = img.as_raw().as_chunks::<8>();
    let size = u64::from(img.width()) << 32 | u64::from(img.height());
    let mix = |h: u64, w: u64| (h ^ w).wrapping_mul(MIX).rotate_left(29);
    let h = words
        .iter()
        .fold(size, |h, w| mix(h, u64::from_le_bytes(*w)));
    rest.iter().fold(h, |h, b| mix(h, u64::from(*b)))
}
