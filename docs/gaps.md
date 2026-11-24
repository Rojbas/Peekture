# Gaps

What Peekture still lacks, most valuable first. Hours are rough estimates
for one person who knows the code, including tests and a snapshot check.
Update this list when something lands or a new gap shows up: delete a gap's
row and its details when it is done. Gaps with a **Details** entry below say
where the code is, what goes wrong, the fix and the test; paths and function
names are as of 2026-11-13.

## Known problems

Found in a code review on 2026-11-13 (16–19, reported 2026-10-30, are fixed).

| # | Problem | Hours |
|---|---|---|
| 26 | A hostile `.peekture` file can break ids, allocate without limit, or save a file that never opens again | 5 |
| 27 | Undo history has a step limit but no memory limit; every command deep-clones it | 3 |
| 28 | Log messages are lost in release builds; `crash.log` grows without limit | 2 |
| 29 | Edits that change nothing count as edits; undoing back to the saved state still shows unsaved; unknown parameter keys are ignored | 4 |
| 30 | `write_atomic`: fixed temporary name, no retry when Windows holds the file | 1 |
| 31 | `control.json` (the control token) is not atomic and, in portable mode, may be readable by other users | 1 |
| 32 | Wrong undo label for Remove All Effects; a failed image conversion renders blank without an error | 1 |

## Parity with the reference app

| # | Gap | Hours |
|---|---|---|
| 14 | Callout while typing: the reference app's square frame, handles and text toolbar | 4 |
| 24 | Highlighter: a rectangle by default (as the reference app), a toggle for freehand; default opacity 75 % | 2 |
| 25 | Selection: ellipse, rectangle, polygon and freehand shapes; the hole left behind transparent or auto-filled, set by a slider | 6 |
| 41 | Default arrow Quick Styles as the reference app's (ui-parity row 8b) | 2 |
| 42 | Blue strip with × above Quick Styles hides the panel (ui-parity row 6; confirm first) | 2 |

## Engineering

| # | Gap | Hours |
|---|---|---|
| 33 | `.peekture` format versioning and migrations; keep keys from newer versions | 3 |
| 34 | A `ci` check that UI handlers change the document only through commands | 12 |
| 12 | Kittest tests for canvas drawing (create, move, resize, text editing per tool) | 8 |
| 13 | Fuzz canvas interactions (random drags and keys), not only commands | 4 |
| 35 | Fuzz files and commands in a child process with a timeout | 6 |
| 36 | Test depth: shared test crate, property tests, golden render images, render-cache counters | 16 |
| 37 | Canvas gestures end in document commands, so they can be replayed and fuzzed | 24 |
| 38 | Typed command parameters (serde structs, unknown keys rejected, docs generated) | 8 |
| 39 | The render cache hashes a `Debug` string of every object every frame | 2 |
| 40 | A docs test: ui-parity statuses valid, its open rows listed here, gap numbers unique | 1 |
| 43 | Replace `chrono` (unmaintained, RUSTSEC-2026-0543, ignored in `deny.toml`) with `time` or `jiff` in `library` and `ui-egui` | 3 |

## Milestones

Milestones 2–7 (see [ROADMAP.md](../ROADMAP.md)) are not estimated yet; each is
several days of work. Their menu entries and toolbar buttons are already in place.

## Details

### 26 Hostile `.peekture` files

- **Where.** `crates/io/src/lib.rs`: `load` → `from_bytes`. The container is
  `"PEEKTURE" u32le(version) u32le(count) { u32le(name_len) name u64le(len) bytes }*`
  with entries `doc.json`, `base.png` and `img/<id>.png`. `crates/doc/src/lib.rs`:
  `Document::alloc_id`, and the field `next_id` (`#[serde(default)]`). Plain images go
  through `io::open` → `image::open`.
- **What goes wrong.**
  - `alloc_id` computes `max + 1` over all object ids. A file with an object id of
    `18446744073709551615` panics there in debug builds (the guard catches it) and wraps
    to 0 in release, after which `next_id += 1` hands out ids that are already in use.
    Selection, undo and the `img/<id>.png` lookup then hit the wrong object.
  - Duplicate ids inside a file are accepted as they are.
  - `load` reads the whole file with `std::fs::read`, with no size limit. Entry lengths
    are already capped by the file's size, so the file itself is the only uncapped
    allocation.
  - Done: `base.png`, `img/*.png`, `io::open` and the capture inbox decode through
    `io::decode` / `decode_file`, whose memory bound (`MAX_DECODE`) is sized to the largest
    image commands allow (`engine::commands::MAX_PIXELS`, 400 megapixels; sides up to
    `MAX_SIDE`, 1 000 000 px). An image above `MAX_PIXELS` but within the decoder's headroom
    still opens, and the first command then fails `check_extent`.
  - serde_json writes NaN and ±∞ in an `f32` as `null`, and `null` does not read back
    into an `f32`. Such a save "succeeds" and the file never opens again. Command
    parameters are checked (`check_params`), but UI edits (`Editor::edit` / `commit`)
    and `ops` are not.
