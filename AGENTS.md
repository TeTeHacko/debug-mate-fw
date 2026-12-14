# debug-mate-fw — instructions for agents and contributors

Everything in the repository (code, comments, log/UI strings, docs, commit messages) is in English.
`CLAUDE.md` loads this file; a local, untracked `AGENTS.local.md` may add notes about a specific bench.

## Project reality

Custom ESP-IDF firmware for the **Seeed Studio XIAO Debug Mate** (ESP32-S3 + INA228 + ST7789 + 36 LEDs + SWD + UART bridge).

- **Linux is the only supported host.** No Windows/macOS work (WinUSB descriptors etc.).
- **Simplicity over over-engineering.** No needless infrastructure around things that were not requested.
- **Empirically fast on the hardware**, but with hard respect for the only irreversible thing on the board: **the I²C EEPROM 0x50 holds the per-unit factory calibration** — the firmware must **never** write to it.
- **The physical state of the hardware is told by the person at the bench, not by memory.** Verify it (`ls /dev/serial/by-id/`, `lsusb`) or ask. When a physical intervention is needed (replug, BOOT button, reconnecting the target XIAO), say so once and clearly.
- **Never assume which board is in the XIAO socket** — not from memory, not from earlier in the session: boards are swapped
  without notice. Before anything that touches the target (`dmctl swd` / OpenOCD, `tools/xiao-console/run.sh`,
  `tools/bench_test.py`, `board --probe`, `pins`, a port mode that drives D6 / D7) look first, read-only:
  `dmctl board --json` (chip, firmware, FICR device id) and `dmctl status` (its current). If it is not the board the
  person last named — or nothing answers over SWD — **stop and ask**; never start a script chain straight into SWD.

## Hard rules

- **EEPROM `0x50` is STRICTLY READ-ONLY.** No write code in production or test firmware (CI greps for I²C write calls in the calibration code). Before the first flash of this firmware, back up the whole flash (`esptool read_flash 0 ALL`) and dump the 1 KB EEPROM (`tools/eeprom_dump/`, a RAM-only app), and keep both outside the repo (`backup/` is in `.gitignore`).
- **Serial ports ALWAYS via `/dev/serial/by-id/`** (match by serial number). Raw `/dev/ttyACM*` gets renumbered and risks flashing the wrong device when other boards are connected.
- **Every bugfix and key piece of logic has a host test** (`tests/native`, `tests/tools`): current conversion, energy/charge integration, protocol parsing, UI navigation, … If a test cannot be written (pure HW), explain why in the commit.
- **Never commit secrets** (passwords, tokens, keys, certificates).
- **Target boards are someone's property:** only read operations over SWD (`init`, `mdw`, `dump_image`) unless the owner allows writing; back up a target's flash before overwriting it.

## Toolchain — ESP-IDF

The **exact** ESP-IDF version is the pin in `main/idf_component.yml` (bumped by Renovate together with all
components). `tools/build.sh` sources `~/.espressif/v<x.y>/esp-idf` for x.y.0 and `~/.espressif/v<x.y.z>/esp-idf`
for patch releases — the same mapping as the `espressif/idf` image tags used by CI (`IDF_EXPORT=…` overrides).

```bash
tools/build.sh                 # build into build/
tools/flash.sh [MAC]           # build + flash: 1200 bps touch → ROM → write → watchdog reset (no BOOT button)
make -C tests/native test      # host tests of components/dm_core
tools/dmctl.py status          # measurement + UART status via USB vendor requests (uv, pyusb)
tools/dmctl.py target grove|xiao / baud N|auto / reset-stats / log / send TEXT / bootloader
tools/dmctl.py stream [--csv F] [--plot] [--duration S]   # raw ~5 kS/s sample stream (bulk IN 0x84)
tools/dmctl.py plot --duration 10 [-o F.png]   # record the stream + render a PNG (tools/dmplot.py)
tools/dmctl.py screenshot F.png / press cw|ccw|click|long   # see and drive the UI remotely (`long` goes one level up)
tools/dmctl.py backlight [5-100]               # display backlight %, persisted in NVS
tools/dmctl.py board [--probe] / pins [--watch] # the board in the XIAO socket; nRF52840 pin state over SWD (reads only)
tools/dmctl.py port uart|i2c|io / i2c scan|read|write / io levels|dht|ultrasonic|output   # bridge pins' mode (port.c)
tools/dmctl.py tui                             # terminal UI (tools/dmtui.py, Textual): power, graph, UART log + console
tools/dmctl.py web [--port 8080]               # Web UI (tools/web/index.html), its API mapped to vendor requests
tools/dmctl.py update [--check] [FILE]         # firmware update over USB (main/ota.c): latest release, a zip or an app .bin
tools/dmctl.py coredump [-o F] [--erase]       # the last crash's core dump (main/coredump.c): reason + backtrace
tools/dmctl.py swd ["OpenOCD command" …]       # OpenOCD through the Mate under the lease; none = GDB server :3333
tools/dmctl.py display [--demo | --port P]     # a board's frames in the terminal, keys back (tools/dmdisplay.py, docs/DISPLAY.md)
```

