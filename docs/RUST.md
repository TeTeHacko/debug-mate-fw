# The Rust firmware (branch `rust`)

A rewrite of the firmware in `no_std` Rust on esp-hal + embassy (no ESP-IDF, FreeRTOS, TinyUSB or
LVGL), wire-compatible with the C firmware: the same USB device, the same EP0 requests and bulk
endpoints, so `dmctl`, the Web UI, `dmtui` and OpenOCD work unchanged. The C firmware (`main/`,
`components/`) stays the reference until the Rust one passes `tools/bench_test.py`.

## Layout

| Crate | What | Tested |
|---|---|---|
| `crates/dm-core` | `components/dm_core` in Rust (all 27 modules) + `appimage` (OTA image check) | host: the C suites' cases, the stock golden hashes read from `tests/native/` |
| `crates/dm-proto` | the wire protocols — sample stream (frames, host `Decoder`), display (COBS packets, `Rx`, `Screen`, wheel / keys), vendor control requests (status parsers, `Command` → control transfer) — pure `no_std`, `Apache-2.0 OR MIT`; shared with `dmctl` and the Android app; `dm-core` re-exports it | host: the vectors the C reference generates (`tests/vectors/proto`), property tests; CI also builds it for `thumbv6m-none-eabi` |
| `crates/dm-dap` | CMSIS-DAP v2 + SWD bit-bang, pure Rust (port of ARM's `DAP.c` / `SW_DP.c`) | host: a simulated SWD target |
| `crates/dm-ui` | the display pages, fonts, drawing (LVGL's look, no LVGL) | host: pages rendered and hashed |
| `crates/dm-fw` | the firmware (Xtensa only): the thin hardware layer under the crates above | build only — on the bench below |
| `vendor/embassy-usb-synopsys-otg` | esp-hal's USB driver with control-pipe fixes from 0.5.0 (`PATCHED.md`) | the bench |

The logic lives in the host-tested crates; `dm-fw` only drives the hardware (DMA, LCD_CAM, the USB
OTG, flash, the core split), so a port to another board replaces that layer, not the logic.

## Host protocol consumers

`dmctl.py` and `dmdisplay.py` keep their Python parsers. The tools run through `uv` with
their pinned Python dependencies, so installing and running them needs no native extension.
`tests/tools/test_vectors.py` checks their wire behavior against the same C-generated vectors
that the Rust tests and Android bindings consume.

Android builds its `dm-ffi` wrapper with cargo-ndk and generates Kotlin bindings with UniFFI.
The wrapper uses the shared Rust decoders and owns the Android-facing stream, display and
direct-buffer APIs. Host bindings can enable `dm-proto/uniffi` to reuse the shared
`Status`, `SamplerStatus`, `Prefs` and `ViewInfo` records via `uniffi::use_remote_type!`.
This feature enables `std`. The firmware's default build has no dependencies in `dm-proto`.

## Where things run

| Core 0 | Core 1 |
|---|---|
| USB (embassy-usb), UI + LCD, UART bridge, port (I²C master, IO), OTA writer, settings, the emulated device's start / stop | the power sampler (INA228, async I²C), display-protocol decoder, CMSIS-DAP, the port sampler (LCD_CAM: sniffer, logic analyzer), OTA receiver |

Flash operations stop the port and power samplers between two steps and park core 1 in RAM
(`flash::with`). The panic handler saves its record in RTC memory. The next boot moves it to
flash before core 1 starts.

## Build

```bash
tools/rust.sh          # fmt, clippy, host tests, ESP32-S3 builds → target/dm-fw.bin (app image)
tools/rust.sh cargo test -p dm-core
```

Everything runs in the pinned `espressif/idf-rust` image (podman or docker), the same as CI.

## Putting it on the Mate

The Rust image carries the C firmware's project name, so the running C firmware's OTA accepts it:

```bash
tools/dmctl.py update target/dm-fw.bin
```

Safety net: the bootloader (built with rollback by the C build) boots a new image once as
*pending verify*. The Rust firmware confirms itself when a USB host configures it; a crash, a
panic (it resets) or a hang (5 s watchdog) before that makes the bootloader go back to the C
firmware. Back to C on purpose: `tools/dmctl.py update <C release .zip>` through the Rust OTA, or
`tools/flash.sh` (1200 bps touch → ROM; BOOT button + USB if nothing answers).

The boot area (the 2nd-stage bootloader and the partition table) updates through the Rust firmware
as through the C one: `dmctl update --bootloader` (a plain update never touches it), the same requests
and status bytes (`crates/dm-core/src/bootarea.rs`, `crates/dm-fw/src/bootarea.rs`, design in
`docs/design/bootloader-ota.md`). A Rust pre-release carries `debug-mate-fw-bootloader-<tag>.bin` and
`debug-mate-fw-partition-table-<tag>.bin` built from the same sources as the C release. The Rust firmware
needs the `storage` partition (the settings): a table without one is refused, and a table that moves or
resizes it erases the settings (`dmctl` warns first, `--force` accepts). A Mate that does not start goes
through the ROM (`dmctl update --via-rom`).

Settings: the Rust firmware keeps its own in the `storage` partition and starts with defaults
once; the C firmware's NVS is left alone.

## Bring-up checklist

Each step names the command that shows it works; what failed becomes an issue.

1. **USB** — `lsusb` shows `303a:8440`, `/dev/serial/by-id/usb-tth_XIAO_Debug_Mate_CMSIS-DAP_<MAC>-if00`
   exists; `dmctl status` answers; the version is the `git describe` of the build.
2. **Self-confirm** — a second `dmctl update target/dm-fw.bin` works (the first image confirmed
   itself, otherwise the bootloader would have rolled back after the reboot).
3. **Measurement** — `dmctl status` (INA OK, calibration OK, current with the test XIAO),
   its sampler line ~4.8 kS/s with 0 I²C errors, `dmctl stream --duration 5`, `dmctl plot`.
4. **UART** — `dmctl target grove|xiao`, `dmctl baud 115200`, the console of the test XIAO through the
   CDC port, `dmctl log`, `dmctl send`, the loopback self-test of `bench_test.py`.
   During an OTA (`dmctl update` while the target prints at 921600 Bd) no bytes may be lost:
   RX runs on UHCI DMA precisely for that.
5. **1200 bps touch / `dmctl bootloader`** — the ROM comes up as `USB JTAG/serial debug unit`.
6. **Settings** — `dmctl target` / `baud` survive a replug (saved 2 s after the change).
   **Crash record** — `dmctl coredump --crash-test`, then `dmctl coredump` shows `reason=panicked at …`
   (with return addresses from the stack, which `--elf` can symbolize). `--erase` clears it.
7. **SWD** (phase 3) — `dmctl swd "mdw 0x10000060 2"` (FICR), `dump_image` throughput (≥ 120 KiB/s at
   4 MHz is the C firmware's level; the Rust firmware does ~150 KiB/s with the DAP on core 1), `tools/swd-selftest/run.sh`;
   `dmctl board --json` / `pins` (the target identification, `crates/dm-fw/src/target.rs`: read-only SWD between host sessions; check it with the test XIAO in the socket, then with OpenOCD attached — the probe must wait for the host).
8. **Display / UI** (phase 4), **port modes** (phase 5), then the full
   `tools/bench_test.py --soak 30 --rollback <C release>.zip`.

## Status

`tools/bench_test.py --image target/dm-fw.bin --soak 30 --rollback <v0.2.0 release>.zip` passes all 23 parts
against the Rust build, as it does against the C firmware on the same Mate and test XIAO (2026-12-14: C and
Rust 23/23; soak 30 min: sampler >= 4995 / 4866 S/s, internal heap minimum 41576 / 45628 B, OTA
9 / 8 s, app image 1054 KB / 795 KB).

Measured against C v0.3.3 on the same Mate (UC96 for power):

| | C | Rust |
|---|---|---|
| power sampler idle / sniffing / emulated device (min) | ~4.8–5.0 / ~4.8 kS/s | 5.0 / 4.78 / 4.65 kS/s |
| power at rest, 80 % backlight (4-minute cells, ±2.2 mA) | 131.9 mA | 130.8 mA |
| OTA, the image written and verified | ~8.7 s | ~9.7 s |
| SWD read | ~110 KiB/s | ~185 KiB/s |
| app image | 1006 KB | ~740 KB |

How it got there: the power sampler's INA228 reads run as a chain in I2C1's interrupt (`ina_irq.rs`);
the PSRAM at 80 MHz as in C (esp-hal's default is 40) with 64-byte data cache lines; the port sampler
packs from word loads in short steps; the UI draws rounded boxes without per-pixel coverage and sends
only the rows that changed. The OTA's ~15 s of before went with the core 1 load: a ring of OUT packets
in the USB driver (tried) made no difference any more.

Differences by design:

- the crash record keeps the panic's reason and location, the core and its stack pointer, and the
  return addresses found on the stack (a scan, not an unwind; `dmctl coredump --elf` names them),
  no ELF core dump (decided for the port);
- `HEAP`: there is no heap — the internal figures are the main stack's free room and its minimum,
  plus a fifth word: core 1's stack never used;
- settings live in the `storage` partition; on the first boot after C the C firmware's NVS settings
  are taken over (`dm_core::nvs`, read-only), from then on each side keeps its own.