- **Fix.**
  - `Document::repair()` at the end of `from_bytes`: renumber duplicate ids, set
    `next_id` past the largest id with `checked_add` (refuse the file if none fits),
    replace non-finite numbers, clamp coordinates to a sane range.
  - `alloc_id` with checked arithmetic.
  - `load` refuses files above a size cap before reading.
  - Refuse, at open, an image above `MAX_PIXELS` (decoded size known from the header).
  - `to_bytes` walks the document and refuses non-finite numbers, naming the field.
- **Test.**
  - One unit test in `io` per case, built by hand-writing a container (`to_bytes` of a
    document, then edit `doc.json`).
  - `corrupt_files_are_errors` in `crates/io/tests/fuzz_commands.rs` corrupts random
    bytes only, which almost never produces these values. Give it a mutator that splices
    `18446744073709551615`, `-1`, `1e39`, `-0`, `null` and a duplicated object into
    `doc.json`.
  - Its filter `size_allowed(d.width(), d.height())` becomes an assertion.

### 27 Undo history without a memory limit

- **Where.**
  - `crates/engine/src/history.rs`: `History { undo: Vec<Entry { label, doc: Document }>, redo, limit }`.
    `Default` is 200 steps, and `push` drops the oldest with `Vec::remove(0)`.
  - `crates/doc/src/lib.rs`: `Document::base_mut` is `Arc::make_mut(&mut self.base)`.
    Callers in `crates/engine/src/ops.rs`: `flood_fill`, `erase_segment`, `lift_selection`.
  - `crates/engine/src/commands.rs`: `guarded()` clones `s.history` before every command,
    read-only ones like `doc.info` included, so it can restore after a panic.
- **What goes wrong.**
  - A `Document` clone shares the base image through its `Arc`, but the first `base_mut`
    after a snapshot copies it. So every eraser stroke, fill or lift keeps a full RGBA
    copy of the base in history: 200 strokes on a 3840 × 2160 capture is
    33 MB × 200 ≈ 6.6 GB.
  - Every command also deep-clones up to 200 documents (object vectors, pen point lists)
    just for the panic guard.
- **Fix.**
  - Keep entries behind `Arc` (`VecDeque<Arc<Entry>>`), so cloning the history copies
    pointers.
  - Add a byte budget (e.g. 1 GB). A document's size is its base plus the pixels of its
    image objects, counting each `Arc` allocation once across all entries (key by
    `Arc::as_ptr`). Evict the oldest entries while over budget, always keeping one step.
  - Optional: a flag on `CommandSpec` for commands that never touch the history, so the
    guard can skip the clone.
- **Test.**
  - 50 pushes of documents, each with its own 1000 × 1000 base, under a 100 MB budget keep
    at most 25 entries, and undo still works.
  - 100 snapshots sharing one base all stay.

### 28 Log messages lost in release builds

- **Where.** `apps/peekture/src/main.rs`:
  - `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`;
  - `env_logger` initialised to stderr in `main`;
  - `install_crash_log` appends panics to `<data>/crash.log` and never trims it.
  
  There are 15 `log::warn!` / `log::error!` calls in `crates/ui-egui`, for example the
  autosave failure in `app.rs`, recovery and the library.
- **What goes wrong.** Release builds have no console, so nothing is recorded, and a
  report like "autosave didn't work" can't be diagnosed. `crash.log` grows forever.
- **Fix.** Log to `<data>/logs/peekture.log`, and to stderr in debug builds:
  - rotate to `.1` and `.2` at a few MB;
  - buffer records logged before the data folder is known;
  - route caught panics (the guards) through the same log;
  - trim or rotate `crash.log` too.
  
  Either write a small `log::Log` implementation in the app crate, or use `tracing` with
  `tracing-appender` (check them with `cargo deny`).
- **Test.** Rotation with a tiny cap in a temporary folder.

### 29 Edits that change nothing

- **Where.**
  - `crates/engine/src/commands.rs`: `Session::edit` always calls `history.push` and sets
    `changed = true`. `move_objects` reads `num(p, "dx")?.unwrap_or(0.0)`.
  - `check_params` checks only numbers and nesting, never key names.
  - `crates/ui-egui/src/editor/mod.rs`: `Editor::run` sets `Tab.dirty = true` when the
    command reports `changed`. `Editor::edit` and `commit` set it unconditionally.
  - Saving clears it (`app.rs`). Undo is the `edit.undo` command, so it sets `dirty` too.
