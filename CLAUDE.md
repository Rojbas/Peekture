# Peekture — notes for agents

Clean-room alternative to the reference app in pure Rust: a workspace of `peekture-*` crates,
engine first, thin egui UI.

## Rules
- Clean-room: never copy the reference vendor's code, icons, images or text. Icons are
  drawn in `crates/ui-common/src/icons.rs`; the app icon is procedural.
  Every asset file (image, font, model) gets a row in `ATTRIBUTION.md`
  (`cargo xtask assets`, part of `ci`, checks it).
- Never name the reference app or its vendor, in any file, path or commit message:
  write "the reference app" / "the reference vendor". `cargo xtask names` (part of
  `ci`) checks every tracked file, and `.githooks/commit-msg` checks each commit message.
- Layering: `geom → doc → render → engine → io/library → ui-common → capture-ui → ui-egui → apps`.
  `doc` is pure data; nothing below `ui-common` depends on egui. `ui-common` is what the
  Editor and the capture flow share; `capture-ui` never writes the Library (only the Editor
  does). Enforced by `cargo xtask layers`; register a new crate in `xtask/src/layers.rs`.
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
  `crates/ui-egui/tests/fuzz_canvas.rs` does the same with mouse and keys on the canvas;
  after a change to a drag run it longer (`PEEKTURE_FUZZ=200`). `fuzz_window.rs` presses
  whatever is in the window: run it longer after a change to panels, menus, dialogs or tabs.
  UI code is guarded too: `Editor::guarded_ui` (canvas, side panel) and
  `PeektureApp::guarded` (menus, toolbar, tray, status bar, dialogs, Library);
  new top-level UI goes inside one of them.
- Files are written with `peekture_io::write_atomic` (temporary file, flush, rename,
  folder flush), never `std::fs::write` over a user file. Unsaved captures are copied to
  `<data>/recovery/` every 20 s (`recovery.rs`); File ▸ Recover… reopens them after a crash.
- Two programs: the Editor (`apps/peekture`) and Peekture Capture (`apps/peekture-capture`,
  tray, hotkeys, Capture Window). One of each per data folder
  (`crates/ui-common/src/instance.rs`): the first holds `<data>/editor.lock` / `capture.lock`;
  a later launch hands its request over `<data>/editor.json` / `capture.json` and exits, or,
  when the running one is from another folder (another build), says so. Nothing may start
  a second one on the same data folder. Captures reach the Editor only through the inbox
  (`inbox.rs`); only the Editor writes the Library. Each program saves only its own
  settings keys (`Settings::save_as`, `Owner`; the Capture program owns `CAPTURE_KEYS`).
  An update (`crates/ui-egui/src/updates/install.rs`) is put in place by a copy of the Editor that holds
  `<data>/update.lock`: meanwhile neither program starts. Only release builds update themselves.
- Every document mutation in the UI goes through `Editor::edit` / `Editor::commit`
  so it lands in undo history. History is snapshot-based (`Document` clones are
  cheap: pixels are `Arc`ed).
- The same renderer (`peekture_render::render`) draws the canvas and exports —
  keep it WYSIWYG.
- Keys go to what is on top. While a dialog, Grab Text, a menu, a context menu, a
  combo box or a status-bar popover covers the editor (`Editor::covered`, decided
  at the start of the frame), the canvas gets no keys and command shortcuts do not
  fire. `editor/canvas.rs` reads keys only through `canvas_keys::CanvasKeys`
  (`the_canvas_reads_keys_only_through_canvas_keys`;
  `keys_under_a_dialog_or_a_menu_leave_the_canvas_alone`).
- Input is hostile beyond command params too (files, control requests): bound
  recursion, use checked or saturating arithmetic on input-derived numbers, and cap
  allocations sized by input (`size_allowed`: `MAX_PIXELS` in total, `MAX_SIDE` a side;
  memory is what is capped, not shape, so long scrolling captures fit).

## Working
- Verify, don't guess: open a definition before using it, and confirm a bug's cause
  in the code before fixing it.
- A bug or crash fix comes with a test that fails without the fix. Prove it once by
  reverting the fix and watching the test fail.
- Guards say why: a check that looks removable says what it prevents and names the
  test that enforces it. Read that before changing it.
- Report only what ran: say what was tested, and what could not be run.
- One behaviour per commit where possible; the subject states the behaviour as it is
  after the change ("Delete under a dialog leaves the canvas alone").

