//! The keys the canvas acts on, read once per frame.
//!
//! While something is over the editor (a dialog, Grab Text, a menu, a
//! context menu, an open combo box or a status-bar popover) the canvas gets no
//! keys at all: Delete under the About window must not delete the selected
//! arrow, and the Escape that closes a menu must not also drop the selection.
//! Whether the editor is covered is decided by the app at the start of the
//! frame ([`super::Editor::covered`]), before the menus and popovers draw and
//! close on this frame's Escape.
//!
//! `canvas.rs` reads keys only through [`CanvasKeys`];
//! `tests::the_canvas_reads_keys_only_through_canvas_keys` enforces it.

use egui::{Context, Key, Modifiers};

/// This frame's key presses for the canvas; empty while the editor is covered.
#[derive(Default)]
pub struct CanvasKeys {
    /// Keys pressed this frame, in order.
    pub pressed: Vec<Key>,
    pub mods: Modifiers,
    /// Space is held (Space+drag pans).
    pub space_down: bool,
}

impl CanvasKeys {
    /// Read this frame's keys, or none when `covered`.
    pub fn read(ctx: &Context, covered: bool) -> Self {
        if covered {
            return Self::default();
        }
        ctx.input(|i| Self {
            pressed: i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key, pressed: true, ..
                    } => Some(*key),
                    _ => None,
                })
                .collect(),
            mods: i.modifiers,
            space_down: i.key_down(Key::Space),
        })
    }

    pub fn pressed(&self, key: Key) -> bool {
        self.pressed.contains(&key)
    }
}

#[cfg(test)]
mod tests {
    /// Raw key reads that would bypass the gate.
    const RAW_KEY_READS: &[&str] = &[
        "key_pressed(",
        "key_down(",
        "key_released(",
        "consume_key(",
        "consume_shortcut(",
        "Event::Key",
        "i.keys_down",
    ];

    /// Functions in `canvas.rs` that may read keys directly, and why.
    const EXEMPT: &[(&str, &str)] = &[(
        "eyedropper",
        "Esc cancels a waiting eyedropper before the dialog that started it sees the key",
    )];

    #[test]
    fn the_canvas_reads_keys_only_through_canvas_keys() {
        // Read at run time: `include_str!` would make the source an "asset"
        // for `cargo xtask assets`.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/editor/canvas.rs");
        let src = std::fs::read_to_string(&path).unwrap();
        // Production code only: the unit tests at the end may do anything.
        let code = src.split("#[cfg(test)]").next().unwrap_or(&src);
        let mut current_fn = "";
        let mut used = vec![false; EXEMPT.len()];
        let mut offenders = Vec::new();
        for (n, line) in code.lines().enumerate() {
            let t = line.trim_start();
            if let Some(rest) = t.strip_prefix("pub fn ").or_else(|| t.strip_prefix("fn "))
                && line.len() == t.len()
            {
                current_fn = rest.split(['(', '<']).next().unwrap_or("");
            }
            if t.starts_with("//") || !RAW_KEY_READS.iter().any(|r| line.contains(r)) {
                continue;
            }
            match EXEMPT.iter().position(|(f, _)| *f == current_fn) {
                Some(i) => used[i] = true,
                None => offenders.push(format!("canvas.rs:{} in fn {current_fn}: {t}", n + 1)),
            }
        }
        assert!(
            offenders.is_empty(),
            "read keys through CanvasKeys (canvas_keys.rs), which has none while a dialog, \
             menu or popup is over the editor:\n{}",
            offenders.join("\n")
        );
        for ((f, _), u) in EXEMPT.iter().zip(used) {
            assert!(
                u,
                "EXEMPT lists fn {f}, which no longer reads keys: remove the entry"
            );
        }
    }
}
