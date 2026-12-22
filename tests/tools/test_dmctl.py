"""Host tests for tools/dmctl.py without hardware (a fake USB device answers the vendor requests).

Run with the script's own pinned dependencies:
    uv run --with-requirements tools/dmctl.py python -m unittest discover -s tests/tools -p 'test_dmctl.py'
"""

from __future__ import annotations

import argparse
import errno
import importlib.util
import io
import json
import math
import os
import re
import struct
import subprocess
import sys
import tempfile
import time
import unittest
import unittest.mock
import zlib
from pathlib import Path

import usb.core

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("dmctl", ROOT / "tools/dmctl.py")
assert _spec and _spec.loader
dmctl = importlib.util.module_from_spec(_spec)
sys.modules["dmctl"] = dmctl
_spec.loader.exec_module(dmctl)
# Leases in a directory of the tests' own: a real Mate's lock (another session on this machine
# may hold it) must not decide the tests.
_RUNTIME = tempfile.TemporaryDirectory(prefix="dmctl-test-")
os.environ["XDG_RUNTIME_DIR"] = _RUNTIME.name


class FakeMate:
    """Answers the IN vendor requests the way the firmware packs them (dm_remote.h)."""

    def __init__(self, log: list[tuple[int, int, int, str]] | None = None) -> None:
        self.log = log or []  # oldest → newest: (seq, t_ms, flags, text)
        self.uart_out: list[bytes] = []  # DM_REQ_UART_TX payloads
        # other OUT requests: (request, wValue, wIndex)
        self.out: list[tuple[int, int, int]] = []
        self.port_req: list[tuple[int, int]] = []  # DM_REQ_PORT (wValue, wIndex)
        self.port = [
            0,
            0,
            1,
            0,
            0,
        ]  # mode, IO type, grove, I2C role, pull-ups: Grove UART
        self.i2c_out: list[bytes] = []  # DM_REQ_I2C payloads
        self.i2c_seq = 7
        self.dark = 0  # DM_REQ_DARK flags
        self.status_flags = 0b10000111  # flags: INA/CAL/PC-open + loopback known (off)
        self.prefs = [
            10,
            1,
            0,
            0,
            0,
            0,
            0,
            0,
        ]  # DM_REQ_PREFS: saver, back LEDs, dimmed, rotation, boot, wheel, uart_ts, disp_inside
        self.prefs_len = 8  # an older firmware answers 3..6 bytes
        self.prefs_req: list[tuple[int, int]] = []  # (wValue, wIndex)
        self.view = bytes(
            [1, 0, 0, 0, 0, 0x80, 0, 0]
        )  # GET_VIEW: menu, new firmware extension
        self.view_req = 0

    def ctrl_transfer(
        self, req_type: int, req: int, w_value: int = 0, w_index: int = 0, data=None
    ) -> bytes:
        d = dmctl
        if req_type == d.REQ_OUT and req == d.UART_TX:
            assert 0 < len(data) <= d.UART_TX_MAX, len(data)
            self.uart_out.append(bytes(data))
            return b""
        if req_type == d.REQ_OUT and req == d.I2C:
            self.i2c_out.append(bytes(data))
            self.i2c_seq += 1
            return b""
        if req_type == d.REQ_OUT:
            self.out.append((req, w_value, w_index))
            return b""
        if req == d.PREFS:
            self.prefs_req.append((w_value, w_index))
            if w_value & 0xFF != 0xFF and w_value & 0xFF in d.SAVER_MINUTES:
                self.prefs[0] = w_value & 0xFF
                self.prefs[2] = 0  # a change wakes
            if w_value >> 8 in (0, 1):
                self.prefs[1] = w_value >> 8
            if w_index & 1:
                self.prefs[2] = 0
            if (w_index >> 1) & 3 in (1, 2):
                self.prefs[5] = ((w_index >> 1) & 3) - 1
            if (w_index >> 4) & 3 in (1, 2):
                self.prefs[6] = ((w_index >> 4) & 3) - 1
            if (w_index >> 6) & 3 in (1, 2):
                self.prefs[7] = ((w_index >> 6) & 3) - 1
            if (w_index >> 8) & 3 in (1, 2):
                self.prefs[3] = ((w_index >> 8) & 3) - 1
            if 1 <= (w_index >> 12) & 7 <= 4:
                self.prefs[4] = ((w_index >> 12) & 7) - 1
            return bytes(self.prefs[: min(self.prefs_len, data)])
        if req == d.GET_VIEW:
            self.view_req += 1
            return self.view[:data]
        if req == d.DARK:
            if w_value != 0xFFFF:
                self.dark = w_value & 3
            return bytes([self.dark])
        if req == d.BACKLIGHT:
            if w_value:
                self.dark &= ~2
            # the firmware applies 5 % steps and answers with the value it applied
            return bytes([min(100, max(5, (w_value + 2) // 5 * 5)) if w_value else 100])
        if req == d.CHART:  # two columns {min, max, mean} at 10 ms
            return struct.pack(
                "<II6f", 10000, 2, 0.004, 0.009, 0.007, 0.005, 0.01, 0.006
            )
        if req == d.I2C_RESULT:
            return bytes([self.i2c_seq, 0, 2, 0x50, 0x01])
        if req == d.PORT_LIVE:
            return "0x44 SHT4x  23.4 °C  45 %\n".encode()
        if req == d.PORT:  # Grove; a set request is kept (no XIAO fallback here)
            self.port_req.append((w_value, w_index))
            if w_value != 0xFFFF:
                self.port = [w_value, w_index & 0xFF, 1, w_index >> 8, self.port[4]]
            return bytes(self.port)
        if (
            req == d.PULLUP
        ):  # in effect only on XIAO (grove 0) outside UART, like the Mate
            if w_value != 0xFFFF:
                self.port[4] = int(
                    bool(w_value) and not self.port[2] and self.port[0] != 0
                )
            return bytes([self.port[4]])
        if req == d.PINS:
            return (
                b"age_ms=120\nD0 P0.02 GPIO out out - 1\nD4 P0.04 TWIM0 SDA in up 1\n"
                b"D2 P0.28 SAADC AIN4 in - -\n"
            )
        if req == d.TARGET_INFO:
            return (
                b"state=done\npresent=1\nswd=1\nidcode=2ba01477\ncpuid=410fc241\ndeviceid=0123456789abcdef\n"
                b"chip=nRF52840-QIAA, 1024 KB flash, 256 KB RAM\nfirmware=MeshCore v1.19.0-tth1bdf4ef\n"
                b"bootloader=UF2 0.11.0-10-g307cfeb\n"
                b"uart_chip=\nuart_firmware=\nuart_bootloader=\nprobe_ms=5585\n"
            )
        if req == d.GET_STATUS:
            return struct.pack(
                d.STATUS_FMT,
                1,
                1,
                1,
                self.status_flags,
                115200,
                5.01,
                0.0072,
                0.036,
                1e-4,
                5e-4,
                61,
                1234,
                56,
                61500,
            )
        if req == d.GET_SAMPLER:
            return struct.pack(
                "<IIIIIffIIII", 4500, 4500, 0, 3, 1, 0.006, 0.009, 10, 0, 77, 12345
            )
        if req == d.STATS:
            return struct.pack("<ffff", 0.007, 0.002, 0.022, 0.11)
        if req == d.AUTOBAUD:
            return struct.pack("<BIIII", 2, 116980, 341, 5471, 748)[: data or 17]
        if req == d.GET_HEAP:
            return struct.pack("<IIII", 72415, 31744, 40032, 6159040)
        if req == d.GET_VERSION:
            return b"9f5c966"
        if req == d.BACKLIGHT:
            return bytes([w_value or 100])
        if req == d.DIAG:
            return struct.pack("<II", 4, 0xB6)  # a panic, in the sniffer's decoding
        if req == d.COREDUMP:
            return getattr(self, "coredump", b"state=none\n")
        if req == d.GET_CORNER:
            return (64).to_bytes(2, "little")
        if req == d.GET_LOG:
            back = w_value | w_index << 16
            if back >= len(self.log):
                raise usb.core.USBError("STALL")
            seq, t, flags, text = self.log[-1 - back]
            raw = text.encode()
            return struct.pack("<IIBB", seq, t, flags, len(raw)) + raw
        raise AssertionError(f"unexpected request 0x{req:02x}")


def app_image(
    project: str = "debug-mate-fw", version: str = "v9.9.9", n: int = 10000
) -> bytes:
    """A minimal ESP32 app image: header, a segment header and esp_app_desc_t (magic, version at
    +16, project name at +48), padded."""
    img = bytearray(n)
    img[0] = 0xE9
    struct.pack_into("<II", img, 32, 0xABCD5432, 0)
    img[48 : 48 + len(version)] = version.encode()
    img[80 : 80 + len(project)] = project.encode()
    return bytes(img)


class FakeOta(FakeMate):
    """The Mate's update protocol (dm_ota.h): begin, 4 KB bulk chunks into two buffers that the
    "OTA task" (every status poll) writes one at a time, finish → done."""

    def __init__(self) -> None:
        super().__init__()
        self.state, self.size, self.received, self.written = 0, 0, 0, 0
        self.image = bytearray()
        self.finished = False

    def ctrl_transfer(self, req_type, req, w_value=0, w_index=0, data=None):
        d = dmctl
        if req != d.OTA:
            return super().ctrl_transfer(req_type, req, w_value, w_index, data)
        if req_type == d.REQ_OUT:
            assert w_value == 1
            (self.size,) = struct.unpack("<I", bytes(data))
            self.state, self.received, self.written = 1, 0, 0  # busy: erasing
            return b""
        if self.state == 1 and not self.finished:
            self.state = 2  # begin done
        elif self.written < self.received:
            self.written = min(self.received, self.written + d.OTA_CHUNK)
        if w_value == 2:
            if self.written != self.size:
                raise usb.core.USBError("STALL")
            self.finished, self.state = True, 3
        return struct.pack("<BBBxIII", self.state, 0, 0, self.size, self.written, 0)

    def write(self, ep: int, data: bytes, timeout: int = 0) -> int:
        assert ep == dmctl.OTA_EP and self.state == 2
        assert len(data) == min(dmctl.OTA_CHUNK, self.size - self.received)
        assert self.received - self.written < 2 * dmctl.OTA_CHUNK, "both buffers full"
        self.image += data
        self.received += len(data)
        return len(data)


class Update(unittest.TestCase):
    def test_image_info(self) -> None:
        self.assertEqual(dmctl.image_info(app_image()), ("debug-mate-fw", "v9.9.9"))
        for bad in (b"\0" * 300, app_image()[:100], b"\xe9" + b"\0" * 300):
            with self.assertRaises(dmctl.UpdateError):
                dmctl.image_info(bad)

    def test_check_local_image_is_read_only(self) -> None:
        import zipfile

        mate = FakeMate()
        mate.serial_number = "0A1B2C3D4E5F"
        patch = unittest.mock.patch.object
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / "app.bin"
            binary.write_bytes(app_image())
            archive = Path(tmp) / "release.zip"
            with zipfile.ZipFile(archive, "w") as z:
                z.writestr("release/debug-mate-fw.bin", app_image(version="9f5c966"))
            for source, expected in ((binary, 10), (archive, 0)):
                with (
                    self.subTest(source=source.name),
                    patch(sys, "argv", ["dmctl", "update", "--check", str(source)]),
                    patch(dmctl, "find", return_value=mate),
                    patch(dmctl, "lock_guard") as guard,
                    patch(dmctl, "ota_send") as send,
                ):
                    self.assertEqual(dmctl.main(), expected)
                    send.assert_not_called()
                    guard.assert_not_called()

    def test_rom_writer_failure_includes_retry_hint(self) -> None:
        for code, message in (
            (
                1,
                "the ROM write failed: the Mate stays in the ROM download mode, run it again",
            ),
            (2, "the ROM write was refused"),
        ):
            with (
                self.subTest(code=code),
                unittest.mock.patch.object(
                    subprocess,
                    "run",
                    return_value=subprocess.CompletedProcess([], code),
                ),
                self.assertRaises(dmctl.UpdateError) as raised,
            ):
                dmctl.run_rom_writer(
                    Path("/dev/serial/by-id/fake"), None, None, False, False, None
                )
            self.assertEqual(str(raised.exception), message)

    def test_release_image_checks_sha256(self) -> None:
        import hashlib
        import io as iolib
        import zipfile

        img = app_image()
        buf = iolib.BytesIO()
        with zipfile.ZipFile(buf, "w") as z:
            z.writestr("debug-mate-fw-v9.9.9/debug-mate-fw.bin", img)
            z.writestr("debug-mate-fw-v9.9.9/flash_args", "")
        zdata = buf.getvalue()
        rel = {
            "zip": "https://x/debug-mate-fw-v9.9.9.zip",
            "sums": "https://x/SHA256SUMS",
        }
        good = f"{hashlib.sha256(zdata).hexdigest()}  debug-mate-fw-v9.9.9.zip\n00  m.bin\n"
        files = {rel["zip"]: zdata, rel["sums"]: good.encode()}
        with unittest.mock.patch.object(
            dmctl, "http_get", side_effect=files.__getitem__
        ):
            self.assertEqual(dmctl.release_image(rel), img)
        files[rel["sums"]] = ("0" * 64 + "  debug-mate-fw-v9.9.9.zip\n").encode()
        with (
            unittest.mock.patch.object(
                dmctl, "http_get", side_effect=files.__getitem__
            ),
            self.assertRaises(dmctl.UpdateError),
        ):
            dmctl.release_image(rel)

    def test_coredump_info(self) -> None:
        mate = FakeMate()
        self.assertEqual(dmctl.coredump_info(mate), {"state": "none"})
        mate.coredump = (
            b"state=ok\nsize=52312\ntask=TinyUSB\npc=0x4037a1b2\nbt=0x4037a1af 0x42013f00\n"
            b"bt_corrupted=0\ncause=0\nvaddr=0x00000000\nelf_sha=0123456789abcdef\n"
            b"reason=abort() was called at PC 0x42013f00 on core 1\n"
        )
        info = dmctl.coredump_info(mate)
        self.assertEqual(info["task"], "TinyUSB")
        self.assertEqual(info["bt"].split(), ["0x4037a1af", "0x42013f00"])
        self.assertEqual(
            info["reason"], "abort() was called at PC 0x42013f00 on core 1"
        )

        class Old(FakeMate):
            def ctrl_transfer(self, req_type, req, *a, **kw):
                if req == dmctl.COREDUMP:
                    raise usb.core.USBError("STALL")
                return super().ctrl_transfer(req_type, req, *a, **kw)

        self.assertEqual(dmctl.coredump_info(Old()), {})

    def test_port_explicit_role(self) -> None:
        """On XIAO the Mate answers a master / device request arriving in I2C with the sniffer;
        an explicit role is asked for a second time (within I2C)."""

        class Xiao(FakeMate):
            def __init__(self) -> None:
                super().__init__()
                self.port = [0, 0, 0, 0, 0]  # XIAO UART

            def ctrl_transfer(self, req_type, req, w_value=0, w_index=0, data=None):
                if req == dmctl.PORT and w_value != 0xFFFF:
                    self.port_req.append((w_value, w_index))
                    role = w_index >> 8
                    if w_value == 1 and self.port[0] != 1:
                        role = dmctl.I2C_ROLES.index("sniff")  # dm_port_enter
                    self.port = [w_value, w_index & 0xFF, 0, role, 0]
                    return bytes(self.port)
                return super().ctrl_transfer(req_type, req, w_value, w_index, data)

        mate = Xiao()
        self.assertEqual(dmctl.port_info(mate, "i2c", role="master")["role"], "sniff")
        mate = Xiao()
        self.assertEqual(
            dmctl.port_info(mate, "i2c", role="master", explicit=True)["role"], "master"
        )
        self.assertEqual(len(mate.port_req), 2)

    def test_lock_lease(self) -> None:
        with (
            tempfile.TemporaryDirectory() as d,
            unittest.mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": d}),
        ):
            path = dmctl.lock_path("0a1b2c3d4e5f")
            self.assertEqual(path.name, "debug-mate-0A1B2C3D4E5F.lock")
            self.assertIsNone(dmctl.lock_state(path))
            dmctl.lock_guard(path, None)  # free: anyone may
            tok = dmctl.lock_take(path, "agent A", 0.5)
            self.assertEqual(dmctl.lock_state(path)["who"], "agent A")
            with self.assertRaises(dmctl.LockHeld):
                dmctl.lock_guard(path, None)
            with self.assertRaises(dmctl.LockHeld):
                dmctl.lock_take(path, "agent B", None, "other")
            dmctl.lock_guard(path, tok)  # the holder: renewed
            self.assertEqual(dmctl.lock_take(path, "ignored", None, tok), tok)
            self.assertEqual(
                dmctl.lock_state(path)["ttl_min"], 0.5, "a renewal keeps the lease time"
            )
            with self.assertRaises(dmctl.LockHeld):
                dmctl.lock_release(path, "other")
            self.assertEqual(dmctl.lock_release(path, tok)["who"], "agent A")
            self.assertIsNone(dmctl.lock_state(path))
            # an expired lease is free
            dmctl.lock_take(path, "agent C", 0.5)
            with unittest.mock.patch.object(
                dmctl.time, "time", return_value=time.time() + 31
            ):
                self.assertIsNone(dmctl.lock_state(path))
                dmctl.lock_guard(path, None)
            # someone else's, released by force
            dmctl.lock_take(path, "agent D", 30)
            self.assertEqual(
                dmctl.lock_release(path, None, force=True)["who"], "agent D"
            )

    def test_lock_dies_with_its_process(self) -> None:
        """A lease taken for a process (web, display, `lock run`) is free once that process is gone,
        whatever its time left; a session's lease (no pid) and a live process's stay."""
        with (
            tempfile.TemporaryDirectory() as d,
            unittest.mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": d}),
        ):
            path = dmctl.lock_path("0a1b2c3d4e5f")
            gone = subprocess.Popen([sys.executable, "-c", "pass"])
            gone.wait()
            dmctl.lock_take(path, "dmctl web display", 30, None, gone.pid)
            self.assertIsNone(dmctl.lock_state(path), "its process exited: free")
            tok = dmctl.lock_take(path, "agent", 30, None, os.getpid())
            st = dmctl.lock_state(path)
            self.assertEqual(st["pid"], os.getpid())
            self.assertIn(f"while pid {os.getpid()} runs", dmctl.lock_describe(st))
            dmctl.lock_take(path, "renewal", None, tok, gone.pid)
            self.assertEqual(
                dmctl.lock_state(path)["pid"],
                os.getpid(),
                "a renewal keeps the holder's pid",
            )
            dmctl.lock_release(path, tok)
            dmctl.lock_take(path, "session", 30)
            self.assertNotIn("pid", dmctl.lock_state(path))
            with unittest.mock.patch.object(
                dmctl.socket, "gethostname", return_value="other"
            ):
                dmctl.lock_release(path, None, force=True)
                dmctl.lock_take(path, "elsewhere", 30, None, gone.pid)
            self.assertIsNotNone(
                dmctl.lock_state(path), "another host's process cannot be checked: kept"
            )

    def test_run_locked(self) -> None:
        """A command under the lease: taken for it and released after; renewed while it runs;
        refused while another session holds it; a session's own lease stays."""
        with (
            tempfile.TemporaryDirectory() as d,
            unittest.mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": d}),
        ):
            path = dmctl.lock_path("0a1b2c3d4e5f")
            seen = Path(d) / "seen"
            cmd = [
                sys.executable,
                "-c",
                f"import os; open({str(seen)!r}, 'w').write(os.environ['DMCTL_LOCK'])",
            ]
            self.assertEqual(dmctl.run_locked(path, "t", 1, None, cmd), 0)
            self.assertTrue(seen.read_text(), "the command got the token")
            self.assertIsNone(dmctl.lock_state(path), "taken for the command only")
            tok = dmctl.lock_take(path, "session", 1)
            self.assertEqual(dmctl.run_locked(path, "t", 1, tok, cmd), 0)
            self.assertEqual(seen.read_text(), tok)
            self.assertEqual(
                dmctl.lock_state(path)["who"], "session", "the session keeps it"
            )
            with self.assertRaises(dmctl.LockHeld):
                dmctl.run_locked(path, "t", 1, "other", cmd)
            # the heartbeat renews it while a long command runs (beats every 1 s at a 3 s lease)
            dmctl.lock_release(path, tok)
            tok = dmctl.lock_take(path, "session", 0.05)
            sleep = [sys.executable, "-c", "import time; time.sleep(4.5)"]
            self.assertEqual(dmctl.run_locked(path, "t", None, tok, sleep), 0)
            self.assertIsNotNone(
                dmctl.lock_state(path), "still held after 1.5 lease times"
            )
            self.assertEqual(
                dmctl.lock_state(path)["ttl_min"], 0.05, "its lease time kept"
            )

    def test_diag_text(self) -> None:
        now = time.mktime((2026, 12, 7, 17, 23, 0, 0, 0, -1))
        t = dmctl.diag_text(3, 0xB7, 1393, now)
        self.assertIn("software (restarted on purpose", t)
        self.assertIn("running since 2026-12-07 16:59:47 (uptime 1393 s)", t)
        self.assertNotIn("breadcrumb", t, "after an intended restart it means nothing")
        t = dmctl.diag_text(6, 0xB7, 5, now)
        self.assertIn("task watchdog", t)
        self.assertIn("breadcrumb: 0x000000b7", t)
        t = dmctl.diag_text(100, 0xB7, 5, now)
        self.assertIn("USB stall (the Mate restarted itself", t)
        self.assertNotIn("breadcrumb", t)
        # the firmware's code for it (dm_remote.h) is the one dmctl names
        hdr = (ROOT / "components/dm_core/include/dm_remote.h").read_text()
        code = re.search(r"#define DM_RESET_USB_STALL (\d+)u", hdr)
        self.assertIsNotNone(code)
        assert code is not None
        self.assertEqual(dmctl.RESET_REASONS[int(code[1])], "USB stall")

    def test_diag_reset_wire_codes(self) -> None:
        for code, label, breadcrumb in (
            (7, "other watchdog", True),
            (9, "brownout", True),
            (3, f"software ({dmctl.RESET_WHY[3]})", False),
            (11, "USB (reset through USB)", False),
            (12, "USB (reset through USB)", False),
            (0, "0", False),
        ):
            with self.subTest(code=code):
                mate = FakeMate()
                transfer = mate.ctrl_transfer

                def ctrl_transfer(
                    req_type, req, value, index, data, code=code, transfer=transfer
                ):
                    if req == dmctl.DIAG:
                        self.assertEqual(
                            (req_type, value, index, data), (dmctl.REQ_IN, 0, 0, 8)
                        )
                        return bytes([code, 0, 0, 0, 0xB7, 0, 0, 0])
                    if req == dmctl.OTA:
                        raise usb.core.USBError("STALL")
                    return transfer(req_type, req, value, index, data)

                patch = unittest.mock.patch.object
                with (
                    patch(mate, "ctrl_transfer", side_effect=ctrl_transfer),
                    patch(sys, "argv", ["dmctl", "diag"]),
                    patch(dmctl, "find", return_value=mate),
                    patch(dmctl, "lock_read_only", return_value=True),
                    unittest.mock.patch("builtins.print") as out,
                ):
                    dmctl.main()
                lines = out.call_args_list[0].args[0].splitlines()
                self.assertEqual(lines[0], f"last reset: {label}")
                self.assertEqual(
                    "breadcrumb: 0x000000b7 (where the I2C sniffer was)" in lines,
                    breadcrumb,
                )

    def test_child_env(self) -> None:
        env = {"VIRTUAL_ENV": "/v", "PATH": f"/v/bin{os.pathsep}/usr/bin", "X": "1"}
        out = dmctl.child_env(env)
        self.assertNotIn("VIRTUAL_ENV", out)
        self.assertEqual(out["PATH"], "/usr/bin")
        self.assertEqual(out["X"], "1")
        self.assertEqual(dmctl.child_env({"PATH": "/a"}), {"PATH": "/a"})

    def test_display_argv(self) -> None:
        """The viewer gets --baud only when asked: through the Mate dmctl passes the Mate's own rate
        (opening the CDC port sets the Mate's UART to the port's rate)."""
        ap = dmctl.build_parser()
        a = ap.parse_args(["display"])
        argv = dmctl.display_argv(a)
        self.assertNotIn("--baud", argv)
        a = ap.parse_args(
            ["display", "--baud", "5000000", "--send", "res half", "--measure", "3"]
        )
        argv = dmctl.display_argv(a)
        self.assertEqual(argv[argv.index("--baud") + 1], "5000000")
        self.assertEqual(argv[argv.index("--send") + 1], "res half")
        self.assertEqual(argv[argv.index("--measure") + 1], "3")
        self.assertNotIn("--rate", argv)
        a = ap.parse_args(["display", "--measure", "3", "--rate", "0,150000"])
        argv = dmctl.display_argv(a)
        self.assertEqual(argv[argv.index("--rate") + 1], "0,150000")
        a = ap.parse_args(["display", "--demo"])
        self.assertIn("--demo", dmctl.display_argv(a))

    def test_press_tokens(self) -> None:
        """press: the events, the button held / released and pauses in ms between them."""
        ap = dmctl.build_parser()
        a = ap.parse_args(["press", "down", "300", "up", "120", "click", "cw"])
        self.assertEqual(a.events, ["down", "300", "up", "120", "click", "cw"])
        self.assertEqual((dmctl.EVENTS["down"], dmctl.EVENTS["up"]), (4, 5))
        with self.assertRaises(SystemExit), open("/dev/null", "w") as null:
            old, sys.stderr = sys.stderr, null
            try:
                ap.parse_args(["press", "3x"])
            finally:
                sys.stderr = old

    def test_swd_argv(self) -> None:
        ocd = Path("/o")
        argv = dmctl.swd_argv(
            ocd, "nordic/nrf52", 4000, ["reset halt", "mdw 0x0 1"], "0A1B2C3D4E5F"
        )
        self.assertEqual(argv[0], "/o/bin/openocd")
        self.assertTrue(
            argv[argv.index("-f") + 1].endswith("tools/openocd/debug-mate.cfg")
        )
        cmds = [argv[i + 1] for i, a in enumerate(argv) if a == "-c"]
        self.assertEqual(
            cmds,
            [
                "adapter serial 0A1B2C3D4E5F",
                "adapter speed 4000",
                "init",
                "reset halt",
                "mdw 0x0 1",
                "nrf52.dap dpreg 4 0",
                "shutdown",
            ],
        )
        keep = dmctl.swd_argv(ocd, "nordic/nrf52", 1000, ["halt"], keep_debug=True)
        self.assertNotIn("nrf52.dap dpreg 4 0", keep)
        server = dmctl.swd_argv(ocd, "nordic/nrf52", 4000, [])
        self.assertNotIn("init", server, "no commands: OpenOCD stays as a server")
        self.assertNotIn("shutdown", server)

    def test_lock_serial_without_libusb(self) -> None:
        """No USB backend (CI) or no Mate: the lock of "any" Mate, not a crash."""
        args = dmctl.build_parser().parse_args(["tui"])
        with unittest.mock.patch.object(
            dmctl,
            "find_all",
            side_effect=usb.core.NoBackendError("No backend available"),
        ):
            self.assertEqual(dmctl.lock_serial(args), "")
        # the Mate off the bus for a moment: the lease somebody holds, not "any"
        with (
            tempfile.TemporaryDirectory() as d,
            unittest.mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": d}),
            unittest.mock.patch.object(dmctl, "find_all", return_value=[]),
        ):
            self.assertEqual(dmctl.lock_serial(args), "")
            dmctl.lock_take(dmctl.lock_path("0a1b2c3d4e5f"), "a session", 1)
            self.assertEqual(dmctl.lock_serial(args), "0A1B2C3D4E5F")
            dmctl.lock_take(dmctl.lock_path("ffeeddccbbaa"), "another", 1)
            self.assertEqual(
                dmctl.lock_serial(args), "", "two held: which one is not known"
            )
        args = dmctl.build_parser().parse_args(["--serial", "0a:1b:2c:3d:4e:5f", "tui"])
        self.assertEqual(dmctl.lock_serial(args), "0A1B2C3D4E5F")

    def test_lock_read_only(self) -> None:
        ap = dmctl.build_parser()

        def ro(*argv: str) -> bool:
            args = ap.parse_args(argv)
            return dmctl.lock_read_only(args.cmd, args)

        for argv in (
            ["status"],
            ["log", "-n", "5"],
            ["port"],
            ["board"],
            ["coredump"],
            ["update", "--check"],
            ["backlight"],
            ["leds"],
            ["leds", "back"],
            ["saver"],
        ):
            self.assertTrue(ro(*argv), argv)
        for argv in (
            ["port", "uart"],
            ["board", "--probe"],
            ["coredump", "--erase"],
            ["update"],
            ["backlight", "50"],
            ["backlight", "0"],
            ["leds", "off"],
            ["leds", "back", "off"],
            ["saver", "5"],
            ["wake"],
            ["send", "x"],
            ["pins"],
            ["i2c", "scan"],
        ):
            self.assertFalse(ro(*argv), argv)

    def test_emu_now(self) -> None:
        self.assertEqual(
            dmctl.emu_now("emulating BMP280 at 0x76: 22.00 °C  1013.25 hPa\n"),
            {"emu": "bmp280", "emu_at": 0x76},
        )
        self.assertEqual(dmctl.emu_now("0x44 SHT4x 23 C"), {"emu": "", "emu_at": 0})

    def test_emu_payload(self) -> None:
        import math

        kind, addr, unix, *v = struct.unpack(
            "<BBI4f", dmctl.emu_payload("bme280", 0x76, {"press": 990.5, "rh": 61})
        )
        self.assertEqual((kind, addr, unix), (dmctl.EMU_KINDS.index("bme280"), 0x76, 0))
        self.assertTrue(math.isnan(v[0]) and math.isnan(v[3]))  # T kept, slot 4 unused
        self.assertAlmostEqual(v[1], 990.5, places=3)
        self.assertAlmostEqual(v[2], 61.0)
        self.assertGreater(
            struct.unpack("<BBI4f", dmctl.emu_payload("ds3231"))[2], 1.7e9
        )
        for bad in (
            ("nope", 0, {}),
            ("sht4x", 0x40, {}),  # an address it cannot have
            ("ina226", 0, {"rh": 50}),  # a value it does not measure
            ("aht20", 0, {"rh": 120}),  # out of range
        ):
            with self.assertRaises(ValueError):
                dmctl.emu_payload(*bad)
        self.assertEqual(set(dmctl.EMU_VALUES), set(dmctl.EMU_KINDS))
        self.assertEqual(set(dmctl.EMU_ADDRS), set(dmctl.EMU_KINDS))

    def test_is_newer(self) -> None:
        n = dmctl.is_newer
        self.assertTrue(n("v0.3.0", "v0.2.0"))
        self.assertTrue(n("v0.10.0", "v0.9.9"))
        self.assertTrue(n("v0.2.1", "v0.2.0-5-gabc1234-dirty"))
        self.assertTrue(n("v0.2.0", "9f5c966"))  # a build without a tag
        self.assertFalse(n("v0.2.0", "v0.2.0"))
        self.assertFalse(n("v0.2.0", "v0.2.0-5-gabc1234"))  # a build on top of it
        self.assertFalse(n("v0.2.0", "v0.3.0"))
        self.assertFalse(n("junk", "v0.1.0"))
        self.assertTrue(n("v0.6.0-rust.10", "v0.6.0-rust.9-3-gabc1234-dirty"))
        self.assertFalse(n("v0.6.0-rust.5", "v0.6.0-rust.5-1-gabc1234"))
        self.assertTrue(n("v0.6.0", "v0.6.0-rust.10"))
        self.assertFalse(n("v0.6.0-rust.10", "v0.6.0"))
        self.assertIsNone(dmctl.version_key("v0.6.0-rust.invalid"))

    def test_latest_rust_release_and_asset(self) -> None:
        import hashlib

        def release(tag: str, *, draft: bool = False, prerelease: bool = True) -> dict:
            return {
                "tag_name": tag,
                "draft": draft,
                "prerelease": prerelease,
                "assets": [
                    {"name": name, "browser_download_url": f"https://x/{name}"}
                    for name in (f"debug-mate-fw-rust-{tag}.bin", "SHA256SUMS")
                ],
            }

        primary, mirror = dmctl.RELEASE_APIS
        url = "?limit=50&per_page=50&page="
        data = app_image()
        name = "debug-mate-fw-rust-v0.6.0-rust.10.bin"
        files = {
            primary + url + "1": b"[]",
            mirror + url + "1": json.dumps(
                [
                    release("v0.6.0-rust.9"),
                    release("v0.6.1-rust.1", draft=True),
                    release("v0.7.0", prerelease=False),
                ]
            ).encode(),
            mirror + url + "2": json.dumps([release("v0.6.0-rust.10")]).encode(),
            mirror + url + "3": b"[]",
            f"https://x/{name}": data,
            "https://x/SHA256SUMS": f"{hashlib.sha256(data).hexdigest()} *{name}\n".encode(),
        }
        with unittest.mock.patch.object(
            dmctl, "http_get", side_effect=files.__getitem__
        ):
            rel = dmctl.latest_rust_release()
            self.assertEqual(rel["tag"], "v0.6.0-rust.10")
            self.assertEqual(dmctl.release_image(rel), data)
            files[f"https://x/{name}"] = b"corrupt"
            with self.assertRaisesRegex(dmctl.UpdateError, "SHA-256"):
                dmctl.release_image(rel)

    def test_ota_send(self) -> None:
        mate = FakeOta()
        img = app_image(n=3 * dmctl.OTA_CHUNK + 123)
        seen: list[int] = []
        dmctl.ota_send(lambda fn: fn(mate), img, lambda done, total: seen.append(done))
        self.assertEqual(bytes(mate.image), img)
        self.assertTrue(mate.finished)
        self.assertEqual(seen[-1], len(img))

    def test_ota_old_firmware(self) -> None:
        class Old(FakeMate):
            def ctrl_transfer(self, req_type, req, *a, **kw):
                if req == dmctl.OTA:
                    raise usb.core.USBError("STALL")
                return super().ctrl_transfer(req_type, req, *a, **kw)

        with self.assertRaisesRegex(dmctl.UpdateError, "README"):
            dmctl.ota_send(lambda fn: fn(Old()), app_image())


def leaf_keys(d: dict, prefix: str = "") -> set[str]:
    out: set[str] = set()
    for k, v in d.items():
        out |= leaf_keys(v, prefix + k + ".") if isinstance(v, dict) else {prefix + k}
    return out


class PowerHistoryTest(unittest.TestCase):
    @staticmethod
    def parse_chart(buf: bytes) -> tuple[int, list[tuple[float, float, float]]]:
        bin_us, n = struct.unpack_from("<II", buf)
        cols = [struct.unpack_from("<fff", buf, 8 + 12 * i) for i in range(n)]
        assert len(buf) == 8 + 12 * n
        return bin_us, cols

    def test_rolling_chart_keeps_bins_fixed_and_leaves_gaps_empty(self) -> None:
        h = dmctl.PowerHistory()
        for t, i in ((9900, 1.0), (10100, 3.0), (30000, 4.0), (35000, 8.0)):
            h.add(t, i, 3.0)
        bin_us, cols = self.parse_chart(h.chart(0.04, 4))
        self.assertEqual((bin_us, len(cols)), (10_000, 4))
        self.assertEqual(cols[0], (1.0, 1.0, 1.0))
        self.assertEqual(cols[1], (3.0, 3.0, 3.0))
        self.assertTrue(all(math.isnan(v) for v in cols[2]))
        self.assertEqual(cols[3][:2], (4.0, 8.0))
        self.assertAlmostEqual(cols[3][2], 6.0)
        # the bins stay anchored to device time: a later sample changes columns, not the bin width
        h.add(39999, 10.0, 3.0)
        bin_us, cols = self.parse_chart(h.chart(0.04, 4))
        self.assertEqual(bin_us, 10_000)
        self.assertAlmostEqual(cols[3][2], (4.0 + 8.0 + 10.0) / 3.0, places=5)
        h.add(40000, 5.0, 3.0)
        _, cols = self.parse_chart(h.chart(0.04, 4))
        self.assertEqual(cols[3], (5.0, 5.0, 5.0))
        self.assertEqual(cols[0], (3.0, 3.0, 3.0))
        self.assertTrue(all(math.isnan(v) for v in cols[1]))

    def test_rolling_chart_handles_empty_and_restarted_clock(self) -> None:
        h = dmctl.PowerHistory()
        bin_us, cols = self.parse_chart(h.chart(1.0, 8))
        self.assertEqual((bin_us, len(cols)), (125_000, 8))
        self.assertTrue(all(math.isnan(v) for col in cols for v in col))
        h.add(35_000, 0.5, 3.0)
        h.add(100, 0.25, 3.0)  # device clock restarted (a reboot)
        _, cols = self.parse_chart(h.chart(1.0, 4))
        self.assertEqual(cols[-1], (0.25, 0.25, 0.25))
        self.assertTrue(all(math.isnan(v) for col in cols[:-1] for v in col))

    def test_measure_statistics_integration_stop_start_reset(self) -> None:
        m = dmctl.PowerMeasurement(running=True)
        for n in range(1001):
            m.add(1_000_000 + n * 200, 0.01, 3.3)
        s = m.stats()
        self.assertTrue(s["running"] and s["started"])
        self.assertEqual(s["samples"], 1001)
        self.assertAlmostEqual(s["t_s"], 0.2, places=6)
        self.assertAlmostEqual(s["I_avg"], 0.01, places=6)
        self.assertAlmostEqual(s["I_rms"], 0.01, places=6)
        self.assertEqual((s["I_min"], s["I_max"]), (0.01, 0.01))
        self.assertAlmostEqual(s["U_avg"], 3.3, places=5)
        self.assertAlmostEqual(s["U_rms"], 3.3, places=5)
        self.assertEqual((s["U_min"], s["U_max"]), (3.3, 3.3))
        self.assertAlmostEqual(s["P_avg"], 0.033, places=5)
        self.assertAlmostEqual(s["P_rms"], 0.033, places=5)
        self.assertAlmostEqual(s["Q_mAh"], 0.01 * 0.2 / 3600 * 1000, places=6)
        self.assertAlmostEqual(s["E_mWh"], 0.033 * 0.2 / 3600 * 1000, places=6)

        m.stop()
        m.add(2_000_000, 1.0, 5.0)
        stopped = m.stats()
        self.assertFalse(stopped["running"])
        self.assertEqual(stopped["samples"], 1001)
        self.assertAlmostEqual(stopped["I_avg"], 0.01, places=6)

        m.start()
        self.assertFalse(m.stats()["started"])
        for n in range(1001):
            m.add(4_000_000 + n * 200, 0.0 if n % 2 == 0 else 0.02, 3.3)
        alt = m.stats()
        self.assertEqual(alt["samples"], 1001)
        self.assertAlmostEqual(alt["I_avg"], 0.01, places=4)
        self.assertAlmostEqual(alt["I_rms"], 0.014142, places=4)
        self.assertEqual((alt["I_min"], alt["I_max"]), (0.0, 0.02))

        # a gap over 1 s is not integrated; non-finite samples are ignored
        m.start()
        m.add(10_000_000, 0.01, float("nan"))
        m.add(10_000_200, 0.01, 4.0)
        m.add(12_000_200, 0.01, 4.0)
        gap = m.stats()
        self.assertEqual(gap["samples"], 2)
        self.assertEqual(gap["Q_mAh"], 0.0)
        self.assertEqual(gap["E_mWh"], 0.0)
        self.assertAlmostEqual(gap["U_avg"], 4.0, places=5)

        m.reset()
        reset = m.stats()
        self.assertFalse(reset["running"])
        self.assertFalse(reset["started"])
        self.assertEqual(reset["samples"], 0)

    def test_web_status_tolerates_missing_optional_features(self) -> None:
        class Old(FakeMate):
            def ctrl_transfer(self, *a, **kw):
                if a[1] not in (
                    dmctl.GET_STATUS,
                    dmctl.GET_VERSION,
                    dmctl.GET_LOG,
                    dmctl.COREDUMP,
                    dmctl.PORT,
                    dmctl.TARGET_INFO,
                ):
                    raise usb.core.USBError("STALL")
                return super().ctrl_transfer(*a, **kw)

        st = dmctl.web_status(Old())
        self.assertEqual(
            (st["rate"], st["stats"]["I_max"], st["backlight"]), (0, 0.0, 0)
        )
        self.assertEqual(st["caps"], dmctl.empty_caps())
        self.assertEqual(st["measure"], dmctl.empty_measure())
        self.assertFalse(st["stream"]["available"])


class DisplaySmoothingTest(unittest.TestCase):
    def test_display_filter_matches_the_mates_ema_and_jump_rule(self) -> None:
        v, init = dmctl.display_filter(0.00742 / 1e3, 0.00742, 0.2, 0.1, 1e-6, False)
        self.assertAlmostEqual(v, 0.00742, places=9, msg="first sample")
        maxdev = 0.0
        for k in range(500):
            x = 0.00742 + (5e-5 if k % 2 else -5e-5)
            v, init = dmctl.display_filter(v, x, 0.2, 0.1, 1e-6, init)
            if k > 30:
                maxdev = max(maxdev, abs(v - 0.00742))
        self.assertLess(maxdev, 2e-5, "steady noise is filtered")
        v, _ = dmctl.display_filter(v, 0.040, 0.2, 0.1, 1e-6, init)
        self.assertEqual(v, 0.040, "a step > 10 % is taken over at once")
        v, _ = dmctl.display_filter(v, 0.00742, 0.2, 0.1, 1e-6, True)
        self.assertEqual(v, 0.00742, "and back")
        v, init = dmctl.display_filter(0.0, 0.0, 0.2, 0.1, 1e-6, False)
        v, _ = dmctl.display_filter(v, 5e-7, 0.2, 0.1, 1e-6, init)
        self.assertTrue(0.0 < v < 5e-7, "below jump_abs it filters")

    def test_display_smoother_averages_200ms_windows(self) -> None:
        sm = dmctl.DisplaySmoother()
        self.assertIsNone(sm.values())
        # 200 ms window of 1 mA at 3.3 V, then a steady second window
        for i in range(21):
            sm.add(1_000_000 + i * 10_000, 0.001, 3.3)
        v1 = sm.values()
        self.assertIsNotNone(v1)
        assert v1 is not None
        self.assertAlmostEqual(v1["U"], 3.3, places=6)
        self.assertAlmostEqual(v1["I"], 0.001, places=6)
        self.assertAlmostEqual(v1["P"], 0.0033, places=6)
        # a positive step > 10 % jumps immediately at the next window end
        for i in range(21):
            sm.add(1_500_000 + i * 10_000, 0.01, 3.3)
        v2 = sm.values()
        assert v2 is not None
        self.assertAlmostEqual(v2["I"], 0.01, places=6)
        # <= 1 µA is displayed as 0 like stock
        sm.reset()
        for i in range(41):
            sm.add(2_000_000 + i * 5_000, 5e-7, 3.3)
        v3 = sm.values()
        assert v3 is not None
        self.assertEqual(v3["I"], 0.0)


class UartConsoleTest(unittest.TestCase):
    def test_raw_ascii_and_hex_match_the_android_formatting(self) -> None:
        self.assertEqual(
            dmctl.raw_ascii(bytes([ord("h"), ord("i"), 9, 1, 13, 10, 126])), "hi .\n~"
        )
        hex_dump = dmctl.raw_hex(bytes([0xDE, 0xAD, 0xBE, 0xEF]), 0x10)
        self.assertTrue(hex_dump.startswith("00000010  de ad be ef "))
        self.assertIn("|....", hex_dump)
        self.assertTrue(hex_dump.endswith("|\n"))

    def test_splitter_hides_display_packets_and_flushes_console_text(self) -> None:
        dd = dmctl.dmdisplay_module()
        sp = dmctl.UartSplitter()
        self.assertEqual(sp.feed(b"prompt> "), "")
        self.assertEqual(
            sp.flush_text(), "prompt> ", "an unterminated prompt after idle"
        )
        self.assertEqual(sp.flush_text(), "")
        frame = (
            dd.hello(4, 2, (4, 3))
            + dd.palette(bytes([0, 0, 0, 10, 20, 30]) + bytes([1, 2, 3]) * 253)
            + dd.pixels(0, bytes([0, 1, 2, 3]))
            + dd.frame(1)
        )
        self.assertEqual(sp.feed(frame), "", "display frames are not text")
        self.assertEqual((sp.frames, sp.packets, sp.errors), (1, 4, 0))
        self.assertEqual(sp.feed(b"ok\r\n"), "")
        self.assertEqual(sp.flush_text(), "ok\r\n")
        # damaged binary junk is counted and never becomes text
        self.assertEqual(sp.feed(b"\0\x01\x02\x03\1\0"), "")
        self.assertEqual(sp.errors, 1)
        self.assertEqual(sp.feed(b"still text"), "")
        self.assertEqual(sp.flush_text(), "still text")

    def test_text_log_lines_have_timestamps_and_sequence_numbers(self) -> None:
        log = dmctl.UartTextLog()
        log.append("a\r\nb", 1000)
        lines = log.select(-1, 200)
        self.assertEqual(
            [(x["seq"], x["wall_ms"], x["text"], x["open"]) for x in lines],
            [(0, 1000, "a", False), (1, 1000, "b", True)],
        )
        log.append("c\n", 2000)
        lines = log.select(-1, 200)
        self.assertEqual(lines[-1]["text"], "bc")
        self.assertFalse(lines[-1]["open"])
        self.assertEqual([x["seq"] for x in log.select(0, 200)], [1])
        log.clear()
        self.assertEqual(log.select(-1, 200), [])


class WebApi(unittest.TestCase):
    def test_status_shows_the_backlight_of_a_45_byte_reply(self) -> None:
        mate = FakeMate()
        raw44 = bytes(mate.ctrl_transfer(dmctl.REQ_IN, dmctl.GET_STATUS, 0, 0, 64))
        self.assertEqual(len(raw44), 44)
        self.assertEqual(dmctl.parse_status(raw44)["backlight"], 0)
        self.assertNotIn("backlight", dmctl.status(mate))
        self.assertEqual(dmctl.parse_status(raw44 + bytes([65]))["backlight"], 65)
        mate.ctrl_transfer = lambda *a, **k: raw44 + bytes([65])  # type: ignore[method-assign]
        self.assertIn("backlight 65 %", dmctl.status(mate))

    def test_sampler_line_shows_lcd_counters(self) -> None:
        out = dmctl.sampler(FakeMate())
        self.assertIn("lcd 77 flushes 12345 px", out)

    def test_status_mapping(self) -> None:
        s = dmctl.web_status(FakeMate())
        self.assertEqual(s["version"], "9f5c966")
        self.assertEqual(s["uptime_s"], 61)
        self.assertTrue(s["ina"] and s["calib"] and not s["raw"])
        self.assertAlmostEqual(s["I"], 0.0072, places=6)
        self.assertEqual(s["stats"]["t_s"], 61)
        self.assertAlmostEqual(s["stats"]["I_max"], 0.022, places=6)
        self.assertEqual(
            s["uart"],
            {
                **s["uart"],
                "target": "grove",
                "baud": 115200,
                "rx": 1234,
                "pc_open": True,
            },
        )
        self.assertEqual(s["uart"]["autobaud_measured"], 116980)
        self.assertEqual((s["backlight"], s["corner_r"]), (100, 64))
        self.assertEqual(s["board"]["bootloader"], "UF2 0.11.0-10-g307cfeb")
        self.assertEqual(
            s["board"]["summary"],
            "nRF52840-QIAA, 1024 KB flash, 256 KB RAM · MeshCore v1.19.0-tth1bdf4ef"
            " · boot UF2 0.11.0-10-g307cfeb",
        )

    def test_port(self) -> None:
        m = FakeMate()
        self.assertEqual(
            dmctl.port_info(m),
            {
                "mode": "uart",
                "io": "levels",
                "port": "grove",
                "role": "master",
                "pullups": "off",
            },
        )
        self.assertFalse(dmctl.pullups(m, True), "Grove: no pull-ups")
        self.assertEqual(dmctl.port_info(m, "i2c", role="sniff")["role"], "sniff")
        self.assertEqual(
            dmctl.web_status(m)["port"]["mode"], "i2c", "the mode stays set"
        )
        self.assertIn("SHT4x", dmctl.web_status(m)["port"]["live"])
        self.assertEqual(dmctl.port_info(m, "io", "ultrasonic")["io"], "ultrasonic")
        self.assertEqual(m.port_req[:2], [(0xFFFF, 0), (1, 0x100)])
        self.assertIn((2, 2), m.port_req)
        m.port = [1, 0, 0, 1, 0]  # XIAO I2C sniff
        self.assertTrue(dmctl.pullups(m, True))
        self.assertEqual(dmctl.port_info(m)["pullups"], "on")
        self.assertFalse(dmctl.pullups(m, False))

    def test_i2c(self) -> None:
        m = FakeMate()
        status, data = dmctl.i2c_xfer(m, 0x77, b"\x00", 2)
        self.assertEqual((status, data), ("ok", b"\x50\x01"))
        self.assertEqual(m.i2c_out, [b"\x77\x02\x00"])
        self.assertIn("SHT4x", dmctl.port_live(m))
        with self.assertRaises(ValueError):
            dmctl.i2c_xfer(m, 0x80)

    def test_io_output(self) -> None:
        m = FakeMate()
        args = dmctl.argparse.Namespace(type="output", set=0, watch=False)
        with unittest.mock.patch.object(dmctl.time, "sleep"):
            self.assertEqual(dmctl.io(m, args), 0)
        self.assertIn((dmctl.IO_OUT, 0, 0), m.out)
        self.assertEqual(m.port_req[-1], (2, 3))

    def test_logic_analyzer_helpers(self) -> None:
        # a synthesized bus: idle, START, address 0x44 write + ACK, data 0xFD + ACK, STOP
        q = 5
        smp: list[int] = []
        scl = sda = 1

        def hold(n: int) -> None:
            smp.extend([sda << 1 | scl] * n)

        def bit(v: int) -> None:
            nonlocal scl, sda
            sda = v
            hold(q)
            scl = 1
            hold(2 * q)
            scl = 0
            hold(q)

        hold(20)
        sda = 0
        hold(q)
        scl = 0
        hold(q)
        for byte, ack in ((0x44 << 1, 1), (0xFD, 1)):
            for i in range(7, -1, -1):
                bit(byte >> i & 1)
            bit(0 if ack else 1)
        sda = 0
        hold(q)
        scl = 1
        hold(q)
        sda = 1
        hold(4 * q)
        while len(smp) % 4:
            smp.append(3)
        packed = bytes(
            smp[i] << 6 | smp[i + 1] << 4 | smp[i + 2] << 2 | smp[i + 3]
            for i in range(0, len(smp), 4)
        )
        self.assertEqual(dmctl.la_samples(packed), smp)
        dec = dmctl.la_i2c(smp, 4_000_000, 0)
        self.assertEqual([t for _, t in dec], ["0x44 W FD"])
        self.assertAlmostEqual(
            dec[0][0], 20 / 4, places=3, msg="the START at sample 20 = 5 µs"
        )
        vcd = dmctl.la_vcd(smp, 4_000_000, ("SCL", "SDA"))
        self.assertIn("$var wire 1 ! SCL $end", vcd)
        self.assertIn('#5000\n0"', vcd, "SDA falls at 5 µs (the START)")
        # a block gap in the middle drops the transaction instead of decoding garbage
        self.assertEqual(dmctl.la_i2c(smp, 4_000_000, 120), [])

    def test_pins(self) -> None:
        age, rows = dmctl.pins_info(FakeMate())
        self.assertEqual(age, 120)
        self.assertEqual(
            rows[1],
            {
                "pin": "D4",
                "nrf": "P0.04",
                "owner": "TWIM0",
                "role": "SDA",
                "dir": "in",
                "pull": "up",
                "level": "1",
            },
        )
        table = dmctl.pins_table(rows).splitlines()
        self.assertEqual(
            table[1].split(), ["D0", "P0.02", "GPIO", "out", "out", "-", "H"]
        )
        self.assertTrue(table[3].endswith(" -"), "analog: level not readable")

    def test_board_text_uart(self) -> None:
        """An ESP board known only from its UART boot log: chip, app and bootloader."""
        b = {
            "present": "1",
            "state": "done",
            "swd": "0",
            "uart_chip": "ESP32-S3",
            "uart_firmware": "app 2026.11.3-abc",
            "uart_bootloader": "ESP-IDF v6.1.1",
        }
        self.assertEqual(
            dmctl.board_text(b), "ESP32-S3 · app 2026.11.3-abc · boot ESP-IDF v6.1.1"
        )

    def test_status_keys_match_page(self) -> None:
        """index.html reads only /api/status keys that dmctl web provides."""
        keys = leaf_keys(dmctl.web_status(FakeMate()))
        page = (ROOT / "tools/web/index.html").read_text()
        body = page[
            page.index("function renderStatus(s)") : page.index(
                "async function pollStatus"
            )
        ]
        used = set(re.findall(r"\bs\.((?:\w+\.)*\w+)", body))
        used |= {"stats." + m for m in re.findall(r"\bS\.(\w+)", body)}
        used |= {"uart." + m for m in re.findall(r"\bu\.(\w+)", body)}
        used |= {"port." + m for m in re.findall(r"\bP\.(\w+)", body)}
        used -= {
            "stats",
            "uart",
            "board",
            "port",
            "emu_kinds",
            "caps",
            "stream",
            "measure",
        }  # the objects themselves
        self.assertGreater(len(used), 20, "the page parser found the keys")
        self.assertFalse(used - keys, "page reads keys dmctl web does not provide")

    def test_log_incremental(self) -> None:
        mate = FakeMate(
            [
                (5, 1000, 0, "boot"),
                (6, 1100, 0, 'a "quoted" line'),
                (7, 1200, 0, "prompt> "),
            ]
        )
        r = dmctl.web_log(mate, after=-1, max_n=100)
        self.assertEqual([x["seq"] for x in r["lines"]], [5, 6, 7], "oldest first")
        self.assertTrue(r["lines"][-1]["open"] and not r["lines"][0]["open"])
        self.assertEqual(r["lines"][1]["text"], 'a "quoted" line')
        self.assertEqual(
            [x["seq"] for x in dmctl.web_log(mate, after=6, max_n=100)["lines"]], [7]
        )
        self.assertEqual(
            [x["seq"] for x in dmctl.web_log(mate, after=-1, max_n=2)["lines"]],
            [6, 7],
            "newest N",
        )
        self.assertEqual(dmctl.web_log(FakeMate(), after=-1, max_n=10)["lines"], [])


class Console(unittest.TestCase):
    def test_uart_send_chunks(self) -> None:
        mate = FakeMate()
        dmctl.uart_send(mate, b"help" + dmctl.EOL["lf"])
        self.assertEqual(mate.uart_out, [b"help\n"])
        big = bytes(range(256)) * 3 + b"tail"  # 772 B → 256 + 256 + 256 + 4
        mate = FakeMate()
        dmctl.uart_send(mate, big)
        self.assertEqual([len(c) for c in mate.uart_out], [256, 256, 256, 4])
        self.assertEqual(b"".join(mate.uart_out), big)
        mate = FakeMate()
        dmctl.uart_send(mate, b"")
        self.assertEqual(mate.uart_out, [], "nothing to send → no request")

    def test_uart_send_retries_a_refused_chunk(self) -> None:
        """The Rust firmware STALLs a chunk its TX pipe cannot take yet: sent again, not lost."""
        mate = FakeMate()
        real = mate.ctrl_transfer
        refused = [2]

        def flaky(*args: object, **kw: object) -> object:
            if refused[0]:
                refused[0] -= 1
                raise usb.core.USBError("Pipe error", errno=errno.EPIPE)
            return real(*args, **kw)

        mate.ctrl_transfer = flaky  # type: ignore[method-assign]
        with unittest.mock.patch.object(dmctl.time, "sleep"):
            dmctl.uart_send(mate, b"abc")
        self.assertEqual(mate.uart_out, [b"abc"])
        mate.ctrl_transfer = lambda *a, **k: (_ for _ in ()).throw(  # type: ignore[method-assign]
            usb.core.USBError("other", errno=errno.EIO)
        )
        with self.assertRaises(usb.core.USBError):
            dmctl.uart_send(mate, b"abc")

    def test_eol(self) -> None:
        self.assertEqual(
            dmctl.EOL, {"none": b"", "cr": b"\r", "lf": b"\n", "crlf": b"\r\n"}
        )


class Helpers(unittest.TestCase):
    def test_si(self) -> None:
        self.assertEqual(dmctl.si(0.0072, "A"), "7.200 mA")
        self.assertEqual(dmctl.si(5.0, "V"), "5.000 V")
        self.assertEqual(dmctl.si(0, "A"), "0.000 A")
        self.assertEqual(dmctl.si(123e-6, "A"), "123.0 µA")

    def test_png(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "x.png"
            rgb = bytes([255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 9, 9])  # 2×2
            dmctl.png(str(path), 2, 2, rgb, scale=2)
            data = path.read_bytes()
        self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
        w, h = struct.unpack(">II", data[16:24])
        self.assertEqual((w, h), (4, 4))
        idat = data.index(b"IDAT")
        n = struct.unpack(">I", data[idat - 4 : idat])[0]
        rows = zlib.decompress(data[idat + 4 : idat + 4 + n])
        self.assertEqual(rows[:13], b"\0" + bytes([255, 0, 0] * 2 + [0, 255, 0] * 2))

    def test_read_screen_timeouts(self) -> None:
        """Every screenshot transfer waits SCREEN_TIMEOUT_MS: a slow host must not give one up
        halfway (the Mate's stall watch would restart it)."""
        w, h = 4, 3
        pixels = bytes(range(w * h * 2))
        calls: list[tuple[int, int | None]] = []

        class Dev:
            def ctrl_transfer(self, rt, req, wv=0, wi=0, data=None, timeout=None):
                calls.append((req, timeout))
                if req == dmctl.SCREENSHOT:
                    return struct.pack("<BHH", wv == 0, w, h)
                off = wv | wi << 16
                return pixels[off : off + min(data, 10)]  # short chunks: several reads

        got = dmctl.read_screen(Dev())
        self.assertEqual(got, (w, h, pixels))
        self.assertGreater(len(calls), 3)
        self.assertTrue(all(t == dmctl.SCREEN_TIMEOUT_MS for _, t in calls), calls)
        self.assertGreaterEqual(dmctl.SCREEN_TIMEOUT_MS, 5000)

    def test_cli_reference_current(self) -> None:
        """docs/CLI.md is what `dmctl docs` generates (regenerate it after changing a command)."""
        want = dmctl.cli_markdown(dmctl.build_parser()) + "\n"
        self.assertEqual(
            (ROOT / "docs/CLI.md").read_text(),
            want,
            "run: tools/dmctl.py docs > docs/CLI.md",
        )

    def test_completion_covers_the_parser(self) -> None:
        """`dmctl completion` is generated from the parser: every command, option and choice is in
        it, and bash completes the usual cases (bash runs the script itself)."""
        ap = dmctl.build_parser()
        script = dmctl.completion_script(ap, "bash")
        sub = next(a for a in ap._actions if isinstance(a, argparse._SubParsersAction))
        for name, p in [("", ap), *sub.choices.items()]:
            for a in p._actions:
                for o in a.option_strings:
                    self.assertIn(o, script, f"{name} {o}")
                for c in a.choices or ():
                    if not isinstance(a, argparse._SubParsersAction):
                        self.assertIn(str(c), script, f"{name} {a.dest} {c}")
            self.assertIn(name, script)
        self.assertTrue(
            dmctl.completion_script(ap, "zsh").startswith("# dmctl tab completion")
        )

        def complete(*words: str) -> list[str]:
            prog = (
                script
                + '\nCOMP_WORDS=("$@"); COMP_CWORD=$((${#COMP_WORDS[@]} - 1)); _dmctl\n'
                + 'printf "%s\\n" "${COMPREPLY[@]}"\n'
            )
            r = subprocess.run(
                ["bash", "-c", prog, "bash", "dmctl", *words],
                capture_output=True, text=True, check=True, cwd=ROOT,
            )  # fmt: skip
            return r.stdout.split()

        self.assertIn("view", complete(""))
        self.assertEqual(complete("view", "st"), ["stats"])
        self.assertEqual(complete("port", ""), ["uart", "i2c", "io"])
        self.assertEqual(complete("port", "i2c", "--role", "s"), ["sniff"])
        self.assertIn("tools/dmctl.py", complete("update", "tools/dmc"))
        self.assertEqual(complete("press", "cw", "c"), ["cw", "ccw", "click"])
        self.assertEqual(complete("--lock", "T", "vie"), ["view"])

    def test_help(self) -> None:
        sys.argv = ["dmctl", "--help"]
        with self.assertRaises(SystemExit) as e, open("/dev/null", "w") as null:
            old, sys.stdout = sys.stdout, null
            try:
                dmctl.main()
            finally:
                sys.stdout = old
        self.assertEqual(e.exception.code, 0)

    def test_cli_says_hello(self) -> None:
        # every command tells the Mate a PC dmctl talks to it (DM_REQ_CLIENT kind 2, version 1)
        fake = FakeMate()
        sys.argv = ["dmctl", "target", "grove"]
        with (
            unittest.mock.patch.object(dmctl, "find", return_value=fake),
            unittest.mock.patch.object(dmctl, "lock_guard"),
        ):
            dmctl.main()
        self.assertEqual(fake.out[0], (0x32, dmctl.CLIENT_DMCTL, dmctl.CLIENT_VERSION))
        self.assertEqual(fake.out[1], (dmctl.SET_TARGET, 1, 0))

    def test_hello_on_older_firmware(self) -> None:
        # an older firmware STALLs the hello: False, and the command goes on
        class Old(FakeMate):
            def ctrl_transfer(self, req_type, req, *a, **kw):
                if req == dmctl.CLIENT:
                    raise usb.core.USBError("Pipe error", errno.EPIPE)
                return super().ctrl_transfer(req_type, req, *a, **kw)

        old = Old()
        self.assertFalse(dmctl.hello(old))
        self.assertTrue(dmctl.hello(FakeMate(), dmctl.CLIENT_WEB))

    def test_link_heartbeat(self) -> None:
        # the long-running clients: a hello on connect, then one per beat; none on old firmware,
        # none for a link without a client kind, and a beat never looks for a missing Mate
        fake = FakeMate()
        link = dmctl.MateLink(lambda: fake, dmctl.CLIENT_WEB)
        link.beat()
        self.assertEqual(fake.out, [])  # not connected yet: nothing
        link.call(lambda d: d.ctrl_transfer(dmctl.REQ_IN, dmctl.GET_VIEW, 0, 0, 8))
        link.beat()
        link.beat()
        hellos = [o for o in fake.out if o[0] == dmctl.CLIENT]
        self.assertEqual(hellos, [(dmctl.CLIENT, dmctl.CLIENT_WEB, 1)] * 3)

        plain = FakeMate()
        link = dmctl.MateLink(lambda: plain)
        link.call(lambda d: None)
        link.beat()
        self.assertEqual(plain.out, [])

        class Old(FakeMate):
            calls = 0

            def ctrl_transfer(self, req_type, req, *a, **kw):
                if req == dmctl.CLIENT:
                    Old.calls += 1
                    raise usb.core.USBError("Pipe error", errno.EPIPE)
                return super().ctrl_transfer(req_type, req, *a, **kw)

        old = Old()
        link = dmctl.MateLink(lambda: old, dmctl.CLIENT_TUI)
        link.call(lambda d: None)
        link.beat()
        link.beat()
        self.assertEqual(Old.calls, 1)  # tried once on connect, never again
        self.assertIsNotNone(link.dev)  # and the link stays up

    def test_heartbeat_thread(self) -> None:
        fake = FakeMate()
        link = dmctl.MateLink(lambda: fake, dmctl.CLIENT_WEB)
        link.call(lambda d: None)
        link.start_heartbeat(0.01)
        deadline = time.monotonic() + 5
        while len(fake.out) < 4 and time.monotonic() < deadline:
            time.sleep(0.01)
        link.stop_heartbeat()
        self.assertGreaterEqual(len(fake.out), 5)
        self.assertTrue(
            all(o == (dmctl.CLIENT, dmctl.CLIENT_WEB, 1) for o in fake.out[:-1])
        )
        # stopping clears the icon at once
        self.assertEqual(fake.out[-1], (dmctl.CLIENT, dmctl.CLIENT_NONE, 1))

    def test_no_command_is_status(self) -> None:
        # Bare `dmctl` once died on args.json: status's defaults were never parsed.
        sys.argv = ["dmctl"]
        patch = unittest.mock.patch.object
        with (
            patch(dmctl, "find", return_value=object()),
            patch(dmctl, "hello", return_value=True),
            patch(dmctl, "status", return_value="S\n"),
            patch(dmctl, "sampler", return_value="smp"),
            patch(dmctl, "lock_read_only", return_value=True),
            unittest.mock.patch("builtins.print") as out,
        ):
            self.assertIn(dmctl.main(), (0, None))
        out.assert_called_once_with("S\nsmp", flush=True)


class Dark(unittest.TestCase):
    """dmctl leds / backlight 0: the DM_REQ_DARK flags (bit 0 LEDs, bit 1 backlight)."""

    def run_cmd(self, mate: object, *argv: str) -> str:
        sys.argv = ["dmctl", *argv]
        patch = unittest.mock.patch.object
        with (
            patch(dmctl, "find", return_value=mate),
            patch(dmctl, "lock_read_only", return_value=True),
            unittest.mock.patch("builtins.print") as out,
        ):
            dmctl.main()
        return "\n".join(str(c.args[0]) for c in out.call_args_list)

    def test_leds(self) -> None:
        m = FakeMate()
        self.assertEqual(self.run_cmd(m, "leds"), "on")
        self.assertEqual(self.run_cmd(m, "leds", "off"), "off")
        self.assertEqual(m.dark, 1)
        self.assertEqual(self.run_cmd(m, "leds"), "off")
        self.assertEqual(self.run_cmd(m, "leds", "on"), "on")
        self.assertEqual(m.dark, 0)

    def test_backlight_off_keeps_the_leds_flag(self) -> None:
        m = FakeMate()
        self.run_cmd(m, "leds", "off")
        self.assertEqual(self.run_cmd(m, "backlight", "0"), "off")
        self.assertEqual(m.dark, 3)
        self.run_cmd(m, "leds", "on")  # and the other way round
        self.assertEqual(m.dark, 2)
        self.assertIn("switched off", self.run_cmd(m, "backlight"))
        self.assertEqual(self.run_cmd(m, "backlight", "40"), "40 %")
        self.assertEqual(m.dark, 0)

    def test_backlight_prints_what_the_mate_applied(self) -> None:
        m = FakeMate()
        self.assertEqual(self.run_cmd(m, "backlight", "42"), "40 %")
        self.assertEqual(self.run_cmd(m, "backlight", "43"), "45 %")
        self.assertEqual(self.run_cmd(m, "backlight", "100"), "100 %")

    def test_bad_percent(self) -> None:
        for bad in ("3", "101", "-1"):
            with self.assertRaises(SystemExit):
                self.run_cmd(FakeMate(), "backlight", bad)

    def test_old_firmware_stalls(self) -> None:
        class Old(FakeMate):
            def ctrl_transfer(self, req_type, req, *a, **kw):
                if req == dmctl.DARK:
                    raise usb.core.USBError("STALL")
                return super().ctrl_transfer(req_type, req, *a, **kw)

        with self.assertRaises(SystemExit) as e:
            self.run_cmd(Old(), "leds", "off")
        self.assertIn("a newer firmware", str(e.exception))


class Prefs(unittest.TestCase):
    """dmctl saver / leds back / wake: DM_REQ_PREFS (screen saver minutes, back LEDs, wake)."""

    run_cmd = Dark.run_cmd

    def test_saver(self) -> None:
        m = FakeMate()
        self.assertEqual(self.run_cmd(m, "saver"), "10 min")
        self.assertEqual(self.run_cmd(m, "saver", "5"), "5 min")
        self.assertEqual(m.prefs[0], 5)
        self.assertEqual(m.prefs_req[-1], (0xFF05, 0), "LEDs byte = keep")
        self.assertEqual(self.run_cmd(m, "saver", "off"), "off")
        self.assertEqual(m.prefs[0], 0)
        self.assertEqual(self.run_cmd(m, "saver"), "off")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 0), "no value = query only")

    def test_saver_shows_dimmed(self) -> None:
        m = FakeMate()
        m.prefs[2] = 1
        self.assertEqual(self.run_cmd(m, "saver"), "10 min (dimmed)")

    def test_bad_saver(self) -> None:
        for bad in ("7", "60", "-1", "never"):
            with self.assertRaises(SystemExit):
                self.run_cmd(FakeMate(), "saver", bad)

    def test_leds_back(self) -> None:
        m = FakeMate()
        self.assertEqual(self.run_cmd(m, "leds", "back"), "on")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 0))
        self.assertEqual(self.run_cmd(m, "leds", "back", "off"), "off")
        self.assertEqual(m.prefs[1], 0)
        self.assertEqual(m.prefs_req[-1], (0x00FF, 0), "saver byte = keep")
        self.assertEqual(self.run_cmd(m, "leds", "back", "on"), "on")
        self.assertEqual(m.dark, 0, "the DARK flags are not touched")

    def test_leds_dark_unchanged(self) -> None:
        m = FakeMate()
        self.assertEqual(self.run_cmd(m, "leds", "off"), "off")
        self.assertEqual(m.dark, 1)
        self.assertEqual(m.prefs_req, [], "DARK does not touch the saved setting")
        with self.assertRaises(SystemExit):
            self.run_cmd(m, "leds", "on", "off")

    def test_wake(self) -> None:
        m = FakeMate()
        m.prefs[2] = 1
        self.assertEqual(self.run_cmd(m, "wake"), "awake (was dimmed)")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 1))
        self.assertEqual(m.prefs[2], 0)
        self.assertEqual(self.run_cmd(m, "wake"), "awake")

    def test_read_only_and_locks(self) -> None:
        ns = argparse.Namespace
        self.assertTrue(dmctl.lock_read_only("saver", ns(minutes=None)))
        self.assertFalse(dmctl.lock_read_only("saver", ns(minutes="5")))
        self.assertTrue(dmctl.lock_read_only("leds", ns(state="back", value=None)))
        self.assertFalse(dmctl.lock_read_only("leds", ns(state="back", value="off")))
        self.assertFalse(dmctl.lock_read_only("wake", ns()))
        self.assertTrue(dmctl.lock_read_only("boot", ns(screen=None)))
        self.assertFalse(dmctl.lock_read_only("boot", ns(screen="last")))
        self.assertTrue(dmctl.lock_read_only("rotate", ns(degrees=None)))
        self.assertFalse(dmctl.lock_read_only("rotate", ns(degrees="180")))
        self.assertTrue(dmctl.lock_read_only("wheel", ns(direction=None)))
        self.assertFalse(dmctl.lock_read_only("wheel", ns(direction="inverted")))
        self.assertTrue(dmctl.lock_read_only("timestamps", ns(state=None)))
        self.assertFalse(dmctl.lock_read_only("timestamps", ns(state="on")))
        self.assertTrue(dmctl.lock_read_only("fit", ns(state=None)))
        self.assertFalse(dmctl.lock_read_only("fit", ns(state="inside")))
        self.assertTrue(dmctl.lock_read_only("loopback", ns(state=None)))
        self.assertFalse(dmctl.lock_read_only("loopback", ns(state="on")))
        self.assertTrue(dmctl.lock_read_only("view", ns(which=None)))
        self.assertFalse(dmctl.lock_read_only("view", ns(which="menu")))

    def test_rotate(self) -> None:
        m = FakeMate()
        self.assertEqual(self.run_cmd(m, "rotate"), "0 degrees")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 0), "no value = query only")
        self.assertEqual(self.run_cmd(m, "rotate", "180"), "180 degrees")
        self.assertEqual(
            m.prefs_req[-1], (0xFFFF, 0x0200), "wIndex bits 8..9 = 2: 180 degrees"
        )
        self.assertEqual(m.prefs[3], 1)
        self.assertEqual(self.run_cmd(m, "rotate", "0"), "0 degrees")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 0x0100), "1 = 0 degrees")
        self.assertEqual(m.prefs[3], 0)
        self.assertEqual(self.run_cmd(m, "saver", "5"), "5 min")
        self.assertEqual(m.prefs_req[-1], (0xFF05, 0), "no rotation bits = keep")
        self.assertEqual(self.run_cmd(m, "wake"), "awake")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 1), "wake only")
        with self.assertRaises(SystemExit):
            self.run_cmd(m, "rotate", "90")

    def test_rotate_old_firmware(self) -> None:
        m = FakeMate()
        m.prefs_len = 3  # the three-byte reply: no rotation
        with self.assertRaises(SystemExit) as e:
            self.run_cmd(m, "rotate", "180")
        self.assertIn("a newer firmware", str(e.exception))
        self.assertEqual(
            dmctl.prefs_status(m), {"saver": 10, "back_leds": True, "dimmed": False}
        )

    def test_boot(self) -> None:
        m = FakeMate()
        self.assertEqual(self.run_cmd(m, "boot"), "menu")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 0), "no value = query only")
        self.assertEqual(self.run_cmd(m, "boot", "port"), "port")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 0x3000), "bits 12..14 = 3: port")
        self.assertEqual(self.run_cmd(m, "boot", "last"), "last")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 0x4000))
        self.assertEqual(self.run_cmd(m, "boot", "menu"), "menu")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 0x1000))
        self.assertEqual(self.run_cmd(m, "boot", "power"), "power")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 0x2000))
        self.assertEqual(self.run_cmd(m, "rotate", "180"), "180 degrees")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 0x0200), "no boot bits = keep")
        self.assertEqual(m.prefs[4], 1)
        with self.assertRaises(SystemExit):
            self.run_cmd(m, "boot", "never")

    def test_boot_old_firmware(self) -> None:
        m = FakeMate()
        m.prefs_len = 4  # rotation but no boot screen
        with self.assertRaises(SystemExit) as e:
            self.run_cmd(m, "boot", "last")
        self.assertIn("a newer firmware", str(e.exception))
        self.assertEqual(self.run_cmd(m, "rotate"), "0 degrees")
        self.assertNotIn("boot", dmctl.prefs_status(m))

    def test_old_firmware_stalls(self) -> None:
        class Old(FakeMate):
            def ctrl_transfer(self, req_type, req, *a, **kw):
                if req == dmctl.PREFS:
                    raise usb.core.USBError("STALL")
                return super().ctrl_transfer(req_type, req, *a, **kw)

        for argv in (("saver", "5"), ("wake",), ("leds", "back", "off")):
            with self.assertRaises(SystemExit) as e:
                self.run_cmd(Old(), *argv)
            self.assertIn("a newer firmware", str(e.exception))
        self.assertEqual(
            dmctl.prefs_status(Old()), {}, "the status JSON just omits them"
        )

    def test_status_json_has_them(self) -> None:
        self.assertEqual(
            dmctl.prefs_status(FakeMate()),
            {
                "saver": 10,
                "back_leds": True,
                "dimmed": False,
                "rotation": 0,
                "boot": "menu",
                "wheel_inverted": False,
                "uart_ts": False,
                "disp_inside": False,
            },
        )

    def test_wheel(self) -> None:
        m = FakeMate()
        self.assertEqual(self.run_cmd(m, "wheel"), "normal")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 0), "no value = query only")
        self.assertEqual(self.run_cmd(m, "wheel", "inverted"), "inverted")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 2 << 1))
        self.assertEqual(m.prefs[5], 1)
        self.assertEqual(self.run_cmd(m, "wheel", "normal"), "normal")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 1 << 1))
        self.assertEqual(self.run_cmd(m, "wheel", "inverted"), "inverted")
        self.assertEqual(self.run_cmd(m, "saver", "5"), "5 min")
        self.assertEqual(m.prefs_req[-1], (0xFF05, 0), "other fields keep wheel")
        with self.assertRaises(SystemExit):
            self.run_cmd(m, "wheel", "sideways")

    def test_wheel_old_firmware(self) -> None:
        m = FakeMate()
        m.prefs_len = 5  # no sixth byte: wheel unknown
        for argv in (("wheel", "inverted"), ("wheel",)):
            with self.assertRaises(SystemExit) as e:
                self.run_cmd(m, *argv)
            self.assertIn("a newer firmware", str(e.exception))

    def test_runtime_options(self) -> None:
        m = FakeMate()
        self.assertEqual(self.run_cmd(m, "timestamps"), "off")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 0))
        self.assertEqual(self.run_cmd(m, "timestamps", "on"), "on")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 2 << 4))
        self.assertEqual(m.prefs[6], 1)
        self.assertEqual(self.run_cmd(m, "fit"), "fill")
        self.assertEqual(self.run_cmd(m, "fit", "inside"), "inside")
        self.assertEqual(m.prefs_req[-1], (0xFFFF, 2 << 6))
        self.assertEqual(m.prefs[7], 1)
        self.assertEqual(self.run_cmd(m, "timestamps", "off"), "off")
        self.assertEqual(m.prefs[6], 0)
        self.assertEqual(self.run_cmd(m, "fit", "fill"), "fill")
        self.assertEqual(m.prefs[7], 0)

    def test_runtime_options_old_firmware(self) -> None:
        m = FakeMate()
        m.prefs_len = 6  # wheel only, no runtime UI option bytes
        for argv in (
            ("timestamps", "on"),
            ("fit", "inside"),
            ("timestamps",),
            ("fit",),
        ):
            with self.assertRaises(SystemExit) as e:
                self.run_cmd(m, *argv)
            self.assertIn("a newer firmware", str(e.exception))

    def test_view_query(self) -> None:
        m = FakeMate()
        m.view = bytes([1, 1, 5, 0, 2, 0x83, 2, 0])
        self.assertEqual(
            self.run_cmd(m, "view"),
            "page=port subview=5 param=0 flags=0x02 uart_ts=on disp_inside=on power_view=2",
        )
        self.assertEqual(m.view_req, 1)
        m.view = bytes(
            [1, 0, 1, 0, 0, 0, 0, 0]
        )  # old firmware: reserved zeros, no extension
        self.assertEqual(
            self.run_cmd(m, "view"), "page=menu subview=1 param=0 flags=0x00"
        )

    def test_view_query_old_firmware(self) -> None:
        class Old(FakeMate):
            def ctrl_transfer(self, req_type, req, *a, **kw):
                if req == dmctl.GET_VIEW:
                    raise usb.core.USBError("STALL")
                return super().ctrl_transfer(req_type, req, *a, **kw)

        with self.assertRaises(SystemExit) as e:
            self.run_cmd(Old(), "view")
        self.assertIn("a newer firmware", str(e.exception))

    def test_loopback_read(self) -> None:
        m = FakeMate()
        self.assertEqual(self.run_cmd(m, "loopback"), "off")
        m.status_flags |= dmctl.STATUS_FLAG_LOOPBACK
        self.assertEqual(self.run_cmd(m, "loopback"), "on")
        self.assertEqual(self.run_cmd(m, "loopback", "off"), "")
        self.assertIn((dmctl.LOOPBACK, 0, 0), m.out)

    def test_loopback_old_firmware(self) -> None:
        m = FakeMate()
        m.status_flags = 0x07  # bit 7 absent: old firmware does not report loopback
        with self.assertRaises(SystemExit) as e:
            self.run_cmd(m, "loopback")
        self.assertIn("a newer firmware", str(e.exception))
        self.run_cmd(m, "loopback", "on")  # setting still works
        self.assertIn((dmctl.LOOPBACK, 1, 0), m.out)


