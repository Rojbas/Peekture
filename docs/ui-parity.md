# UI parity with the reference app

The reference app 2025/2026 (Windows) against Peekture, area by area. Status:
**done**, **open** (not yet; listed in [gaps.md](gaps.md)), **check** (to be
confirmed), **M2–M7** (later milestone, see [ROADMAP.md](../ROADMAP.md); already
shown disabled in the UI), **out** (out of scope).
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
| Recent Captures tray: thumbnails, type badge, close ×, details, Ctrl/Shift+click to pick several | done |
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
| 5 | Slot after Move holds the last tool picked from More | feature | done |
| 7 | Cut Out: Quick Styles tiles (horizontal/vertical × straight, fade, tear, sharktooth, wave, saw; seams measured on the reference app's output, random tear), empty Tool Properties | feature | done |
| 8a | Quick Styles show whole rows only, never a sliver of the next row; scrollbar | fix | done |
| 8b | Default arrow styles thick (≈10) with drop shadow, pointing down-left (no ★ badge on the default, by choice) | feature | done |
| 9 | Theme combo white and enabled, line under the Theme row | look | done |
| 10 | Header "?" is a white filled circle with a border | look | done |
| 11 | Shadow tile is a 3×3 direction grid (empty = off) | feature | done |
| 12 | Line-style row centred: cap shape, thick line preview, filled arrowhead (≈55/120/55 px) | look | done |
| 13a | Slider labels in title case ("Start Size"), numbers right-aligned in the box | fix | done |
| 13b | Slider thumb smaller (r≈6), light grey with soft shadow; slider a bit wider | look | done |
| 14 | Bezier Curve checkbox under the slider column | look | done |
| 15 | Select All: white button with border, shadow and cube icon, ≈32 px tall, line above | look | done |
| 16 | Panel edge: one line plus a soft shadow, not a double line | fix | done |
| 17 | Effects/Properties switch: the active one is white and raised (border, shadow) | fix | done |
| 17b | Properties switch icon is a gear | look | done |
| 18 | Status bar: no divider between zoom and size, history-arrow icon for Hide Recent, filled tag icon | look | done |

### Second pass (2026-10-25), checked against pixels

The screenshots are composites: our window is pasted over the reference app's with a
drop shadow, so the reference app's pixels within ~40 px of a pasted edge are darkened.
Two first-pass rows came from that shadow and were wrong (S1, S6). Every
row below was measured away from the pasted edges.

| # | The reference app (measured) | Peekture now | Status |
|---|---|---|---|
| S1 | Status bar background white (255); the grey gradient was the paste shadow | grey gradient (added in the first pass) | done |
| S2 | One 1 px line (209,212,213) between panel/canvas and status bar | 3 px (panel, status frame and separator lines stacked) | done |
| S3 | Zoom and size ▾ centred on the text height, ~6 px after "100%", ~17 px after "882 x 612px" | ▾ sits high and touches the text | done |
| S4 | Magnifier small (~12 px) and heavy | 18 px, thin | done |
| S5 | Status labels (Hide Recent, Tag, Effects, Properties) ~14 px ("Hide Recent" 76 px wide) | 13 px (68 px wide) | done |
| S6 | Effects/Properties: the inactive one has a grey fill (244), the active one is white with border and shadow | inactive one has no fill (first-pass change) | done |
| T1 | Share 105 × 24, label bold and centred on the whole button, ▾ 11 px from the right edge, 5 px from the window edge | 84 × 28, label left of centre, 12 px margin | done |
| T2 | Copy All and Share sit low: Share's centre 45 px below the toolbar top (19 px above its bottom) | vertically centred (29 px) | done |
| T3 | Copy All icon: back square top-left, front square bottom-right | mirrored | done |
| T4 | Toolbar bottom: a single 1 px blue line (7,110,183) | blue line plus a grey line | done |
| T5 | All strip buttons 44–45 px apart, More and Undo included (no extra gap before More) | 63 px from the last tool to More | done |
| T6 | Slot after Move shows the last tool picked from More (Cut Out); Selection is not in the strip by default | Selection always shown (= row 5) | done |
| T7 | Cut Out icon: a band with a wavy cut | scissors | done |
| T8 | Tool icons ~18 px (arrow 18.5) | arrow ~22 px | done |
| P1 | Header titles ~15 px ("Quick Styles" 87 px wide) | 13 px (74 px) | done |
| P2 | Select All: bold label, a stacked-cards icon; the line above it runs panel edge to edge | regular label, tool icon, line inset by the margin | done |
| P3 | Cut Out: Quick Styles grid without a Theme row; Tool Properties empty (= row 7) | own "Cut Out" section | done |
| P4 | Quick Styles grid has a thin grey scrollbar when more styles exist | scrollbar only on hover | done |
| R1 | Tray thumbnail fills its cell (cropped at the bottom), no side bars | fitted, with bars beside it | done |

### Splitter and panel bugs (2026-10-28)

| # | The reference app | Status |
|---|---|---|
| B1 | Select All is a 90 px band at the panel bottom: line on top, a 220 × 34 button in the middle | done |
| B2 | Tool Properties header goes all the way up: it touches the Quick Styles header | done |
| B3 | The panel keeps its width wherever the header is (the grid and its scroll bar fit the panel exactly) | done |
| B4 | Further down the header meets the Select All line, then pushes the band down (B13) | done |
| B5 | Shadow tile shows its empty 3 × 3 grid lines | done |
| B6 | No "?" on the Tool Properties header (its tooltip stays, hidden while dragging) | done |
| B7 | Property tiles: soft shadow all around, off-white fill | done |
| B8 | Zoom and size centred on the window | done |
| B9 | More menu in a fixed order (Selection, Blur, Simplify, Magic Wand, Crop, Cut Out, …), the last used tool highlighted; 210 px wide, under More | done |
| B10 | A dragged header shows part of a row; whole rows only until it is first dragged | done |
| B11 | Opening "Advanced" keeps the panel width (rows not indented, nothing widens the panel) | done |
| B12 | The Select All line runs panel edge to edge | done |
| B13 | Dragged down, the header pushes the Select All band down until it meets the status bar | done |
| B14 | The header stays under the pointer the whole way, up and down: no sticking above the grid, no jump, no drift at the ends | done |
| B15 | Selected tool: its grey tile reaches the toolbar line, a 2 px bar (117,214,255) under it replaces the line | done |
| B16 | Line (209,212,213) along the top of the Tool Properties header | done |
| B17 | File ▸ New Image… is a window of its own (system title bar and ×), modal: the main window is dimmed and blocked until it closes; right-aligned labels, 60 px Width/Height fields with “px” inside, raised Canvas colour button (the tools’ colour popup; the reference app’s fuller picker is later), Create/Cancel under a line; the canvas colour defaults to the last one chosen | done |
| B18 | Zoom and size are 110 px segments the status bar's height (the magnifier inside Zoom); the open one is lighter with ▲. Their popovers sit above them, centred, a grey card with a tail pointing at the button | done |
| B19 | Zoom popover (244 × 90): Zoom to Fit and Actual Size buttons, a Zoom slider with a % box, “Always shrink to fit” (images open fitted and shrink with the window) | done |
| B20 | Image Size popover (190 × 150): Units dropdown, Width/Height boxes with a blue lock and bracket lines, Advanced ▾ (Resolution, Resampling: M2), blue Apply, Cancel | done |

Measured and matching: panel width 260, header band (239,240,241), selected
tool tile (226,228,229), tray (244,245,246), property rows 28 px apart,
Color/Shadow tile positions, Copy All text size, status bar height 37.
| 19 | Tray thumbnail: bold badge with image icon + extension, orange ✱ for unsaved changes, 3 px rounded blue border without fill | look | done |
| 20 | Tray: no "+" cell; Library button with the 3×3 icon, white with shadow | look | done |

### Own icons (2026-10-30)

Peekture no longer copies the reference app's icon shapes. Rows 1, 4, 17b, T7 and P2
above describe the reference app; ours are drawn in one style of their own
(`icons.rs`): rounded outlines with a soft tint of the same colour inside.
The layout, sizes and colours measured above still apply.

| Where | Peekture |
|---|---|
| Tools | Arrow up-right, "T" on a card (Text), bubble with three dots (Callout), square and circle overlapping (Shape), peeling sticker with a star (Stamp), drop (Fill), square with a move cross at its corner (Move), dashed frame with handles (Selection), scissors (Cut Out), pencil, marker, numbered list (Step), magnifier with +, sparkle wand |
| Left group | Library 2 × 2 tiles, Assets cube, Capture viewfinder corners round a red dot, Create tinted square with + |
| Centre | Favorites heart, Undo/Redo as turning arrows with open heads |
| Panel and status bar | Select All dashed frame round objects, Smart Redact text line partly covered with a sparkle, Effects sparkles, Properties sliders, Tag outline |
| Cut Out Quick Styles | the two parts tinted with the accent, the cut edges in the accent, no frame; Fade fades the parts out towards the cut; Tear shows uneven teeth opening like a ripped sheet (the real tear is random and too fine at tile size) |
| Selection panel | Four tiles with dashed outlines (rectangle, ellipse, polygon, freehand); Snap to object (off at first; Alt places freely); Background fill, two buttons like Effects / Properties: Transparent and Auto Fill |
| Spotlight panel | Outline and Shape (rectangle, ellipse, polygon) tiles over Dim (5 to 100 %) and Thickness; no Theme; a polygon is clicked corner by corner, as with the Selection tool |
| Blur panel | Quick Styles: a row of 4 blurs, softer and softer, over a row of 4 pixel sizes; Type (blur, pixelate, solid) and Shape (rectangle, ellipse) tiles over Intensity; Actions: Smart Redact, which starts at once, over Select All; from then on a panel of its own: Type and Color of the redactions, a count and a switch for each kind, a box for own words, redacted as they are typed, Remove and Done |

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
| Arrow, Line, Text, Callout, Shape, Stamp, Fill, Move, Selection, Blur, Step, Magnify, Spotlight, Crop, Cut Out, Pen, Highlight (a rectangle, or a stroke with Freehand on), Eraser, Grab Text | done |
| Crop look: blue handles, thirds grid, Crop/Cancel under the image | done |
| Cut Out preview line and styles (straight, wave, saw) | done |
| Corner rounding diamond, up to 50 % | done |
| Colour picker: swatches, saturation square and hue bar, Mode (Hex, RGB, HSB), My Colors, eyedropper anywhere on the desktop | done |
| Magic Wand, Simplify, Smart Move | M4 |
| Custom stamps, text formatting (underline, alignment, padding) | M3 |

## Capture

| The reference app | Status |
|---|---|
| All-in-One, Region, Window, Fullscreen, Scrolling, Panoramic | done |
| Grab Text capture: pick a region (or scroll one); it opens in the Editor like any capture, and its text in the Grab Text window, ready to copy | done |
| Capture Window: modes, Preview in Editor, Copy to Clipboard, presets, Capture button | done |
| Capture Window: Selection, Effects, Share lists; Time Delay popup; Reset tooltip; Presets show/hide | done |
| Capture Window stays open after a capture, ready for the next one | done |
| Capture Window: presets hidden at first; Presets opens them like a drawer: the window grows tall enough for every preset (up to 8; more scroll), then the presets slide down from under the Presets bar (and back up before it shrinks) | done |
| All-in-One: a 3 Second Delay switch; Time Delay, with its seconds, only in Image | done |
| Region and Grab Text selection: arrows at the edges of the window under the pointer start a horizontal, vertical or entire (both ways) scrolling capture | done |
| Capture Cursor, effects on capture, preset hotkeys, Object/Menu/Freehand selection | M7 |
| Step Capture | M4 |
| Video, GIF, webcam, audio | out |

## Library

| The reference app | Status |
|---|---|
| Grid of captures, search, open, delete, reveal folder; Ctrl/Shift+click and Ctrl+A pick several to open or delete | done |
| Sidebar (by date, application, website, tags), sortable columns, text search in images | M6 |
| Cloud library sync | out |
