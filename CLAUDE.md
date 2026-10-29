# SnapCraft — notes for agents

Clean-room alternative to the reference app in pure Rust: a workspace of
`snapcraft-*` crates, engine first, thin egui UI.

## Rules
- Clean-room: never copy the reference vendor's code, icons, images or text. Icons are
  drawn in `crates/ui-egui/src/icons.rs`; the app icon is procedural.
  Every asset file (image, font, model) gets a row in `ATTRIBUTION.md`
  (`cargo xtask assets`, part of `ci`, checks it).
- Layering: `geom → doc → render → engine → io/library → ui-egui → apps`.
  `doc` is pure data; nothing below `ui-egui` depends on egui. Enforced by
  `cargo xtask layers`; register a new crate in `xtask/src/layers.rs`.
- Never crash: non-test code does not `unwrap`/`expect`/`panic!`/`unreachable!`
  (clippy denies them; tests are exempt). Return an error or handle the `None`.
  A provably infallible call may carry `#[allow(clippy::expect_used)]` with the
  reason in the `expect` message.
- `unsafe` is forbidden workspace-wide, except `crates/capture` (Win32 FFI only,
  each call with a `// SAFETY:` comment).
- **Everything is a command.** A user-visible action (menu item, shortcut, toolbar
  button) is a command: document commands in `crates/engine/src/commands.rs`
  (`CommandSpec`: id, label, menu, keys, params doc, `enabled`, JSON `run`), app
  commands in `crates/ui-egui/src/app/commands.rs`. Menus use `menu_command`, shortcuts
  come from the `keys` field. `run` never opens a native dialog (file names are
  parameters); `invoke` opens the command's dialog. Params are hostile: check them,
  return `CommandError`, add a case to `hostile_params_are_errors`.
  A panic inside a command is caught (`guarded` in `commands.rs`, `run_as`), reported
  and, for document commands, the document and history are restored; it is still a
  bug. `no_command_panics_on_junk`, `crates/io/tests/fuzz_commands.rs` (random
  sequences: save/reload, render, undo/redo) and `every_command_survives_junk` must
  stay green: extend their parameter generators when a command gains a parameter.
  UI code is guarded too: `Editor::guarded_ui` (canvas, side panel) and
  `SnapCraftApp::guarded` (menus, toolbar, tray, status bar, dialogs, Library);
  new top-level UI goes inside one of them.
- Files are written with `snapcraft_io::write_atomic` (temporary file, flush, rename,
  folder flush), never `std::fs::write` over a user file. Unsaved captures are copied to
  `<data>/recovery/` every 20 s (`recovery.rs`); File ▸ Recover… reopens them after a crash.
- Every document mutation in the UI goes through `Editor::edit` / `Editor::commit`
  so it lands in undo history. History is snapshot-based (`Document` clones are
  cheap: pixels are `Arc`ed).
- The same renderer (`snapcraft_render::render`) draws the canvas and exports —
  keep it WYSIWYG.

## Build on this machine
Windows, GNU toolchain, no admin. Put the portable mingw-w64 first on PATH:
`export PATH="$HOME/tools/mingw64/bin:$HOME/.cargo/bin:$PATH"` (Git Bash).

## Checks
`cargo xtask ci` (fmt, clippy with warnings as errors, layers, assets, deny, machete, tests).
There is no CI server; enable the local gate once per clone with `git config core.hooksPath .githooks`.
Indexing (`v[i]`, `&s[a..b]`) is denied outside tests like `unwrap`: use `get`/`get_mut`, iterators,
`zip`, slice patterns, or `as_chunks::<4>()` for pixels (constant indices into arrays are fine).
`cargo machete` (skipped when not installed) flags dependencies a crate does not use.
`cargo xtask coverage` writes a test-coverage report to `target/llvm-cov/html/` (needs cargo-llvm-cov
and `rustup component add llvm-tools-preview`; slow, not part of `ci`).
`cargo deny check` (config `deny.toml`; install with `cargo install --locked cargo-deny`,
skipped with a warning when missing) fails on RustSec advisories, yanked crates, licences
outside the allow-list and non-crates.io sources. Fix an advisory with `cargo update -p <crate>`;
a new licence goes in `exceptions` for that one crate, with the reason.
Docs: `ROADMAP.md`, `docs/gaps.md` (update when a gap closes or appears), `docs/ui-parity.md`;
`docs/commands.md` is generated (`cargo xtask parity`, checked by a test).
Widgets: use `theme::checkbox`/`radio`/`radio_value`/`toggle_switch`, not egui's (clippy denies them).
Tests never open native windows: call `disable_native_ui()` on the app.
Visual check of the renderer: `cargo run -p snapcraft-cli -- demo -o target/check/demo.png`.
Visual check of the UI (offscreen, no window): `cargo run -p snapcraft-ui --example snapshot --
--out target/check/ui.png` with `--theme`, `--scale`, `--tool`, `--click-label`, `--right-click X,Y`
and `--rects TEXT` (measured widget rectangles); options are listed at the top of
`crates/ui-egui/examples/snapshot.rs`. Look at the PNG before reporting a UI change as done,
at 100 % and 150 % scale.
Drive the real app: put an empty `portable.txt` next to `target/debug/snapcraft.exe` (keeps
your real Library out of it; remove it and `target/debug/data` afterwards), start
`snapcraft --control 0 --control-root <dir>`, then `snapcraft-cli control METHOD [JSON]`
(`ui.inspect`, `app.execute`, `ui.screenshot`, `ui.click`, `ui.key`, `ui.type`).
A helper that reads, writes, renames or deletes a file calls `guard_path` first; one that
opens a native dialog checks `native_dialog_allowed` (both in `app/commands.rs`).
