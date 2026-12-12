#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyusb==1.3.1", "pyserial==3.5"]
# ///
"""fwcompare — two firmware images on one Mate, alternated, measured: the README's comparison table.

    TARGET_DEVICEID="<word0> <word1>" tools/fwcompare.py \\
        --a C=debug-mate-fw-v0.4.0.zip --b Rust=debug-mate-fw-rust-v0.4.0-rust.1.bin [--rounds 4]
    TARGET_DEVICEID="…" tools/fwcompare.py --release       # the latest C release and Rust pre-release
    tools/fwcompare.py --table run.jsonl                   # the table again from a (partial) run

The same setup as tools/bench_test.py: the Mate with a test XIAO nRF52840 running tools/xiao-console
in its socket (TARGET_DEVICEID guards it), the Mate lock, no EEPROM writes, the Mate's port mode and
view restored. Each round installs A then B (B then A every other round, to cancel drift) over USB and
measures: the sample stream, the INA228 sampler idle and with the I2C sniffer on, an SWD read, the
display protocol frames, a screenshot in the display view, restarts (the uptime going backwards).
The firmware that receives an update is credited with its rate (it receives the other build's image).
Every measurement is appended to the --json file (default fwcompare-<date>.jsonl) as it is taken; the
Markdown table (medians over the rounds) goes to stdout. The Mate measures the target's current, not
its own: the power rows read the USB meter in front of the Mate through its Prometheus exporter
(--meter-url, --meter-id; once a second during the idle and the streaming windows, --backlight 5 %
and the menu page, where the LEDs show no current bar; the backlight is restored afterwards, the view
goes back to Power; --dark switches the LEDs and the backlight off for the run, after every install);
without a reachable exporter they are reported as not measured.
The run ends on image A.
"""

from __future__ import annotations

import argparse
import contextlib
import hashlib
import importlib.util
import json
import os
import platform
import re
import statistics
import struct
import subprocess
import sys
import tempfile
import time
import urllib.request
from collections.abc import Callable
from datetime import datetime
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
_spec = importlib.util.spec_from_file_location(
    "bench_test", ROOT / "tools/bench_test.py"
)
assert _spec and _spec.loader
bt: Any = importlib.util.module_from_spec(_spec)
sys.modules.setdefault("bench_test", bt)
_spec.loader.exec_module(bt)
dm = bt.dm

SWD_KIB = 256
NO_METER = "not measured: no power meter reachable"
METER_URL = "http://localhost:9877/metrics"  # the exporter of the USB meter in front of the Mate
METER_ID = "8859c860aba0"
METER_MAX_AGE = 5.0  # s: an older reading is not used
POWER_BACKLIGHT = 5  # %, the default of --backlight
Agg = Callable[[list[float]], float]


# ── pure parts: order, statistics, the table ────────────────────────────────────


def order(rnd: int, labels: tuple[str, str]) -> tuple[str, str]:
    """A then B in even rounds, B then A in odd ones."""
    return labels if rnd % 2 == 0 else (labels[1], labels[0])


def med_min(values: list[float]) -> tuple[float, float]:
    return statistics.median(values), min(values)


def fmt(v: float | None) -> str:
    if v is None:
        return "—"
    if v >= 100:
        return f"{v:.0f}"
    return f"{v:.1f}" if v >= 1 else f"{v:.2f}"


def collect(records: list[dict[str, Any]]) -> dict[tuple[str, str], list[float]]:
    """{(firmware, metric): the values of all rounds}."""
    out: dict[tuple[str, str], list[float]] = {}
    for r in records:
        if r.get("value") is not None:
            out.setdefault((r["fw"], r["metric"]), []).append(float(r["value"]))
    return out