- **What goes wrong.**
  - (a) `object.move {"dX":5}` succeeds, moves by 0, records "Move" and marks the image
    unsaved, so a typo in a script fails silently.
  - (b) Releasing a slider at its start value, or clicking a tile that is already
    selected, records an undo step.
  - (c) Edit, save, undo, redo: the image is back at its saved state but shows "•", and
    closing it asks to save.
- **Fix.**
  - (a) In `execute`, reject top-level keys the command's `params` doc does not name:
    parse the `"key"` names from the doc string, and skip docs that can't be parsed. 38
    is the thorough version.
  - (b) Compare before and after in `Session::edit` and in `Editor::edit` / `commit`, and
    don't record when they are equal. `Document` has no `PartialEq`, because the base is
    an `Arc<RgbaImage>`: add a `same_content` method that compares objects, effects,
    `corner_radius`, `canvas_color` and `meta` with `==`, and the base and image pixels
    with `Arc::ptr_eq`.
  - (c) Give each history entry an id. The tab remembers the id at the top of the undo
    stack when it was saved, and is dirty when the current top differs.
- **Test.**
  - Engine: a no-op edit leaves the history length alone, and an unknown key is an
    error. Add the typo case to `hostile_params_are_errors`.
  - UI: edit, save, undo, redo leaves the tab clean.

### 30 `write_atomic`

- **Where.** `crates/io/src/lib.rs` `write_atomic`:
  1. write `<name>.tmp` next to the target and flush it;
  2. `rename` it over the target;
  3. flush the folder.
  
  On an error it removes the temporary file.
- **What goes wrong.**
  - Two writers of one file share the temporary file: the 20 s recovery copy and a manual
    save, or two app instances. One rename can move the other's half-written bytes, or
    fail.
  - On Windows, `rename` fails with access denied or a sharing violation while an antivirus
    scanner or the search indexer briefly holds the target. A retry a few milliseconds
    later would succeed.
- **Fix.**
  - A unique temporary name (`<name>.<pid>.<n>.tmp`, opened with `create_new`).
  - Retry the rename on `PermissionDenied` and OS errors 5 and 32 with backoff
    (about 5 tries, 10 → 160 ms).
- **Test.** Two threads saving one path 100 times each leave one complete version every
  time. Adapt the existing test that checks no `.tmp` is left behind.

### 31 `control.json`

- **Where.** `apps/peekture/src/control_server.rs`, `start`:
  `std::fs::write(<data>/control.json, {"port","token","pid"})`. Read by
  `peekture-cli control` (`apps/peekture-cli/src/main.rs`) and deleted at exit.
- **What goes wrong.**
  - The token is the only thing standing between another local user and control of the
    app: open and save files within the allowed folders, take screenshots.
  - Installed mode keeps data in the user's profile, which is private by default.
    Portable mode keeps it next to the exe, where other users may be able to read it.
  - The write is not atomic, so the CLI can read half a file.
- **Fix.**
  - Write it with `write_atomic`.
  - On Windows, restrict it to the user and SYSTEM without `unsafe`, e.g. run
    `icacls <file> /inheritance:r /grant:r <user>:F` through `std::process::Command`.
  - The CLI checks the file's ACL before trusting it.
  - Never log the token.
- **Test.** On Windows, after the server starts, `icacls` lists only the user and SYSTEM.

### 32 Small: undo label, blank image

- **(a) The undo label.** In `crates/engine/src/commands.rs`, `remove_effects` calls
  `s.edit("Remove Effects", …)`, but its spec label is "Remove All Effects".
  - Cause: 17 `s.edit("…")` literals repeat the labels by hand.
  - Fix: `execute` stores the running command's label in `Session`, and `edit` uses it.
    Alternatively, a test that checks every command's undo label against its spec.
- **(b) The blank image.** In `crates/render/src/pixels.rs`, `image_to_pixmap` returns a
  1 × 1 pixmap when `IntSize::from_wh` fails, and a blank `w × h` one when
  `Pixmap::from_vec` fails.
  - Effect: the image silently goes missing from the canvas and from exports.
  - Fix: return a `Result`; exports report the error and the canvas logs it.
  - Test: a zero-size image is an error, not blank.

### 33 `.peekture` format versioning

- **Where.** `crates/io/src/lib.rs`: `VERSION = 1` is the container's version, and newer
  ones are refused. `doc.json` is serde of `Document` (`crates/doc/src/lib.rs`), with no
  version of its own. serde ignores unknown keys, so they vanish on the next save.
