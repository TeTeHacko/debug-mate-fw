"""dmbootarea — the checks of the boot area update (bootloader image, partition table), in Python.

The same rules as components/dm_core/src/dm_bootarea.c (docs/design/bootloader-ota.md, 4.2 and 5.1),
kept in step by tests/vectors/bootarea (run by tests/native, tests/tools/test_bootarea.py and, on the
Rust branch, crates/dm-core). dmctl update --bootloader checks on the host before it sends anything, and
bench_test.py builds the images it needs (patch_bootloader).

Standard library only.
"""

from __future__ import annotations

import hashlib
import struct
from dataclasses import dataclass, field

BL_MAX = 0x8000
TABLE_ADDR = 0x8000
TABLE_SIZE = 0x1000
TABLE_MAX_LEN = 0xC00
SECTOR = 0x1000
FLASH_SIZE = 0x800000
STAGE_START = 0x12000
STAGE_TABLE = 0x17000
STAGE_BL = 0x18000
STAGE_END = 0x20000
MIN_GENERATION = 2
ENTRY = 32
MAX_PARTS = 95

# dm_ba_err_t, in the same order
ERRORS = [
    "OK",
    "BL_SIZE",
    "BL_MAGIC",
    "BL_CHIP",
    "BL_FLASHMODE",
    "BL_SEGMENT",
    "BL_CHECKSUM",
    "BL_NOHASH",
    "BL_SHA",
    "BL_NODESC",
    "BL_GENERATION",
    "T_FORMAT",
    "T_NOMD5",
    "T_MD5",
    "T_RANGE",
    "T_ALIGN",
    "T_OVERLAP",
    "T_LABEL",
    "T_FIXED",
    "T_RESERVED",
    "T_COREDUMP",
    "T_STORAGE",
    "T_CURRENT",
]
ERR = {n: i for i, n in enumerate(ERRORS)}
RULE = {
    "T_FORMAT": 1,
    "T_NOMD5": 1,
    "T_MD5": 1,
    "T_RANGE": 1,
    "T_ALIGN": 1,
    "T_OVERLAP": 1,
    "T_LABEL": 1,
    "T_FIXED": 2,
    "T_RESERVED": 3,
    "T_COREDUMP": 4,
    "T_STORAGE": 4,
}

_IRAM = (0x403C0000, 0x403E0000)
_DRAM = (0x3FCE0000, 0x3FD00000)
_DESC_MAGIC = 0x50
_DESC_SIZE = 80


class BootAreaError(Exception):
    def __init__(self, name: str, text: str = ""):
        super().__init__(f"{name}: {text}" if text else name)
        self.name = name


# ── bootloader image ──


def _in(addr: int, length: int, lo: int, hi: int) -> bool:
    return lo <= addr <= hi and length <= hi - addr


def bl_measure(img: bytes) -> int | None:
    """The image's own length (header + segments + checksum + appended hash), or None."""
    if len(img) < 24 or img[0] != 0xE9 or img[1] == 0 or img[1] > 16:
        return None
    off = 24
    for _ in range(img[1]):
        if off + 8 > len(img):
            return None
        n = struct.unpack_from("<I", img, off + 4)[0]
        if n > BL_MAX or off + 8 + n > len(img):
            return None
        off += 8 + n
    end = (off + 16) & ~15
    if img[23] == 1:
        end += 32
    return end if end <= len(img) and end <= BL_MAX else None


@dataclass
class BlInfo:
    length: int = 0
    generation: int = 0
    idf_ver: str = ""
    sha256: bytes = b""


