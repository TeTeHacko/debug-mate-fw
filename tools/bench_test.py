#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyusb==1.3.1"]
# ///
"""bench_test — the hardware regression run before a release, on a Mate with a test XIAO nRF52840.

    TARGET_DEVICEID="<word0> <word1>" tools/bench_test.py [--soak 30] [--rollback OLD.zip]

What it needs: the Mate with this firmware on USB and, in its XIAO socket, a XIAO nRF52840 that may
be overwritten and reset — it runs tools/xiao-console (--flash-console installs it first: built
from this tree, or `--flash-console release` the latest release's, as after a release).
TARGET_DEVICEID is that board's FICR DEVICEID (OpenOCD `mdw 0x10000060 2`): a guard against
resetting someone else's board. Nothing else is touched: the Mate's settings stay (it restores the
port mode it found), the target is reset over SWD between parts. No hands needed.

Parts (each PASS / FAIL with what it saw; the exit code is the number of failures):
  identify       Mate version, INA228 + calibration, the target over SWD (FICR, probe)
  uart           console banner after a reset, 40 numbered lines without a loss
  autobaud       the target switches to 230400 Bd: `baud auto` measures it, 20 lines at it
  fastbaud       20 lines at 921600 and 1000000 Bd, 5 after the Mate restarted at 921600
  pins           the nRF52840 pin state over SWD
  sniff          the target as an I2C bus exerciser: a minute of sniffing, no overruns
  simulator      every emulated device (and other addresses) read by the exerciser; the
                 sniffer must decode the values that were set
  probe          an SWD probe while the device is emulated; the next reads still decode
  la             a logic-analyzer capture triggered on an I2C START, decoded
  crossed        the exerciser with SDA / SCL swapped: the sniffer and the device follow
  xiao-master    the Mate's I2C master on the XIAO port against the console as a slave (i2cs)
  io             IO levels and the XIAO port's pull-ups
  stream         5 s of the sample stream: no frame lost
  screen         screenshot, a remote wheel turn and back
  display        the console's `disp 10` (the Mate display protocol, tools/xiao-console/dispenc.h) with
                 the Mate in its display view: the screenshot shows the 8 colour bars in order, then
                 the last frame's counter (9); the view goes back to Power
  web            dmctl web: /api/status, /api/update, setting the emulated device
  ota            the build (build/debug-mate-fw.bin) over USB twice; a corrupted image and a
                 merged one refused, the Mate still runs
  coredump       a crash on purpose: the dump's reason and backtrace (symbolized), then erased
  rollback       (--rollback OLD.zip, a release before the USB update) installed over USB, the
                 Mate reset through the ROM: it goes back (esptool via uv)
  soak           (--soak MIN) the device emulated and read for MIN minutes: no reset, heap,
                 sampler rate, no overruns, still decoding
"""

from __future__ import annotations

import argparse
import contextlib
import importlib.util
import json
import os
import re
import struct
import subprocess
import sys
import threading
import time
import urllib.request
from collections.abc import Callable
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
_spec = importlib.util.spec_from_file_location("dmctl", ROOT / "tools/dmctl.py")
assert _spec and _spec.loader
dm = importlib.util.module_from_spec(_spec)
sys.modules.setdefault("dmctl", dm)
_spec.loader.exec_module(dm)

DMCTL = [str(ROOT / "tools/dmctl.py")]


class Fail(Exception):
    pass


def check(cond: bool, what: str) -> None:
    if not cond:
        raise Fail(what)


# ── the target over SWD (OpenOCD from ESP-IDF) ────────────────────────────────


SERIAL = ""  # --serial: the Mate (and its probe) this run uses


def openocd(*cmds: str) -> str:
    """OpenOCD commands on the target through `dmctl swd` (the Mate's config, the debug domain
    powered down afterwards, under this run's lease) — the path the skill tells agents to use."""
    argv = DMCTL + (["--serial", SERIAL] if SERIAL else []) + ["swd", *cmds]
    r = subprocess.run(argv, capture_output=True, text=True, timeout=120, check=False)
    return r.stdout + r.stderr


def target_id() -> str:
    m = re.search(r"0x10000060: *([0-9a-f]+) ([0-9a-f]+)", openocd("mdw 0x10000060 2"))
    return f"{m[1]} {m[2]}" if m else ""


def target_reset() -> None:
    openocd("reset run")


# ── the Mate ───────────────────────────────────────────────────────────────


