#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyusb==1.3.1", "pyelftools==0.33", "pyserial==3.5"]
# ///
"""dmctl — remote control of the XIAO Debug Mate via USB vendor control requests.

Protocol: components/dm_core/include/dm_remote.h. Access via libusb without sudo is provided by
udev rule of OpenOCD (product "*CMSIS-DAP*" → uaccess).

    tools/dmctl.py status              # measurements, UART, version (default command)
    tools/dmctl.py status --watch 1    # repeatedly every 1 s
    tools/dmctl.py target grove|xiao
    tools/dmctl.py baud 115200         # or: baud auto (measure the target's rate, needs traffic)
    tools/dmctl.py press ccw click     # remote wheel / button (cw ccw click long)
    tools/dmctl.py screenshot [out.png] # the display as PNG (screen + corner mask)
    tools/dmctl.py comp raw|stock      # current without / with the stock compensation
    tools/dmctl.py log [-n 50] [--ts] [-f]   # UART scrollback from the Mate (timestamps as local time)
    tools/dmctl.py reset-stats
    tools/dmctl.py monitor             # the last ≤ 512 characters from the target
    tools/dmctl.py bootloader          # reboot into ROM download mode
    tools/dmctl.py pattern 40 [inset]  # calibration frame with a 40 px radius (0 = hide)
    tools/dmctl.py corner [40]         # corner mask radius (without a number prints the current one)
    tools/dmctl.py view graph [0-3]    # show a Power view (u|low|stats|graph [time base]), "board" or "menu"
    tools/dmctl.py stream              # raw sample stream (~5 kS/s): per-second summary
    tools/dmctl.py stream --csv out.csv --duration 60   # every sample to CSV
    tools/dmctl.py stream --plot --decimate 50 | …      # "current_mA,voltage_V" lines (SerialPlot, gnuplot)
    tools/dmctl.py plot --duration 10 [-o run.png] [--csv run.csv]   # record and render a PNG (tools/dmplot.py)
    tools/dmctl.py send "help" [--eol cr|lf|crlf|none]   # a line to the target UART (console)
    tools/dmctl.py board [--probe] [-v]   # the board in the XIAO socket: chip (SWD / UART) and firmware
    tools/dmctl.py port [uart|i2c|io] [--type levels|dht|ultrasonic|output]   # the bridge pins' mode
    tools/dmctl.py i2c scan            # Grove I2C: devices, identification, one reading each
    tools/dmctl.py i2c sniff           # log every transaction on the port's I2C bus (XIAO: the target's)
    tools/dmctl.py i2c device ds3231   # emulate a DS3231 (time from this PC), aht20 --temp 23 --rh 45,
                                       # sht4x, bmp280 --press 990, bme280, bmp388, ina226 --at 0x45
                                       # --volts 12 --current 0.3, max17048 --soc 50, pcf8574 --inputs 0xF0
    tools/dmctl.py i2c read 0x77 0x00 1 / i2c write 0x44 0xfd   # raw transactions (switch to I2C)
    tools/dmctl.py io [levels|dht|ultrasonic|output] [--set 0|1] [--watch]   # IO mode (pin 1 / pin 2)
    tools/dmctl.py la [--trigger now|edge|start] [--ms 50] [-o cap.vcd] [--i2c]   # logic analyzer, 2 pins
    tools/dmctl.py pins [--watch]      # XIAO nRF52840 pin state over SWD: owner, direction, pull, level
    tools/dmctl.py tui                 # full-screen terminal UI: power, graph, UART log + console
    tools/dmctl.py web [--port 8080]  # the Web UI on http://localhost:8080, served over USB
    tools/dmctl.py backlight [0|5-100] # display backlight in % (saved, steps of 5: 42 gives 40); prints what the Mate applied; 0 = off (not saved)
    tools/dmctl.py boot [menu|power|port|last]  # the page shown after a start (saved); no value = print
    tools/dmctl.py rotate [0|180]      # turn the display 180 degrees (saved); no value = print
    tools/dmctl.py wheel [normal|inverted]  # physical wheel direction on the Mate (saved); no value = print
    tools/dmctl.py timestamps [on|off]  # UART log timestamps on the Mate's screen (runtime); no value = print
    tools/dmctl.py fit [fill|inside]   # Mate display view fit (runtime); no value = print
    tools/dmctl.py view                # print the active Mate page/subview and runtime options
    tools/dmctl.py loopback [on|off]   # UART loopback self-test; no value = print the actual state
    tools/dmctl.py leds [on|off]       # all LEDs under the board / on the baud groups off or on (not saved)
    tools/dmctl.py update [--rust] [--check] [FILE.zip|FILE.bin]   # firmware update over USB
    tools/dmctl.py coredump [-o core.bin] [--elf F] [--erase]  # the last crash: backtrace (+ the dump)
    tools/dmctl.py --serial A1B2C3D4E5F6 status   # a specific unit when there are several
"""

from __future__ import annotations

import argparse
import bisect
import contextlib
import errno
import fcntl
import hashlib
import http.server
import importlib.util
import io as iolib
import json
import math
import os
import re
import secrets
import select
import shlex
import signal
import socket
import socketserver
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
import urllib.parse
import urllib.request
import zipfile
import zlib
from array import array
from collections.abc import Callable
from pathlib import Path
from typing import Any, TypeVar

import usb.core
import usb.util

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dmbootarea as ba  # the boot area checks, shared with bootarea_rom.py and the bench

# Espressif's VID with the PID allocated to this firmware; older builds used TinyUSB's default
# 0x4001 and are still found (to update them), always together with the "Debug Mate" product name.
VID, PID = 0x303A, 0x8440
PIDS = (PID, 0x4001)
REQ_OUT = 0x40  # vendor | device | host→device
REQ_IN = 0xC0  # vendor | device | device→host
(
    GET_STATUS,
    SET_TARGET,
    SET_BAUD,
    RESET_STATS,
    BOOTLOADER,
    GET_MONITOR,
    GET_VERSION,
    PATTERN,
    SET_CORNER,
    GET_CORNER,
    INA_READ,
    GET_SAMPLER,
    STREAM,
    SET_VIEW,
    _REMOVED_0F,  # 0x0F-0x11: WiFi / OTA requests, removed (kept on the wifi branch)
    _REMOVED_10,
    _REMOVED_11,
) = range(1, 18)
GET_HEAP, AUTOBAUD, GET_LOG, LOOPBACK, COMP = 0x13, 0x14, 0x15, 0x16, 0x17
SCREENSHOT, SCREEN_READ, INPUT, BACKLIGHT, CHART, STATS = (
    0x18,
    0x19,
    0x1A,
    0x1B,
    0x1C,
    0x1D,
)
DARK, DARK_QUERY, DARK_LEDS, DARK_BACKLIGHT = 0x2F, 0xFFFF, 1, 2
PREFS, PREFS_KEEP = (
    0x30,
    0xFF,
)  # screen saver minutes + back LEDs (wValue low / high byte), wake (wIndex bit 0), wheel (bits 1..2), timestamps (bits 4..5), fit (bits 6..7), rotation (bits 8..9), boot screen (bits 12..14)
GET_VIEW = (
    0x31  # IN 8 B: applied page/subview/param/flags, options and stored power view
)
# DM_REQ_CLIENT (OUT, no data): who talks to the Mate; wValue = kind, wIndex = hello version. The
# menu's PC status line shows the client's icon while a hello is younger than 6 s; the long-running
# clients repeat it every CLIENT_HEARTBEAT_S. Older firmware STALLs it (ignored, not repeated).
CLIENT = 0x32
CLIENT_NONE, CLIENT_ANDROID, CLIENT_DMCTL, CLIENT_WEB, CLIENT_TUI = range(5)
CLIENT_VERSION = 1
CLIENT_HEARTBEAT_S = 2.0
STATUS_FLAG_LOOPBACK = (
    1 << 4
)  # GET_STATUS flags: UART loopback on (valid with LOOPBACK_KNOWN)
STATUS_FLAG_LOOPBACK_KNOWN = (
    1 << 7
)  # GET_STATUS flags: the firmware reports loopback state
SAVER_MINUTES = (0, 1, 5, 10, 30)  # 0 = never
BOOT_SCREENS = ("menu", "power", "port", "last")  # DM_REQ_PREFS boot screen, 0..3
UART_TX, UART_TX_MAX, TARGET_INFO, PINS, PORT = 0x1E, 256, 0x1F, 0x20, 0x21
PORT_LIVE, I2C, I2C_RESULT, I2C_MAX, IO_OUT, DIAG, EMU = (
    0x22,
    0x23,
    0x24,
    32,
    0x25,
    0x26,
    0x27,
)
EMU_KINDS = (  # dm_emu_kind_t
    "ds3231",
    "aht20",
    "sht4x",
    "bmp280",
    "bme280",
    "bmp388",
    "ina226",
    "max17048",
    "pcf8574",
)
# What each emulated device measures, in the firmware's order (dm_emu_value_name):
# (option / query key, label, unit, lowest, highest).
_T, _RH = ("temp", "T", "°C", -40.0, 85.0), ("rh", "RH", "%", 0.0, 100.0)
_P = ("press", "p", "hPa", 300.0, 1100.0)
EMU_VALUES: dict[str, tuple[tuple[str, str, str, float, float], ...]] = {
    "ds3231": (_T,),
    "aht20": (_T, _RH),
    "sht4x": (("temp", "T", "°C", -40.0, 125.0), _RH),
    "bmp280": (_T, _P),
    "bme280": (_T, _P, _RH),
    "bmp388": (_T, ("press", "p", "hPa", 300.0, 1250.0)),
    "ina226": (
        ("volts", "bus", "V", 0.0, 40.95),
        ("current", "I", "A", -8.0, 8.0),
        ("shunt", "shunt", "Ω", 0.001, 100.0),
    ),
    "max17048": (
        ("volts", "cell", "V", 0.0, 5.12),
        ("soc", "SoC", "%", 0.0, 255.0),
        ("rate", "rate", "%/h", -6815.0, 6815.0),
    ),
    "pcf8574": (("inputs", "inputs", "", 0.0, 255.0),),
}
EMU_ADDRS: dict[str, tuple[int, ...]] = {  # the first one is the default
    "ds3231": (0x68,),
    "aht20": (0x38,),
    "sht4x": (0x44, 0x45, 0x46),
    "bmp280": (0x77, 0x76),
    "bme280": (0x77, 0x76),
    "bmp388": (0x77, 0x76),
    "ina226": tuple(range(0x40, 0x50)),
    "max17048": (0x36,),
    "pcf8574": tuple(range(0x20, 0x28)) + tuple(range(0x38, 0x40)),
}
LA, LA_READ, PULLUP = 0x28, 0x29, 0x2A
COREDUMP, COREDUMP_READ = 0x2D, 0x2E  # dm_coredump.h
OTA, OTA_EP, OTA_CHUNK = 0x2B, 0x04, 4096  # dm_ota.h: control + bulk OUT of interface 1
OTA_STATES = ("idle", "busy", "ready", "done", "error")
OTA_ERRORS = (
    "",
    "image too large for the app slot",
    "cannot start the update",
    "flash write failed",
    "not a valid image (corrupted or another chip)",
    "an image of another firmware",
    "cannot switch the boot partition",
    "data arrived when the Mate was not ready for it",
    "the same as what is installed (nothing was written)",
    "not acceptable as a bootloader",
    "a partition table the rules refuse",
    "the partition table update needs bootloader generation 2 or newer at 0x0: update the bootloader first",
    "the boot area does not verify after the retries (do not reset: run the update again, or --via-rom)",
)
OTA_E_SAME, OTA_E_BADIMAGE, OTA_E_INCOMPAT, OTA_E_NEEDBL, OTA_E_COMMIT = (
    8,
    9,
    10,
    11,
    12,
)
OTA_BOOTLOADER, OTA_TABLE = 1, 2  # dm_ota_target_t: the boot area targets
BOOT_INFO_FMT = (
    "<IB3x32s32sI16s"  # DM_REQ_OTA wValue 5: dm_bootarea.h DM_BA_INFO_SIZE (92 B)
)
BOOT_CUT_KEY = 0xC0DE  # wIndex that enables the cut_at test hook
# Where releases are published: the public repo (the primary), then its GitHub mirror.
RELEASE_APIS = (
    "https://git.rfa.cz/api/v1/repos/tth-pub/debug-mate-fw/releases/",
    "https://api.github.com/repos/TeTeHacko/debug-mate-fw/releases/",
)
PROJECT = "debug-mate-fw"
SCREEN_TIMEOUT_MS = 5000  # read_screen's control transfers
LA_TRIGGERS = ("now", "edge", "start")  # dm_la_trigger_t
LA_FMT = "<BBIIIII"  # state, trigger, len, trigger sample, rate Hz, block, capacity
I2C_STATUS = ("ok", "no ACK", "data NACK", "bus stuck", "clock stretch timeout")
PORT_MODES = ("uart", "i2c", "io")  # dm_port_mode_t
IO_TYPES = ("levels", "dht", "ultrasonic", "output")  # dm_io_type_t
I2C_ROLES = ("master", "sniff", "device")  # dm_i2c_role_t
RESET_REASONS = {  # esp_reset_reason_t
    1: "power-on",
    3: "software",
    4: "panic",
    5: "interrupt watchdog",
    6: "task watchdog",
    7: "other watchdog",
    9: "brownout",
    11: "USB",
    12: "USB",  # keep the historical display label for this code
    100: "USB stall",  # DM_RESET_USB_STALL: the firmware's USB stall watch, not an esp_reset_reason_t
}
RESET_WHY = {  # what each reason means on the Mate
    1: "plugged in",
    3: "restarted on purpose: an update, the ROM bootloader (1200 Bd touch) or a crash test",
    11: "reset through USB",
    12: "reset through USB",
    100: "the Mate restarted itself: a host gave a control transfer up halfway, which leaves the USB "
    "deaf until a replug",
}
CRASH_REASONS = {
    4,
    5,
    6,
    7,
    9,
}  # the breadcrumb tells where the I2C sniffer was only after these
EOL = {"none": b"", "cr": b"\r", "lf": b"\n", "crlf": b"\r\n"}
EVENTS = {"cw": 0, "ccw": 1, "click": 2, "long": 3, "down": 4, "up": 5}


class _PressTokens(list):
    """`press`'s choices: the events, and any number (a pause in ms between them)."""

    def __contains__(self, v: object) -> bool:
        return super().__contains__(v) or (isinstance(v, str) and v.isdigit())


PRESS_TOKENS = _PressTokens(EVENTS)
STATUS_FMT = "<BBBBIfffffIIII"  # the first 44 B of the reply (45 B: + u8 backlight %), see dm_remote.h
VIEWS = {
    "u": 0,
    "low": 1,
    "stats": 2,
    "graph": 3,
    "board": 0xFD,
    "pins": 0xFC,
    "display": 0xFB,
    "port": 0xFA,  # the port's live view: the mode's own one
    "log": 0xFA,  # … its log
    "logic": 0xFA,  # … the logic analyzer
    "settings": 0xF9,  # the Settings page (the number: the selected row of the list, from 0 = the port's first)
    "prefs": 0xF8,  # the Settings page on its first common row (Backlight, after the port's rows)
    "menu": 0xFF,
    "splash": 0xFE,
}
VIEW_ARG = {"port": 0, "log": 1, "logic": 2}  # dm_port_view_t
RANGES = {0: "µA", 1: "mA", 2: "A", 3: "?"}
# The HW range stays in mA after > ~7.4 mA; below this the readings there are ~±20 µA noisy.
RANGE_HINT_BELOW_A = 1e-3
RANGE_HINT = (
    "mA range stuck: µA readings ±20 µA, unplug the target to return to the µA range"
)


def si(value: float, unit: str) -> str:
    a = abs(value)
    for scale, prefix in ((1e3, "k"), (1.0, ""), (1e-3, "m"), (1e-6, "µ")):
        if a >= scale * 0.99995 or scale == 1e-6:
            if a == 0:
                scale, prefix = 1.0, ""
            v = value / scale
            dec = 1 if abs(v) >= 99.995 else 2 if abs(v) >= 9.9995 else 3
            return f"{v:.{dec}f} {prefix}{unit}"
    return f"{value} {unit}"


def _product(d: usb.core.Device) -> str:
    """The product string, "" while the device is still enumerating (no langid yet) or gone."""
    try:
        return d.product or ""
    except (ValueError, usb.core.USBError):
        return ""


def find_all(serial: str | None) -> list[usb.core.Device]:
    devs = [
        d
        for d in usb.core.find(
            find_all=True,
            custom_match=lambda d: d.idVendor == VID and d.idProduct in PIDS,
        )
        if "Debug Mate" in _product(d)
    ]
    if serial:
        devs = [
            d
            for d in devs
            if (d.serial_number or "").upper() == serial.upper().replace(":", "")
        ]
    return devs


def find(serial: str | None) -> usb.core.Device:
    devs = find_all(serial)
    if len(devs) != 1:
        found = ", ".join(d.serial_number or "?" for d in devs) or "none"
        sys.exit(f"ERROR: need exactly one Mate (found: {found}); use --serial")
    return devs[0]


def hello(dev: Any, kind: int = CLIENT_DMCTL) -> bool:
    """Tell the Mate who talks to it (DM_REQ_CLIENT): its menu shows a PC icon while the hello is
    fresh. False when the firmware does not know the request (it STALLs; nothing else changes)."""
    try:
        dev.ctrl_transfer(REQ_OUT, CLIENT, kind, CLIENT_VERSION, None)
    except usb.core.USBError:
        return False
    return True


def sampler(dev: usb.core.Device) -> str:
    try:
        raw = bytes(dev.ctrl_transfer(REQ_IN, GET_SAMPLER, 0, 0, 64))
    except usb.core.USBError:
        return ""  # older firmware
    rate, _alerts, errs, sw, blanked, wmin, wmax = struct.unpack_from("<IIIIIff", raw)
    out = (
        f"\nsampler {rate} S/s  window {si(wmin, 'A')} .. {si(wmax, 'A')}  "
        f"I2C errors {errs}  range switches {sw}  blanked {blanked}"
    )
    if len(raw) >= 36:
        frames, dropped = struct.unpack_from("<II", raw, 28)
        out += f"\nstream frames sent {frames}  dropped on device {dropped}"
    if len(raw) >= 44:
        flushes, px = struct.unpack_from("<II", raw, 36)
        out += f"\nlcd {flushes} flushes {px} px"
    return out


# Stream frames: components/dm_core/include/dm_stream.h
FRAME = 512
FRAME_HDR = struct.Struct("<HBBBxxxIQ")  # magic, version, count, session, seq, t0_us
FRAME_SAMPLE = struct.Struct("<HBBff")  # dt_us, range, flags, current_A, voltage_V
MAGIC = 0x4D44
EP_STREAM_IN = 0x84


class StreamDecoder:
    """Frames of the sample stream out of any chunking of the bulk IN data (the reference semantics are
    tests/native/vectors_ref.h, the vectors tests/vectors/proto). A frame is FRAME bytes; an invalid
    header starts a resync (counted once per run, `bad`), a short tail waits for the next read,
    frames of another session are `stale`, `lost` counts the seq gaps (a seq behind is not a loss)."""

    HEAD = b"DM\x01"  # magic 0x4D44 LE + version 1
    MAX_COUNT = (FRAME - FRAME_HDR.size) // FRAME_SAMPLE.size

    def __init__(self, session: int) -> None:
        self.session = session
        self.buf = bytearray()
        self.resync = False
        self.expect: int | None = None
        self.frames = self.samples = self.lost = self.bad = self.stale = 0

    @property
    def carry(self) -> int:
        return len(self.buf)

    def feed(self, data: bytes) -> list[tuple[int, int, int, float, float]]:
        """The samples the data completes: (t_us, range, flags, current_A, voltage_V)."""
        self.buf += data
        buf = self.buf
        out: list[tuple[int, int, int, float, float]] = []
        pos = 0
        while len(buf) - pos >= 4:
            if bytes(buf[pos : pos + 3]) != self.HEAD or buf[pos + 3] > self.MAX_COUNT:
                if not self.resync:
                    self.bad += 1
                    self.resync = True
                nxt = buf.find(self.HEAD, pos + 1)
                pos = nxt if nxt >= 0 else max(pos + 1, len(buf) - 3)
                continue
            if len(buf) - pos < FRAME:
                break
            self.resync = False
            _magic, _ver, count, sess, seq, t0 = FRAME_HDR.unpack_from(buf, pos)
            body = pos + FRAME_HDR.size
            pos += FRAME
            if sess != self.session:
                self.stale += 1
                continue
            if self.expect is not None:
                gap = (seq - self.expect + (1 << 31)) % (1 << 32) - (1 << 31)
                if gap > 0:
                    self.lost += gap
            self.expect = (seq + 1) & 0xFFFFFFFF
            self.frames += 1
            t = t0
            for dt, rng, flags, cur, volt in FRAME_SAMPLE.iter_unpack(
                buf[body : body + count * FRAME_SAMPLE.size]
            ):
                t += dt
                out.append((t, rng, flags, cur, volt))
            self.samples += count
        del buf[:pos]
        return out


def stream(dev: usb.core.Device, args: argparse.Namespace) -> int:
    """Read the sample stream; lost frames show up as seq gaps (device queue overflow)."""
    try:
        dev.set_configuration()
    except usb.core.USBError:
        pass  # already configured (the kernel's cdc_acm keeps its own interfaces)
    itf = next(
        i.bInterfaceNumber
        for i in dev.get_active_configuration()
        if any(e.bEndpointAddress == EP_STREAM_IN for e in i)
    )
    usb.util.claim_interface(dev, itf)
    session = bytes(dev.ctrl_transfer(REQ_IN, STREAM, 1, 0, 1))[0]
    csv = open(args.csv, "w", buffering=1 << 16) if args.csv else None  # noqa: SIM115 — closed in finally
    if csv:
        csv.write("t_s,current_A,voltage_V,range,flags\n")
    t_start = None
    decoder = StreamDecoder(session)
    win: list[float] = []
    win_v = 0.0
    last_report = time.monotonic()
    t_end = last_report + args.duration if args.duration else None
    dec = 0
    try:
        while t_end is None or time.monotonic() < t_end:
            try:
                data = bytes(dev.read(EP_STREAM_IN, FRAME * 4, timeout=2000))
            except usb.core.USBTimeoutError:
                print("no data for 2 s", file=sys.stderr)
                continue
            for t, rng, flags, cur, volt in decoder.feed(data):
                if t_start is None:
                    t_start = t
                win.append(cur)
                win_v = volt
                if csv:
                    csv.write(
                        f"{(t - t_start) / 1e6:.6f},{cur:.9g},{volt:.6g},{rng},{flags}\n"
                    )
                if args.plot:
                    dec += 1
                    if dec >= args.decimate:
                        dec = 0
                        print(f"{cur * 1e3:.6g},{volt:.5g}", flush=True)
            now = time.monotonic()
            if now - last_report >= 1.0 and not args.plot:
                rate = len(win) / (now - last_report)
                mean = sum(win) / len(win) if win else 0.0
                lo, hi = (min(win), max(win)) if win else (0.0, 0.0)
                print(
                    f"{rate:6.0f} S/s  I {si(mean, 'A')} ({si(lo, 'A')} .. {si(hi, 'A')})  "
                    f"U {si(win_v, 'V')}  frames {decoder.frames}  lost {decoder.lost}",
                    file=sys.stderr if csv is None and args.plot else sys.stdout,
                    flush=True,
                )
                win.clear()
                last_report = now
    except KeyboardInterrupt:
        pass
    finally:
        with contextlib.suppress(usb.core.USBError):
            dev.ctrl_transfer(REQ_IN, STREAM, 0, 0, 1)
        usb.util.release_interface(dev, itf)
        if csv:
            csv.close()
    print(
        f"total: {decoder.frames} frames, {decoder.samples} samples, {decoder.lost} frames lost"
        + (
            f", {decoder.bad} bad, {decoder.stale} stale"
            if decoder.bad or decoder.stale
            else ""
        ),
        file=sys.stderr,
    )
    return 1 if decoder.lost else 0


def diag_text(reason: int, crumb: int, uptime_s: int, now: float) -> str:
    """The last reset — when the Mate started (so a USB re-enumeration without a reset is told
    apart from one) and why; the breadcrumb only where it means something."""
    boot = time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(now - uptime_s))
    name = RESET_REASONS.get(reason, str(reason))
    why = RESET_WHY.get(reason, "")
    lines = [
        f"last reset: {name}{f' ({why})' if why else ''}",
        f"running since {boot} (uptime {uptime_s} s)",
    ]
    if reason in CRASH_REASONS:
        lines.append(f"breadcrumb: 0x{crumb:08x} (where the I2C sniffer was)")
    return "\n".join(lines)


STATUS_KEYS = (
    "version", "target", "range", "flags", "baud", "voltage", "current", "power",
    "charge", "energy", "elapsed_s", "uart_rx", "uart_tx", "uptime_ms",
    "backlight",
)  # fmt: skip
SAMPLER_FMT = "<IIIIIffIIII"  # 44 B; older firmware sends the first 28 or 36 B
SAMPLER_KEYS = (
    "sample_rate", "alert_rate", "i2c_errors", "range_switches", "blanked", "win_min",
    "win_max", "stream_frames", "stream_dropped", "lcd_flushes", "lcd_pixels",
)  # fmt: skip


def status_fields(raw: bytes) -> tuple[Any, ...]:
    """The 14 fields of the 44 B every GET_STATUS reply starts with (a newer one may be longer)."""
    size = struct.calcsize(STATUS_FMT)
    if len(raw) < size:
        raise ValueError(f"status reply has {len(raw)} B, expected at least {size}")
    return struct.unpack_from(STATUS_FMT, raw)


def parse_status(raw: bytes) -> dict[str, Any]:
    """GET_STATUS reply (45 B; 44 B from older firmware) by field; vectors: tests/vectors/proto.

    `backlight` (display backlight %, 5..100) is 0 when the firmware does not send it."""
    vals = (*status_fields(raw), raw[44] if len(raw) > 44 else 0)
    return dict(zip(STATUS_KEYS, vals, strict=True))


def parse_sampler(raw: bytes) -> dict[str, Any]:
    """GET_SAMPLER reply (28, 36 or 44 B): what an older firmware does not send reads as 0."""
    size = struct.calcsize(SAMPLER_FMT)
    if len(raw) < 28:
        raise ValueError(f"sampler reply has {len(raw)} B, expected at least 28")
    vals = struct.unpack(SAMPLER_FMT, bytes(raw[:size]).ljust(size, b"\0"))
    # fields past the reply's end are zero: the 4-byte fields are zeroed whole
    return dict(zip(SAMPLER_KEYS, vals, strict=True))


