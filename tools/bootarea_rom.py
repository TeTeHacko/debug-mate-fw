#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["esptool==5.7.0"]
# ///
"""bootarea_rom — update the boot area (bootloader at 0x0, partition table at 0x8000) over the ROM download mode.

    tools/bootarea_rom.py /dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_<MAC>-if00 \\
        [--bootloader FILE] [--table FILE] [--need-storage] [--backup FILE] [--force] [--dry-run]

What `dmctl update --bootloader --via-rom` runs (it brings the Mate into the ROM first, 1200 bps touch /
DM_REQ_BOOTLOADER) and the repair path of a boot area update that was torn. It needs nothing from the
firmware: it reads 0x0–0x8FFF, checks the new files with the same rules as the firmware does
(tools/dmbootarea.py, docs/design/bootloader-ota.md 4.2 and 5.1), writes in the order that keeps every
torn state recoverable (the bootloader's first byte / the table's first entry LAST, as one single
program; everything before leaves the ROM rejecting 0x0 resp. the rescue hook rejecting 0x8000), reads
back and resets (tools/romreset.py: the port closed first).

Exit status: 0 done (or nothing to do), 1 failed (the Mate stays in the ROM: run it again), 2 refused.
Standard library + esptool.
"""

from __future__ import annotations

import argparse
import sys
import time
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dmbootarea as ba

TRIES = 3
READ_LEN = ba.TABLE_ADDR + ba.TABLE_SIZE  # 0x0–0x8FFF


class Refused(Exception):
    pass


class Rom:
    """The flash through esptool: sector-aligned erase / write and one single-program `seal`."""

    def __init__(self, esp: Any):
        self.esp = esp

    def read(self, addr: int, n: int) -> bytes:
        from esptool.cmds import read_flash

        data = read_flash(self.esp, addr, n, no_progress=True)
        assert data is not None
        return bytes(data)

    def erase(self, addr: int, n: int) -> None:
        from esptool.cmds import erase_region

        erase_region(self.esp, addr, n)

    def write(self, addr: int, data: bytes) -> None:
        from esptool.cmds import write_flash

        write_flash(self.esp, [(addr, data)], no_progress=True)

    def seal(self, addr: int, data: bytes) -> None:
        """One page-program of ≤ 64 bytes into erased (or already matching) flash: the commit's last step."""
        assert len(data) <= 64 and addr // 256 == (addr + len(data) - 1) // 256
        self.esp.run_spiflash_command(0x06)  # write enable
        self.esp.run_spiflash_command(
            0x02, data, addr=addr, addr_len=24
        )  # page program
        for _ in range(1000):
            if not self.esp.run_spiflash_command(0x05, read_bits=8) & 1:  # WIP clear
                return
            time.sleep(0.001)
        raise OSError("the page program did not finish")


def commit_bootloader(rom: Rom, img: bytes, say: Any = print) -> None:
    """Erase sector 0 (the ROM rejects 0x0 from here), the rest, sector 0 without its magic byte, then the
    magic byte alone; read back; start over (up to TRIES) when it differs."""
    for attempt in range(1, TRIES + 1):
        rom.erase(0, ba.SECTOR)
        if len(img) > ba.SECTOR:
            rom.write(ba.SECTOR, img[ba.SECTOR :])
        first = bytearray(img[: ba.SECTOR])
        first[0] = 0xFF
        rom.write(0, bytes(first))
        rom.seal(0, img[:1])
        if rom.read(0, len(img)) == img:
            return
        say(f"  bootloader read-back differs (try {attempt}/{TRIES})")
    raise OSError("the bootloader does not verify after the retries: run this again")


def commit_table(
    rom: Rom, raw: bytes, erase: list[tuple[int, int]], say: Any = print
) -> None:
    """Erase the changed partitions, erase 0x8000, write the sector without the first entry's magic, then the
    magic alone (2 bytes); read back; retry from the erase of 0x8000."""
    page = raw.ljust(ba.TABLE_SIZE, b"\xff")
    for off, size in erase:
        rom.erase(off, size)
    for attempt in range(1, TRIES + 1):
        rom.erase(ba.TABLE_ADDR, ba.TABLE_SIZE)
        first = bytearray(page)
        first[0:2] = b"\xff\xff"
        rom.write(ba.TABLE_ADDR, bytes(first))
        rom.seal(ba.TABLE_ADDR, page[:2])
        if rom.read(ba.TABLE_ADDR, ba.TABLE_SIZE) == page:
            return
        say(f"  table read-back differs (try {attempt}/{TRIES})")
    raise OSError(
        "the partition table does not verify after the retries: run this again"
    )