## Build on this machine
Windows, MSVC toolchain, no admin. Run `cargo` as it is (Git Bash; it is on PATH): the
MSVC build finds its compiler and linker itself and needs no mingw. Do not put
`export PATH=…:$PATH` or `$HOME/…` in a command: Claude Code cannot work out such a
command before it runs and asks the user about it every time.

Builds are slow only when cargo builds the ~300 dependencies again; avoid that:
- Build the whole workspace, never `-p <crate>`: `cargo build-all` (every test, program and
  example) and `cargo test-all [-- NAME_FILTER]`. These are the dependency builds the commit
  hook uses. Each `-p` selection turns on other features of shared dependencies (serde, egui,
  windows), so cargo builds them, and everything over them, once more: minutes, not seconds.
  Start programs and examples from `<target>/debug/` (`snapshot.exe`, `peekture-cli.exe`)
  instead of `cargo run -p`.
- One target dir: the hook builds in `$CARGO_TARGET_DIR` (default `target/`). Building in
  `target/alt`? Commit with `CARGO_TARGET_DIR=target/alt git commit …` too.
- A git worktree shares the main checkout's dependency builds with
  `CARGO_BUILD_BUILD_DIR=<main checkout>/<target dir>`; its programs still land in its own
  `target/`. Builds then wait for each other (one lock), instead of a cold build of everything.
  Never for two checkouts that change our crates at the same time (parallel worktrees): our
  crates get the same build hash in both, and cargo judges freshness by file times only, so a
  test run can silently execute a binary built from the other checkout's sources. Give each
  parallel worktree its own `target/` (one cold build each).
  To avoid that cold build of ~300 dependencies, seed the new worktree's `target/` by copying
  the main `target/alt` with timestamps kept (`cp -rp`, literal paths). Our crates then rebuild
  (the fresh checkout's sources are newer) and the dependencies are reused.
- Run builds and tests in the foreground (Bash `timeout` up to 600000 ms), not in the background
  plus waiting: every wake-up costs tokens and shows the user nothing. Agents report to the
  parent one line per finished step.
- Keep shell commands fast: never `find` over large trees (AppData, the home folder, `target/`);
  look in known paths and use Glob or Grep. If a command may take over a minute, say so first
  or run it in the background.
- CI runs once, in the commit hook. Do not run `cargo xtask ci` by hand right before
  `git commit`; run it by hand only when no commit follows.
- Don't change `RUSTFLAGS`, the linker or profiles casually: each change rebuilds everything
  (rust-lld links a test binary in about 4.6 s, against 5.9 s for link.exe; not worth it).

## Checks
`cargo xtask ci` (fmt, clippy with warnings as errors, layers, assets, deny, machete, tests).
Its tests are `cargo xtask test`: `cargo test --workspace` with the test programs run side by
side (about 15 s instead of 45 s), so tests keep their files apart (temporary folders carry the
process id). Doc tests run only when there is one (`cargo test --doc` alone rebuilds the libraries).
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
Visual check of the renderer (after `cargo build-all`):
`target/debug/peekture-cli demo -o target/check/demo.png`.
Visual check of the UI (offscreen, no window): `target/debug/examples/snapshot
--out target/check/ui.png` with `--theme`, `--scale`, `--tool`, `--click-label`, `--right-click X,Y`
and `--rects TEXT` (measured widget rectangles); options are listed at the top of
`crates/ui-egui/examples/snapshot.rs`. Look at the PNG before reporting a UI change as done,
at 100 % and 150 % scale.
Drive the real app: put an empty `portable.txt` next to `target/debug/peekture.exe` (keeps
your real Library out of it, and gives the build its own data folder, so a running
installed Peekture does not take over the launch; remove it and `target/debug/data`
afterwards). Without `portable.txt`, exit any running Peekture first (close the Editor; tray ▸
Exit Peekture Capture): otherwise the launch only shows "already running from …" and the new
build never starts. While a Peekture runs from `target/debug`, cargo cannot replace its exe:
build elsewhere (`--target-dir target/alt`). Start
`peekture --control 0 --control-root <dir>`, then `peekture-cli control METHOD [JSON]`
(`ui.inspect`, `app.execute`, `ui.screenshot`, `ui.click`, `ui.key`, `ui.type`).
A helper that reads, writes, renames or deletes a file calls `guard_path` first; one that
opens a native dialog checks `native_dialog_allowed` (both in `app/commands.rs`).