def status(dev: usb.core.Device) -> str:
    raw = bytes(dev.ctrl_transfer(REQ_IN, GET_STATUS, 0, 0, 64))
    st = parse_status(raw)
    ver, target, rng, flags, baud = (
        st["version"],
        st["target"],
        st["range"],
        st["flags"],
        st["baud"],
    )
    u, i, p, ah, wh = (
        st["voltage"],
        st["current"],
        st["power"],
        st["charge"],
        st["energy"],
    )
    el, rx, tx, up, bl = (
        st["elapsed_s"],
        st["uart_rx"],
        st["uart_tx"],
        st["uptime_ms"],
        st["backlight"],
    )
    if ver != 1:
        return f"unknown status version {ver}"
    tags = [t for bit, t in ((1, "INA"), (2, "CAL"), (4, "PC-open")) if flags & bit]
    if not flags & 8:
        tags.append("STOCK-COMP")  # raw is the default (dmctl comp)
    hint = f"\n{RANGE_HINT}" if rng == 1 and abs(i) < RANGE_HINT_BELOW_A else ""
    hms = f"{el // 3600:02d}:{el // 60 % 60:02d}:{el % 60:02d}"
    return (
        f"U {si(u, 'V')}  I {si(i, 'A')}  P {si(p, 'W')}  [{RANGES.get(rng, '?')} range]  "
        f"Q {si(ah, 'Ah')}  E {si(wh, 'Wh')}  t {hms}\n"
        f"UART {'Grove' if target else 'XIAO'} {baud} Bd  RX {rx} B  TX {tx} B  "
        f"flags {','.join(tags) or '-'}  uptime {up / 1000:.0f} s"
        + (f"  backlight {bl} %" if bl else "")
        + hint
    )


def autobaud(dev: usb.core.Device) -> int:
    dev.ctrl_transfer(REQ_IN, AUTOBAUD, 1, 0, 5)
    for _ in range(30):
        time.sleep(0.25)
        state, measured = struct.unpack(
            "<BI", bytes(dev.ctrl_transfer(REQ_IN, AUTOBAUD, 0, 0, 5))
        )
        if state != 1:
            break
    if state == 2:
        print(f"detected ~{measured} Bd, UART set to {status_baud(dev)} Bd")
        return 0
    print(
        f"auto-baud failed (measured {measured} Bd; does the target send data?)",
        file=sys.stderr,
    )
    return 1


def status_baud(dev: usb.core.Device) -> int:
    return int(status_fields(bytes(dev.ctrl_transfer(REQ_IN, GET_STATUS, 0, 0, 64)))[4])


def log_line(dev: usb.core.Device, back: int) -> tuple[int, int, int, str] | None:
    try:
        raw = bytes(dev.ctrl_transfer(REQ_IN, GET_LOG, back & 0xFFFF, back >> 16, 128))
    except usb.core.USBError:
        return None  # past the oldest line
    seq, t_ms, flags, n = struct.unpack_from("<IIBB", raw)
    return seq, t_ms, flags, raw[10 : 10 + n].decode("ascii", "replace")


def log(dev: usb.core.Device, args: argparse.Namespace) -> int:
    """Print the scrollback; with --ts the device time (ms since boot) becomes local wall time."""
    up_ms = status_fields(bytes(dev.ctrl_transfer(REQ_IN, GET_STATUS, 0, 0, 64)))[13]
    boot = time.time() - up_ms / 1000

    def show(t_ms: int, flags: int, text: str) -> None:
        if args.ts:
            ts = time.strftime("%H:%M:%S", time.localtime(boot + t_ms / 1000))
            prefix = f"{ts}.{t_ms % 1000:03d} " if not flags & 1 else " " * 13
            print(prefix + text, flush=True)
        else:
            print(text, flush=True)

    lines = []
    for back in range(args.n):
        line = log_line(dev, back)
        if line is None:
            break
        lines.append(line)
    last_seq = -1
    for seq, t_ms, flags, text in reversed(lines[1:] if args.follow else lines):
        show(t_ms, flags, text)
        last_seq = seq
    while (
        args.follow
    ):  # newest line may still be open: print a line once the next one starts
        time.sleep(0.2)
        new = []
        back = 1
        while (line := log_line(dev, back)) is not None and line[0] > last_seq:
            new.append(line)
            back += 1
        for seq, t_ms, flags, text in reversed(new):
            show(t_ms, flags, text)
            last_seq = seq
    return 0


def png(path: str, w: int, h: int, rgb: bytes, scale: int = 1) -> None:
    """Minimal PNG writer (8-bit RGB), optional integer upscaling for viewing."""
    rows = []
    for y in range(h):
        row = rgb[y * w * 3 : (y + 1) * w * 3]
        if scale > 1:
            row = b"".join(row[i : i + 3] * scale for i in range(0, len(row), 3))
        rows.extend([b"\0" + row] * scale)

    def chunk(t: bytes, d: bytes) -> bytes:
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))

    ihdr = struct.pack(">IIBBBBB", w * scale, h * scale, 8, 2, 0, 0, 0)
    data = zlib.compress(b"".join(rows), 9)
    with open(path, "wb") as f:
        f.write(
            b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", ihdr)
            + chunk(b"IDAT", data)
            + chunk(b"IEND", b"")
        )


def screenshot(dev: usb.core.Device, args: argparse.Namespace) -> int:
    try:
        w, h, raw = read_screen(dev)
    except RuntimeError as e:
        sys.exit(f"ERROR: {e}")
    r = int.from_bytes(bytes(dev.ctrl_transfer(REQ_IN, GET_CORNER, 0, 0, 2)), "little")
    rgb = bytearray(w * h * 3)
    for i in range(w * h):
        x, y = i % w, i // w
        dx = r - x if x < r else x - (w - 1 - r) if x > w - 1 - r else 0
        dy = r - y if y < r else y - (h - 1 - r) if y > h - 1 - r else 0
        if dx > 0 and dy > 0 and dx * dx + dy * dy > r * r:
            continue  # outside the rounded cut-out (the device's corner mask is not in the snapshot)
        c = raw[2 * i] | raw[2 * i + 1] << 8
        rgb[3 * i] = (c >> 11 & 0x1F) * 255 // 31
        rgb[3 * i + 1] = (c >> 5 & 0x3F) * 255 // 63
        rgb[3 * i + 2] = (c & 0x1F) * 255 // 31
    png(args.out, w, h, bytes(rgb), args.scale)
    print(f"{args.out}: {w}x{h} (x{args.scale})")
    return 0


PIN_FIELDS = ("pin", "nrf", "owner", "role", "dir", "pull", "level")


def pins_info(
    dev: usb.core.Device, refresh: bool = False
) -> tuple[int | None, list[dict[str, str]]]:
    """XIAO pin state read over SWD (DM_REQ_PINS): (age in ms or None, one dict per pin)."""
    raw = bytes(dev.ctrl_transfer(REQ_IN, PINS, int(refresh), 0, 1024)).decode(
        errors="replace"
    )
    age, rows = None, []
    for line in raw.splitlines():
        if line.startswith("age_ms="):
            age = int(line.split("=", 1)[1])
        elif len(f := line.split()) == len(PIN_FIELDS):
            rows.append(dict(zip(PIN_FIELDS, f, strict=True)))
    return age, rows


def pins_table(rows: list[dict[str, str]]) -> str:
    """Aligned table; level as H / L / - (not readable: analog, input disconnected)."""
    lv = {"1": "H", "0": "L"}
    out = ["pin  nRF    owner   role  dir  pull  level"]
    for r in rows:
        out.append(
            f"{r['pin']:<4} {r['nrf']:<6} {r['owner']:<7} {r['role']:<5} "
            f"{r['dir']:<4} {r['pull']:<5} {lv.get(r['level'], '-')}"
        )
    return "\n".join(out)


def pins_fresh(
    dev: usb.core.Device, timeout: float = 10.0
) -> tuple[int | None, list[dict[str, str]]]:
    """Ask for a new pin read and wait for it: the target task reads within ~250 ms, but only
    after a running board probe (~6 s for an nRF52) — a fixed wait returned nothing then."""
    pins_info(dev, refresh=True)
    t0 = time.monotonic()
    age: int | None = None
    rows: list[dict[str, str]] = []
    while time.monotonic() - t0 < timeout:
        time.sleep(0.25)
        age, rows = pins_info(dev)
        if rows and age is not None and age <= (time.monotonic() - t0) * 1000:
            break
    return age, rows


def pins(dev: usb.core.Device, args: argparse.Namespace) -> int:
    while True:
        age, rows = pins_fresh(dev)
        if not rows:
            print(
                "no pin state: needs a XIAO nRF52840 answering on SWD "
                "(dmctl board --probe)",
                file=sys.stderr,
            )
            return 1
        if args.json:
            print(json.dumps({"age_ms": age, "pins": rows}), flush=True)
            if not args.watch:
                return 0
            time.sleep(0.5)
            continue
        if args.watch:
            print("\x1b[H\x1b[2J", end="")
        print(pins_table(rows))
        print(f"(read over SWD {age} ms ago)" if age is not None else "")
        if not args.watch:
            return 0
        time.sleep(0.5)


def board_info(dev: usb.core.Device, probe: bool = False) -> dict[str, str]:
    """The board in the XIAO socket as identified by the Mate (DM_REQ_TARGET)."""
    raw = bytes(dev.ctrl_transfer(REQ_IN, TARGET_INFO, int(probe), 0, 512)).decode(
        errors="replace"
    )
    return dict(line.split("=", 1) for line in raw.splitlines() if "=" in line)


def board_text(b: dict[str, str]) -> str:
    """One-line summary: chip and firmware from SWD, else what the UART said."""
    present = b.get("present") == "1"
    no_swd = present and b.get("state") == "done" and b.get("swd") == "0"
    chip = (
        b.get("chip")
        or b.get("uart_chip")
        or ("board present, no SWD" if no_swd else "board present" if present else "")
    )
    fw = b.get("firmware") or b.get("uart_firmware") or ""
    bl = b.get("bootloader") or b.get("uart_bootloader") or ""
    parts = (chip, fw, f"boot {bl}" if bl else "")
    return " · ".join(x for x in parts if x) or "no board detected"


def board(dev: usb.core.Device, args: argparse.Namespace) -> int:
    b = board_info(dev, probe=args.probe)
    if args.probe:
        for _ in range(60):  # a probe with a flash scan takes a few seconds
            time.sleep(0.5)
            b = board_info(dev)
            if b.get("state") != "probing":
                break
    if args.json:
        print(json.dumps(b | {"summary": board_text(b)}))
        return 0
    print(board_text(b))
    if args.verbose:
        for k, v in b.items():
            print(f"  {k}: {v}")
    return 0


def uart_send(dev: usb.core.Device, data: bytes) -> None:
    """Bytes to the target UART (like typing into the CDC port), in DM_UART_TX_MAX chunks."""
    for off in range(0, len(data), UART_TX_MAX):
        chunk = data[off : off + UART_TX_MAX]
        # The Rust firmware refuses a chunk that does not fit its TX pipe right now (a request
        # cannot wait there; C blocks in the UART driver): the chunk is all-or-nothing, so wait
        # for the UART to drain and send it again.
        deadline = time.monotonic() + 5
        while True:
            try:
                dev.ctrl_transfer(REQ_OUT, UART_TX, 0, 0, chunk)
                break
            except usb.core.USBError as e:
                if e.errno != errno.EPIPE or time.monotonic() > deadline:
                    raise
                time.sleep(0.01)


def read_screen(dev: usb.core.Device) -> tuple[int, int, bytes]:
    """Capture the display: (width, height, RGB565 LE bytes) without the corner mask."""
    # Generous timeouts: a slow host (a VM's passed-through USB) can take over pyusb's default
    # second for a 4 KB read, and a transfer given up halfway makes the Mate's stall watch
    # restart it (main/usb.c).
    dev.ctrl_transfer(REQ_IN, SCREENSHOT, 1, 0, 5, timeout=SCREEN_TIMEOUT_MS)
    for _ in range(40):
        time.sleep(0.05)
        ready, w, h = struct.unpack(
            "<BHH",
            bytes(
                dev.ctrl_transfer(
                    REQ_IN, SCREENSHOT, 0, 0, 5, timeout=SCREEN_TIMEOUT_MS
                )
            ),
        )
        if ready:
            break
    else:
        raise RuntimeError("screenshot not ready")
    raw = bytearray()
    while len(raw) < w * h * 2:
        off = len(raw)
        raw += bytes(
            dev.ctrl_transfer(
                REQ_IN,
                SCREEN_READ,
                off & 0xFFFF,
                off >> 16,
                4096,
                timeout=SCREEN_TIMEOUT_MS,
            )
        )
    return w, h, bytes(raw)


def port_info(
    dev: usb.core.Device,
    mode: str | None = None,
    io: str = "levels",
    role: str = "master",
    explicit: bool = False,
) -> dict[str, str]:
    """The bridge pins' mode (DM_REQ_PORT); with `mode` set it first (the Mate falls back to what
    the port allows: XIAO has IO levels only, and arriving in I2C there starts as the sniffer).
    explicit: the I2C role was asked for — on XIAO the master / device role is then set in a
    second step, within I2C (they drive the target's D6 / D7)."""
    w_value = 0xFFFF if mode is None else PORT_MODES.index(mode)
    w_index = IO_TYPES.index(io) | I2C_ROLES.index(role) << 8
    raw = bytes(dev.ctrl_transfer(REQ_IN, PORT, w_value, w_index, 5))
    if (
        explicit
        and mode == "i2c"
        and len(raw) > 3
        and raw[0] == 1
        and raw[3] != I2C_ROLES.index(role)
    ):
        raw = bytes(dev.ctrl_transfer(REQ_IN, PORT, w_value, w_index, 5))
    if len(raw) < 3:
        return {
            "mode": "uart",
            "io": "levels",
            "port": "?",
            "role": "master",
            "pullups": "off",
        }
    return {
        "mode": PORT_MODES[raw[0] % len(PORT_MODES)],
        "io": IO_TYPES[raw[1] % len(IO_TYPES)],
        "port": "grove" if raw[2] else "xiao",
        "role": I2C_ROLES[raw[3] % len(I2C_ROLES)] if len(raw) > 3 else "master",
        "pullups": "on" if len(raw) > 4 and raw[4] else "off",
    }


def pullups(dev: usb.core.Device, on: bool | None = None) -> bool:
    """The Mate's internal pull-ups on the XIAO port's D6 / D7 in I2C / IO (DM_REQ_PULLUP); with
    `on` set them first. True when in effect (never on Grove or in UART)."""
    raw = bytes(
        dev.ctrl_transfer(REQ_IN, PULLUP, 0xFFFF if on is None else int(on), 0, 1)
    )
    return bool(raw and raw[0])


def port_live(dev: usb.core.Device) -> str:
    """The port's live view (DM_REQ_PORT_LIVE): I2C devices with readings, IO values."""
    return bytes(dev.ctrl_transfer(REQ_IN, PORT_LIVE, 0, 0, 512)).decode(
        errors="replace"
    )


def i2c_xfer(
    dev: usb.core.Device, addr: int, write: bytes = b"", nread: int = 0
) -> tuple[str, bytes]:
    """A raw transaction on the Grove I2C bus (I2C mode): (status, bytes read)."""
    if not (0 <= addr <= 0x7F and len(write) <= I2C_MAX and 0 <= nread <= I2C_MAX):
        raise ValueError("address 0x00-0x7F, at most 32 bytes each way")
    seq = bytes(dev.ctrl_transfer(REQ_IN, I2C_RESULT, 0, 0, 3 + I2C_MAX))[0]
    dev.ctrl_transfer(REQ_OUT, I2C, 0, 0, bytes([addr, nread]) + write)
    for _ in range(100):  # the port task runs it between its scans
        r = bytes(dev.ctrl_transfer(REQ_IN, I2C_RESULT, 0, 0, 3 + I2C_MAX))
        if r[0] != seq and r[1] != 0xFF:
            status = I2C_STATUS[r[1]] if r[1] < len(I2C_STATUS) else f"error {r[1]}"
            return status, r[3 : 3 + r[2]]
        time.sleep(0.02)
    raise TimeoutError("no I2C result")


def ensure_i2c(dev: usb.core.Device, xiao: bool = False) -> bool:
    """The I2C master on Grove — or, with xiao, on the XIAO port (D6 SCL, D7 SDA: the board in
    the socket as a slave, or a 3.3 V sensor on the header) — switched to if needed."""
    p = port_info(dev)
    if p["mode"] == "i2c" and p["role"] == "master" and (p["port"] == "xiao") == xiao:
        return True
    if (p["port"] == "xiao") != xiao:
        dev.ctrl_transfer(REQ_OUT, SET_TARGET, 0 if xiao else 1, 0)
    p = port_info(dev, "i2c", role="master", explicit=True)
    print(
        "port: XIAO I2C master (SCL D6 / SDA D7, or the other way round as the board is wired; internal pull-ups on)"
        if xiao
        else "port: Grove I2C master",
        file=sys.stderr,
    )
    time.sleep(1.5)  # the first scan
    return p["mode"] == "i2c" and p["role"] == "master"


def number(text: str) -> float:
    """A float, or an integer in any base Python reads ("0xF5", "0b1010")."""
    try:
        return float(text)
    except ValueError:
        return float(int(text, 0))


def emu_payload(
    kind: str, addr: int = 0, values: dict[str, float] | None = None
) -> bytes:
    """DM_REQ_EMU data "<BBI4f": kind, address (0 = keep / default), DS3231 time (this PC's),
    the values in the firmware's order (NaN = keep). Raises ValueError for what the device
    cannot have."""
    if kind not in EMU_KINDS:
        raise ValueError(f"emulated device: one of {', '.join(EMU_KINDS)}")
    if addr and addr not in EMU_ADDRS[kind]:
        allowed = ", ".join(f"0x{a:02X}" for a in EMU_ADDRS[kind])
        raise ValueError(f"{kind}: address one of {allowed}")
    v = [float("nan")] * 4
    known = {key: i for i, (key, *_r) in enumerate(EMU_VALUES[kind])}
    for key, val in (values or {}).items():
        if key not in known:
            raise ValueError(f"{kind} has no {key} (it has: {', '.join(known) or '-'})")
        _k, label, unit, lo, hi = EMU_VALUES[kind][known[key]]
        if not lo <= val <= hi:
            raise ValueError(f"{kind}: {label} {lo:g}..{hi:g} {unit}".rstrip())
        v[known[key]] = val
    unix = int(time.time()) if kind == "ds3231" else 0
    return struct.pack("<BBI4f", EMU_KINDS.index(kind), addr, unix, *v)


def i2c(dev: usb.core.Device, args: argparse.Namespace) -> int:
    if args.op == "device":  # emulate a device on the port's bus (XIAO: owner-approved)
        kind = (args.addr if args.addr != "0" else "ds3231").lower()
        given = {
            key: getattr(args, key)
            for key in (
                "temp",
                "rh",
                "press",
                "volts",
                "current",
                "shunt",
                "soc",
                "rate",
                "inputs",
            )
            if getattr(args, key) is not None
        }
        try:
            data = emu_payload(kind, int(args.at, 0) if args.at else 0, given)
        except ValueError as e:
            print(f"device: {e}", file=sys.stderr)
            return 2
        p = port_info(dev, "i2c", role="device", explicit=True)
        dev.ctrl_transfer(REQ_OUT, EMU, 0, 0, data)
        time.sleep(0.3)
        print(f"{p['port']}: emulating {kind}")
        print(port_live(dev).rstrip())
        return 0
    if args.op == "sniff":  # on the current port (XIAO D6/D7: the target's own bus)
        p = port_info(dev, "i2c", role="sniff")
        print(
            f"sniffing I2C on {p['port']} (lines in the log: dmctl log)",
            file=sys.stderr,
        )
        return 0
    if not ensure_i2c(dev, args.xiao):
        print("could not switch the port to I2C", file=sys.stderr)
        return 1
    if args.op == "scan":
        print(port_live(dev).rstrip())
        return 0
    addr = int(args.addr, 0)
    vals = [int(v, 0) for v in args.bytes]
    if args.op == "read":  # read ADDR [REG] N
        if not vals:
            print("i2c read ADDR [REG] N", file=sys.stderr)
            return 2
        status, data = i2c_xfer(dev, addr, bytes(vals[:-1]), vals[-1])
    else:
        status, data = i2c_xfer(dev, addr, bytes(vals), 0)
    print(status + ("" if not data else ": " + " ".join(f"{b:02x}" for b in data)))
    return 0 if status == "ok" else 1


def io(dev: usb.core.Device, args: argparse.Namespace) -> int:
    """IO mode of the port: levels (also XIAO D6/D7), dht, ultrasonic, output (Grove)."""
    p = port_info(dev, "io", args.type)
    if p["io"] != args.type:
        print(
            f"{p['port']}: only IO levels here (Grove for {args.type})", file=sys.stderr
        )
        return 1
    if args.set is not None:
        if args.type != "output":
            print("--set needs the output type", file=sys.stderr)
            return 2
        dev.ctrl_transfer(REQ_OUT, IO_OUT, args.set, 0)
    while True:
        time.sleep(2.2 if args.type == "dht" else 1.1)
        if args.watch:
            print("\x1b[H\x1b[2J", end="")
        print(port_live(dev).rstrip())
        if not args.watch:
            return 0


def la_status(dev: usb.core.Device, arm: str | None = None, ms: int = 0) -> dict:
    """The logic analyzer (DM_REQ_LA); with `arm` start a capture of `ms` (0 = all memory)."""
    w_value, w_index = 0, 0
    if arm is not None:
        blocks = 0 if ms <= 0 else max(2, -(-ms * 1000 // 16384))  # 4 MS/s = 1000 B/ms
        w_value, w_index = 1, LA_TRIGGERS.index(arm) | min(blocks, 32) << 8
    raw = bytes(dev.ctrl_transfer(REQ_IN, LA, w_value, w_index, 27))
    st, trig, n, at, rate, block, cap = struct.unpack(LA_FMT, raw[:22])
    sampler = (
        raw[26] if len(raw) > 26 else 0
    )  # appended later: older firmware replies 22 / 26 bytes
    return {
        "sampler": ("stopped", "running", "failed")[sampler % 3],
        "state": ("idle", "armed", "capturing", "done")[st & 3],
        "trigger": LA_TRIGGERS[trig % len(LA_TRIGGERS)],
        "len": n,
        "trig": at,
        "rate": rate,
        "block": block,
        "cap": cap,
    }


def la_read(dev: usb.core.Device, n: int) -> bytes:
    out = bytearray()
    while len(out) < n:
        off = len(out)
        chunk = dev.ctrl_transfer(
            REQ_IN, LA_READ, off & 0xFFFF, off >> 16, min(4096, n - off)
        )
        out += bytes(chunk)
    return bytes(out)


def la_samples(data: bytes) -> list[int]:
    """Packed capture → one 2-bit sample per entry (bit 1 = pin 2, bit 0 = pin 1)."""
    return [(b >> k) & 3 for b in data for k in (6, 4, 2, 0)]


def la_vcd(samples: list[int], rate: int, names: tuple[str, str]) -> str:
    """A VCD file (PulseView, GTKWave) with the value changes of both pins."""
    ns = 1_000_000_000 // rate
    out = [
        "$timescale 1 ns $end",
        "$scope module mate $end",
        f"$var wire 1 ! {names[0]} $end",
        f'$var wire 1 " {names[1]} $end',
        "$upscope $end",
        "$enddefinitions $end",
    ]
    prev = -1
    for i, s in enumerate(samples):
        if s != prev:
            out.append(f"#{i * ns}")
            if prev < 0 or (s ^ prev) & 1:
                out.append(f"{s & 1}!")
            if prev < 0 or (s ^ prev) & 2:
                out.append(f'{s >> 1}"')
            prev = s
    out.append(f"#{len(samples) * ns}")
    return "\n".join(out) + "\n"


def la_i2c(
    samples: list[int], rate: int, block_samples: int
) -> list[tuple[float, str]]:
    """I2C transactions in a capture (pin 1 = SCL, pin 2 = SDA): (time in µs, text). With
    `block_samples`, a block boundary drops a transaction in flight (captures of firmware
    before v0.2.0 had a gap there); 0 = continuous."""
    out: list[tuple[float, str]] = []
    prev, active, bits, byte, addr_phase, txt, t0 = 3, False, 0, 0, True, "", 0.0
    for i, cur in enumerate(samples):
        if block_samples and i % block_samples == 0:
            active, prev, txt = False, 3, ""
        scl0, sda0, scl1, sda1 = prev & 1, prev >> 1, cur & 1, cur >> 1
        if scl0 and scl1 and sda0 and not sda1:  # START / repeated START
            if active and txt:
                txt += " |"
            else:
                txt, t0 = "", i * 1e6 / rate
            active, bits, byte, addr_phase = True, 0, 0, True
        elif scl0 and scl1 and not sda0 and sda1:  # STOP
            if active and txt:
                out.append((t0, txt.strip()))
            active, txt = False, ""
        elif active and not scl0 and scl1:  # a clock: the bit
            if bits < 8:
                byte, bits = byte << 1 | sda1, bits + 1
            else:
                if addr_phase:
                    txt += f"0x{byte >> 1:02X}" if not txt else ""
                    txt += (" R" if byte & 1 else " W") + ("" if not sda1 else " NACK")
                    addr_phase = False
                else:
                    txt += f" {byte:02X}"
                bits, byte = 0, 0
        prev = cur
    return out


def la(dev: usb.core.Device, args: argparse.Namespace) -> int:
    try:
        st = la_status(dev, args.trigger, args.ms)
    except usb.core.USBError:
        # the Mate refused to arm: the sampler (LCD_CAM / GDMA / memory) could not start, or no memory
        why = la_status(dev)["sampler"]
        print(
            f"ERROR: the logic analyzer could not be armed (sampler {why}): "
            "the capture hardware or memory is not available; try again, or restart the Mate",
            file=sys.stderr,
        )
        return 1
    for _ in range(int(args.timeout / 0.1)):
        if st["state"] == "done":
            break
        time.sleep(0.1)
        st = la_status(dev)
    if st["state"] != "done":
        if st["sampler"] == "failed":
            print(
                "ERROR: no capture: the sampler failed to start (LCD_CAM / GDMA / memory); "
                "run the command again for a new attempt, or restart the Mate",
                file=sys.stderr,
            )
            return 1
        print(
            f"no capture ({st['state']}): no {args.trigger} on the pins?",
            file=sys.stderr,
        )
        return 1
    samples = la_samples(la_read(dev, st["len"]))
    p = port_info(dev)
    if p["mode"] == "i2c" or args.i2c:
        names = ("SCL", "SDA")
    else:
        names = ("pin1", "pin2") if p["port"] == "grove" else ("D6", "D7")
    rate = st["rate"]
    print(
        f"{len(samples)} samples at {rate / 1e6:g} MS/s = {len(samples) / rate * 1e3:.1f} ms, "
        f"trigger at {st['trig'] / rate * 1e6:.1f} µs; {p['port']} {names[0]} / {names[1]}"
    )
    if args.output:
        Path(args.output).write_text(la_vcd(samples, rate, names))
        print(f"→ {args.output} (PulseView: File → Import Value Change Dump)")
    if args.i2c:
        for t, text in la_i2c(samples, rate, 0):
            print(f"{t / 1000:10.3f} ms  {text}")
    return 0


class UpdateError(RuntimeError):
    pass


def image_info(img: bytes) -> tuple[str, str]:
    """(project, version) from an ESP32 app image (esp_app_desc_t right after the first segment
    header); raises UpdateError for anything else (a merged image, a bootloader, junk)."""
    if len(img) < 0x100 or img[0] != 0xE9:
        raise UpdateError("not an ESP32 app image")
    magic, _sv = struct.unpack_from("<II", img, 32)
    if magic != 0xABCD5432:
        raise UpdateError(
            "not an app image (a merged .bin? use the release .zip or build/debug-mate-fw.bin)"
        )

    def text(off: int) -> str:
        return img[off : off + 32].split(b"\0")[0].decode(errors="replace")

    return text(80), text(48)


RUST_TAG = r"v(\d+)\.(\d+)\.(\d+)-rust\.(\d+)"


def version_key(v: str) -> tuple[int, int, int, bool, int] | None:
    """Order release tags and builds based on them, with stable above its prereleases."""
    m = re.fullmatch(
        r"v(\d+)\.(\d+)\.(\d+)(?:-rust\.(\d+))?(?:-\d+-g[0-9a-f]+)?(?:-dirty)?",
        v,
    )
    return (
        (int(m[1]), int(m[2]), int(m[3]), m[4] is None, int(m[4] or 0)) if m else None
    )


def is_newer(latest: str, current: str) -> bool:
    """Is the release newer than what the Mate runs? A build without a version tag (a bare
    commit hash) counts as older, a build on top of the release tag as not older."""
    lk, ck = version_key(latest), version_key(current)
    return lk is not None and (ck is None or lk > ck)


def http_get(url: str) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "dmctl"})
    with urllib.request.urlopen(req, timeout=30) as r:
        return r.read()


