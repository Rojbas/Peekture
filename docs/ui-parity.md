# The reference app UI parity

The reference app 2025/2026 (Windows) against SnapCraft, area by area. Status:
**done**, **P6** (current plan, see [ROADMAP.md](../ROADMAP.md)), **M2–M7**
(later milestone, already shown disabled in the UI), **out** (out of scope).
Every command, with its id and shortcut, is in [commands.md](commands.md).

## Editor window

| The reference app | Status |
|---|---|
| Toolbar: Library · Assets · Capture · Create on the left | done (Assets M3) |
| Toolbar centre: Favorites, tools, More, Undo, Redo | done (Favorites M3) |
| Toolbar sizes as measured in the reference app: 64 pt row, 24 pt tool icons, 12/14 pt labels, gap before More | done |
| Toolbar right: Copy All, Share ▾ | done |
| Fixed 260 px side panel: Quick Styles, Theme, Tool Properties | done (Theme M3) |
| Tool Properties header drags all the way up (headers touch) and down (no properties) | done |
| Tool Properties rows as in the reference app: 28 px apart, rail sliders, white number boxes and dropdowns, tile shadows | done |
| Annotations drawn past the image edge show while dragging; the canvas grows on release | done |
| Effects panel: Quick Effects, effect rows | done (Quick Effects M3) |
| Status bar: Hide Recent, Tag, zoom, image size, Effects/Properties switch | done (Tag M6) |
| Recent Captures tray: thumbnails, type badge, close ×, details | done |
| Tray: newest first, wheel scrolls sideways | done |
| Light and dark themes, follow Windows | done |

### Side-by-side review (2026-10-25)

Found by comparing the editor with the reference app screenshot by screenshot. Status
**open** until fixed; the group (fix, look, feature) is the order of work.

| # | The reference app | Group | Status |
|---|---|---|---|
| 1 | Toolbar icons solid/filled: star, arrow pointing up-left, "a" for Text, filled bubble, two overlapping squares, filled stamp, fill and undo/redo, cursor with move cross | look | done |
| 2 | Active tool: grey tile and blue icon, no underline, label stays dark | look | done |
| 3 | Tools about 44 px apart; tool labels ~11 px, left-group labels ~13 px | look | done |
| 4 | Left group: Library 3×3 dot grid, Capture solid red dot with grey ring, Create filled black circle with white + | look | done |
| 4b | Assets ↗ mark (the reference app opens a web page; ours is M3) | look | M3 |
| 5 | Slot after Move holds the last tool picked from More | feature | open |
| 6 | Blue strip with × above Quick Styles hides the panel | feature | open |
| 7 | Cut Out: Quick Styles tiles (horizontal/vertical × straight/wave/saw/zigzag) instead of buttons, empty Tool Properties | feature | open |
| 8a | Quick Styles show whole rows only, never a sliver of the next row; scrollbar | fix | done |
| 8b | Default arrow styles thick (≈10) with drop shadow, pointing down-left; ★ badge on the default | feature | open |
| 9 | Theme combo white and enabled, line under the Theme row | look | done |
| 10 | Header "?" is a white filled circle with a border | look | done |
| 11 | Shadow tile is a 3×3 direction grid (empty = off) | feature | open |
| 12 | Line-style row centred: cap shape, thick line preview, filled arrowhead (≈55/120/55 px) | look | done |
| 13a | Slider labels in title case ("Start Size"), numbers right-aligned in the box | fix | done |
| 13b | Slider thumb smaller (r≈6), light grey with soft shadow; slider a bit wider | look | done |
| 14 | Bezier Curve checkbox under the slider column | look | done |
| 15 | Select All: white button with border, shadow and cube icon, ≈32 px tall, line above | look | done |
| 16 | Panel edge: one line plus a soft shadow, not a double line | fix | done |
| 17 | Effects/Properties switch: the active one is white and raised (border, shadow), the other flat | fix | done |
| 17b | Properties switch icon is a gear | look | done |
| 18 | Status bar: grey gradient, smaller text, no divider between zoom and size, history-arrow icon for Hide Recent, filled tag icon | look | done |
| 19 | Tray thumbnail: bold badge with image icon + extension, orange ✱ for unsaved changes, 3 px rounded blue border without fill | look | done |
| 20 | Tray: no "+" cell; Library button with the 3×3 icon, white with shadow | look | done |

## Menus

| The reference app | Status |
|---|---|
| File: New, Open, Save, Save As, Rename, Duplicate, Recycle Bin, Import, Export, Close | done |
| File: Print, Quick Print, Print Preview, Page Setup | M2 |
| File: templates, Import from OneDrive | M3, M5 |
| Edit: Undo, Redo, Cut, Copy, Copy All, Paste, Delete, Select All, Grab Text, Revert | done |
| Edit: Invert Selection, Group, Ungroup | M4 |
| Image: Crop, Trim, Resize, Canvas Size, Rotate, Flip, Flatten, Smart Redact | done |
| Image: Apply Template | M3 |
| Share: File, Clipboard | done |
| Share: Program, Printer, cloud, Share History, Share Preferences | M5, M2 |
| View: zoom, Effects, Properties, Side Bar, Library, Recent Captures, toolbar labels, theme | done |
| View: Pixel Grid, Canvas Snapping | M4 |
| Library: Tag Image, Pin Item | M6 |

## Tools

| The reference app | Status |
|---|---|
| Arrow, Line, Text, Callout, Shape, Stamp, Fill, Move, Selection, Blur, Step, Magnify, Spotlight, Crop, Cut Out, Pen, Highlight, Eraser, Grab Text | done |
| Crop look: blue handles, thirds grid, Crop/Cancel under the image | done |
| Cut Out preview line and styles (straight, wave, saw) | done |
| Corner rounding diamond, up to 50 % | done |
| Colour picker with My Colors | P6 |
| Magic Wand, Simplify, Smart Move | M4 |
| Custom stamps, text formatting (underline, alignment, padding) | M3 |

## Capture

| The reference app | Status |
|---|---|
| All-in-One, Region, Window, Fullscreen, Scrolling, Panoramic | done |
| Capture Window: modes, Preview in Editor, Copy to Clipboard, presets, Capture button | done |
| Capture Window: Selection, Effects, Share lists; Time Delay popup; Reset tooltip; Presets show/hide | done |
| Capture Cursor, effects on capture, preset hotkeys, Object/Menu/Freehand selection | M7 |
| Step Capture | M4 |
| Video, GIF, webcam, audio | out |

## Library

| The reference app | Status |
|---|---|
| Grid of captures, search, open, delete, reveal folder | done |
| Sidebar (by date, application, website, tags), sortable columns, text search in images | M6 |
| Cloud library sync | out |
