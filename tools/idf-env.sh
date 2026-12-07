# shellcheck shell=bash
# tools/idf-env.sh — source the ESP-IDF version pinned in main/idf_component.yml (sourced by
# build.sh and flash.sh; needs FW_DIR).
#
# The exact pin is bumped by Renovate. Local installs follow the espressif/idf image tags used by CI:
# ~/.espressif/v<x.y> for x.y.0, ~/.espressif/v<x.y.z> for patch releases. An already active ESP-IDF
# of another version is replaced (its export.sh deactivates the old environment); IDF_EXPORT=… overrides.

IDF_PIN_FULL=$(sed -n '/^  idf:/,/version:/s/.*version: *"[~^=>]*\([0-9]*\.[0-9]*\.[0-9]*\).*/\1/p' "$FW_DIR/main/idf_component.yml")
IDF_PIN="${IDF_PIN_FULL%.0}"
IDF_EXPORT="${IDF_EXPORT:-${HOME}/.espressif/v${IDF_PIN}/esp-idf/export.sh}"

# Version of an already active ESP-IDF (e.g. the espressif/idf CI image with IDF in /opt/esp/idf).
idf_active_version() {
  [ -n "${IDF_PATH:-}" ] && [ -f "$IDF_PATH/tools/cmake/version.cmake" ] || return 0
  sed -n 's/^set(IDF_VERSION_\(MAJOR\|MINOR\|PATCH\) \([0-9]*\))/\2/p' "$IDF_PATH/tools/cmake/version.cmake" | paste -sd.
}

if command -v idf.py >/dev/null 2>&1 && [ "$(idf_active_version)" = "$IDF_PIN_FULL" ]; then
  : # the active ESP-IDF is exactly the pinned version
elif [ "${IDF_PATH:-}" != "$(dirname "$IDF_EXPORT")" ] || ! command -v idf.py >/dev/null 2>&1; then
  if [ ! -f "$IDF_EXPORT" ]; then
    echo "ERROR: ${IDF_EXPORT} does not exist — install ESP-IDF v${IDF_PIN} (pinned in" \
      "main/idf_component.yml, see AGENTS.md) or set IDF_EXPORT=…." >&2
    exit 3
  fi
  echo "→ sourcing ESP-IDF v${IDF_PIN}: ${IDF_EXPORT}"
  # shellcheck disable=SC1090
  . "$IDF_EXPORT" >/dev/null
fi
