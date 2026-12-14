"""dmctl update --bootloader: the plan, the protocol and the self-repair against a fake Mate.

uv run --with-requirements tools/dmctl.py python -m unittest discover -s tests/tools -p 'test_dmctl_bootarea.py'
"""

from __future__ import annotations

import struct
import sys
import unittest
import unittest.mock
from pathlib import Path

import usb.core

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_dmctl import FakeMate, dmctl

ROOT = Path(__file__).resolve().parents[2]
VEC = ROOT / "tests" / "vectors" / "bootarea"
ba = dmctl.ba


def rd(n: str) -> bytes:
    return (VEC / n).read_bytes()


GOOD, GEN1, GEN3 = rd("bl_good.bin"), rd("bl_gen1.bin"), rd("bl_gen3.bin")
TA, TB = rd("table_A.bin"), rd("table_B.bin")


def info_of(bl: bytes, table: bytes, dirty: bool = False) -> dict:
    _, bi = ba.bl_check(bl, bl[2], bl[3], 0)
    _, t = ba.table_parse(table)
    return {
        "generation": bi.generation,
        "dirty": dirty,
        "idf": bi.idf_ver,
        "sha256": bi.sha256.hex(),
        "length": bi.length,
        "table_md5": t.md5,
        "table": ba.table_kind(t.md5, ba.known_md5s()),
    }


class Plan(unittest.TestCase):
    def test_up_to_date(self) -> None:
        p = dmctl.boot_plan(info_of(GOOD, TB), GOOD, TB, None, False, False)
        self.assertEqual(p["steps"], [])

    def test_gen1_a_to_gen2_b_bootloader_first(self) -> None:
        p = dmctl.boot_plan(info_of(GEN1, TA), GOOD, TB, None, False, False)
        self.assertEqual([n for n, _ in p["steps"]], ["bootloader", "table"])

    def test_only(self) -> None:
        i = info_of(GEN1, TA)
        self.assertEqual(
            [
                n
                for n, _ in dmctl.boot_plan(i, GOOD, TB, "bootloader", False, False)[
                    "steps"
                ]
            ],
            ["bootloader"],
        )
        with self.assertRaisesRegex(dmctl.UpdateError, "generation 2"):
            dmctl.boot_plan(i, GOOD, TB, "table", False, False)
        self.assertEqual(
            [
                n
                for n, _ in dmctl.boot_plan(
                    info_of(GOOD, TA), GOOD, TB, "table", False, False
                )["steps"]
            ],
            ["table"],
        )

    def test_refusals(self) -> None:
        i = info_of(GOOD, TB)
        for name in (
            "bl_bad_sha.bin",
            "bl_wrong_chip.bin",
            "bl_gen1.bin",
            "bl_truncated.bin",
        ):
            with self.assertRaises(dmctl.UpdateError, msg=name):
                dmctl.boot_plan(i, rd(name), None, None, False, False)
        for name in (
            "table_moved_ota1.bin",
            "table_overlap.bin",
            "table_in_staging.bin",
            "table_no_md5.bin",
        ):
            with self.assertRaises(dmctl.UpdateError, msg=name):
                dmctl.boot_plan(i, None, rd(name), None, False, False)

    def test_downgrade_needs_force(self) -> None:
        i = info_of(GEN3, TB)
        with self.assertRaisesRegex(dmctl.UpdateError, "--force"):
            dmctl.boot_plan(i, GOOD, None, None, False, False)
        self.assertEqual(
            len(dmctl.boot_plan(i, GOOD, None, None, False, True)["steps"]), 1
        )

    def test_rust_loses_storage_on_a_to_b(self) -> None:
        i = info_of(GOOD, TA)
        with self.assertRaisesRegex(dmctl.UpdateError, "storage"):
            dmctl.boot_plan(i, GOOD, TB, None, True, False)
        p = dmctl.boot_plan(i, GOOD, TB, None, True, True)
        self.assertTrue(any("WARNING" in n for n in p["notes"]))
        self.assertEqual([n for n, _ in p["steps"]], ["table"])
        # C: its settings are in NVS: nothing is lost, no force needed
        self.assertEqual(
            [n for n, _ in dmctl.boot_plan(i, GOOD, TB, None, False, False)["steps"]],
            ["table"],
        )