- **What goes wrong.**
  - The first change to an object's fields breaks old files, or silently changes them.
  - A file saved by a newer Peekture and re-saved by an older one loses the new data.
- **Fix.**
  - Add `"format_version"` to `doc.json`.
  - Add `migrate(&mut serde_json::Value, from)`, which runs `STEPS[i]` (version i+1 →
    i+2) on the raw JSON before deserialising.
  - Add `#[serde(flatten)] extra: serde_json::Map<String, Value>` on `Document` and
    `Object`, so unknown keys survive. Check that it works with the enum tagging.
  - Refuse a newer `format_version` with a clear message.
- **Test.**
  - Commit a small version-1 file (e.g. `crates/io/tests/files/v1.peekture`, written by a
    test helper) and load it in a test. Check `cargo xtask assets` about whether it needs
    an `ATTRIBUTION.md` row.
  - Unknown keys survive load → save.

### 34 UI handlers only through commands

- **Rule.** "Everything is a command" in CLAUDE.md. Today it is enforced by review only.
  The canvas (`editor/canvas.rs`: `on_press` / `on_drag` / `on_release`, with `Drag` in
  `editor/mod.rs`) and the panels change the document through `Editor::edit` / `commit`.
  Those edits are undoable, but scripts and the control channel can't replay them.
- **Direct writes today.**
  - `editor/panels.rs`, the effects section: `t.doc.effects`, `corner_radius` and
    `canvas_color` are assigned while a control is dragged, and `style_edit_before` is
    committed on release.
  - `editor/canvas.rs`, the corner diamond: `t.doc.corner_radius = r` during the drag.
- **Check.** `cargo xtask ui-commands`, standard library only and lexical:
  - In non-test code under `crates/ui-egui/src`, find `if` blocks whose condition calls
    `.clicked()`, `.changed()`, `.dragged()` or `.drag_stopped()`, and `let x = …clicked()`
    locals.
  - Inside them, flag assignments to `…doc.<field>`, `doc.objects` mutations,
    `base_mut()`, and `edit(` / `commit(`. Anything that isn't
    `run` / `invoke` / `run_reporting` counts.
  - Exceptions go in an allowlist of `(file, fn, reason)`. An entry that matches nothing
    is an error, so the list only shrinks.
  - Add it to `ci` and name it in CLAUDE.md.
  - Its limits (helper calls and closures are not followed) go in the module doc.

### 35 Fuzzing in a child process

- **Today.** `crates/io/tests/fuzz_commands.rs` runs in-process:
  - `random_command_sequences_keep_their_invariants`: random commands, save/reload
    equality, undo all, redo all.
  - `corrupt_files_are_errors`: random byte corruption.
  
  A stack overflow, an abort (out of memory) or an endless loop kills or hangs the whole
  `cargo test` run, and leaves no reproducer.
- **Plan.**
  - A new `peekture-cli check FILE`: open, render, run a few commands, save to a
    temporary file, reload, compare.
  - `cargo xtask fuzz [--time S] [--seed N] [--timeout S]`:
    - seeds: generated `.peekture` files and small PNG/JPEG;
    - mutations: flip, insert and delete bytes; splice the extreme tokens from 26 into
      `doc.json`; change entry lengths;
    - run the CLI as a child process with a timeout: death by signal or abort is a crash,
      a timeout is a hang;
    - minimise by removing chunks while it still fails the same way;
    - write each finding to `target/fuzz-out/` with a JSON note.
  - Not part of `ci`: run it before releases. Every finding becomes a regression test.

### 36 Test depth

- **Numbers (2026-11-13).** 201 tests for about 35 000 lines, roughly 6 per 1000. Comparable
  mature Rust apps have 14–18.
  - Thin crates: `geom` 4, `io` 3 + 2 integration, `doc` 10, `render` 13.
  - No property tests and no image goldens. The renderer is only checked for
    "cached = uncached" (`render/src/cache.rs`), never for what it draws.
- **Plan.**
  - A `crates/testkit` crate, dev-dependency only; register it in `xtask/src/layers.rs`.
    It holds:
    - `check_document`: unique ids, `next_id` above every id, finite numbers, within
      `size_allowed`, image objects' pixels matching their rects;
    - the RNG and generators now private to `fuzz_commands.rs`;
    - fixture builders.
  - proptest for `geom` (laws of normalised / union / intersect; `drag_handle` keeps the
    opposite corner) and for `doc` edits.
  - Golden render tests:
    - about 6 scenes (the `peekture-cli demo` document, each effect, text) rendered by
      `peekture_render::render`;
    - compared with committed PNGs by PSNR, max and p99 difference within a tolerance;
    - `PEEKTURE_BLESS=1` rewrites them, and a failure writes the actual image and a
      diff to `target/`;
    - the goldens are our renderer's output: give them `ATTRIBUTION.md` rows under
      `## Generated`, with the test file as generator.
  - Render-cache counters: `RenderCache` counts layers rasterised and base conversions.
    Tests assert that moving an object by whole pixels rasterises 0 layers, and a style
    change rasterises 1.

