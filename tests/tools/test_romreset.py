"""Host tests of tools/romreset.py: the RTC watchdog is armed with a delay, unlocked and locked
again, and the port is closed before the reset is due. Run with:
    uv run --with-requirements tools/romreset.py python -m unittest discover -s tests/tools -p test_romreset.py
"""

from __future__ import annotations

import importlib.util
import sys
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("romreset", ROOT / "tools/romreset.py")
assert _spec and _spec.loader
rr = importlib.util.module_from_spec(_spec)
sys.modules["romreset"] = rr
_spec.loader.exec_module(rr)


class WdtWrites(unittest.TestCase):
    def test_sequence(self) -> None:
        w = rr.wdt_writes(1.0)
        self.assertEqual(w[0], (rr.WDTWPROTECT, rr.WDT_WKEY))  # unlocked first
        self.assertEqual(w[-1], (rr.WDTWPROTECT, 0))  # locked again
        # the timeout before the enable, so the watchdog never runs with an old one
        self.assertEqual([a for a, _ in w[1:3]], [rr.WDTCONFIG1, rr.WDTCONFIG0])
        self.assertTrue(dict(w[1:3])[rr.WDTCONFIG0] >> 31)

    def test_delay_not_esptools(self) -> None:
        ticks = dict(rr.wdt_writes())[rr.WDTCONFIG1]
        # esptool's 2000 ticks are ~15 ms: far too soon; ours leaves the host the time to close
        self.assertGreater(ticks / rr.SLOW_CLK_HZ, 0.5)
        self.assertGreater(ticks, 2000 * 50)
        self.assertLess(ticks, 1 << 32)


class RomReset(unittest.TestCase):
    def test_closes_port_then_waits_for_the_reset(self) -> None:
        events: list[str] = []
        esp = mock.Mock()
        esp.write_reg.side_effect = lambda a, v: events.append(f"w{a:x}")
        esp._port.close.side_effect = lambda: events.append("close")
        present = iter([True, True, False])  # the port goes away with the reset
        with (
            mock.patch.object(rr, "detect_chip", return_value=esp) as det,
            mock.patch.object(rr.Path, "exists", lambda _p: next(present)),
            mock.patch.object(rr.time, "sleep", lambda _s: events.append("sleep")),
        ):
            rr.rom_reset("/dev/serial/by-id/x", 1.0)
        det.assert_called_once_with("/dev/serial/by-id/x", connect_mode="no-reset")
        self.assertEqual(len([e for e in events if e.startswith("w")]), 4)
        # all registers written, the port closed, then polled until it vanished
        self.assertEqual(events[4:], ["close", "sleep", "sleep"])


if __name__ == "__main__":
    unittest.main()
