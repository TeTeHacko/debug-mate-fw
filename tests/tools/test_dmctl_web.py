"""Host tests for `dmctl web`: a real HTTP server on localhost with a fake Mate.

Run with the script's own pinned dependencies:
    uv run --with-requirements tools/dmctl.py python -m unittest discover -s tests/tools -p 'test_dmctl_web.py'
"""

from __future__ import annotations

import concurrent.futures
import contextlib
import io
import json
import math
import re
import shutil
import struct
import subprocess
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
from pathlib import Path

import usb.core
from test_dmctl import ROOT, FakeMate, app_image, dmctl


class LaMate(FakeMate):
    """A logic analyzer that records how it was armed (wValue 1)."""

    def __init__(self) -> None:
        super().__init__()
        self.armed: list[int] = []

    def ctrl_transfer(self, req_type, req, w_value=0, w_index=0, data=None):
        if req != dmctl.LA:
            return super().ctrl_transfer(req_type, req, w_value, w_index, data)
        if w_value == 1:
            self.armed.append(w_index & 0xFF)
        return struct.pack(
            dmctl.LA_FMT, 1 if self.armed else 0, 0, 0, 0, 4_000_000, 16384, 1 << 20
        )


class Gone(FakeMate):
    """A Mate that was unplugged / reflashed: every request fails like libusb does."""

    def ctrl_transfer(self, *a, **kw):
        raise usb.core.USBError("No such device", errno=19)


class WebBase(unittest.TestCase):
    def setUp(self) -> None:
        self.devices: list[FakeMate | None] = []  # what connect() returns, in order
        self.connects = 0

        def connect() -> FakeMate | None:
            self.connects += 1
            return self.devices.pop(0) if self.devices else FakeMate()

        def display(link: dmctl.MateLink) -> dmctl.WebDisplay:
            self.disp = dmctl.WebDisplay(link)
            return self.disp

        self.srv = dmctl.make_web_server(connect, "127.0.0.1", 0, display)
        self.base = f"http://127.0.0.1:{self.srv.server_address[1]}"
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def tearDown(self) -> None:
        self.srv.shutdown()
        self.srv.server_close()

    def get(self, path: str, data: bytes | None = None) -> tuple[int, bytes]:
        """A request the page itself sends: a POST (data given) carries Origin + X-Dmctl."""
        headers = {"Origin": self.base, "X-Dmctl": "1"} if data is not None else {}
        return self.request(path, data, headers)[:2]

    def request(
        self,
        path: str,
        data: bytes | None = None,
        headers: dict[str, str] | None = None,
        method: str | None = None,
    ) -> tuple[int, bytes, dict[str, str]]:
        req = urllib.request.Request(
            self.base + path, data=data, headers=headers or {}, method=method
        )
        try:
            with urllib.request.urlopen(req, timeout=5) as r:
                return r.status, r.read(), dict(r.headers)
        except urllib.error.HTTPError as e:
            return e.code, e.read(), dict(e.headers)


