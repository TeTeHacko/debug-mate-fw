"""tools/bootarea_rom.py: the checks and the commit order, on a simulated flash with a cut at every step."""

import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(ROOT / "tools"))

import bootarea_rom as rom
import dmbootarea as ba

VEC = ROOT / "tests" / "vectors" / "bootarea"


def rd(name: str) -> bytes:
    return (VEC / name).read_bytes()


class Cut(Exception):
    pass


class FakeRom(rom.Rom):
    """A 64 KB flash image; every erase / write / seal counts as a step and raises Cut at `cut_at`."""

    def __init__(self, area: bytes, cut_at: int | None = None, corrupt_first: int = 0):
        self.flash = bytearray(b"\xff" * 0x10000)
        self.flash[: len(area)] = area
        self.cut_at = cut_at
        self.steps = 0
        self.corrupt = corrupt_first
        self.erased: list[tuple[int, int]] = []

    def _step(self) -> None:
        if self.cut_at is not None and self.steps == self.cut_at:
            raise Cut
        self.steps += 1

    def read(self, addr: int, n: int) -> bytes:
        return bytes(self.flash[addr : addr + n])

    def erase(self, addr: int, n: int) -> None:
        assert addr % 0x1000 == 0 and n % 0x1000 == 0
        self._step()
        self.erased.append((addr, n))
        if addr < 0x10000:
            self.flash[addr : addr + n] = b"\xff" * min(n, 0x10000 - addr)

    def write(self, addr: int, data: bytes) -> None:
        assert addr % 0x1000 == 0
        self._step()
        end = addr + (len(data) + 0xFFF) // 0x1000 * 0x1000
        self.flash[addr:end] = b"\xff" * (
            end - addr
        )  # a write erases the sectors it covers
        self.flash[addr : addr + len(data)] = data

    def seal(self, addr: int, data: bytes) -> None:
        self._step()
        for i, b in enumerate(data):
            self.flash[addr + i] &= b  # flash only clears bits
        if self.corrupt:
            self.corrupt -= 1
            self.flash[addr + 1] ^= 0x04  # a bit that did not take


def area(bl: bytes, table: bytes) -> bytes:
    a = bytearray(b"\xff" * 0x9000)
    a[: len(bl)] = bl
    a[0x8000 : 0x8000 + len(table)] = table
    return bytes(a)


GOOD, GEN1, GEN3 = rd("bl_good.bin"), rd("bl_gen1.bin"), rd("bl_gen3.bin")
TA, TB = rd("table_A.bin"), rd("table_B.bin")


