"""Host tests for the bench's display5m part (tools/bench_test.py): the capture, the decode after it
and the pass / fail criteria, against a fake serial port — no hardware.

Run with the script's own pinned dependencies:
    uv run --with-requirements tools/bench_test.py python -m unittest discover -s tests/tools -p test_bench_display5m.py
"""

from __future__ import annotations

import importlib.util
import struct
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location(
    "bench_test", ROOT / "tools/bench_test.py"
)
assert _spec and _spec.loader
bt = importlib.util.module_from_spec(_spec)
sys.modules["bench_test"] = bt
_spec.loader.exec_module(bt)
dd = bt.dm.dmdisplay_module()


def stream(frames: range, stats_every: int = 10, sent: int = 500000) -> bytes:
    """What the sender writes: a HELLO, per frame a pixel packet and a FRAME, now and then its
    stats line as text between packets."""
    out = bytearray(dd.hello(8, 4))
    for n in frames:
        out += dd.pixels(0, bytes([n % 250 + 2]) * 32) + dd.frame(n)
        if n % stats_every == 0:
            out += dd.command(f"sender: 30 fps, {sent} B/s out, 921600 Bd")
    return bytes(out)


def chunked(data: bytes, seconds: float, size: int = 64) -> list[tuple[float, bytes]]:
    n = (len(data) + size - 1) // size
    return [(seconds * i / n, data[i * size : (i + 1) * size]) for i in range(n)]