def bl_check(
    img: bytes, spi_mode: int, spi_speed_size: int, chip_rev: int
) -> tuple[str, BlInfo]:
    """4.2: the name of the first failed check ("OK" = acceptable) and what the image says about itself."""
    info = BlInfo()
    if len(img) < 24 or len(img) > BL_MAX:
        return "BL_SIZE", info
    if img[0] != 0xE9:
        return "BL_MAGIC", info
    chip, _ = struct.unpack_from("<HB", img, 12)
    if (
        chip != 9
        or not struct.unpack_from("<H", img, 15)[0]
        <= chip_rev
        <= struct.unpack_from("<H", img, 17)[0]
    ):
        return "BL_CHIP", info
    if img[2] != spi_mode or img[3] != spi_speed_size:
        return "BL_FLASHMODE", info
    total = bl_measure(img)
    if total is None or total != len(img):
        return "BL_SIZE", info
    off = 24
    csum = 0xEF
    first: tuple[int, int] = (0, 0)
    bad = ""
    entry = struct.unpack_from("<I", img, 4)[0]
    if not _in(entry, 0, *_IRAM):
        bad = "BL_SEGMENT"
    for i in range(img[1]):
        addr, n = struct.unpack_from("<II", img, off)
        if not _in(addr, n, *_IRAM) and not _in(addr, n, *_DRAM):
            bad = "BL_SEGMENT"
        if i == 0:
            first = (off + 8, n)
        for b in img[off + 8 : off + 8 + n]:
            csum ^= b
        off += 8 + n
    padded = (off + 16) & ~15
    info.length = len(img)
    info.sha256 = hashlib.sha256(img).digest()
    has_desc = first[1] >= _DESC_SIZE and img[first[0]] == _DESC_MAGIC
    if has_desc:
        info.generation = struct.unpack_from("<I", img, first[0] + 4)[0]
        info.idf_ver = (
            img[first[0] + 8 : first[0] + 40].split(b"\0")[0].decode("ascii", "replace")
        )
    if bad:
        return bad, info
    if img[padded - 1] != csum:
        return "BL_CHECKSUM", info
    if img[23] != 1:
        return "BL_NOHASH", info
    if hashlib.sha256(img[:padded]).digest() != img[padded : padded + 32]:
        return "BL_SHA", info
    if not has_desc:
        return "BL_NODESC", info
    return ("BL_GENERATION" if info.generation < MIN_GENERATION else "OK"), info


def patch_bootloader(img: bytes, generation: int | None = None) -> bytes:
    """The image with its generation changed, checksum and appended SHA-256 recomputed (the bench's
    alternate valid bootloader: the same build, one generation up)."""
    total = bl_measure(img)
    if total is None:
        raise BootAreaError("BL_SIZE", "not a bootloader image")
    b = bytearray(img[:total])
    off = 24
    first = 0
    segs = []
    for i in range(b[1]):
        n = struct.unpack_from("<I", b, off + 4)[0]
        segs.append((off + 8, n))
        if i == 0:
            first = off + 8
        off += 8 + n
    if generation is not None:
        struct.pack_into("<I", b, first + 4, generation)
    padded = (off + 16) & ~15
    csum = 0xEF
    for s, n in segs:
        for x in b[s : s + n]:
            csum ^= x
    b[padded - 1] = csum
    if b[23] == 1:
        b[padded : padded + 32] = hashlib.sha256(bytes(b[:padded])).digest()
    return bytes(b)


# ── partition table ──


@dataclass
class Part:
    type: int
    subtype: int
    offset: int
    size: int
    flags: int
    label: str


@dataclass
class Table:
    parts: list[Part] = field(default_factory=list)
    md5: bytes = b""


def pack_table(parts: list[Part], md5: bool = True) -> bytes:
    """What gen_esp32part writes: entries, the MD5 record, 0xFF to 0xC00."""
    raw = b""
    for p in parts:
        raw += struct.pack(
            "<HBBII16sI",
            0x50AA,
            p.type,
            p.subtype,
            p.offset,
            p.size,
            p.label.encode().ljust(16, b"\0"),
            p.flags,
        )
    if md5:
        raw += b"\xeb\xeb" + b"\xff" * 14 + hashlib.md5(raw).digest()
    return raw.ljust(TABLE_MAX_LEN, b"\xff")


