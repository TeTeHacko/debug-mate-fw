#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow==13.0.0"]
# ///
"""gen_rust_fonts — Montserrat 14/20/28/48 as Rust tables for crates/dm-ui.

    tools/gen_rust_fonts.py [--ttf FILE]             # writes crates/dm-ui/src/fonts/montserrat_<size>.rs
    tools/gen_rust_fonts.py --check [--ttf FILE]     # regenerates in memory, fails if the committed files differ
    tools/gen_rust_fonts.py --compare-lvgl [--ttf FILE]
                                                     # metrics and pixels vs LVGL's built-in font C files

The TTF is LVGL's own Montserrat-Medium.ttf (SIL OFL 1.1, main/fonts/OFL-Montserrat.txt): --ttf, the
DM_MONTSERRAT_TTF environment variable, or the default below (present after any ESP-IDF build of the
C firmware; CI has none, so --check is a local step). ASCII 0x20..0x7E plus ° ± µ · are rasterized
exactly like tools/gen_font_extra.py does (4 bpp, LVGL's lv_font_fmt_txt layout: adv_w in 1/16 px,
glyph bitmaps byte-aligned, pixels continuous across rows, high nibble first).
"""

from __future__ import annotations

import argparse
import importlib.util
import os
import re
import sys
from pathlib import Path

from PIL import ImageFont

ROOT = Path(__file__).resolve().parents[1]

# Reuse the rasterizer of the C fallback-glyph generator (`glyph`, `pack4`, SIZES).
_spec = importlib.util.spec_from_file_location(
    "gen_font_extra", ROOT / "tools/gen_font_extra.py"
)
assert _spec and _spec.loader
_extra = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_extra)
glyph, pack4, SIZES = _extra.glyph, _extra.pack4, _extra.SIZES

DEFAULT_TTF = (
    ROOT
    / "managed_components/lvgl__lvgl/scripts/generators/built_in_font/Montserrat-Medium.ttf"
)
OUT_DIR = ROOT / "crates/dm-ui/src/fonts"
CHARS = [chr(c) for c in range(0x20, 0x7F)] + list("°±µ·…←→")  # sorted by code point


def builtin_metrics(lvgl: Path, size: int) -> dict[str, int]:
    """`line_height` / `base_line` of LVGL's built-in font."""
    src = (lvgl / f"src/font/lv_font_montserrat_{size}.c").read_text()
    return {
        k: int(v) for k, v in re.findall(r"\.(line_height|base_line) = (-?\d+)", src)
    }


# LVGL symbols (Font Awesome 5 Free, SIL OFL 1.1 / icons CC BY 4.0) the UI draws, per size: taken
# from LVGL's built-in font C file as they are (descriptors and 4 bpp bitmaps), so they match the C
# firmware pixel for pixel. 14 px: the menu's PC status line (dm_pcbar, docs/USAGE.md).
SYMBOLS: dict[int, dict[int, str]] = {
    14: {
        0xF008: "VIDEO",
        0xF00B: "LIST",
        0xF013: "SETTINGS",
        0xF019: "DOWNLOAD",
        0xF01C: "DRIVE",
        0xF021: "REFRESH",
        0xF06E: "EYE_OPEN",
        0xF071: "WARNING",
        0xF074: "SHUFFLE",
        0xF093: "UPLOAD",
        0xF11C: "KEYBOARD",
        0xF287: "USB",
        0xF304: "EDIT",
    },
}


