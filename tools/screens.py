#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyusb==1.3.1", "pillow==13.0.0"]
# ///
"""screens — the README's screenshots: taken from a real Mate together with the data drawn on them,
then drawn again from that data by the Rust port's UI code, so every release can render them.

    tools/screens.py capture OUT          # the Mate (C firmware) through every screen: OUT/real/*.png,
                                          # OUT/snapshot.json (what each screen showed: values, log…)
    tools/screens.py rust OUT/snapshot.json FILE.rs   # the snapshot as Rust (dm-ui's screens example)
    tools/screens.py compare OUT GEN_DIR  # real vs generated side by side with a diff: OUT/compare.png

The capture needs the test XIAO nRF52840 in the socket running tools/xiao-console (its I2C bus
exerciser makes the I2C screens; TARGET_DEVICEID guards against resetting another board, as in
bench_test.py). It takes the Mate under a lease and leaves it in UART mode at 115200 Bd.

The generator is the Rust port's `dm-ui` (branch rust, `cargo run -p dm-ui --example screens -- OUT`):
the firmware's own drawing code on the host. Values the Mate filters before it shows them (U / I / P)
come from the status request, so their last digits may differ from the real screenshot.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import re
import struct
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
_spec = importlib.util.spec_from_file_location("dmctl", ROOT / "tools/dmctl.py")
assert _spec and _spec.loader
dm = importlib.util.module_from_spec(_spec)
sys.modules.setdefault("dmctl", dm)
_spec.loader.exec_module(dm)

DMCTL = [str(ROOT / "tools/dmctl.py")]
MONITOR_LINES = 9  # dm-ui MONITOR_LINES
LA_SPAN = (400, 4000, 20000, 80000)  # dm-ui LA_SPAN: samples per window by zoom
LA_W = 240

# name → how to get there (dmctl view …), what the README calls it
SCREENS = [
    "menu",
    "port-uart",
    "port-uart-settings",
    "power-u",
    "power-low",
    "power-stats",
    "power-graph",
    "board",
    "pins",
    "port-i2c-devices",
    "port-i2c-logic",
    "port-i2c-view",
    "port-i2c-device",
    "port-i2c-settings",
    "port-io",
    "port-display-settings",
]


def run(*args: str) -> str:
    return subprocess.run(
        DMCTL + list(args), capture_output=True, text=True, check=True
    ).stdout


def target_reset() -> None:
    subprocess.run(DMCTL + ["swd", "reset run"], capture_output=True, check=False)


class Mate:
    def __init__(self) -> None:
        self.dev = dm.find(None)

    def view(self, which: str, arg: int | None = None) -> None:
        tb = 0xFFFF if arg is None else arg
        tb = dm.VIEW_ARG.get(which, tb)
        self.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_VIEW, dm.VIEWS[which], tb)

    def send(self, line: str) -> None:
        data = (line + "\r\n").encode()
        self.dev.ctrl_transfer(dm.REQ_OUT, dm.UART_TX, 0, 0, data)

    def status(self) -> tuple:
        raw = bytes(self.dev.ctrl_transfer(dm.REQ_IN, dm.GET_STATUS, 0, 0, 64))
        return struct.unpack(dm.STATUS_FMT, raw)

    def screenshot(self, path: Path) -> None:
        w, h, raw = dm.read_screen(self.dev)
        from PIL import Image

        img = Image.new("RGB", (w, h))
        px = img.load()
        assert px is not None
        for i in range(w * h):
            c = raw[2 * i] | raw[2 * i + 1] << 8
            px[i % w, i // w] = (
                (c >> 11 & 31) * 255 // 31,
                (c >> 5 & 63) * 255 // 63,
                (c & 31) * 255 // 31,
            )
        path.parent.mkdir(parents=True, exist_ok=True)
        img.resize((2 * w, 2 * h), Image.Resampling.NEAREST).save(path)

    def menu_selected(self) -> str:
        """Which menu item is highlighted: the thicker, brighter border (the UART tile's left
        edge, the POWER tile's, the board bubble's)."""
        w, _h, raw = dm.read_screen(self.dev)

        def lum(x: int, y: int) -> int:
            c = raw[2 * (y * w + x)] | raw[2 * (y * w + x) + 1] << 8
            return (c >> 11 & 31) * 8 + (c >> 5 & 63) * 4 + (c & 31) * 8

        # a point just inside each border, where the selected one is lit (3 px) and the others not
        probes = {"port": (14, 74), "power": (154, 74), "board": (26, 184)}
        return max(probes, key=lambda k: lum(*probes[k]))

    def data(self) -> dict:
        """Everything the screens draw, read right after the screenshot."""
        st = self.status()
        _v, _target, rng, flags, baud, u, i, p, ah, wh, el, rx, tx, _up = st
        iavg, imin, imax, pmax = struct.unpack(
            "<ffff", bytes(self.dev.ctrl_transfer(dm.REQ_IN, dm.STATS, 0, 0, 16))
        )
        charts = {}
        for tb in range(4):
            raw = bytes(self.dev.ctrl_transfer(dm.REQ_IN, dm.CHART, tb, 0, 4096))
            bin_us, n = struct.unpack_from("<II", raw)
            cols = [list(struct.unpack_from("<fff", raw, 8 + 12 * k)) for k in range(n)]
            charts[tb] = {"bin_us": bin_us, "cols": cols}
        lines: list[dict[str, Any]] = []
        for back in range(MONITOR_LINES):
            line = dm.log_line(self.dev, back)
            if line is None:
                break
            _seq, t_ms, fl, text = line
            lines.insert(0, {"t_ms": t_ms, "flags": fl, "text": text})
        pins_raw = bytes(self.dev.ctrl_transfer(dm.REQ_IN, dm.PINS, 0, 0, 2048)).decode(
            "utf-8", "replace"
        )
        port = dm.port_info(self.dev)
        return {
            "U": u,
            "I": i,
            "P": p,
            "range": rng,
            "ina_ok": bool(flags & 1),
            "calib_ok": bool(flags & 2),
            "pc_open": bool(flags & 4),
            "baud": baud,
            "rx": rx,
            "tx": tx,
            "stats": {
                "started": el > 0,
                "elapsed_s": el,
                "charge_ah": ah,
                "energy_wh": wh,
                "mean_a": iavg,
                "min_a": imin,
                "max_a": imax,
                "max_w": pmax,
            },
            "charts": charts,
            "lines": lines,
            "live": dm.port_live(self.dev),
            "board": dm.board_info(self.dev),
            "pins": [x for x in pins_raw.splitlines() if x.startswith("D")],
            "port": port,
            "version": bytes(
                self.dev.ctrl_transfer(dm.REQ_IN, dm.GET_VERSION, 0, 0, 64)
            ).decode(),
            "corner_r": int.from_bytes(
                bytes(self.dev.ctrl_transfer(dm.REQ_IN, dm.GET_CORNER, 0, 0, 2)),
                "little",
            ),
        }


def capture(out: Path) -> int:
    want = os.environ.get("TARGET_DEVICEID", "")
    m = Mate()
    board = dm.board_info(m.dev)
    for _ in range(60):  # right after a boot the Mate is still probing the board
        if board.get("state") == "done" and board.get("firmware"):
            break
        time.sleep(0.25)
        board = dm.board_info(m.dev)
    tid = board.get("deviceid", "")
    tid = f"{tid[8:]} {tid[:8]}" if len(tid) == 16 else ""
    if not want or tid != want or "xiao-console" not in board.get("firmware", ""):
        print(
            f"ERROR: needs the test XIAO running xiao-console: firmware '{board.get('firmware')}', "
            f"DEVICEID '{tid}' (set TARGET_DEVICEID=\"{tid}\" for a board that may be reset)",
            file=sys.stderr,
        )
        return 2
    snaps: list[dict[str, Any]] = []

    def shot(name: str, ui: dict, settle: float = 0.8, rx_window: bool = False) -> None:
        time.sleep(settle)
        before = m.status()
        m.screenshot(out / "real" / f"{name}.png")
        d = m.data()
        # the values closest to the moment the screen was grabbed
        d["U"], d["I"], d["P"] = before[5], before[6], before[7]
        rx0 = before[11]
        if (t := re.search(r"(\d+) transactions", d["live"])) is not None:
            d["i2c_transactions"] = int(t[1])
        d["rx_active"] = d["rx"] != rx0 if rx_window else False
        snaps.append({"name": name, "ui": ui, "model": d})
        print(f"{name}: {d['port']['mode']} U {d['U']:.4f} I {d['I'] * 1e3:.4f} mA")

    # UART: a freshly reset console with a few answers in its log
    dm.port_info(m.dev, "uart")
    m.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_TARGET, 0, 0)
    m.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_BAUD, 115200 & 0xFFFF, 115200 >> 16)
    target_reset()
    time.sleep(1.5)
    for cmd in ("uptime", "temp"):
        m.send(cmd)
        time.sleep(0.4)
    m.view("menu")
    for _ in range(3):
        if m.menu_selected() == "port":
            break
        m.dev.ctrl_transfer(dm.REQ_OUT, dm.INPUT, 0, 0)  # cw
        time.sleep(0.3)
    time.sleep(
        3
    )  # the typed commands' pictogram goes off (3 s), the screenshot's stays
    shot("menu", {"page": "menu", "menu_sel": m.menu_selected()})
    m.view("port")
    shot("port-uart", {"page": "port", "live": True, "view": 0})
    m.view("settings", 0)
    shot("port-uart-settings", {"page": "port", "live": False, "sel": 0, "view": 0})

    # power
    m.view("u")
    time.sleep(10)  # some statistics
    shot("power-u", {"page": "power", "power_view": 0})
    m.view("low")
    shot("power-low", {"page": "power", "power_view": 1})
    m.view("stats")
    shot("power-stats", {"page": "power", "power_view": 2})
    m.view("graph", 0)
    shot("power-graph", {"page": "power", "power_view": 3, "chart_tb": 0}, settle=3)

    # the board in the socket
    m.view("board")
    shot("board", {"page": "board", "board_view": 0})
    m.view("pins")
    dm.pins_fresh(m.dev)
    shot("pins", {"page": "board", "board_view": 1}, settle=1.5)

    # I2C: the console as the bus exerciser, the Mate sniffing
    target_reset()
    time.sleep(1.5)
    m.send("i2c")
    time.sleep(0.5)
    dm.port_info(m.dev, "i2c", role="sniff")
    time.sleep(1)
    m.view("logic")
    time.sleep(0.5)
    st = dm.la_status(
        m.dev, "start", 20
    )  # a PC capture: the view shows it, and we can read it
    for _ in range(40):
        st = dm.la_status(m.dev)
        if st["state"] == "done":
            break
        time.sleep(0.1)
    shot(
        "port-i2c-logic",
        {"page": "port", "live": True, "view": 2, "la_zoom": 0},
        settle=1,
    )
    la = snaps[-1]["model"]["la"] = {"len": st["len"], "trig": st["trig"]}
    # dm-ui la_window: `len` is bytes (4 samples each), `trig` a sample index
    samples = st["len"] * 4
    span = max(1, min(LA_SPAN[0], samples))
    a = max(0, min(st["trig"] - span // 5, samples - span))
    b0, b1 = a // 4, min(-(-(a + span) // 4), st["len"])
    data = dm.la_read(m.dev, st["len"])
    la.update({"first": a % 4, "span": span, "window": data[b0:b1].hex(),
               "trig_x": (st["trig"] - a) * LA_W // span})  # fmt: skip
    # the View row: port, mode, [pull-ups: XIAO port only], role, view
    view_row = 3 if dm.port_info(m.dev)["port"] == "grove" else 4
    m.view("settings", view_row)
    shot("port-i2c-view", {"page": "port", "live": False, "sel": view_row, "view": 2})
    # the Mate as an emulated sensor the exerciser reads
    m.dev.ctrl_transfer(dm.REQ_OUT, dm.EMU, 0, 0, dm.emu_payload("aht20", 0x38, {}))
    dm.port_info(m.dev, "i2c", role="device", explicit=True)
    time.sleep(3)
    m.view("port")  # every device on the bus with its values: the emulated one answers
    shot(
        "port-i2c-devices",
        {"page": "port", "live": True, "view": 0, "emu": "aht20"},
        settle=2,
    )
    m.view("log")
    shot(
        "port-i2c-device",
        {"page": "port", "live": True, "view": 1, "emu": "aht20"},
        settle=1.5,
    )
    m.view("settings", 0)
    shot(
        "port-i2c-settings",
        {"page": "port", "live": False, "sel": 0, "view": 1, "emu": "aht20"},
    )

    # IO levels of the exerciser's bus
    dm.port_info(m.dev, "io", "levels")
    time.sleep(2)
    m.view("port")
    shot("port-io", {"page": "port", "live": True, "view": 0}, settle=1.5)

    # the display view's settings (UART at the display protocol's rate)
    dm.port_info(m.dev, "uart")
    m.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_BAUD, 1000000 & 0xFFFF, 1000000 >> 16)
    time.sleep(0.5)  # the UI takes the new mode first: the display view is UART's
    m.view("display")
    time.sleep(0.5)
    m.view("settings", 0)
    shot("port-display-settings", {"page": "port", "live": False, "sel": 0, "view": 3})

    # back to a plain console
    m.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_BAUD, 115200 & 0xFFFF, 115200 >> 16)
    m.view("port")
    m.view("menu")
    target_reset()
    (out / "snapshot.json").write_text(json.dumps(snaps, indent=1))
    print(f"{out}/real/*.png, {out}/snapshot.json: {len(snaps)} screens")
    return 0


# ── the snapshot as Rust ────────────────────────────────────────────────────


def rs_str(s: str) -> str:
    return json.dumps(
        s, ensure_ascii=False
    )  # a valid Rust string literal for our texts


def rs_f(x: float) -> str:
    """The shortest literal that is the same f32 (the Mate sends f32: no false precision)."""
    x = float(x)
    want = struct.pack("<f", x)
    for prec in range(1, 10):
        r = f"{x:.{prec}g}"
        if struct.pack("<f", float(r)) == want:
            break
    if "e" in r:
        mant, exp = r.split("e")
        r = (mant if "." in mant else mant + ".0") + "e" + str(int(exp))
    return r if any(c in r for c in ".e") else r + ".0"


PULL = {"up": "Up", "down": "Down", "-": "None"}
# dm_baud_rates: the BAUD page's list (ui.baud_idx)
BAUD_RATES = [4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600, 1000000, 1500000,
              2000000, 3000000, 4000000, 5000000]  # fmt: skip


def rust(snapshot: Path, out: Path) -> int:
    snaps = json.loads(snapshot.read_text())
    emu_kinds = list(dm.EMU_KINDS)
    o = [
        "// Generated by `tools/screens.py rust` from a real Mate's snapshot — do not edit.",
        "// Each screen: the UI state and the data the Mate showed (tools/screens.py capture).",
        "#![allow(clippy::excessive_precision, clippy::unreadable_literal, clippy::too_many_lines)]",
        "use dm_core::chart::Col;",
        "use dm_core::current::Range;",
        "use dm_core::nrfpins::{Pin, Pull};",
        "use dm_core::target::FixedStr;",
        "use dm_core::targetprobe::State;",
        "use dm_core::ui::{I2cRole, IoType, Page, PortMode, PortView, Ui};",
        "use dm_ui::Model;",
        "",
        "/// The screens: name, UI state, data.",
        "pub fn screens() -> Vec<(&'static str, Ui, Box<Model>)> {",
        "    let mut out = Vec::new();",
    ]
    views = ["Main", "Log", "Logic", "Display"]
    for s in snaps:
        u, d = s["ui"], s["model"]
        port = d["port"]
        o.append(f"    // {s['name']}")
        o.append("    {")
        o.append("        let mut ui = Ui::new();")
        page = {"menu": "Menu", "port": "Port", "power": "Power", "board": "Board"}[
            u["page"]
        ]
        o.append(f"        ui.page = Page::{page};")
        o.append(f"        ui.grove = {str(port['port'] == 'grove').lower()};")
        o.append(
            f"        ui.port_mode = PortMode::{port['mode'].capitalize().replace('Uart', 'Uart').replace('I2c', 'I2c')};"
        )
        o.append(
            f"        ui.io_type = IoType::{ {'levels': 'Levels', 'dht': 'Dht', 'ultrasonic': 'Ultrasonic', 'output': 'Output'}[port['io']] };"
        )
        o.append(f"        ui.i2c_role = I2cRole::{port['role'].capitalize()};")
        o.append(f"        ui.pullups = {str(port.get('pullups') == 'on').lower()};")
        if u.get("emu") in emu_kinds:
            o.append(f"        ui.i2c_emu = {emu_kinds.index(u['emu'])};")
        if d["baud"] in BAUD_RATES:
            o.append(f"        ui.baud_idx = {BAUD_RATES.index(d['baud'])};")
        if "menu_sel" in u:
            o.append(
                f"        ui.menu_sel = dm_core::ui::MenuItem::{ {'port': 'Port', 'power': 'Power', 'board': 'Board'}[u['menu_sel']] };"
            )
        if u["page"] == "port":
            o.append(f"        ui.port_live = {str(u['live']).lower()};")
            o.append(f"        ui.port_view = PortView::{views[u['view']]};")
            o.append(f"        ui.port_sel = {u.get('sel', -1)};")
            if "la_zoom" in u:
                o.append(f"        ui.la_zoom = {u['la_zoom']};")
        if "power_view" in u:
            o.append(f"        ui.power_view = {u['power_view']};")
        if "chart_tb" in u:
            o.append(f"        ui.chart_tb = {u['chart_tb']};")
        if "board_view" in u:
            o.append(f"        ui.board_view = {u['board_view']};")
        o.append("        let mut m = Box::new(Model::new());")
        o.append(f"        m.ina_ok = {str(d['ina_ok']).lower()};")
        o.append(f"        m.calib_ok = {str(d['calib_ok']).lower()};")
        for k, f in (
            ("U", "disp_voltage_v"),
            ("I", "disp_current_a"),
            ("P", "disp_power_w"),
            ("I", "current_a"),
        ):
            o.append(f"        m.{f} = {rs_f(d[k])};")
        o.append(
            f"        m.range = Range::{['Low', 'Mid', 'High', 'Mid'][d['range'] & 3]};"
        )
        st = d["stats"]
        el_us = int(st["elapsed_s"]) * 1_000_000
        o.append(f"        m.stats.started = {str(st['started']).lower()};")
        o.append(
            f"        m.stats.start_us = 0;\n        m.stats.last_us = {el_us};\n        m.now_us = {el_us};"
        )
        o.append(f"        m.stats.charge_ah = {rs_f(st['charge_ah'])};")
        o.append(f"        m.stats.energy_wh = {rs_f(st['energy_wh'])};")
        o.append(f"        m.stats.min_a = {rs_f(st['min_a'])};")
        o.append(f"        m.stats.max_a = {rs_f(st['max_a'])};")
        o.append(f"        m.stats.max_w = {rs_f(st['max_w'])};")
        o.append("        m.stats.samples = 1;")
        # only the graph screen draws a chart, and only its time base
        charts = {
            k: v for k, v in d["charts"].items() if int(k) == u.get("chart_tb", -1)
        }
        for tb, c in charts.items():
            o.append(f"        m.chart_bin_us[{tb}] = {c['bin_us']};")
            o.append(f"        m.chart_len[{tb}] = {len(c['cols'])};")
            for idx, col in enumerate(c["cols"]):
                o.append(
                    f"        m.chart_cols[{tb}][{idx}] = Col {{ min_a: {rs_f(col[0])}, max_a: {rs_f(col[1])}, mean_a: {rs_f(col[2])} }};"
                )
        o.append(f"        m.baud = {d['baud']};")
        o.append(f"        m.rx_active = {str(d['rx_active']).lower()};")
        o.append(f"        m.rx_bytes = {d['rx']};")
        o.append(f"        m.pc_open = {str(d['pc_open']).lower()};")
        o.append("        m.pc.acts = 1 << dm_core::pcbar::PcAct::Screen as u32;")
        b = d["board"]
        chip = b.get("chip", "")
        name = chip.split(",")[0] if "," in chip else chip
        mem = chip.split(",", 1)[1].strip() if "," in chip else ""
        o.append(
            f"        m.board_name = FixedStr::from_bytes({rs_str(name or 'no board')}.as_bytes());"
        )
        o.append(
            f"        m.board_fw = FixedStr::from_bytes({rs_str(b.get('firmware') or b.get('uart_firmware', ''))}.as_bytes());"
        )
        o.append(
            f"        m.board_mem = FixedStr::from_bytes({rs_str(mem)}.as_bytes());"
        )
        state = {
            "idle": "Idle",
            "probing": "Probing",
            "done": "Done",
            "busy": "Busy",
        }.get(b.get("state", ""), "Idle")
        o.append(f"        m.target.state = State::{state};")
        o.append(f"        m.target.present = {str(b.get('present') == '1').lower()};")
        o.append(f"        m.target.probe.swd = {str(b.get('swd') == '1').lower()};")
        for k in ("idcode", "cpuid"):
            o.append(f"        m.target.probe.{k} = 0x{int(b.get(k) or '0', 16):08x};")
        # the board's FICR id: a stand-in (the test XIAO's own is a private identifier)
        did = "9abcdef012345678" if b.get("deviceid") else "0" * 16
        o.append(f"        m.target.probe.deviceid = [0x{did[8:]}, 0x{did[:8]}];")
        o.append(f"        m.target.probe.probe_ms = {int(b.get('probe_ms') or 0)};")
        for k in ("chip", "firmware", "bootloader"):
            o.append(
                f"        m.target.probe.{k} = FixedStr::from_bytes({rs_str(b.get(k, ''))}.as_bytes());"
            )
        for k in ("chip", "firmware", "bootloader"):
            o.append(
                f"        m.target.uart.{k} = FixedStr::from_bytes({rs_str(b.get('uart_' + k, ''))}.as_bytes());"
            )
        if d["pins"]:
            o.append("        m.pins = Some([")
            for line in d["pins"]:
                # "D4 P0.04 TWIM0 SDA in up 1"
                dpin, pp, func, role, io, pull, level = line.split()
                port_n, pin_n = pp[1:].split(".")
                inst = func[-1] if func[-1].isdigit() else None
                fname = func[:-1] if inst else func
                lv = {"0": "Some(false)", "1": "Some(true)"}.get(level, "None")
                o.append(
                    f"            Pin {{ d: {dpin[1:]}, port: {port_n}, pin: {int(pin_n)}, func: {rs_str(fname)}, "
                    f"func_inst: {f'Some(b{inst!r})' if inst else 'None'}, role: {rs_str(role)}, "
                    f"output: {str(io == 'out').lower()}, pull: Pull::{PULL[pull]}, level: {lv} }},"
                )
            o.append("        ]);")
        o.append(f"        m.log_count = {len(d['lines'])};")
        o.append(f"        m.mon_len = {len(d['lines'])};")
        for idx, line in enumerate(d["lines"]):
            o.append(
                f"        m.mon_lines[{idx}] = super::line({line['t_ms']}, {line['flags']}, {rs_str(line['text'])});"
            )
        o.append(
            f"        m.port_live = FixedStr::from_bytes({rs_str(d['live'])}.as_bytes());"
        )
        if "i2c_transactions" in d:
            o.append(f"        m.i2c_transactions = {d['i2c_transactions']};")
        if "la" in d:
            la = d["la"]
            o.append(
                f"        let window: &[u8] = &{list(bytes.fromhex(la['window']))};"
            )
            o.append(
                f"        dm_core::la::columns(window, {la['first']}, {la['span']}, &mut m.la.cols);"
            )
            o.append(
                f"        m.la.have = true;\n        m.la.host = true;\n        m.la.trig_x = Some({la['trig_x']});"
            )
            # the firmware's own tail of the log (dm_ui::pages::port::logic_tail), newest first
            o.append("        let lines: &[(u8, &str)] = &[")
            for x in reversed(d["lines"]):
                o.append(f"            ({x['flags']}, {rs_str(x['text'])}),")
            o.append("        ];")
            o.append(
                "        m.la.tail = dm_ui::pages::port::logic_tail(|back| lines.get(back as usize).map(|&(f, t)| (f, t.as_bytes())));"
            )
        o.append(
            f"        m.version = FixedStr::from_bytes({rs_str(d['version'])}.as_bytes());"
        )
        o.append(f"        m.corner_r = {d['corner_r']};")
        o.append(f"        out.push(({rs_str(s['name'])}, ui, m));")
        o.append("    }")
    o += ["    out", "}", ""]
    out.write_text("\n".join(o))
    print(f"{out}: {len(snaps)} screens")
    return 0


# ── real vs generated ───────────────────────────────────────────────────────


def compare(out: Path, gen: Path) -> int:
    from PIL import Image, ImageChops

    rows, report = [], []
    for name in SCREENS:
        r, g = out / "real" / f"{name}.png", gen / f"{name}.png"
        if not r.exists() or not g.exists():
            continue
        a, b = Image.open(r).convert("RGB"), Image.open(g).convert("RGB")
        diff = ImageChops.difference(a, b)
        mask = diff.convert("L").point(lambda v: 255 if v > 40 else 0)
        share = sum(1 for v in mask.get_flattened_data() if v) / (
            mask.width * mask.height
        )
        red = Image.new("RGB", a.size, (255, 0, 64))
        shown = Image.composite(
            red, Image.blend(a, b, 0.5).point(lambda v: v // 3), mask
        )
        rows.append((a, b, shown))
        report.append(f"{name:24s} {share * 100:5.2f} % of the pixels differ")
    w, h = rows[0][0].size
    sheet = Image.new("RGB", (3 * w + 16, len(rows) * (h + 8)), (40, 0, 40))
    for k, imgs in enumerate(rows):
        for j, im in enumerate(imgs):
            sheet.paste(im, (j * (w + 8), k * (h + 8)))
    sheet.save(out / "compare.png")
    (out / "compare.txt").write_text("\n".join(report) + "\n")
    print("\n".join(report))
    print(f"{out}/compare.png: real | generated | differences (red)")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    sub = ap.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("capture")
    c.add_argument("out", type=Path)
    r = sub.add_parser("rust")
    r.add_argument("snapshot", type=Path)
    r.add_argument("file", type=Path)
    k = sub.add_parser("compare")
    k.add_argument("out", type=Path)
    k.add_argument("gen", type=Path)
    a = ap.parse_args()
    if a.cmd == "capture":
        serial = dm.lock_serial(argparse.Namespace(serial=None, lock=None))
        lock = dm.lock_path(serial)
        token = os.environ.get("DMCTL_LOCK")
        mine = token is not None and (dm.lock_state(lock) or {}).get("token") == token
        try:
            token = dm.lock_take(lock, "tools/screens.py", None, token, os.getpid())
        except dm.LockHeld as e:
            print(dm.lock_held_message(e.args[0]), file=sys.stderr)
            return dm.LOCK_EXIT
        os.environ["DMCTL_LOCK"] = token
        try:
            return capture(a.out)
        finally:
            if not mine:
                dm.lock_release(lock, token)
    if a.cmd == "rust":
        return rust(a.snapshot, a.file)
    return compare(a.out, a.gen)


if __name__ == "__main__":
    sys.exit(main())