**The Mate is shared between sessions:** `dmctl lock take --who …` before changing anything on it, the token with
every command (`--lock T` / `DMCTL_LOCK`), `dmctl lock release` after; exit 75 = someone else holds it (do not
force it). **Busy → `--wait`, never your own sleep loop:** `dmctl --wait --wait-timeout 1800 lock take --who …`
(or `DMCTL_LOCK_WAIT=1800` for every command) blocks until it is free, one stderr line says who holds it;
`dmctl lock status` asks without waiting (exit 75 = held by someone else). Commands that change the Mate check it; scripts that drive it (flash.sh, xiao-console/run.sh,
bench_test.py) too.

Documentation: `docs/USAGE.md` is the guide by task, `docs/CLI.md` every `dmctl` command — **generated**
(`tools/dmctl.py docs > docs/CLI.md` after changing a command; a test checks it), `README.md` the overview with
its "What it does" table (a new feature gets a row there and a section in USAGE). `skills/debug-mate/SKILL.md`
is the skill for coding agents (keep its recipes working); `tools/install-agent.sh` links it and `dmctl` into
the user's PATH / agent skill directories.

**Rust port (branch `rust`):** a Cargo workspace (`crates/`, `dm-core` = `components/dm_core` in `no_std` Rust,
its tests share the golden hashes of `tests/native`). `crates/dm-proto` holds the wire protocols (stream, display, control requests) as a pure `no_std`
crate shared with the Android app — a protocol change = the C code, `make -C tests/native vectors`, then `dm-proto`;
keep it free of ESP / embassy dependencies and of `unsafe`. `tools/rust.sh` runs everything in the pinned
`espressif/idf-rust` image (podman, else docker) — the same container and Xtensa toolchain as CI; bare
`tools/rust.sh` = fmt, clippy, host tests and the ESP32-S3 build. Bring-up on the Mate: `docs/RUST.md`.

Shared protocol vectors (`tests/vectors/proto`: stream frames, status replies, display packets with the expected
outcome; the Rust crate `dm-proto`, `dmctl.py` and `dmdisplay.py` read them too): the C code is the reference —
change `tests/native/gen_vectors.cpp` / `vectors_ref.h`, run `make -C tests/native vectors` and commit the result.

Host tools are [uv](https://docs.astral.sh/uv/) scripts with exact PEP 723 pins; CI runs their tests with exactly
those pins (`uv run --with-requirements tools/dmctl.py …`). The Web UI page is checked against `dmctl web`'s
API by `tests/tools/test_dmctl.py`; headless check: `chromium --headless=new --screenshot=… http://127.0.0.1:8080/`.

SWD / CMSIS-DAP v2 with the OpenOCD shipped with ESP-IDF:

```bash
ocd=(~/.espressif/tools/openocd-esp32/*/openocd-esp32); O="${ocd[-1]}"
"$O/bin/openocd" -s "$O/share/openocd/scripts" -f tools/openocd/debug-mate.cfg \
  -f target/nordic/nrf52.cfg -c "adapter speed 4000"
```

End-to-end SWD/GDB check: `tools/swd-selftest/run.sh` (destructive for the target). Test target for the UART
bridge, the power meter and the I2C tools: `tools/xiao-console/` (an interactive console, known current patterns
and an I2C bus exerciser for a XIAO nRF52840; an application at 0x27000 beside the UF2 bootloader, identifying
itself as `FW-ID: xiao-console <version>`; each release carries its `.uf2`; destructive for the target's
firmware, see its header). Test sender of the display protocol (`docs/DISPLAY.md`, `dmctl display`):
`tools/display-sender/` for a XIAO ESP32-S3 (`run.sh PORT` builds and flashes it over the XIAO's own USB). After OpenOCD the nRF52 debug interface stays powered (~+1 mA, System OFF only
emulated) — `tools/xiao-console/run.sh` powers it down.

The release procedure (bench, assets, the boot area and its bootloader generation, the Rust pre-release): `docs/RELEASING.md`.
The boot area (bootloader + partition table) is updated through the firmware with `dmctl update --bootloader`
(`docs/design/bootloader-ota.md`); the bench part `bootarea` tests it and is required when it changed.

Before a release: `TARGET_DEVICEID="…" tools/bench_test.py --soak 30 --rollback debug-mate-fw-v0.2.0.zip` on the bench (a release before v0.3.0: later ones confirm themselves after an update, so the rollback part needs an older one)
(the test XIAO in the socket running the console): every port mode, the simulator, OTA and rollback, a soak.
**Long soaks (`--soak 30` and more) only before a release** — while developing, verify with the bench and a
short one (`--soak 5`) and leave the long ones to run overnight; do not hold a session (or the Mate) for them.
`--flash-console release` installs the latest release's console instead of a build (and checks it identifies with that
version). After a release the bench runs the released builds of both: `dmctl update` (the Mate, from the published release) and
`TARGET_DEVICEID="…" tools/xiao-console/run.sh --release` (the test XIAO's console, the release's `.hex`) — each then
identifies itself with the release's version, not a local build's.
C against Rust (the README table) on one Mate, images alternated, power from the USB meter's exporter: `TARGET_DEVICEID="…" tools/fwcompare.py --release [--rounds 4] [--dark]` (or `--a C=FILE --b Rust=FILE`; `--table run.jsonl` re-renders a run).

