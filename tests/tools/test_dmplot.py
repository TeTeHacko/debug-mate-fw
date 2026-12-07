"""Host test for tools/dmplot.py: renders a synthetic stream CSV with known statistics.

Run with the script's own pinned dependencies (matplotlib, numpy):
    uv run --with-requirements tools/dmplot.py python -m unittest discover -s tests/tools -p 'test_dmplot.py'
"""

from __future__ import annotations

import importlib.util
import struct
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("dmplot", ROOT / "tools/dmplot.py")
assert _spec and _spec.loader
dmplot = importlib.util.module_from_spec(_spec)
sys.modules["dmplot"] = dmplot
_spec.loader.exec_module(dmplot)


def write_csv(path: Path, n: int, rate: float) -> None:
    """Square wave: 1 mA / 9 mA alternating every 100 samples at 5 V (mean 5 mA)."""
    with path.open("w") as f:
        f.write("t_s,current_A,voltage_V,range,flags\n")
        for k in range(n):
            i = 0.009 if (k // 100) % 2 else 0.001
            f.write(f"{k / rate:.6f},{i},5.0,1,0\n")


class Plot(unittest.TestCase):
    def render(self, n: int) -> tuple[str, bytes]:
        with tempfile.TemporaryDirectory() as tmp:
            csv, png = Path(tmp) / "run.csv", Path(tmp) / "run.png"
            write_csv(csv, n, 5000.0)
            stats = dmplot.plot(str(csv), str(png), "test", 800)
            return stats, png.read_bytes()

    def test_long_recording_binned(self) -> None:
        stats, data = self.render(
            20000
        )  # 4 s, more samples than pixel columns → binning path
        self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
        self.assertEqual(struct.unpack(">I", data[16:20])[0], 800, "image width")
        self.assertIn("20000 samples (5000 S/s)", stats)
        self.assertIn(
            "avg 5", stats
        )  # trapezoidal mean of the 1 / 9 mA square wave ≈ 5.0 mA
        self.assertIn("peak 9 mA", stats)
        self.assertIn("min 1 mA", stats)

    def test_short_recording_unbinned(self) -> None:
        stats, data = self.render(300)
        self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
        self.assertIn("300 samples", stats)

    def test_si(self) -> None:
        self.assertEqual(dmplot.si(0, "A"), "0 A")
        self.assertEqual(dmplot.si(5.8e-7, "A"), "580 nA")
        self.assertEqual(dmplot.si(0.0072, "A"), "7.2 mA")


if __name__ == "__main__":
    unittest.main()