def power_row(
    title: str,
    metric: str,
    records: list[dict[str, Any]],
    vals: dict[tuple[str, str], list[float]],
    labels: tuple[str, str],
    cell: Callable[[str, str], str],
) -> tuple[str, list[str], str, str]:
    if not any((fw, metric) in vals for fw in labels):
        return (title, [NO_METER] * 2, "mA", "whole Mate")
    n = max(len(vals.get((fw, metric), [])) for fw in labels)
    first = next(r for r in records if r["metric"] == metric)
    lights = (
        "LEDs and backlight off"
        if first.get("dark")
        else f"backlight {first.get('backlight', '?')} %, LEDs on"
    )
    note = (
        f"whole Mate, {lights}, menu page, {n} × {first.get('minutes', '?'):g} min each"
    )
    return (title, [cell(fw, metric) for fw in labels], "mA", note)


def table(records: list[dict[str, Any]], labels: tuple[str, str]) -> str:
    """The README's table: Metric | A | B | Unit | Note, the median of the rounds per cell."""
    vals = collect(records)
    a, b = labels

    def cell(fw: str, metric: str, how: Agg = statistics.median) -> str:
        v = vals.get((fw, metric))
        return fmt(how(v)) if v else "—"

    def both(metric: str, how: Agg = statistics.median) -> list[str]:
        return [cell(fw, metric, how) for fw in labels]

    def total(metric: str) -> list[str]:
        return [f"{sum(vals.get((fw, metric), [])):.0f}" for fw in labels]

    # one restart count per firmware and round (an update metric can count once more: the run ends on A)
    rounds = min(len(vals.get((fw, "restarts"), [])) for fw in (a, b))
    rows = [
        power_row("Power, idle", "power_idle", records, vals, labels, cell),
        power_row(
            "Power, streaming samples",
            "power_stream",
            records,
            vals,
            labels,
            cell,
        ),
        (
            "Sample stream",
            both("stream_sps"),
            "S/s",
            "frames lost: {} vs {}".format(*total("stream_lost")),
        ),
        ("INA228 sampler, idle", both("sampler_idle"), "S/s", "median"),
        (
            "INA228 sampler, I2C sniffer on",
            both("sniff_median"),
            "S/s",
            "median; minimum {} vs {}".format(*both("sniff_min", min)),
        ),
        (
            "SWD read",
            both("swd_kibs"),
            "KiB/s",
            f"OpenOCD `dump_image` of {SWD_KIB} KB nRF52840 flash",
        ),
        (
            "Firmware update, receiving",
            both("update_kbs"),
            "KB/s",
            f"the other build's image: {cell(b, 'image_kb')} KB in {cell(a, 'update_s')} s vs {cell(a, 'image_kb')} KB in {cell(b, 'update_s')} s",
        ),
        ("Firmware image", both("image_kb"), "KB", ""),
        ("Display protocol frames", both("display_s"), "s", "the bench's display part"),
        (
            "Screenshot in the display view",
            both("screenshot_s"),
            "s",
            "median of 3 per round",
        ),
        ("Unexpected restarts", total("restarts"), "", ""),
    ]
    head = f"| Metric | {a} | {b} | Unit | Note |\n|---|---:|---:|---|---|\n"
    body = "\n".join(f"| {m} | {x[0]} | {x[1]} | {u} | {n} |" for m, x, u, n in rows)
    return f"{head}{body}\n\n({rounds} rounds, medians; a dash = no data)"


def parse_meter(
    text: str, meter: str, now: float, max_age: float = METER_MAX_AGE
) -> float | None:
    """The meter's current in mA from the exporter's text, None when it is down or its reading stale."""
    v: dict[str, float] = {}
    for line in text.splitlines():
        if line.startswith("#") or f'meter="{meter}"' not in line:
            continue
        name, _, val = line.rpartition(" ")
        with contextlib.suppress(ValueError):
            v[name.split("{")[0]] = float(val)
    if (
        v.get("meter_up") != 1.0
        or now - v.get("meter_last_seen_timestamp_seconds", 0) > max_age
    ):
        return None
    return v["meter_current_amps"] * 1000 if "meter_current_amps" in v else None


def power_stats(samples: list[float]) -> tuple[float, float, int]:
    """(mean mA, standard deviation, samples)."""
    return (
        statistics.fmean(samples),
        (statistics.stdev(samples) if len(samples) > 1 else 0.0),
        len(samples),
    )


