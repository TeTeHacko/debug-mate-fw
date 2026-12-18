"""Host tests for the bench parts that drive tools/xiao-console (tools/bench_test.py): the rxstat
reader, the rxtest lines and verdict, the frequency / phase evaluation and the sniffer-line helpers —
no hardware.

Run with the script's own pinned dependencies:
    uv run --with-requirements tools/bench_test.py python -m unittest discover -s tests/tools -p test_bench_console.py
"""

from __future__ import annotations

import importlib.util
import sys
import unittest
import unittest.mock
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location(
    "bench_test", ROOT / "tools/bench_test.py"
)
assert _spec and _spec.loader
bt = importlib.util.module_from_spec(_spec)
sys.modules["bench_test"] = bt
_spec.loader.exec_module(bt)


def mdw(words: list[int]) -> str:
    """OpenOCD's `mdw` output: four words a line."""
    out = []
    for i in range(0, len(words), 4):
        out.append(
            f"0x{bt.RXSTAT_ADDR + 4 * i:08x}: "
            + " ".join(f"{w:08x}" for w in words[i : i + 4])
        )
    return "\n".join(out) + "\n"


def struct_words(received: bytes, errs: dict[int, int] | None = None) -> list[int]:
    """The console's struct after `received` bytes (read time 10 us apart, arrival 2 us earlier)."""
    errs = errs or {}
    words = [bt.RXSTAT_MAGIC, 1, len(received), 0, 0, 0, 0, 1] + [0] * (3 * 64)
    for n, byte in enumerate(received):
        slot = 8 + 3 * (n % 64)
        words[slot : slot + 3] = [
            100 + 10 * n,
            98 + 10 * n,
            byte | errs.get(n, 0) << 8,
        ]
    words[3] = sum(1 for e in errs.values() if e & 1)
    words[5] = sum(1 for e in errs.values() if e & 4)
    return words


class Rxstat(unittest.TestCase):
    def test_parse_orders_the_ring_oldest_first(self) -> None:
        data = bytes(range(70))  # wrapped: the last 64 are 6..69
        st = bt.parse_rxstat(mdw(struct_words(data)))
        assert st
        self.assertEqual(st["total"], 70)
        self.assertEqual([r[1] for r in st["ring"]], list(range(6, 70)))
        self.assertEqual(st["ring"][0][0], 6)
        self.assertEqual(st["ring"][-1][3:], (100 + 690, 98 + 690))

    def test_errors_and_counters(self) -> None:
        st = bt.parse_rxstat(mdw(struct_words(b"burs", {0: 1, 2: 4})))
        assert st
        self.assertEqual((st["ovr"], st["frm"]), (1, 1))
        self.assertEqual([r[2] for r in st["ring"]], [1, 0, 4, 0])
        text = "\n".join(bt.format_rxstat(st))
        self.assertIn("ovr=1", text)
        self.assertIn("frm=1", text)
        self.assertIn("err=4", text)
        self.assertIn("2 us", text)  # read - arrival

    def test_no_struct(self) -> None:
        self.assertIsNone(bt.parse_rxstat("Error: no target\n"))
        words = struct_words(b"x")
        words[0] = 0
        self.assertIsNone(bt.parse_rxstat(mdw(words)))
        self.assertIsNone(bt.parse_rxstat(mdw(struct_words(b"x"))[:200]))


class Rxtest(unittest.TestCase):
    def test_line_crc_matches_the_console(self) -> None:
        # the value the console's crc8() (polynomial 0x07) computes for this text
        self.assertEqual(
            bt.rxtest_line(5, 200),
            "rx 5/200 0123456789abcdefghijklmnopqrstuvwxyz 64",
        )

    def test_verdict(self) -> None:
        r = bt.parse_rxtest(
            [
                "xiao> ",
                "rxtest: 198/200 lines, 1 bad, 1 lost, errors ovr=2 frm=3 par/brk=0",
            ]
        )
        self.assertEqual(
            r,
            {"ok": 198, "n": 200, "bad": 1, "lost": 1, "ovr": 2, "frm": 3, "other": 0},
        )
        self.assertIsNone(bt.parse_rxtest(["rxtest: ready, 200 lines"]))
        r2 = bt.parse_rxtest(["rxtest: 5/5 lines, 0 bad, 0 lost, errors ovr=0 frm=0"])
        assert r2
        self.assertEqual(r2["other"], 0)

    def test_failure_carries_context(self) -> None:
        e = bt.Fail("x", ["a"])
        self.assertEqual(e.extra, ["a"])
        self.assertEqual(bt.Fail("y").extra, [])


