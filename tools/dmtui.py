#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyusb==1.3.1", "textual==8.2.8"]
# ///
"""dmtui — full-screen terminal UI for the XIAO Debug Mate (the Web UI's terminal twin).

    tools/dmtui.py                  # or: tools/dmctl.py tui
    tools/dmtui.py --serial A1B2C3D4E5F6

Power (U / I / P, statistics), a log-scale current sparkline, the UART scrollback and a console
line. Everything goes over USB vendor requests (like `dmctl`), not the CDC port: it changes no
baud rate and runs beside a terminal that has the CDC port open.

Console line: text is sent to the target with the chosen line ending; lines starting with "/"
are commands for the Mate: /help, /target grove|xiao, /baud N|auto, /eol lf|cr|crlf|none,
/reset (statistics), /clear (log view), /ts (timestamps on/off), /tb 0-3 (graph time base).
"""

from __future__ import annotations

import argparse
import importlib.util
import math
import struct
import sys
import time
from collections import deque
from collections.abc import Callable
from pathlib import Path
from typing import Any, ClassVar

from textual import work
from textual.app import App, ComposeResult
from textual.binding import Binding
from textual.containers import Horizontal, Vertical
from textual.widgets import Footer, Header, Input, RichLog, Sparkline, Static

_spec = importlib.util.spec_from_file_location(
    "dmctl", Path(__file__).resolve().with_name("dmctl.py")
)
assert _spec and _spec.loader
dmctl = importlib.util.module_from_spec(_spec)
sys.modules.setdefault("dmctl", dmctl)
_spec.loader.exec_module(dmctl)

LOG_MAX = 5000  # lines kept in the log view
RANGES = ["µA range", "mA range", "A range", "range ?"]
TIMEBASES = ["2.4 s", "12 s", "60 s", "5 min"]
HELP = (
    "commands: /target grove|xiao  /baud N|auto  /eol lf|cr|crlf|none  /reset  /clear  /ts  /tb 0-3\n"
    "port: /mode uart|i2c|io  /role master|sniff|device  /emu KIND [values]  /pullups on|off  "
    "/io levels|dht|ultrasonic|output  /out 0|1\n"
    "board: /board  /pins   logic: /la [edge|start|now] (a VCD + I2C in the log)\n"
    "device: /backlight 5-100  /comp raw|stock  /wheel normal|inverted  /loopback on|off  /diag   /help\n"
    "anything else goes to the target"
)


def si(v: float | None, unit: str) -> str:
    if v is None or not math.isfinite(v):
        return "–"
    a = abs(v)
    for scale, prefix in ((1.0, ""), (1e-3, "m"), (1e-6, "µ"), (1e-9, "n")):
        if a >= scale * 0.99995 or scale == 1e-9 or a == 0:
            return f"{v / scale:.4g} {prefix}{unit}" if a else f"0 {unit}"
    return f"{v} {unit}"


def dur(s: int) -> str:
    h, m, x = s // 3600, s // 60 % 60, s % 60
    return (f"{h}:" if h else "") + f"{m:02d}:{x:02d}"


BOOT_JUMP_S = 5.0  # the boot time (now - uptime) moving this much = the Mate restarted


class LogState:
    """Incremental scrollback like the Web UI: wall-clock time per line fixed once; a restart of
    the Mate restarts the line numbering. A restart is told by its boot time (now - uptime)
    jumping — also when the Mate was away longer than it had been up, when the uptime alone
    would not go back."""

    def __init__(self) -> None:
        self.last_seq = -1
        self.boot = 0.0
        self.last_uptime = -1

    def update(
        self, r: dict, now: float | None = None
    ) -> tuple[list[dict], dict | None, bool]:
        """New complete lines, the current open line (or None) and whether the Mate restarted."""
        up = r["uptime_ms"]
        boot = (time.time() if now is None else now) - up / 1000
        restarted = self.last_uptime >= 0 and (
            up < self.last_uptime or abs(boot - self.boot) > BOOT_JUMP_S
        )
        self.last_uptime = up
        if not self.boot or restarted or abs(boot - self.boot) > 0.5:
            self.boot = boot  # also follows the slow drift of the two clocks
        if restarted:
            self.last_seq = -1
            return [], None, True
        new, open_line = [], None
        for line in r["lines"]:
            if line["seq"] <= self.last_seq:
                continue
            line["wall"] = self.boot + line["t_ms"] / 1000
            if line["open"]:
                open_line = line
            else:
                new.append(line)
                self.last_seq = line["seq"]
        return new, open_line, False


