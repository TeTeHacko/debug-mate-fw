#!/usr/bin/env bash
# tools/xiao-console/run.sh — the XIAO nRF52840 test console: build it, install it over the Mate's SWD.
#
#   TARGET_DEVICEID="<word0> <word1>" tools/xiao-console/run.sh             # build + install over SWD
#   TARGET_DEVICEID="<word0> <word1>" tools/xiao-console/run.sh --release [TAG]  # a release's console
#   TARGET_DEVICEID="<word0> <word1>" tools/xiao-console/run.sh --restore F  # put a backup image back
#   tools/xiao-console/run.sh --build DIR                                     # only build: .elf .hex .uf2
#
# The console is an ordinary application at 0x27000 (after the MBR + S140 SoftDevice): the UF2
# bootloader stays and starts it, so it can also be installed without the Mate — double-tap RESET
# and copy xiao-console-<version>.uf2 (a release asset) to the XIAO-SENSE drive. It identifies
# itself as "FW-ID: xiao-console <version>" (banner, and in flash for the Mate's SWD probe).
#
# Over SWD it needs the MBR + bootloader on the board (a XIAO as shipped, or after any Arduino /
# MeshCore firmware); it writes the application and marks it valid in the bootloader settings page
# (bank 0 valid, CRC 0 = not checked). DESTRUCTIVE for the firmware there: back the target up
# first, e.g. openocd … -c init -c "dump_image backup/target-flash.bin 0x0 0x100000" -c shutdown
# As a guard against flashing the wrong board it only proceeds when the target's FICR DEVICEID
# (as OpenOCD prints `mdw 0x10000060 2`) equals TARGET_DEVICEID; run without it to see the id.
# Afterwards: tools/dmctl.py target xiao && tools/dmctl.py baud 115200 && tools/dmctl.py send help
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FW_DIR="$(cd "$HERE/../.." && pwd)"
TC="${ARM_TOOLCHAIN:-${HOME}/.platformio/packages/toolchain-gccarmnoneeabi/bin}"
VERSION="${CONSOLE_VERSION:-$(git -C "$FW_DIR" describe --tags --always --dirty 2>/dev/null || echo dev)}"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

build() { # → $1/xiao-console-$VERSION.{elf,hex,uf2}
  local out="$1" name="xiao-console-$VERSION"
  mkdir -p "$out"
  "$TC/arm-none-eabi-gcc" -mcpu=cortex-m4 -mthumb -Os -nostdlib -nostartfiles -Wall -Wextra \
    -DCONSOLE_VERSION="\"$VERSION\"" -T "$HERE/link.ld" -o "$out/$name.elf" "$HERE/console.c"
  "$TC/arm-none-eabi-objcopy" -O ihex "$out/$name.elf" "$out/$name.hex"
  "$TC/arm-none-eabi-objcopy" -O binary "$out/$name.elf" "$WORK/app.bin"
  # UF2 for the Adafruit bootloader: 256-byte blocks from 0x27000, family nRF52840 (0xADA52840).
  python3 -I - "$WORK/app.bin" "$out/$name.uf2" <<'PY'
import struct, sys
data = open(sys.argv[1], "rb").read()
blocks = [data[i:i + 256] for i in range(0, len(data), 256)]
with open(sys.argv[2], "wb") as f:
    for n, b in enumerate(blocks):
        f.write(struct.pack("<8I", 0x0A324655, 0x9E5D5157, 0x2000, 0x27000 + 256 * n, 256, n, len(blocks),
                            0xADA52840) + b.ljust(476, b"\0") + struct.pack("<I", 0x0AB16F30))
PY
  echo "$out/$name"
}

# The console of a published release (default the latest): its .hex, checked against SHA256SUMS.
fetch_release() { # → $WORK/xiao-console-<tag>.hex
  python3 -I - "${1:-}" "$WORK" <<'PY'
import hashlib, json, sys, urllib.request
tag, work = sys.argv[1], sys.argv[2]
api = "https://api.github.com/repos/TeTeHacko/debug-mate-fw/releases/"
get = lambda u: urllib.request.urlopen(urllib.request.Request(u, headers={"User-Agent": "run.sh"}), timeout=60).read()
rel = json.loads(get(api + (f"tags/{tag}" if tag else "latest")))
tag = rel["tag_name"]
assets = {a["name"]: a["browser_download_url"] for a in rel["assets"]}
name = f"xiao-console-{tag}.hex"
if name not in assets:
    sys.exit(f"ERROR: release {tag} has no {name}")
data = get(assets[name])
sums = dict(l.split()[::-1] for l in get(assets["SHA256SUMS"]).decode().splitlines() if l.strip())
if sums.get(name) != hashlib.sha256(data).hexdigest():
    sys.exit(f"ERROR: {name} does not match the release's SHA256SUMS")
open(f"{work}/{name}", "wb").write(data)
print(f"{work}/{name}")
PY
}