class WebServer(WebBase):
    def test_page_and_api(self) -> None:
        code, body = self.get("/")
        self.assertEqual(code, 200)
        self.assertIn(b"<title>TTH Debug Mate</title>", body)
        self.assertIn(b"<h1>TTH Debug Mate</h1>", body)
        code, body = self.get("/api/status")
        self.assertEqual(code, 200)
        self.assertEqual(json.loads(body)["uart"]["baud"], 115200)
        self.assertEqual(self.get("/nope")[0], 404)
        self.assertEqual(self.get("/api/nope")[0], 404)

    def test_dashboard_font_is_local(self) -> None:
        self.assertIn(b"/montserrat.woff2", self.get("/")[1])
        code, body, headers = self.request("/montserrat.woff2")
        self.assertEqual(code, 200)
        self.assertEqual(headers["Content-Type"], "font/woff2")
        self.assertEqual(body[:4], b"wOF2")
        self.assertEqual(self.connects, 0)

    def test_dashboard_favicon_is_local(self) -> None:
        self.assertIn(b'href="/favicon.svg"', self.get("/")[1])
        code, body, headers = self.request("/favicon.svg")
        self.assertEqual(code, 200)
        self.assertEqual(headers["Content-Type"], "image/svg+xml")
        self.assertTrue(body.startswith(b"<svg "))
        self.assertEqual(self.connects, 0)

    def test_la_arming_is_a_post(self) -> None:
        mate = LaMate()
        self.devices = [mate]
        self.assertEqual(self.get("/api/la")[0], 200)
        self.assertEqual(self.get("/api/la?arm=now&ms=1")[0], 200)  # a GET only reads
        self.assertEqual(mate.armed, [])
        code, body = self.get("/api/la?arm=now&ms=1", b"")
        self.assertEqual(code, 200)
        self.assertEqual(json.loads(body)["state"], "armed")
        self.assertEqual(mate.armed, [dmctl.LA_TRIGGERS.index("now")])
        self.assertEqual(self.get("/api/la?arm=nope", b"")[0], 400)
        self.assertEqual(self.get("/api/la", b"")[0], 400, "arm is required")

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
            "leds=maybe",
            "backlight_off=2",
            "saver=7",
            "saver=0",
            "backleds=2",
            "rotation=90",
            "boot=never",
            "wheel=sideways",
            "timestamps=maybe",
            "fit=outside",
            "corner=1",
            "corner=7",
            "corner=121",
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

    def test_backlight_reply_is_the_applied_value(self) -> None:
        mate = FakeMate()
        self.devices = [mate]
        code, body = self.get("/api/set?backlight=42", data=b"")
        self.assertEqual(code, 200)
        self.assertIn(b"backlight=40", body)
        code, body = self.get("/api/set?reset=1", data=b"")
        self.assertNotIn(b"backlight", body)

    def test_web_page_backlight_steps_of_five(self) -> None:
        page = (ROOT / "tools" / "web" / "index.html").read_text()
        self.assertRegex(page, r'id="bl"[^>]*step="5"')
        self.assertIn("backlight=(", page, "the slider shows the applied value")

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
        self.assertEqual(self.get("/api/set?wheel=inverted", data=b"")[0], 200)
        self.assertEqual(mate.prefs_req[-1], (0xFFFF, 2 << 1))
        self.assertEqual(
            self.get("/api/set?timestamps=on&fit=inside", data=b"")[0], 200
        )
        self.assertEqual(mate.prefs_req[-1], (0xFFFF, (2 << 4) | (2 << 6)))
        self.assertEqual(self.get("/api/set?corner=80", data=b"")[0], 200)
        self.assertIn((dmctl.SET_CORNER, 80, 0), mate.out)
        st = json.loads(self.get("/api/status")[1])
        self.assertEqual(
            (
                st["saver"],
                st["back_leds"],
                st["dimmed"],
                st["rotation"],
                st["boot"],
                st["wheel_inverted"],
                st["uart_ts"],
                st["disp_inside"],
                st["loopback"],
            ),
            (0, False, False, 180, "last", True, True, True, False),
        )

    def test_dark_flags_backlight_and_led_output(self) -> None:
        mate = FakeMate()
        self.devices = [mate]
        st = json.loads(self.get("/api/status")[1])
        self.assertEqual(
            (st["dark_known"], st["backlight_off"], st["leds_off"]),
            (True, False, False),
        )
        self.assertEqual(self.get("/api/set?leds=off", data=b"")[0], 200)
        self.assertEqual(mate.dark, 1)
        st = json.loads(self.get("/api/status")[1])
        self.assertEqual((st["leds_off"], st["backlight_off"]), (True, False))
        self.assertEqual(self.get("/api/set?backlight_off=1", data=b"")[0], 200)
        self.assertEqual(mate.dark, 3, "the other DARK bit is preserved")
        st = json.loads(self.get("/api/status")[1])
        self.assertEqual((st["leds_off"], st["backlight_off"]), (True, True))
        self.assertEqual(self.get("/api/set?leds=on", data=b"")[0], 200)
        self.assertEqual(mate.dark, 2)
        self.assertEqual(self.get("/api/set?backlight_off=0", data=b"")[0], 200)
        self.assertEqual(mate.dark, 0)

    def test_body_too_large(self) -> None:
        import http.client

        mate = FakeMate()
        self.devices = [mate]
        conn = http.client.HTTPConnection(
            "127.0.0.1", self.srv.server_address[1], timeout=5
        )
        conn.putrequest("POST", "/api/uart")
        conn.putheader("Origin", self.base)
        conn.putheader("X-Dmctl", "1")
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

    get = WebBase.get
    request = WebBase.request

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