def release_json(which: str) -> dict:
    """A release ("latest" or "tags/<tag>") from the first forge that answers."""
    err: Exception = OSError("no release source")
    for api in RELEASE_APIS:
        try:
            return json.loads(http_get(api + which))
        except (OSError, ValueError) as e:
            err = e
    raise err


def release_assets(rel: dict, rust: bool = False) -> dict:
    tag = rel["tag_name"]
    assets = {a["name"]: a["browser_download_url"] for a in rel.get("assets", [])}
    name = f"{PROJECT}-rust-{tag}.bin" if rust else f"{PROJECT}-{tag}.zip"
    if name not in assets or "SHA256SUMS" not in assets:
        raise UpdateError(f"release {tag} needs {name} and SHA256SUMS")
    return {
        "tag": tag,
        "url": rel.get("html_url", ""),
        "bin" if rust else "zip": assets[name],
        "sums": assets["SHA256SUMS"],
        "assets": assets,
    }


def latest_release() -> dict:
    """The latest stable C release."""
    return release_assets(release_json("latest"))


def latest_rust_release() -> dict:
    """The highest published Rust prerelease on the primary forge or its mirror."""
    err: Exception = UpdateError("no published Rust prerelease")
    for api in RELEASE_APIS:
        try:
            releases = []
            page = 1
            while batch := json.loads(
                http_get(f"{api}?limit=50&per_page=50&page={page}")
            ):
                for rel in batch:
                    tag = re.fullmatch(RUST_TAG, rel["tag_name"])
                    if tag and rel.get("prerelease") and not rel.get("draft"):
                        releases.append((tuple(map(int, tag.groups())), rel))
                page += 1
            if releases:
                return release_assets(
                    max(releases, key=lambda item: item[0])[1], rust=True
                )
            err = UpdateError(f"no published Rust prerelease at {api}")
        except (OSError, ValueError, UpdateError, KeyError) as e:
            err = e
    raise err


def app_from_zip(data: bytes) -> bytes:
    with zipfile.ZipFile(iolib.BytesIO(data)) as z:
        names = [n for n in z.namelist() if n.endswith(f"/{PROJECT}.bin")]
        if len(names) != 1:
            raise UpdateError(f"the zip has no {PROJECT}.bin")
        return z.read(names[0])


def release_image(rel: dict) -> bytes:
    """The release app image, with its published asset checked against SHA256SUMS."""
    url = rel["bin"] if "bin" in rel else rel["zip"]
    data = http_get(url)
    name = url.rsplit("/", 1)[1]
    want = sums_of(rel["sums"]).get(name)
    if hashlib.sha256(data).hexdigest() != want:
        raise UpdateError(f"{name}: SHA-256 does not match SHA256SUMS")
    return data if "bin" in rel else app_from_zip(data)


class OtaError(UpdateError):
    """The update failed in the Mate: `code` is dm_ota_err_t, `esp_err` its detail (for a refused boot
    area image the dm_ba_err_t cause: dmbootarea.ERRORS)."""

    def __init__(self, msg: str, code: int = 0, esp_err: int = 0):
        super().__init__(msg)
        self.code = code
        self.esp_err = esp_err


def ota_status(dev: usb.core.Device) -> dict:
    st, err, pending, target, size, written, esp_err = struct.unpack(
        "<BBBBIII", bytes(dev.ctrl_transfer(REQ_IN, OTA, 0, 0, 16))
    )
    return {
        "target": target,
        "code": err,
        # the running image awaits its confirmation (dm_health.h); older firmware always sends 0
        "pending": bool(pending),
        "state": OTA_STATES[st] if st < len(OTA_STATES) else str(st),
        "error": OTA_ERRORS[err] if err < len(OTA_ERRORS) else f"error {err}",
        "esp_err": esp_err,
        "size": size,
        "written": written,
    }


def ota_wait(
    call: Callable[[Callable[[Any], Any]], Any],
    ok: Callable[[dict], bool],
    timeout: float = 30.0,
) -> dict:
    """Polls the update status until ok(status) in a state that is not busy."""
    end = time.monotonic() + timeout
    while True:
        st = call(ota_status)
        if st["state"] == "error":
            cause = ""
            if st["code"] in (OTA_E_BADIMAGE, OTA_E_INCOMPAT) and st["esp_err"] < len(
                ba.ERRORS
            ):
                cause = f" [{ba.ERRORS[st['esp_err']]}]"
            raise OtaError(
                f"update failed: {st['error']}{cause} (esp_err 0x{st['esp_err']:x})",
                st["code"],
                st["esp_err"],
            )
        if st["state"] in ("ready", "done") and ok(st):
            return st
        if time.monotonic() > end:
            raise UpdateError(f"update: timed out ({st['state']})")
        time.sleep(0.002)


def dark(dev: Any, value: int) -> int:
    """DM_REQ_DARK: the flags in effect (bit 0 LEDs off, bit 1 backlight off); value 0xFFFF only reads."""
    try:
        return bytes(dev.ctrl_transfer(REQ_IN, DARK, value, 0, 1))[0]
    except usb.core.USBError:
        sys.exit(
            "ERROR: this firmware cannot switch the LEDs or the backlight off: a newer firmware is needed "
            "(dmctl update)"
        )


def prefs_dict(r: bytes) -> dict:
    """The reply of DM_REQ_PREFS: saver minutes, back LEDs, dimmed, rotation (0 / 180 degrees;
    absent in the older three-byte reply), boot screen, wheel inversion (6th byte), and runtime
    UART timestamps / display fit (7th / 8th byte; absent on firmware that replies fewer than 8)."""
    d: dict[str, Any] = {"saver": r[0], "back_leds": bool(r[1]), "dimmed": bool(r[2])}
    if len(r) > 3:
        d["rotation"] = 180 if r[3] else 0
    if len(r) > 4:
        d["boot"] = BOOT_SCREENS[r[4]] if r[4] < len(BOOT_SCREENS) else "menu"
    if len(r) > 5:
        d["wheel_inverted"] = bool(r[5])
    if len(r) > 6:
        d["uart_ts"] = bool(r[6])
    if len(r) > 7:
        d["disp_inside"] = bool(r[7])
    return d


def prefs(
    dev: Any,
    saver: int | None = None,
    back_leds: bool | None = None,
    wake: bool = False,
    rotation: int | None = None,
    boot: str | None = None,
    wheel_inverted: bool | None = None,
    uart_ts: bool | None = None,
    disp_inside: bool | None = None,
) -> dict:
    """DM_REQ_PREFS: sets what is given (None = keep) and returns what is in effect now:
    {"saver": minutes (0 = never), "back_leds": bool, "dimmed": bool, "rotation": 0 | 180,
    "boot": menu | power | port | last, "wheel_inverted": bool, "uart_ts": bool,
    "disp_inside": bool}; fields an older firmware does not reply are absent."""
    value = (PREFS_KEEP if back_leds is None else int(back_leds)) << 8 | (
        PREFS_KEEP if saver is None else saver
    )
    index = int(wake) | (0 if rotation is None else (2 if rotation == 180 else 1) << 8)
    if boot is not None:
        index |= (BOOT_SCREENS.index(boot) + 1) << 12
    if wheel_inverted is not None:
        index |= (2 if wheel_inverted else 1) << 1
    if uart_ts is not None:
        index |= (2 if uart_ts else 1) << 4
    if disp_inside is not None:
        index |= (2 if disp_inside else 1) << 6
    try:
        r = bytes(dev.ctrl_transfer(REQ_IN, PREFS, value, index, 8))
    except usb.core.USBError:
        sys.exit(
            "ERROR: this firmware has no screen saver / back-LED setting: a newer firmware is needed "
            "(dmctl update)"
        )
    return prefs_dict(r)


def prefs_status(dev: Any) -> dict:
    """The same for the status JSON; empty on a firmware without it."""
    try:
        r = bytes(dev.ctrl_transfer(REQ_IN, PREFS, 0xFFFF, 0, 8))
    except usb.core.USBError:
        return {}
    return prefs_dict(r)


def view_dict(r: bytes) -> dict:
    """GET_VIEW reply (8 B): page/subview/param/flags and, with the extension bit in byte 5,
    uart_ts, disp_inside and the stored power_view (old firmware leaves bytes 5..7 zero)."""
    if len(r) < 8:
        raise ValueError(f"view reply has {len(r)} B, expected 8")
    d: dict[str, Any] = {
        "version": r[0],
        "page": r[1],
        "subview": r[2],
        "param": r[3],
        "flags": r[4],
    }
    if r[5] & 0x80:
        d["uart_ts"] = bool(r[5] & 0x01)
        d["disp_inside"] = bool(r[5] & 0x02)
        d["power_view"] = r[6]
    return d


def view_text(d: dict) -> str:
    pages = {0: "menu", 1: "port", 2: "power", 3: "board"}
    parts = [
        f"page={pages.get(d['page'], d['page'])}",
        f"subview={d['subview']}",
        f"param={d['param']}",
        f"flags=0x{d['flags']:02x}",
    ]
    if "uart_ts" in d:
        parts += [
            f"uart_ts={'on' if d['uart_ts'] else 'off'}",
            f"disp_inside={'on' if d['disp_inside'] else 'off'}",
            f"power_view={d['power_view']}",
        ]
    return " ".join(parts)


def status_loopback(flags: int) -> bool | None:
    """The actual UART loopback state from GET_STATUS flags; None on old firmware (no valid bit)."""
    if not flags & STATUS_FLAG_LOOPBACK_KNOWN:
        return None
    return bool(flags & STATUS_FLAG_LOOPBACK)


def saver_text(p: dict) -> str:
    return ("off" if p["saver"] == 0 else f"{p['saver']} min") + (
        " (dimmed)" if p["dimmed"] else ""
    )


def ota_send(
    call: Callable[[Callable[[Any], Any]], Any],
    img: bytes,
    progress: Callable[[int, int], None] = lambda done, total: None,
    target: int = 0,
    cut_at: int = 0,
) -> None:
    """Writes the app image into the Mate's other slot and lets it reboot into it. call(fn) runs
    fn(dev) (directly, or under the web server's lock: other requests go between the chunks).
    target OTA_BOOTLOADER / OTA_TABLE: a boot area update instead (img is the bootloader.bin /
    partition-table.bin; cut_at 1..3 = the bench's torn-commit hook)."""
    try:
        if target:
            call(
                lambda d: d.ctrl_transfer(
                    REQ_OUT,
                    OTA,
                    4,
                    BOOT_CUT_KEY if cut_at else 0,
                    struct.pack("<IBxxxI", len(img), target, cut_at),
                )
            )
        else:
            call(
                lambda d: d.ctrl_transfer(
                    REQ_OUT, OTA, 1, 0, struct.pack("<I", len(img))
                )
            )
    except usb.core.USBError as e:
        if target:
            raise UpdateError(
                "this firmware cannot update the boot area (older than the support for it): "
                "`dmctl update` the app first, or use --via-rom"
            ) from e
        raise UpdateError(
            "this firmware cannot update itself over USB (older than the OTA support): "
            "install the release once as described in README, then `dmctl update` works"
        ) from e
    ota_wait(call, lambda st: True)
    for off in range(0, len(img), OTA_CHUNK):
        # two buffers in the Mate: a chunk may go when at most one earlier is not written yet
        def free(st: dict, off: int = off) -> bool:
            return bool(st["written"] + OTA_CHUNK >= off)

        ota_wait(call, free)
        chunk = img[off : off + OTA_CHUNK]

        def send(d: Any, c: bytes = chunk) -> None:
            d.write(OTA_EP, c, 5000)

        call(send)
        progress(off + len(chunk), len(img))
    ota_wait(call, lambda st: st["written"] == len(img))
    call(lambda d: d.ctrl_transfer(REQ_IN, OTA, 2, 0, 16))
    # verified and made the boot partition; the Mate reboots a second later
    ota_wait(call, lambda st: st["state"] == "done")


def wait_for_mate(serial: str, timeout: float = 30.0) -> str:
    """Waits until the Mate with this serial number is back (after the reboot): its version."""
    end = time.monotonic() + timeout
    time.sleep(1.5)
    while time.monotonic() < end:
        with contextlib.suppress(*LINK_ERRORS):
            for d in find_all(serial):
                v = bytes(d.ctrl_transfer(REQ_IN, GET_VERSION, 0, 0, 64)).decode()
                usb.util.dispose_resources(d)
                return v
        time.sleep(0.5)
    raise UpdateError(f"the Mate did not come back within {timeout:g} s: replug it")


# A new image is confirmed once its display, sampler and USB are up, else the Mate restarts into the
# previous one after 60 s (dm_health.h): wait a little longer than that for the verdict.
CONFIRM_WAIT_S = 75.0


def wait_confirmed(
    serial: str, version: str, timeout: float = CONFIRM_WAIT_S
) -> tuple[str, str]:
    """After the reboot into `version`: ("confirmed" | "rolled back" | "unconfirmed", running version).
    "rolled back": the Mate is back on another version (the new image failed its health check)."""
    end = time.monotonic() + timeout
    running = version
    while True:
        with contextlib.suppress(*LINK_ERRORS):
            for d in find_all(serial):
                running = bytes(d.ctrl_transfer(REQ_IN, GET_VERSION, 0, 0, 64)).decode()
                pending = ota_status(d)["pending"] if running == version else False
                usb.util.dispose_resources(d)
                if running != version:
                    return "rolled back", running
                if not pending:
                    return "confirmed", running
                break
        if time.monotonic() > end:
            return "unconfirmed", running
        time.sleep(0.5)


def update(dev: usb.core.Device, args: argparse.Namespace) -> int:
    current = bytes(dev.ctrl_transfer(REQ_IN, GET_VERSION, 0, 0, 64)).decode()
    serial = dev.serial_number or ""
    try:
        if args.source:
            data = Path(args.source).read_bytes()
            img = app_from_zip(data) if args.source.endswith(".zip") else data
            label = args.source
        else:
            rel = latest_rust_release() if args.rust else latest_release()
            lane = "Rust prerelease" if args.rust else "C release"
            print(f"Mate: {current}  latest {lane}: {rel['tag']}  {rel['url']}")
            current_key = version_key(current)
            newer = is_newer(rel["tag"], current) or (
                args.rust and current_key is not None and current_key[3]
            )
            if args.check:
                return 10 if newer else 0
            if not newer and not args.force:
                print(
                    "not older than the latest release (--force to install it anyway)"
                )
                return 0
            img = release_image(rel)
            label = rel["tag"]
        project, version = image_info(img)
        if project != PROJECT:
            raise UpdateError(f"{label}: an image of {project!r}, not {PROJECT}")
        if args.check:  # an explicitly supplied image
            print(f"Mate: {current}  {label}: {version}")
            return 10 if is_newer(version, current) else 0
        print(f"updating {current} → {version} ({len(img) // 1024} KB) …")
        t0 = time.monotonic()

        def progress(done: int, total: int) -> None:
            print(f"\r  {100 * done // total:3d} %", end="", flush=True)

        ota_send(lambda fn: fn(dev), img, progress)
        print(f"\r  written and verified in {time.monotonic() - t0:.1f} s, rebooting …")
        usb.util.dispose_resources(dev)
        now = wait_for_mate(serial, CONFIRM_WAIT_S + 30)
        print(f"Mate: {now}")
        verdict, now = (
            wait_confirmed(serial, version) if now == version else ("rolled back", now)
        )
    except (UpdateError, OSError, zipfile.BadZipFile, KeyError, ValueError) as e:
        sys.exit(f"ERROR: {e}")
    if verdict == "confirmed":
        print(f"confirmed: {now} passed its health check (display, sampler, USB)")
        if not args.source and not args.rust:
            with contextlib.suppress(*LINK_ERRORS, UpdateError):
                hint = boot_hint(find(serial), rel)
                if hint:
                    print(hint)
        return 0
    if verdict == "rolled back":
        sys.exit(
            f"ERROR: rolled back: the Mate runs {now}, not {version} "
            "(the new firmware did not pass its health check)"
        )
    sys.exit(
        f"ERROR: {version} is running but not confirmed after {CONFIRM_WAIT_S:g} s "
        "(it will restart into the previous firmware)"
    )


# ── boot area: the bootloader at 0x0 and the partition table at 0x8000 (docs/design/bootloader-ota.md) ──


def boot_info(dev: Any) -> dict | None:
    """DM_REQ_OTA wValue 5: the bootloader's generation / SHA-256 / length and the table's MD5 as the Mate
    sees them; None from a firmware without it."""
    try:
        raw = bytes(
            dev.ctrl_transfer(REQ_IN, OTA, 5, 0, struct.calcsize(BOOT_INFO_FMT))
        )
        gen, flags, idf, sha, length, md5 = struct.unpack(BOOT_INFO_FMT, raw)
    except (usb.core.USBError, struct.error):
        return None
    return {
        "generation": gen,
        "dirty": bool(flags & 1),
        "idf": idf.split(b"\0")[0].decode(errors="replace"),
        "sha256": sha.hex() if length else "",
        "length": length,
        "table_md5": md5,
        "table": ba.table_kind(md5, ba.known_md5s()),
    }


def boot_text(i: dict) -> str:
    bl = (
        f"bootloader generation {i['generation']} (ESP-IDF {i['idf']}, sha256 {i['sha256'][:8]})"
        if i["length"]
        else "bootloader not valid"
    )
    kind = {
        "A": "A (no coredump)",
        "B": "B",
        "unknown": "unknown",
        "invalid": "not valid",
    }[i["table"]]
    return f"{bl}, partition table {kind}" + (
        " — the last update did not verify (dirty)" if i["dirty"] else ""
    )


def mate_is_rust(version: str) -> bool:
    return "-rust" in version


def bin_kind(data: bytes) -> str:
    """ "bootloader" / "table" / "app" / "" for a file: by its first bytes."""
    if data[:1] == b"\xe9":
        return (
            "app"
            if len(data) > 36 and data[32:36] == bytes.fromhex("3254cdab")
            else "bootloader"
        )
    return "table" if data[:2] == b"\xaa\x50" else ""


def boot_files_from_zip(data: bytes) -> tuple[bytes | None, bytes | None]:
    with zipfile.ZipFile(iolib.BytesIO(data)) as z:

        def pick(suffix: str) -> bytes | None:
            names = [n for n in z.namelist() if n.endswith(suffix)]
            return z.read(names[0]) if len(names) == 1 else None

        return pick("bootloader/bootloader.bin"), pick(
            "partition_table/partition-table.bin"
        )


def sums_of(url: str) -> dict[str, str]:
    sums: dict[str, str] = {}
    for line in http_get(url).decode().splitlines():
        if line.strip():
            digest, name = line.split(None, 1)
            sums[name.strip().lstrip("*")] = digest
    return sums


def release_boot_files(rel: dict) -> tuple[bytes | None, bytes | None]:
    """The release's bootloader.bin and partition-table.bin: its standalone assets
    (debug-mate-fw-bootloader-<tag>.bin …), else the ones inside its zip (older releases); checked against
    SHA256SUMS either way."""
    tag = rel["tag"]
    assets = rel.get("assets", {})
    sums = sums_of(rel["sums"])
    out: list[bytes | None] = []
    for kind in ("bootloader", "partition-table"):
        name = f"{PROJECT}-{kind}-{tag}.bin"
        if name in assets:
            data = http_get(assets[name])
            if hashlib.sha256(data).hexdigest() != sums.get(name):
                raise UpdateError(f"{name}: SHA-256 does not match SHA256SUMS")
            out.append(data)
        else:
            out.append(None)
    if all(out):
        return out[0], out[1]
    zname = rel["zip"].rsplit("/", 1)[1]
    data = http_get(rel["zip"])
    if hashlib.sha256(data).hexdigest() != sums.get(zname):
        raise UpdateError(f"{zname}: SHA-256 does not match SHA256SUMS")
    zb, zt = boot_files_from_zip(data)
    return out[0] or zb, out[1] or zt


def boot_sources(args: argparse.Namespace) -> tuple[bytes | None, bytes | None, str]:
    """(bootloader, table, label) from SOURCE (a release zip, or a bootloader.bin / partition-table.bin)
    or the latest release."""
    if args.source:
        data = Path(args.source).read_bytes()
        if zipfile.is_zipfile(iolib.BytesIO(data)):
            bl, table = boot_files_from_zip(data)
        else:
            kind = bin_kind(data)
            if kind not in ("bootloader", "table"):
                raise UpdateError(
                    f"{args.source}: neither a bootloader nor a partition table image"
                )
            bl, table = (data, None) if kind == "bootloader" else (None, data)
        return bl, table, args.source
    rel = latest_release()
    bl, table = release_boot_files(rel)
    return bl, table, rel["tag"]


def boot_plan(
    info: dict,
    bl: bytes | None,
    table: bytes | None,
    only: str | None,
    rust: bool,
    force: bool,
    label: str = "the source",
) -> dict:
    """What `update --bootloader` has to write, from the Mate's boot_info and the new files: {"steps":
    [("bootloader" | "table", bytes)], "notes": [...]}. The checks are the firmware's (dmbootarea.py,
    sections 4.2 and 5.1); raises UpdateError for a refusal."""
    steps: list[tuple[str, bytes]] = []
    notes: list[str] = []
    want_bl = only in (None, "bootloader")
    want_table = only in (None, "table")
    if want_bl and bl is None and only == "bootloader":
        raise UpdateError(f"{label} has no bootloader image")
    if want_table and table is None and only == "table":
        raise UpdateError(f"{label} has no partition table image")
    gen_after = info["generation"] if info["length"] else 0
    if want_bl and bl is not None:
        if len(bl) < 24:
            raise UpdateError(f"{label}: not a bootloader image")
        err, bi = ba.bl_check(bl, bl[2], bl[3], struct.unpack_from("<H", bl, 15)[0])
        if err != "OK":
            raise UpdateError(f"{label}: the bootloader is refused: {err}")
        if info["sha256"] == bi.sha256.hex():
            notes.append(f"bootloader generation {bi.generation}: already installed")
        else:
            if info["length"] and info["generation"] > bi.generation and not force:
                raise UpdateError(
                    f"{label} has bootloader generation {bi.generation}, the Mate runs "
                    f"{info['generation']}: --force to install the older one"
                )
            steps.append(("bootloader", bl))
            gen_after = bi.generation
    if want_table and table is not None:
        err, neu = ba.table_parse(table)
        if err == "OK":
            err = ba.table_check_host(neu, rust)
        if err != "OK":
            raise UpdateError(
                f"{label}: the partition table is refused: {err} (rule {ba.RULE.get(err, 1)})"
            )
        if info["table_md5"] == neu.md5:
            notes.append("partition table: already installed")
        else:
            if gen_after < ba.MIN_GENERATION:
                raise UpdateError(
                    "the partition table update needs bootloader generation 2 at 0x0 (the rescue hook): "
                    "update the bootloader first (without --only table)"
                )
            if rust and ba.storage_lost(info["table_md5"], neu):
                msg = (
                    "this table update erases `storage`, where the Rust firmware keeps its settings "
                    "(the C firmware's are in NVS and stay)"
                )
                if not force:
                    raise UpdateError(f"{msg}: --force to go on and lose them")
                notes.append(f"WARNING: {msg} — they are lost")
            steps.append(("table", table))
    return {"steps": steps, "notes": notes}


def rom_port_of(serial: str) -> Path:
    """The ROM download mode's serial port of the Mate with this USB serial (its MAC, without colons)."""
    mac = ":".join(serial[i : i + 2] for i in range(0, 12, 2)).upper()
    return Path(
        f"/dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_{mac}-if00"
    )


def wait_path(path: Path, timeout: float) -> bool:
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if path.exists():
            return True
        time.sleep(0.2)
    return path.exists()


def run_rom_writer(
    port: Path,
    bl: bytes | None,
    table: bytes | None,
    rust: bool,
    force: bool,
    backup: Path | None,
) -> None:
    """tools/bootarea_rom.py against the ROM's port: the same checks, the torn-write-safe order, a reset."""
    with tempfile.TemporaryDirectory(prefix="dmctl-boot-") as tmp:
        cmd = [str(Path(__file__).resolve().with_name("bootarea_rom.py")), str(port)]
        for flag, data, name in (
            ("--bootloader", bl, "bootloader.bin"),
            ("--table", table, "partition-table.bin"),
        ):
            if data is not None:
                (Path(tmp) / name).write_bytes(data)
                cmd += [flag, str(Path(tmp) / name)]
        if rust:
            cmd.append("--need-storage")
        if force:
            cmd.append("--force")
        if backup:
            cmd += ["--backup", str(backup)]
        r = subprocess.run(cmd, check=False)
    if r.returncode == 1:
        raise UpdateError(
            "the ROM write failed: the Mate stays in the ROM download mode, run it again"
        )
    if r.returncode:
        raise UpdateError("the ROM write was refused")


def boot_backup_path(serial: str) -> Path:
    d = (
        Path(os.environ.get("XDG_STATE_HOME") or Path.home() / ".local" / "state")
        / "dmctl"
    )
    d.mkdir(parents=True, exist_ok=True)
    return d / f"bootarea-{serial}-{time.strftime('%Y%m%d-%H%M%S')}.bin"


def boot_repair(
    serial: str,
    dev: Any | None,
    bl: bytes | None,
    table: bytes | None,
    rust: bool,
    force: bool,
) -> None:
    """Self-repair of a torn boot area update: the Mate is in (or is put into) the ROM download mode and the
    write is finished from there. A boot-looping chip that shows up as the ROM's port is caught on its
    first appearance."""
    port = rom_port_of(serial)
    if not port.exists() and dev is not None:
        with contextlib.suppress(usb.core.USBError):
            dev.ctrl_transfer(REQ_OUT, BOOTLOADER, 0, 0)
    if not wait_path(port, 25.0):
        raise UpdateError(
            "the Mate does not show up in the ROM download mode either: hold BOOT, replug it, then "
            "`dmctl update --bootloader --via-rom`"
        )
    print(f"repairing through the ROM download mode ({port.name}) …")
    time.sleep(1.0)
    run_rom_writer(port, bl, table, rust, force, boot_backup_path(serial))