class FakeBoot(FakeMate):
    """The Mate's boot area protocol: info (wValue 5), begin (wValue 4), chunks, finish, status."""

    def __init__(self, bl: bytes, table: bytes, result: int = 0) -> None:
        super().__init__()
        self.bl, self.table = bl, table
        self.result = result  # the dm_ota_err_t the commit ends with (0 = DONE)
        self.state, self.size, self.received, self.written = 0, 0, 0, 0
        self.target = 0
        self.cut_at = 0
        self.cut_key = 0
        self.staged = bytearray()
        self.finished = False
        self.esp_err = 0
        self.code = 0

    def ctrl_transfer(self, req_type, req, w_value=0, w_index=0, data=None):
        d = dmctl
        if req != d.OTA:
            if req == d.GET_VERSION:
                return b"v0.5.2-test"
            return super().ctrl_transfer(req_type, req, w_value, w_index, data)
        if req_type == d.REQ_OUT:
            assert w_value == 4
            self.size, self.target, self.cut_at = struct.unpack("<IBxxxI", bytes(data))
            self.cut_key = w_index
            self.state, self.received, self.written, self.finished = 1, 0, 0, False
            self.code = 0
            self.staged = bytearray()
            return b""
        if w_value == 5:
            i = info_of(self.bl, self.table)
            return struct.pack(
                dmctl.BOOT_INFO_FMT,
                i["generation"],
                0,
                i["idf"].encode(),
                bytes.fromhex(i["sha256"]),
                i["length"],
                i["table_md5"],
            )
        if self.state == 1 and not self.finished:
            self.state = 2
        elif self.written < self.received:
            self.written = min(self.received, self.written + dmctl.OTA_CHUNK)
        if w_value == 2:
            if self.written != self.size:
                raise usb.core.USBError("STALL")
            self.finished = True
            if self.result:
                self.state, self.code = 4, self.result
            else:
                self.state = 3
                if self.target == dmctl.OTA_BOOTLOADER:
                    self.bl = bytes(self.staged)
                else:
                    self.table = bytes(self.staged)
        return struct.pack(
            "<BBBBIII",
            self.state,
            self.code,
            0,
            self.target,
            self.size,
            self.written,
            self.esp_err,
        )

    def write(self, ep: int, data: bytes, timeout: int = 0) -> int:
        assert ep == dmctl.OTA_EP
        self.staged += data
        self.received += len(data)
        return len(data)


class Protocol(unittest.TestCase):
    def test_info(self) -> None:
        m = FakeBoot(GOOD, TB)
        i = dmctl.boot_info(m)
        assert i
        self.assertEqual(
            (i["generation"], i["table"], i["length"]), (2, "B", len(GOOD))
        )
        self.assertIn("generation 2", dmctl.boot_text(i))
        self.assertIn("partition table B", dmctl.boot_text(i))

    def test_info_old_firmware(self) -> None:
        class Old(FakeMate):
            def ctrl_transfer(self, req_type, req, *a, **kw):
                if req == dmctl.OTA:
                    raise usb.core.USBError("STALL")
                return super().ctrl_transfer(req_type, req, *a, **kw)

        self.assertIsNone(dmctl.boot_info(Old()))

    def test_send_and_cut_hook(self) -> None:
        m = FakeBoot(GEN1, TB)
        dmctl.ota_send(lambda fn: fn(m), GEN3, target=dmctl.OTA_BOOTLOADER, cut_at=2)
        self.assertEqual((m.target, m.cut_at, m.cut_key), (1, 2, 0xC0DE))
        self.assertEqual(bytes(m.staged), GEN3)
        m = FakeBoot(GOOD, TA)
        dmctl.ota_send(lambda fn: fn(m), TB, target=dmctl.OTA_TABLE)
        self.assertEqual((m.target, m.cut_at, m.cut_key), (2, 0, 0))

    def test_errors_carry_the_cause(self) -> None:
        m = FakeBoot(GOOD, TB, result=dmctl.OTA_E_INCOMPAT)
        m.esp_err = ba.ERR["T_FIXED"]
        with self.assertRaises(dmctl.OtaError) as c:
            dmctl.ota_send(lambda fn: fn(m), TB, target=dmctl.OTA_TABLE)
        self.assertEqual(c.exception.code, dmctl.OTA_E_INCOMPAT)
        self.assertIn("T_FIXED", str(c.exception))

    def test_old_firmware_message(self) -> None:
        class Old(FakeMate):
            def ctrl_transfer(self, req_type, req, *a, **kw):
                if req == dmctl.OTA:
                    raise usb.core.USBError("STALL")
                return super().ctrl_transfer(req_type, req, *a, **kw)

        with self.assertRaisesRegex(dmctl.UpdateError, "--via-rom"):
            dmctl.ota_send(lambda fn: fn(Old()), GOOD, target=dmctl.OTA_BOOTLOADER)