class UartApi(unittest.TestCase):
    """/api/uart/log|raw|clear: the live CDC console, display frames hidden by default."""

    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.lock_path = Path(tmp.name) / "mate.lock"
        self.ports: list[FakeSerial] = []
        self.opened: list[tuple[str, int]] = []

        def open_serial(port: str, baud: int) -> FakeSerial:
            if any(not p.closed for p in self.ports):
                raise OSError("the CDC port already has a reader")
            self.opened.append((port, baud))
            self.ports.append(FakeSerial())
            return self.ports[-1]

        self.mate = SerialMate()
        self.srv = dmctl.make_web_server(
            lambda: self.mate,
            "127.0.0.1",
            0,
            display=lambda link: dmctl.WebDisplay(
                link, open_serial, lambda: self.lock_path
            ),
            uart=lambda link: dmctl.WebUart(link, open_serial),
        )
        self.base = f"http://127.0.0.1:{self.srv.server_address[1]}"
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def tearDown(self) -> None:
        self.srv.shutdown()
        self.srv.server_close()

    get = WebBase.get
    request = WebBase.request

    def post(self, path: str) -> tuple[int, bytes]:
        return self.get(path, b"")

    def wait_for(self, pred: object, timeout: float = 5) -> dict:
        deadline = time.monotonic() + timeout
        last: dict = {}
        while time.monotonic() < deadline:
            code, body = self.get("/api/uart/log?after=-1&max=200")
            self.assertEqual(code, 200)
            last = json.loads(body)
            if pred(last):  # type: ignore[operator]
                return last
            time.sleep(0.02)
        self.fail(f"condition not reached, last: {last}")

    def test_text_hides_display_frames_and_raw_modes_show_every_byte(self) -> None:
        code, body = self.get("/api/uart/log?after=-1&max=200")
        self.assertEqual(code, 200)
        self.assertEqual(json.loads(body)["lines"], [])
        self.assertEqual(self.opened, [("0A1B2C3D4E5F", 115200)])
        port = self.ports[0]
        frame = board_frame(1)
        port.feed(b"boot\r\n" + frame + b"after\n")
        st = self.wait_for(lambda r: len(r["lines"]) >= 2 and r["frames"] >= 1)
        texts = [line["text"] for line in st["lines"]]
        self.assertEqual(texts[:2], ["boot", "after"])
        self.assertNotIn(".", texts[:2], "display frame bytes are hidden in text mode")
        self.assertEqual(st["frames"], 1)
        self.assertEqual(st["errors"], 0)
        self.assertTrue(all("wall_ms" in line for line in st["lines"]))

        raw = b"boot\r\n" + frame + b"after\n"
        code, ascii_body = self.get("/api/uart/raw?mode=ascii")
        self.assertEqual(code, 200)
        self.assertEqual(ascii_body.decode(), dmctl.raw_ascii(raw))
        code, hex_body = self.get("/api/uart/raw?mode=hex")
        self.assertEqual(code, 200)
        self.assertEqual(hex_body.decode(), dmctl.raw_hex(raw, 0))
        self.assertIn(b"|boot", hex_body)
        self.assertEqual(self.get("/api/uart/raw?mode=nope")[0], 400)

        # the raw ring keeps the last 8 KiB with the absolute offset in the hex dump
        big = b"x" * 10000
        port.feed(big)
        st = self.wait_for(lambda r: r["rx"] >= len(raw) + len(big))
        self.assertGreaterEqual(st["rx"], len(raw) + len(big))
        code, ascii_body = self.get("/api/uart/raw?mode=ascii")
        self.assertEqual(len(ascii_body), dmctl.UART_RAW_BYTES)
        base = len(raw) + len(big) - dmctl.UART_RAW_BYTES
        code, hex_body = self.get("/api/uart/raw?mode=hex")
        self.assertEqual(hex_body.split(b"\n", 1)[0][:8], f"{base:08x}".encode())

        # Clear empties the console and the raw ring
        self.assertEqual(self.post("/api/uart/clear")[0], 200)
        code, body = self.get("/api/uart/log?after=-1&max=200")
        self.assertEqual(json.loads(body)["lines"], [])
        self.assertEqual(self.get("/api/uart/raw?mode=ascii")[1], b"")

    def test_display_and_console_share_the_cdc_reader(self) -> None:
        self.assertEqual(self.get("/api/uart/log")[0], 200)
        monitor = self.ports[0]
        code, body = self.post("/api/display/start")
        self.assertEqual(code, 200, body)
        self.assertTrue(monitor.closed, "the display took over the port")
        port = self.ports[1]
        self.assertEqual(self.get("/api/uart", b"start")[0], 200)
        self.assertEqual(self.mate.uart_out, [b"start\n"])
        frame = board_frame(1)
        port.feed(b"started\r\n" + frame)
        self.assertEqual(self.get("/api/display/frame?wait=2000")[0], 200)
        st = self.wait_for(lambda r: r["frames"] == 1)
        self.assertEqual([line["text"] for line in st["lines"]], ["started"])
        self.assertEqual(st["error"], "")
        self.assertEqual(
            self.get("/api/uart/raw?mode=hex")[1].decode(),
            dmctl.raw_hex(b"started\r\n" + frame, 0),
        )
        self.assertEqual(self.post("/api/display/key?usage=82&down=1")[0], 200)
        port.feed(board_frame(2, color=8))
        code, picture = self.get("/api/display/frame?after=1&wait=2000")
        self.assertEqual(code, 200)
        self.assertEqual(picture[-5], 8)
        port.feed(b"finished\n")
        self.wait_for(lambda r: len(r["lines"]) == 2)
        self.assertEqual(len(self.ports), 2)
        self.assertTrue(json.loads(self.get("/api/display/state")[1])["running"])

        self.assertEqual(self.post("/api/display/stop")[0], 200)
        self.assertTrue(port.closed)
        self.assertIsNone(dmctl.lock_state(self.lock_path))
        self.assertEqual(self.get("/api/uart/log")[0], 200)
        self.assertEqual(len(self.ports), 3, "the monitor can read CDC again")

    def test_console_respects_another_sessions_lease(self) -> None:
        dmctl.lock_take(self.lock_path, "another session")
        code, body = self.get("/api/uart", b"start")
        self.assertEqual(code, 423)
        self.assertIn(b"another session", body)
        self.assertEqual(self.mate.uart_out, [])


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
    def test_mutating_requests_check_lease(self) -> None:
        from unittest import mock

        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.object(dmctl, "latest_release") as latest,
        ):
            path = Path(tmp) / "mate.lock"
            token = dmctl.lock_take(path, "another session")
            self.disp.lock_path_fn = lambda: path
            mate = LaMate()
            self.devices.append(mate)
            paths = (
                "/api/set?target=xiao",
                "/api/update",
                "/api/la?arm=edge",
                "/api/measure?action=reset",
            )
            for endpoint in paths:
                with self.subTest(endpoint=endpoint):
                    code, body = self.get(endpoint, b"")
                    self.assertEqual(code, 423, body)
                    self.assertIn(b"another session", body)
            latest.assert_not_called()
            self.assertEqual(self.get("/api/status")[0], 200)
            self.assertEqual(mate.out, [])
            self.assertEqual(mate.armed, [])
            self.disp.lease = token
            for endpoint in (paths[0], paths[2], paths[3]):
                with self.subTest(endpoint=endpoint):
                    self.assertEqual(self.get(endpoint, b"")[0], 200)
            self.assertIn((dmctl.SET_TARGET, 0, 0), mate.out)
            self.assertIn((dmctl.RESET_STATS, 0, 0), mate.out)
            self.assertEqual(len(mate.armed), 1)

    def test_update_lookup_leaves_status_responsive(self) -> None:
        from unittest import mock

        entered = threading.Event()
        finish = threading.Event()

        def release() -> dict:
            entered.set()
            if not finish.wait(5):
                raise OSError("test timed out waiting to finish lookup")
            return {"tag": "v9.9.9", "url": "https://example/r"}

        with (
            mock.patch.object(dmctl, "latest_release", side_effect=release),
            concurrent.futures.ThreadPoolExecutor() as pool,
        ):
            update = pool.submit(self.get, "/api/update?check=1")
            try:
                self.assertTrue(entered.wait(2))
                status = pool.submit(self.get, "/api/status")
                self.assertEqual(status.result(timeout=2)[0], 200)
            finally:
                finish.set()
            code, body = update.result(timeout=2)
            self.assertEqual(code, 200)
            self.assertEqual(json.loads(body)["latest"], "v9.9.9")

    def test_update_rechecks_lease_after_downloading_image(self) -> None:
        from unittest import mock

        link = dmctl.MateLink(FakeMate)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "mate.lock"
            update = dmctl.WebUpdate(link, lambda: dmctl.lock_guard(path, None))

            def download(rel: dict) -> bytes:
                dmctl.lock_take(path, "another session")
                return app_image()

            with (
                mock.patch.object(
                    dmctl, "latest_release", return_value={"tag": "v9.9.9"}
                ),
                mock.patch.object(dmctl, "release_image", side_effect=download),
                mock.patch.object(dmctl, "ota_send") as send,
            ):
                update.start()
                assert update.thread is not None
                update.thread.join(2)
                self.assertEqual(update.job["state"], "error")
                self.assertIn("another session", update.job["message"])
                send.assert_not_called()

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


