# Gaps

What SnapCraft still lacks, most valuable first. Hours are rough estimates
for one person who knows the code, including tests and a snapshot check.
Update this list when something lands or a new gap shows up.

## Known problems

Reported 2026-10-30, not started.

| # | Problem | Hours |
|---|---|---|
| 16 | Callout: the "Advanced" group overlaps the text below it when opened | 1 |
| 17 | OCR (Grab Text) result box has no border: it does not read as a text box to copy from | 0.5 |
| 18 | Transparent background zoomed out looks grey: the checker tiles should grow as the zoom shrinks | 1 |
| 19 | Eyedropper names: almost every colour is "Close to …"; accept a wider range as the plain name | 1 |

## The reference app parity

| # | Gap | Hours |
|---|---|---|
| 14 | Callout while typing: the reference app's square frame, handles and text toolbar | 4 |
| 20 | Multi-select (Ctrl/Shift+click) in the Library and in Recent Captures | 4 |
| 21 | Eraser: sizes shown as circles (the circle's inside drawn, not transparent), an Opacity slider and an anti-aliasing toggle | 3 |
| 22 | Colour popup: an opacity control (the reference app has none; useful anyway) | 2 |
| 23 | Step: lettered (A, B, C / a, b, c) and Roman numerals besides numbers; a square shape besides the circle | 3 |
| 24 | Highlighter: a rectangle by default (as the reference app), a toggle for freehand; default opacity 75 % | 2 |
| 25 | Selection: ellipse, rectangle, polygon and freehand shapes; the hole left behind transparent or auto-filled, set by a slider | 6 |

## Engineering

| # | Gap | Hours |
|---|---|---|
| 12 | Kittest tests for canvas drawing (create, move, resize, text editing per tool) | 8 |
| 13 | Fuzz canvas interactions (random drags and keys), not only commands | 4 |

## Milestones

Milestones 2–7 (see [ROADMAP.md](../ROADMAP.md)) are not estimated yet; each is
several days of work. Their menu entries and toolbar buttons are already in place.
