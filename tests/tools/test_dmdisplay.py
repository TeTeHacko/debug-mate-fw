"""Host tests for tools/dmdisplay.py: the display protocol, the picture and the keyboard.

Run with the script's own pinned dependencies:
    uv run --with-requirements tools/dmdisplay.py python -m unittest discover -s tests/tools -p 'test_dmdisplay.py'
"""

from __future__ import annotations

import importlib.util
import os
import pty
import random
import select
import struct
import subprocess
import sys
import time
import unittest
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("dmdisplay", ROOT / "tools/dmdisplay.py")
assert _spec and _spec.loader
dd = importlib.util.module_from_spec(_spec)
sys.modules["dmdisplay"] = dd
_spec.loader.exec_module(dd)


class Protocol(unittest.TestCase):
    def test_crc(self) -> None:
        self.assertEqual(
            dd.crc16(b"123456789"), 0x29B1
        )  # CRC-16/CCITT-FALSE check value

    def test_cobs_roundtrip(self) -> None:
        rnd = random.Random(1)
        cases = [b"", b"\0", b"\0\0", b"x", bytes(range(1, 255)), bytes(range(1, 256)),
                 b"\1" * 254 + b"\0", b"\1" * 600]  # fmt: skip
        cases += [bytes(rnd.choice((0, 1, 7, 255)) for _ in range(rnd.randrange(1, 900)))
                  for _ in range(200)]  # fmt: skip
        for c in cases:
            enc = dd.cobs_encode(c)
            self.assertNotIn(0, enc)
            self.assertEqual(dd.cobs_decode(enc), c, c[:20])

    def test_cobs_rejects_truncated(self) -> None:
        self.assertIsNone(dd.cobs_decode(b"\x05ab"))
        self.assertIsNone(dd.cobs_decode(b"\x02a\0"))

    def test_decoder_packets_text_and_splits(self) -> None:
        stream = (
            b"boot: hello\r\n"
            + dd.hello(4, 2)
            + b"I (12) doom: start\r\n"
            + dd.pixels(0, bytes(8))
            + dd.frame(1)
        )
        for step in (1, 3, len(stream)):  # however the reads cut it
            d = dd.Decoder()
            got = []
            for i in range(0, len(stream), step):
                got += d.feed(stream[i : i + step])
            kinds = [k for k, _ in got]
            self.assertEqual(
                kinds, [None, dd.T_HELLO, None, dd.T_PIXELS, dd.T_FRAME], step
            )
            self.assertEqual(got[2][1], b"I (12) doom: start\r\n")
            self.assertEqual(d.errors, 0)

    def test_decoder_damaged_packet(self) -> None:
        good = dd.frame(7)
        bad = bytearray(good)
        bad[3] ^= 0x40
        d = dd.Decoder()
        self.assertEqual(
            d.feed(dd.pixels(0, b"\x99" * 50)[20:]), []
        )  # joined mid-packet
        self.assertEqual(d.errors, 0)
        got = d.feed(bytes(bad) + good)
        self.assertEqual([k for k, _ in got], [None, dd.T_FRAME])
        self.assertEqual(d.errors, 1)

    def test_decoder_runaway_junk(self) -> None:
        d = dd.Decoder()
        got = d.feed(b"\xff" * (dd.MAX_PACKET * 2))
        self.assertTrue(got and got[0][0] is None)
        self.assertLess(len(d.buf), dd.MAX_PACKET * 2)

    def test_key_packet(self) -> None:
        ((kind, p),) = dd.Decoder().feed(dd.key(dd.UP, True))
        self.assertEqual((kind, p), (dd.T_KEY, bytes([0x52, 1])))


