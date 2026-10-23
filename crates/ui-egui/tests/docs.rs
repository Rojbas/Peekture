// Test code: unwrap and panic are how a test fails.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! `docs/commands.md` is generated from the command catalogue and must match
//! it: `cargo xtask parity` rewrites it.

use snapcraft_ui::catalogue;
use std::fmt::Write as _;
use std::path::Path;

fn render() -> String {
    let mut entries = catalogue();
    entries.sort_by_key(|e| if e.menu.is_empty() { "~" } else { e.menu });
    let mut out = String::from(
        "# Commands\n\n\
         Generated from the command catalogue by `cargo xtask parity`; do not edit.\n\
         Every menu item, shortcut and toolbar button runs one of these (see\n\
         `crates/engine/src/commands.rs` and `crates/ui-egui/src/app/commands.rs`).\n\
         Run them with `snapcraft-cli run` (document commands) or over the control channel.\n\n\
         | Menu | Command | Id | Shortcut | Parameters |\n\
         |---|---|---|---|---|\n",
    );
    for e in entries {
        let menu = if e.menu.is_empty() {
            "(scripts only)"
        } else {
            e.menu
        };
        let label = if e.dialog {
            format!("{} (dialog)", e.label)
        } else {
            e.label.to_owned()
        };
        let keys = e.keys.join(", ");
        let params = e.params.replace('|', "\\|");
        writeln!(
            out,
            "| {menu} | {label} | `{}` | {keys} | `{params}` |",
            e.id
        )
        .unwrap();
    }
    out
}

#[test]
fn commands_md_is_up_to_date() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/commands.md");
    let want = render();
    if std::env::var_os("SNAPCRAFT_UPDATE_DOCS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &want).unwrap();
        return;
    }
    let have = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        have == want,
        "docs/commands.md is out of date: run `cargo xtask parity`"
    );
}
