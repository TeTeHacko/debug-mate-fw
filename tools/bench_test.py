#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyusb==1.3.1", "pyserial==3.5"]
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
  uart           console banner after a reset (its crystal on: `clock xtal`), 40 numbered lines
                 without a loss
  uartrx         the other direction: 200 CRC-checked lines through the Mate at 115200 and at
                 921600 Bd (the console's crystal), counted by the console (`rxtest`): all ok, no
                 UART errors
  uartecho       300 interactive echoes of 74-byte commands over CDC at 115200 and 1000000 Bd
  autobaud       the target switches to 230400 Bd (crystal on): `baud auto` measures it, 20 lines
                 at it; a failure prints the console's receive diagnostics (`rxstat`, read over SWD)
  fastbaud       20 lines at 921600 and 1000000 Bd (the console's default clock), 5 after the Mate
                 restarted at 921600
  pins           the nRF52840 pin state over SWD
  sniff          the target as an I2C bus exerciser: a minute of sniffing, no overruns
  simulator      every emulated device (and other addresses) read by the exerciser; the
                 sniffer must decode the values that were set
  probe          an SWD probe while the device is emulated; the next reads still decode
  la             a logic-analyzer capture triggered on an I2C START, decoded
  crossed        the exerciser with SDA / SCL swapped: the sniffer and the device follow
  xiao-master    the Mate's I2C master on the XIAO port against the console as a slave (i2cs)
  i2cfast        the exerciser at 400 kHz with reads of 1, 2, 7, 16, 32 bytes: the emulated device
                 decodes them, the sniffer keeps up for 15 s; the Mate's master reads 1-32 bytes of
                 a known pattern from a slave that stretches SCL
  freq           the console's `pwm` on D6 / D7: the Mate's IO levels measure 1 kHz and 100 kHz
                 (0.1 %), the logic analyzer the period and the quarter-period phase of `both`
  io             IO levels and the XIAO port's pull-ups
  stream         5 s of the sample stream: no frame lost; CDC DTR falling stops it
  screen         screenshot, a remote wheel turn and back
  display        the console's `disp 10` (the Mate display protocol, tools/xiao-console/dispenc.h) with
                 the Mate in its display view: the screenshot shows the 8 colour bars in order, then
                 the last frame's counter (9); the view goes back to Power
  display5m      (opt-in: --only display5m, with a XIAO ESP32-S3 running tools/display-sender in the
                 socket instead of the nRF52840: no TARGET_DEVICEID, no SWD) the display protocol at
                 5 Mbaud through the Mate's open CDC port: 60 s bursty (rate 350000), 60 s continuous;
                 after the first third no lost frame, <= 2 decode errors, >= 95 % of the sender's B/s,
                 no UART RX FIFO overflow where the firmware reports it (a DIAG reply over 8 bytes);
                 leaves sender and Mate at 921600 Bd (then "hello": a whole frame at once)
  web            dmctl web: /api/status, /api/update, setting the emulated device
  ota            the build (build/debug-mate-fw.bin) over USB twice; a corrupted image and a
                 merged one refused, the Mate still runs
  bootarea       the boot area update (dmctl update --bootloader, docs/design/bootloader-ota.md): flash
                 0x0–0x8FFF saved over the ROM first (and put back if the part fails); the same
                 bootloader refused as "already installed", an alternate valid one (generation + 1)
                 installed and back; the partition table B → A → B with the C settings (NVS) kept and
                 `dmctl coredump` telling the layout; a commit cut short (the firmware's cut_at test hook
                 resets the chip after the first erase / in the middle / before the last write, for both
                 targets): the Mate comes back as the app or as the ROM's port, never as nothing, and
                 `dmctl update --bootloader` finishes it without hands; the rescue hook: an erased table →
                 the ROM download mode within seconds, steady (no boot loop), then restored
  coredump       a crash on purpose: the dump's reason and backtrace (symbolized), then erased
  rollback       (--rollback OLD.zip, a release before the USB update) installed over USB, the
                 Mate reset through the ROM: it goes back (tools/romreset.py)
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
import traceback
import urllib.request
from collections.abc import Callable
from pathlib import Path
from typing import Any

import serial

ROOT = Path(__file__).resolve().parent.parent
_spec = importlib.util.spec_from_file_location("dmctl", ROOT / "tools/dmctl.py")
assert _spec and _spec.loader
dm = importlib.util.module_from_spec(_spec)
sys.modules.setdefault("dmctl", dm)
_spec.loader.exec_module(dm)

DMCTL = [str(ROOT / "tools/dmctl.py")]


class Fail(Exception):
    """A failed check; `extra` = context lines the report prints under it."""

    def __init__(self, msg: str, extra: list[str] | None = None) -> None:
        super().__init__(msg)
        self.extra = extra or []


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


RXSTAT_ADDR = 0x2003E000  # tools/xiao-console/link.ld, section .rxstat
RXSTAT_MAGIC = 0x52585354


def parse_rxstat(text: str) -> dict[str, Any] | None:
    """The console's receive diagnostics from OpenOCD's `mdw 0x2003E000 200` (layout: the header of
    tools/xiao-console/console.c): counters and the last bytes oldest first as
    (index, byte, ERRORSRC, read time us, arrival time us); None = no valid struct."""
    words: list[int] = []
    for line in text.splitlines():
        m = re.match(r"\s*0x[0-9a-f]+:((?:\s+[0-9a-f]{8})+)\s*$", line)
        if m:
            words += [int(w, 16) for w in m[1].split()]
    if len(words) < 8 + 3 * 64 or words[0] != RXSTAT_MAGIC:
        return None
    total = words[2]
    n = min(total, 64)
    ring = []
    for idx in range(total - n, total):
        t_read, t_arrive, tail = words[8 + 3 * (idx % 64) : 11 + 3 * (idx % 64)]
        ring.append((idx, tail & 0xFF, tail >> 8 & 0xFF, t_read, t_arrive))
    return {
        "total": total,
        "ovr": words[3],
        "par": words[4],
        "frm": words[5],
        "brk": words[6],
        "ring": ring,
    }


def format_rxstat(st: dict[str, Any], last: int = 24) -> list[str]:
    """Report lines: the counters, then the last bytes (index, byte, errors, read - arrival in us)."""
    head = (
        f"console rxstat: {st['total']} bytes received, ovr={st['ovr']} par={st['par']} "
        f"frm={st['frm']} brk={st['brk']}; last {min(last, len(st['ring']))} bytes "
        "(index byte ERRORSRC read-arrival us):"
    )
    out = [head]
    for idx, byte, err, t_read, t_arrive in st["ring"][-last:]:
        ch = chr(byte) if 32 <= byte < 127 else "."
        out.append(
            f"  {idx:5d} {byte:02x} {ch} err={err:x} {(t_read - t_arrive) & 0xFFFFFFFF} us"
        )
    return out


def console_rxstat() -> dict[str, Any] | None:
    """The console's receive diagnostics, read over SWD without touching its UART."""
    return parse_rxstat(openocd(f"mdw {RXSTAT_ADDR:#x} {8 + 3 * 64}"))


def rxstat_context() -> list[str]:
    """For a failed part's report: the console's rxstat lines, or why there are none."""
    try:
        st = console_rxstat()
    except Exception as e:  # noqa: BLE001 — diagnostics must not hide the failure
        return [f"console rxstat: not readable ({type(e).__name__}: {e})"]
    return format_rxstat(st) if st else ["console rxstat: no valid struct over SWD"]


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

    def xtal(self) -> None:
        """The console's crystal for its UART (`clock xtal`): the baud rates are exact."""
        s = self.seq()
        self.send("clock xtal")
        lines = self.wait_log(s, lambda ls: any("clock: xtal" in x for x in ls), 5)
        check(
            any("clock: xtal" in x for x in lines),
            "the console did not take `clock xtal`",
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

    def log_tail(self, n: int = 20) -> list[str]:
        """The Mate's last n log lines (oldest first), for a failed part's report."""
        out = []
        with contextlib.suppress(*dm.LINK_ERRORS):
            for back in range(n):
                line = dm.log_line(self.dev, back)
                if not line:
                    break
                out.append(line[3])
        return out[::-1]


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
    # The console just installed must identify itself with its version.
    if a.console_version:
        impl = "xiao-console"
        if a.flash_console == "build" and os.environ.get("CONSOLE_IMPL") == "rust":
            impl = "xiao-console-rs"
        check(fw == f"{impl} {a.console_version}", f"target firmware: {fw!r}")
    return f"{b.version()}, target {info.get('chip')}, {fw or 'firmware ?'}"


def t_uart(b: Bench, a: argparse.Namespace) -> str:
    b.console()
    b.xtal()
    s = b.seq()
    b.send("burst 40")
    lines = b.wait_log(
        s,
        lambda ls: len({x for x in ls if "burst " in x and "/40 " in x}) >= 40,
        10,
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
    b.xtal()  # the reference must be exact
    try:
        return autobaud_steps(b)
    except Fail as e:  # where did the bytes go: the console's own view of its receiver
        raise Fail(str(e), e.extra + rxstat_context()) from e


def autobaud_steps(b: Bench) -> str:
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
    lines = b.wait_log(s, lambda ls: len({x for x in ls if "/20 " in x}) >= 20, 8)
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
    pat = rf"burst \d+/{n} 0123456789abcdefghijklmnopqrstuvwxyz$"
    # distinct intact lines: a scan that races with the arriving ones (each LOG request is a round
    # trip) reads some twice and misses others, so counting repeats ended the wait too early
    lines = b.wait_log(s, lambda ls: len({x for x in ls if re.search(pat, x)}) >= n, 8)
    return len({x for x in lines if re.search(pat, x)})


def rxtest_line(i: int, n: int) -> str:
    """One line of the console's `rxtest`: text, then the CRC-8 (polynomial 0x07) of it in hex."""
    text = f"rx {i}/{n} 0123456789abcdefghijklmnopqrstuvwxyz"
    crc = 0
    for byte in text.encode():
        crc ^= byte
        for _ in range(8):
            crc = (crc << 1 ^ 0x07 if crc & 0x80 else crc << 1) & 0xFF
    return f"{text} {crc:02x}"


def parse_rxtest(lines: list[str]) -> dict[str, int] | None:
    """The console's "rxtest: ok/n lines, bad, lost, errors ovr= frm=" verdict in the log."""
    for x in lines:
        m = re.search(
            r"rxtest: (\d+)/(\d+) lines, (\d+) bad, (\d+) lost, errors ovr=(\d+) frm=(\d+)"
            r"(?: par/brk=(\d+))?",
            x,
        )
        if m:
            keys = ("ok", "n", "bad", "lost", "ovr", "frm", "other")
            return {k: int(v or 0) for k, v in zip(keys, m.groups(), strict=True)}
    return None


def rxtest_run(b: Bench, n: int, rate: int) -> str:
    """n lines through the Mate to the console, which counts them; Fail with its verdict."""
    s = b.seq()
    b.send(f"rxtest {n}")
    lines = b.wait_log(s, lambda ls: any("rxtest: ready" in x for x in ls), 5)
    check(
        any("rxtest: ready" in x for x in lines), "the console did not start `rxtest`"
    )
    s = b.seq()
    dm.uart_send(
        b.dev, "".join(rxtest_line(i, n) + "\n" for i in range(1, n + 1)).encode()
    )
    lines = b.wait_log(s, lambda ls: parse_rxtest(ls) is not None, 15)
    r = parse_rxtest(lines)
    check(r is not None, "no `rxtest:` verdict from the console")
    assert r
    bad = f"{r['ok']}/{n} ok, {r['bad']} bad, {r['lost']} lost, ovr={r['ovr']} frm={r['frm']} other={r['other']}"
    if r["ok"] != n or r["bad"] or r["lost"] or r["ovr"] or r["frm"] or r["other"]:
        raise Fail(f"at {rate} Bd: {bad}", rxstat_context())
    return f"{rate} Bd: {n}/{n} ok"


def t_uartrx(b: Bench, a: argparse.Namespace) -> str:
    """The Mate -> target direction: the console counts what arrives (and its UART errors)."""
    b.console()
    b.xtal()
    done = []
    try:
        for rate in (115200, 921600):
            if rate != 115200:
                b.send(f"baud {rate}")
                time.sleep(0.3)
                b.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_BAUD, rate & 0xFFFF, rate >> 16)
                b.send("")  # ends the target's beacon
                time.sleep(0.3)
            done.append(rxtest_run(b, 200, rate))
    finally:
        with contextlib.suppress(*dm.LINK_ERRORS):
            b.send("baud 115200")
            time.sleep(0.3)
            b.uart(115200)
            b.send("")
    return ", ".join(done) + ", no UART errors"


def t_fastbaud(b: Bench, a: argparse.Namespace) -> str:
    """The console's fast rates both ways (on its default clock, the internal oscillator: the rates
    have to work without the crystal too), and a Mate that restarts while the console runs at 921600
    (its ROM log at 115200 on the line): the console answers."""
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


def check_uart_echo(cdc: serial.Serial, count: int) -> None:
    prompt = b"xiao> "
    for i in range(count):
        payload = f"{i:04d}0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyzabc".encode()
        command = b"echo " + payload
        # One write lets the Mate send the entire command at line rate.
        check(cdc.write(command + b"\r") == len(command) + 1, "short CDC write")
        expected = command + b"\r\n" + payload + b"\r\n" + prompt
        reply = cdc.read_until(prompt, len(expected) + 1)
        check(
            reply == expected,
            f"{cdc.baudrate} Bd, echo {i + 1}/{count}: expected {expected!r}, got {reply!r}",
        )


def t_uartecho(b: Bench, a: argparse.Namespace) -> str:
    """Keep RX working at line rate while the console sends the interactive echo."""
    mate_serial = b.dev.serial_number
    ports = list(
        Path("/dev/serial/by-id").glob(f"usb-*_XIAO_Debug_Mate*_{mate_serial}-if00")
    )
    check(len(ports) == 1, f"need one CDC path for Mate {mate_serial}, found {ports}")
    b.console()
    try:
        for rate in (115200, 1000000):
            if rate != 115200:
                b.send(f"baud {rate}")
                time.sleep(0.3)
                b.uart(rate)
                b.send("")  # ends the target's beacon before CDC opens
                time.sleep(0.3)
            with serial.Serial(
                str(ports[0]), rate, timeout=1, write_timeout=1, exclusive=True
            ) as cdc:
                check_uart_echo(cdc, 300)
    except Fail as e:
        raise Fail(str(e), rxstat_context()) from e
    finally:
        b.console()
    return "300/300 exact 74-byte echo commands at 115200 and 1000000 Bd"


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


def sniff_margin(live: str) -> str:
    """The Rust sampler's margin (the reader's backlog peak and pauses since boot, from the live
    text's "N transactions" line), for the result lines; empty for firmware that does not report
    it."""
    m = re.search(r"\d+ transactions.*?  (backlog peak [^\n]*)", live)
    return f", {m[1]}" if m else ""


def check_sniff_margin(live: str) -> None:
    """The reader never had more than half of the ring's limit waiting: an overrun-free run that
    came within a few buffers of one is a coin toss on the next build (Rust only)."""
    m = re.search(r"backlog peak (\d+)/(\d+) buffers", live)
    if m:
        check(
            int(m[1]) * 2 <= int(m[2]),
            f"the sampler's reader fell {m[1]} of {m[2]} buffers behind{sniff_margin(live)}",
        )


def t_sniff(b: Bench, a: argparse.Namespace) -> str:
    b.exerciser()
    dm.port_info(b.dev, "i2c", role="sniff")
    time.sleep(3)
    n0, _ = sniff_counts(b.live())
    time.sleep(a.sniff)
    live = b.live()
    n1, o1 = sniff_counts(live)
    check(n1 - n0 > a.sniff * 30, f"{n1 - n0} transactions in {a.sniff} s")
    check(o1 == 0, f"{o1} sampler overruns")
    check_sniff_margin(live)
    return f"{n1 - n0} transactions in {a.sniff} s, 0 overruns{sniff_margin(live)}"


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


def dmctl_i2c(*argv: str) -> str:
    """`dmctl i2c … --xiao` (the Mate's master on the XIAO port): its output."""
    r = subprocess.run(
        DMCTL + ["i2c", *argv, "--xiao"],
        capture_output=True,
        text=True,
        timeout=30,
        check=False,
    )
    return r.stdout.strip()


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

    run = dmctl_i2c
    scan = run("scan")
    check("0x42" in scan, f"scan: {scan!r}")
    check(run("read", "0x42", "0x00", "1") == "ok: a5", "id register")
    check(run("write", "0x42", "0x10", "0x5a", "0xc3") == "ok", "write")
    back = run("read", "0x42", "0x0f", "3")
    check(back == "ok: 00 5a c3", f"read back across 0x0F/0x10: {back!r}")
    check(dm.port_info(b.dev)["role"] == "master", "not the master")
    return "slave 0x42 found, id read, 2 bytes written and read back"


def sniff_read_lengths(lines: list[str], addr: int, reg: int = 0) -> set[int]:
    """The byte counts of the reads "0xAA W RR | R b0 b1 …" of one register in the log. A long read's
    line is cut at the sniffer's line cap, so the decoder's "(N bytes)" annotation is the count when
    there is one, else the bytes printed."""
    out = set()
    for i, x in enumerate(lines):
        m = re.search(rf"0x{addr:02X} W {reg:02X} \| R ((?:[0-9A-F]{{2}} ?)+)", x)
        if m:
            # a line longer than a log slot continues in the next one(s): the annotation is there
            tail = x
            for y in lines[i + 1 : i + 3]:
                if re.match(r"0x[0-9A-F]{2} ", y):
                    break
                tail += y
            ann = re.search(r"\((\d+) bytes\)", tail)
            out.add(int(ann[1]) if ann else len(m[1].split()))
    return out


def lengths_seen(want: set[int], seen: set[int]) -> set[int]:
    """The wanted read lengths found in `seen`; the decoder counts a 32-byte read as 31, so for the
    longest ones one byte less is accepted."""
    return {w for w in want if w in seen or (w >= 24 and w - 1 in seen)}


def slave_pattern(n: int) -> str:
    """What `dmctl i2c read 0x42 0x80 N` prints for the console slave's pattern (00 01 02 …)."""
    return "ok: " + " ".join(f"{i:02x}" for i in range(n))


def t_i2cfast(b: Bench, a: argparse.Namespace) -> str:
    """400 kHz: reads of 1-32 bytes decoded by the emulated device, a 15 s sniff without overruns,
    then the Mate's master against a slave that stretches SCL and answers a known pattern."""
    b.console()
    b.send("i2c 400 long")
    time.sleep(0.3)
    b.emulate("bmp280", 0, temp=18.2, press=995.4)
    want = {1, 2, 7, 16, 32}
    seen: set[int] = set()
    end, lines = time.monotonic() + 25, []
    while time.monotonic() < end and lengths_seen(want, seen) != want:
        lines = b.log_after(b.seq() - 400)
        seen = sniff_read_lengths(lines, 0x77)
        time.sleep(1)
    check(
        lengths_seen(want, seen) == want,
        f"reads of {sorted(want - lengths_seen(want, seen))} bytes not decoded (seen {sorted(seen)})",
    )
    expect_decode(b, r"data -> 18\.2 C  995\.4 hPa", 12)
    dm.port_info(b.dev, "i2c", role="sniff")
    time.sleep(3)
    n0, _ = sniff_counts(b.live())
    time.sleep(15)
    live = b.live()
    n1, o1 = sniff_counts(live)
    check(n1 - n0 > 15 * 30, f"{n1 - n0} transactions in 15 s at 400 kHz")
    check(o1 == 0, f"{o1} sampler overruns at 400 kHz{sniff_margin(live)}")
    check_sniff_margin(live)
    # the Mate's master (100 kHz) against the console's slave: a pattern, with SCL stretched
    for stretch in (500, 2000):
        b.console()
        b.send(f"i2cs stretch {stretch}")
        time.sleep(0.3)
        dm.port_info(b.dev, "i2c", role="master")
        for n in (1, 7, 32):
            got = dmctl_i2c("read", "0x42", "0x80", str(n))
            check(
                got == slave_pattern(n),
                f"{n} bytes with SCL stretched {stretch} us: {got!r}",
            )
    return f"{len(seen)} read lengths decoded at 400 kHz, {n1 - n0} transactions sniffed{sniff_margin(live)}, stretched reads of 1-32 B ok"


def io_freq(live: str, pin: str) -> float | None:
    """The frequency the Mate's IO levels view shows for a pin ("D6  H  1.000 kHz  1234 edges")."""
    m = re.search(rf"{pin}\s+[HL]\s+([\d.]+) ([kMm]?)Hz", live)
    return float(m[1]) * {"k": 1e3, "M": 1e6, "m": 1e-3, "": 1.0}[m[2]] if m else None


def edge_phase(
    samples: list[int], ref: int = 0, other: int = 1
) -> tuple[float, float] | None:
    """Rising edges of two lanes of a logic-analyzer capture (bit numbers in the 2-bit samples): the
    mean period of `ref` and the mean delay from its rising edge to the next rising edge of `other`,
    both in samples; None = fewer than 3 edges."""

    def rises(bit: int) -> list[int]:
        return [
            i
            for i in range(1, len(samples))
            if samples[i] >> bit & 1 and not samples[i - 1] >> bit & 1
        ]

    ra, rb = rises(ref), rises(other)
    if len(ra) < 3 or not rb:
        return None
    delays = []
    for t in ra[:-1]:
        nxt = next((x for x in rb if x > t), None)
        if nxt is not None:
            delays.append(nxt - t)
    if not delays:
        return None
    return (ra[-1] - ra[0]) / (len(ra) - 1), sum(delays) / len(delays)


def pwm_start(b: Bench, cmd: str, seconds: int) -> float:
    """`pwm …` on the console (UART mode); returns when it ends. The Mate's port is left to the caller."""
    b.uart()
    s = b.seq()
    b.send(cmd)
    lines = b.wait_log(s, lambda ls: any(x.startswith("pwm:") for x in ls), 5)
    check(any(x.startswith("pwm:") for x in lines), f"the console did not take `{cmd}`")
    return time.monotonic() + seconds


def pwm_wait(b: Bench, end: float) -> None:
    """Until the console's pwm is over and its UART is back (the Mate on UART again): `info` answers."""
    time.sleep(max(0.0, end - time.monotonic()) + 1.0)
    b.uart()
    time.sleep(0.3)
    s = b.seq()
    b.send("info")
    lines = b.wait_log(s, lambda ls: any("UART on D6/D7" in x for x in ls), 5)
    check(
        any("UART on D6/D7" in x for x in lines),
        "the console's UART did not come back after pwm",
    )


def t_freq(b: Bench, a: argparse.Namespace) -> str:
    """`pwm` on D6 / D7 from the console's crystal against the Mate's measurements."""
    b.console()
    got = []
    end = pwm_start(b, "pwm 1000 50 d6 7", 7)
    dm.port_info(b.dev, "io", "levels")
    time.sleep(3)
    f = io_freq(b.live(), "D6")
    pwm_wait(b, end)
    check(f is not None and abs(f - 1000) <= 1.0, f"D6 at 1 kHz measured {f} Hz")
    got.append(f"1 kHz: {f:.0f} Hz")
    end = pwm_start(b, "pwm 100000 50 both 9", 9)
    dm.port_info(b.dev, "io", "levels")
    time.sleep(3)
    live = b.live()
    f6, f7 = io_freq(live, "D6"), io_freq(live, "D7")
    st = dm.la_status(b.dev, "edge", 30)
    for _ in range(40):
        if st["state"] == "done":
            break
        time.sleep(0.25)
        st = dm.la_status(b.dev)
    check(st["state"] == "done", f"logic analyzer capture {st['state']}")
    samples = dm.la_samples(dm.la_read(b.dev, st["len"]))
    pwm_wait(b, end)
    check(f6 is not None and abs(f6 - 100000) <= 100, f"D6 at 100 kHz measured {f6} Hz")
    check(f7 is not None and abs(f7 - 100000) <= 100, f"D7 at 100 kHz measured {f7} Hz")
    ph = edge_phase(samples)
    check(ph is not None, "no edges in the logic-analyzer capture")
    assert ph
    period, delay = ph
    want = st["rate"] / 100000
    check(abs(period - want) <= 0.5, f"period {period:.2f} samples, expected {want:g}")
    check(
        abs(delay - want / 4) <= 1.0,
        f"D7 {delay:.2f} samples after D6, expected {want / 4:g}",
    )
    got.append(
        f"100 kHz: D6 {f6:.0f}, D7 {f7:.0f} Hz, period {period:.2f}, D7 {delay:.2f} samples late"
    )
    return "; ".join(got)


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


def check_stream_dtr(b: Bench) -> None:
    """Leave a bulk frame pending, drop CDC DTR, and verify that the sampler stops producing."""
    dd = dm.dmdisplay_module()
    dev = dm.find(b.serial)

    def counters() -> tuple[int, int]:
        data = bytes(dev.ctrl_transfer(dm.REQ_IN, dm.GET_SAMPLER, 0, 0, 64))
        st = dm.parse_sampler(data)
        return int(st["stream_frames"]), int(st["stream_dropped"])

    try:
        status = bytes(dev.ctrl_transfer(dm.REQ_IN, dm.GET_STATUS, 0, 0, 64))
        baud = int(dm.parse_status(status)["baud"])
        with dd.open_port(dd.mate_port(dev.serial_number), baud) as cdc:
            cdc.dtr = True
            dev.ctrl_transfer(dm.REQ_IN, dm.STREAM, 1, 0, 1)
            dev.read(dm.EP_STREAM_IN, dm.FRAME, timeout=1000)
            time.sleep(
                0.1
            )  # a frame armed on bulk IN and further frames queued behind it
            cdc.dtr = False
            before = counters()
            time.sleep(0.4)  # longer than the queue's capacity at the sample rate
            after = counters()
            check(
                before == after,
                f"stream counters advanced after DTR fell: {before} → {after}",
            )
    finally:
        with contextlib.suppress(*dm.LINK_ERRORS):
            dev.ctrl_transfer(dm.REQ_IN, dm.STREAM, 0, 0, 1)
        dm.usb.util.dispose_resources(dev)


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
    check_stream_dtr(b)
    return f"{m[1]} frames, {m[2]} samples, 0 lost, CDC DTR stopped the stream"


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


D5M_RATES = (350000, 0)  # the sender's byte cap: bursty, then continuous (0 = none)
D5M_BAUD = 5_000_000
D5M_WORDS = (
    "UART RXFIFO overflows",
    "UART framing errors",
    "UART parity errors",
    "UART glitches",
)


def d5m_capture(
    read: Callable[[], bytes],
    seconds: float,
    clock: Callable[[], float] = time.monotonic,
    sleep: Callable[[float], None] = time.sleep,
) -> list[tuple[float, bytes]]:
    """Raw bytes with their arrival times, as fast as they come: nothing is decoded here (a Python
    decoder in the read loop stalls the reader and the port's buffer overflows)."""
    chunks: list[tuple[float, bytes]] = []
    t0 = clock()
    while clock() - t0 < seconds:
        data = read()
        if data:
            chunks.append((clock() - t0, data))
        else:
            sleep(0.0005)
    return chunks


def d5m_evaluate(chunks: list[tuple[float, bytes]], seconds: float) -> dict[str, Any]:
    """Decode a capture without its first third of the bytes (the startup): lost frames (gaps in the
    FRAME counter), decode errors, the received byte rate and the sender's reported one."""
    dd = dm.dmdisplay_module()
    total = sum(len(c) for _, c in chunks)
    cut = total // 3
    seen, t_cut, kept = 0, 0.0, []
    for t, c in chunks:
        if seen >= cut:
            kept.append(c)
        else:
            t_cut = t
        seen += len(c)
    dec = dd.Decoder()
    frames, lost, last, texts = 0, 0, -1, []
    for kind, p in dec.feed(b"".join(kept)):
        if kind is None:
            if t := dd.clean(p):
                texts.append(t)
        elif kind == dd.T_FRAME and len(p) >= 2:
            n = struct.unpack_from("<H", p)[0]
            if last >= 0:
                lost += (n - last - 1) & 0xFFFF
            last = n
            frames += 1
    sent = [int(m[1]) for t in texts if (m := re.search(r"(\d+) B/s out", t))]
    return {
        "frames": frames,
        "lost": lost,
        "errors": dec.errors,
        "rx": (total - cut) / max(seconds - t_cut, 1e-9),
        "sender": sum(sent) / len(sent) if sent else 0.0,
    }


def d5m_stats_rate(raw: bytes) -> int | None:
    """The cap in the last sender stats line of a raw capture (", rate R")."""
    found = re.findall(rb"sender: [^\r\n]*, rate (\d+)", raw)
    return int(found[-1]) if found else None


def d5m_set_rate(ser: Any, dd: Any, rate: int, tries: int = 3) -> None:
    """ "rate N" to the sender, confirmed by its next stats line (a command can be lost, e.g. sent
    while the Mate still switches its UART); the input is empty afterwards, for the window."""
    for _ in range(tries):
        ser.write(dd.command(f"rate {rate}"))
        ser.flush()
        time.sleep(0.5)
        ser.reset_input_buffer()
        got, end = b"", time.monotonic() + 2.5
        while time.monotonic() < end and d5m_stats_rate(got) is None:
            got += ser.read(ser.in_waiting or 1)
            time.sleep(0.01)
        if d5m_stats_rate(got) == rate:
            ser.reset_input_buffer()
            return
    raise Fail(f"the sender did not take 'rate {rate}' in {tries} tries")


def d5m_problems(r: dict[str, Any], diag: dict[str, int], cap: int = 0) -> list[str]:
    """What fails a window's criteria (empty = pass); diag = the Mate's counter deltas, cap = the
    sender's byte cap in the window (0 = none): its reported rate must be near it."""
    bad = []
    if cap and r["sender"] and abs(r["sender"] - cap) > 0.1 * cap:
        bad.append(f"the sender sent {r['sender']:.0f} B/s, not about {cap}")
    if not r["frames"]:
        bad.append("no frame decoded")
    if r["lost"]:
        bad.append(f"{r['lost']} frames lost")
    if r["errors"] > 2:
        bad.append(f"{r['errors']} decode errors")
    if not r["sender"]:
        bad.append("no sender stats line")
    elif r["rx"] < 0.95 * r["sender"]:
        bad.append(f"{r['rx'] / r['sender'] * 100:.0f} % of the sender's byte rate")
    if diag.get("UART RXFIFO overflows", 0) > 0:
        bad.append(f"{diag['UART RXFIFO overflows']} UART RX FIFO overflows")
    return bad


def d5m_no_swd(info: dict[str, str]) -> bool:
    """The probe finished and no SWD target answered (the sender itself is told by its stats line)."""
    return info.get("state") == "done" and info.get("swd") == "0"


def d5m_diag(dev: Any) -> dict[str, int]:
    """The Mate's loss counters (DIAG: the words after the "RXD1" magic) — empty when the firmware
    has none (the C firmware's reply is 8 bytes)."""
    raw = bytes(dev.ctrl_transfer(dm.REQ_IN, dm.DIAG, 0, 0, 1024))
    words = struct.unpack_from(f"<{len(raw) // 4}I", raw)
    if len(raw) <= 8 or 0x5258_4431 not in words[11:]:
        return {}
    return dict(zip(D5M_WORDS, words[words.index(0x5258_4431, 11) + 1 :], strict=False))


def d5m_sync(ser: Any, dd: Any) -> None:
    """The sender at 921600 Bd and the port with it. It may be at another rate after an earlier run
    (there is no reset line to the XIAO's EN here), so ask for 921600 at the likely ones."""

    def answers() -> bool:
        ser.reset_input_buffer()
        got = b""
        end = time.monotonic() + 2.5
        while time.monotonic() < end and b", 921600 Bd" not in got:
            got += ser.read(ser.in_waiting or 1)
            time.sleep(0.01)
        return b"sender: " in got and b", 921600 Bd" in got

    for baud in (921600, D5M_BAUD, 1000000, 2000000, 3000000, 4000000):
        dd.set_baud(ser, baud)
        if baud != 921600:
            ser.write(dd.command("baud 921600"))
            ser.flush()
            time.sleep(0.3)
            dd.set_baud(ser, 921600)
        if answers():
            return
    raise Fail(
        "no display-sender stats line at 921600 Bd (a XIAO ESP32-S3 running it?)"
    )


def d5m_restore(ser: Any, dd: Any, dev: Any) -> None:
    """Leave the sender and the Mate on the same rate, 921600 (the sender's boot rate; the Mate
    follows the sender, not its previous rate): the sender is told "baud 921600" at the rate it
    runs at, the port and the Mate's UART follow, then "hello" brings its mode and a whole frame
    so a display view shows a picture at once (in rows mode it sends only changes)."""
    for cmd in ("rate 0", "mode rows", "baud 921600"):
        ser.write(dd.command(cmd))
    ser.flush()
    time.sleep(0.3)
    dd.set_baud(ser, 921600)
    with contextlib.suppress(*dm.LINK_ERRORS):
        dev.ctrl_transfer(dm.REQ_OUT, dm.SET_BAUD, 921600 & 0xFFFF, 921600 >> 16)
    time.sleep(0.5)
    ser.write(dd.command("hello"))
    ser.flush()


def t_display5m(b: Bench, a: argparse.Namespace) -> str:
    dm.board_info(b.dev, probe=True)
    time.sleep(0.5)
    info: dict[str, str] = {}
    for _ in range(30):
        info = dm.board_info(b.dev)
        if info.get("state") == "done":
            break
        time.sleep(0.5)
    # no "present" check: the sender is powered from its own USB, the Mate sees no current
    check(
        d5m_no_swd(info),
        f"an SWD target answers in the socket, not the display-sender: {info}",
    )
    dd = dm.dmdisplay_module()
    b.uart(921600)
    try:
        ser = dd.open_port(dd.mate_port(b.serial), 921600)
    except SystemExit as e:
        raise Fail(str(e)) from e
    seconds = getattr(a, "d5m_seconds", 60.0)
    lines, problems = [], []
    try:
        d5m_sync(ser, dd)
        ser.write(dd.command("rate 0"))
        ser.write(dd.command("mode count"))
        ser.write(
            dd.command(f"baud {D5M_BAUD}")
        )  # confirmed at the old rate, then switched
        ser.flush()
        time.sleep(0.3)
        dd.set_baud(ser, D5M_BAUD)  # the Mate's UART follows the port, a moment later
        time.sleep(0.5)
        for rate in D5M_RATES:
            d5m_set_rate(ser, dd, rate)
            d0 = d5m_diag(b.dev)
            chunks = d5m_capture(lambda: ser.read(ser.in_waiting or 1), seconds)
            d1 = d5m_diag(b.dev)
            r = d5m_evaluate(chunks, seconds)
            diag = {k: d1[k] - d0.get(k, 0) for k in d1}
            lines.append(
                f"rate {rate}: {r['rx'] / 1024:.0f} KiB/s of {r['sender'] / 1024:.0f} sent, "
                f"{r['frames']} frames, {r['lost']} lost, {r['errors']} errors"
                + (f", mate {diag}" if diag else ", no mate counters")
            )
            problems += [f"rate {rate}: {x}" for x in d5m_problems(r, diag, rate)]
    finally:
        with contextlib.suppress(Exception):
            d5m_restore(ser, dd, b.dev)
        ser.close()
    check(not problems, "; ".join(problems) + " | " + " | ".join(lines))
    return " | ".join(lines)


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
            # what the Web UI page sends: its own origin and the X-Dmctl header
            headers={"Origin": base, "X-Dmctl": "1"},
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


# ── the boot area (bootloader at 0x0, partition table at 0x8000) ──────────


def rom_port(b: Bench) -> Path:
    return dm.rom_port_of((b.dev.serial_number or b.serial or "").upper())


def enter_rom(b: Bench) -> Path:
    """The Mate (running its app) into the ROM download mode: its port."""
    port = rom_port(b)
    with contextlib.suppress(*dm.LINK_ERRORS):
        b.dev.ctrl_transfer(dm.REQ_OUT, dm.BOOTLOADER, 0, 0)
    check(dm.wait_path(port, 30.0), f"{port.name} did not appear")
    time.sleep(1.0)
    return port


def rom_tool(port: Path, *argv: str) -> str:
    """tools/bootarea_rom.py against the ROM's port (it resets the chip when it is done)."""
    r = subprocess.run(
        [str(ROOT / "tools/bootarea_rom.py"), str(port), *argv],
        capture_output=True,
        text=True,
        timeout=300,
        check=False,
    )
    check(
        r.returncode == 0,
        f"bootarea_rom {' '.join(argv)}: {(r.stdout + r.stderr)[-300:]}",
    )
    return r.stdout


def save_area(b: Bench) -> Path:
    """Flash 0x0–0x8FFF over the ROM, before anything is written (the Mate back to its app after)."""
    path = dm.boot_backup_path((b.dev.serial_number or "mate").upper())
    port = enter_rom(b)
    rom_tool(port, "--backup", str(path))
    b.refind(45)
    check(
        path.exists() and path.stat().st_size == 0x9000,
        "the saved area is not 0x9000 bytes",
    )
    return path


def restore_area(b: Bench, saved: Path) -> None:
    """The saved 0x0–0x8FFF put back over the ROM (what was in flash before the part)."""
    area = saved.read_bytes()
    n = dm.ba.bl_measure(area[: dm.ba.BL_MAX])
    tmp = saved.with_suffix(".restore")
    tmp.mkdir(exist_ok=True)
    args = ["--force"]
    if n:
        (tmp / "bootloader.bin").write_bytes(area[:n])
        args += ["--bootloader", str(tmp / "bootloader.bin")]
    err, _t = dm.ba.table_parse(area[0x8000:0x9000])
    if err == "OK":
        (tmp / "table.bin").write_bytes(area[0x8000 : 0xC00 + 0x8000])
        args += ["--table", str(tmp / "table.bin")]
    port = rom_port(b)
    if not port.exists():
        if b.dev is not None:
            with contextlib.suppress(*dm.LINK_ERRORS):
                b.dev.ctrl_transfer(dm.REQ_OUT, dm.BOOTLOADER, 0, 0)
        dm.wait_path(port, 30.0)
        time.sleep(1.0)
    rom_tool(port, *args, "--need-storage")
    b.refind(60)


def boot_send(b: Bench, data: bytes, target: int, cut_at: int = 0) -> None:
    dm.ota_send(lambda fn: fn(b.dev), data, target=target, cut_at=cut_at)


def boot_now(b: Bench) -> dict:
    info = dm.boot_info(b.dev)
    check(info is not None, "the firmware does not report its boot area")
    assert info
    return info


def boot_reboot(b: Bench) -> None:
    b.refind(45, reboot=True)


def first_state(b: Bench, timeout: float = 45.0) -> str:
    """After a cut commit: "app" (the Mate runs) or "rom" (its ROM download mode port), whichever shows
    up first; "" = nothing on USB. Polls fast: a boot-looping ROM re-enumerates every ~3 s."""
    serial = (b.dev.serial_number or b.serial or "").upper()
    port = dm.rom_port_of(serial)
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        with contextlib.suppress(*dm.LINK_ERRORS):
            if dm.find_all(serial):
                return "app"
        if port.exists():
            return "rom"
        time.sleep(0.1)
    return ""


def cut_cycle(
    b: Bench, target: int, new: bytes, only: str, cut: int, label: str
) -> str:
    """One interrupted commit: the chip is reset at cut point `cut`, then `dmctl update --bootloader`
    must finish it without hands. Returns what the Mate showed first."""
    serial = (b.dev.serial_number or "").upper()
    try:
        boot_send(b, new, target, cut_at=cut)
    except (dm.UpdateError, *dm.LINK_ERRORS):
        pass  # the chip reset under the status poll
    state = first_state(b)
    check(state != "", f"{label}: nothing on USB after the cut")
    src = Path(dm.boot_backup_path(serial)).with_suffix(".src.bin")
    src.write_bytes(new)
    r = subprocess.run(
        DMCTL
        + [
            "--serial",
            serial,
            "update",
            "--bootloader",
            "--only",
            only,
            "--force",
            str(src),
        ],
        capture_output=True,
        text=True,
        timeout=300,
        check=False,
    )
    check(
        r.returncode == 0,
        f"{label}: dmctl update --bootloader: {(r.stdout + r.stderr)[-300:]}",
    )
    b.refind(60)
    return state


def t_bootarea(b: Bench, a: argparse.Namespace) -> str:
    ba = dm.ba
    bl = Path(a.boot_bootloader).read_bytes()
    table = Path(a.boot_table).read_bytes()
    err, bi = ba.bl_check(bl, bl[2], bl[3], 0)
    check(err == "OK", f"the build's bootloader does not pass the checks: {err}")
    terr, tb = ba.table_parse(table)
    check(terr == "OK", f"the build's table does not pass the checks: {terr}")
    tab_a = ba.pack_table(ba.LAYOUT_A)[:0xC00]
    version = b.version()
    rust = dm.mate_is_rust(version)
    saved = save_area(b)
    ok = False
    notes: list[str] = []
    try:
        info = boot_now(b)
        if (
            info["generation"] < ba.MIN_GENERATION
            or info["sha256"] != bi.sha256.hex()
            or info["table_md5"] != tb.md5
        ):
            # the table steps need generation 2 at 0x0 (the rescue hook): the build's boot area over the ROM
            notes.append(
                f"installed the build's boot area over the ROM (was: {dm.boot_text(info)})"
            )
            port = enter_rom(b)
            rom_tool(
                port,
                "--force",
                "--need-storage",
                "--bootloader",
                a.boot_bootloader,
                "--table",
                a.boot_table,
            )
            b.refind(60)
            info = boot_now(b)
        check(
            info["sha256"] == bi.sha256.hex() and info["table_md5"] == tb.md5,
            f"info differs from the build: {dm.boot_text(info)}",
        )

        # 2. the bootloader: the same image is "already installed", an alternate valid one goes in and back
        try:
            boot_send(b, bl, dm.OTA_BOOTLOADER)
            raise Fail("the installed bootloader was written again")
        except dm.OtaError as e:
            check(e.code == dm.OTA_E_SAME, f"same bootloader: {e}")
        check(
            boot_now(b)["sha256"] == bi.sha256.hex(), "the bootloader changed on E_SAME"
        )
        alt = ba.patch_bootloader(bl, bi.generation + 1)
        boot_send(b, alt, dm.OTA_BOOTLOADER)
        boot_reboot(b)
        info = boot_now(b)
        check(
            info["generation"] == bi.generation + 1,
            f"alternate bootloader: {dm.boot_text(info)}",
        )
        boot_send(b, bl, dm.OTA_BOOTLOADER)
        boot_reboot(b)
        check(
            boot_now(b)["sha256"] == bi.sha256.hex(), "back to the build's bootloader"
        )
        try:  # refused images
            bad = bytearray(bl)
            bad[100] ^= 0x10
            bad[200] ^= (
                0x10  # checksum stays, the SHA-256 does not (what the ROM would still boot)
            )
            boot_send(b, bytes(bad), dm.OTA_BOOTLOADER)
            raise Fail("a bootloader with a wrong SHA-256 was accepted")
        except dm.OtaError as e:
            check(
                e.code == dm.OTA_E_BADIMAGE and e.esp_err == ba.ERR["BL_SHA"],
                f"bad SHA: {e}",
            )
        try:
            boot_send(b, ba.patch_bootloader(bl, 1), dm.OTA_BOOTLOADER)
            raise Fail("a generation 1 bootloader was accepted")
        except dm.OtaError as e:
            check(e.code == dm.OTA_E_BADIMAGE, f"generation 1: {e}")

        # 3. the table B → A → B; the settings in NVS stay, the coredump partition comes and goes
        backlight = b.dev.ctrl_transfer(dm.REQ_IN, dm.BACKLIGHT, 0, 0, 1)[0]
        corner = bytes(b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_CORNER, 0, 0, 2))
        try:
            boot_send(b, table, dm.OTA_TABLE)
            raise Fail("the installed table was written again")
        except dm.OtaError as e:
            check(e.code == dm.OTA_E_SAME, f"same table: {e}")
        boot_send(b, tab_a, dm.OTA_TABLE)
        boot_reboot(b)
        info = boot_now(b)
        check(info["table"] == "A", f"table A: {dm.boot_text(info)}")
        if not rust:
            check(
                dm.coredump_info(b.dev).get("state") == "no-partition",
                "no coredump partition on A",
            )
            check(
                b.dev.ctrl_transfer(dm.REQ_IN, dm.BACKLIGHT, 0, 0, 1)[0] == backlight,
                "backlight changed",
            )
            check(
                bytes(b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_CORNER, 0, 0, 2)) == corner,
                "corner radius changed",
            )
        boot_send(b, table, dm.OTA_TABLE)
        boot_reboot(b)
        info = boot_now(b)
        check(info["table_md5"] == tb.md5, f"table B again: {dm.boot_text(info)}")
        if not rust:
            check(
                dm.coredump_info(b.dev).get("state") == "none",
                "coredump partition back, empty",
            )
            check(
                b.dev.ctrl_transfer(dm.REQ_IN, dm.BACKLIGHT, 0, 0, 1)[0] == backlight,
                "backlight changed",
            )
            check(
                bytes(b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_CORNER, 0, 0, 2)) == corner,
                "corner radius changed",
            )
        moved = ba.pack_table(
            [
                *ba.LAYOUT_B[:4],
                ba.Part(0, 0x11, 0x3C0000, 0x360000, 0, "ota_1"),
                *ba.LAYOUT_B[5:],
            ]
        )[:0xC00]
        try:
            boot_send(b, moved, dm.OTA_TABLE)
            raise Fail("a table that moves ota_1 was accepted")
        except dm.OtaError as e:
            check(
                e.code == dm.OTA_E_INCOMPAT and e.esp_err == ba.ERR["T_FIXED"],
                f"moved ota_1: {e}",
            )

        # 4. interrupted commits: bootloader and table, three cut points each
        shows: list[str] = []
        for cut, what in (
            (1, "after the first erase"),
            (2, "in the middle"),
            (3, "before the last write"),
        ):
            shows.append(
                cut_cycle(
                    b,
                    dm.OTA_BOOTLOADER,
                    alt,
                    "bootloader",
                    cut,
                    f"bootloader cut {cut} ({what})",
                )
            )
            check(
                boot_now(b)["generation"] == bi.generation + 1,
                f"bootloader cut {cut}: the new one is not installed",
            )
            boot_send(b, bl, dm.OTA_BOOTLOADER)
            boot_reboot(b)
        for cut, what in (
            (1, "after erasing the partitions"),
            (2, "after erasing 0x8000"),
            (3, "before the first entry"),
        ):
            shows.append(
                cut_cycle(
                    b, dm.OTA_TABLE, tab_a, "table", cut, f"table cut {cut} ({what})"
                )
            )
            check(
                boot_now(b)["table"] == "A",
                f"table cut {cut}: the new table is not installed",
            )
            boot_send(b, table, dm.OTA_TABLE)
            boot_reboot(b)
        check(boot_now(b)["table_md5"] == tb.md5, "table B after the cuts")

        # 5. the rescue hook: the table sector erased over the ROM → the ROM download mode, and it stays
        port = enter_rom(b)
        rom_tool(
            port, "--break-table"
        )  # erases 0x8000 and resets (the port closed first)
        t0 = time.monotonic()
        check(
            dm.wait_path(port, 10.0),
            "no ROM download mode after the table was erased: the rescue hook did not fire",
        )
        came = time.monotonic() - t0
        gone = 0
        end = time.monotonic() + 8
        while (
            time.monotonic() < end
        ):  # a boot loop would re-enumerate every few seconds
            gone += not port.exists()
            time.sleep(0.05)
        check(
            gone == 0,
            f"the ROM port vanished {gone} times in 8 s: a boot loop, not the rescue hook",
        )
        check(
            not dm.find_all(b.dev.serial_number),
            "the app is running with an erased table",
        )
        rom_tool(port, "--table", a.boot_table, "--need-storage")
        b.refind(60)
        check(
            boot_now(b)["table_md5"] == tb.md5, "table restored after the rescue test"
        )
        ok = True
    finally:
        if not ok:
            with contextlib.suppress(Exception):
                restore_area(b, saved)
    kinds = ", ".join(f"{x}" for x in shows)
    return (
        f"{version}: bootloader gen {bi.generation} ↔ {bi.generation + 1}, table B ↔ A, "
        f"6 cut commits repaired (first seen: {kinds}), rescue hook {came:.1f} s"
        + ("; " + "; ".join(notes) if notes else "")
    )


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
    # tools/romreset.py, not esptool's --after watchdog-reset: the reset comes after the port is
    # closed, so nothing is in flight through a USB 2.0 hub's transaction translator
    subprocess.run(
        [str(ROOT / "tools/romreset.py"), str(port)],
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
    up0 = dm.status_fields(
        bytes(b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_STATUS, 0, 0, 64))
    )[13]
    heap_min, rate_min, n, margin = 1 << 30, 1 << 30, 0, ""
    end = time.monotonic() + a.soak * 60
    while time.monotonic() < end:
        up = dm.status_fields(
            bytes(b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_STATUS, 0, 0, 64)),
        )[13]
        check(up >= up0, f"the Mate restarted (uptime {up0} → {up} ms)")
        heap = struct.unpack(
            "<IIII", bytes(b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_HEAP, 0, 0, 16))
        )
        rate = struct.unpack_from(
            "<I", bytes(b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_SAMPLER, 0, 0, 64))
        )[0]
        heap_min, rate_min = min(heap_min, heap[2]), min(rate_min, rate)
        live = b.live()
        ovf = sniff_counts(live)[1]
        margin = sniff_margin(live)
        check(ovf == 0, f"{ovf} sampler overruns{margin}")
        check_sniff_margin(live)
        dm.port_live(b.dev)
        n += 1
        time.sleep(10)
    expect_decode(b, r"data -> 20\.5 C  990\.0 hPa")
    check(rate_min > 3000, f"power sampler down to {rate_min} S/s")
    check(heap_min > 20000, f"internal heap minimum {heap_min} B")
    return f"{a.soak} min: no restart, sampler ≥ {rate_min} S/s, internal heap min {heap_min} B, still decoding{margin}"