class ScreenTest(unittest.TestCase):
    def test_apply(self) -> None:
        s = dd.Screen()
        self.assertFalse(s.apply(dd.T_FRAME, b"\1\0"))  # no mode yet
        s.apply(dd.T_PIXELS, struct.pack("<IB", 0, 0) + b"\1")  # joined mid-stream
        self.assertEqual((s.bad, s.frames), (0, 0))
        s.apply(dd.T_HELLO, struct.pack("<HHBBB", 4, 3, 0, 4, 3))
        self.assertEqual((s.w, s.h, s.aspect, len(s.pix)), (4, 3, (4, 3), 12))
        s.apply(dd.T_PALETTE, bytes([5]) + b"\x10\x20\x30\x40\x50\x60")
        self.assertEqual(s.pal[5:7], [(16, 32, 48), (64, 80, 96)])
        s.apply(dd.T_PIXELS, struct.pack("<IB", 6, 0) + b"\5\6\7")
        self.assertEqual(bytes(s.pix[6:9]), b"\5\6\7")
        bad = s.bad
        s.apply(dd.T_PIXELS, struct.pack("<IB", 11, 0) + b"\1\1")  # past the end
        s.apply(dd.T_PIXELS, struct.pack("<IB", 0, 9) + b"\1")  # unknown encoding
        self.assertEqual(s.bad, bad + 2)
        self.assertTrue(s.apply(dd.T_FRAME, struct.pack("<H", 42)))
        self.assertEqual((s.frames, s.last_frame), (1, 42))
        s.apply(dd.T_FRAME, struct.pack("<H", 45))
        s.apply(dd.T_FRAME, struct.pack("<H", 46))
        self.assertEqual((s.frames, s.lost), (3, 2))  # 43 and 44 never came
        self.assertFalse(
            s.apply(0x7E, b"future")
        )  # unknown type: ignored, not an error
        self.assertEqual(s.bad, bad + 2)

    def _screen(self) -> dd.Screen:
        s = dd.Screen()
        s.apply(dd.T_HELLO, struct.pack("<HHBBB", 4, 3, 0, 4, 3))
        return s

    def _apply(self, s: dd.Screen, raw: bytes) -> None:
        for kind, p in dd.Decoder().feed(raw):
            s.apply(kind, p)

    def test_deflate_round_trip(self) -> None:
        s = self._screen()
        self._apply(s, dd.pixels_deflate(4, bytes([1, 2, 3, 4] * 2)))
        self.assertEqual(bytes(s.pix[4:12]), bytes([1, 2, 3, 4] * 2))
        self.assertEqual(s.bad, 0)

    def test_deflate_past_end(self) -> None:
        s = self._screen()
        self._apply(s, dd.pixels_deflate(8, bytes([9] * 5)))  # 5 > 4 left
        self.assertEqual((s.bad, bytes(s.pix)), (1, bytes(12)))

    def test_deflate_corrupt(self) -> None:
        s = self._screen()
        self._apply(
            s, dd.packet(dd.T_PIXELS, struct.pack("<IB", 0, 1) + b"\xff\xff\xff\xff")
        )
        self.assertEqual((s.bad, bytes(s.pix)), (1, bytes(12)))

    def test_deflate_truncated(self) -> None:
        s = self._screen()
        c = zlib.compressobj(level=1, wbits=-15)
        z = c.compress(bytes(range(1, 9)) * 1) + c.flush()
        self._apply(s, dd.packet(dd.T_PIXELS, struct.pack("<IB", 0, 1) + z[:-2]))
        self.assertEqual((s.bad, bytes(s.pix)), (1, bytes(12)))

    def test_palette_clipped_at_255(self) -> None:
        s = dd.Screen()
        s.apply(dd.T_PALETTE, bytes([255]) + b"\1\2\3\4\5\6")
        self.assertEqual(s.pal[255], (1, 2, 3))

    def test_hello_rejects(self) -> None:
        s = dd.Screen()
        s.apply(dd.T_HELLO, struct.pack("<HHBBB", 4, 3, 9, 0, 0))  # other format
        s.apply(dd.T_HELLO, struct.pack("<HHBBB", 0, 3, 0, 0, 0))
        self.assertEqual((s.w, s.bad), (0, 2))