def parse_stream(out: str) -> tuple[int, int, int] | None:
    """(frames, samples, lost frames) of `dmctl stream`'s summary line."""
    m = re.search(r"total: (\d+) frames, (\d+) samples, (\d+) frames lost", out)
    return (int(m[1]), int(m[2]), int(m[3])) if m else None


def parse_dump(out: str, elapsed: float, kib: int = SWD_KIB) -> float:
    """KiB/s of an OpenOCD dump_image: its own "(… KiB/s)" report, else size / wall time."""
    m = re.search(r"dumped \d+ bytes in [\d.]+s \(([\d.]+) KiB/s\)", out)
    return float(m[1]) if m else kib / elapsed


def pick_rust(releases: list[dict[str, Any]]) -> dict[str, str]:
    """The newest Rust pre-release (vX.Y.Z-rust.N): its image's name and URL, the SHA256SUMS URL ('' if none)."""
    for rel in releases:
        tag = rel.get("tag_name", "")
        if rel.get("prerelease") and "-rust." in tag:
            assets = {
                x["name"]: x["browser_download_url"] for x in rel.get("assets", [])
            }
            name = f"{dm.PROJECT}-rust-{tag}.bin"
            if name in assets:
                return {
                    "tag": tag,
                    "name": name,
                    "bin": assets[name],
                    "sums": assets.get("SHA256SUMS", ""),
                }
    raise dm.UpdateError("no Rust pre-release with an app image found")


# ── images ────────────────────────────────────────────────────────────────────


def load_image(path: str) -> bytes:
    data = Path(path).read_bytes()
    return dm.app_from_zip(data) if path.endswith(".zip") else data


def release_images() -> tuple[bytes, bytes]:
    """(the latest C release's app image, the latest Rust pre-release's); both checked against SHA256SUMS."""
    c = dm.release_image(dm.latest_release())
    rel: dict[str, str] | None = None
    for api in dm.RELEASE_APIS:  # the list, not /latest: pre-releases are not "latest"
        with contextlib.suppress(OSError, ValueError, dm.UpdateError):
            rel = pick_rust(json.loads(dm.http_get(api)))
            break
    if rel is None:
        raise dm.UpdateError("no Rust pre-release found")
    data = dm.http_get(rel["bin"])
    if rel["sums"]:
        lines = (
            ln.split(None, 1)
            for ln in dm.http_get(rel["sums"]).decode().splitlines()
            if ln.strip()
        )
        sums = {n.strip().lstrip("*"): d for d, n in lines}
        if hashlib.sha256(data).hexdigest() != sums.get(rel["name"]):
            raise dm.UpdateError(f"{rel['name']}: SHA-256 does not match SHA256SUMS")
    return c, data


# ── the measurements ──────────────────────────────────────────────────────────