class Commit(unittest.TestCase):
    def test_bootloader_every_cut_is_recoverable(self):
        total = FakeRom(area(GEN1, TB))
        rom.commit_bootloader(total, GEN3)
        self.assertEqual(total.read(0, len(GEN3)), GEN3)
        for n in range(total.steps + 1):
            f = FakeRom(area(GEN1, TB), cut_at=n)
            try:
                rom.commit_bootloader(f, GEN3)
            except Cut:
                pass
            # whatever is in flash now: the ROM either rejects it (no 0xE9 magic: nothing to boot, the
            # ROM download mode stays) or it is a complete bootloader
            first = f.flash[0]
            whole = (
                bytes(f.flash[: len(GEN3)]) == GEN3
                or bytes(f.flash[: len(GEN1)]) == GEN1
            )
            self.assertTrue(
                first != 0xE9 or whole,
                f"cut at step {n}: a torn image with a magic byte",
            )
            # and running it again always ends complete
            f.cut_at = None
            rom.commit_bootloader(f, GEN3)
            self.assertEqual(bytes(f.flash[: len(GEN3)]), GEN3)

    def test_table_every_cut_is_recoverable(self):
        _, tb = ba.table_parse(TB)
        _, ta = ba.table_parse(TA)
        _, erase = ba.table_compat(ta, tb, False)
        total = FakeRom(area(GEN3, TA))
        rom.commit_table(total, TB, [])
        self.assertEqual(total.read(0x8000, 0xC00), TB)
        for n in range(total.steps + 1):
            f = FakeRom(area(GEN3, TA), cut_at=n)
            try:
                rom.commit_table(f, TB, [])
            except Cut:
                pass
            err, _ = ba.table_parse(bytes(f.flash[0x8000:0x9000]))
            now = bytes(f.flash[0x8000:0x8C00])
            self.assertTrue(
                err != "OK" or now in (TA, TB),
                f"cut at step {n}: a torn table passes ({err})",
            )
            f.cut_at = None
            rom.commit_table(f, TB, [])
            self.assertEqual(bytes(f.flash[0x8000:0x8C00]), TB)
        self.assertEqual(erase[0][0], 0x720000)

    def test_retry_on_a_bit_that_did_not_take(self):
        f = FakeRom(area(GEN1, TB), corrupt_first=2)
        rom.commit_bootloader(
            f, GEN3
        )  # the first two attempts read back wrong, the third is right
        self.assertEqual(bytes(f.flash[: len(GEN3)]), GEN3)
        f = FakeRom(area(GEN1, TB), corrupt_first=3)
        with self.assertRaises(OSError):
            rom.commit_bootloader(f, GEN3)


class Plan(unittest.TestCase):
    def test_noop_and_normal(self):
        p = rom.plan(area(GOOD, TB), 2, GOOD, TB, False, False)
        self.assertEqual((p["bootloader"], p["table"]), (None, None))
        p = rom.plan(area(GEN1, TA), 2, GOOD, TB, False, False)
        self.assertEqual(p["bootloader"], GOOD)
        raw, erase = p["table"]
        self.assertEqual(raw, TB)
        self.assertEqual([e[0] for e in erase], [0x720000, 0x7E0000])

    def test_refusals(self):
        a = area(GOOD, TB)
        for name, msg in (
            ("bl_bad_sha.bin", "BL_SHA"),
            ("bl_gen1.bin", "BL_GENERATION"),
            ("bl_wrong_chip.bin", "BL_CHIP"),
        ):
            with self.assertRaisesRegex(rom.Refused, msg):
                rom.plan(a, 2, rd(name), None, False, False)
        for name in (
            "table_moved_ota1.bin",
            "table_overlap.bin",
            "table_in_staging.bin",
            "table_bad_md5.bin",
        ):
            with self.assertRaises(rom.Refused, msg=name):
                rom.plan(a, 2, None, rd(name), False, False)

    def test_downgrade_needs_force(self):
        a = area(GEN3, TB)
        with self.assertRaisesRegex(rom.Refused, "downgrade"):
            rom.plan(a, 2, GOOD, None, False, False)
        self.assertEqual(rom.plan(a, 2, GOOD, None, False, True)["bootloader"], GOOD)

    def test_rust_storage_needs_force(self):
        a = area(GOOD, TA)
        with self.assertRaisesRegex(rom.Refused, "storage"):
            rom.plan(a, 2, None, TB, True, False)
        self.assertIsNotNone(rom.plan(a, 2, None, TB, True, True)["table"])
        self.assertIsNotNone(
            rom.plan(a, 2, None, TB, False, False)["table"]
        )  # C: nothing lost

    def test_torn_table_is_rewritten_without_erasing(self):
        a = bytearray(area(GOOD, TB))
        a[0x8000:0x8002] = b"\xff\xff"
        p = rom.plan(bytes(a), 2, None, TB, False, False)
        self.assertEqual(p["table"], (TB, []))

    def test_unreadable_bootloader_is_replaced(self):
        p = rom.plan(b"\xff" * 0x9000, 2, GOOD, None, False, False)
        self.assertEqual(p["bootloader"], GOOD)


if __name__ == "__main__":
    unittest.main()
