#!/usr/bin/env bash
# tools/xiao-console/run.sh — the XIAO nRF52840 test console: build it, install it over the Mate's SWD.
#
#   TARGET_DEVICEID="<word0> <word1>" tools/xiao-console/run.sh             # build + install over SWD
#   TARGET_DEVICEID="<word0> <word1>" tools/xiao-console/run.sh --release [TAG]  # a release's console
#   TARGET_DEVICEID="<word0> <word1>" tools/xiao-console/run.sh --hex F     # a console built elsewhere (.hex)
#   TARGET_DEVICEID="<word0> <word1>" tools/xiao-console/run.sh --backup P   # P-{flash,uicr,ficr,qspi}.bin
#   TARGET_DEVICEID="<word0> <word1>" tools/xiao-console/run.sh --restore F  # put a backup image back
#   tools/xiao-console/run.sh --build DIR                                     # only build: .elf .hex .uf2
#   CONSOLE_IMPL=rust …                        # the Rust port instead (tools/xiao-console-rs, FW-ID xiao-console-rs)
#
# The console is an ordinary application at 0x27000 (after the MBR + S140 SoftDevice): the UF2
# bootloader stays and starts it, so it can also be installed without the Mate — double-tap RESET
# and copy xiao-console-<version>.uf2 (a release asset) to the UF2 drive (XIAO-SENSE or XIAO-BOOT). It identifies
# itself as "FW-ID: xiao-console <version>" (banner, and in flash for the Mate's SWD probe).
#
# Over SWD it needs the MBR + bootloader on the board (a XIAO as shipped, or after any Arduino /
# MeshCore firmware); it writes the application and marks it valid in the bootloader settings page
# (bank 0 valid, CRC 0 = not checked). DESTRUCTIVE for the firmware there: back the target up
# first with --backup backup/<name>-nrf52840: the internal flash (1 MB), the UICR and the XIAO's 2 MB
# QSPI flash (it may hold the owner's data: a filesystem, settings), each read twice and compared,
# with a .sha256; it never overwrites a file. Reading the QSPI flash configures the target's QSPI
# peripheral (registers only, the CPU halted) and resets the target afterwards.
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