def update_bootarea(args: argparse.Namespace) -> int:
    """`dmctl update --bootloader`: the boot area through the running firmware (or --via-rom)."""
    try:
        bl, table, label = boot_sources(args)
        if args.via_rom:
            return update_via_rom(args, bl, table)
        if (
            args.serial
            and not find_all(args.serial)
            and rom_port_of(args.serial.upper().replace(":", "")).exists()
        ):
            # no firmware running but the ROM's port is there (a torn update: the bootloader's boot loop, the
            # rescue hook's download mode): finish the write from the ROM
            print("the Mate is in the ROM download mode: finishing the update there")
            args.via_rom = True
            return update_via_rom(args, bl, table)
        dev = find(args.serial)
        serial = dev.serial_number or ""
        version = bytes(dev.ctrl_transfer(REQ_IN, GET_VERSION, 0, 0, 64)).decode()
        info = boot_info(dev)
        if info is None:
            raise UpdateError(
                f"{version} cannot update the boot area itself: `dmctl update` the app first "
                "(a release with this support), or use --via-rom"
            )
        rust = mate_is_rust(version)
        print(f"Mate: {version}: {boot_text(info)}")
        plan = boot_plan(info, bl, table, args.only, rust, args.force, label)
        for n in plan["notes"]:
            print(n)
        if args.check:
            print(
                f"{label}: "
                + (", ".join(n for n, _ in plan["steps"]) or "nothing")
                + " to update"
            )
            return 10 if plan["steps"] else 0
        if not plan["steps"]:
            print("the boot area is up to date")
            return 0
        for name, data in plan["steps"]:
            dev = boot_step(dev, serial, name, data, bl, table, rust, args.force)
    except (UpdateError, OSError, zipfile.BadZipFile, KeyError) as e:
        sys.exit(f"ERROR: {e}")
    print("the boot area is updated")
    return 0


def boot_step(
    dev: Any,
    serial: str,
    name: str,
    data: bytes,
    bl: bytes | None,
    table: bytes | None,
    rust: bool,
    force: bool,
) -> Any:
    """One target through the firmware; returns the Mate's device handle after its reboot."""
    target = OTA_BOOTLOADER if name == "bootloader" else OTA_TABLE
    print(f"updating the {name} ({len(data)} B) …")

    def progress(done: int, total: int) -> None:
        print(f"\r  {100 * done // total:3d} %", end="", flush=True)

    t0 = time.monotonic()
    repair = False
    try:
        ota_send(lambda fn: fn(dev), data, progress, target)
        print(f"\r  written and verified in {time.monotonic() - t0:.1f} s, rebooting …")
        usb.util.dispose_resources(dev)
        wait_for_mate(serial, 45)
    except OtaError as e:
        print()
        if e.code == OTA_E_SAME:
            print(f"the {name} is already installed")
            return dev
        if e.code != OTA_E_COMMIT:
            raise
        print(f"{e} — finishing it over the ROM download mode")
        repair = True
    except UpdateError:
        # no Mate after the reboot: a torn commit leaves the ROM's port (bootloader) or the rescue
        # hook's download mode (table)
        print("\nthe Mate did not come back — looking for its ROM download mode")
        repair = True
    if repair:
        boot_repair(
            serial,
            dev,
            data if name == "bootloader" else None,
            data if name == "table" else None,
            rust,
            force,
        )
        wait_for_mate(serial, 45)
    dev = find(serial)
    info = boot_info(dev)
    if info is None:
        raise UpdateError("the Mate is back, but does not report its boot area")
    ok = (
        info["sha256"]
        == ba.bl_check(data, data[2], data[3], struct.unpack_from("<H", data, 15)[0])[
            1
        ].sha256.hex()
        if name == "bootloader"
        else info["table_md5"] == ba.table_parse(data)[1].md5
    )
    if not ok:
        raise UpdateError(
            f"the Mate is back, but its {name} is not the new one: {boot_text(info)}"
        )
    print(f"the {name} is updated: {boot_text(info)}")
    return dev


def update_via_rom(
    args: argparse.Namespace, bl: bytes | None, table: bytes | None
) -> int:
    """`update --bootloader --via-rom`: the ROM download mode, no firmware support needed (and the repair
    path). The Mate may be running (it is put into the ROM) or already be there (--port, or its serial)."""
    devs = find_all(args.serial)
    serial = args.serial.upper().replace(":", "") if args.serial else ""
    version = ""
    dev = None
    if len(devs) == 1:
        dev = devs[0]
        serial = dev.serial_number or serial
        version = bytes(dev.ctrl_transfer(REQ_IN, GET_VERSION, 0, 0, 64)).decode()
        info = boot_info(dev)
        if info:
            print(f"Mate: {version}: {boot_text(info)}")
    if args.only == "bootloader":
        table = None
    elif args.only == "table":
        bl = None
    if args.port:
        port = Path(args.port)
    elif serial:
        port = rom_port_of(serial)
    else:
        raise UpdateError(
            "no Mate running: give its ROM port with --port (/dev/serial/by-id/usb-Espressif_…)"
        )
    # unknown firmware (the Mate is already in the ROM): assume Rust, which needs `storage`
    rust = mate_is_rust(version) if version else True
    if args.check:
        raise UpdateError("--check needs the running firmware (without --via-rom)")
    if not port.exists():
        if dev is None:
            raise UpdateError(
                f"{port} does not exist: replug the Mate (BOOT held) or run it without --via-rom"
            )
        print("→ the Mate goes to the ROM download mode …")
        with contextlib.suppress(usb.core.USBError):
            dev.ctrl_transfer(REQ_OUT, BOOTLOADER, 0, 0)
        usb.util.dispose_resources(dev)
        if not wait_path(port, 30.0):
            raise UpdateError(
                f"{port} did not appear: hold BOOT and replug, then run this again"
            )
        time.sleep(1.0)
    run_rom_writer(
        port, bl, table, rust, args.force, boot_backup_path(serial or "mate")
    )
    if serial:
        now = wait_for_mate(serial, 45)
        print(f"Mate: {now}")
        info = boot_info(find(serial))
        if info:
            print(boot_text(info))
    return 0


def boot_hint(dev: Any, rel: dict) -> str:
    """A line for a plain `dmctl update` when the Mate's boot area differs from the release's; "" when it is
    the same, cannot be told, or the release has no boot area files."""
    info = boot_info(dev)
    if info is None:
        return ""
    try:
        bl, table = release_boot_files(rel)
    except (UpdateError, OSError, zipfile.BadZipFile, KeyError, ValueError):
        return ""
    differs = []
    if (
        bl
        and ba.bl_check(bl, bl[2], bl[3], struct.unpack_from("<H", bl, 15)[0])[
            1
        ].sha256.hex()
        != info["sha256"]
    ):
        differs.append("bootloader")
    if table and ba.table_parse(table)[1].md5 != info["table_md5"]:
        differs.append("partition table")
    if not differs:
        return ""
    return (
        f"note: the Mate's {' and '.join(differs)} differ from {rel['tag']}'s ({boot_text(info)}): "
        "`dmctl update --bootloader` brings them up to date (not part of a plain update)"
    )


def emu_now(live: str) -> dict:
    """The emulated device the live view names ("emulating BMP280 at 0x76: …"): its kind, address."""
    m = re.match(r"emulating (\S+) at 0x([0-9A-Fa-f]{2})", live)
    if not m or m[1].lower() not in EMU_KINDS:
        return {"emu": "", "emu_at": 0}
    return {"emu": m[1].lower(), "emu_at": int(m[2], 16)}


def coredump_info(dev: usb.core.Device) -> dict[str, str]:
    """The stored crash's summary (DM_REQ_COREDUMP): state none / ok / corrupt / no-partition and,
    for a dump, task, pc, bt, reason, elf_sha, size; {} from a firmware without it."""
    try:
        raw = bytes(dev.ctrl_transfer(REQ_IN, COREDUMP, 0, 0, 512)).decode(
            errors="replace"
        )
    except usb.core.USBError:
        return {}
    return dict(line.split("=", 1) for line in raw.splitlines() if "=" in line)


def toolchain_tool(name: str) -> str | None:
    """An ESP-IDF toolchain binary (xtensa-esp32s3-elf-<name>), newest first, or None."""
    found = sorted(
        Path.home().glob(
            f".espressif/tools/xtensa-esp-elf/*/xtensa-esp-elf/bin/xtensa-esp32s3-elf-{name}"
        )
    )
    return str(found[-1]) if found else None


def symbolize(elf: Path, addrs: list[int]) -> list[str]:
    """'function at file:line' per address: addr2line from ESP-IDF's toolchain when installed,
    else the function from the ELF's symbol table (pyelftools)."""
    a2l = toolchain_tool("addr2line")
    if a2l:
        r = subprocess.run(
            [a2l, "-pfiaC", "-e", str(elf)] + [f"0x{a:08x}" for a in addrs],
            capture_output=True,
            text=True,
            check=False,
        )
        lines = r.stdout.splitlines()
        if r.returncode == 0 and len(lines) == len(addrs):
            return [ln.split(": ", 1)[-1] for ln in lines]
    from elftools.elf.elffile import ELFFile  # only this command needs it
    from elftools.elf.sections import SymbolTableSection

    funcs: list[tuple[int, int, str]] = []
    with open(elf, "rb") as f:
        tab = ELFFile(f).get_section_by_name(".symtab")
        for sym in tab.iter_symbols() if isinstance(tab, SymbolTableSection) else []:
            if sym["st_info"]["type"] == "STT_FUNC" and sym["st_value"]:
                funcs.append((sym["st_value"], sym["st_size"], sym.name))
    out = []
    for a in addrs:
        hit = next(
            (f"{n}+0x{a - v:x}" for v, size, n in funcs if v <= a < v + max(size, 1)),
            "??",
        )
        out.append(hit)
    return out


def coredump_elf(info: dict[str, str], given: str | None, version: str) -> Path | None:
    """The app ELF of the crashed firmware: --elf, else this tree's build, else the published release
    of the running version — each only when its SHA-256 starts with the dump's elf_sha."""
    sha = info.get("elf_sha", "")

    def matches(p: Path) -> bool:
        return p.is_file() and hashlib.sha256(p.read_bytes()).hexdigest().startswith(
            sha
        )

    if given:
        p = Path(given)
        if not matches(p):
            print(
                f"warning: {p} is not the crashed firmware's ELF (sha {sha}…)",
                file=sys.stderr,
            )
        return p
    local = Path(__file__).resolve().parent.parent / "build" / f"{PROJECT}.elf"
    if sha and matches(local):
        return local
    if sha and version_key(version) and "-" not in version:
        cache = Path(tempfile.gettempdir()) / f"{PROJECT}-{version}.elf"
        with contextlib.suppress(OSError, ValueError, KeyError):
            if not cache.is_file():
                rel = release_json(f"tags/{version}")
                url = next(
                    a["browser_download_url"]
                    for a in rel["assets"]
                    if a["name"].endswith(".elf")
                )
                cache.write_bytes(http_get(url))
            if matches(cache):
                return cache
    return None


def coredump(dev: usb.core.Device, args: argparse.Namespace) -> int:
    if args.crash_test:
        serial = dev.serial_number or ""
        with contextlib.suppress(usb.core.USBError):
            dev.ctrl_transfer(REQ_IN, COREDUMP, 2, 0xC0DE, 512)
        print("crash test: the Mate aborts and writes a core dump …")
        usb.util.dispose_resources(dev)
        time.sleep(3)
        wait_for_mate(serial)
        devs = find_all(serial)
        if len(devs) != 1:
            sys.exit("ERROR: the Mate did not come back")
        dev = devs[0]
    info = {}
    for _ in range(40):  # right after a boot the firmware is still reading the dump
        info = coredump_info(dev)
        if info:
            break
        time.sleep(0.25)
    state = info.get("state", "")
    if not info:
        sys.exit("ERROR: this firmware does not keep core dumps (older than v0.3.0)")
    if state == "no-partition":
        sys.exit(
            "no coredump partition: this Mate's partition table predates it — `dmctl update --bootloader` "
            "brings the partition table (and the bootloader) up to date; an app update keeps the old table"
        )
    if state == "none":
        print("no crash stored")
        return 0
    print(f"core dump: {state}, {info.get('size', '?')} B")
    if state == "ok":
        reason = info.get("reason") or "?"
        print(f"crash in task {info.get('task', '?')!r}: {reason}")
        addrs = [int(x, 16) for x in info.get("bt", "").split()]
        elf = coredump_elf(
            info,
            args.elf,
            bytes(dev.ctrl_transfer(REQ_IN, GET_VERSION, 0, 0, 64)).decode(),
        )
        names = symbolize(elf, addrs) if elf and addrs else ["" for _ in addrs]
        print(
            f"backtrace{' (corrupted after this)' if info.get('bt_corrupted') == '1' else ''}:"
        )
        for a, n in zip(addrs, names, strict=True):
            print(f"  0x{a:08x}  {n}")
        if not elf:
            print(
                f"(no ELF with SHA {info.get('elf_sha', '?')}…: pass --elf build/{PROJECT}.elf of that build)",
                file=sys.stderr,
            )
    if args.output:
        size = int(info.get("size", "0"))
        data = bytearray()
        while len(data) < size:
            off = len(data)
            data += bytes(
                dev.ctrl_transfer(
                    REQ_IN,
                    COREDUMP_READ,
                    off & 0xFFFF,
                    off >> 16,
                    min(4096, size - off),
                )
            )
        Path(args.output).write_bytes(data)
        print(
            f"{args.output}: {len(data)} B — esp-coredump info_corefile --core-format raw -c {args.output} <app.elf>"
        )
    if args.erase:
        dev.ctrl_transfer(REQ_IN, COREDUMP, 1, 0, 512)
        for _ in range(40):
            time.sleep(0.25)
            if coredump_info(dev).get("state") == "none":
                print("erased")
                break
    return 0


# ── the Mate shared between sessions: a lease (several coding agents work on one desk) ─────────
#
# A lock per Mate (its USB serial) in $XDG_RUNTIME_DIR: who holds it, a token, until when. A
# session takes it (`dmctl lock take --who …`), passes the token with every command (`--lock TOKEN`
# or DMCTL_LOCK) — each use renews the lease — and releases it. Commands that change the Mate or
# drive the target refuse (exit 75) while someone else holds it; reading always works, and with
# nobody holding it everything works as before (a person at the desk does nothing special).
LOCK_EXIT = 75
LOCK_TTL_MIN = 30.0
# What may run while another session holds the Mate: it only reads.
LOCK_FREE = {
    "status",
    "version",
    "diag",
    "log",
    "monitor",
    "screenshot",
    "ina-read",
    "docs",
    "completion",
    "lock",
}


def lock_read_only(cmd: str, args: argparse.Namespace) -> bool:
    """Whether this invocation only reads (runs while another session holds the Mate)."""
    if cmd in LOCK_FREE:
        return True
    get = args.__dict__.get
    return {
        "port": not get("mode") and not get("pullups"),
        "board": not get("probe"),
        "coredump": not get("erase") and not get("crash_test"),
        "update": bool(get("check")),
        "backlight": get("percent") is None,
        "leds": get("state") is None
        or (get("state") == "back" and get("value") is None),
        "saver": get("minutes") is None,
        "rotate": get("degrees") is None,
        "boot": get("screen") is None,
        "wheel": get("direction") is None,
        "timestamps": get("state") is None,
        "fit": get("state") is None,
        "loopback": get("state") is None,
        "view": get("which") is None,
        "corner": get("radius") is None,
        "display": bool(get("demo") or get("port")),  # not through the Mate
    }.get(cmd, False)


class LockHeld(Exception):
    pass


def lock_dir() -> Path:
    return Path(os.environ.get("XDG_RUNTIME_DIR") or tempfile.gettempdir())


def lock_path(serial: str) -> Path:
    return lock_dir() / f"debug-mate-{(serial or 'any').upper()}.lock"


@contextlib.contextmanager
def _lock_file(path: Path):  # type: ignore[no-untyped-def]
    """The lock's JSON under an flock (read-modify-write by several processes)."""
    with open(path, "a+", encoding="utf-8") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        try:
            f.seek(0)
            text = f.read().strip()
            try:
                state = json.loads(text) if text else None
            except ValueError:
                state = None
            if state and state.get("until", 0) < time.time():
                state = None  # expired: its holder stopped renewing it
            if state and not lock_holder_alive(state):
                state = None  # its process is gone (killed, the terminal closed): no lease left behind
            box: dict[str, dict | None] = {"state": state}
            yield box
            f.seek(0)
            f.truncate()
            if box["state"]:
                f.write(json.dumps(box["state"]))
        finally:
            fcntl.flock(f, fcntl.LOCK_UN)