PARTS: list[tuple[str, Callable[[Bench, argparse.Namespace], str]]] = [
    ("identify", t_identify),
    ("uart", t_uart),
    ("uartrx", t_uartrx),
    ("uartecho", t_uartecho),
    ("autobaud", t_autobaud),
    ("fastbaud", t_fastbaud),
    ("pins", t_pins),
    ("sniff", t_sniff),
    ("simulator", t_simulator),
    ("probe", t_probe),
    ("la", t_la),
    ("crossed", t_crossed),
    ("xiao-master", t_xiao_master),
    ("i2cfast", t_i2cfast),
    ("freq", t_freq),
    ("io", t_io),
    ("stream", t_stream),
    ("screen", t_screen),
    ("display", t_display),
    ("display5m", t_display5m),
    ("web", t_web),
    ("bootarea", t_bootarea),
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
    ap.add_argument(
        "--boot-bootloader",
        default=str(ROOT / "build/bootloader/bootloader.bin"),
        help="bootarea: the build's bootloader.bin",
    )
    ap.add_argument(
        "--boot-table",
        default=str(ROOT / "build/partition_table/partition-table.bin"),
        help="bootarea: the build's partition-table.bin",
    )
    ap.add_argument("--soak", type=float, default=0, help="soak: minutes (0 = skip)")
    ap.add_argument("--sniff", type=int, default=60, help="sniff: seconds")
    ap.add_argument(
        "--d5m-seconds", type=float, default=60, help="display5m: seconds per window"
    )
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
        # DMCTL_LOCK_WAIT=SECONDS: wait for another session's lease instead of refusing
        token = dm.lock_waiting(
            lock,
            lambda: dm.lock_take(lock, "bench_test.py", None, token, os.getpid()),
            dm.lock_wait_seconds(argparse.Namespace()),
        )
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
    only = set(a.only.split(",")) if a.only else None
    sender = only == {
        "display5m"
    }  # the display-sender, not an SWD target: no FICR guard
    if only and "display5m" in only and not sender:
        print(
            "ERROR: display5m needs a display-sender in the socket: run it alone (--only display5m)",
            file=sys.stderr,
        )
        return 100
    want = os.environ.get("TARGET_DEVICEID", "")
    tid = "" if sender else target_id()
    if not sender and (not tid or tid != want):
        print(
            f"ERROR: the target's FICR DEVICEID is '{tid}'; set TARGET_DEVICEID=\"{tid}\" for a board that may be reset / overwritten",
            file=sys.stderr,
        )
        return 100
    a.console_version = ""
    if a.flash_console and not sender:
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
    skip = {"rollback": not a.rollback, "soak": not a.soak, "display5m": True}
    results = []
    for name, fn in PARTS:
        if (only and name not in only) or (not only and skip.get(name)):
            continue
        t0 = time.monotonic()
        # a failed part's context: where it crashed, the Mate's log
        extra: list[str] = []
        try:
            detail, ok = fn(b, a), True
        except Fail as e:
            detail, ok = str(e), False
            extra = list(e.extra)
        except Exception as e:  # noqa: BLE001 — a crashed part is a failed part
            detail, ok = f"{type(e).__name__}: {e}", False
            extra = traceback.format_exc().rstrip().splitlines()[-9:-1]
            with contextlib.suppress(Fail):
                b.refind(20)
        if not ok:
            extra += ["the Mate's log:"] + [f"  {x}" for x in b.log_tail()]
        results.append(ok)
        print(
            f"{'PASS' if ok else 'FAIL'}  {name:<10} {time.monotonic() - t0:6.1f} s  {detail}",
            flush=True,
        )
        for x in extra:
            print(f"      | {x}", flush=True)
    with contextlib.suppress(*dm.LINK_ERRORS):
        dm.port_info(b.dev, port0["mode"], port0["io"], port0["role"])
        b.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_TARGET, int(port0["port"] == "grove"), 0)
    fails = results.count(False)
    print(f"{len(results) - fails}/{len(results)} passed")
    return fails


if __name__ == "__main__":
    sys.exit(main())
