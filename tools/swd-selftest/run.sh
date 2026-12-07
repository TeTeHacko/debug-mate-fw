#!/usr/bin/env bash
# tools/swd-selftest/run.sh — end-to-end SWD/GDB check of the Debug Mate on an nRF52840 target.
#
# DESTRUCTIVE for the target: overwrites flash page 0 with a tiny blinky (green LED, P0.30).
# Back up the target first if you care about its firmware, e.g.:
#   openocd -f tools/openocd/debug-mate.cfg -f target/nordic/nrf52.cfg -c "adapter speed 4000" \
#     -c init -c "dump_image backup/target-flash.bin 0x0 0x100000" -c shutdown
# and restore with: -c "program backup/target-flash.bin 0x0 verify reset exit"
#
# Checks: GDB `load` (flash), reset halt, HW breakpoint, `next`, reading/writing variables, bt.
# Requires the PlatformIO ARM toolchain (~/.platformio/packages/toolchain-gccarmnoneeabi).
#   tools/swd-selftest/run.sh [MATE_SERIAL]
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FW_DIR="$(cd "$HERE/../.." && pwd)"
TC="${ARM_TOOLCHAIN:-${HOME}/.platformio/packages/toolchain-gccarmnoneeabi/bin}"
OCD_DIR=$(echo "${HOME}"/.espressif/tools/openocd-esp32/*/openocd-esp32)
WORK=$(mktemp -d)
trap 'kill "${ocd_pid:-0}" 2>/dev/null || true; rm -rf "$WORK"' EXIT

serial_args=()
[ -z "${1:-}" ] || serial_args=(-c "adapter serial $1")

"$TC/arm-none-eabi-gcc" -mcpu=cortex-m4 -mthumb -O0 -g3 -nostdlib -nostartfiles \
  -T "$HERE/link.ld" -o "$WORK/blinky.elf" "$HERE/blinky.c"

"$OCD_DIR/bin/openocd" -s "$OCD_DIR/share/openocd/scripts" -f "$FW_DIR/tools/openocd/debug-mate.cfg" \
  "${serial_args[@]}" -f target/nordic/nrf52.cfg -c "adapter speed 4000" >"$WORK/ocd.log" 2>&1 &
ocd_pid=$!
sleep 3

out=$(timeout 90 "$TC/arm-none-eabi-gdb" -q -batch -x "$HERE/test.gdb" "$WORK/blinky.elf" 2>&1)
echo "$out" | grep -E "HIT|AFTER-NEXT|#[01]"
if echo "$out" | grep -q "HIT3 loop_counter=1001"; then
  echo "OK: SWD/GDB self-test passed"
else
  echo "FAIL: see output above / $WORK/ocd.log" >&2
  exit 1
fi