class Bench:
    def __init__(self, serial: str | None) -> None:
        self.serial = serial
        self.dev: Any = dm.find(serial)

    def refind(self, timeout: float = 30.0, reboot: bool = False) -> None:
        """Find the Mate again; reboot = it is about to restart (an update): wait for that first."""
        if reboot:
            time.sleep(2.5)  # DONE is answered a second before the restart
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            with contextlib.suppress(*dm.LINK_ERRORS):
                devs = dm.find_all(self.serial)
                if len(devs) == 1:
                    self.dev = devs[0]
                    self.version()
                    return
            time.sleep(0.5)
        raise Fail("the Mate did not come back")

    def version(self) -> str:
        return bytes(
            self.dev.ctrl_transfer(dm.REQ_IN, dm.GET_VERSION, 0, 0, 64)
        ).decode()

    def seq(self) -> int:
        line = dm.log_line(self.dev, 0)
        return line[0] if line else -1

    def log_after(self, seq: int) -> list[str]:
        out = []
        for back in range(5000):
            line = dm.log_line(self.dev, back)
            if not line or line[0] <= seq:
                break
            out.append(line[3])
        return out[::-1]

    def wait_log(
        self, seq: int, ok: Callable[[list[str]], bool], timeout: float
    ) -> list[str]:
        end = time.monotonic() + timeout
        lines: list[str] = []
        while time.monotonic() < end:
            lines = self.log_after(seq)
            if ok(lines):
                return lines
            time.sleep(0.5)
        return lines

    def uart(self, mode_baud: int = 115200) -> None:
        dm.port_info(self.dev, "uart")
        self.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_TARGET, 0, 0)  # XIAO
        self.dev.ctrl_transfer(
            dm.REQ_OUT, dm.SET_BAUD, mode_baud & 0xFFFF, mode_baud >> 16
        )

    def send(self, line: str) -> None:
        dm.uart_send(self.dev, line.encode() + b"\n")

    def console(self) -> None:
        """A freshly reset test console on the XIAO pins (115200 Bd)."""
        self.uart()
        time.sleep(0.3)
        s = self.seq()
        target_reset()
        # the prompt, not just the banner: a command sent before it is lost (the console is not
        # reading yet) — a firmware that delivers the log quickly got there first
        lines = self.wait_log(
            s,
            lambda ls: (
                any("XIAO test console" in x for x in ls)
                and any(x.startswith("xiao>") for x in ls)
            ),
            8,
        )
        check(
            any("XIAO test console" in x for x in lines),
            "no console banner after a reset",
        )

    def exerciser(self, crossed: bool = False) -> None:
        self.console()
        self.send("i2cx" if crossed else "i2c")
        time.sleep(0.3)

    def emulate(self, kind: str, addr: int = 0, **values: float) -> None:
        dm.port_info(self.dev, "i2c", role="device", explicit=True)
        self.dev.ctrl_transfer(
            dm.REQ_OUT, dm.EMU, 0, 0, dm.emu_payload(kind, addr, values)
        )

    def live(self) -> str:
        return str(dm.port_live(self.dev))


# ── the parts ──────────────────────────────────────────────────────────────


def t_identify(b: Bench, a: argparse.Namespace) -> str:
    st = dm.status(b.dev)
    check(
        "INA" in st and "CAL" in st,
        f"status: {st.splitlines()[1] if len(st.splitlines()) > 1 else st}",
    )
    info = dm.board_info(b.dev, probe=True)
    time.sleep(0.5)  # the probe starts: the state is not the last one's "done" any more
    for _ in range(30):
        info = dm.board_info(b.dev)
        if info.get("state") == "done":
            break
        time.sleep(0.5)
    check(
        info.get("swd") == "1" and "nRF52840" in info.get("chip", ""), f"probe: {info}"
    )
    fw = info.get("firmware", "")
    if (
        a.console_version
    ):  # the console just installed must identify itself with its version
        check(fw == f"xiao-console {a.console_version}", f"target firmware: {fw!r}")
    return f"{b.version()}, target {info.get('chip')}, {fw or 'firmware ?'}"


def t_uart(b: Bench, a: argparse.Namespace) -> str:
    b.console()
    s = b.seq()
    b.send("burst 40")
    lines = b.wait_log(
        s, lambda ls: sum("burst " in x and "/40 " in x for x in ls) >= 40, 10
    )
    got = sorted(
        {
            int(m[1])
            for x in lines
            if (
                m := re.search(
                    r"burst (\d+)/40 0123456789abcdefghijklmnopqrstuvwxyz$", x
                )
            )
        }
    )
    check(got == list(range(1, 41)), f"{len(got)}/40 lines intact")
    return "40/40 lines"


