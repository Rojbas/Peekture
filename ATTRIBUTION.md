# Attribution

Where every non-code file in Peekture comes from, and its licence.
`cargo xtask assets` (part of `cargo xtask ci`) fails when an asset file has
no row here, or a row names a file that is gone. Peekture is clean-room: no
code, icons, images or text of the reference vendor's.

## In the repository

| File | Origin | Licence |
|---|---|---|
| `assets/peekture.ico` | The Editor's icon, `crates/render/src/icon.rs`; written by `cargo xtask icon` | MIT OR Apache-2.0 (ours) |
| `assets/peekture-capture.ico` | Peekture Capture's icon, `crates/render/src/icon.rs`; written by `cargo xtask icon` | MIT OR Apache-2.0 (ours) |
| `packaging/windows/setup.png` | The mountain of the icon, in the installers, `crates/render/src/icon.rs`; written by `cargo xtask icon` | MIT OR Apache-2.0 (ours) |
| `packaging/windows/page.jpg` | The mountain of the icon, in the installers, `crates/render/src/icon.rs`; written by `cargo xtask icon` | MIT OR Apache-2.0 (ours) |
| `packaging/windows/banner.jpg` | The mountain of the icon, in the installers, `crates/render/src/icon.rs`; written by `cargo xtask icon` | MIT OR Apache-2.0 (ours) |
| `docs/images/icon.png` | Peekture's app icon, `crates/render/src/icon.rs` | MIT OR Apache-2.0 (ours) |
| `docs/images/editor-light.png` | Picture of Peekture itself, with an invented sample page | MIT OR Apache-2.0 (ours) |
| `docs/images/editor-dark.png` | Picture of Peekture itself, with an invented sample page | MIT OR Apache-2.0 (ours) |
| `docs/images/capture-light.png` | Picture of Peekture itself, with an invented sample page | MIT OR Apache-2.0 (ours) |
| `docs/images/capture-dark.png` | Picture of Peekture itself, with an invented sample page | MIT OR Apache-2.0 (ours) |
| `docs/images/smart-redact.png` | Picture of Peekture itself, with an invented sample page | MIT OR Apache-2.0 (ours) |
| `docs/images/magnifier.png` | Picture of Peekture itself, with an invented sample page | MIT OR Apache-2.0 (ours) |
| `docs/images/grab-text.png` | Picture of Peekture itself, with an invented sample page | MIT OR Apache-2.0 (ours) |
| `crates/io/tests/files/v1.peekture` | Sample for a test, drawn and saved with Peekture | MIT OR Apache-2.0 (ours) |

The toolbar and menu icons are drawn in code
(`crates/ui-common/src/icons.rs`); Quick Styles and stamps are built in code too.
A new image, font or other asset file gets a row here.

## Text recognition models

Used by Grab Text and Smart Redact. Not in the repository: `cargo xtask dist`
fetches them, unmodified, from PaddlePaddle's official model server, checks them
against a pinned SHA-256 (`crates/ocr/src/models.rs`) and ships them in the
`models` folder beside the program, with the licence and a notice
(`packaging/models/NOTICE.txt`). A program without that folder downloads the
same files on first use.

| File | Origin | Licence |
|---|---|---|
| `ppocrv6_small_det.onnx` | PaddleOCR PP-OCRv6 small text detection, `PP-OCRv6_small_det_onnx_infer.tar` | Apache-2.0 |
| `ppocrv6_small_rec.onnx` | PaddleOCR PP-OCRv6 small text recognition, `PP-OCRv6_small_rec_onnx_infer.tar` | Apache-2.0 |
| `ppocrv6_small_rec.yml` | Recognition config and alphabet, same archive | Apache-2.0 |

## Bundled by dependencies

Compiled into the executable by egui (`epaint_default_fonts`, eframe's
`default_fonts` feature). `cargo xtask dist` copies their licence texts into
`licenses/fonts/` of the portable zip.

| File | Origin | Licence |
|---|---|---|
| `Ubuntu-Light.ttf` | Ubuntu font family, Canonical | Ubuntu Font Licence 1.0 |
| `Hack-Regular.ttf` | Hack, Source Foundry; based on DejaVu and Bitstream Vera | MIT, Bitstream Vera Licence |
| `NotoEmoji-Regular.ttf` | Noto Emoji, Google | SIL Open Font Licence 1.1 |
| `emoji-icon-font.ttf` | Emoji icon font, John Slegers | MIT |

Text drawn into images uses the fonts installed on the computer; none are
shipped. Rust crates carry their own licences (`cargo metadata` lists them).
Almost all are MIT, Apache-2.0, BSD, Zlib, ISC or Unicode. The exceptions are
`clipboard-win` and `error-code` (BSL-1.0), `webpki-roots` and
`webpki-root-certs` (CDLA-Permissive-2.0), and `option-ext` (MPL-2.0, unmodified).