# The application's size in an Intel HEX file (for the bootloader settings page).
hex_size() {
  python3 -I - "$1" <<'PY'
import sys
base = end = 0
for line in open(sys.argv[1]):
    n, addr, kind = int(line[1:3], 16), int(line[3:7], 16), int(line[7:9], 16)
    if kind in (2, 4):  # extended segment / linear address
        base = int(line[9:13], 16) << (4 if kind == 2 else 16)
    elif kind == 0:
        end = max(end, base + addr + n)
print(end - 0x27000)
PY
}

if [ "${1:-}" = "--build" ]; then
  build "${2:?usage: run.sh --build DIR}"
  exit 0
fi

# The Mate is held for the whole run (dmctl lock): this session's lease (DMCTL_LOCK) or one taken for
# this run, kept alive while it runs; another session holding it = exit 75.
if [ -z "${DM_CONSOLE_UNDER_LEASE:-}" ]; then
  export DM_CONSOLE_UNDER_LEASE=1 # (an assignment before exec would not reach the new process)
  exec "$FW_DIR/tools/dmctl.py" lock run \
    --who "tools/xiao-console/run.sh (${USER:-?})" -- "$0" "$@"
fi

ocd_dirs=("${HOME}"/.espressif/tools/openocd-esp32/*/openocd-esp32)
OCD_DIR="${ocd_dirs[-1]}" # newest
OCD=("$OCD_DIR/bin/openocd" -s "$OCD_DIR/share/openocd/scripts" -f "$FW_DIR/tools/openocd/debug-mate.cfg"
  -f target/nordic/nrf52.cfg -c "adapter speed 4000")

# OpenOCD leaves the nRF52 debug interface powered after it exits: the core then never really
# sleeps (about +1 mA, System OFF only emulated). Clear CDBGPWRUPREQ / CSYSPWRUPREQ in the DP.
debug_off() {
  "${OCD[@]}" -c init -c "nrf52.dap dpreg 4 0" -c shutdown >/dev/null 2>&1 || true
}
# from the first OpenOCD call on, every exit (an error too) powers the debug domain down again
trap 'debug_off; rm -rf "$WORK"' EXIT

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
  echo "OK: $image restored"
  exit 0
fi

# The MBR (its stack pointer at 0x0) and the bootloader address in the UICR must be there.
words=$("${OCD[@]}" -c init -c "mdw 0x0 1" -c "mdw 0x10001014 1" -c shutdown 2>&1 | sed -n 's/^0x[0-9a-f]*: *//p' | xargs)
if [ "$words" != "20000400 000f4000" ]; then
  echo "ERROR: no MBR + bootloader on the target (0x0 / UICR.BOOTLOADERADDR: $words): restore a backup" >&2
  echo "       or install a bootloader first; the console runs as the application the bootloader starts" >&2
  exit 1
fi
if [ "${1:-}" = "--release" ]; then
  image=$(fetch_release "${2:-}")
  size=$(hex_size "$image")
else
  image="$(build "$WORK/out").elf"
  size=$(stat -c %s "$WORK/app.bin")
fi
# Bootloader settings (SDK11 bootloader_settings_t): bank_0 = 0x0001 valid, bank_0_crc = 0 (not
# checked), bank_1 = 0x00FE erased, bank_0_size; the rest of the page erased.
python3 -I - "$size" "$WORK/settings.bin" <<'PY'
import struct, sys
page = struct.pack("<HHHxxI", 0x0001, 0x0000, 0x00FE, int(sys.argv[1])) + bytes(16)
open(sys.argv[2], "wb").write(page.ljust(4096, b"\xff"))
PY
"${OCD[@]}" -c init -c "reset halt" -c "flash write_image erase $image" -c "verify_image $image" \
  -c "flash write_image erase $WORK/settings.bin 0xFF000" -c "verify_image $WORK/settings.bin 0xFF000" \
  -c "reset run" -c shutdown
echo "OK: $(basename "${image%.*}") installed (115200 Bd on the XIAO target pins)"