def t_autobaud(b: Bench, a: argparse.Namespace) -> str:
    b.console()
    b.send("baud 230400")
    time.sleep(0.3)
    b.dev.ctrl_transfer(dm.REQ_IN, dm.AUTOBAUD, 1, 0, 17)
    state, measured = 1, 0
    for _ in range(40):
        state, measured = struct.unpack(
            "<BI", bytes(b.dev.ctrl_transfer(dm.REQ_IN, dm.AUTOBAUD, 0, 0, 5))
        )
        if state in (2, 3):
            break
        time.sleep(0.25)
    check(
        state == 2 and abs(measured - 230400) < 230400 * 0.03,
        f"auto-baud state {state}, {measured} Bd",
    )
    check(dm.status_baud(b.dev) == 230400, f"bridge at {dm.status_baud(b.dev)} Bd")
    b.send("")  # ends the target's beacon
    time.sleep(0.3)
    s = b.seq()
    b.send("burst 20")
    lines = b.wait_log(s, lambda ls: sum("/20 " in x for x in ls) >= 20, 8)
    n = len(
        {
            x
            for x in lines
            if re.search(r"burst \d+/20 0123456789abcdefghijklmnopqrstuvwxyz$", x)
        }
    )
    check(n == 20, f"{n}/20 lines at 230400 Bd")
    return f"measured {measured} Bd, 20/20 lines"


def burst_ok(b: Bench, n: int) -> int:
    """Asks the console for n numbered lines; how many came back intact."""
    s = b.seq()
    b.send(f"burst {n}")
    lines = b.wait_log(s, lambda ls: sum(f"/{n} " in x for x in ls) >= n, 8)
    pat = rf"burst \d+/{n} 0123456789abcdefghijklmnopqrstuvwxyz$"
    return len({x for x in lines if re.search(pat, x)})


def t_fastbaud(b: Bench, a: argparse.Namespace) -> str:
    """The console's fast rates both ways (its crystal from 460800 Bd), and a Mate that restarts
    while the console runs at 921600 (its ROM log at 115200 on the line): the console answers."""
    b.console()
    try:
        for rate in (921600, 1000000):
            b.send(f"baud {rate}")
            time.sleep(0.3)
            b.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_BAUD, rate & 0xFFFF, rate >> 16)
            b.send("")  # ends the target's beacon
            time.sleep(0.3)
            n = burst_ok(b, 20)
            check(n == 20, f"{n}/20 lines at {rate} Bd")
        b.send("baud 921600")
        time.sleep(0.3)
        b.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_BAUD, 921600 & 0xFFFF, 921600 >> 16)
        b.send("")
        time.sleep(0.3)
        with contextlib.suppress(*dm.LINK_ERRORS):  # the crash test: the Mate restarts
            b.dev.ctrl_transfer(dm.REQ_IN, dm.COREDUMP, 2, 0xC0DE, 512)
        dm.usb.util.dispose_resources(b.dev)
        b.refind(reboot=True)
        b.dev.ctrl_transfer(dm.REQ_IN, dm.COREDUMP, 1, 0, 512)  # erase its dump
        b.uart(921600)
        time.sleep(0.3)
        b.send("")  # whatever the restart left in the console's line
        time.sleep(0.3)
        n = burst_ok(b, 5)
        check(n == 5, f"after the Mate's restart at 921600 Bd: {n}/5 lines")
    finally:
        with contextlib.suppress(*dm.LINK_ERRORS):
            b.send("baud 115200")
            time.sleep(0.3)
            b.uart(115200)
            b.send("")
    return "20/20 lines at 921600 and 1000000 Bd, 5/5 after a Mate restart at 921600"


def t_pins(b: Bench, a: argparse.Namespace) -> str:
    age, rows = dm.pins_fresh(b.dev)
    names = {r.get("pin") for r in rows}
    check(
        len(rows) >= 11 and {"D6", "D7"} <= names,
        f"{len(rows)} pins: {sorted(n for n in names if n)}",
    )
    return f"{len(rows)} pins, read {age} ms ago"


def sniff_counts(live: str) -> tuple[int, int]:
    m = re.search(r"(\d+) transactions(?:\s+(\d+) overruns)?", live)
    return (int(m[1]), int(m[2] or 0)) if m else (-1, -1)


def t_sniff(b: Bench, a: argparse.Namespace) -> str:
    b.exerciser()
    dm.port_info(b.dev, "i2c", role="sniff")
    time.sleep(3)
    n0, _ = sniff_counts(b.live())
    time.sleep(a.sniff)
    n1, o1 = sniff_counts(b.live())
    check(n1 - n0 > a.sniff * 30, f"{n1 - n0} transactions in {a.sniff} s")
    check(o1 == 0, f"{o1} sampler overruns")
    return f"{n1 - n0} transactions in {a.sniff} s, 0 overruns"