class Run:
    def __init__(self, b: Any, a: argparse.Namespace, out: Path) -> None:
        self.b, self.a, self.out = b, a, out
        self.running = ""  # the label of the installed image, "" = unknown
        self.rnd = 0
        self.uptime = 0
        self.restarts = 0
        self.have_meter = a.meter_url != "" and self.meter_mA() is not None

    def rec(self, fw: str, metric: str, value: float | None, **extra: Any) -> None:
        now = datetime.now().astimezone().isoformat(timespec="seconds")
        line = {
            "t": now,
            "round": self.rnd,
            "fw": fw,
            "metric": metric,
            "value": value,
            **extra,
        }
        with self.out.open("a") as f:
            f.write(json.dumps(line) + "\n")
        print(f"  {fw:<8} {metric:<14} {value}", flush=True)

    def watch(self) -> None:
        """Counts a restart when the uptime went backwards since the last look."""
        raw = bytes(self.b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_STATUS, 0, 0, 64))
        up = int(struct.unpack(dm.STATUS_FMT, raw)[-1])
        if up < self.uptime:
            self.restarts += 1
        self.uptime = up

    def rates(self, seconds: float, every: float, once: bool = False) -> list[float]:
        """The sampler's S/s, polled for a while (once: a single reading)."""
        out: list[float] = []
        end = time.monotonic() + seconds
        while once or time.monotonic() < end:
            raw = bytes(self.b.dev.ctrl_transfer(dm.REQ_IN, dm.GET_SAMPLER, 0, 0, 64))
            out.append(float(struct.unpack_from("<I", raw)[0]))
            self.watch()
            if once:
                break
            time.sleep(every)
        return out

    def meter_mA(self) -> float | None:
        try:
            with urllib.request.urlopen(
                urllib.request.Request(self.a.meter_url), timeout=3
            ) as r:
                return parse_meter(r.read().decode(), self.a.meter_id, time.time())
        except OSError:
            return None

    def power(
        self,
        fw: str,
        metric: str,
        seconds: float,
        during: Callable[[], bool] = lambda: False,
    ) -> None:
        """Polls the meter about once a second for `seconds` (or until during() says it is over)."""
        if not self.have_meter:
            return
        got: list[float] = []
        end = time.monotonic() + seconds
        while time.monotonic() < end and not during():
            ma = self.meter_mA()
            if ma is not None:
                got.append(ma)
            time.sleep(1)
        if got:
            mean, sd, n = power_stats(got)
            self.power_rec(fw, metric, mean, sd, n, self.a.stream_min)

    def power_rec(
        self, fw: str, metric: str, mean: float, sd: float, n: int, minutes: float
    ) -> None:
        self.rec(
            fw,
            metric,
            mean,
            stdev=sd,
            samples=n,
            minutes=minutes,
            backlight=self.a.backlight,
            dark=self.a.dark,
        )

    def menu(self) -> None:
        """The menu page: the Power page's LEDs would show a bar graph of the current."""
        self.b.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_VIEW, dm.VIEWS["menu"], 0xFFFF)

    def idle(self, fw: str, seconds: float) -> list[float]:
        """The idle window: the sampler's rate every 5 s and the meter every second, together."""
        rates: list[float] = []
        mA: list[float] = []
        end = time.monotonic() + seconds
        tick = 0
        while time.monotonic() < end:
            tick += 1
            if tick % 5 == 1:
                rates += self.rates(0, 0, once=True)
                self.watch()
            if self.have_meter and (ma := self.meter_mA()) is not None:
                mA.append(ma)
            time.sleep(1)
        if mA:
            mean, sd, n = power_stats(mA)
            self.power_rec(fw, "power_idle", mean, sd, n, self.a.idle_min)
        return rates

    def install(self, fw: str, img: bytes) -> None:
        """Installs the image over USB; the firmware that was running is credited with the rate."""
        _project, version = dm.image_info(img)
        t0 = time.monotonic()
        dm.ota_send(lambda fn: fn(self.b.dev), img)
        secs = time.monotonic() - t0
        if self.running:
            self.rec(
                self.running, "update_kbs", len(img) / 1000 / secs, version=version
            )
            self.rec(self.running, "update_s", secs)
        self.rec(fw, "image_kb", len(img) / 1000)
        self.b.refind(40, reboot=True)
        bt.check(self.b.version() == version, f"runs {self.b.version()}, not {version}")
        self.running = fw
        time.sleep(10)  # settled: the sampler, the UI
        self.watch()
        self.restarts = 0  # the update's reboot is not a surprise
        self.menu()

    def measure(self, fw: str) -> None:
        a, b = self.a, self.b
        b.console()
        self.menu()
        # Not persisted: every install starts lit, so again for each firmware.
        if a.dark:
            dm.dark(b.dev, dm.DARK_LEDS | dm.DARK_BACKLIGHT)
        p = subprocess.Popen(
            bt.DMCTL + ["stream", "--duration", str(int(a.stream_min * 60))],
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )  # fmt: skip
        self.power(
            fw, "power_stream", a.stream_min * 60 + 60, lambda: p.poll() is not None
        )
        outtext = p.communicate(timeout=120)[0]
        b.refind()
        got = parse_stream(outtext)
        if got:
            self.rec(fw, "stream_sps", got[1] / (a.stream_min * 60))
            self.rec(fw, "stream_lost", got[2])
        self.watch()
        v = self.idle(fw, a.idle_min * 60)
        self.rec(fw, "sampler_idle", statistics.median(v), minimum=min(v))
        b.exerciser()
        dm.port_info(b.dev, "i2c", role="sniff")
        time.sleep(3)
        med, low = med_min(self.rates(60, 2))
        self.rec(fw, "sniff_median", med)
        self.rec(fw, "sniff_min", low)
        b.uart()  # back from the sniffer
        dump = Path(tempfile.gettempdir()) / "fwcompare.bin"
        t0 = time.monotonic()
        out = bt.openocd(f"dump_image {dump} 0x0 0x{SWD_KIB * 1024:x}")
        self.rec(fw, "swd_kibs", parse_dump(out, time.monotonic() - t0))
        dump.unlink(missing_ok=True)
        t0 = time.monotonic()
        try:
            bt.t_display(b, a)
            self.menu()
            self.rec(fw, "display_s", time.monotonic() - t0)
        except bt.Fail as e:
            self.rec(fw, "display_s", None, error=str(e))
        self.rec(fw, "screenshot_s", self.screenshot())
        self.watch()
        self.rec(fw, "restarts", self.restarts)
        self.restarts = 0

    def screenshot(self) -> float:
        """Median time of reading the screen while the display view shows a picture."""
        b = self.b
        b.console()
        b.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_VIEW, dm.VIEWS["display"], 0xFFFF)
        try:
            time.sleep(0.5)
            b.send("disp 10")
            time.sleep(1.2)
            times = []
            for _ in range(3):
                t0 = time.monotonic()
                dm.read_screen(b.dev)
                times.append(time.monotonic() - t0)
            return statistics.median(times)
        finally:
            self.menu()


