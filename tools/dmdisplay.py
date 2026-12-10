#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyserial==3.5", "python-xlib==0.33"]
# ///
"""dmdisplay — show frames a board sends over its UART, in the terminal; the PC's keys go back.

    tools/dmctl.py display               # the board in the Mate's XIAO socket, via the Mate's CDC port
    tools/dmdisplay.py --port /dev/serial/by-id/usb-…-if00 [--baud 921600]   # any serial port
    tools/dmdisplay.py --demo            # a test pattern without hardware (the keys move the box)

The board speaks the Mate display protocol (docs/DISPLAY.md): COBS packets with a CRC — a mode, a
palette, 8-bit pixels at an offset, "frame done" — and receives key presses / releases as USB HID
usages. Bytes that are no packet (the board's log) show in the status line.

Picture: "▀" with a true-colour foreground (upper pixel) and background (lower pixel), so a cell
is two pixels; only the cells that changed are redrawn. --colors 256 for terminals without true colour.

Keys: terminals that speak the kitty keyboard protocol (kitty, foot, WezTerm, Ghostty — not inside
GNU Screen / tmux without passthrough) report releases and lone modifiers. Elsewhere a key counts
as held while the terminal's auto-repeat keeps coming (--hold sets how long to wait for the first
repeat); Ctrl / Shift / Alt alone cannot be seen there. Ctrl+C quits.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import select
import selectors
import shutil
import signal
import struct
import sys
import termios
import time
import tty
import zlib
from collections.abc import Callable
from dataclasses import dataclass, field

# --- protocol (docs/DISPLAY.md) ---------------------------------------------------------------

T_HELLO, T_PALETTE, T_PIXELS, T_FRAME = 0x01, 0x02, 0x03, 0x04
T_KEY = 0x10
FMT_INDEXED8 = 0
ENC_RAW, ENC_DEFLATE = (
    0,
    1,
)  # PIXELS encodings: palette indices / raw DEFLATE (RFC 1951)
MAX_PACKET = 8192  # decoded bytes (type + payload + CRC); longer runs are junk
DEFAULT_BAUD = 921_600  # the bridge's verified lossless rate; faster once measured


def crc16(data: bytes, crc: int = 0xFFFF) -> int:
    """CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF, no reflection, no final XOR)."""
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) if crc & 0x8000 else crc << 1
        crc &= 0xFFFF
    return crc


def cobs_encode(data: bytes) -> bytes:
    out = bytearray()
    block = bytearray()
    for b in data:
        if b:
            block.append(b)
            if len(block) == 254:
                out += bytes([255]) + block
                block.clear()
            continue
        out += bytes([len(block) + 1]) + block
        block.clear()
    out += bytes([len(block) + 1]) + block
    return bytes(out)


def cobs_decode(data: bytes) -> bytes | None:
    out = bytearray()
    i, n = 0, len(data)
    while i < n:
        code = data[i]
        if code == 0 or i + code > n:
            return None
        out += data[i + 1 : i + code]
        i += code
        if code != 255 and i < n:
            out.append(0)
    return bytes(out)


def packet(kind: int, payload: bytes = b"") -> bytes:
    """One packet on the wire: 0x00, COBS(type, payload, CRC-16 LE of both), 0x00."""
    body = bytes([kind]) + payload
    return b"\0" + cobs_encode(body + struct.pack("<H", crc16(body))) + b"\0"


def hello(w: int, h: int, aspect: tuple[int, int] = (0, 0)) -> bytes:
    return packet(T_HELLO, struct.pack("<HHBBB", w, h, FMT_INDEXED8, *aspect))


def palette(rgb: bytes, first: int = 0) -> bytes:
    return packet(T_PALETTE, bytes([first]) + rgb)


def pixels(offset: int, data: bytes) -> bytes:
    return packet(T_PIXELS, struct.pack("<IB", offset, ENC_RAW) + data)


def pixels_deflate(offset: int, data: bytes) -> bytes:
    c = zlib.compressobj(level=1, wbits=-15)
    return packet(
        T_PIXELS, struct.pack("<IB", offset, ENC_DEFLATE) + c.compress(data) + c.flush()
    )


def frame(n: int) -> bytes:
    return packet(T_FRAME, struct.pack("<H", n & 0xFFFF))


def key(usage: int, down: bool) -> bytes:
    return packet(T_KEY, bytes([usage, 1 if down else 0]))


class Decoder:
    """Splits a byte stream into packets: (type, payload), or (None, junk bytes) for a run that
    is no packet — the sender's log text, or a packet hit by a line error."""

    def __init__(self) -> None:
        self.buf = bytearray()
        self.errors = 0
        self.synced = (
            False  # the first run may be the tail of a packet sent before we listened
        )

    def feed(self, data: bytes) -> list[tuple[int | None, bytes]]:
        out: list[tuple[int | None, bytes]] = []
        for chunk in data.split(b"\0")[:-1] if b"\0" in data else []:
            out += self._one(bytes(self.buf) + chunk)
            self.buf.clear()
        tail = data.rsplit(b"\0", 1)[-1] if b"\0" in data else data
        self.buf += tail
        if len(self.buf) > MAX_PACKET + MAX_PACKET // 254 + 2:
            out.append((None, bytes(self.buf)))
            self.buf.clear()
        return out

    def _one(self, raw: bytes) -> list[tuple[int | None, bytes]]:
        synced, self.synced = self.synced, True
        if not raw:
            return []
        if not synced:
            body = cobs_decode(raw)
            if (
                body is None
                or len(body) < 3
                or crc16(body[:-2]) != struct.unpack("<H", body[-2:])[0]
            ):
                return (
                    [(None, raw)] if raw.isascii() else []
                )  # a packet's tail: not an error
            return [(body[0], body[1:-2])]
        body = cobs_decode(raw)
        if (
            body is None
            or len(body) < 3
            or crc16(body[:-2]) != struct.unpack("<H", body[-2:])[0]
        ):
            if self.synced and (not raw.isascii() or not raw.strip()):
                self.errors += 1  # binary garbage: a damaged packet
            return [(None, raw)]
        return [(body[0], body[1:-2])]


