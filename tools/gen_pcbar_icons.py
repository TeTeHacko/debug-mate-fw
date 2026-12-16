#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""gen_pcbar_icons — the menu's PC status pictograms as PNGs for docs/USAGE.md.

    tools/gen_pcbar_icons.py          # writes docs/img/pcbar/*.png (after tools/build.sh)

Drawn from the same glyphs the firmware draws: LVGL's built-in Montserrat font sources in
managed_components (the menu line uses the 14 px one; the table's pictograms come from the 28 px
one, the same symbols twice the size), in the colours of main/ui.c's update_menu_icons(), on the
display's black. `line.png` is the whole line as the menu shows it with everything on (14 px, ×2).
The client icons (`client-android.png`, `client-pc.png`) are the one-bit pictures of
components/dm_core/src/dm_client.c, doubled.
"""

from __future__ import annotations

import re
import struct
import sys
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FONTS = ROOT / "managed_components/lvgl__lvgl/src/font"
OUT = ROOT / "docs/img/pcbar"

# name, LVGL symbol (code point), colour: main/ui.c update_menu_icons(), its order on the line
COL_FG, COL_DIM, COL_ACCENT, COL_UART, COL_POWER, COL_WARN = (
    0xFFFFFF,
    0x808080,
    0xACE62F,
    0x2FE6AC,
    0x2F8EE6,
    0xE6A82F,
)
ICONS = [
    ("usb", 0xF287, COL_UART),  # LV_SYMBOL_USB: the serial port open
    ("poll", 0xF021, COL_DIM),  # REFRESH
    ("screen", 0xF06E, COL_FG),  # EYE_OPEN
    ("log", 0xF00B, COL_UART),  # LIST
    ("type", 0xF11C, COL_UART),  # KEYBOARD
    ("set", 0xF304, COL_FG),  # EDIT
    ("bus", 0xF074, COL_UART),  # SHUFFLE
    ("la", 0xF008, COL_UART),  # VIDEO
    ("board", 0xF01C, COL_ACCENT),  # DRIVE
    ("ota", 0xF019, COL_FG),  # DOWNLOAD
    ("crash", 0xF071, COL_WARN),  # WARNING
    ("stream", 0xF093, COL_POWER),  # UPLOAD
    ("swd", 0xF013, COL_ACCENT),  # SETTINGS
]
NUMBERS = {"ota": "47 %", "swd": "140 KiB/s"}
# the client icons (dm_client.c): its array name, the PNG's name, the colour of main/ui.c
CLIENTS = [
    ("s_android", "client-android", COL_ACCENT),
    ("s_pc", "client-pc", COL_POWER),
]


def client_rows(name: str) -> list[str]:
    """The rows of a client icon from dm_client.c ('#' = ink)."""
    src = (ROOT / "components/dm_core/src/dm_client.c").read_text()
    m = re.search(name + r"\[DM_CLIENT_ICON_SIZE\] = \{(.*?)\};", src, re.DOTALL)
    if not m:
        raise ValueError(f"dm_client.c: no {name}")
    return re.findall(r'"([#.]+)"', m[1])  # line.png: what the numbers look like


class Font:
    """An LVGL fmt_txt font source (lv_font_conv output, uncompressed)."""

    def __init__(self, path: Path) -> None:
        src = path.read_text()

        def find(pattern: str) -> str:
            m = re.search(pattern, src, re.DOTALL)
            if not m:
                raise ValueError(f"{path.name}: no {pattern!r}")
            return m[1]

        bm = find(r"glyph_bitmap\[\] = \{(.*?)\};")
        self.bitmap = bytes(int(x, 16) for x in re.findall(r"0x([0-9a-fA-F]{2})", bm))
        self.glyphs = [
            tuple(int(v) for v in m)
            for m in re.findall(
                r"\.bitmap_index = (\d+), \.adv_w = (\d+), \.box_w = (\d+), "
                r"\.box_h = (\d+), \.ofs_x = (-?\d+), \.ofs_y = (-?\d+)",
                src,
            )
        ]
        ul = find(r"unicode_list_1\[\] = \{(.*?)\};")
        self.sparse = [int(x, 16) for x in re.findall(r"0x([0-9a-f]+)", ul)]
        self.line_height = int(find(r"\.line_height = (\d+)"))
        self.base_line = int(find(r"\.base_line = (\d+)"))
        if find(r"\.bpp = (\d+)") != "4" or "range_start = 176" not in src:
            raise ValueError(f"{path.name}: not the expected lv_font_conv layout")

    def glyph_id(self, cp: int) -> int:
        if 32 <= cp < 127:
            return cp - 32 + 1
        return 96 + self.sparse.index(cp - 176)

    def draw(self, canvas: list[list[float]], cp: int, x: int, top: int) -> int:
        """Alpha of glyph cp into canvas (pen x, line top); returns the advance in px."""
        idx, adv, w, h, ox, oy = self.glyphs[self.glyph_id(cp)]
        y0 = top + self.line_height - self.base_line - oy - h
        for i in range(w * h):
            byte = self.bitmap[idx + i // 2]
            a = (byte >> 4 if i % 2 == 0 else byte & 15) / 15
            r, c = y0 + i // w, x + ox + i % w
            if a and 0 <= r < len(canvas) and 0 <= c < len(canvas[0]):
                canvas[r][c] = max(canvas[r][c], a)
        return (adv + 8) // 16  # adv_w is in 1/16 px


def png(path: Path, rows: list[list[int]]) -> None:
    """rows of 0xRRGGBB pixels → an RGB PNG."""
    raw = b"".join(b"\0" + b"".join(p.to_bytes(3, "big") for p in r) for r in rows)

    def chunk(t: bytes, d: bytes) -> bytes:
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))

    ihdr = struct.pack(">IIBBBBB", len(rows[0]), len(rows), 8, 2, 0, 0, 0)
    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def tint(alpha: list[list[float]], colors: list[list[int]]) -> list[list[int]]:
    """Each pixel: its colour × alpha over black."""
    return [
        [
            sum(round(((c >> s) & 255) * a) << s for s in (16, 8, 0))
            for a, c in zip(ar, cr, strict=True)
        ]
        for ar, cr in zip(alpha, colors, strict=True)
    ]


def main() -> int:
    if not FONTS.is_dir():
        sys.exit(f"ERROR: {FONTS} missing: run tools/build.sh first (it fetches LVGL)")
    OUT.mkdir(parents=True, exist_ok=True)
    big = Font(FONTS / "lv_font_montserrat_28.c")
    size = 40  # each pictogram centred on a 40 × 40 square
    for name, cp, col in ICONS:
        _, _, w, _, ox, _ = big.glyphs[big.glyph_id(cp)]
        alpha = [[0.0] * size for _ in range(size)]
        top = (size - big.line_height) // 2
        big.draw(alpha, cp, (size - w) // 2 - ox, top)
        png(OUT / f"{name}.png", tint(alpha, [[col] * size for _ in range(size)]))

    # the whole line, as update_menu_icons() writes it (two spaces apart), 14 px, ×2
    small = Font(FONTS / "lv_font_montserrat_14.c")
    pieces: list[tuple[str, int]] = []
    for name, cp, col in ICONS:
        text = chr(cp) + (" " + NUMBERS[name] if name in NUMBERS else "")
        pieces += [(text, col), ("  ", 0)]
    width = sum(
        sum(small.glyphs[small.glyph_id(ord(ch))][1] for ch in t) for t, _ in pieces
    )
    w, h = (width + 8) // 16 + 8, small.line_height + 4
    alpha = [[0.0] * w for _ in range(h)]
    colors = [[0] * w for _ in range(h)]
    x = 4
    for text, col in pieces:
        for ch in text:
            before = [row[:] for row in alpha]
            step = small.draw(alpha, ord(ch), x, 2)
            for r in range(h):
                for c in range(w):
                    if alpha[r][c] != before[r][c]:
                        colors[r][c] = col
            x += step
    line = tint(alpha, colors)
    for name, png_name, col in CLIENTS:
        rows = client_rows(name)
        pad = (size - 2 * len(rows)) // 2
        pic = [[0] * size for _ in range(size)]
        for y, row in enumerate(rows):
            for x, ch in enumerate(row):
                if ch == "#":
                    for dy in (0, 1):
                        for dx in (0, 1):
                            pic[pad + 2 * y + dy][pad + 2 * x + dx] = col
        png(OUT / f"{png_name}.png", pic)
    png(
        OUT / "line.png", [[p for p in r for _ in (0, 1)] for r in line for _ in (0, 1)]
    )
    print(
        f"OK: {len(ICONS)} pictograms, {len(CLIENTS)} client icons + line.png in {OUT.relative_to(ROOT)}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