class WebOrigin(WebBase):
    """DNS rebinding / cross-site requests: Host and Origin checks, the custom header, no CORS."""

    post_path = "/api/set?backlight=42"

    def setUp(self) -> None:
        super().setUp()
        self.port = self.srv.server_address[1]

    def no_cors(self, headers: dict[str, str]) -> None:
        self.assertEqual(
            [k for k in headers if k.lower().startswith("access-control")], []
        )

    def test_own_page_requests_work(self) -> None:
        for host in (f"127.0.0.1:{self.port}", f"localhost:{self.port}"):
            self.assertEqual(self.request("/", headers={"Host": host})[0], 200, host)
            self.assertEqual(
                self.request("/api/status", headers={"Host": host})[0], 200
            )
            h = {"Host": host, "Origin": f"http://{host}", "X-Dmctl": "1"}
            code, _, hdrs = self.request(self.post_path, b"", h)
            self.assertEqual(code, 200, host)
            self.no_cors(hdrs)

    def test_wrong_host_refused_everywhere(self) -> None:
        for host in (
            "evil.example",
            f"evil.example:{self.port}",
            f"127.0.0.1:{self.port + 1}",
            "127.0.0.1",
            f"127.0.0.1.evil.example:{self.port}",
            f"[::1]:{self.port}",
            "",
        ):
            for path in ("/", "/api/status", "/api/display/state"):
                code, _, hdrs = self.request(path, headers={"Host": host})
                self.assertEqual(code, 403, f"GET {path} Host={host!r}")
                self.no_cors(hdrs)
            h = {"Host": host, "Origin": f"http://{host}", "X-Dmctl": "1"}
            self.assertEqual(self.request(self.post_path, b"", h)[0], 403, host)
        self.assertEqual(self.connects, 0, "the device was never opened")

    def test_post_needs_own_origin(self) -> None:
        for origin in (
            "http://evil.example",
            f"http://evil.example:{self.port}",
            "null",
            f"https://127.0.0.1:{self.port}",
            f"http://127.0.0.1:{self.port + 1}",
            f"http://localhost:{self.port}",  # not the Host this request used
            "",
        ):
            h = {"Origin": origin, "X-Dmctl": "1"}
            code, _, hdrs = self.request(self.post_path, b"", h)
            self.assertEqual(code, 403, origin)
            self.no_cors(hdrs)
        # no Origin at all (curl, a stripped request)
        self.assertEqual(self.request(self.post_path, b"", {"X-Dmctl": "1"})[0], 403)
        self.assertEqual(self.connects, 0, "the device was never opened")

    def test_post_needs_custom_header(self) -> None:
        self.assertEqual(
            self.request(self.post_path, b"", {"Origin": self.base})[0], 403
        )
        h = {"Origin": self.base, "X-Dmctl": "0"}
        self.assertEqual(self.request(self.post_path, b"", h)[0], 403)

    def test_every_post_endpoint_is_checked(self) -> None:
        for path in (
            "/api/set?backlight=42",
            "/api/uart?eol=lf",
            "/api/update",
            "/api/la?arm=now",
            "/api/display/start",
            "/api/measure?action=stop",
            "/api/uart/clear",
            "/api/nope",
        ):
            h = {"Origin": "http://evil.example", "X-Dmctl": "1"}
            self.assertEqual(self.request(path, b"x", h)[0], 403, path)

    def test_no_preflight_answer(self) -> None:
        h = {"Origin": "http://evil.example", "Access-Control-Request-Method": "POST"}
        code, _, hdrs = self.request(self.post_path, headers=h, method="OPTIONS")
        self.assertGreaterEqual(code, 400)
        self.no_cors(hdrs)

    def test_page_posts_carry_the_header(self) -> None:
        page = (ROOT / "tools/web/index.html").read_text()
        self.assertEqual(
            len(re.findall(r'method: "POST"', page)), 1
        )  # the shared POST options
        self.assertIn('headers: {"X-Dmctl": "1"}', page)
        self.assertNotIn("get(`/api/la?arm", page)