if __name__ == "__main__":
    unittest.main()


class LaSamplerFailed(unittest.TestCase):
    """dmctl la when the Mate's sampler could not start: a clear error, not an empty capture."""

    class Mate(FakeMate):
        def __init__(self, refuse_arm: bool, reply_len: int = 27) -> None:
            super().__init__()
            self.refuse_arm, self.reply_len = refuse_arm, reply_len

        def ctrl_transfer(self, req_type, req, w_value=0, w_index=0, data=None):
            if req != dmctl.LA:
                return super().ctrl_transfer(req_type, req, w_value, w_index, data)
            if w_value == 1 and self.refuse_arm:
                raise usb.core.USBError("STALL")
            raw = struct.pack(dmctl.LA_FMT, 0, 0, 0, 0, 4_000_000, 16384, 1 << 20)
            return raw + struct.pack("<IB", 0, 2)[: self.reply_len - 22]

    def run_la(self, mate: object) -> tuple[int, str]:
        sys.argv = ["dmctl", "la", "--timeout", "0.3"]
        err = io.StringIO()
        with (
            unittest.mock.patch.object(dmctl, "find", return_value=mate),
            unittest.mock.patch.object(dmctl, "lock_read_only", return_value=True),
            unittest.mock.patch("sys.stderr", err),
        ):
            rc = dmctl.main()
        return rc or 0, err.getvalue()

    def test_arm_refused(self) -> None:
        rc, err = self.run_la(self.Mate(refuse_arm=True))
        self.assertEqual(rc, 1)
        self.assertIn("could not be armed (sampler failed)", err)

    def test_armed_but_the_sampler_failed(self) -> None:
        rc, err = self.run_la(self.Mate(refuse_arm=False))
        self.assertEqual(rc, 1)
        self.assertIn("sampler failed to start", err)

    def test_older_firmware_reply(self) -> None:
        # a 26-byte reply (no sampler byte): the usual "no capture" message
        rc, err = self.run_la(self.Mate(refuse_arm=False, reply_len=26))
        self.assertEqual(rc, 1)
        self.assertIn("no capture (idle)", err)


