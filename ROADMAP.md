# Roadmap

One page; the details live in [docs/gaps.md](docs/gaps.md) (ranked work list),
[docs/ui-parity.md](docs/ui-parity.md) (the reference app checklist) and
[docs/commands.md](docs/commands.md) (every command, generated).

## Done

- **Milestone 1**: capture (All-in-One, region, window, fullscreen, scrolling,
  panoramic), editor with 18 tools, Quick Styles, effects, image operations,
  Library, export, Grab Text and Smart Redact (OCR).
- **The reference app look**: editor window, toolbar, menus, side panel, status bar, tray
  and Capture Window laid out like the reference app 2025/2026 (P1, P2).
- **Foundations**: every action is a command (menus, shortcuts, CLI, scripts);
  local control channel to drive the running app; `ATTRIBUTION.md` for every asset, checked by `cargo xtask assets`; crash-safe saving and File › Recover after a crash; crash guard around commands,
  the canvas and the side panel; fuzz, junk-parameter, UI smoke and contrast tests;
  our own check box and radio widgets enforced by clippy.

## Now: the reference app parity, plan P3–P6

| Step | Contents |
|---|---|
| P3 | Canvas: corner diamond on the corner, rounding up to 50 % of the shorter side, reference-style crop (blue handles, thirds grid, Crop/Cancel under the image), Cut Out preview line and styles |
| P4 | Tray: newest capture on the left, mouse wheel scrolls sideways |
| P5 | Capture Window: selection list, Effects and Share lists, Time Delay popup, Reset tooltip |
| P6 | Colour picker with My Colors |

## Later milestones

Shown in the UI already, disabled and marked "(Milestone N)".

| Milestone | Contents |
|---|---|
| 2 | Print and PDF |
| 3 | Templates, assets, stamps, Quick Style themes, Favorites, Quick Effects, text formatting |
| 4 | Smart tools (Magic Wand, Simplify, Smart Move), grouping, pixel grid, Step Capture |
| 5 | Cloud destinations and more platforms (macOS, Linux capture) |
| 6 | Library organisation: sidebar, tags, sortable columns, text search |
| 7 | Capture extras: advanced selections, cursor, effects on capture, preset hotkeys |

**Out of scope:** video and GIF recording, webcam, audio, accounts and cloud
library sync, an MCP server.
