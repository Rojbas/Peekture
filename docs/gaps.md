# Gaps

What SnapCraft still lacks, most valuable first. Hours are rough estimates
for one person who knows the code, including tests and a snapshot check.
Update this list when something lands or a new gap shows up.

## Known problems

None open (16–19, reported 2026-10-30, fixed 2026-10-31).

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