def run(a: argparse.Namespace) -> int:
    if a.release:
        labels = ("C", "Rust")
        imgs = dict(zip(labels, release_images(), strict=True))
    else:
        specs = [s.split("=", 1) for s in (a.a, a.b)]
        labels = (specs[0][0], specs[1][0])
        imgs = {lab: load_image(path) for lab, path in specs}
    want = os.environ.get("TARGET_DEVICEID", "")
    tid = bt.target_id()
    if not tid or tid != want:
        print(
            f"ERROR: the target's FICR DEVICEID is '{tid}'; set TARGET_DEVICEID=\"{tid}\" for a board that may be reset / overwritten",
            file=sys.stderr,
        )
        return 100
    out = Path(a.json or f"fwcompare-{datetime.now():%Y%m%d-%H%M}.jsonl")
    bench = bt.Bench(a.serial)
    port0 = dm.port_info(bench.dev)
    r = Run(bench, a, out)
    backlight0 = int(
        bytes(bench.dev.ctrl_transfer(dm.REQ_IN, dm.BACKLIGHT, 0, 0, 1))[0]
    )
    bench.dev.ctrl_transfer(
        dm.REQ_IN, dm.BACKLIGHT, a.backlight, 0, 1
    )  # persisted: restored below
    if not r.have_meter:
        print(
            f"no power meter at {a.meter_url or '(disabled)'}: the power rows are {NO_METER}",
            file=sys.stderr,
        )
    ver = {lab: dm.image_info(img)[1] for lab, img in imgs.items()}
    try:
        for rnd in range(a.rounds):
            r.rnd = rnd
            for fw in order(rnd, labels):
                print(
                    f"round {rnd + 1}/{a.rounds}: {fw} {ver[fw]}  ({datetime.now():%H:%M})",
                    flush=True,
                )
                r.install(fw, imgs[fw])
                r.measure(fw)
        if r.running != labels[0]:
            r.install(labels[0], imgs[labels[0]])  # leave the Mate on A
    finally:
        with contextlib.suppress(*dm.LINK_ERRORS, bt.Fail):
            bench.refind(20)
            bench.dev.ctrl_transfer(dm.REQ_IN, dm.BACKLIGHT, backlight0, 0, 1)
            bench.dev.ctrl_transfer(dm.REQ_OUT, dm.SET_VIEW, dm.VIEWS["u"], 0xFFFF)
            dm.port_info(bench.dev, port0["mode"], port0["io"], port0["role"])
            bench.dev.ctrl_transfer(
                dm.REQ_OUT, dm.SET_TARGET, int(port0["port"] == "grove"), 0
            )
    print(
        f"Measured {datetime.now():%Y-%m-%d} on {platform.node()}: {labels[0]} {ver[labels[0]]} vs {labels[1]} {ver[labels[1]]}, "
        f"{a.rounds} rounds alternating, {a.stream_min:g} min streaming and {a.idle_min:g} min idle each.\n"
    )
    print(table(read_records(out), labels))
    return 0