# kind, address (0 = default), values, the log has to show: regex (the sniffer's decoding)
SIM: list[tuple[str, int, dict[str, float], str]] = [
    (
        "ds3231",
        0,
        {"temp": 21.75},
        r"0x68 W 00 \| R .* DS3231: time -> "
        + time.strftime("%Y-%m-%d", time.gmtime()),
    ),
    ("aht20", 0, {"temp": 23.4, "rh": 57}, r"0x38 R 18 .* AHT20: -> 23\.4 C  57 %"),
    ("sht4x", 0, {"temp": -5.5, "rh": 33}, r"0x44 R .* SHT4x: -> -5\.5 C  33 %"),
    ("sht4x", 0x46, {"temp": 40.2, "rh": 10}, r"0x46 R .* SHT4x: -> 40\.2 C  10 %"),
    (
        "bmp280",
        0,
        {"temp": 18.2, "press": 995.4},
        r"0x77 W F7 \| R .* data -> 18\.2 C  995\.4 hPa",
    ),
    (
        "bme280",
        0x76,
        {"temp": 26.1, "press": 1001.2, "rh": 40},
        r"0x76 W F7 \| R .* data -> 26\.1 C  1001\.2 hPa",
    ),
    (
        "bmp388",
        0,
        {"temp": 3.3, "press": 1020},
        r"0x77 W 00 \| R 50 .* chip id -> BMP388",
    ),
    ("bmp388", 0x76, {}, r"0x76 W 00 \| R 50 .* chip id -> BMP388"),
    (
        "ina226",
        0,
        {"volts": 12.6, "current": 0.25, "shunt": 0.1},
        r"0x40 W 02 \| R .* bus -> 12\.600 V",
    ),
    (
        "ina226",
        0x4F,
        {"volts": 3.3, "current": -0.04, "shunt": 0.1},
        r"0x4F W 01 \| R .* shunt -> -4\.0000 mV",
    ),
    (
        "max17048",
        0,
        {"volts": 3.85, "soc": 72.5},
        r"0x36 W 02 \| R .* VCELL -> 3\.850 V",
    ),
    ("pcf8574", 0x21, {"inputs": 0xF5}, r"0x21 W 00 \| R 00 00"),
    ("pcf8574", 0x3F, {}, r"0x3F W 00 \| R 00 00"),
]


def expect_decode(b: Bench, pattern: str, timeout: float = 9.0) -> str:
    s = b.seq()
    lines = b.wait_log(s, lambda ls: any(re.search(pattern, x) for x in ls), timeout)
    hit = next((x for x in lines if re.search(pattern, x)), "")
    check(
        bool(hit), f"not in the log: /{pattern}/ (last: {lines[-1] if lines else '-'})"
    )
    return hit


def t_simulator(b: Bench, a: argparse.Namespace) -> str:
    b.exerciser()
    bad = []
    for kind, addr, values, pattern in SIM:
        b.emulate(kind, addr, **values)
        try:
            expect_decode(b, pattern)
        except Fail as e:
            bad.append(f"{kind}@{addr:#x}: {e}")
    check(not bad, "; ".join(bad))
    live = b.live()
    check(
        "read past the answer" not in live,
        live.splitlines()[1] if "\n" in live else live,
    )
    return f"{len(SIM)} devices / addresses decoded"


def t_probe(b: Bench, a: argparse.Namespace) -> str:
    b.exerciser()  # on its own too (--only probe), not only after the simulator part
    b.emulate("bmp280", 0, temp=12.3, press=1000)
    expect_decode(b, r"data -> 12\.3 C  1000\.0 hPa")
    t0 = time.monotonic()
    info = dm.board_info(b.dev, probe=True)
    time.sleep(0.5)
    for _ in range(40):
        info = dm.board_info(b.dev)
        if info.get("state") == "done":
            break
        time.sleep(0.5)
    check(
        info.get("state") == "done" and "nRF52840" in info.get("chip", ""),
        f"probe: {info.get('state')}",
    )
    expect_decode(b, r"data -> 12\.3 C  1000\.0 hPa")
    return f"probe {info.get('probe_ms')} ms ({time.monotonic() - t0:.1f} s), still decoding"


def t_la(b: Bench, a: argparse.Namespace) -> str:
    if (
        sniff_counts(b.live())[0] < 0
    ):  # not in an I2C mode: no exerciser traffic to trigger on
        b.exerciser()
        dm.port_info(b.dev, "i2c", role="sniff")
    st = dm.la_status(b.dev, "start", 50)
    for _ in range(60):
        st = dm.la_status(b.dev)
        if st["state"] == "done":
            break
        time.sleep(0.25)
    check(st["state"] == "done", f"capture {st['state']}")
    samples = dm.la_samples(dm.la_read(b.dev, st["len"]))
    dec = dm.la_i2c(samples, st["rate"], 0)
    check(any("0x" in t for _, t in dec), f"{len(dec)} decoded I2C items")
    return f"{len(samples)} samples, {len(dec)} I2C transactions decoded"


