# Development

How Peekture is put together, built and driven by scripts. The [roadmap](../ROADMAP.md)
and the [known gaps](gaps.md) say what is planned.

## Workspace

```
crates/geom      geometry primitives
crates/doc       document model (base raster + annotation objects + effects)
crates/engine    commands, undo history, image operations, tool catalog & Quick Styles
crates/render    CPU renderer (tiny-skia + cosmic-text), used for screen and export
crates/io        .peekture container format, image import/export
crates/capture   screen / window capture (xcap + Win32)
crates/library   capture library on disk
crates/ocr       text detection + recognition (PaddleOCR PP-OCRv6 on rten), Smart Redact matching
crates/ui-common shared by Editor and Capture: theme, icons, settings, single instance
crates/capture-ui the capture flow: Capture Window, selection overlay, scrolling capture
crates/ui-egui   the egui Editor and Library view
apps/peekture      the Editor (eframe/wgpu), one per data folder
apps/peekture-capture  Peekture Capture: tray icon, hotkeys, Capture Window (package peekture-capture-app)
apps/peekture-cli  headless capture/render/inspect, runs document commands
xtask               packaging (`cargo xtask dist`)
```

## Build

```sh
cargo run --release -p peekture          # the app
cargo run --release -p peekture-cli -- capture -o shot.png
cargo test --workspace
cargo xtask dist                          # portable zip (+ installers if WiX is installed)
```

### Commands

Every menu item, shortcut and toolbar button runs a command by id with JSON
parameters: document commands in `crates/engine/src/commands.rs` (`image.rotate`,
`object.add`, …) and app commands in `crates/ui-egui/src/app/commands.rs`
(`file.saveAs`, `view.zoomIn`, …). The CLI runs the document ones:

```sh
peekture-cli commands                                   # ids, shortcuts, parameters
peekture-cli run shot.png --cmd image.trim \
  --cmd 'image.resize={"width":800}' --cmd doc.info -o small.png
```

### Control channel

`peekture --control 0` lets scripts and agents drive the running app over
JSON lines on `127.0.0.1` (off by default). Each launch writes a fresh token and
the port to `<data>/control.json`; `peekture-cli control` reads it:

```sh
peekture --control 0 --control-root D:\work\shots
peekture-cli control app.execute '{"command":"file.newImage","params":{"width":800,"height":500}}'
peekture-cli control ui.screenshot '{"path":"D:/work/shots/editor.png"}'
peekture-cli control ui.click '{"x":48,"y":14}'
peekture-cli control ui.inspect
```

Methods: `app.commands`, `app.execute`, `ui.inspect`, `ui.screenshot`,
`ui.move`, `ui.click`, `ui.key`, `ui.type` (see `crates/ui-egui/src/app/control.rs`).
Anything sent over the channel, including its synthetic clicks and keys, may only
read or write files in the Library, `<data>/automation` and the `--control-root`
folders, and never opens a native file dialog.

On Windows with the GNU toolchain (`x86_64-pc-windows-gnu`), a full
mingw-w64 toolchain (for `dlltool`/`as`) must be on `PATH`, e.g. a portable
[WinLibs](https://winlibs.com) folder. The MSVC toolchain needs nothing extra.

The MSI is built with WiX v5 (`dotnet tool install --global wix --version 5.0.2`) and
installs per-user, without administrator rights. The setup program is the MSI in an
`.exe`, with a window of its own (`packaging/windows/setup-theme.xml`). Both ask where to put the
folder `Peekture` and need three extensions, each `wix extension add -g NAME/5.0.2`:
`WixToolset.UI.wixext`, `WixToolset.Util.wixext` and
`WixToolset.BootstrapperApplications.wixext`. `cargo xtask icon` draws their pictures.

## Pictures in the README

They are made offscreen, without opening a window, by the `snapshot` example, from
invented sample pages. Its options are listed at the top of
`crates/ui-egui/examples/snapshot.rs`.