build() { # → $1/xiao-console[-rs]-$VERSION.{elf,hex,uf2}
  local out="$1" name="xiao-console-$VERSION"
  mkdir -p "$out"
  if [ "${CONSOLE_IMPL:-c}" = rust ]; then
    # the Rust port (tools/xiao-console-rs), built under tools/rust.sh's pinned toolchain
    name="xiao-console-rs-$VERSION"
    "$FW_DIR/tools/rust.sh" bash -c "cd tools/xiao-console-rs && CONSOLE_VERSION='$VERSION' \
      cargo build --offline --locked --release --target thumbv7em-none-eabi \
      -Zbuild-std=core,panic_abort" >&2
    cp "$FW_DIR/tools/xiao-console-rs/target/thumbv7em-none-eabi/release/xiao-console-rs" "$out/$name.elf"
  else
    "$TC/arm-none-eabi-gcc" -mcpu=cortex-m4 -mthumb -Os -nostdlib -nostartfiles -Wall -Wextra \
      -DCONSOLE_VERSION="\"$VERSION\"" -T "$HERE/link.ld" -o "$out/$name.elf" "$HERE/console.c"
  fi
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
fetch_release() { # → $WORK/xiao-console[-rs]-<tag>.hex
  python3 -I - "${1:-}" "$WORK" <<'PY'
import hashlib, json, re, sys, urllib.request
tag, work = sys.argv[1], sys.argv[2]
# the public repo (the primary), then its GitHub mirror
apis = ("https://git.rfa.cz/api/v1/repos/tth-pub/debug-mate-fw/releases/",
        "https://api.github.com/repos/TeTeHacko/debug-mate-fw/releases/")
get = lambda u: urllib.request.urlopen(urllib.request.Request(u, headers={"User-Agent": "run.sh"}), timeout=60).read()
for api in apis:
    try:
        rel = json.loads(get(api + (f"tags/{tag}" if tag else "latest")))
        break
    except (OSError, ValueError) as e:
        err = e
else:
    sys.exit(f"ERROR: no release {tag or 'latest'}: {err}")
tag = rel["tag_name"]
assets = {a["name"]: a["browser_download_url"] for a in rel["assets"]}
prefix = "xiao-console-rs" if re.fullmatch(r"v\d+\.\d+\.\d+-rust\.\d+", tag) else "xiao-console"
name = f"{prefix}-{tag}.hex"
if name not in assets or "SHA256SUMS" not in assets:
    sys.exit(f"ERROR: release {tag} needs {name} and SHA256SUMS")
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

# The XIAO nRF52840's QSPI flash (P25Q16H, 2 MB) on SCK P0.21, CSN P0.25, IO0..3 P0.20 P0.24 P0.22
# P0.23 (Seeed's variant.h): the QSPI peripheral at 0x40029000, then the flash is memory-mapped at
# 0x12000000. 0xAB releases it from deep power-down (a firmware may have put it there).
QSPI_ON=(-c "reset halt" -c "mww 0x40029500 0"
  -c "mww 0x40029524 21" -c "mww 0x40029528 25" -c "mww 0x40029530 20" -c "mww 0x40029534 24"
  -c "mww 0x40029538 22" -c "mww 0x4002953C 23" -c "mww 0x40029540 0" -c "mww 0x40029544 0"
  -c "mww 0x40029600 0x10000000" -c "mww 0x40029500 1" -c "mww 0x40029100 0" -c "mww 0x40029000 1"
  -c "sleep 20" -c "mww 0x40029100 0" -c "mww 0x40029634 0x31AB" -c "sleep 20")

# One read of everything into $1-flash.bin, $1-uicr.bin, $1-ficr.bin (the chip's identity and
# factory data: never changes, a record of which board it is), $1-qspi.bin.
backup_read() {
  "${OCD[@]}" -c init -c "reset halt" \
    -c "dump_image $1-flash.bin 0x0 0x100000" -c "dump_image $1-uicr.bin 0x10001000 0x400" \
    -c "dump_image $1-ficr.bin 0x10000000 0x400" \
    "${QSPI_ON[@]}" -c "dump_image $1-qspi.bin 0x12000000 0x200000" \
    -c "mww 0x40029500 0" -c "reset run" -c shutdown >/dev/null 2>&1
}

backup() {
  local prefix=$1 part
  for part in flash uicr ficr qspi; do
    if [ -e "$prefix-$part.bin" ]; then
      echo "ERROR: $prefix-$part.bin exists: not overwriting a backup" >&2
      exit 1
    fi
  done
  mkdir -p "$(dirname "$prefix")"
  backup_read "$WORK/a"
  backup_read "$WORK/b" # twice: a read that differs is no backup
  for part in flash uicr ficr qspi; do
    if ! cmp -s "$WORK/a-$part.bin" "$WORK/b-$part.bin"; then
      echo "ERROR: two reads of the $part differ: no backup written" >&2
      exit 1
    fi
  done
  if [ "$(tr -d '\377' <"$WORK/a-qspi.bin" | head -c1 | wc -c)" = 0 ]; then
    echo "note: the QSPI flash reads all 0xFF (empty, or not answering)" >&2
  fi
  for part in flash uicr ficr qspi; do
    cp "$WORK/a-$part.bin" "$prefix-$part.bin"
    chmod 444 "$prefix-$part.bin"
  done
  (cd "$(dirname "$prefix")" && sha256sum "$(basename "$prefix")"-{flash,uicr,ficr,qspi}.bin) >"$prefix.sha256"
  echo "OK: $prefix-{flash,uicr,ficr,qspi}.bin ($prefix.sha256), each read twice"
}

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

if [ "${1:-}" = "--backup" ]; then
  backup "${2:?usage: run.sh --backup <path prefix, e.g. backup/x5-nrf52840>}"
  exit 0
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
elif [ "${1:-}" = "--hex" ]; then
  image="${2:?usage: run.sh --hex <xiao-console-*.hex>}"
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