def table_parse(raw: bytes) -> tuple[str, Table]:
    """Rule 1: the first failed check ("OK" = valid) and the table."""
    t = Table()
    n_entries = min(len(raw), TABLE_MAX_LEN) // ENTRY
    md5_at = None
    ended = False
    for i in range(n_entries):
        e = raw[i * ENTRY : (i + 1) * ENTRY]
        magic = struct.unpack_from("<H", e)[0]
        blank = magic == 0xFFFF and e[2] == 0xFF and e[3] == 0xFF
        if md5_at is not None:
            if blank:
                ended = True
                break
            return "T_FORMAT", t
        if magic == 0x50AA:
            if len(t.parts) >= MAX_PARTS:
                return "T_FORMAT", t
            ty, sub, off, size, label, flags = struct.unpack_from("<BBII16sI", e, 2)
            t.parts.append(
                Part(ty, sub, off, size, flags, label.split(b"\0")[0].decode("latin-1"))
            )
        elif magic == 0xEBEB:
            md5_at = i
            t.md5 = bytes(e[16:32])
        elif i != 0 and blank:
            ended = True
            break
        else:
            return "T_FORMAT", t
    if not ended:
        return "T_FORMAT", t
    if md5_at is None:
        return "T_NOMD5", t
    if hashlib.md5(raw[: md5_at * ENTRY]).digest() != t.md5:
        return "T_MD5", t
    for p in t.parts:
        if p.size == 0 or p.offset > FLASH_SIZE or p.size > FLASH_SIZE - p.offset:
            return "T_RANGE", t
    for p in t.parts:
        if p.offset % (0x10000 if p.type == 0 else 0x1000) or p.size % 0x1000:
            return "T_ALIGN", t
    for i, a in enumerate(t.parts):
        for b in t.parts[i + 1 :]:
            if a.offset < b.offset + b.size and b.offset < a.offset + a.size:
                return "T_OVERLAP", t
    labels = [p.label for p in t.parts]
    if "" in labels or len(set(labels)) != len(labels):
        return "T_LABEL", t
    return "OK", t


_FIXED = ("nvs", "otadata", "phy_init", "ota_0", "ota_1")


def _geom(p: Part) -> tuple[int, int, int, int]:
    return (p.type, p.subtype, p.offset, p.size)


def table_compat(
    cur: Table, neu: Table, need_storage: bool
) -> tuple[str, list[tuple[int, int]]]:
    """Rules 2–4 of `neu` against `cur`; the partitions to erase as (offset, size)."""
    by_cur = {p.label: p for p in cur.parts}
    by_new = {p.label: p for p in neu.parts}
    for name in _FIXED:
        a, b = by_cur.get(name), by_new.get(name)
        if a is None or b is None or _geom(a) != _geom(b) or a.flags != b.flags:
            return "T_FIXED", []
    for p in neu.parts:
        if p.offset < 0x9000 or (
            p.offset < STAGE_END and p.offset + p.size > STAGE_START
        ):
            return "T_RESERVED", []
    if sum(1 for p in neu.parts if p.type == 1 and p.subtype == 3) > 1:
        return "T_COREDUMP", []
    st = by_new.get("storage")
    if need_storage and (st is None or st.type != 1):
        return "T_STORAGE", []
    known = {_geom(p) for p in cur.parts}
    return "OK", [(p.offset, p.size) for p in neu.parts if _geom(p) not in known]


# ── commit plans ──


def plan_bootloader(length: int) -> dict:
    ops: list[tuple[str, int, int, int]] = [("erase", 0, 0, SECTOR)]
    sectors = (length + SECTOR - 1) // SECTOR
    for k in range(1, sectors):
        at = k * SECTOR
        ops.append(("erase", at, at, SECTOR))
        ops.append(("write", at, at, min(SECTOR, length - at)))
    first = min(length, SECTOR)
    if first > 0x100:
        ops.append(("write", 0x100, 0x100, first - 0x100))
    last = len(ops)
    ops.append(("write", 0, 0, min(first, 0x100)))
    ops.append(("verify", 0, 0, length))
    cut1 = min(1 + (sectors - 1 if sectors > 1 else 0), last)
    return {"ops": ops, "restart": 0, "cut": [1, cut1, last]}


def plan_table(erase: list[tuple[int, int]]) -> dict:
    ops: list[tuple[str, int, int, int]] = [("erase", o, 0, s) for o, s in erase]
    n = len(ops)
    ops.append(("erase", TABLE_ADDR, 0, TABLE_SIZE))
    ops.append(("write", TABLE_ADDR + ENTRY, ENTRY, TABLE_SIZE - ENTRY))
    ops.append(("write", TABLE_ADDR, 0, ENTRY))
    ops.append(("verify", TABLE_ADDR, 0, TABLE_SIZE))
    return {"ops": ops, "restart": n, "cut": [n, n + 1, n + 2]}