class Picture(unittest.TestCase):
    def test_fit(self) -> None:
        self.assertEqual(dd.fit(320, 200, (4, 3), 160, 60), (160, 120))
        self.assertEqual(dd.fit(320, 200, (4, 3), 200, 40), (107, 80))  # height-bound
        self.assertEqual(
            dd.fit(320, 200, (0, 0), 160, 100), (160, 100)
        )  # the frame's 16:10
        w, h = dd.fit(320, 200, (4, 3), 1, 1)
        self.assertGreaterEqual(w, 1)
        self.assertEqual(h % 2, 0)

    def test_to256(self) -> None:
        self.assertEqual(dd.to256((255, 0, 0)), 196)
        self.assertEqual(dd.to256((0, 0, 0)), 16)
        self.assertEqual(dd.to256((128, 128, 128)), 244)  # the grey ramp is nearer

    def screen(self):  # type: ignore[no-untyped-def]
        s = dd.Screen()
        s.apply(dd.T_HELLO, struct.pack("<HHBBB", 4, 4, 0, 0, 0))
        s.apply(dd.T_PALETTE, b"\0" + b"\0\0\0" + b"\xff\0\0")
        s.apply(dd.T_FRAME, b"\0\0")
        return s

    def test_render_only_changes(self) -> None:
        s = self.screen()
        r = dd.Renderer(4, 2)
        first = r.render(s)
        self.assertEqual(first.count("▀"), 8)  # 4 × 2 cells, all new
        self.assertIn("\x1b[2J", first)
        self.assertEqual(r.render(s), "")  # nothing changed
        s.pix[0] = 1  # the upper pixel of cell (0, 0)
        self.assertEqual(r.render(s), "")  # not before its FRAME
        s.apply(dd.T_FRAME, b"\1\0")
        out = r.render(s)
        self.assertEqual(out.count("▀"), 1)
        self.assertIn("\x1b[1;1H", out)
        self.assertIn("38;2;255;0;0;48;2;0;0;0m", out)

    def test_render_palette_change_redraws(self) -> None:
        s = self.screen()
        r = dd.Renderer(4, 2, "256")
        r.render(s)
        s.apply(dd.T_PALETTE, b"\0\x00\x00\xff")  # index 0 → blue
        s.apply(dd.T_FRAME, b"\1\0")
        out = r.render(s)
        self.assertEqual(out.count("▀"), 8)
        self.assertIn("38;5;21;48;5;21m", out)

    def test_hello_never_shows_a_cleared_frame(self) -> None:
        """A HELLO clears the frame being built; what is shown stays the last complete frame
        until the next FRAME (the picture went black every 2 s when the drawing came late)."""
        s = self.screen()
        s.pix[:] = b"\1" * 16
        s.apply(dd.T_FRAME, b"\1\0")
        r = dd.Renderer(4, 2)
        r.render(s)
        s.apply(dd.T_HELLO, struct.pack("<HHBBB", 4, 4, 0, 0, 0))
        self.assertEqual(r.render(s), "")  # still the red frame, nothing redrawn
        s.pix[:] = b"\1" * 16
        s.apply(dd.T_FRAME, b"\2\0")
        self.assertEqual(r.render(s), "")  # the same picture again: nothing to draw

    def test_resize_clears(self) -> None:
        s = self.screen()
        r = dd.Renderer(4, 2)
        r.render(s)
        r.resize(8, 4)
        self.assertIn("\x1b[2J", r.render(s))


class KeysTest(unittest.TestCase):
    def test_legacy_hold_and_repeat(self) -> None:
        k = dd.Keys(kitty=False, hold=0.5, again=0.1)
        self.assertEqual(k.feed(b"\x1b[A", 0.0), [(dd.UP, True)])
        self.assertEqual(k.tick(0.4), [])  # still waiting for the first repeat
        self.assertEqual(k.feed(b"\x1b[A", 0.45), [])  # a repeat: still down
        self.assertEqual(k.tick(0.5), [])
        self.assertEqual(k.tick(0.56), [(dd.UP, False)])

    def test_legacy_keys(self) -> None:
        k = dd.Keys(kitty=False)
        evs = k.feed(b"W \r\x1bOP\x1b[15~", 0)
        self.assertEqual(
            evs,
            [
                (0x1A, True),
                (0x2C, True),
                (0x28, True),
                (dd.F1, True),
                (dd.F1 + 4, True),
            ],
        )
        self.assertEqual(k.feed(b"\x03", 0), [dd.QUIT])
        self.assertEqual(sorted(k.release_all()), sorted((u, False) for u, _ in evs))

    def test_lone_escape_and_split_sequence(self) -> None:
        k = dd.Keys(kitty=False)
        self.assertEqual(k.feed(b"\x1b", 0), [(0x29, True)])
        k = dd.Keys(kitty=False)
        self.assertEqual(k.feed(b"\x1b[", 0), [])
        self.assertEqual(k.feed(b"D", 0), [(dd.LEFT, True)])

    def test_kitty(self) -> None:
        k = dd.Keys(kitty=True)
        self.assertEqual(k.feed(b"\x1b[119u", 0), [(0x1A, True)])  # w
        self.assertEqual(k.feed(b"\x1b[119;1:2u", 0), [])  # repeat
        self.assertEqual(k.feed(b"\x1b[119;1:3u", 0), [(0x1A, False)])
        self.assertEqual(
            k.feed(b"\x1b[57442;5u", 0), [(dd.LCTRL, True)]
        )  # left Ctrl alone
        self.assertEqual(k.feed(b"\x1b[1;1:3C", 0), [(dd.RIGHT, False)])
        self.assertEqual(k.feed(b"\x1b[A", 0), [(dd.UP, True)])
        self.assertEqual(k.feed(b"\x1b[13~", 0), [(dd.F1 + 2, True)])
        self.assertEqual(k.feed(b"\x1b[?11u", 0), [])  # a reply to the query
        self.assertEqual(k.feed(b"\x1b[99;5u", 0), [dd.QUIT])  # Ctrl+C
        self.assertEqual(k.tick(99), [])  # no timers in kitty mode

    def test_names(self) -> None:
        self.assertEqual([dd.name(u) for u in (dd.UP, dd.LCTRL, dd.F1 + 9, 0x04)],
                         ["up", "ctrl", "F10", "a"])  # fmt: skip


