"""Host tests for `dmctl web`: a real HTTP server on localhost with a fake Mate.

Run with the script's own pinned dependencies:
    uv run --with-requirements tools/dmctl.py python -m unittest discover -s tests/tools -p 'test_dmctl_web.py'
"""

from __future__ import annotations

import contextlib
import io
import json
import threading
import unittest
import urllib.error
import urllib.request

import usb.core
from test_dmctl import FakeMate, dmctl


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