class Step(unittest.TestCase):
    """boot_step: the whole of one target, with the Mate's reboot and the repair path patched."""

    def run_step(self, mate: FakeBoot, name: str, data: bytes, **patch):
        calls: list[str] = []
        with (
            unittest.mock.patch.object(
                dmctl, "wait_for_mate", lambda s, t=0: "v0.5.2-test"
            ) as _,
            unittest.mock.patch.object(dmctl, "find", lambda s: mate),
            unittest.mock.patch.object(
                dmctl.usb.util, "dispose_resources", lambda d: None
            ),
            unittest.mock.patch.object(
                dmctl,
                "boot_repair",
                lambda *a, **k: (
                    calls.append("repair") or patch.get("repair", lambda: None)()
                ),
            ),
        ):
            dmctl.boot_step(mate, "AABBCCDDEEFF", name, data, GOOD, TB, False, False)
        return calls

    def test_bootloader(self) -> None:
        m = FakeBoot(GEN1, TB)
        self.assertEqual(self.run_step(m, "bootloader", GOOD), [])
        self.assertEqual(m.bl, GOOD)

    def test_already_installed(self) -> None:
        m = FakeBoot(GOOD, TB, result=dmctl.OTA_E_SAME)
        self.assertEqual(self.run_step(m, "bootloader", GOOD), [])

    def test_refused_is_an_error(self) -> None:
        m = FakeBoot(GOOD, TB, result=dmctl.OTA_E_BADIMAGE)
        m.esp_err = ba.ERR["BL_SHA"]
        with self.assertRaisesRegex(dmctl.UpdateError, "BL_SHA"):
            self.run_step(m, "bootloader", GOOD)

    def test_commit_failure_is_repaired_over_the_rom(self) -> None:
        m = FakeBoot(GEN1, TB, result=dmctl.OTA_E_COMMIT)

        def fixed() -> None:  # what the ROM write does
            m.bl = GOOD

        self.assertEqual(self.run_step(m, "bootloader", GOOD, repair=fixed), ["repair"])

    def test_no_mate_after_the_reboot_is_repaired(self) -> None:
        m = FakeBoot(GEN1, TB)

        def fixed() -> None:
            m.bl = GOOD

        calls: list[str] = []
        waits = iter([dmctl.UpdateError("the Mate did not come back"), "v0.5.2-test"])

        def wait(s: str, t: float = 0) -> str:
            r = next(waits)
            if isinstance(r, Exception):
                raise r
            return r

        with (
            unittest.mock.patch.object(dmctl, "wait_for_mate", wait),
            unittest.mock.patch.object(dmctl, "find", lambda s: m),
            unittest.mock.patch.object(
                dmctl.usb.util, "dispose_resources", lambda d: None
            ),
            unittest.mock.patch.object(
                dmctl, "boot_repair", lambda *a, **k: calls.append("repair") or fixed()
            ),
        ):
            dmctl.boot_step(
                m, "AABBCCDDEEFF", "bootloader", GOOD, GOOD, TB, False, False
            )
        self.assertEqual(calls, ["repair"])

    def test_rom_port_name(self) -> None:
        self.assertEqual(
            dmctl.rom_port_of("AABBCCDDEEFF").name,
            "usb-Espressif_USB_JTAG_serial_debug_unit_AA:BB:CC:DD:EE:FF-if00",
        )

    def test_unverified_result_is_an_error(self) -> None:
        m = FakeBoot(GEN1, TB)
        m.bl = GEN1
        orig = m.ctrl_transfer

        def lying(req_type, req, w_value=0, w_index=0, data=None):
            r = orig(req_type, req, w_value, w_index, data)
            m.bl = GEN1  # the Mate reports DONE but comes back with the old one
            return r

        m.ctrl_transfer = lying  # type: ignore[method-assign]
        with self.assertRaisesRegex(dmctl.UpdateError, "not the new one"):
            self.run_step(m, "bootloader", GOOD)


class Sources(unittest.TestCase):
    def test_bin_kind(self) -> None:
        self.assertEqual(dmctl.bin_kind(GOOD), "bootloader")
        self.assertEqual(dmctl.bin_kind(TB), "table")
        self.assertEqual(dmctl.bin_kind(b"junk"), "")

    def test_zip(self) -> None:
        import io
        import zipfile

        b = io.BytesIO()
        with zipfile.ZipFile(b, "w") as z:
            z.writestr("debug-mate-fw-v1/bootloader/bootloader.bin", GOOD)
            z.writestr("debug-mate-fw-v1/partition_table/partition-table.bin", TB)
        self.assertEqual(dmctl.boot_files_from_zip(b.getvalue()), (GOOD, TB))


if __name__ == "__main__":
    unittest.main()
