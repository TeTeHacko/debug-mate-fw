# Reference screenshots of the C firmware's UI (v0.3.3)

Taken with `dmctl screenshot` (592×480 = the 296×240 screen at 2×) on 2026-12-08, X5 (xiao-console)
in the socket. The layout reference for the Rust UI (`dm-ui`) — live values differ, so compare by eye
or by region, not pixel for pixel.

| File | How to get there |
|---|---|
| `c-splash.png` | `dmctl view splash` |
| `c-menu.png` | `dmctl view menu` |
| `c-u.png`, `c-low.png`, `c-stats.png` | `dmctl view u / low / stats` (Power page views) |
| `c-graph0.png` … `c-graph3.png` | `dmctl view graph 0…3` (2.4 s, 12 s, 60 s, 5 min) |
| `c-board.png`, `c-pins.png` | `dmctl view board / pins` |
| `c-display.png` | `dmctl view display` (Mate-as-display, no frames) |
| `c-port-settings.png` | menu → click UART → hold: the port's settings rows |

**Power readouts predate the fixed columns.** Since then both firmwares draw the power page and the menu's
POWER tile as two columns (number right-aligned, unit left-aligned, tabular digits), so in
`c-menu.png`, `c-u.png`, `c-low.png`, `c-graph*.png` and `c-stats.png` the value areas are the old
centred layout. Those regions are not compared any more — `tests/pages.rs` checks them with
`readout_columns_stable`/`menu_power_tile_stable` instead. Titles, status lines and the graph grid
are still valid references. The PNGs are kept as they are (v0.3.3); refresh them only from a
release that is meant to become the new baseline.