class UartEcho(unittest.TestCase):
    def test_exact_echo_round_trip(self) -> None:
        cdc = unittest.mock.Mock()
        command = b"echo 00000123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyzabc"
        cdc.write.return_value = len(command) + 1
        cdc.read_until.return_value = command + b"\r\n" + command[5:] + b"\r\nxiao> "
        bt.check_uart_echo(cdc, 1)
        cdc.write.assert_called_once_with(command + b"\r")

    def test_same_character_missing_from_both_echoes(self) -> None:
        cdc = unittest.mock.Mock(baudrate=1000000)
        command = b"echo 00000123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyzabc"
        shortened = command[:-1]
        cdc.write.return_value = len(command) + 1
        cdc.read_until.return_value = (
            shortened + b"\r\n" + shortened[5:] + b"\r\nxiao> "
        )
        with self.assertRaisesRegex(bt.Fail, "1000000 Bd, echo 1/1"):
            bt.check_uart_echo(cdc, 1)


class Frequency(unittest.TestCase):
    LIVE = "D6  H  1.000 kHz  2000 edges\nD7  L  100.0 kHz  5 edges\n"

    def test_io_freq(self) -> None:
        self.assertEqual(bt.io_freq(self.LIVE, "D6"), 1000.0)
        self.assertEqual(bt.io_freq(self.LIVE, "D7"), 100000.0)
        self.assertAlmostEqual(bt.io_freq("D6  L  999.9 Hz  1 edges", "D6") or 0, 999.9)
        self.assertEqual(bt.io_freq("D6  L  1000.0 kHz", "D6"), 1e6)
        self.assertEqual(bt.io_freq("D6  L  0 Hz  0 edges", "D6"), 0.0)
        self.assertIsNone(bt.io_freq("pin 1  H  1.0 kHz", "D6"))

    @staticmethod
    def wave(period: int, delay: int, cycles: int = 20) -> list[int]:
        """Two lanes (bit 0, bit 1), 50 % duty, lane 1 `delay` samples after lane 0."""
        out = []
        for i in range(period * cycles):
            a = (i % period) < period // 2
            b = ((i - delay) % period) < period // 2
            out.append(int(a) | int(b) << 1)
        return out

    def test_edge_phase(self) -> None:
        period, delay = bt.edge_phase(self.wave(40, 10)) or (0, 0)
        self.assertAlmostEqual(period, 40)
        self.assertAlmostEqual(delay, 10)

    def test_edge_phase_needs_edges(self) -> None:
        self.assertIsNone(bt.edge_phase([0, 0, 0, 3, 3, 3]))
        self.assertIsNone(bt.edge_phase([3] * 50))


class SniffLines(unittest.TestCase):
    def test_read_lengths(self) -> None:
        def line(n: int) -> str:
            return "0x77 W 00 | R " + " ".join(["58"] * n) + "  = BMP280: chip id"

        lines = [line(n) for n in (1, 2, 7, 16, 32)] + [
            "0x77 W D0 | R 58  = BMP280: chip id",
            "0x76 W 00 | R 58 58",
        ]
        self.assertEqual(bt.sniff_read_lengths(lines, 0x77), {1, 2, 7, 16, 32})
        self.assertEqual(bt.sniff_read_lengths(lines, 0x76), {2})
        self.assertEqual(bt.sniff_read_lengths(lines, 0x77, 0xD0), {1})

    def test_cut_long_read_uses_the_annotation(self) -> None:
        cut = "0x77 W 00 | R " + " ".join(["58"] * 27) + "  = BMP280: reg 00 (31 bytes)"
        self.assertEqual(bt.sniff_read_lengths([cut], 0x77), {31})
        self.assertEqual(bt.lengths_seen({16, 32}, {16, 31}), {16, 32})
        # found on HW: the 32-byte read's line continues in the next log slot, the count is there
        wrapped = [
            "0x77 W 00 | R " + "00 " * 27 + "0",
            "0 00 00 00  ...  = BMP280: reg 00 (31 bytes)",
            "0x76 R NACK  = nobody at 0x76",
        ]
        self.assertEqual(bt.sniff_read_lengths(wrapped, 0x77), {31})
        self.assertEqual(bt.lengths_seen({16, 32}, {15, 27}), set())

    def test_slave_pattern(self) -> None:
        self.assertEqual(bt.slave_pattern(3), "ok: 00 01 02")


class BurstWait(unittest.TestCase):
    """burst_ok waits for n distinct intact lines: a log scan racing with arriving lines (each LOG
    request is a round trip) reads some twice, and counting those repeats ended the wait early."""

    def test_repeated_lines_do_not_end_the_wait(self) -> None:
        line = "burst {}/20 0123456789abcdefghijklmnopqrstuvwxyz"
        racing = [line.format(i) for i in range(1, 16)] + [line.format(15)] * 5
        complete = [line.format(i) for i in range(1, 21)]
        scans = iter([racing, complete])
        b = object.__new__(bt.Bench)
        b.seq = lambda: 0  # type: ignore[method-assign]
        b.send = lambda text: None  # type: ignore[method-assign]
        b.log_after = lambda seq: next(scans)  # type: ignore[method-assign]
        with unittest.mock.patch.object(bt.time, "sleep"):
            self.assertEqual(bt.burst_ok(b, 20), 20)


if __name__ == "__main__":
    unittest.main()
