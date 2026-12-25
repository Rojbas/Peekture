# Peekture

Screen capture and image annotation — a clean-room, open-source alternative
to the reference app, written entirely in Rust: an engine-first Cargo
workspace with a thin egui UI on top.

## Features (milestone 1)

**Capture**
- All-in-One capture: frozen-desktop overlay with crosshair, magnifier loupe,
  pixel coordinates, window detection, drag to select a region (captured on
  release); Shift+right-click takes the window (or the whole screen)
- Region, Window and Fullscreen modes, multi-monitor
- Capture Window (All-in-One / Image): selection, share target, Preview in
  Editor, Copy to Clipboard, magnifier, time delay, presets (rename, delete)
- Global hotkeys: **Print Screen** (capture), **Shift+Print Screen**
  (fullscreen), **Ctrl+Shift+C**; tray icon with a capture menu
- Capturing runs in a program of its own, **Peekture Capture**
  (`peekture-capture.exe`): it keeps the tray icon and hotkeys while the Editor is
  closed, and starts the Editor when a capture should be shown. Start it by hand (Start
  menu or the exe); the Editor's New Capture starts it too.

**Editor** (reference-style layout: toolbar with Library · Capture · Create,
tools and Undo/Redo; fixed-width side panel with Quick Styles + Tool
Properties or Effects; status bar with zoom, image size and the
Effects/Properties switch; Recent Captures tray)
- Tools: Arrow, Text, Callout, Shape, Stamp, Fill, Move, Selection, Blur
  (blur / pixelate / solid redaction), Step, Magnify, Spotlight, Crop,
  Cut Out, Pen, Highlight, Eraser, Line
- Quick Styles per tool, plus your own saved styles
- Effects: Border, Shadow, torn Edges, Grayscale, Sepia, Invert, Color
  Adjustments, Capture Info, Watermark, rounded corners, canvas color
- Image: Crop, Trim, Resize, Canvas Size, Rotate, Flip, Flatten
- Unlimited undo/redo, copy/paste objects, paste images, combine captures by
  dragging tray thumbnails onto the canvas
- Library: every capture is auto-saved as an editable `.peekture` file;
  searchable grid view
- Export to PNG, JPEG, GIF, BMP, WebP, TIFF; copy to clipboard
- File: Save As (editable), Rename, Duplicate, Move to Recycle Bin, Import to
  Library
- Light and dark themes
- Scrolling and Panoramic capture
- Grab Text (OCR) and Smart Redact (e-mails, phone numbers, postal addresses, cards, IPs, URLs,
  keywords), with accented and non-Latin text (ä ö ü ß é ñ ø, Greek, Cyrillic,
  Chinese, Japanese) via PaddleOCR models on a pure-Rust runtime

## Roadmap

Features of later milestones already have their place in the menus and the
toolbar, disabled and marked "(Milestone N)".

| Milestone | Contents |
|---|---|
| 2 | Print & PDF: Print…, Quick Print, Print Preview, Page Setup; PDF and multi-page PDF export |
| 3 | Templates & assets: Create Image from Template, Import Templates, custom stamps (Import Stamps), Assets, Quick Style themes, Favorites, Quick Effects, more effects (perspective, page curl); text formatting (underline, alignment, padding, shaded), callout pointer color and size |
| 4 | Smart tools: Magic Wand, Simplify, Smart Move, text replacement; Step Capture with Word/PowerPoint export |
| 5 | Cloud & platforms: OneDrive/Drive/Dropbox import and sharing, Slack/Teams/… destinations, custom destinations (FTP, HTTP, scripts), macOS/Linux capture backends |
| 6 | Library organisation: sidebar (All files, by year and month, applications, websites, tags), sortable columns, file names, tag editor, search by text in images |
| 7 | Capture extras: Object, Multiple Area, Menu, Freehand and File selection; capture cursor; effects on capture; preset hotkeys; scheduled capture; quick annotation without the Editor; canvas resize handles |

Out of scope for now: video and GIF recording, webcam and audio, accounts
and cloud library sync.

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
cargo xtask dist                          # portable zip (+ MSI if WiX is installed)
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

The MSI is built with WiX v4+ (`dotnet tool install --global wix`) and installs
per-user, without administrator rights.

## Portable mode

If a file called `portable.txt` sits next to `peekture.exe`, settings and
the capture library are stored in a `data` folder beside the executable. The
portable zip ships with that file.

## License

Dual-licensed under MIT or Apache-2.0, at your option. Peekture is an independent
project, not affiliated with the maker of any other screen-capture product.

### Third-party models

Grab Text and Smart Redact use the official PaddleOCR PP-OCRv6 *small*
detection and recognition models by PaddlePaddle (Apache-2.0). They come with
the portable zip and the installer, in the `models` folder beside the program,
so text recognition works without internet. They are not in this repository:
`cargo xtask dist` fetches them, and a program without that folder (a build of
your own) downloads them (~31 MB) from PaddlePaddle on first use. Each file is
verified against a pinned SHA-256 (see `crates/ocr/src/models.rs`).
