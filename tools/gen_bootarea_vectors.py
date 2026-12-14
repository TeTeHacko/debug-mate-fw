#!/usr/bin/env python3
"""Generate tests/vectors/bootarea: the shared test vectors of the boot area update checks.

    tools/build.sh && tools/gen_bootarea_vectors.py [build/bootloader/bootloader.bin]

The bootloader images are mutations of one real build (its generation-2 image); the partition tables
are the released layouts (A: v0.1.0 / v0.2.0, B: v0.3.0 and later, the same bytes as gen_esp32part writes
from partitions.csv) and broken variants of B. vectors.json holds the expected result of every check and
of the commit plans. The vectors are frozen inputs: tests/native, tests/tools/test_bootarea.py and the
Rust crate's tests read them and must agree — run this only when the checks' rules change.
Standard library only.
"""

from __future__ import annotations

import json
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dmbootarea as ba

OUT = Path(__file__).resolve().parent.parent / "tests" / "vectors" / "bootarea"
REF = {"spi_mode": 2, "spi_speed_size": 0x3F, "chip_rev": 2}
P = ba.Part


def mutate(img: bytes, at: int, value: int) -> bytes:
    b = bytearray(img)
    b[at] = value
    return bytes(b)


def first_segment(img: bytes) -> tuple[int, int]:
    return 24 + 8, struct.unpack_from("<I", img, 28)[0]


def segment(img: bytes, n: int) -> int:
    off = 24
    for _ in range(n):
        off += 8 + struct.unpack_from("<I", img, off + 4)[0]
    return off


def bootloaders(good: bytes) -> dict[str, bytes]:
    seg2 = segment(good, 2)
    d2 = seg2 + 8
    # two bit flips in the same bit of two data bytes: the XOR checksum stays valid, the SHA-256 does not (E4)
    e4 = bytearray(good)
    e4[d2 + 10] ^= 0x10
    e4[d2 + 20] ^= 0x10
    bad_sum = bytearray(good)
    bad_sum[d2 + 10] ^= 0x10
    seg1 = segment(good, 1)
    bad_seg = bytearray(good)
    struct.pack_into(
        "<I", bad_seg, seg1, 0x3C000000
    )  # the flash cache window, not the bootloader's RAM
    nodesc = bytearray(good)
    nodesc[first_segment(good)[0]] = 0
    total = ba.bl_measure(good)
    assert total == len(good)
    nohash = bytearray(good[: total - 32])
    nohash[23] = 0
    return {
        "bl_good": good,
        "bl_gen3": ba.patch_bootloader(good, 3),
        "bl_gen1": ba.patch_bootloader(good, 1),
        "bl_empty": b"",
        "bl_truncated": good[:-40],
        "bl_trailing": good + b"\0" * 16,
        "bl_too_big": good + b"\xff" * (0x8100 - len(good)),
        "bl_wrong_magic": mutate(good, 0, 0xE8),
        "bl_wrong_chip": mutate(good, 12, 5),
        "bl_other_rev": mutate(
            mutate(good, 15, 0x05), 16, 0
        ),  # min revision 5: this chip (2) is below it
        "bl_flash_mode": mutate(good, 2, 0),
        "bl_flash_size": mutate(good, 3, 0x2F),
        "bl_bad_segment": bytes(bad_seg),
        "bl_bad_checksum": bytes(bad_sum),
        "bl_bad_sha": bytes(e4),
        "bl_no_hash": bytes(nohash),
        "bl_no_desc": ba.patch_bootloader(bytes(nodesc)),
    }


