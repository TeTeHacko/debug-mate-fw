"""The shared protocol vectors (tests/vectors/proto, written by the C reference tests/native/gen_vectors.cpp)
read by the Python tools: dmctl.py's stream decoder and status parsers, dmdisplay.py's receiver.

Run with the tools' pinned dependencies:
    uv run --with-requirements tools/dmctl.py python -m unittest discover -s tests/tools -p 'test_vectors.py'
"""

from __future__ import annotations

import hashlib
import importlib.util
import json
import struct
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
VEC = ROOT / "tests" / "vectors" / "proto"
V = json.loads((VEC / "vectors.json").read_text())


def load(name: str, path: str):  # type: ignore[no-untyped-def]
    spec = importlib.util.spec_from_file_location(name, ROOT / path)
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


dmctl = load("dmctl", "tools/dmctl.py")
dd = load("dmdisplay", "tools/dmdisplay.py")


def rd(name: str) -> bytes:
    return (VEC / name).read_bytes()


def chunks(data: bytes, n: int) -> list[bytes]:
    return [data[i : i + n] for i in range(0, len(data), n)]


def bits(f: float) -> int:
    return struct.unpack("<I", struct.pack("<f", f))[0]


class Stream(unittest.TestCase):
    def test_cases(self) -> None:
        self.assertGreaterEqual(len(V["stream"]["cases"]), 9)
        for c in V["stream"]["cases"]:
            data, e = rd(c["file"]), c["expect"]
            for n in (c["chunk"], 1, 100, 512, len(data) + 1):
                d = dmctl.StreamDecoder(c["session"])
                canon = bytearray()
                for piece in chunks(data, n):
                    for t, rng, flags, cur, volt in d.feed(piece):
                        canon += struct.pack("<QBBff", t, rng, flags, cur, volt)
                where = f"{c['name']} chunk {n}"
                self.assertEqual(
                    (d.frames, d.samples, d.lost, d.bad, d.stale, d.carry),
                    tuple(
                        e[k]
                        for k in ("frames", "samples", "lost", "bad", "stale", "carry")
                    ),
                    where,
                )
                self.assertEqual(
                    hashlib.sha256(canon).hexdigest(), e["samples_sha256"], where
                )


class Status(unittest.TestCase):
    def test_status(self) -> None:
        for c in V["status"]["cases"]:
            raw, e = rd(c["file"]), c["expect"]
            if not e["ok"]:
                if e["err"] == "length":
                    with self.assertRaises(ValueError):
                        dmctl.parse_status(raw)
                else:
                    self.assertNotEqual(dmctl.parse_status(raw)["version"], 1)
                continue
            s = dmctl.parse_status(raw)
            self.assertEqual(
                (s["version"], s["target"], s["range"], s["flags"], s["baud"]),
                tuple(e[k] for k in ("version", "target", "range", "flags", "baud")),
                c["name"],
            )
            for py, js in (("voltage", "voltage_bits"), ("current", "current_bits"), ("power", "power_bits"),
                           ("charge", "charge_bits"), ("energy", "energy_bits")):  # fmt: skip
                self.assertEqual(bits(s[py]), e[js], f"{c['name']} {py}")
            for k in ("elapsed_s", "uart_rx", "uart_tx", "uptime_ms", "backlight"):
                self.assertEqual(s[k], e[k], f"{c['name']} {k}")

    def test_sampler(self) -> None:
        for c in V["status"]["sampler"]:
            raw, e = rd(c["file"]), c["expect"]
            if not e["ok"]:
                with self.assertRaises(ValueError):
                    dmctl.parse_sampler(raw)
                continue
            s = dmctl.parse_sampler(raw)
            for k in ("sample_rate", "alert_rate", "i2c_errors", "range_switches", "blanked", "stream_frames",
                      "stream_dropped", "lcd_flushes", "lcd_pixels"):  # fmt: skip
                self.assertEqual(s[k], e[k], f"{c['name']} {k}")
            self.assertEqual(bits(s["win_min"]), e["win_min_bits"], c["name"])
            self.assertEqual(bits(s["win_max"]), e["win_max_bits"], c["name"])


def rgb565(c: tuple[int, int, int]) -> int:
    r, g, b = c
    return (r >> 3) << 11 | (g >> 2) << 5 | (b >> 3)


class Display(unittest.TestCase):
    def run_case(self, data: bytes, n: int) -> dict:  # type: ignore[type-arg]
        dec, scr = dd.Decoder(), dd.Screen()
        packets, junk, frames = 0, [], []
        for piece in chunks(data, n):
            for kind, payload in dec.feed(piece):
                if kind is None:
                    junk.append(payload)
                    continue
                packets += 1
                if scr.apply(kind, payload):
                    px = scr.shown
                    le = b"".join(
                        struct.pack("<H", rgb565(scr.shown_pal[i])) for i in px
                    )
                    frames.append(
                        (
                            scr.last_frame,
                            hashlib.sha256(px).hexdigest(),
                            hashlib.sha256(le).hexdigest(),
                        )
                    )
        return {
            "packets": packets,
            "rx_errors": dec.errors,
            "junk": junk,
            "frames": frames,
            "screen": scr,
        }

    def test_cases(self) -> None:
        self.assertEqual(V["display"]["join_hex"], b"\0hello\r\n\0".hex())
        for c in V["display"]["cases"]:
            data, e = rd(c["file"]), c["expect"]
            for n in (c["chunk"], 1, 7, len(data) + 1):
                r = self.run_case(data, n)
                where = f"{c['name']} chunk {n}"
                scr = r["screen"]
                self.assertEqual(
                    (r["packets"], r["rx_errors"]),
                    (e["packets"], e["rx_errors"]),
                    where,
                )
                self.assertEqual(
                    (scr.w, scr.h, *scr.aspect),
                    (e["w"], e["h"], e["aspect_w"], e["aspect_h"]),
                    where,
                )
                self.assertEqual(
                    (scr.frames, scr.lost, scr.bad),
                    (e["screen_frames"], e["lost"], e["bad"]),
                    where,
                )
                self.assertEqual(
                    [j.hex() for j in r["junk"]], [j["hex"] for j in e["junk"]], where
                )
                self.assertEqual(
                    r["frames"],
                    [
                        (f["counter"], f["indices_sha256"], f["rgb565_sha256"])
                        for f in e["frames"]
                    ],
                    where,
                )

    def test_key_packets(self) -> None:
        for k in V["display"]["keys"]:
            self.assertEqual(dd.key(k["usage"], k["down"]).hex(), k["hex"])


if __name__ == "__main__":
    unittest.main()
