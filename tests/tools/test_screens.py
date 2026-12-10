"""tools/screens.py: the snapshot of a real Mate as Rust for dm-ui's screens example."""

from __future__ import annotations

import importlib.util
import json
import struct
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("screens", ROOT / "tools/screens.py")
assert _spec and _spec.loader
screens = importlib.util.module_from_spec(_spec)
sys.modules["screens"] = screens
_spec.loader.exec_module(screens)


def snapshot() -> list[dict]:
    stats = {"started": True, "elapsed_s": 12, "charge_ah": 1.2e-5, "energy_wh": 6e-5,
             "mean_a": 3.5e-3, "min_a": 1.4e-3, "max_a": 4.7e-3, "max_w": 0.023}  # fmt: skip
    model = {
        "U": 4.97, "I": 0.0035, "P": 0.0174, "range": 1, "ina_ok": True, "calib_ok": True,
        "pc_open": False, "baud": 115200, "rx": 150, "tx": 9, "stats": stats,
        "charts": {"0": {"bin_us": 10000, "cols": [[0.003, 0.004, 0.0035]]},
                   "1": {"bin_us": 50000, "cols": [[0.003, 0.004, 0.0035]]}},
        "lines": [{"t_ms": 10, "flags": 0, "text": "xiao> temp"},
                  {"t_ms": 20, "flags": 0, "text": "die temperature 30.5 °C"}],
        "live": "0x38 AHT20  22.0 °C  45 %\n228 transactions", "i2c_transactions": 228,
        "board": {"state": "done", "present": "1", "swd": "1", "idcode": "2ba01477",
                  "cpuid": "410fc241", "deviceid": "9abcdef012345678",
                  "chip": "nRF52840-QIAA, 1024 KB flash, 256 KB RAM",
                  "firmware": "xiao-console v0.3.6", "bootloader": "UF2 0.11.0"},
        "pins": ["D4 P0.04 TWIM0 SDA in up 1", "D6 P1.11 UARTE0 TX out - -"],
        "port": {"mode": "i2c", "io": "levels", "port": "xiao", "role": "device", "pullups": "off"},
        "version": "v0.3.6", "corner_r": 80, "rx_active": True,
    }  # fmt: skip
    return [
        {"name": "power-graph", "ui": {"page": "power", "power_view": 3, "chart_tb": 0}, "model": model},
        {"name": "port-i2c-device", "ui": {"page": "port", "live": True, "view": 1, "emu": "aht20"},
         "model": model},
    ]  # fmt: skip


class Rust(unittest.TestCase):
    def test_f32_literals_are_shortest_and_exact(self) -> None:
        for x in (4.97, 0.0035, 1.2e-5, 0.0044381264597177505, 228.0, 0.0):
            lit = screens.rs_f(x)
            self.assertEqual(struct.pack("<f", float(lit)), struct.pack("<f", x), lit)
            digits = lit.split("e")[0].replace("-", "").replace(".", "").strip("0")
            self.assertLessEqual(
                len(digits), 9, lit
            )  # an f32 needs at most 9 significant digits
            self.assertTrue("." in lit or "e" in lit, lit)  # a float literal in Rust

    def test_snapshot_as_rust(self) -> None:
        with tempfile.TemporaryDirectory() as d:
            snap, out = Path(d) / "s.json", Path(d) / "data.rs"
            snap.write_text(json.dumps(snapshot()))
            self.assertEqual(screens.rust(snap, out), 0)
            rs = out.read_text()
        self.assertIn('out.push(("power-graph", ui, m));', rs)
        self.assertIn("ui.power_view = 3;", rs)
        self.assertIn("ui.i2c_emu = 1;", rs)  # aht20 in dm_emu_kind_t order
        self.assertIn("ui.port_view = PortView::Log;", rs)
        self.assertIn("ui.port_mode = PortMode::I2c;", rs)
        self.assertIn("ui.i2c_role = I2cRole::Device;", rs)
        self.assertIn("ui.baud_idx = 5;", rs)
        self.assertIn("m.target.probe.deviceid = [0x12345678, 0x9abcdef0];", rs)
        self.assertIn('func: "TWIM", func_inst: Some(b\'0\'), role: "SDA"', rs)
        self.assertIn("pull: Pull::None, level: None", rs)
        self.assertIn('"die temperature 30.5 °C"', rs)
        self.assertIn("m.i2c_transactions = 228;", rs)
        # only the graph screen carries a chart, and only the time base it shows
        self.assertEqual(rs.count("m.chart_bin_us["), 1)
        self.assertIn("m.chart_bin_us[0] = 10000;", rs)


if __name__ == "__main__":
    unittest.main()