def lock_holder_alive(st: dict) -> bool:
    """A lease held by a process (web, display, `lock run`) lives only as long as that process on this
    host; a session's lease (`lock take`) has no pid and lives by its time alone."""
    pid = st.get("pid")
    if not pid or st.get("host") != socket.gethostname():
        return True
    try:
        os.kill(int(pid), 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        pass  # someone else's process: alive
    return True


def lock_state(path: Path) -> dict | None:
    with _lock_file(path) as box:
        return box["state"]


def lock_describe(st: dict) -> str:
    since = time.strftime("%H:%M", time.localtime(st["since"]))
    until = time.strftime("%H:%M", time.localtime(st["until"]))
    held = f"while pid {st['pid']} runs, " if st.get("pid") else ""
    return f"{st['who']} (since {since}, {held}until {until} unless renewed)"


def lock_take(
    path: Path,
    who: str,
    ttl_min: float | None = None,
    token: str | None = None,
    pid: int | None = None,
) -> str:
    """The lease for `who`; renewed when `token` is the holder's. Raises LockHeld otherwise.
    `pid`: a new lease ends with that process too (lock_holder_alive); a renewal keeps the holder's."""
    with _lock_file(path) as box:
        st = box["state"]
        if st and st["token"] != token:
            raise LockHeld(st)
        now = time.time()
        if ttl_min is None:  # a renewal keeps the holder's lease time
            ttl_min = float(st.get("ttl_min", LOCK_TTL_MIN)) if st else LOCK_TTL_MIN
        box["state"] = {
            "who": who if not st else st["who"],
            "token": st["token"] if st else (token or secrets.token_hex(4)),
            "since": st["since"] if st else now,
            "until": now + ttl_min * 60,
            "ttl_min": ttl_min,
        }
        owner = st.get("pid") if st else pid
        if owner:
            box["state"] |= {
                "pid": owner,
                "host": st["host"] if st else socket.gethostname(),
            }
        return str(box["state"]["token"])


def lock_guard(path: Path, token: str | None) -> None:
    """Before a command that changes the Mate: free, or held with this token (renewed)."""
    with _lock_file(path) as box:
        st = box["state"]
        if not st:
            return
        if st["token"] != token:
            raise LockHeld(st)
        st["until"] = time.time() + st.get("ttl_min", LOCK_TTL_MIN) * 60


def lock_release(path: Path, token: str | None, force: bool = False) -> dict | None:
    """Releases it (the holder, or force); returns the state it had."""
    with _lock_file(path) as box:
        st = box["state"]
        if st and st["token"] != token and not force:
            raise LockHeld(st)
        box["state"] = None
        return st


def lock_held_message(st: dict) -> str:
    """Why a command was refused — or, when it had waited (--wait / DMCTL_LOCK_WAIT), gave up."""
    wait_s = lock_wait_seconds(argparse.Namespace())
    if wait_s:
        return (
            f"gave up after {wait_s:g} s: the Mate is still in use by {lock_describe(st)} "
            "(`dmctl lock status` shows it); try again later or ask that session"
        )
    return (
        f"the Mate is in use by {lock_describe(st)} — `dmctl --wait …` waits for it "
        "(`dmctl lock status` shows who), or ask that session; "
        "`dmctl lock release --force` only if it is gone"
    )


_W = TypeVar("_W")
LOCK_WAIT_ENV = "DMCTL_LOCK_WAIT"
LOCK_POLL_S = 0.5  # the lease is a JSON file, not a held flock: a short poll of it (cheap, no busy loop)
LOCK_NOTE_S = 60.0  # while waiting: the holder's line again this often


def lock_wait_seconds(args: argparse.Namespace) -> float:
    """How long to wait for a lease another session holds: 0 = do not (refuse, exit 75). `--wait`
    alone waits for ever, `--wait --wait-timeout S` (`lock … --wait --timeout S`) S seconds;
    DMCTL_LOCK_WAIT=S is the same for every command of a session (`inf` = for ever)."""
    if args.__dict__.get("wait"):
        t = args.__dict__.get("wait_timeout")
        return math.inf if t is None else max(0.0, float(t))
    env = os.environ.get(LOCK_WAIT_ENV, "").strip()
    try:
        return max(0.0, float(env)) if env else 0.0
    except ValueError:
        sys.exit(f"{LOCK_WAIT_ENV} is a number of seconds (or inf), not {env!r}")


def lock_waiting(
    path: Path,
    attempt: Callable[[], _W],
    wait_s: float,
    sleep: Callable[[float], None] = time.sleep,
    clock: Callable[[], float] = time.monotonic,
) -> _W:
    """`attempt()` (it raises LockHeld while another session holds the Mate), repeated until it
    works or `wait_s` seconds have passed (then the last LockHeld). One line on stderr says who
    holds it and since when — when the wait starts, when the holder changes, then every minute.
    A holder that goes away (its process ended, its lease expired) is noticed by the next poll."""
    t0 = clock()
    shown: tuple[str, float] | None = None
    last = t0
    while True:
        try:
            return attempt()
        except LockHeld as e:
            st = e.args[0]
            left = wait_s - (clock() - t0)
            if left <= 0:
                raise
            key = (st.get("token", ""), st.get("since", 0.0))
            if shown != key or clock() - last >= LOCK_NOTE_S:
                shown, last = key, clock()
                waited = int(clock() - t0)
                print(
                    f"waiting for the Mate: held by {lock_describe(st)}"
                    + (
                        f" — waited {waited // 60}m{waited % 60:02d}s" if waited else ""
                    ),
                    file=sys.stderr,
                    flush=True,
                )
            sleep(min(LOCK_POLL_S, left))


def lock_status_main(path: Path, token: str | None, as_json: bool) -> int:
    """Quick query: free (0), held by this session's token (0) or by someone else (75)."""
    st = lock_state(path)
    mine = bool(st) and st is not None and st["token"] == token
    if as_json:
        out = None
        if st:
            out = {
                k: st[k] for k in ("who", "since", "until", "pid", "host") if k in st
            }
            out["mine"] = mine
        print(json.dumps({"held": bool(st), "lease": out}))
    elif st:
        print(f"held by {lock_describe(st)}" + (" (this session)" if mine else ""))
    else:
        print("free")
    return 0 if not st or mine else LOCK_EXIT


def lock_main(args: argparse.Namespace, serial: str) -> int:
    path = lock_path(serial)
    token = args.lock or os.environ.get("DMCTL_LOCK")
    wait_s = lock_wait_seconds(args)
    try:
        if args.op in ("status", "who"):
            return lock_status_main(path, token, args.json)
        if args.op == "take":
            tok = lock_waiting(
                path, lambda: lock_take(path, args.who, args.ttl, token), wait_s
            )
            st = lock_state(path) or {}
            print(tok)
            print(
                f"held: {lock_describe(st)}; for the next commands: export DMCTL_LOCK={tok}"
                f" (or --lock {tok}), at the end: dmctl lock release",
                file=sys.stderr,
            )
        elif args.op == "release":
            had = lock_release(path, token, args.force)
            print(f"released ({lock_describe(had)})" if had else "it was free")
        elif args.op == "check":
            lock_waiting(path, lambda: lock_guard(path, token), wait_s)
        elif args.op == "run":
            if not args.command:
                sys.exit("usage: dmctl lock run --who TEXT -- COMMAND …")
            return run_locked(path, args.who, args.ttl, token, args.command, wait_s)
        else:  # show
            now = lock_state(path)
            print(f"held by {lock_describe(now)}" if now else "free")
    except LockHeld as e:
        print(lock_held_message(e.args[0]), file=sys.stderr)
        return LOCK_EXIT
    return 0


@contextlib.contextmanager
def lock_heartbeat(path: Path, token: str, ttl_min: float):  # type: ignore[no-untyped-def]
    """Renews the lease while a long command runs (an OpenOCD / GDB session, a test loop): it
    must not expire under it and let another session in."""
    stop = threading.Event()

    def beat() -> None:
        while not stop.wait(max(0.5, min(ttl_min * 60 / 3, 300.0))):
            with contextlib.suppress(LockHeld, OSError):
                lock_guard(path, token)

    t = threading.Thread(target=beat, daemon=True)
    t.start()
    try:
        yield
    finally:
        stop.set()
        t.join()


def child_env(env: os._Environ[str] | dict[str, str]) -> dict[str, str]:
    """The environment for a command run under the lease: without the virtualenv uv runs dmctl in
    (its python first on the PATH would shadow the one the command expects, e.g. ESP-IDF's with
    pyserial for tools/flash.sh)."""
    out = dict(env)
    venv = out.pop("VIRTUAL_ENV", None)
    if venv:
        out.pop("VIRTUAL_ENV_PROMPT", None)
        drop = {str(Path(venv) / "bin"), str(Path(venv) / "Scripts")}
        out["PATH"] = os.pathsep.join(
            p for p in out.get("PATH", "").split(os.pathsep) if p not in drop
        )
    return out


def run_locked(
    path: Path,
    who: str,
    ttl_min: float | None,
    token: str | None,
    cmd: list[str],
    wait_s: float | None = None,
) -> int:
    """`cmd` under the lease: this session's (token), else one taken for the command only; renewed
    while it runs. Raises LockHeld when someone else holds it (after `wait_s` seconds of waiting
    for it; None = DMCTL_LOCK_WAIT, unset = not at all)."""
    mine = token is not None and (lock_state(path) or {}).get("token") == token
    tok = lock_waiting(
        path,
        lambda: lock_take(path, who, ttl_min, token, os.getpid()),
        lock_wait_seconds(argparse.Namespace()) if wait_s is None else wait_s,
    )
    ttl = float((lock_state(path) or {}).get("ttl_min", LOCK_TTL_MIN))
    try:
        with lock_heartbeat(path, tok, ttl):
            return subprocess.run(
                cmd, env=child_env(os.environ) | {"DMCTL_LOCK": tok}, check=False
            ).returncode
    finally:
        if not mine:  # taken for this command only
            lock_release(path, tok)


# ── SWD through the Mate: the OpenOCD shipped with ESP-IDF, under the lease ─────────────────────
OPENOCD_GLOB = ".espressif/tools/openocd-esp32/*/openocd-esp32"


def openocd_dir() -> Path:
    """$OPENOCD (its install directory), else the newest OpenOCD of ESP-IDF in ~/.espressif."""
    if os.environ.get("OPENOCD"):
        return Path(os.environ["OPENOCD"])
    found = sorted(Path.home().glob(OPENOCD_GLOB))
    if not found:
        raise SystemExit(
            f"ERROR: no OpenOCD in ~/{OPENOCD_GLOB} (install ESP-IDF, or set OPENOCD)"
        )
    return found[-1]


def swd_argv(
    ocd: Path,
    target: str,
    speed: int,
    commands: list[str],
    serial: str = "",
    keep_debug: bool = False,
) -> list[str]:
    """The OpenOCD command line: the Mate as a CMSIS-DAP probe, `target/<target>.cfg`; with
    commands init → commands → shutdown (an nRF52's debug domain powered down again, else it
    draws ~1 mA more), without them a server for GDB (:3333) / telnet (:4444)."""
    cfg = Path(__file__).resolve().parent / "openocd" / "debug-mate.cfg"
    argv = [
        str(ocd / "bin" / "openocd"),
        "-s",
        str(ocd / "share" / "openocd" / "scripts"),
        "-f",
        str(cfg),
    ]
    if serial:
        argv += ["-c", f"adapter serial {serial}"]
    argv += ["-f", f"target/{target}.cfg", "-c", f"adapter speed {speed}"]
    if not commands:
        return argv
    argv += ["-c", "init"]
    for c in commands:
        argv += ["-c", c]
    if target.endswith("nrf52") and not keep_debug:
        argv += ["-c", "nrf52.dap dpreg 4 0"]
    return argv + ["-c", "shutdown"]


def swd(args: argparse.Namespace, serial: str) -> int:
    commands = list(args.commands) + list(args.command)
    argv = swd_argv(
        openocd_dir(),
        args.target,
        args.speed,
        commands,
        args.serial or "",
        args.keep_debug,
    )
    who = f"dmctl swd ({os.environ.get('USER', '?')} pid {os.getpid()})"
    try:
        return run_locked(
            lock_path(serial),
            who,
            None,
            args.lock or os.environ.get("DMCTL_LOCK"),
            argv,
        )
    except LockHeld as e:
        print(lock_held_message(e.args[0]), file=sys.stderr)
        return LOCK_EXIT


def lock_serial(args: argparse.Namespace) -> str:
    """The Mate whose lock it is: --serial, else the one connected; "" without one."""
    if args.serial:
        return str(args.serial).upper().replace(":", "")
    try:
        devs = find_all(None)
    except (usb.core.NoBackendError, usb.core.USBError):
        devs = []  # no libusb / no access (`tui`, `web` start without one)
    if len(devs) == 1:
        return devs[0].serial_number or ""
    if not devs:
        # The Mate is off the bus for a moment (a restart, an update, the host re-enumerating):
        # the lease of the one Mate somebody holds, not a separate "any" lock beside it.
        held = lock_held_serials()
        if len(held) == 1:
            return held[0]
    return ""


def lock_held_serials() -> list[str]:
    """The Mates (USB serials) whose lease someone holds now, from the lock directory."""
    out = []
    for f in sorted(lock_dir().glob("debug-mate-*.lock")):
        serial = f.name.removeprefix("debug-mate-").removesuffix(".lock")
        if serial != "ANY" and lock_state(f):
            out.append(serial)
    return out


def web_status(dev: usb.core.Device, samples: Any = None) -> dict:
    """/api/status for the Web UI, assembled from USB vendor requests. Optional requests
    that a firmware does not know degrade to harmless defaults, with `caps` saying what
    the page may use (host stream statistics/graph are computed on the PC)."""

    def opt(fn: Callable[[], Any], default: Any) -> Any:
        try:
            return fn()
        except (usb.core.USBError, ValueError, struct.error, IndexError, OSError):
            return default

    raw = bytes(dev.ctrl_transfer(REQ_IN, GET_STATUS, 0, 0, 64))
    _v, target, rng, flags, baud, u, i, p, ah, wh, el, rx, tx, up = status_fields(raw)
    # The Mate shows smoothed display values; the host stream can compute the same ones.
    smoothed = samples.display() if samples is not None else None
    if smoothed:
        u, i, p = smoothed["U"], smoothed["I"], smoothed["P"]
    dark_flags = opt(
        lambda: int(bytes(dev.ctrl_transfer(REQ_IN, DARK, DARK_QUERY, 0, 1))[0]),
        None,
    )

    def sampler_fields() -> tuple[int, int, float, float]:
        sm = bytes(dev.ctrl_transfer(REQ_IN, GET_SAMPLER, 0, 0, 64))
        rate, _a, errs, _sw, _bl, wmin, wmax = struct.unpack_from("<IIIIIff", sm)
        return rate, errs, wmin, wmax

    rate, errs, wmin, wmax = opt(sampler_fields, (0, 0, 0.0, 0.0))
    iavg, imin, imax, pmax = opt(
        lambda: struct.unpack(
            "<ffff", bytes(dev.ctrl_transfer(REQ_IN, STATS, 0, 0, 16))
        ),
        (0.0, 0.0, 0.0, 0.0),
    )
    ab = opt(
        lambda: struct.unpack(
            "<BI", bytes(dev.ctrl_transfer(REQ_IN, AUTOBAUD, 0, 0, 5))
        ),
        (0, 0),
    )
    heap = opt(
        lambda: struct.unpack(
            "<IIII", bytes(dev.ctrl_transfer(REQ_IN, GET_HEAP, 0, 0, 16))
        ),
        (0, 0, 0, 0),
    )
    diag = opt(
        lambda: struct.unpack("<II", bytes(dev.ctrl_transfer(REQ_IN, DIAG, 0, 0, 8))),
        None,
    )
    backlight = opt(lambda: bytes(dev.ctrl_transfer(REQ_IN, BACKLIGHT, 0, 0, 1))[0], 0)
    corner_r = opt(
        lambda: int.from_bytes(
            bytes(dev.ctrl_transfer(REQ_IN, GET_CORNER, 0, 0, 2)), "little"
        ),
        0,
    )
    port = opt(
        lambda: (
            (pi := port_info(dev))
            | (live := {"live": port_live(dev) if pi["mode"] != "uart" else ""})
            | emu_now(live["live"])
        ),
        {
            "mode": "uart",
            "io": "levels",
            "port": "?",
            "role": "master",
            "pullups": "off",
            "live": "",
            "emu": "",
            "emu_at": 0,
        },
    )
    board = opt(
        lambda: board_info(dev),
        {},
    )
    return {
        "version": bytes(dev.ctrl_transfer(REQ_IN, GET_VERSION, 0, 0, 64)).decode(),
        "uptime_s": up // 1000,
        "ina": bool(flags & 1),
        "calib": bool(flags & 2),
        "raw": bool(flags & 8),
        "loopback": status_loopback(flags),
        "range": rng,
        "U": u,
        "I": i,
        "P": p,
        "I_win_min": wmin,
        "I_win_max": wmax,
        "rate": rate,
        "i2c_errors": errs,
        "stats": {
            "Q_Ah": ah,
            "E_Wh": wh,
            "I_avg": iavg,
            "I_min": imin,
            "I_max": imax,
            "P_max": pmax,
            "t_s": el,
        },
        "uart": {
            "target": "grove" if target else "xiao",
            "baud": baud,
            "rx": rx,
            "tx": tx,
            "pc_open": bool(flags & 4),
            "autobaud": ab[0],
            "autobaud_measured": ab[1],
        },
        "emu_kinds": {
            k: {"addrs": EMU_ADDRS[k], "values": EMU_VALUES[k]} for k in EMU_KINDS
        },
        "port": port,
        "board": {
            "summary": board_text(b := board),
            "chip": b.get("chip", ""),
            "firmware": b.get("firmware", ""),
            "uart_chip": b.get("uart_chip", ""),
            "uart_firmware": b.get("uart_firmware", ""),
            "bootloader": b.get("bootloader") or b.get("uart_bootloader") or "",
            "present": b.get("present") == "1",
            "state": b.get("state", ""),
            "idcode": b.get("idcode", ""),
            "deviceid": b.get("deviceid", ""),
        },
        "last_reset": "" if diag is None else RESET_REASONS.get(diag[0], str(diag[0])),
        "coredump": coredump_info(dev).get("state", ""),
        "backlight": backlight,
        "dark_known": dark_flags is not None,
        "backlight_off": bool(dark_flags & DARK_BACKLIGHT)
        if dark_flags is not None
        else False,
        "leds_off": bool(dark_flags & DARK_LEDS) if dark_flags is not None else False,
        **prefs_status(dev),
        "corner_r": corner_r,
        "heap_internal": heap[0],
        "caps": samples.caps() if samples is not None else empty_caps(),
        "stream": samples.state() if samples is not None else empty_stream(),
        "measure": samples.stats() if samples is not None else empty_measure(),
    }


def web_log(dev: usb.core.Device, after: int, max_n: int) -> dict:
    lines = []
    for back in range(max_n):
        line = log_line(dev, back)
        if line is None or line[0] <= after:
            break
        lines.append(line)
    up_ms = status_fields(bytes(dev.ctrl_transfer(REQ_IN, GET_STATUS, 0, 0, 64)))[13]
    # Over USB the open-line state is unknown: treat the newest line as open so the page
    # re-fetches it until the next one starts (same effect as the firmware's flag).
    return {
        "lines": [
            {
                "seq": seq,
                "t_ms": t_ms,
                "cont": bool(flags & 1),
                "open": k == 0,
                "text": text,
            }
            for k, (seq, t_ms, flags, text) in reversed(list(enumerate(lines)))
        ],
        "uptime_ms": up_ms,
    }


WEB_BODY_MAX = 16 * UART_TX_MAX  # a console line, generously


def int_param(q: dict[str, str], key: str, default: int, lo: int, hi: int) -> int:
    """Integer query parameter within [lo, hi]; ValueError (→ HTTP 400) otherwise."""
    v = int(q.get(key, default))
    if not lo <= v <= hi:
        raise ValueError(f"{key} must be {lo}..{hi}")
    return v


def choice(q: dict[str, str], key: str, allowed: tuple[str, ...]) -> str | None:
    """Optional query parameter from a fixed set; ValueError (→ HTTP 400) otherwise."""
    v = q.get(key)
    if v is not None and v not in allowed:
        raise ValueError(f"{key} must be one of {', '.join(allowed)}")
    return v


class MateMissing(Exception):
    pass


# What a Mate that is unplugged, resetting or being reflashed raises: the clients (Web UI, TUI)
# show it as offline and find the device again on the next request.
LINK_ERRORS = (MateMissing, usb.core.USBError, ValueError, struct.error, OSError)


class MateLink:
    """The Mate for the web server and the TUI: found lazily, dropped on a USB error and found
    again on the next request, so a reflash or a replugged cable does not need a restart.
    call() serializes all device access (the TUI polls and acts from different threads)."""

    def __init__(self, connect: Callable[[], Any], client: int = CLIENT_NONE) -> None:
        self.connect = connect
        self.dev: Any = None
        self.lock = threading.RLock()
        # the hello's kind (CLIENT_*, CLIENT_NONE sends none); whether the connected firmware took
        # it (older ones STALL it)
        self.client = client
        self.client_ok = False
        self._heartbeat: threading.Event | None = None

    def call(self, fn: Callable[[Any], Any]) -> Any:
        """fn(dev) under the lock; a USB error drops the device (found again next time)."""
        with self.lock:
            try:
                return fn(self.get())
            except (usb.core.USBError, ValueError, struct.error):
                # also a device half-way through a reset (no string descriptors, short replies)
                self.drop()
                raise

    def get(self) -> Any:
        if self.dev is None:
            self.dev = self.connect()
            if self.dev is None:
                raise MateMissing("Mate not connected")
            # a fresh connection: say who we are (once, then only if this firmware knows it)
            self.client_ok = bool(self.client) and hello(self.dev, self.client)
        return self.dev

    def beat(self) -> None:
        """One heartbeat: the hello again while the Mate is connected and knows it (a missing Mate
        is not looked for)."""
        with self.lock:
            if self.dev is not None and self.client_ok:
                try:
                    hello(self.dev, self.client)
                except LINK_ERRORS:
                    self._drop()

    def start_heartbeat(self, period: float = CLIENT_HEARTBEAT_S) -> None:
        """Repeat the hello every period seconds from a daemon thread until stop_heartbeat()."""
        if not self.client or self._heartbeat is not None:
            return
        stop = self._heartbeat = threading.Event()

        def run() -> None:
            while not stop.wait(period):
                with self.lock:  # never a beat after stop_heartbeat()'s clear
                    if not stop.is_set():
                        self.beat()

        threading.Thread(target=run, name="dm-heartbeat", daemon=True).start()

    def stop_heartbeat(self) -> None:
        """Stop the heartbeat and clear the Mate's client icon at once (kind 0)."""
        if self._heartbeat is None:
            return
        self._heartbeat.set()
        self._heartbeat = None
        with self.lock:
            if self.dev is not None and self.client_ok:
                with contextlib.suppress(*LINK_ERRORS):
                    hello(self.dev, CLIENT_NONE)

    def drop(self) -> None:
        with self.lock:
            self._drop()

    def _drop(self) -> None:
        if self.dev is not None:
            with contextlib.suppress(Exception):
                usb.util.dispose_resources(self.dev)
        self.dev = None


def empty_caps(available: bool = False) -> dict[str, bool]:
    """What the Web UI may use on this firmware/connection (host-only features need the stream)."""
    return {
        "stream": available,
        "host_stats": available,
        "rolling_chart": available,
        "stats_stop": available,
    }


def empty_measure(available: bool = False) -> dict[str, Any]:
    """A measurement window before its first sample (or without a host stream)."""
    return {
        "available": available,
        "running": False,
        "started": False,
        "samples": 0,
        "t_s": 0.0,
        "I_avg": 0.0,
        "I_rms": 0.0,
        "I_min": 0.0,
        "I_max": 0.0,
        "U_avg": 0.0,
        "U_rms": 0.0,
        "U_min": 0.0,
        "U_max": 0.0,
        "P_avg": 0.0,
        "P_rms": 0.0,
        "P_min": 0.0,
        "P_max": 0.0,
        "Q_mAh": 0.0,
        "E_mWh": 0.0,
    }


def empty_stream() -> dict[str, Any]:
    return {
        "available": False,
        "active": False,
        "error": "",
        "session": None,
        "frames": 0,
        "samples": 0,
        "lost": 0,
        "bad": 0,
        "rate": 0.0,
        "last_t_us": 0,
    }


class PowerMeasurement:
    """One measurement window from the host sample stream: min / max / avg / RMS of current,
    voltage and power, charge and energy (trapezoid integration; a gap over 1 s is skipped).
    Stop freezes it; Start begins a new window; Reset clears and stops. Same rules as the
    Android app."""

    MAX_GAP_US = 1_000_000

    def __init__(self, running: bool = False) -> None:
        self.running = running
        self._clear()

    def _clear(self) -> None:
        self.started = False
        self.samples = 0
        self.start_us = 0
        self.last_us = 0
        self.prev_i = 0.0
        self.prev_p = 0.0
        self.sum_i = self.sum_i2 = 0.0
        self.min_i = self.max_i = 0.0
        self.sum_v = self.sum_v2 = 0.0
        self.min_v = self.max_v = 0.0
        self.sum_p = self.sum_p2 = 0.0
        self.min_p = self.max_p = 0.0
        self.q_ah = 0.0
        self.e_wh = 0.0

    def reset(self) -> None:
        self.running = False
        self._clear()

    def start(self) -> None:
        self._clear()
        self.running = True

    def stop(self) -> None:
        self.running = False

    def add(self, t_us: int, current: float, voltage: float) -> None:
        if not self.running or not (math.isfinite(current) and math.isfinite(voltage)):
            return
        power = current * voltage
        if not self.started:
            self.started = True
            self.start_us = self.last_us = int(t_us)
            self.samples = 1
            self.min_i = self.max_i = current
            self.min_v = self.max_v = voltage
            self.min_p = self.max_p = power
            self.sum_i = current
            self.sum_i2 = current * current
            self.sum_v = voltage
            self.sum_v2 = voltage * voltage
            self.sum_p = power
            self.sum_p2 = power * power
            self.prev_i = current
            self.prev_p = power
            return
        if t_us >= self.last_us and t_us - self.last_us <= self.MAX_GAP_US:
            dt_h = (t_us - self.last_us) / 3600e6
            self.q_ah += (self.prev_i + current) / 2 * dt_h
            self.e_wh += (self.prev_p + power) / 2 * dt_h
        self.last_us = int(t_us)
        self.prev_i = current
        self.prev_p = power
        self.samples += 1
        self.sum_i += current
        self.sum_i2 += current * current
        self.min_i = min(self.min_i, current)
        self.max_i = max(self.max_i, current)
        self.sum_v += voltage
        self.sum_v2 += voltage * voltage
        self.min_v = min(self.min_v, voltage)
        self.max_v = max(self.max_v, voltage)
        self.sum_p += power
        self.sum_p2 += power * power
        self.min_p = min(self.min_p, power)
        self.max_p = max(self.max_p, power)

    def stats(self, available: bool = True) -> dict[str, Any]:
        if not self.started or self.samples == 0:
            return empty_measure(available) | {"running": self.running}
        n = self.samples
        return {
            "available": available,
            "running": self.running,
            "started": True,
            "samples": n,
            "t_s": max(0, self.last_us - self.start_us) / 1e6,
            "I_avg": self.sum_i / n,
            "I_rms": math.sqrt(self.sum_i2 / n),
            "I_min": self.min_i,
            "I_max": self.max_i,
            "U_avg": self.sum_v / n,
            "U_rms": math.sqrt(self.sum_v2 / n),
            "U_min": self.min_v,
            "U_max": self.max_v,
            "P_avg": self.sum_p / n,
            "P_rms": math.sqrt(self.sum_p2 / n),
            "P_min": self.min_p,
            "P_max": self.max_p,
            "Q_mAh": self.q_ah * 1000.0,
            "E_mWh": self.e_wh * 1000.0,
        }


DISP_ALPHA = 0.2  # main/power.c: display smoothing at 5 Hz
DISP_JUMP_REL = 0.10


def display_filter(
    prev: float, x: float, alpha: float, jump_rel: float, jump_abs: float, init: bool
) -> tuple[float, bool]:
    """The Mate's display filter (dm_display_filter): EMA, but a jump larger than jump_abs and
    jump_rel·|prev| is taken over at once. Returns (value, initialized)."""
    if init:
        d = abs(x - prev)
        if d > jump_abs and d > jump_rel * abs(prev):
            return x, True
    if not init:
        return x, True
    return prev + alpha * (x - prev), True


class DisplaySmoother:
    """The Power page's smoothed U / I / P as the Mate shows them: means of 200 ms windows
    followed by the display filter (5 Hz, α 0.2, jumps over 10 % taken over). The Mate keeps
    these in its UI; the host stream carries every sample, so the Web UI computes the same."""

    WINDOW_US = 200_000

    def __init__(self) -> None:
        self.reset()

    def reset(self) -> None:
        self._init_v = self._init_i = self._init_p = False
        self._dv = self._di = self._dp = 0.0
        self._start: int | None = None
        self._last: int | None = None
        self._sum_i = self._sum_v = 0.0
        self._n = 0

    def add(self, t_us: int, current: float, voltage: float) -> None:
        if not (math.isfinite(current) and math.isfinite(voltage)):
            return
        t_us = int(t_us)
        if self._last is not None and t_us + 1_000_000 < self._last:
            self.reset()  # the device clock restarted (a reboot)
        self._last = t_us
        if self._start is None:
            self._start = t_us
        self._sum_i += current
        self._sum_v += voltage
        self._n += 1
        if t_us - self._start >= self.WINDOW_US:
            mean_i = self._sum_i / self._n
            if mean_i <= 0.000001:
                mean_i = 0.0
            mean_v = self._sum_v / self._n
            self._dv, self._init_v = display_filter(
                self._dv, mean_v, DISP_ALPHA, DISP_JUMP_REL, 1e-3, self._init_v
            )
            self._di, self._init_i = display_filter(
                self._di, mean_i, DISP_ALPHA, DISP_JUMP_REL, 2e-6, self._init_i
            )
            self._dp, self._init_p = display_filter(
                self._dp,
                mean_v * mean_i,
                DISP_ALPHA,
                DISP_JUMP_REL,
                1e-5,
                self._init_p,
            )
            self._sum_i = self._sum_v = 0.0
            self._n = 0
            self._start = t_us

    def values(self) -> dict[str, float] | None:
        if not self._init_v:
            return None
        return {"U": self._dv, "I": self._di, "P": self._dp}


class PowerHistory:
    """The newest samples of the host stream (device time) for the rolling 1 / 10 / 60 s chart
    and the measurement window. Columns are anchored to device uptime, as the Android app."""

    HISTORY_US = 65_000_000
    TRIM_AT = 340_000

    def __init__(self, history_us: int = HISTORY_US) -> None:
        self.history_us = history_us
        self.lock = threading.Lock()
        self.ts = array("Q")
        self.cur = array("d")
        self.volt = array("d")
        self.measure = PowerMeasurement()

    def reset(self) -> None:
        with self.lock:
            self.ts = array("Q")
            self.cur = array("d")
            self.volt = array("d")
            self.measure.reset()

    def add(self, t_us: int, current: float, voltage: float) -> None:
        with self.lock:
            if self.ts and t_us < self.ts[-1] and self.ts[-1] - t_us > 1_000_000:
                # the device clock restarted (a reboot): keep no stale history or statistics
                self.ts = array("Q")
                self.cur = array("d")
                self.volt = array("d")
                was_running = self.measure.running
                self.measure.reset()
                if was_running:
                    self.measure.start()
            if not (math.isfinite(current) and math.isfinite(voltage)):
                return
            self.ts.append(t_us)
            self.cur.append(current)
            self.volt.append(voltage)
            self.measure.add(t_us, current, voltage)
            if len(self.ts) > self.TRIM_AT:
                cutoff = t_us - self.history_us
                idx = bisect.bisect_left(self.ts, cutoff)
                if idx > 0:
                    del self.ts[:idx]
                    del self.cur[:idx]
                    del self.volt[:idx]

    def last_t(self) -> int:
        with self.lock:
            return int(self.ts[-1]) if self.ts else 0

    def chart(self, span_s: float, cols: int) -> bytes:
        """Columns as `<II` bin_us, n + n × `<fff` min, max, mean [A], oldest → newest.
        Column bins are fixed to device time; a column without samples holds NaN."""
        cols = max(1, min(cols, 2048))
        span_us = max(1, round(span_s * 1e6))
        column_us = (span_us + cols - 1) // cols
        with self.lock:
            last = int(self.ts[-1]) if self.ts else 0
            if last:
                cutoff = last - column_us * cols
                start = bisect.bisect_left(self.ts, cutoff)
                ts = self.ts[start:]
                cur = self.cur[start:]
            else:
                ts = array("Q")
                cur = array("d")
        mins = [math.nan] * cols
        maxs = [math.nan] * cols
        sums = [0.0] * cols
        counts = [0] * cols
        if last:
            newest = last // column_us
            previous = last
            for idx in range(len(ts) - 1, -1, -1):
                t = int(ts[idx])
                if t > previous:  # the clock went backwards in acquisition order
                    break
                previous = t
                age = newest - t // column_us
                if age >= cols:
                    break
                value = float(cur[idx])
                if not math.isfinite(value):
                    continue
                col = cols - 1 - int(age)
                if counts[col] == 0:
                    mins[col] = maxs[col] = value
                else:
                    mins[col] = min(mins[col], value)
                    maxs[col] = max(maxs[col], value)
                sums[col] += value
                counts[col] += 1
        out = bytearray(struct.pack("<II", column_us, cols))
        for i in range(cols):
            mean = sums[i] / counts[i] if counts[i] else math.nan
            out += struct.pack("<fff", mins[i], maxs[i], mean)
        return bytes(out)


class UsbSampleStream:
    """The sample stream (bulk IN 0x84) of a USB Mate, claimed for a web session."""

    def __init__(self, dev: Any) -> None:
        self.dev = dev
        self.itf: int | None = None
        try:
            try:
                dev.set_configuration()
            except usb.core.USBError:
                pass  # already configured (the kernel's cdc_acm keeps its own interfaces)
            cfg = dev.get_active_configuration()
            itf = next(
                i.bInterfaceNumber
                for i in cfg
                if any(e.bEndpointAddress == EP_STREAM_IN for e in i)
            )
            usb.util.claim_interface(dev, itf)
            self.itf = itf
            self.session = bytes(dev.ctrl_transfer(REQ_IN, STREAM, 1, 0, 1))[0]
        except BaseException:
            self.close()
            raise

    def read(self, timeout_ms: int = 500) -> bytes:
        return bytes(self.dev.read(EP_STREAM_IN, FRAME * 4, timeout=timeout_ms))

    def close(self) -> None:
        dev, itf = self.dev, self.itf
        self.itf = None
        if dev is None:
            return
        if itf is not None:
            with contextlib.suppress(Exception):
                dev.ctrl_transfer(REQ_IN, STREAM, 0, 0, 1)
            with contextlib.suppress(Exception):
                usb.util.release_interface(dev, itf)


class WebSamples:
    """The Web UI's host-side sample stream: a background reader feeds PowerHistory; the
    graph (rolling 1/10/60 s) and the richer statistics are computed from it. Unavailable
    on a connection/firmware without the stream: the page falls back to the firmware chart."""

    RETRY_S = 5.0

    def __init__(
        self, link: MateLink, opener: Callable[[Any], Any] | None = None
    ) -> None:
        self.link = link
        self.opener = opener or UsbSampleStream
        self.lock = threading.RLock()
        self.history = PowerHistory()
        self.smoother = DisplaySmoother()
        self.stream: Any = None
        self.thread: threading.Thread | None = None
        self.stop_flag = threading.Event()
        self.dev_ref: Any = None
        self.available = False
        self.active = False
        self.error = ""
        self.session: int | None = None
        self.frames = self.samples = self.lost = self.bad = 0
        self.rate = 0.0
        self._rate_t = 0.0
        self._rate_count = 0
        self._last_attempt = -1e9
        self._failed_dev: Any = None
        self._decoder: StreamDecoder | None = None

    def caps(self) -> dict[str, bool]:
        with self.lock:
            return empty_caps(self.available)

    def state(self) -> dict[str, Any]:
        with self.lock:
            return {
                "available": self.available,
                "active": self.active,
                "error": self.error,
                "session": self.session,
                "frames": self.frames,
                "samples": self.samples,
                "lost": self.lost,
                "bad": self.bad,
                "rate": round(self.rate, 2),
                "last_t_us": self.history.last_t(),
            }

    def stats(self) -> dict[str, Any]:
        with self.lock:
            available = self.available
            with self.history.lock:
                return self.history.measure.stats(available)

    def chart(self, span_s: float, cols: int) -> bytes:
        return self.history.chart(span_s, cols)

    def display(self) -> dict[str, float] | None:
        """The smoothed U / I / P the Mate shows, once the first 200 ms window is complete."""
        with self.lock:
            return self.smoother.values() if self.available else None

    def measure(self, action: str) -> dict[str, Any]:
        with self.lock:
            if action in ("start", "stop") and not self.available:
                raise RuntimeError("host measurement needs the sample stream")
            if action == "start":
                with self.history.lock:
                    self.history.measure.start()
            elif action == "stop":
                with self.history.lock:
                    self.history.measure.stop()
            elif action == "reset":
                with self.history.lock:
                    self.history.measure.reset()
            else:
                raise ValueError("action must be start, stop or reset")
        return self.stats()

    def ensure(self) -> None:
        if self.active:
            if self.dev_ref is self.link.dev:
                return
            self.close()
        now = time.monotonic()
        with self.lock:
            if (
                now - self._last_attempt < self.RETRY_S
                and self._failed_dev is self.link.dev
            ):
                return
            self._last_attempt = now
        try:
            dev = self.link.get()
            st = self.opener(dev)
        except Exception as e:  # noqa: BLE001 — optional feature: the page falls back
            with self.lock:
                self.available = False
                self.active = False
                self._failed_dev = self.link.dev
                self.error = str(e) or type(e).__name__
            return
        with self.lock:
            self.stream = st
            self.dev_ref = dev
            self.session = int(getattr(st, "session", 0) or 0)
            self._decoder = StreamDecoder(self.session)
            self.frames = self.samples = self.lost = self.bad = 0
            self.rate = 0.0
            self._rate_t = time.monotonic()
            self._rate_count = 0
            self.error = ""
            self.available = True
            self.active = True
            self.smoother.reset()
            self.history.reset()
            with self.history.lock:
                self.history.measure.start()
            self.stop_flag = threading.Event()
            self.thread = threading.Thread(
                target=self._loop, args=(st, self.stop_flag), daemon=True
            )
            self.thread.start()

    def _loop(self, st: Any, stop: threading.Event) -> None:
        dec = self._decoder
        assert dec is not None
        last_data = time.monotonic()
        try:
            while not stop.is_set():
                try:
                    data = st.read()
                except usb.core.USBTimeoutError:
                    data = b""
                except Exception as e:  # noqa: BLE001 — unplugged / stream stopped
                    if not stop.is_set():
                        with self.lock:
                            self.error = f"stream: {e}"
                    break
                if not data:
                    # A stream that went quiet (e.g. DTR fell on new firmware): reopen it on
                    # the next request instead of waiting forever on empty reads.
                    if time.monotonic() - last_data > 2.0:
                        if not stop.is_set():
                            with self.lock:
                                self.error = "stream stopped (no samples for 2 s)"
                        break
                    continue
                last_data = time.monotonic()
                batch = dec.feed(data)
                now = time.monotonic()
                with self.lock:
                    self.frames, self.samples = dec.frames, dec.samples
                    self.lost, self.bad = dec.lost, dec.bad
                    self._rate_count += len(batch)
                    if now - self._rate_t >= 1.0:
                        self.rate = self._rate_count / (now - self._rate_t)
                        self._rate_t = now
                        self._rate_count = 0
                    for t, _rng, _flags, cur, volt in batch:
                        self.smoother.add(t, cur, volt)
                for t, _rng, _flags, cur, volt in batch:
                    self.history.add(t, cur, volt)
        finally:
            with self.lock:
                self.active = False
                self.available = False
                if self.stream is st:
                    self.stream = None
            with contextlib.suppress(Exception):
                st.close()

    def close(self) -> None:
        with self.lock:
            st, self.stream = self.stream, None
            self.stop_flag.set()
            th, self.thread = self.thread, None
            self.active = False
            self.available = False
        if th is not None and th is not threading.current_thread():
            th.join(1.5)
        if st is not None:
            with contextlib.suppress(Exception):
                st.close()


class WebUpdate:
    """The Web UI's firmware update: the latest release (asked at most once an hour) and an
    update running in a thread, its chunks going through the link between the page's requests."""

    def __init__(self, link: MateLink, guard: Callable[[], None]) -> None:
        self.link = link
        self.guard = guard
        self.release_lock = threading.Lock()
        self.rel: dict | None = None
        self.rel_error = ""
        self.rel_t = -1e9
        self.job = {"state": "idle", "done": 0, "total": 0, "message": ""}
        self.thread: threading.Thread | None = None

    def release(self, check: bool = False) -> tuple[dict | None, str]:
        with self.release_lock:
            if check or time.monotonic() - self.rel_t > 3600:
                try:
                    self.rel, self.rel_error = latest_release(), ""
                except (OSError, ValueError, KeyError, UpdateError) as e:
                    self.rel_error = f"cannot get the latest release: {e}"
                self.rel_t = time.monotonic()
            return self.rel, self.rel_error

    def info(self, check: bool = False) -> dict:
        rel, error = self.release(check)
        current = ""
        if self.job["state"] != "running":
            with contextlib.suppress(*LINK_ERRORS):
                current = self.link.call(
                    lambda d: bytes(
                        d.ctrl_transfer(REQ_IN, GET_VERSION, 0, 0, 64)
                    ).decode()
                )
        return {
            "current": current,
            "latest": rel["tag"] if rel else "",
            "newer": bool(rel and current and is_newer(rel["tag"], current)),
            "url": rel["url"] if rel else "",
            "error": error,
            "job": dict(self.job),
        }

    def start(self) -> None:
        with self.link.lock:
            self.guard()
        rel, error = self.release()
        with self.link.lock:
            self.guard()
            if self.thread and self.thread.is_alive():
                raise RuntimeError("an update is already running")
            if not rel:
                raise RuntimeError(error or "no release")
            self.job = {
                "state": "running",
                "done": 0,
                "total": 0,
                "message": "downloading",
            }
            self.thread = threading.Thread(target=self.run, args=(rel,), daemon=True)
            self.thread.start()

    def run(self, rel: dict) -> None:
        job = self.job
        try:
            img = release_image(rel)
            project, version = image_info(img)
            if project != PROJECT:
                raise UpdateError(f"the release has an image of {project!r}")
            with self.link.lock:
                self.guard()  # another session may have taken the lease during the download
                serial = self.link.call(lambda d: d.serial_number or "")
            job["message"] = f"writing {version}"

            def progress(done: int, total: int) -> None:
                job["done"], job["total"] = done, total

            ota_send(self.link.call, img, progress)
            job["message"] = "rebooting"
            self.link.drop()
            now = wait_for_mate(serial, CONFIRM_WAIT_S + 30)
            verdict, now = (
                wait_confirmed(serial, version)
                if now == version
                else ("rolled back", now)
            )
            if verdict != "confirmed":
                raise UpdateError(
                    f"{verdict}: the Mate runs {now}, not a confirmed {version}"
                )
            job.update(state="done", message=f"updated to {now} (confirmed)")
        except LockHeld as e:
            job.update(state="error", message=lock_held_message(e.args[0]))
        except Exception as e:  # noqa: BLE001 — reported to the page
            job.update(state="error", message=str(e))


WIRE_MAX = 8192 + 8192 // 254 + 3  # DM_DISP_WIRE_MAX(DM_DISP_MAX_PACKET)
UART_RAW_BYTES = (
    8192  # the raw view keeps the last 8 KiB of CDC bytes (as the Android app)
)


def raw_ascii(data: bytes) -> str:
    """Raw CDC bytes as text, the same sanitising as the Mate's scrollback: CR is skipped, LF
    ends a line, TAB becomes a space, other non-printable bytes become '.'."""
    out: list[str] = []
    for b in data:
        if b == 13:
            continue
        if b == 10:
            out.append("\n")
        elif b == 9:
            out.append(" ")
        elif 0x20 <= b <= 0x7E:
            out.append(chr(b))
        else:
            out.append(".")
    return "".join(out)


def raw_hex(data: bytes, base: int) -> str:
    """A hex dump (8 bytes per line) with the absolute byte offset and the ASCII column."""
    out: list[str] = []
    i = 0
    while i < len(data):
        part = data[i : i + 8]
        cells = "".join(
            f"{b:02x} " if j < len(part) else "   " for j, b in enumerate(part[:8])
        )
        ascii_col = "".join(
            chr(b) if 0x20 <= b <= 0x7E else "." for b in part
        ) + " " * (8 - len(part))
        out.append(f"{base + i:08x}  {cells} |{ascii_col}|\n")
        i += 8
    return "".join(out)


def console_text(raw: bytes) -> str | None:
    """UTF-8 text without control characters other than CR, LF and TAB; None for binary/data."""
    try:
        s = raw.decode("utf-8")
    except UnicodeDecodeError:
        return None
    if all(ch.isprintable() or ch in "\r\n\t" for ch in s):
        return s
    return None


class UartSplitter:
    """Separates the board's console text from the display protocol packets in CDC bytes, like
    the Android app's DisplayReceiver: valid packets (COBS + CRC) are counted (display frames)
    and never become text, junk binary runs are counted as errors, printable runs are text."""

    def __init__(self) -> None:
        self.dm = dmdisplay_module()
        self.pending = bytearray()
        self.overflow = False
        self.after_delimiter = False
        self.screen = self.dm.Screen()
        self.frames = 0
        self.packets = 0
        self.errors = 0

    def _buffered_text(self) -> str:
        if self.overflow or (self.after_delimiter and len(self.pending) < 2):
            return ""
        raw = bytes(self.pending)
        try:
            s = raw.decode("utf-8")
        except UnicodeDecodeError as e:
            if e.reason != "unexpected end of data":
                return ""
            s = raw[: e.start].decode("utf-8")
        if not s or not all(ch.isprintable() or ch in "\r\n\t" for ch in s):
            return ""
        del self.pending[: len(s.encode("utf-8"))]
        self.after_delimiter = False
        return s

    def flush_text(self) -> str:
        """An unterminated console prompt after CDC goes idle."""
        return self._buffered_text()

    def _finish_run(self) -> str:
        raw = bytes(self.pending)
        overflow, self.overflow = self.overflow, False
        self.pending.clear()
        self.after_delimiter = True
        if not raw:
            return ""
        if overflow:
            self.errors += 1
            return ""
        body = self.dm.cobs_decode(raw)
        if (
            body is not None
            and len(body) >= 3
            and self.dm.crc16(body[:-2]) == struct.unpack("<H", body[-2:])[0]
        ):
            kind, payload = body[0], body[1:-2]
            self.packets += 1
            if kind == self.dm.T_FRAME:
                self.frames += 1
            with contextlib.suppress(ValueError, zlib.error):
                self.screen.apply(kind, payload)
            return ""
        if not overflow:
            txt = console_text(raw)
            if txt is not None:
                return txt
        self.errors += 1
        return ""

    def clear(self) -> None:
        """Forget the pending run (Clear in the console): counters and frame state stay."""
        self.pending.clear()
        self.overflow = False
        self.after_delimiter = False

    def feed(self, data: bytes) -> str:
        out: list[str] = []
        for b in data:
            if b == 0:
                txt = self._finish_run()
                if txt:
                    out.append(txt)
            elif not self.overflow:
                self.pending.append(b)
                if len(self.pending) > WIRE_MAX:
                    txt = self._buffered_text()
                    if txt:
                        out.append(txt)
                    self.overflow = len(self.pending) > WIRE_MAX
        return "".join(out)


class UartTextLog:
    """Console text lines with wall-clock timestamps and sequence numbers, last N kept."""

    MAX_LINES = 2000
    MAX_LINE_CHARS = 4096

    def __init__(self) -> None:
        self.lines: list[dict[str, Any]] = []
        self.seq = -1
        self._cur: list[str] = []
        self._cur_wall = 0
        self._after_cr = False

    def clear(self) -> None:
        self.lines.clear()
        self._cur.clear()
        self.seq = -1

    def _new_line(self, wall_ms: int) -> dict[str, Any]:
        self.seq += 1
        line = {"seq": self.seq, "wall_ms": wall_ms, "text": "", "open": True}
        self.lines.append(line)
        if len(self.lines) > self.MAX_LINES:
            del self.lines[: len(self.lines) - self.MAX_LINES]
        return line

    def append(self, text: str, wall_ms: int) -> None:
        for c in text:
            if c == "\n" and self._after_cr:
                self._after_cr = False
                continue
            self._after_cr = c == "\r"
            ch = "\n" if c == "\r" else c
            if ch == "\n":
                if not self._cur:
                    self._new_line(wall_ms)
                if self.lines:
                    self.lines[-1]["text"] = "".join(self._cur)
                    self.lines[-1]["open"] = False
                self._cur.clear()
                continue
            if not self._cur:
                self._cur_wall = wall_ms
                self._new_line(wall_ms)
            self._cur.append(ch)
            if self.lines:
                self.lines[-1]["text"] = "".join(self._cur)

    def select(self, after: int, max_n: int) -> list[dict[str, Any]]:
        chosen: list[dict[str, Any]] = []
        for line in reversed(self.lines):
            if line["seq"] <= after or len(chosen) >= max_n:
                break
            chosen.append(dict(line))
        chosen.reverse()
        return chosen


class WebUart:
    """The Web UI's UART log and raw ring. Reads CDC on demand or receives the bytes
    from the display reader while the panel owns the port."""

    RETRY_S = 2.0

    def __init__(
        self,
        link: MateLink,
        open_serial: Callable[[str, int], Any] | None = None,
    ) -> None:
        self.link = link
        self.open_serial = open_serial
        self.lock = threading.RLock()
        self.ser: Any = None
        self.port = ""
        self.thread: threading.Thread | None = None
        self.stop_flag = threading.Event()
        self.raw = bytearray()
        self.raw_total = 0
        self.splitter: UartSplitter | None = None
        self.textlog = UartTextLog()
        self.error = ""
        self.rx = 0
        self._last_try = -1e9
        self._dev_ref: Any = None

    @property
    def running(self) -> bool:
        return self.thread is not None and self.thread.is_alive()

    def _ensure_splitter(self) -> UartSplitter:
        if self.splitter is None:
            self.splitter = UartSplitter()
        return self.splitter

    def ensure(self) -> None:
        if self.running and self._dev_ref is self.link.dev:
            return
        now = time.monotonic()
        with self.lock:
            if (
                self._last_try >= 0
                and now - self._last_try < self.RETRY_S
                and self.error
            ):
                return
            self._last_try = now
        self.close()
        try:
            serial = self.link.call(lambda d: d.serial_number or "")
            rate = self.link.call(status_baud)
            dm = dmdisplay_module()
            port = serial if self.open_serial else dm.mate_port(serial)
            try:
                ser = (self.open_serial or dm.open_port)(port, rate)
            except OSError as e:
                raise RuntimeError(f"cannot open {port}: {e}") from None
            with contextlib.suppress(Exception):
                time.sleep(0.05)
                ser.reset_input_buffer()
        except (
            SystemExit
        ) as e:  # mate_port's message when there is no / more than one port
            with self.lock:
                self.error = str(e).removeprefix("ERROR: ")
            return
        except (RuntimeError, usb.core.USBError, ValueError, OSError) as e:
            with self.lock:
                self.error = str(e) or type(e).__name__
            return
        with self.lock:
            self.ser = ser
            self.port = port
            self.error = ""
            self._dev_ref = self.link.dev
            self._ensure_splitter()
            self.stop_flag = threading.Event()
            self.thread = threading.Thread(
                target=self._read_loop, args=(ser, self.stop_flag), daemon=True
            )
            self.thread.start()

    def _read_loop(self, ser: Any, stop: threading.Event) -> None:
        fileno = getattr(ser, "fileno", None)
        while not stop.is_set():
            try:
                if fileno is not None:
                    select.select([fileno()], [], [], 0.05)
                data = ser.read(max(1, getattr(ser, "in_waiting", 0)))
            except (OSError, AttributeError, ValueError) as e:
                if not stop.is_set():
                    with self.lock:
                        self.error = f"serial port: {e}"
                break
            if not data and fileno is None:
                stop.wait(0.01)
            self.capture(data)

    def capture(self, data: bytes) -> UartSplitter:
        with self.lock:
            splitter = self._ensure_splitter()
            if data:
                self.raw += data
                self.raw_total += len(data)
                if len(self.raw) > UART_RAW_BYTES:
                    del self.raw[: len(self.raw) - UART_RAW_BYTES]
                self.rx += len(data)
                txt = splitter.feed(data)
            else:
                txt = splitter.flush_text()
            if txt:
                self.textlog.append(txt, int(time.time() * 1000))
            return splitter

    def close(self) -> None:
        with self.lock:
            stop, self.stop_flag = self.stop_flag, threading.Event()
            th, self.thread = self.thread, None
            stop.set()
        if th is not None and th is not threading.current_thread():
            th.join(1.5)
        with self.lock:
            ser, self.ser = self.ser, None
        if ser is not None:
            with contextlib.suppress(Exception):
                ser.close()

    def clear(self) -> None:
        with self.lock:
            self.textlog.clear()
            self.raw.clear()
            self.raw_total = 0
            if self.splitter is not None:
                self.splitter.clear()

    def _status(self) -> dict[str, Any]:
        return {
            "frames": self.splitter.frames if self.splitter is not None else 0,
            "errors": self.splitter.errors if self.splitter is not None else 0,
            "rx": self.rx,
            "error": self.error,
        }

    def log(self, after: int, max_n: int) -> dict[str, Any]:
        with self.lock:
            return {
                "lines": self.textlog.select(after, max_n),
                **self._status(),
            }

    def raw_text(self, mode: str) -> str:
        with self.lock:
            base = self.raw_total - len(self.raw)
            data = bytes(self.raw)
        return raw_ascii(data) if mode == "ascii" else raw_hex(data, base)

    def state(self) -> dict[str, Any]:
        with self.lock:
            return {"running": self.running, **self._status()}


DISPLAY_HEAD = "<IHHBBI"  # frame header: seq, w, h, aspect n, d, frames lost; then 768 B palette + w*h


class WebDisplay:
    """The Web UI's display panel: the board's frames (docs/DISPLAY.md, tools/dmdisplay.py's Decoder
    and Screen) read from the Mate's CDC port while a page has the panel on, its keys written back.
    Only one process can usefully read that port, so it is opened on start and closed on stop (or
    when the link dies); the Mate's UART is switched to the board at its current rate, as
    `dmctl display` does, under the lease (taken for the duration unless the session holds it)."""

    def __init__(
        self,
        link: MateLink,
        open_serial: Callable[[str, int], Any] | None = None,
        lock_path_fn: Callable[[], Path] | None = None,
        lease: str | None = None,
    ) -> None:
        self.link = link
        self.open_serial = open_serial
        self.lock_path_fn = lock_path_fn
        self.lease = lease  # the session's lease id (--lock / DMCTL_LOCK)
        self.active_lease: tuple[Path, str] | None = None
        self.uart = WebUart(link, open_serial)
        self.cond = threading.Condition()
        self.wlock = threading.Lock()  # one writer to the port at a time
        self.ser: Any = None
        self.thread: threading.Thread | None = None
        self.stop_flag = threading.Event()
        self.leases = contextlib.ExitStack()
        self.error = ""
        self.held: set[int] = set()  # usages the board has been told are down
        self.seq = 0
        self.frame = b""
        self.info: dict[str, Any] = {}

    @property
    def running(self) -> bool:
        return self.thread is not None and self.thread.is_alive()

    def state(self) -> dict:
        with self.cond:
            return {
                "running": self.running,
                "error": self.error,
                "seq": self.seq,
            } | self.info

    def start(self, target: str, baud: int | None) -> dict:
        if self.running:
            return self.state()
        self.stop()
        dm = dmdisplay_module()
        path = self.lock_path_fn() if self.lock_path_fn else None
        mine = (
            path is not None
            and bool(self.lease)
            and (lock_state(path) or {}).get("token") == self.lease
        )
        try:
            if path:
                tok = lock_take(
                    path, "dmctl web display", None, self.lease, os.getpid()
                )
                ttl = float((lock_state(path) or {}).get("ttl_min", LOCK_TTL_MIN))
                if not mine:  # taken for the panel only
                    self.leases.callback(lock_release, path, tok)
                self.leases.enter_context(lock_heartbeat(path, tok, ttl))
                self.active_lease = path, tok
            self.uart.close()
            serial = ""

            def prepare(dev: Any) -> int:
                nonlocal serial
                serial = dev.serial_number or ""
                if port_info(dev)["mode"] != "uart":
                    port_info(dev, "uart")
                dev.ctrl_transfer(REQ_OUT, SET_TARGET, int(target == "grove"), 0)
                return status_baud(dev)

            rate = self.link.call(prepare)
            rate = baud or rate or dm.DEFAULT_BAUD
            try:
                port = serial if self.open_serial else dm.mate_port(serial)
            except SystemExit as e:  # mate_port's "no / more than one port"
                raise RuntimeError(str(e).removeprefix("ERROR: ")) from None
            try:
                self.ser = (self.open_serial or dm.open_port)(port, rate)
            except OSError as e:
                raise RuntimeError(f"cannot open {port}: {e}") from None
            # opening sets the Mate's UART to the port's rate: drop what came before
            time.sleep(0.1)
            self.ser.reset_input_buffer()
            # "a receiver listens": the sender answers with its mode and a whole frame
            self.ser.write(dm.command("hello"))
        except BaseException:
            self.close()
            raise
        with self.cond:
            self.error, self.seq, self.frame = "", 0, b""
            self.info = {"port": port, "baud": rate, "target": target, "w": 0, "h": 0}
        with self.uart.lock:
            self.uart.error = ""
            splitter = self.uart._ensure_splitter()
            splitter.clear()
            splitter.screen = dm.Screen()
        self.stop_flag.clear()
        self.thread = threading.Thread(target=self.read_loop, args=(dm,), daemon=True)
        self.thread.start()
        return self.state()

    def read_loop(self, dm: Any) -> None:
        ser = self.ser
        fileno = getattr(ser, "fileno", None)
        frames = 0
        resync_seen, resync_at = 0, 0.0
        initial_errors = self.uart._ensure_splitter().errors
        try:
            while not self.stop_flag.is_set():
                # wait for bytes a little (not spin) without touching ser.timeout: pyserial would
                # reconfigure the port and re-set its rate its own way, which fails above 4 Mbaud
                # (termios2 set it) and silently ended this thread
                if fileno is not None:
                    select.select([fileno()], [], [], 0.05)
                data = ser.read(max(1, getattr(ser, "in_waiting", 0)))
                if not data and fileno is None:
                    time.sleep(0.01)
                splitter = self.uart.capture(data)
                scr = splitter.screen
                errors = splitter.errors - initial_errors + scr.bad
                loss = errors + scr.lost
                if loss != resync_seen and time.monotonic() - resync_at >= 1:
                    # only changed rows come: after a loss ask for a whole frame again
                    resync_seen, resync_at = loss, time.monotonic()
                    with self.wlock, contextlib.suppress(OSError):
                        ser.write(dm.command("hello"))
                if scr.frames == frames:
                    continue
                frames = scr.frames
                pal = bytes(c for rgb in scr.shown_pal for c in rgb)
                head = struct.pack(DISPLAY_HEAD, 0, scr.w, scr.h, *scr.aspect, scr.lost)
                with self.cond:
                    self.seq += 1
                    self.frame = (
                        struct.pack("<I", self.seq) + head[4:] + pal + scr.shown
                    )
                    self.info.update(
                        w=scr.w,
                        h=scr.h,
                        aspect=list(scr.aspect),
                        frames=scr.frames,
                        lost=scr.lost,
                        errors=errors,
                    )
                    self.cond.notify_all()
        except (OSError, ValueError, termios.error) as e:  # unplugged, reset, port gone
            if not self.stop_flag.is_set():
                with self.cond:
                    self.error = f"serial port: {e}"
        finally:
            with self.cond:
                self.cond.notify_all()

    def wait_frame(self, after: int, wait_s: float) -> bytes | None:
        """The newest frame when it is newer than `after`, waiting up to wait_s for one."""
        with self.cond:
            self.cond.wait_for(lambda: self.seq != after and bool(self.frame), wait_s)
            return self.frame if self.seq != after and self.frame else None

    def press(self, usage: int, down: bool) -> None:
        """A KEY packet to the board (a HID usage pressed / released)."""
        if not self.running:
            raise RuntimeError("the display is not running")
        with self.wlock:
            try:
                self.ser.write(dmdisplay_module().key(usage, down))
                (self.held.add if down else self.held.discard)(usage)
            except (OSError, AttributeError) as e:
                raise RuntimeError(f"serial port: {e}") from None

    def guard(self) -> None:
        if self.active_lease:
            lock_guard(*self.active_lease)
        elif self.lock_path_fn:
            lock_guard(self.lock_path_fn(), self.lease)

    def close(self) -> None:
        """Releases the port and the lease (idempotent)."""
        ser, self.ser = self.ser, None
        if ser is not None:
            with contextlib.suppress(Exception):
                ser.close()
        with contextlib.suppress(LockHeld):
            self.leases.close()
        self.active_lease = None

    def stop(self) -> dict:
        """Releases the keys still down on the board, closes the port."""
        self.stop_flag.set()
        with self.wlock, contextlib.suppress(Exception):
            for usage in sorted(self.held):
                self.ser.write(dmdisplay_module().key(usage, False))
        self.held.clear()
        if self.thread is not None:
            self.thread.join(2)
        self.close()
        self.thread = None
        with self.cond:
            self.frame, self.info = b"", {}
        return self.state()


class WebServer(socketserver.ThreadingMixIn, http.server.HTTPServer):
    """A thread per request. Display frame and state polls bypass the USB and port lifecycle lock."""

    daemon_threads = True
    on_close: Callable[[], None] | None = None
    link: MateLink | None = None

    def server_close(self) -> None:
        if self.on_close is not None:
            with contextlib.suppress(Exception):
                self.on_close()
        super().server_close()

    def handle_error(self, request: Any, client_address: Any) -> None:
        exc = sys.exc_info()[1]
        if isinstance(exc, (ConnectionError, TimeoutError)):
            return  # the browser closed the connection (reload, closed tab): not an error
        print(f"web: {type(exc).__name__}: {exc}", file=sys.stderr)


def make_web_server(
    connect: Callable[[], Any],
    bind: str = "127.0.0.1",
    port: int = 8080,
    display: Callable[[MateLink], WebDisplay] | None = None,
    samples: Callable[[MateLink], WebSamples] | None = None,
    uart: Callable[[MateLink], WebUart] | None = None,
    client: int = CLIENT_NONE,
) -> WebServer:
    """The Web UI server: tools/web/index.html (re-read per request) and its API
    (/api/status|chart|log|screen, POST /api/set|uart) for the page's own origin only (Host and Origin checked) mapped to USB vendor requests."""
    page = Path(__file__).resolve().parent / "web/index.html"
    link = MateLink(connect, client)
    disp = display(link) if display else WebDisplay(link)
    upd = WebUpdate(link, disp.guard)
    smp = samples(link) if samples else WebSamples(link)
    if uart:
        disp.uart = uart(link)
    uartlog = disp.uart

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, fmt: str, *a: object) -> None:  # quiet
            pass

        def reply(self, body: bytes, ctype: str, code: int = 200) -> None:
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

        def guarded(self, fn: Callable[[Any, dict[str, str]], None]) -> None:
            url = urllib.parse.urlsplit(self.path)
            q = dict(urllib.parse.parse_qsl(url.query))
            try:
                # Frame polls and release lookups can wait while other requests use USB.
                with (
                    contextlib.nullcontext()
                    if url.path
                    in ("/api/display/frame", "/api/display/state", "/api/update")
                    else link.lock
                ):
                    fn(url.path, q)
            except LockHeld as e:
                self.reply(
                    f"{lock_held_message(e.args[0])}\n".encode(), "text/plain", 423
                )
            except MateMissing as e:
                self.reply(f"{e}\n".encode(), "text/plain", 503)
            except usb.core.USBError as e:
                link.drop()  # unplugged / reflashed: find it again on the next request
                self.reply(f"USB: {e}\n".encode(), "text/plain", 503)
            except (RuntimeError, ValueError) as e:
                self.reply(f"{e}\n".encode(), "text/plain", 400)

        def allowed_hosts(self) -> set[str]:
            """The Host values this server answers to: exactly its bound address and port."""
            port = self.connection.getsockname()[1]
            if bind in ("127.0.0.1", "localhost"):
                return {f"127.0.0.1:{port}", f"localhost:{port}"}
            if bind in (
                "",
                "0.0.0.0",
                "::",
            ):  # all interfaces: the address the client reached
                ip = self.connection.getsockname()[0]
                return {f"[{ip}]:{port}" if ":" in ip else f"{ip}:{port}"}
            return {f"[{bind}]:{port}" if ":" in bind else f"{bind}:{port}"}

        def refuse(self, why: str) -> None:
            self.close_connection = True  # a body that was not read stays unread
            self.reply(f"forbidden: {why}\n".encode(), "text/plain", 403)

        def trusted(self, post: bool) -> bool:
            """DNS rebinding and cross-site requests: the Host must be ours; a POST must come
            from our own page (Origin = our origin, plus the custom header, which a foreign page
            cannot send without a CORS preflight that this server never allows)."""
            host = self.headers.get("Host", "")
            if host not in self.allowed_hosts():
                self.refuse("unexpected Host")
                return False
            if post:
                if self.headers.get("Origin") != f"http://{host}":
                    self.refuse("missing or foreign Origin")
                    return False
                if self.headers.get("X-Dmctl") != "1":
                    self.refuse("missing X-Dmctl header")
                    return False
            return True

        def do_GET(self) -> None:
            if self.trusted(False):
                self.guarded(self.get)

        def do_POST(self) -> None:
            if self.trusted(True):
                self.guarded(self.post)

        def get(self, path: str, q: dict[str, str]) -> None:
            if path == "/":
                self.reply(page.read_bytes(), "text/html; charset=utf-8")
                return
            if path == "/favicon.svg":
                self.reply(page.with_name("favicon.svg").read_bytes(), "image/svg+xml")
                return
            if path == "/montserrat.woff2":
                self.reply(
                    page.with_name("montserrat.woff2").read_bytes(), "font/woff2"
                )
                return
            if not path.startswith("/api/"):
                self.reply(b"not found\n", "text/plain", 404)
                return
            if (
                path == "/api/update"
            ):  # also while the Mate reboots into the new firmware
                info = upd.info(check="check" in q)
                self.reply(json.dumps(info).encode(), "application/json")
                return
            if path == "/api/display/state":
                self.reply(json.dumps(disp.state()).encode(), "application/json")
                return
            if path == "/api/display/frame":
                # the newest frame newer than ?after=SEQ (waits up to ?wait= ms), else 204
                frame = disp.wait_frame(
                    int_param(q, "after", -1, -1, 0xFFFFFFFF),
                    int_param(q, "wait", 0, 0, 2000) / 1000,
                )
                if frame is None:
                    self.reply(b"", "application/octet-stream", 204)
                else:
                    self.reply(frame, "application/octet-stream")
                return
            if path == "/api/power/chart":
                span = int_param(q, "span", 10, 1, 60)
                if span not in (1, 10, 60):
                    raise ValueError("span must be 1, 10 or 60")
                cols = int_param(q, "cols", 240, 1, 2048)
                if not smp.caps()["rolling_chart"]:
                    self.reply(b"host sample stream unavailable\n", "text/plain", 503)
                    return
                self.reply(smp.chart(float(span), cols), "application/octet-stream")
                return
            if path == "/api/power/stats":
                self.reply(json.dumps(smp.stats()).encode(), "application/json")
                return
            dev = link.get()
            if path in ("/api/uart/log", "/api/uart/raw") and not disp.running:
                if disp.ser is not None:  # the display reader exited on a port error
                    disp.stop()
                uartlog.ensure()
            if path == "/api/uart/log":
                self.reply(
                    json.dumps(
                        uartlog.log(
                            int(q.get("after", -1)), min(int(q.get("max", 200)), 500)
                        )
                    ).encode(),
                    "application/json",
                )
            elif path == "/api/uart/raw":
                mode = choice(q, "mode", ("ascii", "hex")) or "ascii"
                self.reply(
                    uartlog.raw_text(mode).encode(),
                    "text/plain; charset=utf-8",
                )
            elif path == "/api/status":
                smp.ensure()
                self.reply(
                    json.dumps(web_status(dev, smp)).encode(), "application/json"
                )
            elif path == "/api/chart":
                tb = int_param(q, "tb", 0, 0, 3)
                body = bytes(dev.ctrl_transfer(REQ_IN, CHART, tb, 0, 4096))
                self.reply(body, "application/octet-stream")
            elif path == "/api/log":
                lines = web_log(
                    dev, int(q.get("after", -1)), min(int(q.get("max", 100)), 200)
                )
                self.reply(json.dumps(lines).encode(), "application/json")
            elif path == "/api/la":  # the logic analyzer's status (arming is a POST)
                self.reply(json.dumps(la_status(dev)).encode(), "application/json")
            elif path == "/api/la/data":
                n = la_status(dev)["len"]
                self.reply(la_read(dev, n), "application/octet-stream")
            elif path == "/api/pins":
                # SWD reads: the target's debug domain wakes briefly
                if q.get("refresh", "1") == "0":
                    age, rows = pins_info(dev)
                else:
                    age, rows = pins_fresh(dev, int_param(q, "timeout", 10, 1, 30))
                self.reply(
                    json.dumps({"age_ms": age, "pins": rows}).encode(),
                    "application/json",
                )
            elif path == "/api/screen":
                w, h, raw = read_screen(dev)
                r = int.from_bytes(
                    bytes(dev.ctrl_transfer(REQ_IN, GET_CORNER, 0, 0, 2)), "little"
                )
                self.reply(
                    struct.pack("<HHH", w, h, r) + raw, "application/octet-stream"
                )
            else:
                self.reply(b"not found\n", "text/plain", 404)

        def display_post(self, path: str, q: dict[str, str]) -> None:
            if path == "/api/display/start":
                target = choice(q, "target", ("xiao", "grove")) or "xiao"
                baud = int_param(q, "baud", 0, 0, 5_000_000) if "baud" in q else 0
                st = disp.start(target, baud or None)
            elif path == "/api/display/stop":
                st = disp.stop()
            elif path == "/api/display/key":
                usage = int_param(q, "usage", 0, 1, 255)
                choice(q, "down", ("0", "1"))
                disp.guard()
                disp.press(usage, q.get("down") == "1")
                st = disp.state()
            else:
                self.reply(b"not found\n", "text/plain", 404)
                return
            self.reply(json.dumps(st).encode(), "application/json")

        def post(self, path: str, q: dict[str, str]) -> None:
            n = int(self.headers.get("Content-Length", 0) or 0)
            if not 0 <= n <= WEB_BODY_MAX:
                self.close_connection = (
                    True  # the body is not read: do not reuse the socket
                )
                self.reply(b"body too large\n", "text/plain", 413)
                return
            body = self.rfile.read(n) if n else b""
            if path == "/api/update":
                upd.start()
                self.reply(b"OK\n", "text/plain")
                return
            if path == "/api/uart/clear":
                uartlog.clear()
                self.reply(b"OK\n", "text/plain")
                return
            if path.startswith("/api/display/"):
                self.display_post(path, q)
                return
            if path == "/api/la":  # arm a capture: ?arm=edge|start|now&ms=N
                arm = choice(q, "arm", LA_TRIGGERS)
                if arm is None:
                    raise ValueError("arm is required")
                disp.guard()
                st = la_status(link.get(), arm, int_param(q, "ms", 0, 0, 1000))
                self.reply(json.dumps(st).encode(), "application/json")
                return
            if path == "/api/measure":  # host measurement window: start / stop / reset
                action = choice(q, "action", ("start", "stop", "reset"))
                if action is None:
                    raise ValueError("action is required")
                if action == "reset":
                    disp.guard()
                    # firmware session statistics (existing RESET_STATS) + the host window
                    dev = link.get()
                    try:
                        dev.ctrl_transfer(REQ_OUT, RESET_STATS, 0, 0)
                    except usb.core.USBError:
                        pass  # an older firmware without RESET_STATS: host window still resets
                self.reply(json.dumps(smp.measure(action)).encode(), "application/json")
                return
            if path not in ("/api/uart", "/api/set"):
                self.reply(b"not found\n", "text/plain", 404)
                return
            # Validate everything before touching the device (a bad value → 400, not a STALL).
            choice(q, "target", ("grove", "xiao"))
            choice(q, "mode", PORT_MODES)
            choice(q, "io", IO_TYPES)
            choice(q, "role", I2C_ROLES)
            emu = choice(q, "emu", EMU_KINDS)
            emu_data = (
                emu_payload(
                    emu,
                    int(q["at"], 0) if q.get("at") else 0,
                    {
                        key: float(q[key])
                        for key, *_r in EMU_VALUES[emu]
                        if q.get(key, "") != ""
                    },
                )
                if emu
                else b""
            )
            choice(q, "out", ("0", "1"))
            choice(q, "pullups", ("0", "1"))
            choice(q, "leds", ("on", "off"))
            choice(q, "backlight_off", ("0", "1"))
            choice(q, "comp", ("raw", "stock"))
            choice(q, "saver", ("off", *(str(m) for m in SAVER_MINUTES if m)))
            choice(q, "backleds", ("0", "1"))
            choice(q, "rotation", ("0", "180"))
            choice(q, "boot", BOOT_SCREENS)
            choice(q, "wake", ("1",))
            choice(q, "wheel", ("normal", "inverted"))
            choice(q, "timestamps", ("on", "off"))
            choice(q, "fit", ("fill", "inside"))
            corner = int_param(q, "corner", 64, 2, 120) if "corner" in q else None
            if corner is not None and corner % 2:
                raise ValueError("corner must be an even number 2..120")
            eol = EOL[choice(q, "eol", tuple(EOL)) or "lf"]
            baud = (
                None
                if q.get("baud", "auto") == "auto"
                else int_param(q, "baud", 0, 300, 5_000_000)
            )
            backlight = (
                int_param(q, "backlight", 100, 5, 100) if "backlight" in q else None
            )
            disp.guard()
            dev = link.get()
            applied = None  # the backlight the Mate applied (steps of 5)
            if path == "/api/uart":
                with disp.wlock:
                    uart_send(dev, body + eol)
            else:
                if "target" in q:
                    dev.ctrl_transfer(
                        REQ_OUT, SET_TARGET, int(q["target"] == "grove"), 0
                    )
                if "mode" in q:
                    port_info(
                        dev,
                        q["mode"],
                        q.get("io", "levels"),
                        q.get("role", "master"),
                        explicit="explicit"
                        in q,  # the role chosen (XIAO: master / device drive D6 / D7)
                    )
                if emu_data:  # the emulated I2C device; a DS3231 gets this PC's time
                    dev.ctrl_transfer(REQ_OUT, EMU, 0, 0, emu_data)
                if "probe" in q:  # identify the board in the socket again
                    dev.ctrl_transfer(REQ_IN, TARGET_INFO, 1, 0, 512)
                if "out" in q:
                    dev.ctrl_transfer(REQ_OUT, IO_OUT, int(q["out"]), 0)
                if "pullups" in q:
                    pullups(dev, q["pullups"] == "1")
                if "leds" in q or "backlight_off" in q:
                    try:
                        flags_now = int(
                            bytes(dev.ctrl_transfer(REQ_IN, DARK, DARK_QUERY, 0, 1))[0]
                        )
                    except usb.core.USBError:
                        raise RuntimeError(
                            "this firmware cannot switch the LEDs or the backlight off"
                        ) from None
                    if "leds" in q:
                        flags_now = (flags_now & ~DARK_LEDS) | (
                            DARK_LEDS if q["leds"] == "off" else 0
                        )
                    if "backlight_off" in q:
                        flags_now = (flags_now & ~DARK_BACKLIGHT) | (
                            DARK_BACKLIGHT if q["backlight_off"] == "1" else 0
                        )
                    dev.ctrl_transfer(REQ_IN, DARK, flags_now, 0, 1)
                if q.get("baud") == "auto":
                    dev.ctrl_transfer(REQ_IN, AUTOBAUD, 1, 0, 5)
                elif baud is not None:
                    dev.ctrl_transfer(REQ_OUT, SET_BAUD, baud & 0xFFFF, baud >> 16)
                if "reset" in q:
                    dev.ctrl_transfer(REQ_OUT, RESET_STATS, 0, 0)
                if "comp" in q:
                    dev.ctrl_transfer(REQ_OUT, COMP, int(q["comp"] == "raw"), 0)
                if backlight is not None:
                    applied = bytes(
                        dev.ctrl_transfer(REQ_IN, BACKLIGHT, backlight, 0, 1)
                    )[0]
                if corner is not None:
                    dev.ctrl_transfer(REQ_OUT, SET_CORNER, corner, 0)
                if (
                    "saver" in q
                    or "backleds" in q
                    or "wake" in q
                    or "rotation" in q
                    or "boot" in q
                    or "wheel" in q
                    or "timestamps" in q
                    or "fit" in q
                ):
                    prefs(
                        dev,
                        saver=(0 if q["saver"] == "off" else int(q["saver"]))
                        if "saver" in q
                        else None,
                        back_leds=q["backleds"] == "1" if "backleds" in q else None,
                        wake="wake" in q,
                        rotation=int(q["rotation"]) if "rotation" in q else None,
                        boot=q.get("boot"),
                        wheel_inverted=q["wheel"] == "inverted"
                        if "wheel" in q
                        else None,
                        uart_ts=q["timestamps"] == "on" if "timestamps" in q else None,
                        disp_inside=q["fit"] == "inside" if "fit" in q else None,
                    )
            self.reply(
                b"OK\n" + (b"" if applied is None else b"backlight=%d\n" % applied),
                "text/plain",
            )

    srv = WebServer((bind, port), Handler)

    def close_all() -> None:
        link.stop_heartbeat()
        with link.lock:
            disp.stop()
            uartlog.close()
        smp.close()

    srv.on_close = close_all
    srv.link = link
    link.start_heartbeat()
    return srv


