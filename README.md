# SnapCraft

Screen capture and image annotation — a clean-room, open-source alternative
to the reference app, written entirely in Rust: an engine-first Cargo
workspace with a thin egui UI on top.

## Features (milestone 1)

**Capture**
- All-in-One capture: frozen-desktop overlay with crosshair, magnifier loupe,
  pixel coordinates, automatic window/monitor detection on hover, drag to
  select a region, and a post-selection toolbar (Capture / Copy / Redo / Cancel)
- Region, Window and Fullscreen modes, multi-monitor
- Capture Window with All-in-One / Image / Video tabs, presets, time delay,
  share target, "Preview in Editor" and "Copy to clipboard"
- Global hotkeys: **Print Screen** (capture), **Shift+Print Screen**
  (fullscreen), **Ctrl+Shift+C**; tray icon with a capture menu

**Editor** (reference-style layout: toolbar, Quick Styles + Tool Properties,
canvas, Recent Captures tray)
- Tools: Arrow, Text, Callout, Shape, Stamp, Fill, Move, Selection, Blur
  (blur / pixelate / solid redaction), Step, Magnify, Spotlight, Crop,
  Cut Out, Pen, Highlight, Eraser, Line
- Quick Styles per tool, plus your own saved styles
- Effects: Border, Shadow, torn Edges, Grayscale, Sepia, Invert, Color
  Adjustments, Capture Info, Watermark, rounded corners, canvas color
- Image: Crop, Trim, Resize, Canvas Size, Rotate, Flip, Flatten
- Unlimited undo/redo, copy/paste objects, paste images, combine captures by
  dragging tray thumbnails onto the canvas
- Library: every capture is auto-saved as an editable `.snapcraft` file;
  searchable grid view
- Export to PNG, JPEG, GIF, BMP, WebP, TIFF; copy to clipboard
- File: Save As (editable), Rename, Duplicate, Move to Recycle Bin, Import to
  Library
- Light and dark themes
- Scrolling and Panoramic capture
- Grab Text (OCR) and Smart Redact (e-mails, phone numbers, cards, IPs, URLs,
  keywords), with accented and non-Latin text (ä ö ü ß é ñ ø, Greek, Cyrillic,
  Chinese, Japanese) via PaddleOCR models on a pure-Rust runtime

## Roadmap

Features of later milestones already have their place in the menus and the
toolbar, disabled and marked "(Milestone N)".

| Milestone | Contents |
|---|---|
| 2 | Printing: Print…, Quick Print, Print Preview, Page Setup |
| 3 | Templates (Create Image from Template, Import Templates), custom stamps (Import Stamps) |
| 4 | Smart tools: Magic Wand, Simplify, Smart Move; Step Capture |
| 5 | Cloud import (OneDrive), macOS/Linux capture backends |

Video recording is out of scope for now.

## Workspace

```
crates/geom      geometry primitives
crates/doc       document model (base raster + annotation objects + effects)
crates/engine    undo history, image operations, tool catalog & Quick Styles
crates/render    CPU renderer (tiny-skia + cosmic-text), used for screen and export
crates/io        .snapcraft container format, image import/export
crates/capture   screen / window capture (xcap + Win32)
crates/library   capture library on disk
crates/ocr       text detection + recognition (PaddleOCR PP-OCRv6 on rten), Smart Redact matching
crates/ui-egui   the egui interface
apps/snapcraft      desktop app (eframe/wgpu, tray icon, global hotkeys)
apps/snapcraft-cli  headless capture/render/inspect
xtask               packaging (`cargo xtask dist`)
```

## Build

```sh
cargo run --release -p snapcraft          # the app
cargo run --release -p snapcraft-cli -- capture -o shot.png
cargo test --workspace
cargo xtask dist                          # portable zip (+ MSI if WiX is installed)
```

On Windows with the GNU toolchain (`x86_64-pc-windows-gnu`), a full
mingw-w64 toolchain (for `dlltool`/`as`) must be on `PATH`, e.g. a portable
[WinLibs](https://winlibs.com) folder. The MSVC toolchain needs nothing extra.

The MSI is built with WiX v4+ (`dotnet tool install --global wix`) and installs
per-user, without administrator rights.

## Portable mode

If a file called `portable.txt` sits next to `snapcraft.exe`, settings and
the capture library are stored in a `data` folder beside the executable. The
portable zip ships with that file.

## License

Dual-licensed under MIT or Apache-2.0, at your option. "the reference app" is a trademark
of the reference vendor Corporation; SnapCraft is not affiliated with the reference vendor.

### Third-party models

Grab Text and Smart Redact use the official PaddleOCR PP-OCRv6 *small*
detection and recognition models by PaddlePaddle (Apache-2.0). They are not
included in this repository or in builds: the first OCR use downloads them
(~31 MB) from PaddlePaddle and verifies each file against a pinned SHA-256
(see `crates/ocr/src/models.rs`).