def tables() -> dict[str, bytes]:
    fixed = list(ba.LAYOUT_A[:5])
    storage_a = P(1, 0x81, 0x720000, 0xE0000, 0, "storage")
    storage_b = P(1, 0x81, 0x720000, 0xC0000, 0, "storage")
    core = P(1, 3, 0x7E0000, 0x20000, 0, "coredump")
    a = fixed + [storage_a]
    b = fixed + [storage_b, core]

    t: dict[str, bytes] = {
        "table_A": ba.pack_table(a),
        "table_B": ba.pack_table(b),
        "table_B_no_storage": ba.pack_table(fixed + [core]),
        "table_two_coredump": ba.pack_table(
            fixed
            + [
                P(1, 0x81, 0x720000, 0x80000, 0, "storage"),
                P(1, 3, 0x7A0000, 0x20000, 0, "core1"),
                P(1, 3, 0x7C0000, 0x20000, 0, "core2"),
            ]
        ),
        "table_moved_ota1": ba.pack_table(
            fixed[:4] + [P(0, 0x11, 0x3C0000, 0x360000, 0, "ota_1"), storage_b, core]
        ),
        "table_nvs_resized": ba.pack_table(
            [P(1, 2, 0x9000, 0x4000, 0, "nvs")] + fixed[1:] + [storage_b, core]
        ),
        "table_otadata_flags": ba.pack_table(
            fixed[:1]
            + [P(1, 0, 0xF000, 0x2000, 1, "otadata")]
            + fixed[2:]
            + [storage_b, core]
        ),
        "table_overlap": ba.pack_table(
            fixed + [P(1, 0x81, 0x700000, 0x100000, 0, "storage"), core]
        ),
        "table_in_staging": ba.pack_table(
            fixed + [storage_b, core, P(1, 0x81, 0x13000, 0x1000, 0, "scratch")]
        ),
        "table_in_boot_area": ba.pack_table(
            fixed + [storage_b, core, P(1, 0x81, 0x8000, 0x1000, 0, "scratch")]
        ),
        "table_dup_label": ba.pack_table(
            fixed + [storage_b, P(1, 3, 0x7E0000, 0x20000, 0, "storage")]
        ),
        "table_empty_label": ba.pack_table(
            fixed + [storage_b, P(1, 3, 0x7E0000, 0x20000, 0, "")]
        ),
        "table_range": ba.pack_table(
            fixed + [P(1, 0x81, 0x7F0000, 0x20000, 0, "storage")]
        ),
        "table_align": ba.pack_table(
            fixed + [P(1, 0x81, 0x720800, 0xC0000, 0, "storage"), core]
        ),
        "table_app_align": ba.pack_table(
            fixed + [storage_b, core, P(0, 0x20, 0x7D0000 - 0x8000, 0x8000, 0, "test")]
        ),
        "table_no_md5": ba.pack_table(b, md5=False),
        "table_torn_two_entries": ba.pack_table(b[:2], md5=False),
        "table_empty": b"\xff" * 0xC00,
    }
    bad_md5 = bytearray(ba.pack_table(b))
    bad_md5[len(b) * 32 + 20] ^= 0xFF
    t["table_bad_md5"] = bytes(bad_md5)
    t["table_bad_magic"] = mutate(ba.pack_table(b), 0, 0x00)
    t["table_after_md5"] = ba.pack_table(b)[: (len(b) + 1) * 32] + ba.pack_table(
        [P(1, 0x81, 0x700000, 0x1000, 0, "late")], md5=False
    )
    return t


def main() -> None:
    src = Path(sys.argv[1] if len(sys.argv) > 1 else "build/bootloader/bootloader.bin")
    good = src.read_bytes()
    OUT.mkdir(parents=True, exist_ok=True)
    vec: dict = {
        "ref": REF,
        "bootloaders": [],
        "tables": [],
        "compat": [],
        "plans": {"bootloader": [], "table": []},
    }
    for name, img in bootloaders(good).items():
        (OUT / f"{name}.bin").write_bytes(img)
        err, info = ba.bl_check(
            img, REF["spi_mode"], REF["spi_speed_size"], REF["chip_rev"]
        )
        e: dict = {"file": f"{name}.bin", "err": err}
        if info.length:
            e.update(
                length=info.length, generation=info.generation, sha256=info.sha256.hex()
            )
        vec["bootloaders"].append(e)
    parsed = {}
    for name, raw in tables().items():
        (OUT / f"{name}.bin").write_bytes(raw)
        err, t = ba.table_parse(raw)
        parsed[name] = (err, t)
        te: dict = {"file": f"{name}.bin", "err": err}
        if err == "OK":
            te.update(n=len(t.parts), md5=t.md5.hex())
        vec["tables"].append(te)

    def compat(cur: str, new: str, need_storage: bool) -> None:
        ce, ct = parsed[cur]
        ne, nt = parsed[new]
        assert ce == "OK"
        if ne != "OK":
            return  # a table that does not parse never reaches the compatibility rules
        err, erase = ba.table_compat(ct, nt, need_storage)
        vec["compat"].append(
            {
                "cur": f"{cur}.bin",
                "new": f"{new}.bin",
                "need_storage": need_storage,
                "err": err,
                "erase": erase,
            }
        )

    for new in parsed:
        for cur in ("table_B", "table_A"):
            compat(cur, new, False)
        compat("table_B", new, True)
    for length in (22368, 0x7000, 0x8000, 0x1000, 0x1200, 0x300):
        p = ba.plan_bootloader(length)
        vec["plans"]["bootloader"].append({"length": length, **p})
    for erase in (
        [],
        [(0x720000, 0xC0000), (0x7E0000, 0x20000)],
        [(0x720000, 0xE0000)],
    ):
        p = ba.plan_table(erase)
        vec["plans"]["table"].append({"erase": erase, **p})
    (OUT / "vectors.json").write_text(json.dumps(vec, indent=1) + "\n")
    print(
        f"{len(vec['bootloaders'])} bootloaders, {len(vec['tables'])} tables, {len(vec['compat'])} compat cases"
    )


if __name__ == "__main__":
    main()