class FakeStream:
    """A fake bulk IN sample stream: feed() queues transfer bytes for WebSamples."""

    def __init__(self, session: int = 7) -> None:
        self.session = session
        self.cond = threading.Condition()
        self.queue: list[bytes] = []
        self.closed = False

    def feed(self, data: bytes) -> None:
        with self.cond:
            self.queue.append(data)
            self.cond.notify_all()

    def read(self, timeout_ms: int = 500) -> bytes:
        with self.cond:
            self.cond.wait_for(lambda: self.queue or self.closed, timeout_ms / 1000)
            if self.closed:
                raise usb.core.USBError("closed")
            return self.queue.pop(0) if self.queue else b""

    def close(self) -> None:
        with self.cond:
            self.closed = True
            self.cond.notify_all()


def stream_frames(
    samples: list[tuple[int, float, float]], session: int = 7
) -> list[bytes]:
    """512 B sample-stream frames for (t_us, current_A, voltage_V) samples."""
    out: list[bytes] = []
    for seq, start in enumerate(range(0, len(samples), dmctl.StreamDecoder.MAX_COUNT)):
        chunk = samples[start : start + dmctl.StreamDecoder.MAX_COUNT]
        frame = bytearray(dmctl.FRAME)
        dt = 0
        prev = chunk[0][0]
        dmctl.FRAME_HDR.pack_into(
            frame, 0, dmctl.MAGIC, 1, len(chunk), session, seq, prev
        )
        off = dmctl.FRAME_HDR.size
        for t, cur, volt in chunk:
            dt = max(0, min(65535, t - prev)) if off > dmctl.FRAME_HDR.size else 0
            dmctl.FRAME_SAMPLE.pack_into(frame, off, dt, 1, 0, cur, volt)
            off += dmctl.FRAME_SAMPLE.size
            prev = t
        out.append(bytes(frame))
    return out