# The released layouts (docs/design/bootloader-ota.md section 3): A = v0.1.0 / v0.2.0, B = v0.3.0 and later.
_FIXED_PARTS = [
    Part(1, 2, 0x9000, 0x6000, 0, "nvs"),
    Part(1, 0, 0xF000, 0x2000, 0, "otadata"),
    Part(1, 1, 0x11000, 0x1000, 0, "phy_init"),
    Part(0, 0x10, 0x20000, 0x380000, 0, "ota_0"),
    Part(0, 0x11, 0x3A0000, 0x380000, 0, "ota_1"),
]
LAYOUT_A = [*_FIXED_PARTS, Part(1, 0x81, 0x720000, 0xE0000, 0, "storage")]
LAYOUT_B = [
    *_FIXED_PARTS,
    Part(1, 0x81, 0x720000, 0xC0000, 0, "storage"),
    Part(1, 3, 0x7E0000, 0x20000, 0, "coredump"),
]
KNOWN_LAYOUTS = {"A": LAYOUT_A, "B": LAYOUT_B}


def known_md5s() -> dict[str, bytes]:
    return {k: table_parse(pack_table(v))[1].md5 for k, v in KNOWN_LAYOUTS.items()}


def table_check_host(neu: Table, need_storage: bool) -> str:
    """Rules 2–4 without the table in flash (the host only knows its MD5): the five fixed partitions
    must be the released ones (they are the same in every released layout), as for table_compat."""
    return table_compat(Table(list(_FIXED_PARTS)), neu, need_storage)[0]


def storage_lost(cur_md5: bytes, neu: Table) -> bool:
    """Would the update erase `storage` (the Rust firmware's settings)? Unknown current layout: yes."""
    kind = table_kind(cur_md5, known_md5s())
    if kind not in KNOWN_LAYOUTS:
        return True
    old = {p.label: p for p in KNOWN_LAYOUTS[kind]}.get("storage")
    new = {p.label: p for p in neu.parts}.get("storage")
    return old is None or new is None or _geom(old) != _geom(new)


def table_kind(md5: bytes, known: dict[str, bytes]) -> str:
    """ "A" / "B" / "unknown" / "invalid" for a table's MD5 against {name: md5} of the released tables."""
    if not any(md5):
        return "invalid"
    for name, m in known.items():
        if m == md5:
            return name
    return "unknown"


def _main(argv: list[str]) -> int:
    """dmbootarea.py bootloader FILE [--min-generation N] | table FILE: what the release workflows check
    on the files they are about to publish (exit 1 = refused)."""
    import argparse

    ap = argparse.ArgumentParser(description=_main.__doc__)
    ap.add_argument("kind", choices=("bootloader", "table"))
    ap.add_argument("file")
    ap.add_argument("--min-generation", type=int, default=MIN_GENERATION)
    a = ap.parse_args(argv)
    data = open(a.file, "rb").read()  # noqa: SIM115 — a one-shot CLI
    if a.kind == "table":
        err, t = table_parse(data)
        if err == "OK":
            err = table_check_host(t, True)
        print(
            f"{a.file}: {err}"
            + (
                f" (table {table_kind(t.md5, known_md5s())}, MD5 {t.md5.hex()})"
                if err == "OK"
                else ""
            )
        )
        return 0 if err == "OK" else 1
    if len(data) < 24:
        print(f"{a.file}: too short")
        return 1
    # the flash mode of the image is its own: the check here is the image's structure and its generation
    err, info = bl_check(data, data[2], data[3], struct.unpack_from("<H", data, 15)[0])
    if err == "BL_GENERATION":
        err = "OK" if info.generation >= a.min_generation else err
    print(
        f"{a.file}: {err}, generation {info.generation}, ESP-IDF {info.idf_ver}, sha256 {info.sha256.hex()}"
    )
    return 0 if err == "OK" and info.generation >= a.min_generation else 1


if __name__ == "__main__":
    import sys

    sys.exit(_main(sys.argv[1:]))
