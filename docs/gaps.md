# Gaps

What SnapCraft still lacks, most valuable first. Hours are rough estimates
for one person who knows the code, including tests and a snapshot check.
Update this list when something lands or a new gap shows up.

## Known problems

| # | Gap | Hours |
|---|---|---|
| 1 | Tool Properties is empty in short windows (about 900 px tall): the rule that hides it below 100 px leaves nothing | 2 |
| 2 | Status bar: "Tag (Milestone 6)" overlaps the zoom control in narrow windows | 1 |
| 3 | A panic in the toolbar, tray, dialogs or Library view still ends the app (commands, canvas and side panel are guarded) | 3 |
| 4 | Saving does not flush the folder after the rename, and there is no File › Recover after a crash | 6 |

## The reference app parity (plan P3–P6)

| # | Gap | Hours |
|---|---|---|
| 5 | P3 Canvas: corner-rounding diamond sits exactly on the corner; slider maximum 50 % of the shorter side | 3 |
| 6 | P3 Crop like the reference app: blue handles, rule-of-thirds grid, Crop and Cancel buttons under the image | 5 |
| 7 | P3 Cut Out: preview line under the pointer, cut styles (straight, wave, saw) | 6 |
| 8 | P4 Tray: newest capture first (left), mouse wheel scrolls sideways | 2 |
| 9 | P5 Capture Window: Selection, Effects and Share lists, Time Delay popup, Reset tooltip | 6 |
| 10 | P6 Colour picker with My Colors (saved colours) and an eyedropper | 8 |

## Engineering

| # | Gap | Hours |
|---|---|---|
| 11 | `ATTRIBUTION.md` with one row per asset file, checked by `cargo xtask assets` | 2 |
| 12 | Kittest tests for canvas drawing (create, move, resize, text editing per tool) | 8 |
| 13 | Fuzz canvas interactions (random drags and keys), not only commands | 4 |

## Milestones

Milestones 2–7 (see [ROADMAP.md](../ROADMAP.md)) are not estimated yet; each is
several days of work. Their menu entries and toolbar buttons are already in place.
