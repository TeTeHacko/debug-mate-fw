#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyusb==1.3.1"]
# ///
"""rxdiag — the Rust firmware's DIAG reply decoded: UART RX loss counters, the display decoder's and the CDC pipe's.

    tools/rxdiag.py              # every word once
    tools/rxdiag.py --watch 1    # per-second deltas (the max / state words stay absolute)
    tools/rxdiag.py --serial A1B2C3D4E5F6

Words: crates/dm-fw/src/usb.rs (`req::DIAG`). An older reply (with the overflow snapshot / histograms) or a shorter one prints what it has.
"""

from __future__ import annotations

import argparse
import importlib.util
import struct
import time
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "dmctl", Path(__file__).with_name("dmctl.py")
)
assert spec and spec.loader
dmctl = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dmctl)

BASE = (
    "reset reason", "RX DMA restarts", "RX task turns", "CDC bytes dropped", "CDC write errors",
    "RX stalls", "stall UART STATUS", "stall UART INT_RAW", "stall GDMA IN_STATE",
    "stall GDMA INFIFO_STATUS", "UI state",
)  # fmt: skip
MAGIC = 0x5258_4431  # "RXD1", precedes the loss counters
LOSS = (
    "UART RXFIFO overflows", "UART framing errors", "UART parity errors", "UART glitches",
    "max RX turn us", "max feed us", "bytes fed", "packets decoded", "decoder errors",
    "screen bad", "screen lost", "frames shown", "CDC close drops",
)  # fmt: skip
OVF_MAGIC = 0x3146_564F  # "OVF1": only in older builds: the RX path's snapshot at an RX FIFO overflow
OVF = (
    "ovf flags seen", "ovf at us", "ovf UART STATUS", "ovf IN_STATE", "ovf IN_DSCR", "ovf IN_DSCR_BF0",
    "ovf IN_DSCR_BF1", "ovf INFIFO_STATUS", "ovf IN_INT_RAW", "ovf UHCI STATE0", "ovf UHCI STATE1",
    "ovf ring avail", "ovf cur desc flags", "ovf cur desc next", "ovf next desc flags",
)  # fmt: skip
CDC_MAGIC = 0x3143_4443  # "CDC1": the CDC task's transfer statistics (last block)
CDC = (
    "CDC transfers",
    "CDC bytes sent",
    "CDC max write us",
    "CDC gather timeouts",
    "CDC gather full",
)
HST_MAGIC = (
    0x3154_5348  # "HST1": pipe-full drop events and the largest pipe fill (last block)
)
HST = ("CDC drop events", "CDC max pipe fill")
EPD_MAGIC = 0x3144_5045  # "EPD1": the USB driver's EP0 DMA events (last block)
EPD = (
    "EP0 OUT set up again while enabled",
    "EP0 SETUP pointer outside",
    "EP0 SETUP-done, no SETUP",
)
# Older builds: histograms and the last drop's time / fill first (16 words, no OVF1 block in new ones).
BUCKETS = ("<2ms", "2-5ms", "5-20ms", "20-100ms", "100-500ms", ">500ms")
HST_OLD = (
    *(f"CDC write {b}" for b in BUCKETS), *(f"CDC gap {b}" for b in BUCKETS),
    "CDC drop events", "CDC last drop ms", "CDC last drop fill", "CDC max pipe fill",
)  # fmt: skip
# Shown as they are in --watch (not as a difference).
ABSOLUTE = {"reset reason", "UI state", "max RX turn us", "max feed us"} | {
    n for n in BASE if n.startswith(("stall UART", "stall GDMA"))
}
ABSOLUTE |= (
    set(OVF)
    | set(EPD)
    | {
        "CDC max write us",
        "CDC last drop ms",
        "CDC last drop fill",
        "CDC max pipe fill",
    }
)


def read(dev) -> dict[str, int]:
    raw = bytes(dev.ctrl_transfer(dmctl.REQ_IN, dmctl.DIAG, 0, 0, 1024))
    words = struct.unpack_from(f"<{len(raw) // 4}I", raw)
    out = dict(zip(BASE, words))
    if MAGIC in words[11:]:
        i = words.index(MAGIC, 11)
        out.update(zip(LOSS, words[i + 1 :]))
    if OVF_MAGIC in words[11:]:
        out.update(zip(OVF, words[words.index(OVF_MAGIC, 11) + 1 :]))
    if CDC_MAGIC in words[11:]:
        out.update(zip(CDC, words[words.index(CDC_MAGIC, 11) + 1 :]))
    if HST_MAGIC in words[11:]:
        rest = words[words.index(HST_MAGIC, 11) + 1 :]
        if EPD_MAGIC in rest:
            rest = rest[: rest.index(EPD_MAGIC)]
        out.update(zip(HST_OLD if len(rest) >= len(HST_OLD) else HST, rest))
    if EPD_MAGIC in words[11:]:
        out.update(zip(EPD, words[words.index(EPD_MAGIC, 11) + 1 :]))
    return out


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--serial")
    ap.add_argument(
        "--watch", type=float, metavar="S", help="print deltas every S seconds"
    )
    a = ap.parse_args()
    dev = dmctl.find(a.serial)
    cur = read(dev)
    if not a.watch:
        for k, v in cur.items():
            print(f"{k:28} {v:10} 0x{v:08x}")
        return
    while True:
        time.sleep(a.watch)
        new = read(dev)
        print(
            "  ".join(
                f"{k}={new[k] if k in ABSOLUTE else new[k] - cur.get(k, 0)}"
                for k in new
                if k not in ABSOLUTE
                or k.startswith(("max", "CDC max", "CDC last"))
                or k == "ovf flags seen"
            )
        )
        cur = new


if __name__ == "__main__":
    main()
