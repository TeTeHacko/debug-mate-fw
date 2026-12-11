"""Host tests for `dmctl web`: a real HTTP server on localhost with a fake Mate.

Run with the script's own pinned dependencies:
    uv run --with-requirements tools/dmctl.py python -m unittest discover -s tests/tools -p 'test_dmctl_web.py'
"""

from __future__ import annotations

import contextlib
import io
import json
import re
import struct
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
from pathlib import Path

import usb.core
from test_dmctl import ROOT, FakeMate, dmctl


class Gone(FakeMate):
    """A Mate that was unplugged / reflashed: every request fails like libusb does."""

    def ctrl_transfer(self, *a, **kw):
        raise usb.core.USBError("No such device", errno=19)


class WebServer(unittest.TestCase):
    def setUp(self) -> None:
        self.devices: list[FakeMate | None] = []  # what connect() returns, in order
        self.connects = 0

        def connect() -> FakeMate | None:
            self.connects += 1
            return self.devices.pop(0) if self.devices else FakeMate()

        self.srv = dmctl.make_web_server(connect, "127.0.0.1", 0)
        self.base = f"http://127.0.0.1:{self.srv.server_address[1]}"
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def tearDown(self) -> None:
        self.srv.shutdown()
        self.srv.server_close()

    def get(self, path: str, data: bytes | None = None) -> tuple[int, bytes]:
        try:
            with urllib.request.urlopen(self.base + path, data=data, timeout=5) as r:
                return r.status, r.read()
        except urllib.error.HTTPError as e:
            return e.code, e.read()

    def test_page_and_api(self) -> None:
        code, body = self.get("/")
        self.assertEqual(code, 200)
        self.assertIn(b"XIAO Debug Mate", body)
        code, body = self.get("/api/status")
        self.assertEqual(code, 200)
        self.assertEqual(json.loads(body)["uart"]["baud"], 115200)
        self.assertEqual(self.get("/nope")[0], 404)
        self.assertEqual(self.get("/api/nope")[0], 404)

    def test_mate_missing_then_appears(self) -> None:
        self.devices = [None]
        code, body = self.get("/api/status")
        self.assertEqual((code, body), (503, b"Mate not connected\n"))
        self.assertEqual(self.get("/api/status")[0], 200, "found on the next request")
        self.assertEqual(self.get("/")[0], 200)

    def test_unplugged_mate_is_found_again(self) -> None:
        self.devices = [Gone(), FakeMate()]
        code, body = self.get("/api/status")
        self.assertEqual(code, 503)
        self.assertIn(b"USB", body)
        self.assertEqual(self.get("/api/status")[0], 200, "link dropped and re-found")
        self.assertEqual(self.connects, 2)
        self.assertEqual(self.get("/api/status")[0], 200)
        self.assertEqual(self.connects, 2, "a working device is kept")

    def test_bad_parameters(self) -> None:
        mate = FakeMate()
        self.devices = [mate]
        for path in ("/api/chart?tb=x", "/api/chart?tb=9", "/api/chart?tb=-1"):
            self.assertEqual(self.get(path)[0], 400, path)
        for query in (
            "baud=fast",
            "baud=5",
            "baud=6000000",
            "backlight=1",
            "backlight=101",
            "target=usb",
            "comp=maybe",
            "eol=crcr",
            "pullups=2",
            "saver=7",
            "saver=0",
            "backleds=2",
            "rotation=90",
            "boot=never",
            "wake=0",
        ):
            self.assertEqual(self.get("/api/set?" + query, data=b"")[0], 400, query)
        self.assertEqual(self.get("/api/uart?eol=nope", data=b"x")[0], 400)
        self.assertEqual(mate.out, [], "nothing reached the device")
        self.assertEqual(mate.uart_out, [])
        self.assertEqual(self.connects, 1, "a 400 does not drop the link")
        self.assertEqual(self.get("/api/status")[0], 200, "server still fine")

    def test_valid_set(self) -> None:
        mate = FakeMate()
        self.devices = [mate]
        code, _ = self.get(
            "/api/set?target=xiao&baud=115200&backlight=40&comp=raw&reset=1", data=b""
        )
        self.assertEqual(code, 200)
        d = dmctl
        self.assertEqual(
            mate.out,
            [
                (d.SET_TARGET, 0, 0),
                (d.SET_BAUD, 115200 & 0xFFFF, 115200 >> 16),
                (d.RESET_STATS, 0, 0),
                (d.COMP, 1, 0),
            ],
        )

    def test_prefs(self) -> None:
        mate = FakeMate()
        self.devices = [mate]
        self.assertEqual(self.get("/api/set?saver=30", data=b"")[0], 200)
        self.assertEqual(mate.prefs_req[-1], (0xFF1E, 0))
        self.assertEqual(self.get("/api/set?saver=off&backleds=0", data=b"")[0], 200)
        self.assertEqual(mate.prefs_req[-1], (0x0000, 0))
        self.assertEqual(self.get("/api/set?wake=1", data=b"")[0], 200)
        self.assertEqual(mate.prefs_req[-1], (0xFFFF, 1))
        self.assertEqual(self.get("/api/set?rotation=180", data=b"")[0], 200)
        self.assertEqual(mate.prefs_req[-1], (0xFFFF, 0x0200))
        self.assertEqual(self.get("/api/set?boot=last", data=b"")[0], 200)
        self.assertEqual(mate.prefs_req[-1], (0xFFFF, 0x4000))
        st = json.loads(self.get("/api/status")[1])
        self.assertEqual(
            (st["saver"], st["back_leds"], st["dimmed"], st["rotation"], st["boot"]),
            (0, False, False, 180, "last"),
        )

    def test_body_too_large(self) -> None:
        import http.client

        mate = FakeMate()
        self.devices = [mate]
        conn = http.client.HTTPConnection(
            "127.0.0.1", self.srv.server_address[1], timeout=5
        )
        conn.putrequest("POST", "/api/uart")
        conn.putheader("Content-Length", str(dmctl.WEB_BODY_MAX + 1))
        conn.endheaders()
        r = conn.getresponse()
        self.assertEqual(r.status, 413)
        conn.close()
        self.assertEqual(mate.uart_out, [])
        self.assertEqual(self.get("/api/status")[0], 200, "server still fine")

    def test_console_post(self) -> None:
        mate = FakeMate()
        self.devices = [mate]
        self.assertEqual(self.get("/api/uart?eol=crlf", data=b"help")[0], 200)
        self.assertEqual(mate.uart_out, [b"help\r\n"])

    def test_client_disconnect_is_silent(self) -> None:
        """A browser closing the connection mid-reply must not print a traceback."""
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            for exc in (
                BrokenPipeError(32, "Broken pipe"),
                ConnectionResetError(104, "reset"),
            ):
                try:
                    raise exc
                except OSError:
                    self.srv.handle_error(None, ("127.0.0.1", 1))
        self.assertEqual(err.getvalue(), "")
        with contextlib.redirect_stderr(err):
            try:
                raise KeyError("boom")
            except KeyError:
                self.srv.handle_error(None, ("127.0.0.1", 1))
        self.assertEqual(
            err.getvalue().strip(), "web: KeyError: 'boom'", "other errors: one line"
        )