def fmt_ts(wall: float) -> str:
    return (
        time.strftime("%H:%M:%S", time.localtime(wall))
        + f".{int(wall * 1000) % 1000:03d}"
    )


class DmTui(App):
    CSS = """
    #left { width: 36; padding: 0 1; }
    #right { padding: 0 1; }
    #power { height: 7; border: round $primary; padding: 0 1; }
    #stats { height: 10; border: round $primary; padding: 0 1; }
    #uart { height: 7; border: round $accent; padding: 0 1; }
    #graph-title { height: 1; color: $text-muted; }
    #graph { height: 5; width: 1fr; }
    #log { border: round $accent; }
    #open { height: 1; color: $text-muted; }
    """
    TITLE = "XIAO Debug Mate"
    BINDINGS: ClassVar[list[Binding | tuple[str, str] | tuple[str, str, str]]] = [
        Binding("ctrl+q", "quit", "Quit"),
        # GNU Screen / terminals with XON/XOFF flow control eat ctrl+q: ctrl+c quits too
        Binding("ctrl+c", "quit", "Quit", show=False, priority=True),
        Binding("ctrl+t", "target", "Grove/XIAO"),
        Binding("ctrl+b", "autobaud", "Auto-baud"),
        Binding("ctrl+r", "reset", "Reset stats"),
        Binding("ctrl+l", "clear", "Clear log"),
        Binding("ctrl+g", "timebase", "Graph time"),
    ]

    def __init__(self, connect: Callable[[], Any], period: float = 1.0) -> None:
        super().__init__()
        self.link = dmctl.MateLink(connect, dmctl.CLIENT_TUI)
        self.period = period
        self.log_state = LogState()
        self.offline = False
        self.eol = "lf"
        self.timestamps = True
        self.tb = 0
        self.status: dict | None = None
        self.history: list[str] = []
        self.hist_pos = 0
        self.log_lines: deque[str] = deque(
            maxlen=LOG_MAX
        )  # what the log shows (tests, /clear)

    def compose(self) -> ComposeResult:
        yield Header()
        with Horizontal():
            with Vertical(id="left"):
                yield Static("", id="power")
                yield Static("", id="stats")
                yield Static("", id="uart")
            with Vertical(id="right"):
                yield Static("", id="graph-title")
                yield Sparkline([], id="graph")
                yield RichLog(id="log", wrap=True, markup=False, max_lines=LOG_MAX)
                yield Static(
                    "", id="open", markup=False
                )  # raw target text: "[" must not be markup
                yield Input(
                    placeholder="send to the target — /help for commands", id="cmd"
                )
        yield Footer()

    def on_mount(self) -> None:
        self.query_one("#power", Static).border_title = "Power"
        self.query_one("#stats", Static).border_title = "Statistics"
        self.query_one("#uart", Static).border_title = "UART"
        self.query_one("#log", RichLog).border_title = "Target log"
        self.query_one("#cmd", Input).focus()
        self.poll()
        self.set_interval(self.period, self.poll)
        self.link.start_heartbeat()  # the Mate's PC icon (DM_REQ_CLIENT) while the TUI runs

    def on_unmount(self) -> None:
        self.link.stop_heartbeat()

    # ── device access (in a thread: USB transfers block) ──

    def call_dev(self, fn: Callable[[Any], Any]) -> Any:
        """fn(dev), serialized with every other device access (poll and actions run in
        different threads); a USB error drops the link (found again on the next poll)."""
        return self.link.call(fn)

    @work(thread=True, exclusive=True, group="poll")
    def poll(self) -> None:
        try:
            st = self.call_dev(dmctl.web_status)
            chart = self.call_dev(
                lambda d: bytes(
                    d.ctrl_transfer(dmctl.REQ_IN, dmctl.CHART, self.tb, 0, 4096)
                )
            )
            log = self.call_dev(
                lambda d: dmctl.web_log(d, self.log_state.last_seq, 200)
            )
        except dmctl.LINK_ERRORS as e:  # unplugged, resetting, reflashed: keep trying
            why = (
                str(e)
                if isinstance(e, dmctl.MateMissing)
                else f"{type(e).__name__}: {e}"
            )
            self.call_from_thread(self.show_offline, why)
            return
        self.call_from_thread(self.show, st, chart, log)

    def show_offline(self, why: str) -> None:
        """The Mate is away: say so where the values were (they would look live otherwise)."""
        if not self.offline:
            self.write_log("──── Mate offline ────")
        self.offline = True
        self.sub_title = f"OFFLINE: {why} — reconnecting"
        self.query_one("#power", Static).update(f"[b red]offline[/b red]\n{why}")
        self.query_one("#uart", Static).update("[b red]offline[/b red]")

    def show(self, st: dict, chart: bytes, log: dict) -> None:
        if self.offline:
            self.offline = False
            self.notify("Mate back")
        self.status = st
        self.sub_title = f"{st['version']} · up {dur(st['uptime_s'])}"
        p = self.query_one("#power", Static)
        if st["ina"]:
            p.update(
                f"[b]{si(st['U'], 'V')}[/b]\n[b]{si(st['I'], 'A')}[/b]\n"
                f"[b]{si(st['P'], 'W')}[/b]\n"
                f"{RANGES[st['range']] if st['range'] < 4 else '?'} · {st['rate']} S/s"
                + ("" if st["raw"] else " · stock comp")
                + (
                    "\n[b yellow]mA range stuck: µA ±20 µA[/b yellow]"
                    if st["range"] == 1 and abs(st["I"]) < dmctl.RANGE_HINT_BELOW_A
                    else ""
                )
            )
        else:
            p.update("[b red]INA228 error[/b red]")
        s = st["stats"]
        rows = [
            ("I avg", si(s["I_avg"], "A")),
            ("I min", si(s["I_min"], "A")),
            ("I max", si(s["I_max"], "A")),
            ("P max", si(s["P_max"], "W")),
            ("Charge", si(s["Q_Ah"], "Ah")),
            ("Energy", si(s["E_Wh"], "Wh")),
            ("Time", dur(s["t_s"])),
        ]
        self.query_one("#stats", Static).update(
            "\n".join(f"{k:<8}{v:>18}" for k, v in rows)
        )
        u = st["uart"]
        ab = {
            1: "measuring…",
            2: f"measured ~{u['autobaud_measured']} Bd",
            3: "no rate found",
        }
        p = st["port"]
        if p["mode"] == "uart":
            text = (
                f"{u['target'].upper()} · {u['baud']} Bd\nRX {u['rx']} B · TX {u['tx']} B\n"
                f"{st['board']['summary']}\n"
                f"eol {self.eol} · {ab.get(u['autobaud'], '')}"
            )
        else:
            mode = "IO " + p["io"] if p["mode"] == "io" else "I2C " + p.get("role", "")
            text = f"{u['target'].upper()} · {mode}\n{p['live'].rstrip()}"
        self.query_one("#uart", Static).update(text)
        self.show_chart(chart)
        self.show_log(log)

    def show_chart(self, raw: bytes) -> None:
        _bin_us, n = struct.unpack_from("<II", raw)
        cols = [struct.unpack_from("<fff", raw, 8 + 12 * i) for i in range(n)]
        means = [c[2] for c in cols if math.isfinite(c[2])]
        graph = self.query_one("#graph", Sparkline)
        graph.data = [math.log10(max(m, 1e-7)) for m in means] or [0.0]
        lo = min(means) if means else float("nan")
        hi = max(c[1] for c in cols if math.isfinite(c[1])) if means else float("nan")
        self.query_one("#graph-title", Static).update(
            f"Current, last {TIMEBASES[self.tb]} (log): {si(lo, 'A')} … {si(hi, 'A')}"
        )

    def show_log(self, r: dict) -> None:
        new, open_line, restarted = self.log_state.update(r)
        if restarted:
            self.write_log("──── Mate restarted ────")
        for line in new:
            ts = (
                ""
                if not self.timestamps
                else (" " * 13 if line["cont"] else fmt_ts(line["wall"]) + " ")
            )
            self.write_log(ts + line["text"])
        self.query_one("#open", Static).update(open_line["text"] if open_line else "")

    def write_log(self, text: str) -> None:
        self.log_lines.append(text)
        self.query_one("#log", RichLog).write(text)

    # ── console line ──

    def on_input_submitted(self, ev: Input.Submitted) -> None:
        text = ev.value
        ev.input.value = ""
        if text and (not self.history or self.history[-1] != text):
            self.history.append(text)
        self.hist_pos = len(self.history)
        if text.startswith("/"):
            self.command(text[1:].split())
        else:
            data = text.encode() + dmctl.EOL[self.eol]
            self.device_action(lambda d: dmctl.uart_send(d, data))

    def on_key(self, ev: Any) -> None:
        if ev.key not in ("up", "down") or not self.history:
            return
        cmd = self.query_one("#cmd", Input)
        if not cmd.has_focus:
            return
        step = -1 if ev.key == "up" else 1
        self.hist_pos = max(0, min(len(self.history), self.hist_pos + step))
        cmd.value = (
            self.history[self.hist_pos] if self.hist_pos < len(self.history) else ""
        )
        cmd.cursor_position = len(cmd.value)
        ev.prevent_default()

    def command(self, words: list[str]) -> None:
        cmd, args = (words[0], words[1:]) if words else ("help", [])
        if cmd == "target" and args and args[0] in ("grove", "xiao"):
            self.device_action(
                lambda d: d.ctrl_transfer(
                    dmctl.REQ_OUT, dmctl.SET_TARGET, int(args[0] == "grove"), 0
                )
            )
        elif cmd == "baud" and args and args[0] == "auto":
            self.action_autobaud()
        elif cmd == "baud" and args and args[0].isdigit():
            b = int(args[0])
            self.device_action(
                lambda d: d.ctrl_transfer(
                    dmctl.REQ_OUT, dmctl.SET_BAUD, b & 0xFFFF, b >> 16
                )
            )
        elif cmd == "eol" and args and args[0] in dmctl.EOL:
            self.eol = args[0]
            self.notify(f"line ending: {self.eol}")
        elif cmd == "reset":
            self.action_reset()
        elif cmd == "clear":
            self.action_clear()
        elif cmd == "ts":
            self.timestamps = not self.timestamps
            self.notify(f"timestamps {'on' if self.timestamps else 'off'}")
        elif cmd == "tb" and args and args[0] in ("0", "1", "2", "3"):
            self.tb = int(args[0])
            self.poll()
        elif cmd == "mode" and args and args[0] in dmctl.PORT_MODES:
            p = (self.status or {}).get("port", {})
            mode = args[0]
            self.device_action(
                lambda d: dmctl.port_info(
                    d, mode, p.get("io", "levels"), p.get("role", "master")
                )
            )
        elif cmd == "role" and args and args[0] in dmctl.I2C_ROLES:
            role = args[0]
            self.device_action(
                lambda d: dmctl.port_info(d, "i2c", role=role, explicit=True)
            )
        elif cmd == "pullups" and args and args[0] in ("on", "off"):
            on = args[0] == "on"
            self.device_action(lambda d: dmctl.pullups(d, on))
        elif cmd == "io" and args and args[0] in dmctl.IO_TYPES:
            io = args[0]
            self.device_action(lambda d: dmctl.port_info(d, "io", io))
        elif cmd == "out" and args and args[0] in ("0", "1"):
            level = int(args[0])
            self.device_action(
                lambda d: d.ctrl_transfer(dmctl.REQ_OUT, dmctl.IO_OUT, level, 0)
            )
        elif cmd == "emu" and args and args[0] in dmctl.EMU_KINDS:
            kind = args[0]
            try:  # the values in the device's order: /emu bmp280 21.5 1002
                keys = [k for k, *_r in dmctl.EMU_VALUES[kind]]
                data = dmctl.emu_payload(
                    kind, 0, {k: float(v) for k, v in zip(keys, args[1:], strict=False)}
                )
            except ValueError as e:
                self.write_log(f"emu: {e}")
                return
            self.device_action(
                lambda d: (
                    dmctl.port_info(d, "i2c", role="device", explicit=True),
                    d.ctrl_transfer(dmctl.REQ_OUT, dmctl.EMU, 0, 0, data),
                )
            )
        elif (
            cmd == "backlight"
            and args
            and args[0].isdigit()
            and 5 <= int(args[0]) <= 100
        ):
            pct = int(args[0])
            self.device_action(
                lambda d: d.ctrl_transfer(dmctl.REQ_IN, dmctl.BACKLIGHT, pct, 0, 1)
            )
        elif cmd == "wheel" and args and args[0] in ("normal", "inverted"):
            inverted = args[0] == "inverted"

            def set_wheel(d: Any) -> None:
                if "wheel_inverted" not in dmctl.prefs_status(d):
                    raise ValueError("this firmware has no physical wheel setting")
                dmctl.prefs(d, wheel_inverted=inverted)

            self.device_action(set_wheel)
            self.notify(f"physical wheel: {args[0]}")
        elif cmd == "loopback" and (not args or args[0] in ("on", "off")):
            if args:
                on = args[0] == "on"
                self.device_action(
                    lambda d: d.ctrl_transfer(dmctl.REQ_OUT, dmctl.LOOPBACK, int(on), 0)
                )
                self.notify(f"loopback: {args[0]}")
            else:

                def read_loopback(d: Any) -> str:
                    raw = bytes(
                        d.ctrl_transfer(dmctl.REQ_IN, dmctl.GET_STATUS, 0, 0, 64)
                    )
                    state = dmctl.status_loopback(dmctl.parse_status(raw)["flags"])
                    if state is None:
                        raise ValueError(
                            "this firmware cannot report the loopback state"
                        )
                    return "on" if state else "off"

                try:
                    state = self.call_dev(read_loopback)
                    self.notify(f"loopback: {state}")
                except dmctl.LINK_ERRORS as e:
                    self.notify(f"failed: {e}", severity="error")
        elif cmd == "comp" and args and args[0] in ("raw", "stock"):
            raw = int(args[0] == "raw")
            self.device_action(
                lambda d: d.ctrl_transfer(dmctl.REQ_OUT, dmctl.COMP, raw, 0)
            )
        elif cmd in ("board", "pins", "diag"):
            self.show_info(cmd)
        elif cmd == "la" and (not args or args[0] in dmctl.LA_TRIGGERS):
            self.capture(args[0] if args else "edge")
        else:
            self.notify(HELP, timeout=8)

    @work(thread=True, group="action")
    def capture(self, trigger: str) -> None:
        """/la: a logic capture of the port's pins → la-HHMMSS.vcd here, I2C into the log."""
        try:
            st = self.call_dev(lambda d: dmctl.la_status(d, trigger, 100))
            for _ in range(100):
                if st["state"] == "done":
                    break
                time.sleep(0.1)
                st = self.call_dev(dmctl.la_status)
            if st["state"] != "done":
                self.call_from_thread(self.notify, f"no {trigger} on the pins in 10 s")
                return
            samples = dmctl.la_samples(
                self.call_dev(lambda d: dmctl.la_read(d, st["len"]))
            )
        except dmctl.LINK_ERRORS as e:
            self.call_from_thread(self.notify, f"failed: {e}", severity="error")
            return
        name = time.strftime("la-%H%M%S.vcd")
        Path(name).write_text(dmctl.la_vcd(samples, st["rate"], ("pin1", "pin2")))
        dec = dmctl.la_i2c(samples, st["rate"], 0)
        self.call_from_thread(
            self.write_log,
            f"logic: {len(samples)} samples → {name}, {len(dec)} I2C transactions",
        )
        for t, text in dec[:40]:
            self.call_from_thread(self.write_log, f"  {t / 1000:9.3f} ms  {text}")

    @work(thread=True, group="action")
    def show_info(self, what: str) -> None:
        """/board, /pins, /diag: read once, shown in the log."""
        try:
            if what == "board":
                b = self.call_dev(dmctl.board_info)
                text = (
                    dmctl.board_text(b)
                    + "\n"
                    + "\n".join(f"  {k}: {v}" for k, v in b.items())
                )
            elif what == "pins":
                self.call_dev(lambda d: dmctl.pins_info(d, refresh=True))
                time.sleep(0.5)
                _age, rows = self.call_dev(dmctl.pins_info)
                text = (
                    dmctl.pins_table(rows)
                    if rows
                    else "no pin state: needs a XIAO nRF52840 on SWD"
                )
            else:
                reason, crumb = struct.unpack(
                    "<II",
                    bytes(
                        self.call_dev(
                            lambda d: d.ctrl_transfer(dmctl.REQ_IN, dmctl.DIAG, 0, 0, 8)
                        )
                    ),
                )
                text = f"last reset: {dmctl.RESET_REASONS.get(reason, reason)}  breadcrumb 0x{crumb:08x}"
        except dmctl.LINK_ERRORS as e:
            self.call_from_thread(self.notify, f"failed: {e}", severity="error")
            return
        for line in text.splitlines():
            self.call_from_thread(self.write_log, line)

    @work(thread=True, group="action")
    def device_action(self, fn: Callable[[Any], Any]) -> None:
        try:
            self.call_dev(fn)
        except (
            dmctl.LINK_ERRORS
        ) as e:  # the Mate went away meanwhile: the poll shows it
            self.call_from_thread(self.notify, f"failed: {e}", severity="error")
            return
        self.call_from_thread(self.poll)

    # ── key actions ──

    def action_target(self) -> None:
        grove = not (self.status and self.status["uart"]["target"] == "grove")
        self.device_action(
            lambda d: d.ctrl_transfer(dmctl.REQ_OUT, dmctl.SET_TARGET, int(grove), 0)
        )

    def action_autobaud(self) -> None:
        self.device_action(
            lambda d: d.ctrl_transfer(dmctl.REQ_IN, dmctl.AUTOBAUD, 1, 0, 5)
        )
        self.notify("auto-baud: measuring for up to 5 s (the target must send)")

    def action_reset(self) -> None:
        self.device_action(
            lambda d: d.ctrl_transfer(dmctl.REQ_OUT, dmctl.RESET_STATS, 0, 0)
        )

    def action_clear(self) -> None:
        self.log_lines.clear()
        self.query_one("#log", RichLog).clear()

    def action_timebase(self) -> None:
        self.tb = (self.tb + 1) % len(TIMEBASES)
        self.poll()


def main() -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument("--serial", help="USB serial number (MAC) of a specific Mate")
    args = ap.parse_args()

    def connect() -> Any:
        devs = dmctl.find_all(args.serial)
        return devs[0] if len(devs) == 1 else None

    DmTui(connect).run()
    return 0


if __name__ == "__main__":
    sys.exit(main())