def plan(
    area: bytes,
    chip_rev: int,
    bl: bytes | None,
    table: bytes | None,
    need_storage: bool,
    force: bool,
) -> dict:
    """The checks (the firmware's, 4.2 and 5.1) against `area` = flash 0x0–0x8FFF. Returns what to write:
    {"bootloader": bytes | None, "table": (bytes, erase) | None, "notes": [...]}; raises Refused."""
    notes: list[str] = []
    out: dict = {"bootloader": None, "table": None, "notes": notes}
    cur_len = ba.bl_measure(area[: ba.BL_MAX])
    cur_img = area[:cur_len] if cur_len else b""
    spi = (area[2], area[3]) if area[:1] == b"\xe9" else None
    cur_err, cur = (
        ba.bl_check(cur_img, *spi, chip_rev)
        if spi and cur_img
        else ("BL_SIZE", ba.BlInfo())
    )
    if cur_err not in ("OK", "BL_GENERATION"):
        notes.append(
            f"the bootloader in flash does not verify ({cur_err}): it will be replaced"
        )
    if bl is not None:
        ref = spi or (bl[2], bl[3])
        err, info = ba.bl_check(bl, *ref, chip_rev)
        if err != "OK":
            raise Refused(f"the new bootloader is refused: {err}")
        if cur_err in ("OK", "BL_GENERATION") and info.sha256 == cur.sha256:
            notes.append("the bootloader is already installed")
        else:
            if cur.generation > info.generation and not force:
                raise Refused(
                    f"the new bootloader is generation {info.generation}, the installed one {cur.generation}: --force to downgrade"
                )
            out["bootloader"] = bl
    if table is not None:
        err, neu = ba.table_parse(table)
        if err != "OK":
            raise Refused(
                f"the new table is refused: {err} (rule {ba.RULE.get(err, 1)})"
            )
        cerr, cur_t = ba.table_parse(
            area[ba.TABLE_ADDR : ba.TABLE_ADDR + ba.TABLE_SIZE]
        )
        if cerr == "OK":
            err, erase = ba.table_compat(cur_t, neu, need_storage)
            if err != "OK":
                raise Refused(
                    f"the new table is refused: {err} (rule {ba.RULE.get(err)})"
                )
            if cur_t.md5 == neu.md5:
                notes.append("the partition table is already installed")
            else:
                lost = [p.label for p in neu.parts if (p.offset, p.size) in erase]
                notes.append(
                    f"the table changes; erased: {', '.join(lost) or 'nothing'}"
                )
                if (
                    need_storage
                    and any(
                        p.label == "storage"
                        for p in neu.parts
                        if (p.offset, p.size) in erase
                    )
                    and not force
                ):
                    raise Refused(
                        "the update erases `storage`, the Rust firmware's settings: --force to go on"
                    )
                out["table"] = (table, erase)
        else:
            err = ba.table_check_host(neu, need_storage)
            if err != "OK":
                raise Refused(f"the new table is refused: {err}")
            notes.append(
                f"the table in flash is not valid ({cerr}): written without erasing anything"
            )
            out["table"] = (table, [])
    return out


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument(
        "port",
        help="the ROM's port, /dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_<MAC>-if00",
    )
    ap.add_argument("--bootloader", type=Path, help="bootloader.bin")
    ap.add_argument("--table", type=Path, help="partition-table.bin")
    ap.add_argument(
        "--need-storage",
        action="store_true",
        help="the firmware needs `storage` (Rust)",
    )
    ap.add_argument("--backup", type=Path, help="save flash 0x0–0x8FFF here first")
    ap.add_argument("--force", action="store_true")
    ap.add_argument(
        "--dry-run", action="store_true", help="check and say what would be written"
    )
    ap.add_argument(
        "--no-reset", action="store_true", help="leave the chip in the ROM afterwards"
    )
    ap.add_argument(
        "--break-table",
        action="store_true",
        help="TEST HOOK (the bench): erase the partition table sector, to see the bootloader's rescue "
        "hook send the chip into the ROM download mode on the next reset; restore with --table",
    )
    args = ap.parse_args(argv)
    if not args.port.startswith("/dev/serial/by-id/"):
        print("ERROR: give the port from /dev/serial/by-id/", file=sys.stderr)
        return 2
    if (
        not args.bootloader
        and not args.table
        and not args.backup
        and not args.break_table
    ):
        print(
            "ERROR: nothing to do (--bootloader / --table / --backup)", file=sys.stderr
        )
        return 2
    from esptool.cmds import attach_flash, detect_chip, run_stub

    esp = detect_chip(args.port, connect_mode="default-reset")
    try:
        esp = run_stub(esp)
        attach_flash(esp)
        rom = Rom(esp)
        chip_rev = esp.get_major_chip_version() * 100 + esp.get_minor_chip_version()
        area = rom.read(0, READ_LEN)
        if args.backup:
            args.backup.write_bytes(area)
            print(f"flash 0x0–0x{READ_LEN - 1:X} saved: {args.backup}")
        bl = args.bootloader.read_bytes() if args.bootloader else None
        table = args.table.read_bytes() if args.table else None
        if args.break_table:
            rom.erase(ba.TABLE_ADDR, ba.TABLE_SIZE)
            print("the partition table sector is erased (test hook)")
            bl = table = None
        try:
            p = plan(area, chip_rev, bl, table, args.need_storage, args.force)
        except Refused as e:
            print(f"ERROR: {e}", file=sys.stderr)
            return 2
        for n in p["notes"]:
            print(n)
        if args.dry_run:
            print(
                f"would write: {', '.join(k for k in ('bootloader', 'table') if p[k]) or 'nothing'}"
            )
            return 0
        if p["bootloader"]:
            print(f"writing the bootloader ({len(p['bootloader'])} B) …")
            commit_bootloader(rom, p["bootloader"])
            print("bootloader written and verified")
        if p["table"]:
            raw, erase = p["table"]
            print(f"writing the partition table ({len(erase)} partitions erased) …")
            commit_table(rom, raw, erase)
            print("partition table written and verified")
    except OSError as e:
        print(f"ERROR: {e}", file=sys.stderr)
        return 1
    finally:
        with_port = getattr(esp, "_port", None)
        if with_port is not None:
            with_port.close()
    if not args.no_reset:
        import romreset

        romreset.rom_reset(args.port)
        print("reset (the port closed first)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