def web(args: argparse.Namespace) -> int:
    def connect() -> usb.core.Device | None:
        devs = find_all(args.serial)
        return devs[0] if len(devs) == 1 else None

    lease = args.lock or os.environ.get("DMCTL_LOCK")

    def display(link: MateLink) -> WebDisplay:
        return WebDisplay(link, None, lambda: lock_path(lock_serial(args)), lease)

    srv = make_web_server(connect, args.bind, args.port, display, client=CLIENT_WEB)
    print(f"Web UI over USB: http://{args.bind}:{args.port}/  (Ctrl+C to stop)")

    def terminate(signum: int, frame: Any) -> None:
        raise KeyboardInterrupt

    previous = signal.signal(signal.SIGTERM, terminate)
    try:
        with contextlib.suppress(KeyboardInterrupt):
            srv.serve_forever()
    finally:
        signal.signal(signal.SIGTERM, previous)
        srv.server_close()  # stops the sample stream and releases the USB interface
    return 0


def plot(dev: usb.core.Device, args: argparse.Namespace) -> int:
    """Record the stream into a CSV and render it with tools/dmplot.py."""
    with tempfile.TemporaryDirectory() as tmp:
        csv = args.csv or os.path.join(tmp, "stream.csv")
        rec = argparse.Namespace(
            csv=csv, plot=False, decimate=1, duration=args.duration
        )
        rc = stream(dev, rec)
        out = args.out or time.strftime("mate-%Y%m%d-%H%M%S.png")
        cmd = [str(Path(__file__).resolve().with_name("dmplot.py")), csv, "-o", out]
        if args.title:
            cmd += ["--title", args.title]
        return subprocess.run(cmd, check=False).returncode or rc


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument("--serial", help="USB serial number (MAC) of a specific Mate")
    ap.add_argument(
        "--lock",
        metavar="TOKEN",
        help="the lease token from `dmctl lock take` (or DMCTL_LOCK): needed while a session holds the Mate",
    )
    ap.add_argument(
        "--wait",
        action="store_true",
        help=f"while another session holds the Mate: wait for it (stderr says who) instead of refusing "
        f"(exit 75); {LOCK_WAIT_ENV}=SECONDS does the same for every command",
    )
    ap.add_argument(
        "--wait-timeout",
        type=float,
        metavar="SEC",
        help="with --wait: give up after SEC seconds (exit 75); default: wait for ever",
    )
    sub = ap.add_subparsers(dest="cmd")
    st = sub.add_parser(
        "status", help="measurement, UART and sampler state (default command)"
    )
    st.add_argument("--watch", type=float, metavar="S", help="repeat every S seconds")
    st.add_argument(
        "--json", action="store_true", help="everything the Web UI shows, as JSON"
    )
    sub.add_parser("version", help="the firmware version")
    sub.add_parser("diag", help="reason of the last reset + a firmware breadcrumb")
    lap = sub.add_parser("la", help="logic analyzer on the port's two pins (any mode)")
    lap.add_argument("--trigger", default="edge", choices=LA_TRIGGERS)
    lap.add_argument("--ms", type=int, default=0, help="length (0 = all memory, 0.5 s)")
    lap.add_argument(
        "--timeout", type=float, default=10.0, help="s to wait for the trigger"
    )
    lap.add_argument("-o", "--output", help="write a VCD file")
    lap.add_argument(
        "--i2c", action="store_true", help="decode I2C (pin 1 SCL, pin 2 SDA)"
    )
    iop = sub.add_parser("io", help="IO mode: levels, DHT, ultrasonic, output")
    iop.add_argument("type", nargs="?", default="levels", choices=IO_TYPES)
    iop.add_argument("--set", type=int, choices=(0, 1), help="output: pin 1 low / high")
    iop.add_argument("--watch", action="store_true", help="refresh continuously")
    ic = sub.add_parser(
        "i2c", help="I2C: tester (scan, read, write), sniffer, simulated device"
    )
    ic.add_argument("op", choices=("scan", "read", "write", "sniff", "device"))
    ic.add_argument("addr", nargs="?", default="0", help="7-bit address (read / write)")
    ic.add_argument("bytes", nargs="*", help="read: [REG…] N; write: bytes")
    ic.add_argument(
        "--xiao",
        action="store_true",
        help="scan / read / write as the master on the XIAO port (D6 SCL, D7 SDA): the board in the "
        "socket as a slave, or a 3.3 V sensor on the header (5V+ / 5V−) with the socket empty",
    )
    ic.add_argument(
        "--at", help="device: its address (e.g. 0x76, 0x45; default the usual one)"
    )
    for key, what in (
        ("temp", "°C"),
        ("rh", "%% RH"),
        ("press", "hPa"),
        ("volts", "INA226 bus / MAX17048 cell V"),
        ("current", "INA226 A"),
        ("shunt", "INA226 shunt Ω"),
        ("soc", "MAX17048 %%"),
        ("rate", "MAX17048 %%/h"),
        ("inputs", "PCF8574 input levels 0-255"),
    ):
        ic.add_argument(f"--{key}", type=number, help=f"device: {what}")
    po = sub.add_parser(
        "port", help="what the bridge pins do: UART, I2C (role), IO (type); pull-ups"
    )
    po.add_argument("mode", nargs="?", choices=PORT_MODES)
    po.add_argument("--type", default="levels", choices=IO_TYPES, help="IO mode")
    po.add_argument(
        "--role",
        choices=I2C_ROLES,
        help="I2C role (default: master on Grove, sniff on XIAO; master / device on XIAO drive D6 / D7)",
    )
    po.add_argument(
        "--pullups",
        choices=("on", "off"),
        help="XIAO port, I2C / IO: the Mate's internal pull-ups on D6 / D7 (~45 kΩ)",
    )
    tg = sub.add_parser("target", help="the bridge port: XIAO socket (D6/D7) or Grove")
    tg.add_argument("which", choices=["grove", "xiao"])
    bd = sub.add_parser(
        "baud", help="UART bridge baud rate, or measure the target's (auto)"
    )
    bd.add_argument("rate", help='Bd or "auto"')
    cp = sub.add_parser(
        "comp", help="current conversion: stock compensation or raw INA228"
    )
    cp.add_argument("mode", choices=["stock", "raw"])
    lb = sub.add_parser(
        "loopback",
        help="UART TX→RX loopback inside the Mate (self-test; no value = print state, newer firmware)",
    )
    lb.add_argument("state", nargs="?", choices=["on", "off"], help="no value = print")
    pr = sub.add_parser(
        "press",
        help="remote wheel / button: cw ccw click long (several allowed); down / up hold and "
        "release the button itself (its real press timing, Rust firmware), a number waits that "
        "many ms",
    )
    pr.add_argument("events", nargs="+", choices=PRESS_TOKENS)
    ss = sub.add_parser("screenshot", help="save the display as PNG")
    ss.add_argument("out", nargs="?", default="screenshot.png")
    ss.add_argument("--scale", type=int, default=2, help="integer upscale (default 2)")
    lg = sub.add_parser("log", help="UART scrollback (history kept on the Mate)")
    lg.add_argument("-n", type=int, default=50, help="lines (default 50)")
    lg.add_argument("--ts", action="store_true", help="prefix lines with local time")
    lg.add_argument(
        "-f", "--follow", action="store_true", help="keep printing new lines"
    )
    sub.add_parser(
        "reset-stats",
        help="start a new statistics window, running (charge, energy, min/max; also after STOP on the Mate)",
    )
    sub.add_parser("monitor", help="the last ≤ 512 characters the target sent")
    sub.add_parser(
        "bootloader", help="reboot the Mate into its ROM bootloader (esptool)"
    )
    pt = sub.add_parser(
        "pattern", help="display calibration frame of a corner radius (0 = hide)"
    )
    pt.add_argument("radius", type=int)
    pt.add_argument("inset", type=int, nargs="?", default=0)
    ir = sub.add_parser("ina-read", help="raw INA228 register (diagnostics, read-only)")
    ir.add_argument("reg", type=lambda x: int(x, 0))
    ir.add_argument("nbytes", type=int, nargs="?", default=3)
    sm = sub.add_parser("stream", help="raw sample stream (bulk IN 0x84)")
    sm.add_argument("--csv", metavar="FILE", help="write every sample to a CSV file")
    sm.add_argument(
        "--plot",
        action="store_true",
        help='print "current_mA,voltage_V" lines to stdout',
    )
    sm.add_argument(
        "--decimate", type=int, default=1, metavar="N", help="--plot: every N-th sample"
    )
    sm.add_argument("--duration", type=float, metavar="S", help="stop after S seconds")
    pl = sub.add_parser("plot", help="record the stream and render a PNG")
    pl.add_argument(
        "--duration", type=float, default=10, metavar="S", help="seconds (default 10)"
    )
    pl.add_argument("-o", "--out", help="PNG (default mate-<date>-<time>.png)")
    pl.add_argument("--csv", metavar="FILE", help="also keep the samples as CSV")
    pl.add_argument("--title", help="plot title")
    sub.add_parser("tui", help="full-screen terminal UI (tools/dmtui.py)")
    dp = sub.add_parser(
        "display",
        help="the board's frames in the terminal, the PC's keys back (tools/dmdisplay.py, docs/DISPLAY.md)",
    )
    dmdisplay_module().add_arguments(dp)
    dp.add_argument(
        "--target",
        choices=("xiao", "grove"),
        default="xiao",
        help="the UART the frames come from (default xiao: the board in the socket)",
    )
    sub.add_parser("docs", help="print docs/CLI.md (this reference, generated)")
    cp = sub.add_parser(
        "completion",
        help="print the shell's tab completion for dmctl (tools/install-agent.sh installs it)",
    )
    cp.add_argument("shell", choices=("bash", "zsh"))
    lk = sub.add_parser(
        "lock",
        help="share the Mate between sessions: take / release a lease, status (who holds it), run a command under it",
    )
    lk.add_argument(
        "op",
        nargs="?",
        default="show",
        choices=("show", "status", "who", "take", "release", "check", "run"),
    )
    # the same options as the global ones (SUPPRESS: the subcommand must not reset them)
    lk.add_argument(
        "--wait",
        action="store_true",
        default=argparse.SUPPRESS,
        help="take / run / check: wait while another session holds it (stderr says who)",
    )
    lk.add_argument(
        "--timeout",
        dest="wait_timeout",
        type=float,
        metavar="SEC",
        default=argparse.SUPPRESS,
        help="with --wait: give up after SEC seconds (exit 75); default: wait for ever",
    )
    lk.add_argument(
        "--json", action="store_true", help="status: the lease as JSON ({held, lease})"
    )
    lk.add_argument(
        "--who",
        default=f"{os.environ.get('USER', '?')} pid {os.getpid()}",
        help="who holds it, what for",
    )
    lk.add_argument(
        "--ttl",
        type=float,
        help=f"minutes without use until it expires (default {LOCK_TTL_MIN:g}; a renewal keeps it)",
    )
    lk.add_argument(
        "--force", action="store_true", help="release: also someone else's lease"
    )
    lk.epilog = "run: dmctl lock run --who TEXT -- COMMAND …  (the command after --)"
    bo = sub.add_parser("board", help="the board in the XIAO socket: chip and firmware")
    bo.add_argument("--probe", action="store_true", help="probe it now over SWD")
    bo.add_argument("-v", "--verbose", action="store_true", help="all fields")
    bo.add_argument("--json", action="store_true", help="all fields as JSON")
    pi = sub.add_parser("pins", help="XIAO nRF52840 pin state over SWD")
    pi.add_argument("--watch", action="store_true", help="refresh every second")
    pi.add_argument(
        "--json", action="store_true", help="the pins as JSON (age_ms, pins)"
    )
    sw = sub.add_parser(
        "swd",
        help="OpenOCD through the Mate (under the lease): run commands on the target, or a GDB server",
    )
    sw.add_argument(
        "commands",
        nargs="*",
        help='OpenOCD commands, each one argument ("reset halt" "mdw 0x10000060 2"); none: a server',
    )
    sw.add_argument(
        "--target",
        default="nordic/nrf52",
        help="OpenOCD target config (default nordic/nrf52)",
    )
    sw.add_argument(
        "--speed", type=int, default=4000, help="SWD clock in kHz (default 4000)"
    )
    sw.add_argument(
        "--keep-debug",
        action="store_true",
        help="leave the nRF52 debug domain powered (by default it is powered down: ~1 mA less)",
    )
    sw.epilog = (
        'dmctl swd "mdw 0x10000060 2"  ·  dmctl swd "program fw.hex verify reset"  ·  '
        "dmctl swd  (then gdb: target extended-remote :3333)"
    )
    sd = sub.add_parser("send", help="send a line to the target UART (console)")
    sd.add_argument("text", help="text to send")
    sd.add_argument(
        "--eol", choices=list(EOL), default="lf", help="line ending (default lf)"
    )
    wb = sub.add_parser("web", help="serve the Web UI locally over USB")
    wb.add_argument("--port", type=int, default=8080)
    wb.add_argument(
        "--bind", default="127.0.0.1", help="address (default localhost only)"
    )
    cd = sub.add_parser("coredump", help="the last crash: summary, backtrace, the dump")
    cd.add_argument(
        "-o", "--output", help="save the raw dump (esp-coredump, --core-format raw)"
    )
    cd.add_argument(
        "--elf", help="the crashed build's app ELF (default: found by its SHA)"
    )
    cd.add_argument(
        "--erase", action="store_true", help="erase the stored dump afterwards"
    )
    cd.add_argument(
        "--crash-test", action="store_true", help="crash the Mate on purpose first"
    )
    up = sub.add_parser("update", help="firmware update over USB (latest release)")
    up.add_argument(
        "source",
        nargs="?",
        help="a release .zip or an app .bin instead (with --bootloader: a release .zip or a "
        "bootloader.bin / partition-table.bin)",
    )
    up.add_argument("--check", action="store_true", help="only compare the versions")
    up.add_argument(
        "--rust", action="store_true", help="select the latest Rust prerelease"
    )
    up.add_argument(
        "--force",
        action="store_true",
        help="install even the same version (--bootloader: also an older bootloader, or a table "
        "update that erases the Rust firmware's settings)",
    )
    up.add_argument(
        "--bootloader",
        action="store_true",
        help="update the boot area instead of the app: the 2nd-stage bootloader and the partition table, "
        "through the running firmware (a plain update never touches them)",
    )
    up.add_argument(
        "--only",
        choices=("bootloader", "table"),
        help="with --bootloader: just the bootloader or just the partition table",
    )
    up.add_argument(
        "--via-rom",
        action="store_true",
        help="with --bootloader: through the ROM download mode (no firmware support needed; the repair "
        "path); the Mate may already be in it",
    )
    up.add_argument(
        "--port",
        help="with --via-rom: the ROM's port (/dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_…) "
        "when no Mate is running",
    )
    bl = sub.add_parser(
        "backlight",
        help="display backlight in percent, steps of 5 (saved in the Mate)",
    )
    bl.add_argument(
        "percent",
        type=int,
        nargs="?",
        help="5-100 (rounded to a multiple of 5; prints the value the Mate applied), "
        "or 0 = backlight off (back on with a percent); no value = print",
    )
    ld = sub.add_parser(
        "leds",
        help="switch all LEDs off or on (not saved; a wheel turn or click lights them again); "
        "`leds back on|off` = the LEDs on the back for good (saved)",
    )
    ld.add_argument(
        "state", nargs="?", choices=("on", "off", "back"), help="no value = print"
    )
    ld.add_argument(
        "value", nargs="?", choices=("on", "off"), help="back: on / off (none = print)"
    )
    sv = sub.add_parser(
        "saver",
        help="screen saver: the backlight dims after N idle minutes (saved); the first touch only wakes it",
    )
    sv.add_argument(
        "minutes",
        nargs="?",
        choices=("off", *(str(m) for m in SAVER_MINUTES if m)),
        help="idle minutes, or off = never dim; no value = print",
    )
    rt = sub.add_parser(
        "rotate",
        help="turn the display 180 degrees in the controller (saved; the screenshots and the UI are unchanged)",
    )
    rt.add_argument("degrees", nargs="?", choices=("0", "180"), help="no value = print")
    bt = sub.add_parser(
        "boot",
        help="the page the Mate shows after a start: menu, power, port or last (the page it was on; saved)",
    )
    bt.add_argument("screen", nargs="?", choices=BOOT_SCREENS, help="no value = print")
    wh = sub.add_parser(
        "wheel",
        help="physical wheel direction on the Mate: normal or inverted (saved; remote presses stay literal)",
    )
    wh.add_argument(
        "direction", nargs="?", choices=("normal", "inverted"), help="no value = print"
    )
    ts = sub.add_parser(
        "timestamps",
        help="UART log timestamps on the Mate's screen: on or off (runtime, not saved)",
    )
    ts.add_argument("state", nargs="?", choices=("on", "off"), help="no value = print")
    ft = sub.add_parser(
        "fit",
        help="display view on the Mate: fill the screen or fit inside the rounded corners (runtime, not saved)",
    )
    ft.add_argument(
        "state", nargs="?", choices=("fill", "inside"), help="no value = print"
    )
    sub.add_parser(
        "wake",
        help="restart the screen saver's idle timer and brighten the display (remote requests alone never do)",
    )
    vw = sub.add_parser(
        "view",
        help="show a Power page view, a port page, the board page or the menu; no value = print the active view",
    )
    vw.add_argument("which", nargs="?", choices=list(VIEWS))
    vw.add_argument(
        "timebase",
        type=int,
        nargs="?",
        help="graph: 0=2.4 s 1=12 s 2=60 s 3=5 min; settings: the selected row (0 = Port)",
    )
    cr = sub.add_parser(
        "corner", help="the display's rounded-corner mask radius (saved)"
    )
    cr.add_argument(
        "radius", type=int, nargs="?", help="no value = print the current one"
    )
    return ap


