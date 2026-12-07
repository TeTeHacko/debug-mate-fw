#!/usr/bin/env bash
# tools/display-sender/run.sh [PORT] — build the display-sender (main/sender.c) with the pinned ESP-IDF
# and flash it to a XIAO ESP32-S3 over its own USB. PORT: its /dev/serial/by-id/ path; without it the
# one Espressif USB-Serial-JTAG port there (refused when there are several — a Mate in its ROM
# bootloader is one too). Overwrites the XIAO's firmware: back it up first if it matters
# (esptool read-flash 0 ALL).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
FW_DIR=$(cd "$HERE/../.." && pwd)
port=${1:-}
if [ -z "$port" ]; then
  mapfile -t ports < <(ls /dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_*-if00 2>/dev/null || true)
  if [ "${#ports[@]}" -ne 1 ]; then
    echo "ERROR: ${#ports[@]} Espressif USB-Serial-JTAG ports in /dev/serial/by-id: name the XIAO's" >&2
    exit 2
  fi
  port=${ports[0]}
fi
case "$port" in /dev/serial/by-id/*) ;; *)
  echo "ERROR: use the /dev/serial/by-id/ path, not $port" >&2
  exit 2
  ;;
esac
# shellcheck source=tools/idf-env.sh
. "$FW_DIR/tools/idf-env.sh"
cd "$HERE"
idf.py -B "$HERE/build" build
# esptool itself: --after watchdog-reset (a hard reset leaves an S3 that came via BOOT in download mode)
(cd "$HERE/build" && python -m esptool --chip esp32s3 -p "$port" --after watchdog-reset write-flash @flash_args)
echo "flashed: $port — dmctl display --port $port"