def read_records(path: Path) -> list[dict[str, Any]]:
    return [json.loads(ln) for ln in path.read_text().splitlines() if ln.strip()]


def main() -> int:
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument(
        "--a",
        help="LABEL=FILE (a release .zip or an app .bin): the image the run ends on",
    )
    ap.add_argument("--b", help="LABEL=FILE")
    ap.add_argument(
        "--release",
        action="store_true",
        help="the latest C release (A) and Rust pre-release (B)",
    )
    ap.add_argument("--rounds", type=int, default=4)
    ap.add_argument(
        "--idle-min",
        type=float,
        default=5,
        help="sampler idle: minutes per image and round",
    )
    ap.add_argument(
        "--stream-min",
        type=float,
        default=5,
        help="sample stream: minutes per image and round",
    )
    ap.add_argument(
        "--meter-url",
        default=METER_URL,
        help="the USB meter's Prometheus exporter ('' = no power rows)",
    )
    ap.add_argument(
        "--backlight",
        type=int,
        default=POWER_BACKLIGHT,
        help="display backlight %% for the run (restored afterwards)",
    )
    ap.add_argument(
        "--dark",
        action="store_true",
        help="LEDs and backlight off during the run (dmctl leds off + backlight 0; needs a firmware with DM_REQ_DARK)",
    )
    ap.add_argument("--meter-id", default=METER_ID, help="its meter label")
    ap.add_argument(
        "--json",
        help="the measurements, one JSON line each (default fwcompare-<date>.jsonl)",
    )
    ap.add_argument(
        "--table", metavar="JSONL", help="only print the table of such a file"
    )
    ap.add_argument("--serial", help="USB serial number (MAC) of the Mate")
    a = ap.parse_args()
    if a.table:
        recs = read_records(Path(a.table))
        names = [*dict.fromkeys(r["fw"] for r in recs), "?", "?"]
        print(table(recs, (names[0], names[1])))
        return 0
    if not a.release and not (a.a and a.b and "=" in a.a and "=" in a.b):
        ap.error("give --a LABEL=FILE and --b LABEL=FILE, or --release")
    serial = dm.lock_serial(a)
    lock = dm.lock_path(serial)
    token = os.environ.get("DMCTL_LOCK")
    mine = token is not None and (dm.lock_state(lock) or {}).get("token") == token
    try:
        token = dm.lock_take(lock, "fwcompare.py", None, token, os.getpid())
    except dm.LockHeld as e:
        print(dm.lock_held_message(e.args[0]), file=sys.stderr)
        return int(dm.LOCK_EXIT)
    os.environ["DMCTL_LOCK"] = token
    bt.SERIAL = a.serial or ""
    try:
        with dm.lock_heartbeat(
            lock, token, (dm.lock_state(lock) or {}).get("ttl_min", dm.LOCK_TTL_MIN)
        ):
            return run(a)
    except (dm.UpdateError, bt.Fail, OSError) as e:
        print(f"ERROR: {e}", file=sys.stderr)
        return 1
    finally:
        if not mine:
            dm.lock_release(lock, token)


if __name__ == "__main__":
    sys.exit(main())
