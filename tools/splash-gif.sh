#!/usr/bin/env bash
# tools/splash-gif.sh — the animated boot splash from its frames: splash.gif of each release (the
# release workflow), which the README shows as releases/latest/download/splash.gif.
#
#   tools/splash-gif.sh FRAMES_DIR OUT.gif
#
# FRAMES_DIR holds the splash at the display's 296×240: f000.png … (the trace drawing itself, one
# frame per 30 ms as on the Mate) and hold.png (the finished splash, held 1.5 s). They are rendered
# on the host by the Rust port's UI code, which draws the splash as the firmware does (branch `rust`,
# crates/dm-ui/examples/splash_frames.rs):
#
#   tools/rust.sh cargo run --locked -q -p dm-ui --example splash_frames -- FRAMES_DIR vX.Y.Z
#
# The GIF is the display at 2× (592×480, nearest neighbour), like `dmctl screenshot`. Colours stay
# exact: the frames' own palette (they have fewer than 256 colours together) without dithering, and
# -layers OptimizeFrame (crops frames only). -layers Optimize would add transparency, re-quantize
# the palette and turn the black background into #000408, unlike the other screenshots.
# ImageMagick 7 (`magick`) or 6 (`convert`, `compare`: the release workflow's Ubuntu). Checks every
# frame of the result against its source.
set -euo pipefail

FRAMES="${1:?usage: $0 FRAMES_DIR OUT.gif}"
OUT="${2:?usage: $0 FRAMES_DIR OUT.gif}"

shopt -s nullglob
frames=("$FRAMES"/f[0-9][0-9][0-9].png)
[ "${#frames[@]}" -gt 0 ] && [ -f "$FRAMES/hold.png" ] || {
  echo "ERROR: $FRAMES needs f000.png … and hold.png" >&2
  exit 1
}

if command -v magick >/dev/null; then
  im=(magick)
  compare=(magick compare)
else
  im=(convert)
  compare=(compare)
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

"${im[@]}" "${frames[@]}" "$FRAMES/hold.png" -append -unique-colors "$tmp/palette.png"
colors=$("${im[@]}" "$tmp/palette.png" -format '%w' info:)
[ "$colors" -le 256 ] || {
  echo "ERROR: the frames have $colors colours, a GIF palette holds 256" >&2
  exit 1
}

"${im[@]}" -delay 3 -loop 0 "${frames[@]}" -delay 150 "$FRAMES/hold.png" -filter point -resize 200% \
  -dither None -remap "$tmp/palette.png" -layers OptimizeFrame "$OUT"

# every frame of the GIF equals its source at 2×
"${im[@]}" "$OUT" -coalesce "$tmp/out-%03d.png"
i=0
for src in "${frames[@]}" "$FRAMES/hold.png"; do
  "${im[@]}" "$src" -filter point -resize 200% "$tmp/src.png"
  ae=$("${compare[@]}" -metric AE "$(printf '%s/out-%03d.png' "$tmp" "$i")" "$tmp/src.png" null: 2>&1 || true)
  [ "${ae%% *}" = 0 ] || {
    echo "ERROR: frame $i differs from $src ($ae pixels)" >&2
    exit 1
  }
  i=$((i + 1))
done
echo "OK: $OUT ($i frames, $colors colours, $(stat -c %s "$OUT") bytes)"
