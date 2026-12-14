#!/usr/bin/env -S uv run --quiet --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["esptool==5.7.0"]
# ///
"""romreset — the Mate out of its ROM (or esptool's stub) with a watchdog reset the host is ready for.

    tools/romreset.py /dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_<MAC>-if00

esptool's own `--after watchdog-reset` fires the RTC watchdog ~15 ms after arming it, while the
port is still open: the USB-Serial-JTAG vanishes with the host's bulk / interrupt polling (and the
close's SET_CONTROL_LINE_STATE) in flight. Behind a USB 2.0 hub those are split transactions in the
hub's transaction translator, and a device that disappears under them sometimes wedges the hub's
port until the whole hub is replugged (-71 / -110, "device not accepting address").

Here the watchdog is armed with DELAY_S to go, the port is closed at once and the reset comes while
the host has nothing outstanding: like an unplug. Works against the ROM and against a running stub
(after `esptool … --after no-reset write-flash`).
"""

import sys
import time
from pathlib import Path

from esptool.cmds import detect_chip

# ESP32-S3 RTC_CNTL (as esptool's ESP32S3ROM).
RTCCNTL_BASE = 0x60008000
WDTCONFIG0 = RTCCNTL_BASE + 0x0098
WDTCONFIG1 = RTCCNTL_BASE + 0x009C
WDTWPROTECT = RTCCNTL_BASE + 0x00B0
WDT_WKEY = 0x50D83AA1
# RC_SLOW, the RTC watchdog's clock under the ROM (esptool's 2000 ticks = ~15 ms)
SLOW_CLK_HZ = 136_000
DELAY_S = 1.0
# Enabled, stage 0 = system reset incl. RTC (esptool's value), flash boot mode off, reset length.
WDT_ENABLE = (1 << 31) | (5 << 28) | (1 << 8) | 2


def wdt_writes(delay_s: float = DELAY_S) -> list[tuple[int, int]]:
    """The register writes that arm the RTC watchdog to reset the chip delay_s from now."""
    return [
        (WDTWPROTECT, WDT_WKEY),
        (WDTCONFIG1, int(delay_s * SLOW_CLK_HZ)),
        (WDTCONFIG0, WDT_ENABLE),
        (WDTWPROTECT, 0),
    ]


def rom_reset(port: str, delay_s: float = DELAY_S) -> None:
    esp = detect_chip(port, connect_mode="no-reset")
    try:
        for addr, value in wdt_writes(delay_s):
            esp.write_reg(addr, value)
    finally:
        esp._port.close()
    # Returns once the reset has happened: the port is gone (seen ~2 s after arming 1 s: the slow
    # clock runs below its nominal rate).
    deadline = time.monotonic() + 5 * delay_s + 2
    while Path(port).exists() and time.monotonic() < deadline:
        time.sleep(0.05)


def main() -> int:
    if len(sys.argv) != 2 or not sys.argv[1].startswith("/dev/serial/by-id/"):
        print(__doc__, file=sys.stderr)
        print("ERROR: give the ROM's port from /dev/serial/by-id/", file=sys.stderr)
        return 2
    rom_reset(sys.argv[1])
    print("watchdog reset (armed, port closed first)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