def t_xiao_master(b: Bench, a: argparse.Namespace) -> str:
    """The Mate's I2C master on the XIAO port against the console's slave (`i2cs`, 0x42)."""
    b.console()
    b.send("i2cs")
    time.sleep(0.3)
    dm.port_info(b.dev, "i2c", role="master")
    check(
        dm.port_info(b.dev)["role"] == "sniff",
        "arriving in I2C on XIAO did not start as the sniffer",
    )

    def run(*argv: str) -> str:
        r = subprocess.run(
            DMCTL + ["i2c", *argv, "--xiao"],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
        return r.stdout.strip()

    scan = run("scan")
    check("0x42" in scan, f"scan: {scan!r}")
    check(run("read", "0x42", "0x00", "1") == "ok: a5", "id register")
    check(run("write", "0x42", "0x10", "0x5a", "0xc3") == "ok", "write")
    back = run("read", "0x42", "0x0f", "3")
    check(back == "ok: 00 5a c3", f"read back across 0x0F/0x10: {back!r}")
    check(dm.port_info(b.dev)["role"] == "master", "not the master")
    return "slave 0x42 found, id read, 2 bytes written and read back"


def t_crossed(b: Bench, a: argparse.Namespace) -> str:
    b.exerciser(crossed=True)
    b.emulate("bmp280", 0, temp=-12.0, press=1030)
    hit = expect_decode(b, r"data -> -12\.0 C  1030\.0 hPa", 20)
    check("SCL = D7" in b.live() or "SCL = D6" not in b.live(), "line roles")
    return hit.split("=")[-1].strip()


def t_io(b: Bench, a: argparse.Namespace) -> str:
    dm.port_info(b.dev, "io", "levels")
    time.sleep(2.5)
    live = b.live()
    check("D6" in live and "D7" in live, f"IO live: {live!r}")
    on = dm.pullups(b.dev, True)
    off = dm.pullups(b.dev, False)
    check(on and not off, f"pull-ups on → {on}, off → {off}")
    return live.replace("\n", " · ").strip(" ·")


def t_stream(b: Bench, a: argparse.Namespace) -> str:
    r = subprocess.run(
        DMCTL + ["stream", "--duration", "5"],
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    out = (r.stdout + r.stderr).strip()
    m = re.search(r"total: (\d+) frames, (\d+) samples, (\d+) frames lost", out)
    b.refind()
    if not m:
        raise Fail(out.splitlines()[-1] if out else "no output")
    check(int(m[3]) == 0 and int(m[2]) > 15000, m[0])
    return f"{m[1]} frames, {m[2]} samples, 0 lost"


def t_screen(b: Bench, a: argparse.Namespace) -> str:
    w, h, raw = dm.read_screen(b.dev)
    check(
        w >= 280 and h >= 230 and len(raw) == w * h * 2,
        f"screenshot {w}x{h}, {len(raw)} B",
    )
    for ev in ("cw", "ccw"):
        b.dev.ctrl_transfer(dm.REQ_OUT, dm.INPUT, dm.EVENTS[ev], 0)
        time.sleep(0.3)
    w2, h2, _ = dm.read_screen(b.dev)
    check((w2, h2) == (w, h), "screenshot after the wheel")
    return f"{w}x{h}"


DISP_COLORS = [  # the test picture's bars (tools/xiao-console/dispenc.h)
    (255, 0, 0),
    (0, 255, 0),
    (0, 0, 255),
    (255, 255, 0),
    (0, 255, 255),
    (255, 0, 255),
    (255, 255, 255),
    (255, 128, 0),
]


def disp_picture(
    w: int, h: int, raw: bytes
) -> tuple[list[tuple[int, int, int]], int, int, int]:
    """The display view's picture in a screenshot: (the 8 bar colours, the counter's value, the
    picture's width, height). The picture is the non-black area (it is scaled to fit, letterboxed)."""
    px = [raw[2 * i] | raw[2 * i + 1] << 8 for i in range(w * h)]

    def rgb(c: int) -> tuple[int, int, int]:
        return (
            (c >> 11 & 31) * 255 // 31,
            (c >> 5 & 63) * 255 // 63,
            (c & 31) * 255 // 31,
        )

    rows = [sum(1 for x in range(w) if px[y * w + x]) for y in range(h)]
    cols = [sum(1 for y in range(h) if px[y * w + x]) for x in range(w)]
    ys = [y for y, n in enumerate(rows) if n * 2 >= max(rows)]
    xs = [x for x, n in enumerate(cols) if n * 2 >= max(cols)]
    check(bool(max(rows)) and len(xs) > 100, "no picture on the display (all black)")
    x0, x1, y0, y1 = xs[0], xs[-1], ys[0], ys[-1]
    pw, ph = x1 - x0 + 1, y1 - y0 + 1
    bars = [
        rgb(px[(y0 + ph * 2 // 5) * w + x0 + (k * 2 + 1) * pw // 16]) for k in range(8)
    ]
    y = y0 + ph * 11 // 12  # the counter row: 16 cells, the MSB first, white = 1
    value = 0
    for c in range(16):
        value = value << 1 | (
            1 if sum(rgb(px[y * w + x0 + (c * 2 + 1) * pw // 32])) > 450 else 0
        )
    return bars, value, pw, ph


def t_display(b: Bench, a: argparse.Namespace) -> str:
    b.console()
    b.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_VIEW, dm.VIEWS["display"], 0xFFFF)
    try:
        time.sleep(0.5)
        b.send("disp 10")
        time.sleep(1.2)
        disp_picture(*dm.read_screen(b.dev))  # mid-run: a picture is up
        # the display view keeps the bytes out of the scrollback (frames, not text): the console's
        # "disp done" never reaches the log, so watch the picture's frame counter for the last one
        end = time.monotonic() + 15
        while True:
            bars, value, pw, ph = disp_picture(*dm.read_screen(b.dev))
            if value == 9 or time.monotonic() > end:
                break
            time.sleep(0.5)
    finally:
        b.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_VIEW, dm.VIEWS["u"], 0xFFFF)
    for k, (got, want) in enumerate(zip(bars, DISP_COLORS, strict=True)):
        check(
            all(abs(g - w) <= 60 for g, w in zip(got, want, strict=True)),
            f"bar {k}: {got}, expected about {want}",
        )
    check(value == 9, f"the frame counter reads {value}, the last frame is 9")
    check(abs(pw / ph - 4 / 3) < 0.1, f"the picture is {pw}x{ph}, not 4:3")
    return f"8 bars in order, last frame {value}, picture {pw}x{ph} px"


def t_web(b: Bench, a: argparse.Namespace) -> str:
    srv = dm.make_web_server(lambda: dm.find(b.serial), "127.0.0.1", 0)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{srv.server_address[1]}"
    try:
        with urllib.request.urlopen(base + "/api/status", timeout=10) as r:
            s = json.load(r)
        check(
            s["ina"]
            and s["port"]["mode"] in dm.PORT_MODES
            and "bmp280" in s["emu_kinds"],
            "status",
        )
        req = urllib.request.Request(
            base
            + "/api/set?mode=i2c&role=device&explicit=1&emu=sht4x&at=0x45&temp=30&rh=20",
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=10) as r:
            check(r.status == 200, "set")
        with urllib.request.urlopen(base + "/api/status", timeout=10) as r:
            s = json.load(r)
        check(
            (s["port"]["emu"], s["port"]["emu_at"]) == ("sht4x", 0x45),
            f"emulated {s['port'].get('emu')}",
        )
        with urllib.request.urlopen(base + "/api/update", timeout=40) as r:
            u = json.load(r)
        check(u["current"] == b.version(), f"update info {u}")
        return f"status, set, update: latest {u['latest'] or '?'} {u['error']}".strip()
    finally:
        srv.shutdown()
        srv.server_close()


def t_ota(b: Bench, a: argparse.Namespace) -> str:
    img = Path(a.image).read_bytes()
    _project, version = dm.image_info(img)
    times = []
    for _ in range(2):
        t0 = time.monotonic()
        dm.ota_send(lambda fn: fn(b.dev), img)
        b.refind(40, reboot=True)
        times.append(time.monotonic() - t0)
        check(b.version() == version, f"runs {b.version()}, not {version}")
    bad = bytearray(img)
    bad[len(bad) // 2] ^= 0xFF
    try:
        dm.ota_send(lambda fn: fn(b.dev), bytes(bad))
        raise Fail("a corrupted image was accepted")
    except dm.UpdateError as e:
        check("not a valid image" in str(e), str(e))
    check(b.version() == version, "after the refused image")
    merged = b"\xe9" + b"\x00" * 0x200  # a bootloader-like header: no app description
    try:
        dm.image_info(merged)
        raise Fail("a non-app image passed")
    except dm.UpdateError:
        pass
    return f"{version} twice ({times[0]:.0f} s, {times[1]:.0f} s incl. reboot), corrupted refused"


def t_coredump(b: Bench, a: argparse.Namespace) -> str:
    r = subprocess.run(
        DMCTL + ["coredump", "--crash-test", "--erase"],
        capture_output=True,
        text=True,
        timeout=120,
        check=False,
    )
    out = r.stdout + r.stderr
    b.refind()
    check("crash test (dmctl coredump --crash-test)" in out, out[-300:])
    # the Rust firmware keeps a compact crash record (the reason, no backtrace)
    rust = "crash in task 'rust'" in out
    check(rust or "coredump_task" in out, "the backtrace did not reach coredump_task")
    check(
        "erased" in out and dm.coredump_info(b.dev).get("state") == "none", "not erased"
    )
    size = re.search(r"core dump: ok, (\d+) B", out)
    what = "crash record" if rust else "dump, backtrace decoded"
    return f"crash test: {size[1] if size else '?'} B {what}, erased"


def rom_reset(b: Bench) -> None:
    """The Mate into the ROM and out with a watchdog reset (a real reset: the bootloader decides)."""
    mac = (b.dev.serial_number or "").upper()
    port = Path("/dev/serial/by-id") / (
        "usb-Espressif_USB_JTAG_serial_debug_unit_"
        + ":".join(mac[i : i + 2] for i in range(0, 12, 2))
        + "-if00"
    )
    with contextlib.suppress(*dm.LINK_ERRORS):
        b.dev.ctrl_transfer(dm.REQ_OUT, dm.BOOTLOADER, 0, 0)
    for _ in range(40):
        if port.exists():
            break
        time.sleep(0.25)
    check(port.exists(), f"{port.name} did not appear")
    subprocess.run(
        [
            "uv",
            "run",
            "-q",
            "--with",
            "esptool",
            "python",
            "-m",
            "esptool",
            "--chip",
            "esp32s3",
            "-p",
            str(port),
            "--before",
            "no-reset",
            "--after",
            "watchdog-reset",
            "read-mac",
        ],
        capture_output=True,
        timeout=60,
        check=False,
    )
    b.refind(40)


def t_rollback(b: Bench, a: argparse.Namespace) -> str:
    before = b.version()
    old = a.rollback_img
    _p, old_version = dm.image_info(old)
    dm.ota_send(lambda fn: fn(b.dev), old)
    b.refind(40, reboot=True)
    check(
        b.version() == old_version, f"runs {b.version()} after installing {old_version}"
    )
    rom_reset(b)
    check(
        b.version() == before,
        f"after a reset it runs {b.version()}, not {before} again",
    )
    return f"{old_version} (does not confirm itself) → reset → back to {before}"


def t_soak(b: Bench, a: argparse.Namespace) -> str:
    b.exerciser()
    b.emulate("bme280", 0x76, temp=20.5, press=990.0, rh=55)
    expect_decode(b, r"data -> 20\.5 C  990\.0 hPa")
    up0 = struct.unpack(
        dm.STATUS_FMT, bytes(b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_STATUS, 0, 0, 64))
    )[-1]
    heap_min, rate_min, n = 1 << 30, 1 << 30, 0
    end = time.monotonic() + a.soak * 60
    while time.monotonic() < end:
        up = struct.unpack(
            dm.STATUS_FMT,
            bytes(b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_STATUS, 0, 0, 64)),
        )[-1]
        check(up >= up0, f"the Mate restarted (uptime {up0} → {up} ms)")
        heap = struct.unpack(
            "<IIII", bytes(b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_HEAP, 0, 0, 16))
        )
        rate = struct.unpack_from(
            "<I", bytes(b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_SAMPLER, 0, 0, 64))
        )[0]
        heap_min, rate_min = min(heap_min, heap[2]), min(rate_min, rate)
        _n, ovf = sniff_counts(b.live())
        check(ovf == 0, f"{ovf} sampler overruns")
        dm.port_live(b.dev)
        n += 1
        time.sleep(10)
    expect_decode(b, r"data -> 20\.5 C  990\.0 hPa")
    check(rate_min > 3000, f"power sampler down to {rate_min} S/s")
    check(heap_min > 20000, f"internal heap minimum {heap_min} B")
    return f"{a.soak} min: no restart, sampler ≥ {rate_min} S/s, internal heap min {heap_min} B, still decoding"


PARTS: list[tuple[str, Callable[[Bench, argparse.Namespace], str]]] = [
    ("identify", t_identify),
    ("uart", t_uart),
    ("autobaud", t_autobaud),
    ("fastbaud", t_fastbaud),
    ("pins", t_pins),
    ("sniff", t_sniff),
    ("simulator", t_simulator),
    ("probe", t_probe),
    ("la", t_la),
    ("crossed", t_crossed),
    ("xiao-master", t_xiao_master),
    ("io", t_io),
    ("stream", t_stream),
    ("screen", t_screen),
    ("display", t_display),
    ("web", t_web),
    ("ota", t_ota),
    ("coredump", t_coredump),
    ("rollback", t_rollback),
    ("soak", t_soak),
]


def main() -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument("--serial", help="USB serial number (MAC) of the Mate")
    ap.add_argument(
        "--only", help="comma-separated parts to run (default: all that apply)"
    )
    ap.add_argument(
        "--image",
        default=str(ROOT / "build/debug-mate-fw.bin"),
        help="ota: the app image",
    )
    ap.add_argument(
        "--rollback", help="rollback: an older release .zip / app .bin (before v0.3.0)"
    )
    ap.add_argument("--soak", type=float, default=0, help="soak: minutes (0 = skip)")
    ap.add_argument("--sniff", type=int, default=60, help="sniff: seconds")
    ap.add_argument(
        "--flash-console",
        nargs="?",
        const="build",
        metavar="build|release|TAG",
        help="install tools/xiao-console first: built from this tree (default), the latest "
        "release's, or a release's by tag (run.sh --release); identify checks its version",
    )
    a = ap.parse_args()

    # the Mate for this run: under the caller's lease (DMCTL_LOCK) or one of its own
    serial = dm.lock_serial(a)
    lock = dm.lock_path(serial)
    token = os.environ.get("DMCTL_LOCK")
    mine = token is not None and (dm.lock_state(lock) or {}).get("token") == token
    try:
        token = dm.lock_take(lock, "bench_test.py", None, token, os.getpid())
    except dm.LockHeld as e:
        print(dm.lock_held_message(e.args[0]), file=sys.stderr)
        return dm.LOCK_EXIT
    os.environ["DMCTL_LOCK"] = token  # the dmctl / run.sh it starts
    global SERIAL
    SERIAL = a.serial or ""
    try:
        with dm.lock_heartbeat(
            lock, token, (dm.lock_state(lock) or {}).get("ttl_min", dm.LOCK_TTL_MIN)
        ):
            return run_parts(a)  # a soak outlasts the lease: kept alive while it runs
    finally:
        if not mine:
            dm.lock_release(lock, token)


def rollback_image(path: str) -> bytes:
    """The --rollback app image; refuses a release from v0.3.0 on: it confirms itself after an
    update, so a reset keeps it and the rollback part would fail only after the whole run."""
    data = Path(path).read_bytes()
    img = dm.app_from_zip(data) if path.endswith(".zip") else data
    _p, version = dm.image_info(img)
    m = re.match(r"v(\d+)\.(\d+)", version)
    if not m or (int(m[1]), int(m[2])) >= (0, 3):
        raise ValueError(
            f"--rollback {path} is {version}: it must be a release before v0.3.0"
        )
    return img


def run_parts(a: argparse.Namespace) -> int:
    if a.rollback:
        try:
            a.rollback_img = rollback_image(a.rollback)
        except (ValueError, dm.UpdateError) as e:
            print(f"ERROR: {e}", file=sys.stderr)
            return 100
    want = os.environ.get("TARGET_DEVICEID", "")
    tid = target_id()
    if not tid or tid != want:
        print(
            f"ERROR: the target's FICR DEVICEID is '{tid}'; set TARGET_DEVICEID=\"{tid}\" for a board that may be reset / overwritten",
            file=sys.stderr,
        )
        return 100
    a.console_version = ""
    if a.flash_console:
        run_sh = [str(ROOT / "tools/xiao-console/run.sh")]
        if a.flash_console == "build":
            a.console_version = subprocess.run(
                ["git", "-C", str(ROOT), "describe", "--tags", "--always", "--dirty"],
                capture_output=True, text=True, check=True,
            ).stdout.strip()  # fmt: skip
        else:
            tag = "" if a.flash_console == "release" else a.flash_console
            a.console_version = tag or dm.latest_release()["tag"]
            run_sh += ["--release", a.console_version]
        subprocess.run(run_sh, check=True)

    b = Bench(a.serial)
    port0 = dm.port_info(b.dev)
    only = set(a.only.split(",")) if a.only else None
    skip = {"rollback": not a.rollback, "soak": not a.soak}
    results = []
    for name, fn in PARTS:
        if (only and name not in only) or (not only and skip.get(name)):
            continue
        t0 = time.monotonic()
        try:
            detail, ok = fn(b, a), True
        except Fail as e:
            detail, ok = str(e), False
        except Exception as e:  # noqa: BLE001 — a crashed part is a failed part
            detail, ok = f"{type(e).__name__}: {e}", False
            with contextlib.suppress(Fail):
                b.refind(20)
        results.append(ok)
        print(
            f"{'PASS' if ok else 'FAIL'}  {name:<10} {time.monotonic() - t0:6.1f} s  {detail}",
            flush=True,
        )
    with contextlib.suppress(*dm.LINK_ERRORS):
        dm.port_info(b.dev, port0["mode"], port0["io"], port0["role"])
        b.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_TARGET, int(port0["port"] == "grove"), 0)
    fails = results.count(False)
    print(f"{len(results) - fails}/{len(results)} passed")
    return fails


if __name__ == "__main__":
    sys.exit(main())