class WaitConfirmed(unittest.TestCase):
    """dmctl update after the reboot: the new image's health verdict (dm_health.h)."""

    class Mate(FakeMate):
        def __init__(self, version: str, pending_polls: int) -> None:
            super().__init__()
            self.version, self.pending_polls = version, pending_polls

        def ctrl_transfer(self, req_type, req, w_value=0, w_index=0, data=None):
            if req == dmctl.GET_VERSION:
                return self.version.encode()
            if req == dmctl.OTA:
                pending = self.pending_polls > 0
                self.pending_polls -= 1
                return struct.pack("<BBBxIII", 0, 0, int(pending), 0, 0, 0)
            return super().ctrl_transfer(req_type, req, w_value, w_index, data)

    def verdict(self, mates: list, timeout: float = 5.0) -> tuple[str, str]:
        seq = list(mates)  # what find_all returns, poll by poll (the last one repeats)
        with (
            unittest.mock.patch.object(
                dmctl,
                "find_all",
                side_effect=lambda s: [seq.pop(0) if len(seq) > 1 else seq[0]],
            ),
            unittest.mock.patch.object(time, "sleep"),
            unittest.mock.patch.object(usb.util, "dispose_resources"),
        ):
            return dmctl.wait_confirmed("X", "v2", timeout)

    def test_confirmed_after_a_while(self) -> None:
        m = self.Mate("v2", pending_polls=3)
        self.assertEqual(self.verdict([m]), ("confirmed", "v2"))

    def test_old_firmware_without_the_byte(self) -> None:
        self.assertEqual(self.verdict([self.Mate("v2", 0)]), ("confirmed", "v2"))

    def test_rolled_back(self) -> None:
        # the new image is up and pending, then the Mate comes back on the old one
        self.assertEqual(
            self.verdict(
                [self.Mate("v2", 99), self.Mate("v2", 99), self.Mate("v1", 0)]
            ),
            ("rolled back", "v1"),
        )

    def test_never_confirmed(self) -> None:
        with unittest.mock.patch.object(
            time, "monotonic", side_effect=[0.0, 1.0, 2.0, 99.0, 99.0]
        ):
            self.assertEqual(
                self.verdict([self.Mate("v2", 99)], timeout=10.0), ("unconfirmed", "v2")
            )