The firmware identifies itself as `XIAO Debug Mate` (`/dev/serial/by-id/usb-*_XIAO_Debug_Mate_<MAC>-if00`, CDC = UART
bridge to the target); the ROM bootloader as `usb-Espressif_USB_JTAG_serial_debug_unit_<MAC with colons>-if00`.
There is no console/log output (the USB PHY belongs to TinyUSB). Fallback when the firmware does not respond: hold
BOOT and connect USB. **Beware:** `esptool --after hard-reset` leaves the S3 in download mode if it got there via BOOT
— use a watchdog reset, and on the bench `tools/romreset.py PORT` (after `--after no-reset`) rather than esptool's
`--after watchdog-reset`: that one fires with the port still open, which wedges a USB 2.0 hub's port now and then.
The bootloader (`bootloader_components/usj_detach`) gives the PHY to the OTG core at once, so the ROM's
USB-Serial-JTAG never shows up while the application starts.

**UI grammar** (`components/dm_core/include/dm_ui.h`, host-tested): the wheel browses at the current level and
never leaves it, a click acts or goes deeper, a long press goes one level up — keep it for every new page.

**Port modes** (`main/port.c`, user guide `docs/USAGE.md`): the bridge pins IO43/IO44 are the UART, I2C (master —
bit-banged, Grove only; sniff; an emulated device) or IO. Peripherals they borrow: LCD_CAM + a GDMA channel (the sampler
of the sniffer and the logic analyzer: a camera that never ends a frame, its D0/D1 inputs from the bus pins through the
GPIO matrix, no pads; continuous into a 1 MB PSRAM ring; PCLK from LEDC timer 1 / channel 1 looped back through the NC
pad IO46, VSYNC from the NC pad IO45 — a strapping pin, so it stays low), I2C0 (the emulated device; free after
calib.c read the EEPROM at boot — the EEPROM's IO1/IO2 are never touched), two PCNT units (IO levels), RMT RX (DHT,
ultrasonic). Edge interrupts cannot sniff I2C (critical sections mask them). The emulated device uses its own register-level
slave (`main/i2cslave.c`), not the IDF driver: the S3 slave moves the next queued byte out ahead of time, so the
FIFO holds one byte and the next comes on the "TX FIFO empty" stretch — any read length works, nothing is left behind.
On the XIAO port (a foreign board's D6/D7) UART, passive IO levels and the I2C sniffer; the I2C master and the
simulated device drive D6 / D7 and are explicit choices only (`dm_port_enter`: arriving in I2C there always starts
as the sniffer; never restored at boot). Pins are only ever driven low (open drain); Grove's level shifter has
10 kΩ pull-ups to 5 V; on XIAO the master switches the ESP's internal pull-ups on.

**Display layout:** the red rounded frame of the calibration pattern (`dmctl pattern <radius>`, or the Settings page's Corner radius row while it is edited) outlines exactly the visible area of the enclosure cut-out (radius = calibrated `corner_r`, `dmctl corner`);
whatever is inside it is visible. `dmctl view splash` shows the boot splash; each release carries it as `splash.gif` (the README shows the latest one), rendered by the Rust port's `dm-ui` example on branch `rust` and assembled by `tools/splash-gif.sh`.
The README's screenshots (shown from the latest release's assets, not committed) come the same way: `tools/screens.py capture` takes them from a real Mate (the test XIAO
running the console) together with the data they show, `tools/screens.py rust` writes that data for `dm-ui`'s `screens`
example, `tools/screens.py compare` puts real and generated side by side; each release renders `screen-*.png`.

**No WiFi / BLE:** the board has **no antenna** (`LNA_IN` not connected, `docs/HARDWARE.md` §9); the radio is unused.

## HW quick overview (verified from the V1.0 schematic and the stock sources)

Details with sources (schematic page, refdes): **`docs/HARDWARE.md`**. Where the schematic and stock differ, the schematic wins.

Stock source: `Seeed-Studio/OSHW-XIAO-Debug-Mate` (`0_Firmware/src/Global.h`, `Tool.cpp`, `1_Libraries/TFT_eSPI_Debug_Mate/User_Setups/Setup240_ST7789.h`, `1_Libraries/Seeed_Arduino_DAPLink/src/DAP_config.h`, schematic `4_Hardware/Seeed_Studio_XIAO_Debug_Mate_V1.0_SCH_20250926.pdf`).

| Block | Pins / parameters | Notes |
|---|---|---|
| MCU | ESP32-S3R8 (8 MB OPI PSRAM in the package) + QSPI flash ZB25VQ64 8 MB | ROM bootloader: hold BOOT (GPIO0) while connecting USB; from ROM download mode only replugging without BOOT helps |
| Display | ST7789, SPI 40 MHz, `BL=38, DC=14, CS=10, SCLK=12, MOSI=11, RST=21` | 296×240 visible (landscape, x gap 12), `BGR`, inverted; BL active HIGH (PWM), TE not connected |
| Power meter | INA228 @ I²C `0x43`, `SDA=4, SCL=3`, `ALERT=6` (active LOW, pull-up) | Measures low-side in the target's ground |
| Auto-range | `MOS1=16, MOS2=15` — **inputs** only; ranges are switched by analog comparators (~8 mA / ~136 mA), not by FW | Shunt = network R102 10R ‖ (1R+100mR via Q8) ‖ (68mR via Q3). Stock: (0,0) 9.936 Ω/7 mA, (1,0) 1.0239 Ω/139.4 mA, (1,1) 0.1075 Ω/1.5 A. Current = INA228 current + compensation (polynomials + EEPROM), ported in `components/dm_core` |
| Calibration | I²C EEPROM FT24C08A `0x50–0x53`, `SDA=1, SCL=2` (100 kHz, 1 KB) | **READ-ONLY**, 57× `double` (456 B from address 0). WP is tied HIGH to 3V3 in HW (R86) |
| 36 LEDs | 2× 74HC595: `DATA=9, CLOCK(SHCP)=7, LATCH(STCP)=8` | Only 16 bits: 22 baud LEDs in 9 groups + 14 backlight LEDs via one MOSFET (U2 Q7) |
| Inputs | Encoder `A=18, B=17` (PCNT), button `BOOT=0` | The encoder has no push switch |
| UART | `UART1` TX=43 / RX=44, mux TS5A23157 = `GPIO48` | `GPIO48` LOW → XIAO, HIGH → Grove |
| SWD | `SWDIO=40, SWCLK=39, nRESET=47`; JTAG additionally `TDI=41, TMS=42` (there is no separate TDO) | Directly via 0R, no level shifter (3V3). Stock `DAP_config.h` has `nRESET=45` — **a mistake, IO45 is NC** |

### Architectural constraints (do not forget!)

1. **ESP32-S3 USB-OTG limit:** only **4 data IN FIFOs** (+ EP0). The composite uses all of them: **1× CDC (UART, 2 IN) + DAP v2 (vendor bulk, 1 IN) + the sample stream (vendor bulk IN 0x84)** — nothing more fits over USB. Remote control therefore uses vendor control requests on EP0 (`components/dm_core/include/dm_remote.h`).
2. **The INA228 HW accumulators cannot be used:** they integrate against a single `SHUNT_CAL`, but the shunt is switched in HW at runtime without the INA228 knowing, and they know nothing about the compensation. Wh/Ah are integrated in software from the calibrated kS/s samples. (Stock has `/ 1000 / 360` instead of `/ 3600` in `FunctionPowerState.cpp`.)
3. **License of imported code:** the CMSIS-DAP core comes from ARM's Apache-2.0 sources (`components/cmsis_dap/vendor`). The stock repository has no software license: **no stock code may be copied into this repository**. The current conversion was ported and is verified against hashes of the stock outputs (`tests/native/golden_current.h`).