class FakeX:
    """A stand-in for Xlib's Display: a focus window and a 256-bit key state."""

    def __init__(self) -> None:
        self.focus_id = 7
        self.pressed: set[int] = set()
        self.assigned: dict[int, int] = {}  # keysym -> keycode, unique, from 8

    def get_input_focus(self):  # type: ignore[no-untyped-def]
        return type("F", (), {"focus": type("W", (), {"id": self.focus_id})()})()

    def keysym_to_keycodes(self, ks: int):  # type: ignore[no-untyped-def]
        return [(self.assigned.setdefault(ks, 8 + len(self.assigned)), 0)]

    def query_keymap(self) -> list[int]:
        bits = [0] * 32
        for c in self.pressed:
            bits[c >> 3] |= 1 << (c & 7)
        return bits


class X11KeysTest(unittest.TestCase):
    def test_press_release_and_focus(self) -> None:
        from Xlib import XK

        x = FakeX()
        k = dd.X11Keys(x)

        def code(name: str) -> int:
            return x.assigned[XK.string_to_keysym(name)]

        self.assertEqual(k.poll(), [])
        x.pressed = {code("Control_L"), code("Up")}
        self.assertEqual(
            sorted(k.poll()), [(dd.UP, True), (dd.LCTRL, True)]
        )  # Ctrl alone too
        self.assertEqual(k.poll(), [])  # held: nothing new
        x.pressed = {code("Up")}
        self.assertEqual(k.poll(), [(dd.LCTRL, False)])
        x.focus_id = 9  # another window: everything up, nothing sent
        self.assertEqual(k.poll(), [(dd.UP, False)])
        x.pressed = {code("a")}
        self.assertEqual(k.poll(), [])
        x.focus_id = 7
        self.assertEqual(k.poll(), [(0x04, True)])
        self.assertEqual(k.release_all(), [(0x04, False)])


class DemoTest(unittest.TestCase):
    def test_demo_frames_and_keys(self) -> None:
        demo = dd.Demo()
        d, s = dd.Decoder(), dd.Screen()
        frames = 0
        demo.t -= 1
        for kind, p in d.feed(demo.read()):
            frames += bool(kind is not None and s.apply(kind, p))
        self.assertEqual((s.w, s.h, frames), (320, 200, 1))
        x0 = demo.x
        demo.write(dd.key(dd.RIGHT, True))
        demo.t -= 0.5
        for kind, p in d.feed(demo.read()):
            if kind is not None:
                s.apply(kind, p)
        self.assertGreater(demo.x, x0)
        bx, by = int(demo.x), int(demo.y)
        self.assertEqual(s.pix[by * 320 + bx], 0)  # the box is drawn where it moved
        demo.write(dd.key(dd.RIGHT, False))
        self.assertEqual(demo.held, set())


