# SnapCraft — notes for agents

Clean-room alternative to the reference app in pure Rust: a workspace of
`snapcraft-*` crates, engine first, thin egui UI.

## Rules
- Clean-room: never copy the reference vendor's code, icons, images or text. Icons are
  drawn in `crates/ui-egui/src/icons.rs`; the app icon is procedural.
- Layering: `geom → doc → render → engine → io/library → ui-egui → apps`.
  `doc` is pure data; nothing below `ui-egui` depends on egui. Enforced by
  `cargo xtask layers`; register a new crate in `xtask/src/layers.rs`.
- Never crash: non-test code does not `unwrap`/`expect`/`panic!`/`unreachable!`
  (clippy denies them; tests are exempt). Return an error or handle the `None`.
  A provably infallible call may carry `#[allow(clippy::expect_used)]` with the
  reason in the `expect` message.
- `unsafe` is forbidden workspace-wide, except `crates/capture` (Win32 FFI only,
  each call with a `// SAFETY:` comment).
- Every document mutation in the UI goes through `Editor::edit` / `Editor::commit`
  so it lands in undo history. History is snapshot-based (`Document` clones are
  cheap: pixels are `Arc`ed).
- The same renderer (`snapcraft_render::render`) draws the canvas and exports —
  keep it WYSIWYG.

## Build on this machine
Windows, GNU toolchain, no admin. Put the portable mingw-w64 first on PATH:
`export PATH="$HOME/tools/mingw64/bin:$HOME/.cargo/bin:$PATH"` (Git Bash).

## Checks
`cargo xtask ci` (fmt, clippy, layers, tests). There is no CI server; enable the
local gate once per clone with `git config core.hooksPath .githooks`.
Visual check of the renderer: `cargo run -p snapcraft-cli -- demo -o target/check/demo.png`.
Visual check of the UI (offscreen, no window): `cargo run -p snapcraft-ui --example snapshot --
--out target/check/ui.png` with `--theme`, `--scale`, `--tool`, `--click-label`, `--right-click X,Y`
and `--rects TEXT` (measured widget rectangles); options are listed at the top of
`crates/ui-egui/examples/snapshot.rs`. Look at the PNG before reporting a UI change as done,
at 100 % and 150 % scale.