def lvgl_symbols(lvgl: Path, size: int) -> list[tuple[str, dict, bytes]]:
    """[(char, glyph, its bitmap bytes)] of SYMBOLS[size] from lv_font_montserrat_<size>.c."""
    src = (lvgl / f"src/font/lv_font_montserrat_{size}.c").read_text()
    dsc = re.findall(
        r"\{\.bitmap_index = (\d+), \.adv_w = (\d+), \.box_w = (\d+), \.box_h = (\d+), "
        r"\.ofs_x = (-?\d+), \.ofs_y = (-?\d+)\}",
        src,
    )
    bm = bytes(
        int(b, 16)
        for b in re.findall(
            r"0x([0-9a-f]{2})", src.split("glyph_bitmap[] = {")[1].split("};")[0]
        )
    )
    sparse = [
        int(x, 16)
        for x in re.findall(
            r"0x[0-9a-f]+", src.split("unicode_list_1[] = {")[1].split("};")[0]
        )
    ]
    start, gid0 = map(
        int,
        re.findall(
            r"\.range_start = (\d+), \.range_length = \d+, \.glyph_id_start = (\d+),\s*"
            r"\.unicode_list = unicode_list_1",
            src,
        )[0],
    )
    out = []
    for cp in SYMBOLS.get(size, {}):
        bi, adv, bw, bh, ox, oy = map(int, dsc[gid0 + sparse.index(cp - start)])
        g = {"adv_w": adv, "box_w": bw, "box_h": bh, "ofs_x": ox, "ofs_y": oy}
        out.append((chr(cp), g, bm[bi : bi + (bw * bh + 1) // 2]))
    return out


def render(
    ttf: Path, size: int
) -> tuple[dict[str, int], list[tuple[str, dict, int]], bytes]:
    """(metrics, [(char, glyph, bitmap offset)], packed bitmap) of one size."""
    font = ImageFont.truetype(str(ttf), size)
    # Pillow's advance at the target size is hinted (±1/16 px off LVGL's in ~10 % of the glyphs);
    # LVGL's are the unhinted design advances, so measure at 64x and scale down.
    big = ImageFont.truetype(str(ttf), size * 64)
    bitmap = b""
    glyphs = []
    for ch in CHARS:
        g = glyph(font, ch)
        g["adv_w"] = round(big.getlength(ch) * 16 / 64)
        glyphs.append((ch, g, len(bitmap)))
        bitmap += pack4(g["px"])
    for ch, g, bits in lvgl_symbols(
        ttf.parents[3], size
    ):  # code points above the rest: still sorted
        glyphs.append((ch, g, len(bitmap)))
        bitmap += bits
    return builtin_metrics(ttf.parents[3], size), glyphs, bitmap


def tabular_adv(glyphs: list) -> int:
    """The one advance (1/16 px) that every digit gets: the widest of `0`..`9`.

    Proportional Montserrat digits are 17.8 px ('1') to 32.1 px ('0') wide at 48 px, so a changing
    number moves its unit left and right. The Rust font lays every digit out in this
    one cell instead, its ink centred; the bitmaps stay proportional ones.
    """
    return max(g["adv_w"] for ch, g, _ in glyphs if "0" <= ch <= "9")


def rust(size: int, metrics: dict[str, int], glyphs: list, bitmap: bytes) -> str:
    out = [
        "//! Generated by `tools/gen_rust_fonts.py` — do not edit.",
        "//!",
        f"//! Montserrat Medium {size} px, 4 bpp, in LVGL's layout, rasterized from the",
        "//! `Montserrat-Medium.ttf` of LVGL's built-in font generator.",
        "//! Montserrat (c) The Montserrat Project Authors, SIL Open Font License 1.1",
        "//! (`main/fonts/OFL-Montserrat.txt`).",
        *(
            [
                "//! The LVGL symbols (`LV_SYMBOL_*`) are Font Awesome 5 Free (SIL OFL 1.1, icons CC BY 4.0),",
                f"//! copied from LVGL's `lv_font_montserrat_{size}.c` as they are.",
            ]
            if size in SYMBOLS
            else []
        ),
        "",
        "use super::{Font, Glyph};",
        "",
        f"/// Montserrat Medium {size} px: ASCII 0x20..=0x7E and `° ± µ ·`"
        + (f", and {len(SYMBOLS[size])} LVGL symbols." if size in SYMBOLS else "."),
        "pub static FONT: Font = Font {",
        f"    line_height: {metrics['line_height']},",
        f"    base_line: {metrics['base_line']},",
        "    tabular_adv_w: 0, // the digits as the TTF has them, proportional",
        "    glyphs: &GLYPHS,",
        "    bitmap: &BITMAP,",
        "};",
        "",
        "/// The same font with tabular digits: every digit `0`..=`9` is laid out in one",
        f"/// cell of {tabular_adv(glyphs)} / 16 = {tabular_adv(glyphs) / 16:.2f} px, its ink centred in it, so a number",
        "/// keeps its width — and whatever follows it does not move — as the value changes.",
        "pub static FONT_TABULAR: Font = Font {",
        f"    line_height: {metrics['line_height']},",
        f"    base_line: {metrics['base_line']},",
        f"    tabular_adv_w: {tabular_adv(glyphs)}, // the widest digit",
        "    glyphs: &GLYPHS,",
        "    bitmap: &BITMAP,",
        "};",
        "",
        "#[rustfmt::skip]",
        f"static GLYPHS: [Glyph; {len(glyphs)}] = [",
    ]
    for ch, g, off in glyphs:
        out.append(
            f"    Glyph {{ cp: 0x{ord(ch):04X}, adv_w: {g['adv_w']}, box_w: {g['box_w']}, "
            f"box_h: {g['box_h']}, ofs_x: {g['ofs_x']}, ofs_y: {g['ofs_y']}, offset: {off} }},"
            f" // {SYMBOLS.get(size, {}).get(ord(ch)) or repr(ch)}"
        )
    out += [
        "];",
        "",
        f"/// Packed 4 bpp glyph bitmaps ({len(bitmap)} bytes).",
        "#[rustfmt::skip]",
    ]
    out.append(f"static BITMAP: [u8; {len(bitmap)}] = [")
    for i in range(0, len(bitmap), 16):
        out.append("    " + ", ".join(f"0x{b:02x}" for b in bitmap[i : i + 16]) + ",")
    out += ["];", ""]
    return "\n".join(out)


def generate(ttf: Path) -> dict[Path, str]:
    return {OUT_DIR / f"montserrat_{s}.rs": rust(s, *render(ttf, s)) for s in SIZES}


def compare_lvgl(ttf: Path) -> int:
    """Every ASCII glyph against the built-in font's descriptors and bitmap."""
    lvgl = ttf.parents[3]
    bad = 0
    for size in SIZES:
        src = (lvgl / f"src/font/lv_font_montserrat_{size}.c").read_text()
        dsc = re.findall(
            r"\{\.bitmap_index = (\d+), \.adv_w = (\d+), \.box_w = (\d+), \.box_h = (\d+), "
            r"\.ofs_x = (-?\d+), \.ofs_y = (-?\d+)\}",
            src,
        )
        bm = bytes(
            int(b, 16)
            for b in re.findall(
                r"0x([0-9a-f]{2})", src.split("glyph_bitmap[] = {")[1].split("};")[0]
            )
        )
        metrics, glyphs, _ = render(ttf, size)
        ours_m = (metrics["line_height"], metrics["base_line"])
        print(f"{size}: line_height/base_line {ours_m}")
        n_metric = n_px = n_adv = 0
        worst = 0
        total = 0
        for ch, g, _ in glyphs:
            if ord(ch) > 0x7E:
                continue
            total += 1
            bi, adv, bw, bh, ox, oy = map(int, dsc[ord(ch) - 0x20 + 1])
            ours = (g["adv_w"], g["box_w"], g["box_h"], g["ofs_x"], g["ofs_y"])
            n_adv += ours[0] != adv
            if ours[1:] != (bw, bh, ox, oy):
                n_metric += 1
                print(f"  box differs {ch!r}: ours {ours} lvgl {(adv, bw, bh, ox, oy)}")
                continue
            theirs = []
            for b in bm[bi : bi + (bw * bh + 1) // 2]:
                theirs += [b >> 4, b & 15]
            d = max(
                (abs(a - b) for a, b in zip(g["px"], theirs[: bw * bh], strict=True)),
                default=0,
            )
            worst = max(worst, d)
            n_px += d > 0
        print(
            f"  {total} ASCII glyphs: {n_adv} with a different adv_w, {n_metric} with a different box/offset, "
            f"{n_px} with different pixels (worst diff {worst}/15)"
        )
        bad += n_adv
    return 1 if bad else 0


def main() -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument(
        "--ttf",
        type=Path,
        default=Path(os.environ.get("DM_MONTSERRAT_TTF", DEFAULT_TTF)),
    )
    ap.add_argument(
        "--check", action="store_true", help="fail if the committed files differ"
    )
    ap.add_argument(
        "--compare-lvgl", action="store_true", help="compare with LVGL's built-in fonts"
    )
    args = ap.parse_args()
    if not args.ttf.is_file():
        sys.exit(f"ERROR: {args.ttf} not found (--ttf / DM_MONTSERRAT_TTF)")
    if args.compare_lvgl:
        return compare_lvgl(args.ttf)
    files = generate(args.ttf)
    if args.check:
        stale = [p for p, t in files.items() if not p.exists() or p.read_text() != t]
        for p in stale:
            print(f"differs: {p.relative_to(ROOT)}", file=sys.stderr)
        return 1 if stale else 0
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    for p, t in files.items():
        p.write_text(t)
        print(f"{p.relative_to(ROOT)}: {len(t)} bytes of source")
    return 0


if __name__ == "__main__":
    sys.exit(main())