class MeasureTest(unittest.TestCase):
    def test_measure_the_demo(self) -> None:
        demo = dd.Demo()
        r = dd.measure(demo.read, 0.5)
        self.assertEqual((r["mode"], r["lost"], r["errors"]), ("320x200", 0, 0))
        # what measure() counts, not how fast the host draws the demo (a busy CI runner made
        # 4 frames in 0.5 s instead of ~15)
        self.assertGreaterEqual(r["frames"], 2)
        self.assertGreater(r["fps"], 0)

    def test_measure_main_sends_and_rates(self) -> None:
        class Ser:
            in_waiting = 0

            def __init__(self) -> None:
                self.sent: list[bytes] = []

            def write(self, b: bytes) -> None:
                self.sent.append(b)

            def flush(self) -> None:
                pass

            def reset_input_buffer(self) -> None:
                self.sent.append(b"<reset>")

            def read(self, n: int) -> bytes:
                return dd.command("sender: 123 B/s")

            def close(self) -> None:
                pass

        ser = Ser()
        saved = (dd.open_port, dd.set_baud, dd.time.sleep)
        dd.open_port = lambda port, baud: ser  # type: ignore[assignment]
        dd.set_baud = lambda s, b: None  # type: ignore[assignment]
        dd.time.sleep = lambda s: None  # type: ignore[assignment]
        try:
            args = dd.build_parser().parse_args(
                [
                    "--port",
                    "x",
                    "--measure",
                    "0.05",
                    "--rate",
                    "0,5000",
                    "--send",
                    "mode count",
                ]
            )
            args.baud = 921600
            dd.measure_main(args)
        finally:
            dd.open_port, dd.set_baud, dd.time.sleep = saved  # type: ignore[assignment]
        sent = [b.strip(b"\0\r\n") for b in ser.sent if b != b"<reset>"]
        self.assertEqual(
            sent,
            [
                b"hello",
                b"mode full",
                b"rate 0",
                b"mode count",
                b"rate 5000",
                b"mode count",
                b"rate 0",
                b"mode rows",
            ],
        )

    def test_command(self) -> None:
        self.assertEqual(dd.command("baud 2000000"), b"\0baud 2000000\r\n\0")
        ((kind, text),) = dd.Decoder().feed(b"\0" + dd.command("mode rows"))
        self.assertIsNone(kind)
        self.assertEqual(text.strip(), b"mode rows")


@unittest.skipUnless(sys.platform.startswith("linux"), "needs a Linux pty")
class InTerminal(unittest.TestCase):
    def test_demo_in_a_pty(self) -> None:
        """The whole viewer in a pseudo-terminal: it draws, shows the status and quits on Ctrl+C."""
        pid, fd = pty.fork()
        if pid == 0:
            os.environ.update(COLUMNS="100", LINES="40")
            os.execv(sys.executable, [sys.executable, str(ROOT / "tools/dmdisplay.py"),
                                      "--demo", "--keys", "legacy"])  # fmt: skip
        out = b""
        end = time.monotonic() + 3
        sent = False
        while time.monotonic() < end:
            r, _, _ = select.select([fd], [], [], 0.1)
            if r:
                try:
                    out += os.read(fd, 65536)
                except OSError:
                    break
            if not sent and out.count("▀".encode()) > 100 and b"fps" in out:
                os.write(fd, b"\x1b[C\x03")  # a key, then Ctrl+C
                sent = True
        _, status = os.waitpid(pid, 0)
        os.close(fd)
        self.assertTrue(sent, out[-400:])
        self.assertEqual(os.waitstatus_to_exitcode(status), 0)
        self.assertIn(b"\x1b[?1049l", out)  # the terminal restored
        # every update is one synchronized block: the terminal never shows half a frame
        self.assertIn(b"\x1b[?2026h", out)
        self.assertEqual(out.count(b"\x1b[?2026h"), out.count(b"\x1b[?2026l"))


class Cli(unittest.TestCase):
    def test_dmctl_display(self) -> None:
        r = subprocess.run(
            ["uv", "run", "--quiet", "--with-requirements", str(ROOT / "tools/dmctl.py"),
             str(ROOT / "tools/dmctl.py"), "display", "--help"],
            capture_output=True, text=True, check=False,
        )  # fmt: skip
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("--demo", r.stdout)


if __name__ == "__main__":
    unittest.main()