class FakeSerial:
    """The Mate's CDC port: `feed` is what the board sends, `written` what the PC wrote."""

    def __init__(self) -> None:
        self.rx = bytearray()
        self.written = bytearray()
        self.closed = False
        self.timeout: float | None = 0
        self.lock = threading.Lock()

    @property
    def in_waiting(self) -> int:
        return len(self.rx)

    def feed(self, data: bytes) -> None:
        with self.lock:
            self.rx += data

    def read(self, n: int) -> bytes:
        if self.closed:
            raise OSError("closed")
        with self.lock:
            out, self.rx = bytes(self.rx[:n]), self.rx[n:]
        if not out:
            time.sleep(0.005)
        return out

    def write(self, data: bytes) -> int:
        if self.closed:
            raise OSError("closed")
        self.written += data
        return len(data)

    def reset_input_buffer(self) -> None:
        with self.lock:
            self.rx.clear()

    def close(self) -> None:
        self.closed = True


class SerialMate(FakeMate):
    serial_number = "0A1B2C3D4E5F"


def board_frame(n: int, color: int = 7) -> bytes:
    """What a board sends: a 4x2 mode (aspect 4:3), a palette, a pixel run, FRAME n."""
    dd = dmctl.dmdisplay_module()
    pal = bytes([0, 0, 0, 10, 20, 30, 255, 0, 0]) + bytes([1, 2, 3]) * 253
    return (
        dd.hello(4, 2, (4, 3))
        + dd.palette(pal)
        + dd.pixels(0, bytes([0, 1, 2, color, 0, 1, 2, 1]))
        + dd.frame(n)
    )


