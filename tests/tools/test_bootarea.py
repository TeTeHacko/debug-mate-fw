"""tools/dmbootarea.py over the vectors shared with dm_core's C tests (tests/native/test_bootarea.cpp)."""

import json
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(ROOT / "tools"))

import dmbootarea as ba

VEC = ROOT / "tests" / "vectors" / "bootarea"
V = json.loads((VEC / "vectors.json").read_text())


def rd(name: str) -> bytes:
    return (VEC / name).read_bytes()


class Vectors(unittest.TestCase):
    def test_bootloaders(self):
        r = V["ref"]
        for e in V["bootloaders"]:
            err, info = ba.bl_check(
                rd(e["file"]), r["spi_mode"], r["spi_speed_size"], r["chip_rev"]
            )
            self.assertEqual(err, e["err"], e["file"])
            if "length" in e:
                self.assertEqual(
                    (info.length, info.generation, info.sha256.hex()),
                    (e["length"], e["generation"], e["sha256"]),
                    e["file"],
                )

    def test_tables(self):
        for e in V["tables"]:
            err, t = ba.table_parse(rd(e["file"]))
            self.assertEqual(err, e["err"], e["file"])
            if err == "OK":
                self.assertEqual(
                    (len(t.parts), t.md5.hex()), (e["n"], e["md5"]), e["file"]
                )

    def test_compat(self):
        for e in V["compat"]:
            _, cur = ba.table_parse(rd(e["cur"]))
            _, new = ba.table_parse(rd(e["new"]))
            err, erase = ba.table_compat(cur, new, e["need_storage"])
            self.assertEqual(err, e["err"], (e["cur"], e["new"]))
            if err == "OK":
                self.assertEqual(
                    [list(x) for x in erase], e["erase"], (e["cur"], e["new"])
                )

    def test_plans(self):
        for e in V["plans"]["bootloader"]:
            p = ba.plan_bootloader(e["length"])
            self.assertEqual([list(o) for o in p["ops"]], e["ops"], e["length"])
            self.assertEqual((p["restart"], p["cut"]), (e["restart"], e["cut"]))
        for e in V["plans"]["table"]:
            p = ba.plan_table([tuple(x) for x in e["erase"]])
            self.assertEqual([list(o) for o in p["ops"]], e["ops"])
            self.assertEqual((p["restart"], p["cut"]), (e["restart"], e["cut"]))


class Helpers(unittest.TestCase):
    def test_pack_matches_idf(self):
        # the table the build writes from partitions.csv (the same bytes as gen_esp32part)
        _, b = ba.table_parse(rd("table_B.bin"))
        self.assertEqual(ba.pack_table(b.parts)[:0xC00], rd("table_B.bin")[:0xC00])

    def test_patch_keeps_valid(self):
        img = rd("bl_good.bin")
        self.assertEqual(ba.patch_bootloader(img), img)
        e, i = ba.bl_check(ba.patch_bootloader(img, 7), 2, 0x3F, 2)
        self.assertEqual((e, i.generation), ("OK", 7))

    def test_kind(self):
        a = ba.table_parse(rd("table_A.bin"))[1].md5
        b = ba.table_parse(rd("table_B.bin"))[1].md5
        self.assertEqual(ba.table_kind(a, {"A": a, "B": b}), "A")
        self.assertEqual(ba.table_kind(bytes(16), {"A": a}), "invalid")
        self.assertEqual(ba.table_kind(b, {"A": a}), "unknown")


if __name__ == "__main__":
    unittest.main()
