<div align="center">

<img src="docs/images/icon.png" width="128" alt="Peekture's icon: a mountain peak">

# Peekture

**Capture your screen, point at what matters, hide what doesn't.**

A free, open-source screenshot tool and image editor for Windows, macOS and Linux, written in
Rust.

![Windows, macOS, Linux](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-0a7acc)
![Rust](https://img.shields.io/badge/made%20with-Rust-d6452f)
![Licence](https://img.shields.io/badge/licence-MIT%20or%20Apache--2.0-2e7d5b)

[Features](#features) · [Privacy](#privacy) · [For developers](#for-developers)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/editor-dark.png">
  <img src="docs/images/editor-light.png" alt="The Peekture Editor with an annotated screenshot: numbered steps, an arrow, a frame, a callout and highlighted text">
</picture>

</div>

## Features

### Capture

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/capture-dark.png">
  <img src="docs/images/capture-light.png" width="620" alt="The Capture Window with its settings and the red Capture button">
</picture>

- A region, a window or the full screen, on any of your monitors
- Pages longer than the screen, with scrolling and panoramic capture
- A magnifier to hit the exact pixel, and a delay to open a menu first
- Presets for the captures you take again and again
- Always ready in the tray, even while the Editor is closed

### Explain

| Make a detail stand out | Copy the text out of an image |
|---|---|
| ![A dimmed dashboard with one chart left bright and its highest point under a magnifier](docs/images/magnifier.png) | ![The Grab Text window with the text of the invoice next to it](docs/images/grab-text.png) |

- Arrows, callouts, text, shapes, numbered steps, highlighter, pen, magnifier and spotlight
- Everything stays editable: move it, restyle it or delete it later
- Your own styles, saved next to the ready-made ones
- Crop, trim, resize and rotate, or cut a strip out of the middle
- More room for notes: drag the boxes around the image
- Lines that show when things are aligned

### Hide private data

![Smart Redact covers a card number, an e-mail address, an IP address, a phone number and a postal address with black boxes](docs/images/smart-redact.png)

- **Smart Redact** finds e-mail and postal addresses, phone and card numbers, IP addresses
  and links, and covers them in one click
- Add your own words, and switch off what may stay
- **Grab Text** copies the text out of any image, also in Greek, Cyrillic, Chinese and
  Japanese

### Keep and share

- A searchable Library with every capture, still editable
- Unsaved work comes back after a crash
- PNG, JPEG, GIF, BMP, WebP and TIFF, or straight to the clipboard
- Light and dark theme

## Privacy

Your captures stay on your computer. There is no account, no cloud and no tracking.
Text recognition runs locally too; if its models (about 31 MB) are missing, they are
downloaded once, the first time you use it.

Once a day, Peekture asks GitHub whether there is a newer version. The request says
nothing about you or your captures, and an update is installed only when you say yes. You
can switch it off under Edit ▸ Editor Settings.

## What is next

Printing and PDF, templates, more smart tools, and tags in the Library. These entries
are already visible in the menus, greyed out and marked with their milestone. See the [roadmap](ROADMAP.md).

## For developers

Everything you can click is also a command, so scripts can do it too:

```sh
peekture-cli run shot.png --cmd image.trim --cmd 'image.resize={"width":800}' -o small.png
```

- [Development](docs/development.md): how the code is organised, building, the control channel
- [Commands](docs/commands.md): every command with its parameters
- [Changelog](CHANGELOG.md)
- [Known gaps](docs/gaps.md)

## Licence

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), as you prefer. Peekture is an
independent project, not affiliated with the maker of any other screen-capture product.
Where fonts, models and pictures come from is listed in [ATTRIBUTION.md](ATTRIBUTION.md).

### Third-party models

Grab Text and Smart Redact use the official PaddleOCR PP-OCRv6 *small*
detection and recognition models by PaddlePaddle (Apache-2.0). They are not
in this repository: a program without them downloads them from PaddlePaddle on first
use. Each file is verified against a pinned SHA-256 (see `crates/ocr/src/models.rs`).