class Evaluate(unittest.TestCase):
    def test_clean_stream_passes(self) -> None:
        data = stream(range(300))
        r = bt.d5m_evaluate(chunked(data, 60), 60)
        self.assertEqual((r["lost"], r["errors"]), (0, 0))
        self.assertGreater(r["frames"], 150)  # the first third is dropped
        self.assertEqual(r["sender"], 500000)
        r["rx"] = 500000  # the line speed is the capture's business: here the criteria
        self.assertEqual(bt.d5m_problems(r, {}), [])

    def test_lost_frames_fail(self) -> None:
        data = stream(range(100)) + stream(range(103, 300))
        r = bt.d5m_evaluate(chunked(data, 60), 60)
        r["rx"] = 500000
        self.assertEqual(r["lost"], 3)
        self.assertIn("3 frames lost", bt.d5m_problems(r, {}))

    def test_loss_in_the_first_third_is_ignored(self) -> None:
        data = stream(range(10)) + stream(range(15, 300))  # a gap right at the start
        r = bt.d5m_evaluate(chunked(data, 60), 60)
        self.assertEqual(r["lost"], 0)

    def test_decode_errors_over_two_fail(self) -> None:
        good = stream(range(300))
        bad = bytearray(good)
        for i in (len(bad) // 2, len(bad) // 2 + 600, len(bad) // 2 + 1200):
            bad[i] ^= 0x55  # a damaged byte inside a packet: its CRC fails
        r = bt.d5m_evaluate(chunked(bytes(bad), 60), 60)
        r["rx"] = 500000
        self.assertGreaterEqual(r["errors"], 1)
        r["lost"] = (
            0  # a damaged packet also loses its frame: only the error count is judged
        )
        r["errors"] = 3
        self.assertIn("3 decode errors", bt.d5m_problems(r, {}))
        r["errors"] = 2
        self.assertEqual(bt.d5m_problems(r, {}), [])

    def test_byte_rate_below_95_percent_fails(self) -> None:
        r = {"frames": 9, "lost": 0, "errors": 0, "rx": 470000.0, "sender": 500000.0}
        self.assertEqual(bt.d5m_problems(r, {}), ["94 % of the sender's byte rate"])
        r["rx"] = 475000.0
        self.assertEqual(bt.d5m_problems(r, {}), [])

    def test_no_stats_or_frames_fail(self) -> None:
        r = bt.d5m_evaluate([], 60)
        self.assertEqual(
            bt.d5m_problems(r, {}), ["no frame decoded", "no sender stats line"]
        )

    def test_rx_fifo_overflow_fails(self) -> None:
        r = {"frames": 9, "lost": 0, "errors": 0, "rx": 500000.0, "sender": 500000.0}
        self.assertEqual(
            bt.d5m_problems(r, {"UART RXFIFO overflows": 2}),
            ["2 UART RX FIFO overflows"],
        )
        self.assertEqual(bt.d5m_problems(r, {"UART RXFIFO overflows": 0}), [])


class Rate(unittest.TestCase):
    def test_cap_must_show_in_the_senders_rate(self) -> None:
        r = {"frames": 9, "lost": 0, "errors": 0, "rx": 488000.0, "sender": 488000.0}
        self.assertEqual(len(bt.d5m_problems(r, {}, 350000)), 1)
        self.assertEqual(bt.d5m_problems(r, {}), [])  # no cap: any rate
        r = {"frames": 9, "lost": 0, "errors": 0, "rx": 349000.0, "sender": 351000.0}
        self.assertEqual(bt.d5m_problems(r, {}, 350000), [])

    def test_stats_rate_is_the_last_lines(self) -> None:
        raw = (
            b"sender: 30 fps, 1 B/s out, 5000000 Bd, mode count, rate 0\r\n"
            b"sender: 3 fps, 9 B/s out, 5000000 Bd, mode count, rate 350000\r\n"
        )
        self.assertEqual(bt.d5m_stats_rate(raw), 350000)
        self.assertIsNone(bt.d5m_stats_rate(b"junk"))

    class Ser:
        """A sender that ignores the first `lose` commands and reports its cap on every read."""

        def __init__(self, lose: int) -> None:
            self.lose, self.rate, self.buf = lose, 0, b""

        def write(self, data: bytes) -> None:
            if self.lose:
                self.lose -= 1
            else:
                self.rate = int(data.strip(b"\0\r\n").split()[-1])

        def flush(self) -> None: ...

        @property
        def in_waiting(self) -> int:
            line = f"sender: 1 fps, 2 B/s out, 5000000 Bd, mode count, rate {self.rate}\r\n"
            self.buf = line.encode()
            return len(self.buf)

        def read(self, _n: int) -> bytes:
            b, self.buf = self.buf, b""
            return b

        def reset_input_buffer(self) -> None:
            self.buf = b""

    def test_lost_command_is_retried_then_fails(self) -> None:
        for lose in (0, 1, 2):
            ser = self.Ser(lose)
            bt.d5m_set_rate(ser, dd, 350000)
            self.assertEqual(ser.rate, 350000)
        with self.assertRaises(bt.Fail):
            bt.d5m_set_rate(self.Ser(3), dd, 350000)


class Restore(unittest.TestCase):
    class Ser:
        def __init__(self, log: list[str]) -> None:
            self.log = log

        def write(self, data: bytes) -> None:
            self.log.append(data.strip(b"\0\r\n").decode())

        def flush(self) -> None: ...

    class Dev:
        def __init__(self, log: list[str]) -> None:
            self.log = log

        def ctrl_transfer(
            self, _t: int, _r: int, lo: int, hi: int, *_a: object
        ) -> bytes:
            self.log.append(f"mate {hi << 16 | lo}")
            return b""

    def test_sender_then_mate_at_921600_then_hello(self) -> None:
        log: list[str] = []
        orig = dd.set_baud
        dd.set_baud = lambda _s, baud: log.append(f"port {baud}")
        try:
            bt.d5m_restore(self.Ser(log), dd, self.Dev(log))
        finally:
            dd.set_baud = orig
        self.assertEqual(
            log,
            [
                "rate 0",
                "mode rows",
                "baud 921600",
                "port 921600",
                "mate 921600",
                "hello",
            ],
        )


class Board(unittest.TestCase):
    def test_only_an_swd_target_is_refused(self) -> None:
        # present=0: the sender is powered from its own USB and draws nothing through the Mate
        self.assertTrue(bt.d5m_no_swd({"state": "done", "present": "0", "swd": "0"}))
        self.assertFalse(bt.d5m_no_swd({"state": "done", "present": "1", "swd": "1"}))
        self.assertFalse(bt.d5m_no_swd({"state": "busy", "swd": "0"}))


class Capture(unittest.TestCase):
    def test_reads_without_decoding_until_the_time_is_up(self) -> None:
        now = [0.0]
        data = [b"abc", b"", b"de"]
        slept = []

        def clock() -> float:
            return now[0]

        def read() -> bytes:
            now[0] += 1
            return data.pop(0) if data else b""

        chunks = bt.d5m_capture(read, 6, clock, slept.append)
        self.assertEqual(b"".join(c for _, c in chunks), b"abcde")
        self.assertTrue(slept)  # an empty read waits a little instead of spinning


class Diag(unittest.TestCase):
    class Dev:
        def __init__(self, raw: bytes) -> None:
            self.raw = raw

        def ctrl_transfer(self, *_a: object) -> bytes:
            return self.raw

    def test_c_firmware_reply_has_no_counters(self) -> None:
        self.assertEqual(bt.d5m_diag(self.Dev(struct.pack("<II", 1, 2))), {})

    def test_rust_reply_is_decoded_after_the_magic(self) -> None:
        words = [0] * 11 + [0x5258_4431, 7, 1, 2, 3]
        d = bt.d5m_diag(self.Dev(struct.pack(f"<{len(words)}I", *words)))
        self.assertEqual(d["UART RXFIFO overflows"], 7)
        self.assertEqual(d["UART glitches"], 3)


if __name__ == "__main__":
    unittest.main()
