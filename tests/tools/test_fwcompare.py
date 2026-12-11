"""Host tests of tools/fwcompare.py's pure parts: the alternating order, statistics, the meter and
the table. Run with:
    uv run --with-requirements tools/fwcompare.py python -m unittest discover -s tests/tools -p test_fwcompare.py
"""

from __future__ import annotations

import importlib.util
import sys
import unittest
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("fwcompare", ROOT / "tools/fwcompare.py")
assert _spec and _spec.loader
fc = importlib.util.module_from_spec(_spec)
sys.modules["fwcompare"] = fc
_spec.loader.exec_module(fc)

METER = """# HELP meter_up up
meter_up{meter="m1"} 1
meter_last_seen_timestamp_seconds{meter="m1"} 1000
meter_current_amps{meter="m1"} 0.1353
meter_current_amps{meter="m2"} 9
"""


def rec(fw: str, metric: str, value: float) -> dict[str, Any]:
    return {"fw": fw, "metric": metric, "value": value}


class FwCompare(unittest.TestCase):
    def test_order_alternates(self) -> None:
        self.assertEqual(fc.order(0, ("A", "B")), ("A", "B"))
        self.assertEqual(fc.order(1, ("A", "B")), ("B", "A"))
        self.assertEqual(fc.order(2, ("A", "B")), ("A", "B"))

    def test_med_min_and_format(self) -> None:
        self.assertEqual(fc.med_min([5.0, 1.0, 3.0]), (3.0, 1.0))
        self.assertEqual(
            [fc.fmt(x) for x in (4963.4, 5.3, 0.263, None)],
            ["4963", "5.3", "0.26", "—"],
        )

    def test_meter(self) -> None:
        self.assertAlmostEqual(fc.parse_meter(METER, "m1", 1002) or 0, 135.3)
        self.assertIsNone(fc.parse_meter(METER, "m1", 1010))  # stale
        down = METER.replace('meter_up{meter="m1"} 1', 'meter_up{meter="m1"} 0')
        self.assertIsNone(fc.parse_meter(down, "m1", 1002))
        self.assertIsNone(fc.parse_meter(METER, "other", 1002))

    def test_power_stats(self) -> None:
        mean, sd, n = fc.power_stats([1.0, 3.0])
        self.assertEqual((mean, n), (2.0, 2))
        self.assertAlmostEqual(sd, 2**0.5)

    def test_parsers(self) -> None:
        self.assertEqual(
            fc.parse_stream("x\ntotal: 10 frames, 600 samples, 2 frames lost"),
            (10, 600, 2),
        )
        self.assertIsNone(fc.parse_stream("nothing"))
        self.assertEqual(
            fc.parse_dump("dumped 262144 bytes in 1.5s (170.7 KiB/s)", 9), 170.7
        )
        self.assertAlmostEqual(fc.parse_dump("", 2.0), 128.0)

    def test_pick_rust(self) -> None:
        rels = [
            {"tag_name": "v0.4.0", "prerelease": False, "assets": []},
            {
                "tag_name": "v0.4.0-rust.1",
                "prerelease": True,
                "assets": [
                    {
                        "name": "debug-mate-fw-rust-v0.4.0-rust.1.bin",
                        "browser_download_url": "u",
                    }
                ],
            },
        ]
        self.assertEqual(fc.pick_rust(rels)["bin"], "u")
        with self.assertRaises(fc.dm.UpdateError):
            fc.pick_rust(rels[:1])

    def test_table(self) -> None:
        recs: list[dict[str, Any]] = []
        for rnd in range(3):
            recs += [
                rec("C", "stream_sps", 4960 + rnd),
                rec("Rust", "stream_sps", 5000),
                rec("C", "stream_lost", 0),
                rec("Rust", "stream_lost", 1),
                rec("C", "sniff_min", 4800 - rnd),
                rec("Rust", "sniff_min", 4977),
                rec("C", "restarts", 0),
                rec("Rust", "restarts", 0),
            ]
        t = fc.table(recs, ("C", "Rust")).splitlines()
        self.assertEqual(t[0], "| Metric | C | Rust | Unit | Note |")
        self.assertIn("| Sample stream | 4961 | 5000 | S/s | frames lost: 0 vs 3 |", t)
        self.assertTrue(
            any(ln.startswith("| Power, idle | not measured") for ln in t),
        )
        self.assertTrue(
            any(
                ln.startswith("| INA228 sampler, I2C sniffer on |")
                and "minimum 4798 vs 4977" in ln
                for ln in t
            )
        )
        meta = {"minutes": 5.0, "backlight": 5}
        recs += [
            {**rec("C", "power_idle", 135.3), **meta},
            {**rec("Rust", "power_idle", 131.6), **meta},
        ]
        t = fc.table(recs, ("C", "Rust")).splitlines()
        self.assertTrue(
            any(
                ln.endswith(
                    "| 135 | 132 | mA | whole Mate, backlight 5 %, LEDs on, menu page, 1 × 5 min each |"
                )
                and ln.startswith("| Power, idle")
                for ln in t
            )
        )
        # --dark: the note says the Mate was dark, not which backlight percent was set
        dark = {"minutes": 5.0, "backlight": 5, "dark": True}
        recs = [r for r in recs if r["metric"] != "power_idle"] + [
            {**rec("C", "power_idle", 80.1), **dark},
            {**rec("Rust", "power_idle", 76.4), **dark},
        ]
        t = fc.table(recs, ("C", "Rust")).splitlines()
        self.assertTrue(
            any(
                ln.startswith("| Power, idle")
                and ln.endswith(
                    "| 80.1 | 76.4 | mA | whole Mate, LEDs and backlight off, menu page, 1 × 5 min each |"
                )
                for ln in t
            )
        )


if __name__ == "__main__":
    unittest.main()
