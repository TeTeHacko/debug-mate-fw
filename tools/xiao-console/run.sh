#!/usr/bin/env bash
# tools/xiao-console/run.sh — build the XIAO nRF52840 test console and flash it over the Mate's SWD.
#
#   TARGET_DEVICEID="<word0> <word1>" tools/xiao-console/run.sh             # flash the console
#   TARGET_DEVICEID="<word0> <word1>" tools/xiao-console/run.sh --restore F  # put a backup image back
#
# DESTRUCTIVE: it overwrites the target's firmware. Back the target up first, e.g.
#   openocd … -c init -c "dump_image backup/target-flash.bin 0x0 0x100000" -c shutdown
# As a guard against flashing the wrong board it only proceeds when the target's FICR DEVICEID
# (as OpenOCD prints `mdw 0x10000060 2`) equals TARGET_DEVICEID; run without it to see the id.
# Afterwards: tools/dmctl.py target xiao && tools/dmctl.py baud 115200 && tools/dmctl.py send help
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FW_DIR="$(cd "$HERE/../.." && pwd)"
TC="${ARM_TOOLCHAIN:-${HOME}/.platformio/packages/toolchain-gccarmnoneeabi/bin}"
ocd_dirs=("${HOME}"/.espressif/tools/openocd-esp32/*/openocd-esp32)
OCD_DIR="${ocd_dirs[-1]}" # newest
OCD=("$OCD_DIR/bin/openocd" -s "$OCD_DIR/share/openocd/scripts" -f "$FW_DIR/tools/openocd/debug-mate.cfg"
  -f target/nordic/nrf52.cfg -c "adapter speed 4000")
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# OpenOCD leaves the nRF52 debug interface powered after it exits: the core then never really
# sleeps (about +1 mA, System OFF only emulated). Clear CDBGPWRUPREQ / CSYSPWRUPREQ in the DP.
debug_off() {
  "${OCD[@]}" -c init -c "nrf52.dap dpreg 4 0" -c shutdown >/dev/null 2>&1
}

id=$("${OCD[@]}" -c init -c "mdw 0x10000060 2" -c shutdown 2>&1 | sed -n 's/^0x10000060: *//p' | xargs)
if [ -z "$id" ]; then
  echo "ERROR: no nRF52 target found over SWD" >&2
  exit 1
fi
if [ "${TARGET_DEVICEID:-}" != "$id" ]; then
  echo "ERROR: target FICR DEVICEID is '${id}'; set TARGET_DEVICEID=\"${id}\" to confirm this board" >&2
  echo "       (its firmware will be overwritten — back it up first)" >&2
  exit 1
fi

if [ "${1:-}" = "--restore" ]; then
  image="${2:?usage: run.sh --restore <flash image .bin>}"
  "${OCD[@]}" -c "program $image 0x0 verify reset exit"
  debug_off
  echo "OK: $image restored"
  exit 0
fi

"$TC/arm-none-eabi-gcc" -mcpu=cortex-m4 -mthumb -Os -nostdlib -nostartfiles \
  -T "$FW_DIR/tools/uart-src/link.ld" -o "$WORK/console.elf" "$HERE/console.c"
"${OCD[@]}" -c "program $WORK/console.elf verify reset exit"
debug_off
echo "OK: test console flashed (115200 Bd on the XIAO target pins)"