@dataclass
class Screen:
    """The receiver's frame buffers: packets build the next frame in `pix` / `pal`; FRAME copies it
    to `shown` / `shown_pal`, which is all a renderer looks at — a HELLO (it clears `pix`) or the
    rows of the next frame never show half done, however late the drawing comes."""

    w: int = 0
    h: int = 0
    aspect: tuple[int, int] = (0, 0)
    pal: list[tuple[int, int, int]] = field(
        default_factory=lambda: [(i, i, i) for i in range(256)]
    )
    pix: bytearray = field(default_factory=bytearray)
    shown: bytes = b""
    shown_pal: list[tuple[int, int, int]] = field(default_factory=list)
    frames: int = 0
    last_frame: int = -1
    lost: int = 0  # frames whose FRAME never arrived (gaps in its counter)
    bad: int = 0  # packets that do not fit the mode

    def apply(self, kind: int, p: bytes) -> bool:
        """Apply one packet; True when it completes a frame (time to draw)."""
        if kind == T_HELLO and len(p) >= 5:
            w, h, fmt = struct.unpack_from("<HHB", p)
            if fmt != FMT_INDEXED8 or not 0 < w * h <= 1 << 20:
                self.bad += 1
                return False
            self.w, self.h = w, h
            self.aspect = (p[5], p[6]) if len(p) >= 7 else (0, 0)
            self.pix = bytearray(w * h)
            return False
        if kind == T_PALETTE and len(p) >= 4 and (len(p) - 1) % 3 == 0:
            first = p[0]
            for i in range(min((len(p) - 1) // 3, 256 - first)):
                self.pal[first + i] = (p[1 + 3 * i], p[2 + 3 * i], p[3 + 3 * i])
            return False
        if kind in (T_PIXELS, T_FRAME) and not self.w:
            return False  # joined mid-stream: nothing to draw into until the next HELLO
        if kind == T_PIXELS and len(p) >= 5:
            off, enc = struct.unpack_from("<IB", p)
            data = p[5:]
            if enc == ENC_DEFLATE and off <= len(self.pix):
                d = zlib.decompressobj(-15)
                try:
                    data = d.decompress(data, len(self.pix) - off + 1)
                    complete = d.eof
                except zlib.error:
                    complete = False
                if not complete:
                    self.bad += 1
                    return False
            elif enc != ENC_RAW:
                self.bad += 1
                return False
            if off + len(data) > len(self.pix):
                self.bad += 1
                return False
            self.pix[off : off + len(data)] = data
            return False
        if kind == T_FRAME and len(p) >= 2 and self.w:
            n = struct.unpack_from("<H", p)[0]
            if self.last_frame >= 0:
                self.lost += (n - self.last_frame - 1) & 0xFFFF
            self.frames += 1
            self.last_frame = n
            self.shown, self.shown_pal = bytes(self.pix), list(self.pal)
            return True
        if kind not in (T_HELLO, T_PALETTE, T_PIXELS, T_FRAME):
            return False  # a newer sender's packet: ignored
        self.bad += 1
        return False


# --- the picture ------------------------------------------------------------------------------


def to256(c: tuple[int, int, int]) -> int:
    """The xterm 256-colour index nearest to an RGB colour (6×6×6 cube or the grey ramp)."""
    r, g, b = c
    steps = (0, 95, 135, 175, 215, 255)

    def q(v: int) -> int:
        return min(range(6), key=lambda i: abs(steps[i] - v))

    cube = 16 + 36 * q(r) + 6 * q(g) + q(b)
    cr, cg, cb = steps[q(r)], steps[q(g)], steps[q(b)]
    grey = min(23, max(0, round((sum(c) / 3 - 8) / 10)))
    gv = 8 + 10 * grey
    d_cube = (r - cr) ** 2 + (g - cg) ** 2 + (b - cb) ** 2
    d_grey = (r - gv) ** 2 + (g - gv) ** 2 + (b - gv) ** 2
    return 232 + grey if d_grey < d_cube else cube


def fit(
    w: int, h: int, aspect: tuple[int, int], cols: int, rows: int
) -> tuple[int, int]:
    """The picture's size in cells (width) and pixel rows (2 per cell row) that fills
    cols × rows cells at the display aspect (aspect w:h, or the frame's own when (0, 0))."""
    a = aspect[0] / aspect[1] if aspect[0] and aspect[1] else w / h
    tw, th = cols, round(cols / a)
    if th > 2 * rows:
        th = 2 * rows
        tw = max(1, round(th * a))
    th -= th % 2
    return max(1, min(tw, cols)), max(2, th)


class Renderer:
    """Frame buffer → ANSI: one "▀" per cell, only changed cells, colours only when they change."""

    def __init__(self, cols: int, rows: int, colors: str = "truecolor") -> None:
        self.cols, self.rows, self.colors = cols, rows, colors
        self.prev: list[tuple[tuple[int, int, int], tuple[int, int, int]] | None] = []
        self.key: tuple = ()

    def resize(self, cols: int, rows: int) -> None:
        self.cols, self.rows = cols, rows
        self.key = ()

    def _sgr(self, fg: tuple[int, int, int], bg: tuple[int, int, int]) -> str:
        if self.colors == "256":
            return f"\x1b[38;5;{to256(fg)};48;5;{to256(bg)}m"
        return f"\x1b[38;2;{fg[0]};{fg[1]};{fg[2]};48;2;{bg[0]};{bg[1]};{bg[2]}m"

    def render(self, s: Screen) -> str:
        if not s.w or len(s.shown) != s.w * s.h:
            return ""  # no complete frame of this mode yet
        tw, th = fit(s.w, s.h, s.aspect, self.cols, self.rows)
        x0, y0 = (self.cols - tw) // 2, (self.rows - th // 2) // 2
        out: list[str] = []
        layout = (tw, th, x0, y0, s.w, s.h)
        if layout != self.key:
            self.key = layout
            self.prev = [None] * (tw * (th // 2))
            out.append("\x1b[0m\x1b[2J")
        xs = [x * s.w // tw for x in range(tw)]
        pal, pix, w = s.shown_pal, s.shown, s.w
        last_sgr = None
        for cy in range(th // 2):
            top = (2 * cy * s.h // th) * w
            bot = ((2 * cy + 1) * s.h // th) * w
            row_prev = cy * tw
            cursor_ok = False
            for cx, sx in enumerate(xs):
                cell = (pix[top + sx], pix[bot + sx])
                pc = (pal[cell[0]], pal[cell[1]])
                if self.prev[row_prev + cx] == pc:
                    cursor_ok = False
                    continue
                self.prev[row_prev + cx] = pc
                if not cursor_ok:
                    out.append(f"\x1b[{y0 + cy + 1};{x0 + cx + 1}H")
                    cursor_ok = True
                sgr = self._sgr(*pc)
                if sgr != last_sgr:
                    out.append(sgr)
                    last_sgr = sgr
                out.append("▀")
        if out:
            out.append("\x1b[0m")
        return "".join(out)


# --- the keyboard -----------------------------------------------------------------------------

# USB HID usages (keyboard page 0x07) of the keys a game needs
HID = {
    **{chr(ord("a") + i): 0x04 + i for i in range(26)},
    **{str(i): 0x1E + i - 1 for i in range(1, 10)},
    "0": 0x27,
    "\r": 0x28,
    "\x1b": 0x29,
    "\x7f": 0x2A,
    "\t": 0x2B,
    " ": 0x2C,
    "-": 0x2D,
    "=": 0x2E,
    "[": 0x2F,
    "]": 0x30,
    "\\": 0x31,
    ";": 0x33,
    "'": 0x34,
    "`": 0x35,
    ",": 0x36,
    ".": 0x37,
    "/": 0x38,
}
UP, DOWN, LEFT, RIGHT = 0x52, 0x51, 0x50, 0x4F
F1 = 0x3A  # F1..F12 = 0x3A..0x45
LCTRL, LSHIFT, LALT, RCTRL, RSHIFT, RALT = 0xE0, 0xE1, 0xE2, 0xE4, 0xE5, 0xE6
NAMES = {UP: "up", DOWN: "down", LEFT: "left", RIGHT: "right", LCTRL: "ctrl", RCTRL: "ctrl",
         LSHIFT: "shift", RSHIFT: "shift", LALT: "alt", RALT: "alt", 0x28: "enter", 0x29: "esc",
         0x2B: "tab", 0x2C: "space", 0x2A: "backspace"}  # fmt: skip
# kitty keyboard protocol: functional key codes → usage
KITTY = {
    27: 0x29, 13: 0x28, 9: 0x2B, 127: 0x2A, 8: 0x2A,
    57441: LSHIFT, 57442: LCTRL, 57443: LALT, 57447: RSHIFT, 57448: RCTRL, 57449: RALT,
    57399: 0x27, **{57400 + i: 0x1E + i - 1 for i in range(1, 10)},  # keypad digits
    57414: 0x28,  # keypad enter
}  # fmt: skip
CSI_LETTER = {
    "A": UP,
    "B": DOWN,
    "C": RIGHT,
    "D": LEFT,
    "P": F1,
    "Q": F1 + 1,
    "S": F1 + 3,
}
CSI_TILDE = {13: F1 + 2, 15: F1 + 4, 17: F1 + 5, 18: F1 + 6, 19: F1 + 7, 20: F1 + 8,
             21: F1 + 9, 23: F1 + 10, 24: F1 + 11}  # fmt: skip
QUIT = "quit"
CSI_RE = re.compile(rb"\x1b\[([0-9;:?]*)([A-Za-z~])")
SS3_RE = re.compile(rb"\x1bO()([PQRS])")


def name(usage: int) -> str:
    if usage in NAMES:
        return NAMES[usage]
    if F1 <= usage < F1 + 12:
        return f"F{usage - F1 + 1}"
    return next(
        (k for k, v in HID.items() if v == usage and k.isprintable()), hex(usage)
    )


class Keys:
    """Terminal input → (usage, down) events. kitty=True: the terminal reports presses, repeats
    and releases (CSI … u). Otherwise a key is down from its byte until the auto-repeat stops:
    `hold` s for the first repeat, `again` s between repeats."""

    def __init__(self, kitty: bool, hold: float = 0.7, again: float = 0.15) -> None:
        self.kitty, self.hold, self.again = kitty, hold, again
        self.down: dict[int, float] = {}  # legacy: usage → release deadline
        self.repeating: set[int] = set()
        self.pending = b""

    def feed(self, data: bytes, now: float) -> list[tuple[int, bool] | str]:
        data = self.pending + data
        self.pending = b""
        out: list[tuple[int, bool] | str] = []
        i = 0
        while i < len(data):
            c = data[i]
            if c == 0x1B:
                m = CSI_RE.match(data, i) or SS3_RE.match(data, i)
                if m:
                    out += self._escape(m, now)
                    i = m.end()
                    continue
                if i + 1 < len(data) and data[i + 1] in b"[O" and len(data) - i < 16:
                    self.pending = data[i:]  # an escape split between reads
                    break
                out += self._legacy(0x29, now)
                i += 1
                continue
            i += 1
            if c == 0x03:
                out.append(QUIT)
            elif not self.kitty:
                ch = chr(c).lower()
                if ch in HID:
                    out += self._legacy(HID[ch], now)
                elif c == 0x0A:
                    out += self._legacy(0x28, now)
        return out

    def _escape(self, m: re.Match[bytes], now: float) -> list[tuple[int, bool] | str]:
        params, final = m[1].decode(), m[2].decode()
        if params.startswith("?"):
            return []  # a reply to a query
        parts = params.split(";") if params else []
        first = parts[0].split(":")[0] if parts else ""
        mods, event = 1, 1
        if len(parts) > 1:
            mm = parts[1].split(":")
            mods = int(mm[0] or 1)
            event = int(mm[1]) if len(mm) > 1 and mm[1] else 1
        usage: int | None = None
        if final == "u" and first.isdigit():
            code = int(first)
            if code == ord("c") and (mods - 1) & 4:
                return [QUIT] if event != 3 else []
            usage = KITTY.get(code) or HID.get(
                chr(code).lower() if code < 0x110000 else ""
            )
        elif final == "~" and first.isdigit():
            usage = CSI_TILDE.get(int(first))
        elif final in CSI_LETTER or final == "R":
            usage = CSI_LETTER.get(final, F1 + 2)
        if usage is None:
            return []
        if not self.kitty:
            return self._legacy(usage, now)
        if event == 2:
            return []  # a repeat: still down
        return [(usage, event != 3)]

    def _legacy(self, usage: int, now: float) -> list[tuple[int, bool] | str]:
        if usage in self.down:
            self.repeating.add(usage)
            self.down[usage] = now + self.again
            return []
        self.down[usage] = now + self.hold
        return [(usage, True)]

    def tick(self, now: float) -> list[tuple[int, bool]]:
        """Legacy mode: releases of keys whose repeat stopped."""
        gone = [u for u, t in self.down.items() if t <= now]
        for u in gone:
            del self.down[u]
            self.repeating.discard(u)
        return [(u, False) for u in gone]

    def release_all(self) -> list[tuple[int, bool]]:
        out = [(u, False) for u in self.down]
        self.down.clear()
        return out


# X11 keysym names → USB HID usages: what the X server's key state can report
X11_KEYS = {
    **{chr(ord("a") + i): 0x04 + i for i in range(26)},
    **{str(i): 0x1E + i - 1 for i in range(1, 10)},
    "0": 0x27, "Return": 0x28, "Escape": 0x29, "BackSpace": 0x2A, "Tab": 0x2B, "space": 0x2C,
    "minus": 0x2D, "equal": 0x2E, "comma": 0x36, "period": 0x37, "slash": 0x38,
    "Right": RIGHT, "Left": LEFT, "Down": DOWN, "Up": UP,
    **{f"F{i}": F1 + i - 1 for i in range(1, 13)},
    "Control_L": LCTRL, "Shift_L": LSHIFT, "Alt_L": LALT,
    "Control_R": RCTRL, "Shift_R": RSHIFT, "Alt_R": RALT, "ISO_Level3_Shift": RALT,
}  # fmt: skip


class X11Keys:
    """The keyboard read from the X server (XQueryKeymap), not from the terminal: every press and
    release, Ctrl / Shift / Alt alone too — in any X terminal, inside GNU Screen / tmux as well.
    Only while the window that had the focus at the start has it (the terminal): elsewhere every
    key is released and nothing is sent."""

    def __init__(self, display=None) -> None:  # type: ignore[no-untyped-def]
        if display is None:
            from Xlib import display as xdisplay

            display = xdisplay.Display()
        self.d = display
        self.focus = self._focus()
        self.codes: dict[int, int] = {}
        from Xlib import XK

        for name, usage in X11_KEYS.items():
            ks = XK.string_to_keysym(name)
            for code, _index in self.d.keysym_to_keycodes(ks) if ks else ():
                self.codes.setdefault(code, usage)
        self.down: set[int] = set()

    def _focus(self) -> int:
        f = self.d.get_input_focus().focus
        return int(getattr(f, "id", f))

    def poll(self) -> list[tuple[int, bool]]:
        if self._focus() != self.focus:
            return self.release_all()
        keymap = self.d.query_keymap()
        now = {u for c, u in self.codes.items() if keymap[c >> 3] >> (c & 7) & 1}
        evs = [(u, True) for u in sorted(now - self.down)]
        evs += [(u, False) for u in sorted(self.down - now)]
        self.down = now
        return evs

    def release_all(self) -> list[tuple[int, bool]]:
        out = [(u, False) for u in sorted(self.down)]
        self.down = set()
        return out


# --- sources ----------------------------------------------------------------------------------


class Demo:
    """A sender inside the viewer: colour bars, a palette cycle and a box the keys move — the same
    packets a board sends, through the same decoder."""

    W, H = 320, 200

    def __init__(self) -> None:
        self.out = bytearray(hello(self.W, self.H, (4, 3)))
        rgb = bytearray()
        for i in range(256):
            hue = i / 256 * 2 * math.pi
            rgb += bytes(
                int(127.5 + 127.5 * math.sin(hue + k * 2.094)) for k in range(3)
            )
        rgb[0:3] = b"\0\0\0"
        rgb[3:6] = b"\xff\xff\xff"
        self.out += palette(bytes(rgb))
        self.x, self.y, self.n = 140.0, 80.0, 0
        self.held: set[int] = set()
        self.bg = bytes(
            2 + (x + y) % 254 if (x // 40 + y // 40) % 2 else 2 + x * 254 // self.W
            for y in range(self.H)
            for x in range(self.W)
        )
        self.box_at: tuple[int, int] | None = None
        self.t = time.monotonic()

    def write(self, data: bytes) -> None:
        for kind, p in Decoder().feed(data):
            if kind == T_KEY and len(p) >= 2:
                (self.held.add if p[1] else self.held.discard)(p[0])

    def read(self) -> bytes:
        now = time.monotonic()
        if now - self.t < 1 / 30:
            out, self.out = bytes(self.out), bytearray()
            return out
        dt, self.t = now - self.t, now
        sp = 120 * dt
        self.x += sp * ((RIGHT in self.held) - (LEFT in self.held))
        self.y += sp * ((DOWN in self.held) - (UP in self.held))
        self.x, self.y = (
            max(0, min(self.W - 40, self.x)),
            max(0, min(self.H - 30, self.y)),
        )
        bx, by = int(self.x), int(self.y)
        rows = set(range(by, by + 30))
        if self.box_at:
            rows |= set(range(self.box_at[1], self.box_at[1] + 30))
        if self.n == 0:
            rows = set(range(self.H))
        colour = 1 if 0x2C in self.held else 0
        for y in sorted(rows):
            line = bytearray(self.bg[y * self.W : (y + 1) * self.W])
            if by <= y < by + 30:
                line[bx : bx + 40] = bytes([colour]) * 40
            self.out += pixels(y * self.W, bytes(line))
        self.box_at = (bx, by)
        self.n += 1
        self.out += frame(self.n)
        if self.n % 90 == 0:
            self.out += f"demo: frame {self.n}\r\n".encode()
        out, self.out = bytes(self.out), bytearray()
        return out


def mate_port(serial: str | None) -> str:
    """The CDC port of the (one) Mate, by-id."""
    base = "/dev/serial/by-id"
    try:
        found = sorted(
            os.path.join(base, n)
            for n in os.listdir(base)
            if "_XIAO_Debug_Mate_" in n
            and n.endswith("-if00")
            and (not serial or serial.upper() in n.upper())
        )
    except FileNotFoundError:
        found = []
    if len(found) != 1:
        sys.exit(
            f"ERROR: {'no' if not found else 'more than one'} Mate CDC port in {base}"
            " (--serial MAC, or --port PATH)"
        )
    return found[0]


# --- the terminal -----------------------------------------------------------------------------


SYNC_BEGIN, SYNC_END = "\x1b[?2026h", "\x1b[?2026l"  # synchronized output (mode 2026)


def write_all(fd: int, text: str) -> None:
    data = memoryview(text.encode())
    while data:
        try:
            data = data[os.write(fd, data) :]
        except BlockingIOError:
            select.select([], [fd], [], 0.1)


def kitty_supported(fd_in: int, fd_out: int, timeout: float = 0.3) -> bool:
    """Ask for the kitty keyboard flags (CSI ? u) and the primary device attributes (CSI c):
    a terminal with the protocol answers the first before the second."""
    os.write(fd_out, b"\x1b[?u\x1b[c")
    got = b""
    end = time.monotonic() + timeout
    sel = selectors.DefaultSelector()
    sel.register(fd_in, selectors.EVENT_READ)
    while time.monotonic() < end and not re.search(rb"\x1b\[\?[0-9;]*c", got):
        if sel.select(max(0.0, end - time.monotonic())):
            got += os.read(fd_in, 1024)
    sel.close()
    return re.search(rb"\x1b\[\?\d+u", got) is not None


@dataclass
class Stats:
    rx: int = 0
    t0: float = field(default_factory=time.monotonic)
    frames0: int = 0
    rate: float = 0.0
    fps: float = 0.0
    text: str = ""

    def tick(self, now: float, frames: int) -> None:
        """Once a second: the frame rate and the link's byte rate of the last second."""
        if now - self.t0 >= 1:
            self.fps = (frames - self.frames0) / (now - self.t0)
            self.rate = self.rx / (now - self.t0)
            self.t0, self.frames0, self.rx = now, frames, 0


def clean(text: bytes) -> str:
    s = text.decode("utf-8", errors="replace")
    return "".join(ch for ch in s if ch.isprintable()).strip()


TCGETS2, TCSETS2 = 0x802C542A, 0x402C542B  # Linux (x86, arm): struct termios2, 44 bytes
BOTHER, CBAUD = 0o010000, 0o010017
TERMIOS2 = "<IIIIB19sII"


def set_baud(ser, baud: int) -> None:  # type: ignore[no-untyped-def]
    """Any baud rate: termios's B-constants end at 4 Mbaud and pyserial's arbitrary-rate path fails
    with newer glibc; termios2 (TCSETS2 with BOTHER) sets it directly — for a CDC port such as the
    Mate's it becomes the line coding, and the Mate's UART follows it."""
    if getattr(termios, f"B{baud}", None) is not None:
        ser.baudrate = baud
        return
    import fcntl

    buf = bytearray(struct.calcsize(TERMIOS2))
    fcntl.ioctl(ser.fileno(), TCGETS2, buf)
    f = list(struct.unpack(TERMIOS2, buf))
    f[2] = (f[2] & ~CBAUD) | BOTHER
    f[6] = f[7] = baud
    fcntl.ioctl(ser.fileno(), TCSETS2, struct.pack(TERMIOS2, *f))


def open_port(port: str, baud: int):  # type: ignore[no-untyped-def]
    import serial  # pyserial

    ser = serial.Serial(
        port, baud if getattr(termios, f"B{baud}", None) else 115200, timeout=0
    )
    set_baud(ser, baud)
    return ser


def command(text: str) -> bytes:
    """A text command for the sender (a line between packets: tools/display-sender takes
    "baud N", "mode full|rows", "fps N")."""
    return b"\0" + text.encode() + b"\r\n\0"


def measure(read: Callable[[], bytes], seconds: float) -> dict:
    """Receive for `seconds` without a terminal: frames, lost frames, errors, the byte rate and
    the sender's text lines."""
    dec, scr = Decoder(), Screen()
    texts: list[str] = []
    rx = 0
    t0 = time.monotonic()
    first = 0.0  # the first complete frame (the frame rate counts from there, not from the wait
    while (now := time.monotonic()) - t0 < seconds:  # for the next HELLO)
        data = read()
        rx += len(data)
        for kind, p in dec.feed(data):
            if kind is None:
                if t := clean(p):
                    texts.append(t)
            elif scr.apply(kind, p) and scr.frames == 1:
                first = time.monotonic()
        if not data:
            time.sleep(0.002)
    dt = max(now - t0, 1e-9)
    return {
        "seconds": round(dt, 2),
        "mode": f"{scr.w}x{scr.h}" if scr.w else "",
        "frames": scr.frames,
        "fps": round((scr.frames - 1) / (now - first), 2) if scr.frames > 1 else 0.0,
        "lost": scr.lost,
        "errors": dec.errors + scr.bad,
        "KiB/s": round(rx / dt / 1024, 1),
        "text": texts[-5:],
        # the sender's own stats line (tools/display-sender): the last one in the window
        "sender": next((t for t in reversed(texts) if t.startswith("sender:")), ""),
    }


def measure_main(args: argparse.Namespace) -> int:
    """--measure / --sweep: the link's numbers, no terminal needed (tools/display-sender)."""
    port = args.port or mate_port(args.serial)
    ser = open_port(port, args.baud)
    time.sleep(
        0.1
    )  # the Mate takes the port's rate when it opens: drop what came before
    ser.reset_input_buffer()
    # "a receiver listens": the sender sends the mode and a whole frame (on its own USB: starts writing there)
    ser.write(command("hello"))
    ser.write(
        command("mode full")
    )  # every pixel new in every frame: the link's throughput
    bauds = [int(b) for b in args.sweep.split(",")] if args.sweep else [args.baud]
    rates = [int(r) for r in args.rate.split(",")] if args.rate else [None]
    worst = 0
    try:
        current = args.baud
        for b in bauds:
            if b != current:
                ser.write(
                    command(f"baud {b}")
                )  # the sender confirms at the old rate, then switches
                ser.flush()
                time.sleep(0.3)
                set_baud(ser, b)
                current = b

            def read() -> bytes:
                return ser.read(ser.in_waiting or 1)

            for rate in rates:
                if rate is not None:
                    ser.write(command(f"rate {rate}"))  # bytes/s cap, 0 = none
                time.sleep(0.5)
                ser.reset_input_buffer()
                for text in (
                    args.send or []
                ):  # after "mode full": "mode count" overrides it
                    ser.write(command(text))
                r = {"baud": b, "rate": rate, **measure(read, args.measure)}
                print(json.dumps(r, ensure_ascii=False), flush=True)
                worst = max(worst, r["lost"] + r["errors"] + (0 if r["frames"] else 1))
    finally:
        if args.rate:
            ser.write(command("rate 0"))
        ser.write(command("mode rows"))  # back to the still picture
        if args.sweep and bauds[-1] != args.baud:
            ser.write(command(f"baud {args.baud}"))
            ser.flush()
        ser.close()
    return 1 if worst else 0


def run(args: argparse.Namespace) -> int:
    if args.baud is None:
        args.baud = DEFAULT_BAUD
    if args.measure:
        return measure_main(args)
    if args.demo:
        src: Demo | None = Demo()
        ser = None
        label = "demo"
    else:
        port = args.port or mate_port(args.serial)
        ser = open_port(port, args.baud)
        time.sleep(
            0.1
        )  # the Mate takes the port's rate when it opens: drop what came before
        ser.reset_input_buffer()
        # "a receiver listens": the sender sends the mode and a whole frame (on its own USB: starts writing there)
        ser.write(command("hello"))
        for text in args.send or []:
            ser.write(command(text))
        src = None
        label = f"{os.path.basename(port)} {args.baud} Bd"
    fd_in, fd_out = sys.stdin.fileno(), sys.stdout.fileno()
    if not os.isatty(fd_in):
        sys.exit("ERROR: needs a terminal")
    saved = termios.tcgetattr(fd_in)
    tty.setraw(fd_in)
    kitty = False if args.keys in ("legacy", "x11") else kitty_supported(fd_in, fd_out)
    keys = Keys(kitty, hold=args.hold)
    x11: X11Keys | None = None
    if args.keys == "x11" or (
        args.keys == "auto" and not kitty and os.environ.get("DISPLAY")
    ):
        try:
            x11 = X11Keys()
        except Exception as e:  # noqa: BLE001 — no X server, no python-xlib (Xlib has its own errors)
            if args.keys == "x11":
                termios.tcsetattr(fd_in, termios.TCSADRAIN, saved)
                sys.exit(f"ERROR: --keys x11: {e}")
    dec, scr = Decoder(), Screen()
    size = shutil.get_terminal_size()
    ren = Renderer(size.columns, size.lines - 1, args.colors)
    resized = [False]
    signal.signal(signal.SIGWINCH, lambda *_: resized.__setitem__(0, True))
    out = sys.stdout
    out.write("\x1b[?1049h\x1b[?25l\x1b[2J" + ("\x1b[>11u" if kitty else ""))
    out.flush()
    parts: list[str] = []
    sel = selectors.DefaultSelector()
    sel.register(fd_in, selectors.EVENT_READ, "keys")
    if ser:
        sel.register(ser.fileno(), selectors.EVENT_READ, "link")
    st = Stats()
    dirty = False
    last_draw = 0.0
    last_status = 0.0
    held_now: set[int] = set()

    def send(events: list[tuple[int, bool]]) -> None:
        data = b"".join(key(u, d) for u, d in events)
        for u, d in events:
            (held_now.add if d else held_now.discard)(u)
        if not data:
            return
        if ser:
            ser.write(data)
        elif src:
            src.write(data)

    def take(data: bytes) -> bool:
        """Decode received bytes into the screen; True when a frame completed."""
        st.rx += len(data)
        done = False
        for kind, p in dec.feed(data):
            if kind is None:
                if t := clean(p):
                    st.text = t[-200:]
            elif scr.apply(kind, p):
                done = True
        resync_on_loss()
        return done

    loss = {"seen": 0, "at": 0.0}

    def resync_on_loss() -> None:
        """The sender sends only changed rows: after a loss (a damaged packet, a frame gap) ask for
        the mode and a whole frame again, at most once a second."""
        n = dec.errors + scr.bad + scr.lost
        now = time.monotonic()
        if n != loss["seen"] and now - loss["at"] >= 1 and ser:
            loss["seen"], loss["at"] = n, now
            ser.write(command("hello"))

    try:
        while True:
            now = time.monotonic()
            for k, _ in sel.select(0.01):
                if k.data == "keys":
                    evs = keys.feed(os.read(fd_in, 4096), now)
                    if QUIT in evs:
                        return 0
                    if not x11:  # with X11 the terminal's bytes only bring Ctrl+C
                        send([e for e in evs if isinstance(e, tuple)])
                else:
                    assert ser is not None
                    dirty |= take(ser.read(ser.in_waiting or 1))
            if src:
                dirty |= take(src.read())
            send(x11.poll() if x11 else keys.tick(now))
            if resized[0]:
                resized[0] = False
                size = shutil.get_terminal_size()
                ren.resize(size.columns, size.lines - 1)
                parts.append("\x1b[0m\x1b[2J")
                dirty = True
            if dirty and now - last_draw >= 1 / args.fps:
                parts.append(ren.render(scr))
                dirty, last_draw = False, now
            st.tick(now, scr.frames)
            if now - last_status >= 0.25:
                last_status = now
                mode = f"{scr.w}×{scr.h}" if scr.w else "waiting for a HELLO"
                keys_s = (
                    "keys: X11"
                    if x11
                    else "kitty keys"
                    if kitty
                    else f"keys: auto-repeat ({args.hold:g} s)"
                )
                held = " ".join(sorted({name(u) for u in held_now})) or "-"
                line = (
                    f" {label} │ {mode} │ {st.fps:4.1f} fps │ {st.rate / 1024:6.1f} KiB/s │ "
                    f"lost {scr.lost} │ errors {dec.errors + scr.bad} │ {keys_s} │ held {held} │ Ctrl+C quits │ {st.text}"
                )
                parts.append(
                    f"\x1b[{size.lines};1H\x1b[0m\x1b[7m{line[: size.columns].ljust(size.columns)}\x1b[0m"
                )
            if parts:
                # one write, as one synchronized update (the terminal shows it whole, no tearing:
                # kitty, foot, WezTerm, Ghostty…; others ignore the mode)
                write_all(fd_out, "".join([SYNC_BEGIN, *parts, SYNC_END]))
                parts.clear()
    finally:
        try:
            send(x11.release_all() if x11 else keys.release_all())
            send([(u, False) for u in list(held_now)])
        except OSError:
            pass
        out.write(("\x1b[<u" if kitty else "") + "\x1b[0m\x1b[?25h\x1b[?1049l")
        out.flush()
        termios.tcsetattr(fd_in, termios.TCSADRAIN, saved)
        if ser:
            ser.close()


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    add_arguments(ap)
    return ap


def add_arguments(ap: argparse.ArgumentParser) -> None:
    src = ap.add_mutually_exclusive_group()
    src.add_argument(
        "--port", help="a serial port (default: the Mate's CDC port, by-id)"
    )
    src.add_argument("--demo", action="store_true", help="a test pattern, no hardware")
    ap.add_argument(
        "--baud",
        type=int,
        help=f"the link's rate (opening the port sets the Mate's UART to it); default: through the "
        f"Mate its current rate, else {DEFAULT_BAUD}",
    )
    ap.add_argument("--colors", choices=("truecolor", "256"), default="truecolor")
    ap.add_argument(
        "--keys",
        choices=("auto", "legacy", "x11"),
        default="auto",
        help="auto: the kitty keyboard protocol when the terminal has it, else the X server's key "
        "state (X11), else the terminal's bytes (legacy: auto-repeat)",
    )
    ap.add_argument(
        "--hold",
        type=float,
        default=0.7,
        metavar="S",
        help="legacy keys: how long a key stays down waiting for its first auto-repeat",
    )
    ap.add_argument("--fps", type=float, default=30, help="redraw at most this often")
    ap.add_argument(
        "--send",
        action="append",
        metavar="TEXT",
        help='a text command for the board at start (repeatable), e.g. "mode rows" for tools/display-sender; '
        'with --measure sent before each window, after "mode full" (e.g. "mode count")',
    )
    ap.add_argument(
        "--measure",
        type=float,
        metavar="S",
        help="no picture: receive for S seconds, print frames / lost / errors / rate as JSON",
    )
    ap.add_argument(
        "--rate",
        metavar="LIST",
        help='with --measure: comma-separated sender byte rates ("rate N", 0 = no cap), one measurement per baud and rate',
    )
    ap.add_argument(
        "--sweep",
        metavar="BAUDS",
        help="with --measure: switch the sender (and the link) through these rates, e.g. 921600,2000000",
    )


def main(
    argv: list[str] | None = None, call: Callable[[argparse.Namespace], int] = run
) -> int:
    ap = build_parser()
    ap.add_argument("--serial", help="the Mate's USB serial number (MAC)")
    return call(ap.parse_args(argv))


if __name__ == "__main__":
    sys.exit(main())
