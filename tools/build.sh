#!/usr/bin/env bash
# tools/build.sh — build the firmware under the pinned ESP-IDF version.
#
#   tools/build.sh                    # build (into build/)
#   tools/build.sh menuconfig         # any idf.py action is passed through
#   tools/build.sh -p /dev/serial/by-id/<…> flash monitor
#
# Sources the ESP-IDF version pinned in main/idf_component.yml (tools/idf-env.sh, override: IDF_EXPORT=…).
# `set-target esp32s3` (slow fullclean) only when build/ is not configured yet
# or sdkconfig.defaults* / IDF changed — otherwise a fast incremental build.
#
# Ports ALWAYS via /dev/serial/by-id/ (several ESP32-S3 boards are usually on the bench).
set -euo pipefail

FW_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_DIR="build"

# shellcheck source=tools/idf-env.sh
. "$FW_DIR/tools/idf-env.sh"

for a in "$@"; do
  case "$a" in
    /dev/ttyACM* | /dev/ttyUSB*)
      echo "ERROR: port '${a}' — use /dev/serial/by-id/… (raw tty gets renumbered)." >&2
      exit 2
      ;;
  esac
done

cd "$FW_DIR"

STAMP="${IDF_PATH:-?} $(cat sdkconfig.defaults sdkconfig.defaults.esp32s3 partitions.csv | sha256sum | cut -c1-16)"
SENTINEL="${BUILD_DIR}/.dm_build_stamp"

ACTIONS=("$@")
[ ${#ACTIONS[@]} -gt 0 ] || ACTIONS=(build)

if [ ! -f "${BUILD_DIR}/sdkconfig" ] || [ "$(cat "$SENTINEL" 2>/dev/null || true)" != "$STAMP" ]; then
  echo "→ (re)configuring build dir (set-target esp32s3)…"
  rm -f "${BUILD_DIR}/sdkconfig"
  idf.py -B "$BUILD_DIR" -DSDKCONFIG="${BUILD_DIR}/sdkconfig" set-target esp32s3 "${ACTIONS[@]}"
  echo "$STAMP" >"$SENTINEL"
else
  idf.py -B "$BUILD_DIR" -DSDKCONFIG="${BUILD_DIR}/sdkconfig" "${ACTIONS[@]}"
fi