class DisplayApi(unittest.TestCase):
    """/api/display/*: frames from a fake CDC port, keys back as KEY packets."""

    def setUp(self) -> None:
        self.ports: list[FakeSerial] = []
        self.opened: list[tuple[str, int]] = []
        self.devices = []
        self.connects = 0

        def open_serial(port: str, baud: int) -> FakeSerial:
            self.opened.append((port, baud))
            self.ports.append(FakeSerial())
            return self.ports[-1]

        def connect() -> FakeMate:
            self.connects += 1
            return self.mate

        self.mate = SerialMate()
        self.srv = dmctl.make_web_server(
            connect,
            "127.0.0.1",
            0,
            lambda link: dmctl.WebDisplay(link, open_serial),
        )
        self.base = f"http://127.0.0.1:{self.srv.server_address[1]}"
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def tearDown(self) -> None:
        self.get("/api/display/stop", b"")
        self.srv.shutdown()
        self.srv.server_close()

    get = WebServer.get

    def post(self, path: str) -> tuple[int, bytes]:
        return self.get(path, b"")

    def test_start_frames_keys_stop(self) -> None:
        code, body = self.get("/api/display/state")
        self.assertEqual((code, json.loads(body)["running"]), (200, False))
        self.assertEqual(self.get("/api/display/frame")[0], 204, "nothing yet")
        code, body = self.post("/api/display/start?target=grove")
        self.assertEqual(code, 200, body)
        self.assertTrue(json.loads(body)["running"])
        self.assertEqual(
            self.opened, [("0A1B2C3D4E5F", 115200)], "the Mate's own UART rate"
        )
        self.assertIn((dmctl.SET_TARGET, 1, 0), self.mate.out, "UART on Grove")
        port = self.ports[0]
        self.assertIn(b"hello", bytes(port.written), "a receiver listens")
        port.feed(board_frame(1))
        code, frame = self.get("/api/display/frame?after=-1&wait=2000")
        self.assertEqual(code, 200)
        seq, w, h, an, ad, lost = struct.unpack_from(dmctl.DISPLAY_HEAD, frame)
        self.assertEqual((seq, w, h, an, ad, lost), (1, 4, 2, 4, 3, 0))
        self.assertEqual(len(frame), 14 + 768 + 8)
        self.assertEqual(frame[14 + 3 : 14 + 6], bytes([10, 20, 30]), "palette 1")
        self.assertEqual(frame[14 + 768 :], bytes([0, 1, 2, 7, 0, 1, 2, 1]))
        self.assertEqual(self.get(f"/api/display/frame?after={seq}")[0], 204)
        port.feed(board_frame(2))
        code, frame = self.get(f"/api/display/frame?after={seq}&wait=2000")
        self.assertEqual((code, struct.unpack_from("<I", frame)[0]), (200, 2))
        st = json.loads(self.get("/api/display/state")[1])
        self.assertEqual((st["w"], st["h"], st["frames"]), (4, 2, 2))
        dd = dmctl.dmdisplay_module()
        port.written.clear()
        self.assertEqual(self.post("/api/display/key?usage=82&down=1")[0], 200)
        self.assertEqual(self.post("/api/display/key?usage=44&down=1")[0], 200)
        self.assertEqual(self.post("/api/display/key?usage=44&down=0")[0], 200)
        self.assertEqual(
            bytes(port.written),
            dd.key(0x52, True) + dd.key(0x2C, True) + dd.key(0x2C, False),
        )
        port.written.clear()
        code, body = self.post("/api/display/stop")  # the up arrow is still down
        self.assertEqual((code, json.loads(body)["running"]), (200, False))
        self.assertEqual(bytes(port.written), dd.key(0x52, False), "released")
        self.assertTrue(port.closed, "the port is released")
        self.assertEqual(self.get("/api/display/frame")[0], 204)
        self.assertEqual(self.post("/api/display/key?usage=4&down=1")[0], 400)
        self.assertEqual(self.post("/api/display/start")[0], 200, "can start again")
        self.assertEqual(len(self.ports), 2)

    def test_key_validation(self) -> None:
        self.post("/api/display/start")
        self.ports[0].written.clear()
        for q in ("usage=0&down=1", "usage=256&down=1", "usage=4&down=2", "usage=x"):
            self.assertEqual(self.post(f"/api/display/key?{q}")[0], 400, q)
        self.assertEqual(self.post("/api/display/start?target=lan")[0], 400)
        self.assertEqual(self.post("/api/display/start?baud=x")[0], 400)
        self.assertEqual(bytes(self.ports[0].written), b"")
        self.assertEqual(self.post("/api/display/nope")[0], 404)

    def test_port_error_ends_the_display(self) -> None:
        self.post("/api/display/start")
        self.ports[0].closed = True  # unplugged
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            st = json.loads(self.get("/api/display/state")[1])
            if not st["running"]:
                break
            time.sleep(0.02)
        self.assertFalse(st["running"])
        self.assertIn("serial port", st["error"])

    def test_start_with_baud_and_lease(self) -> None:
        self.assertEqual(self.post("/api/display/start?baud=2000000")[0], 200)
        self.assertEqual(self.opened[0][1], 2000000)

    def test_page_uses_only_existing_endpoints(self) -> None:
        """Every /api/display/NAME the page calls is one the server answers (not a 404)."""
        page = (ROOT / "tools/web/index.html").read_text()
        names = set(re.findall(r"/api/display/(\w+)", page))
        names |= set(re.findall(r'bdPost\("(\w+)"', page))
        self.assertEqual(names, {"state", "frame", "start", "stop", "key"})
        for name in names:
            body = None if name in ("state", "frame") else b""  # GET / POST
            code = self.get(f"/api/display/{name}", body)[0]
            self.assertNotEqual(code, 404, name)


