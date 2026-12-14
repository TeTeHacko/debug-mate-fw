#!/usr/bin/env bash
# tools/flash.sh — build + flash the XIAO Debug Mate without physical intervention.
#
#   tools/flash.sh                 # the only connected Mate (autodetect)
#   tools/flash.sh A1B2C3D4E5F6    # a specific unit by MAC / USB serial number
#   NO_BUILD=1 tools/flash.sh      # flash only, of the last build
#
# Procedure:
#  1. our FW is running (TinyUSB CDC "tth XIAO Debug Mate <MAC>") → 1200 bps touch
#     (open 1200 Bd + close) → FW reboots into ROM download mode;
#  2. ROM / older FW on USB-Serial-JTAG (…debug_unit_<MAC with colons>) → flash directly;
#  3. after writing, a watchdog reset (tools/romreset.py, armed with a delay, after the port is closed): a
#     hard reset via RTS on the S3 leaves the chip in download mode if it entered ROM via strapping.
# Ports only via /dev/serial/by-id/ with the MAC in the name — other ESP32-S3 and XIAO boards are often on the bench.
set -euo pipefail

FW_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BYID=/dev/serial/by-id

# shellcheck source=tools/idf-env.sh
. "$FW_DIR/tools/idf-env.sh"

serial="${1:-}"
if [ -z "$serial" ]; then
  mapfile -t found < <(find "$BYID" -maxdepth 1 -name 'usb-tth_XIAO_Debug_Mate*_*-if00' -printf '%f\n' 2>/dev/null |
    sed 's/^.*_\([0-9A-F]\{12\}\)-if00$/\1/')
  if [ "${#found[@]}" -ne 1 ]; then
    echo "ERROR: found ${#found[@]} Mate(s) running our FW (${found[*]:-}); specify the MAC: $0 <MAC without colons>" >&2
    exit 2
  fi
  serial="${found[0]}"
fi
serial="${serial^^}"
serial="${serial//:/}"
[[ "$serial" =~ ^[0-9A-F]{12}$ ]] || {
  echo "ERROR: '$serial' is not a MAC (12 hex)" >&2
  exit 2
}
# The Mate is held for the whole build + flash (dmctl lock): this session's lease (DMCTL_LOCK) or
# one taken for this run, kept alive while it runs; another session holding it = exit 75.
if [ -z "${DM_FLASH_UNDER_LEASE:-}" ]; then
  export DM_FLASH_UNDER_LEASE=1 # (an assignment before exec would not reach the new process)
  exec "$FW_DIR/tools/dmctl.py" --serial "$serial" lock run \
    --who "tools/flash.sh (${USER:-?})" -- "$0" "$serial"
fi
mac_colon=$(sed 's/../&:/g; s/:$//' <<<"$serial")
app_port=$(find "$BYID" -maxdepth 1 -name "usb-tth_XIAO_Debug_Mate*_${serial}-if00" -print -quit 2>/dev/null || true)
app_glob="usb-tth_XIAO_Debug_Mate*_${serial}-if00"
rom_port="$BYID/usb-Espressif_USB_JTAG_serial_debug_unit_${mac_colon}-if00"

[ -n "${NO_BUILD:-}" ] || "$FW_DIR/tools/build.sh"

if [ -n "$app_port" ] && [ -e "$app_port" ]; then
  echo "→ 1200 bps touch on $app_port"
  python3 -I -c 'import sys, serial; s = serial.Serial(sys.argv[1], 1200); s.dtr = True; s.close()' "$app_port" || true
fi

echo "→ waiting for the ROM bootloader $rom_port"
# up to 30 s: enumeration is sometimes slow
for _ in $(seq 1 150); do
  [ -e "$rom_port" ] && break
  sleep 0.2
done
[ -e "$rom_port" ] || {
  echo "ERROR: $rom_port did not appear. Fallback: hold BOOT and connect USB." >&2
  exit 3
}

cd "$FW_DIR/build"
python -m esptool --chip esp32s3 -p "$rom_port" --before default-reset --after no-reset \
  write-flash @flash_args
# The reset: armed in the stub, then the port closed (romreset.py), so the device leaves the bus
# with nothing in flight — esptool's --after watchdog-reset can wedge a USB 2.0 hub's port.
"$FW_DIR/tools/romreset.py" "$rom_port"
echo "→ done, waiting for our FW ($app_glob)"
# up to 30 s: enumeration is sometimes slow
for _ in $(seq 1 150); do
  p=$(find "$BYID" -maxdepth 1 -name "$app_glob" -print -quit 2>/dev/null || true)
  [ -n "$p" ] && {
    echo "OK: $p"
    exit 0
  }
  sleep 0.2
done
echo "WARN: $app_glob has not appeared yet" >&2