### 37 Canvas gestures as commands

- **Today.** Gestures in `editor/canvas.rs` (`on_press` → `Drag::Create / Move / Handle /
  Stroke / Erase / BoxMove`, then `on_drag`, `on_release`) change the document live and
  `Editor::commit` a `before` snapshot.
  - Scripts (`peekture-cli run`, control `app.execute`) can't create or move annotations
    the way a user does.
  - The kittests (12) and canvas fuzzing (13) have to synthesise mouse input.
- **Plan.**
  - Keep the live preview. On release, turn the finished gesture into a document command
    with JSON params and run it through `Editor::run` on the `before` document. The undo
    entry and the checks (`check_extent`, params) then come from the command. Examples:
    - `object.add {"kind", "style"}`
    - `object.move {"ids", "dx", "dy"}`
    - `object.setHandle {"id", "handle", "to"}`
    - `image.crop {"rect"}`
    - a pen or eraser stroke with its points
  - Add a control method `ui.pointer {"events": [{"down": [x, y]}, {"move": …}, {"up": …}]}`
    in document coordinates.
  - Builds on 34; makes 12 and 13 simpler.

### 38 Typed command parameters

- **Today.** Every `run` in `crates/engine/src/commands.rs` reads `serde_json::Value` by
  hand (`num`, `target_ids`, …). The `params` field is a free-form doc string
  (`{"ids":[id]=selection}`), shown in `docs/commands.md`.
- **Plan.**
  - Each command gets a params struct:
    `#[derive(Deserialize)] #[serde(deny_unknown_fields)] struct MoveParams { ids: Option<Vec<u64>>, dx: f32, dy: f32 }`.
  - A generic adapter hands `run` the typed struct.
  - The params doc is generated from the struct (`schemars`, or a small trait), so it
    can't drift.
  - serde then rejects wrong types and unknown keys with a message that names the key.
    `check_params` (depth, number size) stays in front.
  - `hostile_params_are_errors` and the fuzz generators keep working.
  - Replaces 29 (a).

### 39 Render-cache hashing

- **Where.** `crates/render/src/cache.rs` `layer_key`: every frame it hashes
  `format!("{k:?}")` of each object's kind and `format!("{:?}", style)`. Image objects are
  hashed by their rect plus the `Arc` pointer.
- **Cost.** One `String` allocation per object per frame, as long as its `Debug` text. A
  pen stroke formats all of its points every frame.
- **Fix.** A hand-written `Hash` for `ObjectKind` and `Style`, with floats hashed by
  `to_bits`. The alternative, a per-object revision bumped on every mutation, is riskier:
  every mutation path has to bump it.
- **Test.** The key tests in `cache.rs`, plus the counters from 36.

### 40 Docs test

- **Today.** `crates/ui-egui/tests/docs.rs` only checks that `docs/commands.md` is
  generated. Meanwhile `docs/ui-parity.md` drifted:
  - three of its `open` rows were missing from this list;
  - one of them (row 11, the shadow grid) had been done since 2026-10-28;
  - its legend named a finished plan (P6).
- **Plan.** A test in `docs.rs`:
  - every status in `ui-parity.md`'s tables comes from a closed set (done, open, check,
    out, M2–M7, optionally with a note in brackets);
  - every `open` row id appears here as "ui-parity row <id>";
  - gap numbers here are unique.

### 41 Default arrow Quick Styles (ui-parity row 8b)

- **Today.** `crates/engine/src/tools.rs`: `Tool::default_style` for Arrow is red, width 8,
  with the default drop shadow. `quick_styles` builds the Starter rows. The tiles
  (`editor/panels.rs`) draw arrows pointing up-right, and no tile is marked as the default.
- **The reference app.** Default arrows about 10 wide with a drop shadow, tile previews pointing
  down-left, and a ★ badge on the default tile.

### 42 Blue strip above Quick Styles (ui-parity row 6)

- The reference app shows a blue strip with × above Quick Styles that hides the panel. ui-parity
  row P5 notes the screenshots may show a window-wide notification banner instead of a
  panel control. Confirm in the reference app before building it.