class HostPowerApi(unittest.TestCase):
    def setUp(self) -> None:
        self.mate = FakeMate()
        self.stream = FakeStream(7)
        self.opened: list[object] = []

        def opener(dev: object) -> FakeStream:
            self.opened.append(dev)
            return self.stream

        def connect() -> FakeMate:
            return self.mate

        self.srv = dmctl.make_web_server(
            connect,
            "127.0.0.1",
            0,
            samples=lambda link: dmctl.WebSamples(link, opener),
        )
        self.base = f"http://127.0.0.1:{self.srv.server_address[1]}"
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def tearDown(self) -> None:
        self.srv.shutdown()
        self.srv.server_close()

    get = WebBase.get
    request = WebBase.request

    def post(self, path: str) -> tuple[int, bytes]:
        return self.get(path, b"")

    def wait_samples(self, n: int) -> dict:
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            st = json.loads(self.get("/api/status")[1])
            if st["stream"]["samples"] >= n:
                return st
            time.sleep(0.02)
        self.fail(f"stream did not reach {n} samples: {st['stream']}")

    def test_stream_stats_chart_and_measure(self) -> None:
        st = json.loads(self.get("/api/status")[1])
        self.assertTrue(st["caps"]["stream"])
        self.assertTrue(st["caps"]["host_stats"])
        self.assertTrue(st["caps"]["rolling_chart"])
        self.assertEqual(st["stream"]["session"], 7)
        self.assertEqual(len(self.opened), 1)
        # 101 samples at 1 mA, 3.3 V every 2 ms = 0.2 s
        samples = [(1_000_000 + i * 2000, 0.001, 3.3) for i in range(101)]
        for frame in stream_frames(samples):
            self.stream.feed(frame)
        st = self.wait_samples(101)
        m = st["measure"]
        self.assertTrue(m["available"] and m["running"] and m["started"])
        self.assertEqual(m["samples"], 101)
        self.assertAlmostEqual(m["t_s"], 0.2, places=3)
        self.assertAlmostEqual(m["I_avg"], 0.001, places=6)
        self.assertAlmostEqual(m["I_rms"], 0.001, places=6)
        self.assertAlmostEqual(m["U_avg"], 3.3, places=3)
        self.assertAlmostEqual(m["P_avg"], 0.0033, places=5)
        self.assertAlmostEqual(m["Q_mAh"], 0.001 * 0.2 / 3600 * 1000, places=5)

        code, body, headers = self.request("/api/power/chart?span=1&cols=100")
        self.assertEqual(code, 200)
        self.assertEqual(headers["Content-Type"], "application/octet-stream")
        bin_us, n = struct.unpack_from("<II", body)
        self.assertEqual((bin_us, n), (10_000, 100))
        self.assertEqual(len(body), 8 + 12 * 100)
        last = struct.unpack_from("<fff", body, 8 + 12 * 99)
        for v in last:
            self.assertAlmostEqual(v, 0.001, places=6)
        first = struct.unpack_from("<fff", body, 8)
        self.assertTrue(all(math.isnan(v) for v in first), "empty column is NaN")
        self.assertEqual(self.get("/api/power/chart?span=2")[0], 400)
        self.assertEqual(self.get("/api/power/chart?span=1&cols=0")[0], 400)

        # Stop freezes the host window; more samples still arrive in the stream
        code, body = self.post("/api/measure?action=stop")
        self.assertEqual(code, 200)
        self.assertFalse(json.loads(body)["running"])
        for frame in stream_frames(
            [(1_200_000 + i * 2000, 0.02, 3.3) for i in range(50)], session=7
        ):
            self.stream.feed(frame)
        self.wait_samples(151)
        stopped = json.loads(self.get("/api/power/stats")[1])
        self.assertFalse(stopped["running"])
        self.assertEqual(stopped["samples"], 101)

        # Start begins a clean window; Reset also resets the firmware session (RESET_STATS)
        self.assertEqual(self.post("/api/measure?action=start")[0], 200)
        fresh = json.loads(self.get("/api/power/stats")[1])
        self.assertTrue(fresh["running"])
        self.assertFalse(fresh["started"])
        self.assertEqual(fresh["samples"], 0)
        self.mate.out.clear()
        code, body = self.post("/api/measure?action=reset")
        self.assertEqual(code, 200)
        self.assertIn((dmctl.RESET_STATS, 0, 0), self.mate.out)
        reset = json.loads(body)
        self.assertFalse(reset["running"])
        self.assertEqual(reset["samples"], 0)
        self.assertEqual(self.post("/api/measure")[0], 400)
        self.assertEqual(self.post("/api/measure?action=bad")[0], 400)

    def test_power_readings_use_the_mates_smoothed_display_values(self) -> None:
        # the stream's samples are smoothed like the Mate; GET_STATUS's unsmoothed 200 ms
        # window (5.01 V / 7.2 mA in FakeMate) is not what the page shows
        samples = [(1_000_000 + i * 2000, 0.001, 3.3) for i in range(301)]
        for frame in stream_frames(samples):
            self.stream.feed(frame)
        st = self.wait_samples(301)
        self.assertAlmostEqual(st["U"], 3.3, places=3)
        self.assertAlmostEqual(st["I"], 0.001, places=5)
        self.assertAlmostEqual(st["P"], 0.0033, places=6)
        self.assertNotAlmostEqual(st["U"], 5.01, places=2)

    def test_no_stream_falls_back_by_capability(self) -> None:
        self.stream.close()
        # a fresh server with the default USB opener against FakeMate (no stream endpoints)
        srv = dmctl.make_web_server(lambda: FakeMate(), "127.0.0.1", 0)
        base = f"http://127.0.0.1:{srv.server_address[1]}"
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        try:

            def get(path: str, data: bytes | None = None) -> tuple[int, bytes]:
                req = urllib.request.Request(
                    base + path,
                    data=data,
                    headers={"Origin": base, "X-Dmctl": "1"}
                    if data is not None
                    else {},
                )
                try:
                    with urllib.request.urlopen(req, timeout=5) as r:
                        return r.status, r.read()
                except urllib.error.HTTPError as e:
                    return e.code, e.read()

            st = json.loads(get("/api/status")[1])
            self.assertFalse(st["caps"]["stream"])
            self.assertEqual(st["caps"], dmctl.empty_caps())
            self.assertEqual(get("/api/power/chart?span=1")[0], 503)
            stats = json.loads(get("/api/power/stats")[1])
            self.assertFalse(stats["available"])
            self.assertEqual(get("/api/measure?action=start", b"")[0], 400)
            self.assertEqual(get("/api/measure?action=stop", b"")[0], 400)
            code, body = get("/api/measure?action=reset", b"")
            self.assertEqual(code, 200)
            self.assertFalse(json.loads(body)["available"])
        finally:
            srv.shutdown()
            srv.server_close()

    def test_page_current_scale_hysteresis_matches_android(self) -> None:
        node = shutil.which("node")
        if node is None:
            self.skipTest("node is not installed")
        page = (ROOT / "tools/web/index.html").read_text()
        match = re.search(r"class CurrentScale \{.*?\n\}", page, re.DOTALL)
        self.assertIsNotNone(match, "CurrentScale class in the page")
        script = (
            match.group(0)
            + r"""
const s = new CurrentScale();
const assertEq = (a, b, m) => { if (Math.abs(a.low - b.low) > 1e-12 || Math.abs(a.high - b.high) > 1e-12) throw new Error(m + ": " + JSON.stringify(a) + " != " + JSON.stringify(b)); };
const at = (peak, t) => s.update(0.0, peak, false, false, null, t);
assertEq(at(0.010, 0), {low: 0, high: 0.02}, "initial rounded");
assertEq(at(0.011, 250), {low: 0, high: 0.02}, "headroom holds");
assertEq(at(0.025, 500), {low: 0, high: 0.05}, "immediate expansion");
assertEq(at(0.010, 1000), {low: 0, high: 0.05}, "dwell starts");
assertEq(at(0.010, 2999), {low: 0, high: 0.05}, "dwell not over");
assertEq(at(0.010, 3000), {low: 0, high: 0.02}, "shrink after 2 s");
const locked = s.update(0.0, 0.08, false, true, null, 3100);
assertEq(locked, {low: 0, high: 0.02}, "lock ignores a peak");
assertEq(s.update(-0.05, 0.08, false, true, null, 3200), {low: 0, high: 0.02}, "lock stays");
assertEq(s.update(-3.0, 4.0, false, false, {low: -1, high: 1}, 3300), {low: -1, high: 1}, "manual applies exactly");
assertEq(s.update(-3.7, -2.1, true, false, null, 3400), {low: -4, high: -2}, "log floors/ceils");
"""
        )
        result = subprocess.run(
            [node, "-e", script], check=False, capture_output=True, text=True
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_page_has_tabs_power_controls_and_svg_pinmap(self) -> None:
        page = (ROOT / "tools/web/index.html").read_text()
        for href in (
            "#workbench",
            "#power",
            "#uart",
            "#display",
            "#port",
            "#mate",
        ):
            self.assertIn(f'href="{href}"', page)
        self.assertNotIn('href="#board"', page, "the pin map lives on the Port tab")
        for control in (
            'id="hold"',
            'id="logbtn"',
            'id="lockrange"',
            'id="manualbtn"',
            'id="cursorsbtn"',
            'id="mstart"',
            'id="mstop"',
            'id="reset"',
            'id="pinmap"',
            'id="pinzoom"',
            'id="pinzin"',
            'id="pinzout"',
            'id="rawtoggle"',
            'id="rawmode"',
            'id="lacursors"',
            'id="lavcd"',
            'id="lapng"',
            'id="lazout"',
            'id="lazin"',
            'id="lazreset"',
            'id="blon"',
            'id="ledout"',
        ):
            self.assertIn(control, page)
        for span in ("1 s", "10 s", "60 s"):
            self.assertIn(span, page)
        self.assertIn('<svg id="pinmap"', page)
        self.assertIn("class CurrentScale", page)
        self.assertIn("shrinkSince", page)
        self.assertIn("minma", page)
        self.assertIn("mAh", page)
        self.assertIn("mWh", page)
        # names and placement follow the parity table / Android
        self.assertIn("UART timestamps", page)
        self.assertIn("Mate screenshot", page)
        self.assertIn("Display fit", page)
        self.assertIn("Back LEDs", page)
        self.assertIn("Show raw", page)
        self.assertIn("Follow output", page)
        port_view = page[page.index('id="view-port"') : page.index('id="view-mate"')]
        self.assertIn('id="s-board"', port_view, "board pin map is lower on Port")
        self.assertLess(port_view.index('id="s-port"'), port_view.index('id="s-board"'))
        self.assertLess(
            port_view.index('id="s-logic"'), port_view.index('id="s-board"')
        )
        power_view = page[page.index('id="s-power"') : page.index('id="s-uart"')]
        self.assertIn("Current conversion", power_view)
        mate_view = page[page.index('id="view-mate"') :]
        self.assertNotIn("Current conversion", mate_view)
        # single scroll: the UART card does not scroll, only #log does
        self.assertIn("#s-uart{position:sticky;top:16px;overflow:hidden", page)
        self.assertNotIn("#s-uart{position:sticky;top:16px;max-height:", page)
        # hold freezes the whole page
        self.assertIn("holdStatus", page)
        self.assertIn("Power · held", page)
        self.assertIn("Current · held", page)
        self.assertIn("freezes values, statistics and graph", page)

    def test_page_logic_analyzer_vcd_and_follow_helpers_match_android(self) -> None:
        node = shutil.which("node")
        if node is None:
            self.skipTest("node is not installed")
        page = (ROOT / "tools/web/index.html").read_text()

        def fn(name: str) -> str:
            m = re.search(
                rf"^function {name}\([^\n]*\{{[^\n]*\}}$", page, re.MULTILINE
            ) or re.search(
                rf"^function {name}\(.*?^\}}", page, re.DOTALL | re.MULTILINE
            )
            self.assertIsNotNone(m, f"{name} in the page")
            return m.group(0)  # type: ignore[union-attr]

        script = (
            fn("laVcd")
            + "\n"
            + fn("laCursorIndex")
            + "\n"
            + fn("laCursorDelta")
            + "\n"
            + fn("laLevelChar")
            + "\n"
            + fn("laFmt")
            + "\n"
            + fn("followAfterUserScroll")
            + r"""
const samples = [3, 3, 1, 0, 2, 2];
const vcd = laVcd(samples, 4000000, ["SCL", "SDA"]);
if (laCursorIndex(0, 0) !== 0 || laCursorIndex(1, 4) !== 3) throw new Error("cursor index");
if (Math.abs(laCursorDelta(0, 1, 4, 1000000) - 3e-6) > 1e-12) throw new Error("cursor dt");
if (laLevelChar(samples, 0, 0) !== "H" || laLevelChar(samples, 3, 0) !== "L" || laLevelChar(samples, 0, 1) !== "H" || laLevelChar(samples, 2, 1) !== "L") throw new Error("levels");
if (laFmt(1.5e-3) !== "1.500 ms" || laFmt(250e-6) !== "250.0 µs" || laFmt(2) !== "2.000 s") throw new Error("fmt");
if (!followAfterUserScroll(400, 500, 100) || !followAfterUserScroll(370, 500, 100) || followAfterUserScroll(200, 500, 100) || !followAfterUserScroll(0, 50, 100)) throw new Error("follow");
process.stdout.write(vcd);
"""
        )
        result = subprocess.run(
            [node, "-e", script], check=False, capture_output=True, text=True
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            result.stdout,
            dmctl.la_vcd([3, 3, 1, 0, 2, 2], 4_000_000, ("SCL", "SDA")),
            "web VCD matches dmctl la -o and the Android decoder",
        )


if __name__ == "__main__":
    unittest.main()