def cli_markdown(ap: argparse.ArgumentParser) -> str:
    """docs/CLI.md: every command's --help, generated (tests/tools keep it in step)."""
    os.environ["COLUMNS"] = (
        "100"  # argparse wraps at the terminal's width: the same file everywhere
    )
    out = [
        "# dmctl command reference",
        "",
        "Generated from `tools/dmctl.py` by `tools/dmctl.py docs > docs/CLI.md` — do not edit by hand.",
        "The guide to what each feature is for: [`USAGE.md`](USAGE.md).",
        "",
    ]
    sub = next(a for a in ap._actions if isinstance(a, argparse._SubParsersAction))
    helps = {c.dest: c.help or "" for c in sub._choices_actions}
    groups = {
        "Power": ["status", "stream", "plot", "reset-stats", "comp", "ina-read"],
        "UART bridge": ["target", "baud", "log", "send", "monitor", "loopback"],
        "Port modes, I2C, IO, logic analyzer": ["port", "i2c", "io", "la"],
        "The board in the XIAO socket, SWD": ["board", "pins", "swd"],
        "User interfaces and the display": [
            "web",
            "tui",
            "display",
            "press",
            "view",
            "screenshot",
            "backlight",
            "leds",
            "saver",
            "rotate",
            "boot",
            "wheel",
            "timestamps",
            "fit",
            "wake",
        ],
        "Sharing the Mate between sessions": ["lock"],
        "Firmware, crashes, recovery": [
            "version",
            "update",
            "coredump",
            "diag",
            "bootloader",
        ],
        "Display calibration": ["pattern", "corner"],
        "Shell": ["completion"],
    }
    listed = {n for g in groups.values() for n in g}
    missing = [n for n in sub.choices if n not in listed and n != "docs"]
    if missing:
        raise ValueError(f"commands without a group in cli_markdown: {missing}")
    for title, names in groups.items():
        out += [f"**{title}**", "", "| Command | What |", "|---|---|"]
        out += [f"| [`{n}`](#{n}) | {helps.get(n, '')} |" for n in names]
        out += [""]
    out += [
        "Global options: `--serial MAC` picks one Mate when several are connected.",
        "",
    ]
    for name in [n for g in groups.values() for n in g]:
        p = sub.choices[name]
        p.prog = f"dmctl {name}"
        text = re.sub(r"[ \t]+$", "", p.format_help(), flags=re.MULTILINE).rstrip()
        out += [f"## {name}", "", "```", text, "```", ""]
    return "\n".join(out)


