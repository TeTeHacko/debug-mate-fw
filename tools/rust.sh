#!/usr/bin/env bash
# tools/rust.sh — the Rust port under the pinned Xtensa toolchain, in a container.
#
#   tools/rust.sh                     # = check: fmt --check, clippy -D warnings, host tests, ESP32-S3 builds
#                                     #   (dm-core, the dm-fw firmware → target/dm-fw.bin app image), and the
#                                     #   XIAO test console's Rust port (tools/xiao-console-rs, nRF52840)
#   tools/rust.sh cargo test -p dm-core
#   tools/rust.sh --archive check     # CI: the tree goes in as `git archive HEAD` (nothing mounted)
#
# The same image runs locally (podman, else docker) and in CI, so both use one toolchain: the `esp`
# Rust fork (Xtensa) from espressif/idf-rust. `no_std` targets build `core` from rust-src
# (-Zbuild-std), the image ships no prebuilt Xtensa std.
#
# The image's export-esp.sh puts the Xtensa GCC (the linker) on PATH.
# Rootless podman: runs as the container's root (= your UID on the host, files stay yours) with the
# image's toolchain in /home/esp — `--userns=keep-id` would make an ID-mapped copy of the whole image.
set -euo pipefail

# renovate: datasource=docker depName=espressif/idf-rust versioning=regex:^esp32s3_(?<major>\d+)\.(?<minor>\d+)\.(?<patch>\d+)\.(?<build>\d+)$
IMAGE="docker.io/espressif/idf-rust:esp32s3_1.95.0.0"
TARGET="xtensa-esp32s3-none-elf"

FW_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ENGINE="${CONTAINER_ENGINE:-$(command -v podman || command -v docker || true)}"
[ -n "$ENGINE" ] || {
  echo "ERROR: podman or docker needed" >&2
  exit 2
}

archive=0
if [ "${1:-}" = "--archive" ]; then
  archive=1
  shift
fi
[ $# -gt 0 ] || set -- check

# The `check` action, run inside the container.
CHECK="set -e
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo clippy --locked -p dm-proto --all-targets --features uniffi -- -D warnings
cargo test --locked -p dm-proto --features uniffi
cargo build --locked --release -p dm-core --target $TARGET -Zbuild-std=core
# dm-proto is shared with the Android app and dmctl: it must stay pure no_std (no std, no ESP / embassy),
# also on a bare-metal target that has neither atomics nor an allocator
cargo build --locked --release -p dm-proto --no-default-features --target thumbv6m-none-eabi -Zbuild-std=core
cargo build --locked --release -p dm-proto --no-default-features --features alloc --target thumbv6m-none-eabi -Zbuild-std=core,alloc
cargo build --locked --release -p dm-dap --target $TARGET -Zbuild-std=core
cargo build --locked --release -p dm-ui --target $TARGET -Zbuild-std=core
cargo clippy --locked --release -p dm-fw --target $TARGET -Zbuild-std=core,alloc -- -D warnings
cargo build --locked --release -p dm-fw --target $TARGET -Zbuild-std=core,alloc
espflash save-image --chip esp32s3 target/$TARGET/release/dm-fw target/dm-fw.bin
cd tools/xiao-console-rs
cargo fmt --check
cargo test --locked --lib
cargo clippy --locked --release --target thumbv7em-none-eabi -Zbuild-std=core,panic_abort -- -D warnings
cargo build --locked --release --target thumbv7em-none-eabi -Zbuild-std=core,panic_abort"

if [ "$1" = "check" ]; then
  cmd="$CHECK"
else
  cmd="$(printf '%q ' "$@")"
fi

# The firmware version (app descriptor) comes from the host's git: a worktree's .git points outside the
# mount, and the CI archive has none.
version="$(git -C "$FW_DIR" describe --tags --dirty --always 2>/dev/null || true)"
commit="$(git -C "$FW_DIR" rev-parse --short=7 HEAD 2>/dev/null || true)"

run=("$ENGINE" run --rm -i --user 0 -e "DM_FW_VERSION=$version" -e "DM_FW_COMMIT=$commit"
  -e RUSTUP_HOME=/home/esp/.rustup -e CARGO_HOME=/home/esp/.cargo
  -e PATH=/home/esp/.cargo/bin:/usr/local/bin:/usr/bin:/bin)

if [ "$archive" = 1 ]; then
  git -C "$FW_DIR" archive HEAD | "${run[@]}" "$IMAGE" bash -c ". /home/esp/export-esp.sh && mkdir /w && tar -x -C /w && cd /w && $cmd"
else
  # Downloaded crates survive between runs; target/ is the tree's own.
  cache="${XDG_CACHE_HOME:-$HOME/.cache}/debug-mate-fw/cargo-registry"
  mkdir -p "$cache"
  tty=()
  [ -t 0 ] && tty=(-t)
  "${run[@]}" "${tty[@]}" -v "$FW_DIR:/w:Z" -v "$cache:/home/esp/.cargo/registry:Z" -w /w "$IMAGE" bash -c ". /home/esp/export-esp.sh && $cmd"
fi
