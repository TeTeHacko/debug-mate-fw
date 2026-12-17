"""Host tests for the bench's check of the Rust sampler's margin (tools/bench_test.py): the live
text's "backlog peak" numbers must show in a result line and fail a run whose reader fell more than
half the ring's limit behind. No hardware.

Run with the script's own pinned dependencies:
    uv run --with-requirements tools/bench_test.py python -m unittest discover -s tests/tools -p test_bench_margin.py
"""

from __future__ import annotations

import importlib.util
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


def live(peak: int, overruns: int = 0) -> str:
    over = f"  {overruns} overruns, 0 cut" if overruns else ""
    return (
        "0x77 answers: BMP280\n"
        f"896 transactions{over}  backlog peak {peak}/1008 buffers ({peak} of 1016 ms), "
        "longest pause 38 ms, longest block 30004 of 16384 us\n"
    )


class SniffMargin(unittest.TestCase):
    def test_numbers_reach_the_result_line(self) -> None:
        self.assertEqual(
            bt.sniff_margin(live(345)),
            ", backlog peak 345/1008 buffers (345 of 1016 ms), longest pause 38 ms, "
            "longest block 30004 of 16384 us",
        )
        self.assertIn("backlog peak 12/1008", bt.sniff_margin(live(12, overruns=2)))

    def test_half_the_limit_is_the_edge(self) -> None:
        bt.check_sniff_margin(live(345))
        bt.check_sniff_margin(live(504))
        with self.assertRaises(bt.Fail) as e:
            bt.check_sniff_margin(live(505))
        self.assertIn("505 of 1008", str(e.exception))

    def test_firmware_without_the_numbers_passes(self) -> None:
        text = "896 transactions\n"
        self.assertEqual(bt.sniff_margin(text), "")
        bt.check_sniff_margin(text)


if __name__ == "__main__":
    unittest.main()