# Arguments that name a file (completed with paths) and the ones with a cheap, offline list.
COMPLETE_FILES = {"output", "out", "csv", "elf", "source"}
COMPLETE_SPECIAL = {
    ("display", "port"): "@ports",  # a serial port: /dev/serial/by-id/*
    ("", "serial"): "@serials",  # the connected Mates' USB serial numbers, from sysfs
    ("baud", "rate"): "auto 9600 115200 230400 460800 921600 1000000 2000000 5000000",
}


def _completion_words(cmd: str, a: argparse.Action) -> str:
    """What a value of `a` completes to: its choices, '@files', '@ports', '@serials' or ''."""
    special = COMPLETE_SPECIAL.get((cmd, a.dest))
    if special:
        return special
    if a.choices:
        return " ".join(str(c) for c in a.choices)
    return "@files" if a.dest in COMPLETE_FILES else ""


def completion_script(ap: argparse.ArgumentParser, shell: str) -> str:
    """The tab completion of dmctl for bash (zsh: the same through bashcompinit), generated from
    the parser so it cannot drift from the commands. Static data, no Python at completion time."""
    sub = next(a for a in ap._actions if isinstance(a, argparse._SubParsersAction))
    parsers = {"": ap, **sub.choices}
    lines = [
        "# dmctl tab completion — generated by `dmctl completion "
        + shell
        + "`, do not edit by hand.",
    ]
    if shell == "zsh":
        lines += ["autoload -U +X bashcompinit && bashcompinit"]
    lines += [
        "declare -gA _DMCTL_OPTS=() _DMCTL_VAL=() _DMCTL_POS=()",
        "_DMCTL_CMDS=" + shlex.quote(" ".join(sub.choices)),
    ]
    for cmd, p in parsers.items():
        opts, pos = [], []
        for a in p._actions:
            if isinstance(a, argparse._SubParsersAction):
                continue
            words = _completion_words(cmd, a)
            if not a.option_strings:
                # positionals in order; one taking several values repeats as the last one
                pos.append(("+" if a.nargs in ("+", "*") else "") + (words or "-"))
                continue
            opts += a.option_strings
            if a.nargs != 0:  # an option with a value: what that value completes to
                for o in a.option_strings:
                    lines.append(f"_DMCTL_VAL[{cmd}{o}]={shlex.quote(words or '-')}")
        lines.append(f"_DMCTL_OPTS[{cmd or '-'}]={shlex.quote(' '.join(opts))}")
        lines.append(f"_DMCTL_POS[{cmd or '-'}]={shlex.quote('|'.join(pos))}")
    lines.append(_COMPLETION_FN)
    return "\n".join(lines) + "\n"


_COMPLETION_FN = r"""_dmctl_words() {  # $1: choices or @files / @ports / @serials / - (anything)
  local cur=$2
  case $1 in
    @files) compopt -o filenames 2>/dev/null; mapfile -t COMPREPLY < <(compgen -f -- "$cur") ;;
    @ports) mapfile -t COMPREPLY < <(compgen -W "$(ls -d /dev/serial/by-id/* 2>/dev/null)" -- "$cur") ;;
    @serials)
      local d s=()
      for d in /sys/bus/usb/devices/*; do
        [ "$(cat "$d/idVendor" 2>/dev/null)" = 303a ] || continue
        case "$(cat "$d/product" 2>/dev/null)" in *Debug\ Mate*) s+=("$(cat "$d/serial")") ;; esac
      done
      mapfile -t COMPREPLY < <(compgen -W "${s[*]}" -- "$cur") ;;
    -) COMPREPLY=() ;;
    *) mapfile -t COMPREPLY < <(compgen -W "$1" -- "$cur") ;;
  esac
}

_dmctl() {
  local cur=${COMP_WORDS[COMP_CWORD]} prev=${COMP_WORDS[COMP_CWORD - 1]}
  local cmd="" i w npos=0
  for ((i = 1; i < COMP_CWORD; i++)); do
    w=${COMP_WORDS[i]}
    if [ "$w" = -- ]; then  # lock run -- COMMAND: the command's own completion
      compopt -o default 2>/dev/null; COMPREPLY=(); return
    fi
    if [[ $w == -* ]]; then
      [ "${_DMCTL_VAL[$cmd$w]+x}" ] && ((i++))  # skip the option's value
    elif [ -z "$cmd" ]; then
      cmd=$w
    else
      ((npos++))
    fi
  done
  if [ "${_DMCTL_VAL[$cmd$prev]+x}" ] && [[ $prev == -* ]]; then
    _dmctl_words "${_DMCTL_VAL[$cmd$prev]}" "$cur"; return
  fi
  if [[ $cur == -* ]]; then
    mapfile -t COMPREPLY < <(compgen -W "${_DMCTL_OPTS[${cmd:--}]}" -- "$cur"); return
  fi
  if [ -z "$cmd" ]; then
    mapfile -t COMPREPLY < <(compgen -W "$_DMCTL_CMDS" -- "$cur"); return
  fi
  local IFS='|' pos
  read -ra pos <<<"${_DMCTL_POS[$cmd]}"
  IFS=$' 	
'
  local spec=${pos[npos]-}
  if [ -z "$spec" ] && [ ${#pos[@]} -gt 0 ] && [[ ${pos[-1]} == +* ]]; then spec=${pos[-1]}; fi
  _dmctl_words "${spec#+}" "$cur"
}
complete -F _dmctl dmctl dmctl.py"""


def dmdisplay_module():  # type: ignore[no-untyped-def]
    """tools/dmdisplay.py, for its options (its own dependencies load only when it runs)."""
    spec = importlib.util.spec_from_file_location(
        "dmdisplay", Path(__file__).resolve().with_name("dmdisplay.py")
    )
    assert spec and spec.loader
    mod = sys.modules.get("dmdisplay")
    if mod is None:
        mod = importlib.util.module_from_spec(spec)
        sys.modules["dmdisplay"] = mod  # its dataclasses look themselves up there
        spec.loader.exec_module(mod)
    return mod


def display_argv(args: argparse.Namespace) -> list[str]:
    """dmdisplay.py's command line for `dmctl display`'s options."""
    argv = ["--colors", args.colors, "--keys", args.keys]
    if args.baud:
        argv += ["--baud", str(args.baud)]
    argv += ["--hold", f"{args.hold:g}", "--fps", f"{args.fps:g}"]
    if args.measure:
        argv += ["--measure", f"{args.measure:g}"]
    if args.sweep:
        argv += ["--sweep", args.sweep]
    if args.rate:
        argv += ["--rate", args.rate]
    for text in args.send or []:
        argv += ["--send", text]
    if args.demo:
        return argv + ["--demo"]
    if args.port:
        return argv + ["--port", args.port]
    return argv + (["--serial", args.serial] if args.serial else [])


def display(args: argparse.Namespace) -> int:
    """The frame viewer: through the Mate, its UART switched to the board (and to UART mode), under
    the session's lease or one it takes itself while it runs (free Mate: no token needed); with
    --port / --demo without touching the Mate."""
    child = [
        str(Path(__file__).resolve().with_name("dmdisplay.py")),
        *display_argv(args),
    ]
    if args.demo or args.port:
        return subprocess.run(child, check=False).returncode
    dev = find(args.serial)
    if port_info(dev)["mode"] != "uart":
        port_info(dev, "uart")
    dev.ctrl_transfer(REQ_OUT, SET_TARGET, 1 if args.target == "grove" else 0, 0)
    if (
        not args.baud
    ):  # opening the CDC port sets the Mate's UART to the port's rate: keep its own
        child += ["--baud", str(status_baud(dev))]
    usb.util.dispose_resources(dev)
    # under the session's lease, or one taken for the viewer alone (no token to type) and released
    # when it ends; renewed while it runs
    try:
        return run_locked(
            lock_path(lock_serial(args)),
            "dmctl display",
            None,
            args.lock or os.environ.get("DMCTL_LOCK"),
            child,
        )
    except LockHeld as e:
        print(lock_held_message(e.args[0]), file=sys.stderr)
        return LOCK_EXIT


def main() -> int:
    ap = build_parser()
    argv = sys.argv[1:]
    cut = (
        argv.index("--") if "--" in argv else len(argv)
    )  # lock run: the command after --
    args = ap.parse_args(argv[:cut])
    # no command = status, with status's own defaults (--json, --watch)
    if args.cmd is None:
        args = ap.parse_args([*argv[:cut], "status"])
    args.command = argv[cut + 1 :]
    cmd = args.cmd
    if (
        cmd == "update"
        and args.rust
        and (args.source or args.bootloader or args.via_rom or args.only)
    ):
        ap.error(
            "--rust selects a published app image and requires no file or boot area options"
        )
    if cmd == "docs":
        print(cli_markdown(ap))
        return 0
    if cmd == "completion":
        print(completion_script(ap, args.shell), end="")
        return 0
    wait_s = lock_wait_seconds(args)
    if wait_s:  # one setting for everything below (swd, display, `lock run`) and what they start
        os.environ[LOCK_WAIT_ENV] = str(wait_s)
    if cmd == "lock":
        return lock_main(args, lock_serial(args))
    if not lock_read_only(cmd, args):
        path, token = (
            lock_path(lock_serial(args)),
            args.lock or os.environ.get("DMCTL_LOCK"),
        )
        try:
            lock_waiting(path, lambda: lock_guard(path, token), wait_s)
        except LockHeld as e:
            print(lock_held_message(e.args[0]), file=sys.stderr)
            return LOCK_EXIT
    if (
        cmd == "swd"
    ):  # OpenOCD finds the probe itself; under the lease for its whole run
        return swd(args, lock_serial(args))
    if cmd == "web":
        return web(args)  # finds (and re-finds) the Mate itself
    if cmd == "display":
        return display(args)
    if cmd == "tui":  # likewise: starts without a Mate and waits for it
        tui = [str(Path(__file__).resolve().with_name("dmtui.py"))]
        return subprocess.run(
            tui + (["--serial", args.serial] if args.serial else []), check=False
        ).returncode
    if cmd == "update" and (args.bootloader or args.via_rom or args.only):
        if not args.bootloader:
            sys.exit("ERROR: --via-rom and --only are options of --bootloader")
        return update_bootarea(args)
    dev = find(args.serial)
    # the menu's PC icon for a few seconds (no effect on older firmware)
    told = hello(dev)

    if cmd == "status":
        while True:
            if told and args.watch:
                hello(dev)  # a heartbeat per refresh
            if args.json:
                print(json.dumps(web_status(dev)), flush=True)
            else:
                print(status(dev) + sampler(dev), flush=True)
            if not args.watch:
                break
            time.sleep(args.watch)
    elif cmd == "update":
        return update(dev, args)
    elif cmd == "coredump":
        return coredump(dev, args)
    elif cmd == "version":
        print(bytes(dev.ctrl_transfer(REQ_IN, GET_VERSION, 0, 0, 64)).decode())
        bi = boot_info(dev)
        if bi:
            print(boot_text(bi))
    elif cmd == "diag":
        reason, crumb = struct.unpack(
            "<II", bytes(dev.ctrl_transfer(REQ_IN, DIAG, 0, 0, 8))
        )
        up_ms = status_fields(bytes(dev.ctrl_transfer(REQ_IN, GET_STATUS, 0, 0, 64)))[
            13
        ]
        print(diag_text(reason, crumb, up_ms // 1000, time.time()))
        bi = boot_info(dev)
        if bi:
            print(boot_text(bi))
        if coredump_info(dev).get("state") in ("ok", "corrupt"):
            print("a crash core dump is stored: dmctl coredump")
    elif cmd == "io":
        return io(dev, args)
    elif cmd == "la":
        return la(dev, args)
    elif cmd == "i2c":
        return i2c(dev, args)
    elif cmd == "port":
        p = port_info(
            dev,
            args.mode,
            args.type,
            args.role or "master",
            explicit=args.role is not None,
        )
        if args.pullups:
            on = pullups(dev, args.pullups == "on")
            p["pullups"] = "on" if on else "off"
            if args.pullups == "on" and not on:
                print("pull-ups: only on the XIAO port in I2C / IO", file=sys.stderr)
        sub_mode = {"io": p["io"], "i2c": p["role"]}.get(p["mode"], "")
        print(
            p["port"], p["mode"], sub_mode, "+pull-ups" if p["pullups"] == "on" else ""
        )
        if p["mode"] != "uart":
            time.sleep(1.5 if args.mode else 0)
            print(port_live(dev).rstrip())
        want = {"io": args.type, "i2c": args.role or sub_mode}.get(args.mode or "", "")
        if args.mode and (p["mode"], sub_mode) != (args.mode, want):
            print(
                "the XIAO port starts I2C as the sniffer and allows IO levels only "
                "(the master / device on XIAO: --role master|device; i2c --xiao)",
                file=sys.stderr,
            )
            return 1
    elif cmd == "target":
        dev.ctrl_transfer(REQ_OUT, SET_TARGET, 1 if args.which == "grove" else 0, 0)
    elif cmd == "baud":
        if args.rate == "auto":
            return autobaud(dev)
        rate = int(args.rate)
        dev.ctrl_transfer(REQ_OUT, SET_BAUD, rate & 0xFFFF, rate >> 16)
    elif cmd == "comp":
        dev.ctrl_transfer(REQ_OUT, COMP, 1 if args.mode == "raw" else 0, 0)
    elif cmd == "loopback":
        if args.state is None:
            raw = bytes(dev.ctrl_transfer(REQ_IN, GET_STATUS, 0, 0, 64))
            state = status_loopback(parse_status(raw)["flags"])
            if state is None:
                sys.exit(
                    "ERROR: this firmware cannot report the UART loopback state: a newer firmware is needed "
                    "(dmctl update)"
                )
            print("on" if state else "off")
        else:
            dev.ctrl_transfer(REQ_OUT, LOOPBACK, 1 if args.state == "on" else 0, 0)
    elif cmd == "press":
        for ev in args.events:
            if ev.isdigit():
                time.sleep(int(ev) / 1000)
                continue
            dev.ctrl_transfer(REQ_OUT, INPUT, EVENTS[ev], 0)
            if ev not in ("down", "up"):  # these are timed by the numbers between them
                time.sleep(0.15)
    elif cmd == "screenshot":
        return screenshot(dev, args)
    elif cmd == "log":
        return log(dev, args)
    elif cmd == "reset-stats":
        dev.ctrl_transfer(REQ_OUT, RESET_STATS, 0, 0)
    elif cmd == "monitor":
        sys.stdout.write(
            bytes(dev.ctrl_transfer(REQ_IN, GET_MONITOR, 0, 0, 512)).decode(
                errors="replace"
            )
            + "\n"
        )
    elif cmd == "pattern":
        dev.ctrl_transfer(REQ_OUT, PATTERN, args.radius, args.inset)
    elif cmd == "ina-read":
        v = bytes(dev.ctrl_transfer(REQ_IN, INA_READ, args.reg, 0, args.nbytes))
        print(f"0x{int.from_bytes(v, 'big'):0{2 * len(v)}X}")
    elif cmd == "corner":
        if args.radius is None:
            v = bytes(dev.ctrl_transfer(REQ_IN, GET_CORNER, 0, 0, 2))
            print(int.from_bytes(v, "little"))
        else:
            dev.ctrl_transfer(REQ_OUT, SET_CORNER, args.radius, 0)
    elif cmd == "view":
        if args.which is None:
            try:
                raw = bytes(dev.ctrl_transfer(REQ_IN, GET_VIEW, 0, 0, 8))
            except usb.core.USBError:
                sys.exit(
                    "ERROR: this firmware cannot read the active view: a newer firmware is needed "
                    "(dmctl update)"
                )
            print(view_text(view_dict(raw)))
        else:
            tb = 0xFFFF if args.timebase is None else args.timebase
            tb = VIEW_ARG.get(args.which, tb)
            dev.ctrl_transfer(REQ_OUT, SET_VIEW, VIEWS[args.which], tb)
    elif cmd == "stream":
        return stream(dev, args)
    elif cmd == "board":
        return board(dev, args)
    elif cmd == "pins":
        return pins(dev, args)
    elif cmd == "send":
        uart_send(dev, args.text.encode() + EOL[args.eol])
    elif cmd == "plot":
        return plot(dev, args)
    elif cmd == "backlight":
        if (
            args.percent is not None
            and args.percent != 0
            and not 5 <= args.percent <= 100
        ):
            sys.exit("ERROR: backlight 0 (off) or 5-100 %")
        if args.percent == 0:  # off: keep the LEDs' flag as it is
            flags = dark(dev, DARK_QUERY)
            dark(dev, (flags & DARK_LEDS) | DARK_BACKLIGHT)
            print("off")
        else:
            v = dev.ctrl_transfer(REQ_IN, BACKLIGHT, args.percent or 0, 0, 1)
            print(f"{bytes(v)[0]} %")  # a set also brings the backlight back
            if args.percent is None and dark(dev, DARK_QUERY) & DARK_BACKLIGHT:
                print("(switched off: dmctl backlight N brings it back)")
    elif cmd == "saver":
        if args.minutes is None:
            print(saver_text(prefs(dev)))
        else:
            print(
                saver_text(
                    prefs(dev, saver=0 if args.minutes == "off" else int(args.minutes))
                )
            )
    elif cmd == "rotate":
        p = prefs(dev, rotation=None if args.degrees is None else int(args.degrees))
        if "rotation" not in p:
            sys.exit(
                "ERROR: this firmware cannot rotate the display: a newer firmware is needed (dmctl update)"
            )
        print(f"{p['rotation']} degrees")
    elif cmd == "boot":
        p = prefs(dev, boot=args.screen)
        if "boot" not in p:
            sys.exit(
                "ERROR: this firmware has no boot screen setting: a newer firmware is needed (dmctl update)"
            )
        print(p["boot"])
    elif cmd == "wheel":
        p = prefs(
            dev,
            wheel_inverted=None
            if args.direction is None
            else args.direction == "inverted",
        )
        if "wheel_inverted" not in p:
            sys.exit(
                "ERROR: this firmware has no physical wheel setting: a newer firmware is needed "
                "(dmctl update)"
            )
        print("inverted" if p["wheel_inverted"] else "normal")
    elif cmd == "timestamps":
        p = prefs(dev, uart_ts=None if args.state is None else args.state == "on")
        if "uart_ts" not in p:
            sys.exit(
                "ERROR: this firmware has no UART timestamps setting: a newer firmware is needed "
                "(dmctl update)"
            )
        print("on" if p["uart_ts"] else "off")
    elif cmd == "fit":
        p = prefs(
            dev, disp_inside=None if args.state is None else args.state == "inside"
        )
        if "disp_inside" not in p:
            sys.exit(
                "ERROR: this firmware has no display fit setting: a newer firmware is needed "
                "(dmctl update)"
            )
        print("inside" if p["disp_inside"] else "fill")
    elif cmd == "wake":
        was_dimmed = prefs(dev)["dimmed"]
        prefs(dev, wake=True)
        print("awake" + (" (was dimmed)" if was_dimmed else ""))
    elif cmd == "leds" and args.state == "back":
        p = prefs(dev, back_leds=None if args.value is None else args.value == "on")
        print("on" if p["back_leds"] else "off")
    elif cmd == "leds":
        if args.value is not None:
            sys.exit("ERROR: leds on|off, or leds back on|off")
        if args.state is None:
            print("off" if dark(dev, DARK_QUERY) & DARK_LEDS else "on")
        else:
            flags = dark(dev, DARK_QUERY) & DARK_BACKLIGHT  # keep the backlight's flag
            dark(dev, flags | (DARK_LEDS if args.state == "off" else 0))
            print(args.state)
    elif cmd == "bootloader":
        try:
            dev.ctrl_transfer(REQ_OUT, BOOTLOADER, 0, 0)
        except usb.core.USBError:
            pass  # the device detaches midway — expected
    return 0


if __name__ == "__main__":
    sys.exit(main())