class DisplayLease(unittest.TestCase):
    def test_held_by_someone_else_refuses_and_a_free_mate_is_taken_then_released(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            lock = Path(tmp) / "mate.lock"
            link = dmctl.MateLink(lambda: SerialMate())
            ports: list[FakeSerial] = []

            def open_serial(port: str, baud: int) -> FakeSerial:
                ports.append(FakeSerial())
                return ports[-1]

            disp = dmctl.WebDisplay(link, open_serial, lambda: lock, None)
            holder = dmctl.lock_take(lock, "another session")
            with self.assertRaises(dmctl.LockHeld):
                disp.start("xiao", None)
            self.assertFalse(ports, "the port stays untouched")
            dmctl.lock_release(lock, holder)
            disp.start("xiao", None)
            self.assertEqual(
                (dmctl.lock_state(lock) or {}).get("who"), "dmctl web display"
            )
            disp.stop()
            self.assertIsNone(dmctl.lock_state(lock), "released with the display")
            mine = dmctl.lock_take(lock, "me")
            disp2 = dmctl.WebDisplay(link, open_serial, lambda: lock, mine)
            disp2.start("xiao", None)
            disp2.stop()
            self.assertEqual(
                (dmctl.lock_state(lock) or {}).get("token"), mine, "the session's stays"
            )


class Link(unittest.TestCase):
    def test_calls_are_serialized(self) -> None:
        """The TUI polls and acts from different threads: device calls must never overlap."""
        import time

        state = {"busy": False, "overlaps": 0, "calls": 0}

        class Slow:
            def ctrl_transfer(self, *a, **kw):
                if state["busy"]:
                    state["overlaps"] += 1
                state["busy"] = True
                time.sleep(0.002)
                state["busy"] = False
                state["calls"] += 1
                return b""

        link = dmctl.MateLink(Slow)
        threads = [
            threading.Thread(
                target=lambda: [
                    link.call(lambda d: d.ctrl_transfer()) for _ in range(20)
                ]
            )
            for _ in range(4)
        ]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        self.assertEqual((state["calls"], state["overlaps"]), (80, 0))

    def test_usb_error_drops_and_refinds(self) -> None:
        made = []

        def connect():
            made.append(Gone() if not made else FakeMate())
            return made[-1]

        link = dmctl.MateLink(connect)
        with self.assertRaises(usb.core.USBError):
            link.call(
                lambda d: d.ctrl_transfer(dmctl.REQ_IN, dmctl.GET_STATUS, 0, 0, 64)
            )
        self.assertIsNone(link.dev)
        link.call(lambda d: d.ctrl_transfer(dmctl.REQ_IN, dmctl.GET_STATUS, 0, 0, 64))
        self.assertEqual(len(made), 2)


class WebUpdateApi(WebServer):
    def test_update_info(self) -> None:
        from unittest import mock

        rel = {"tag": "v9.9.9", "url": "https://example/r", "zip": "z", "sums": "s"}
        with mock.patch.object(dmctl, "latest_release", return_value=rel) as lr:
            code, body = self.get("/api/update")
            self.get("/api/update")  # cached: GitHub is asked once an hour
            self.assertEqual(lr.call_count, 1)
            self.get("/api/update?check=1")
            self.assertEqual(lr.call_count, 2)
        self.assertEqual(code, 200)
        u = json.loads(body)
        self.assertEqual(
            (u["current"], u["latest"], u["error"]), ("9f5c966", "v9.9.9", "")
        )
        self.assertEqual(u["job"]["state"], "idle")
        self.assertTrue(u["newer"])  # the fake Mate runs a build without a tag

    def test_update_offline(self) -> None:
        from unittest import mock

        with mock.patch.object(
            dmctl, "latest_release", side_effect=OSError("no network")
        ):
            u = json.loads(self.get("/api/update")[1])
            self.assertEqual(u["latest"], "")
            self.assertIn("no network", u["error"])
            code, _body = self.get("/api/update", data=b"")
        self.assertEqual(code, 400)


class Cli(unittest.TestCase):
    def test_tui_starts_without_a_mate(self) -> None:
        """`dmctl tui` hands over to dmtui.py (which waits for the Mate) without needing one."""
        from unittest import mock

        with (
            mock.patch.object(
                dmctl, "find", side_effect=AssertionError("find() called")
            ),
            mock.patch.object(
                dmctl.subprocess, "run", return_value=mock.Mock(returncode=0)
            ) as run,
            mock.patch.object(dmctl.sys, "argv", ["dmctl", "tui"]),
        ):
            self.assertEqual(dmctl.main(), 0)
        self.assertTrue(run.call_args[0][0][0].endswith("dmtui.py"))


if __name__ == "__main__":
    unittest.main()
