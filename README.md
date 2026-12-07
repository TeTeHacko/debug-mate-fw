# debug-mate-fw

Alternative firmware (ESP-IDF) for the
[Seeed Studio XIAO Debug Mate](https://www.seeedstudio.com/Seeed-Studio-XIAO-Debug-Mate-p-6588.html):
ESP32-S3 + INA228 power meter + 2.01" TFT + 36 LEDs + SWD (CMSIS-DAP) + UART bridge.

It keeps what the stock firmware does — the menu with the UART, baud-rate and power pages, the
auto-ranging power meter with the unit's factory calibration, CMSIS-DAP and the UART bridge — and
adds fast current measurement streamed to the PC, graphs, scrollback, auto-baud and full remote
control from a Linux host.

> Not affiliated with or endorsed by Seeed Studio. Flashing it replaces the stock firmware; back up
> your unit first (below) so you can always go back.

## Features

- **Power meter:** INA228 sampled at ~5 kS/s (stock: 5 Hz) with the stock auto-range; the raw INA228
  current by default — against reference resistors it was more accurate at low currents than the
  stock per-unit EEPROM compensation, which stays available bit-identical to stock
  (`dmctl.py comp stock`) —
  charge/energy integrated from every sample, a readable smoothed display, statistics (avg / min / max
  current, max power, charge, energy, time), a current graph (log axis, 2.4 s … 5 min) and a log
  LED bar graph.
- **Range hint:** the hardware auto-range stays in the mA range after a load above ~7.4 mA until
  the target is unplugged; µA-level readings there are ~±20 µA noisy, which the display, the
  Web UI, the TUI and `dmctl status` point out.
- **Sample stream to the PC** over its own USB bulk endpoint: `dmctl.py stream [--csv F] [--plot]`;
  `dmctl.py plot --duration 10` records and renders a PNG (log current with min/max envelope +
  voltage).
- **SWD:** CMSIS-DAP v2 (bulk), ~130 KiB/s with OpenOCD (`tools/openocd/debug-mate.cfg`).
- **UART bridge:** USB CDC ↔ UART, XIAO / Grove port selection, lossless at 921600 Bd, 20 000-line
  scrollback with timestamps (display and `dmctl.py log`), auto-baud, sending from the PC without
  the CDC port (`dmctl.py send`).
- **Remote control:** `tools/dmctl.py` over USB vendor requests — status, target, baud, views,
  stream, log, backlight, display screenshot, virtual wheel/button, bootloader, … — and flashing
  without pressing the BOOT button (`tools/flash.sh`).
- **Firmware update over USB:** `dmctl.py update` (or the Web UI's Settings) downloads the latest
  release, checks its SHA-256 and writes it into the Mate's second app slot while the firmware runs
  (~12 s for 1 MB, the settings stay); a new firmware that resets before the PC enumerates it goes
  back to the previous one.
- **Terminal UI:** `dmctl.py tui` — power and statistics, a log-scale current sparkline, the UART
  log and a console line (commands for the Mate start with `/`), all over USB vendor requests, so
  it changes no baud rate and runs beside a terminal on the CDC port.
- **Web UI over USB:** `dmctl.py web` serves `http://localhost:8080/` with live U / I / P, statistics,
  the current graph, the UART log with a console line, a display snapshot and the basic controls.
- **The board in the XIAO socket:** chip, core, memories, firmware and bootloader versions
  (SWD probe, read-only; ESP boards from their UART boot log) on the BOARD page and in
  `dmctl.py board`; for a XIAO nRF52840 also the **pin state** of D0–D10 — which peripheral owns
  each pin (UARTE / TWIM / SPIM / PWM / SAADC / GPIOTE / GPIO), direction, pull and level — on the
  PINS view and in `dmctl.py pins [--watch]`. The core keeps running, but every read powers the
  target's debug domain up for a moment (an nRF52 draws ~1 mA more meanwhile and its System OFF is
  only emulated), so current measured while the pins view is open or `--watch` runs is not the
  target's own.
- **Port modes** of the bridge pins (UART / I2C / IO, `dmctl.py port`). **Grove I2C tester**
  (Grove only: pin 1 SCL, pin 2 SDA, bit-banged ~100 kHz through the board's 5 V level shifter):
  bus check with recovery of a stuck SDA, scan 0x08–0x77 with hints, identification and one real
  measurement each of SHT4x / SHT3x, AHT20 / DHT20, BMP388 / BMP390, BMP280 / BME280 and MAX17048
  (an ACK alone proves little); raw transactions with `dmctl.py i2c read|write`. Only identified
  sensors get their documented measurement commands; nothing else is written unless asked.
  **IO mode** of pin 1 / pin 2: levels, rising edges and frequency (passive, also on XIAO D6/D7),
  a DHT11 / DHT22 or a Grove ultrasonic ranger on pin 1, or pin 1 as an output (open drain: low
  driven, high by the module side's pull-up; the wheel or `dmctl.py io output --set 0|1`).
  **I2C sniffer** on either port (on XIAO D6/D7: the target's own bus): both lines sampled at
  4 MS/s, continuously, by the LCD_CAM peripheral into a DMA ring (no pads of its own; only its two
  inputs come from the bus pins, so nothing is driven), one log line per transaction (`0x76 W D0 | R 58`, `0x38 W NACK`) in the
  monitor, `dmctl.py log` and the Web UI, plus who answers and who stopped answering (unplugged,
  unpowered or SDA/SCL swapped — on the Grove port the tester checks swapped wiring directly).
  It finds which line is SCL from the traffic (a board wired SDA on D6 is decoded the other way
  round), shows each device with its decoded values (SHT4x / SHT3x, AHT20, BMP280 / BMP388,
  INA219 / INA226, DS3231, MAX17048) and reads the same samples as a 115200 Bd UART: a board's
  boot text on D6 (an ESP's ROM banner, a `FW-ID:` line) identifies it on the BOARD page while
  nothing is driven. **XIAO+PU** adds the Mate's internal pull-ups to D6/D7 for a target bus
  whose own are weak or missing.
  **Logic analyzer** on the port's two pins (4 MS/s, up to 0.5 s, trigger now / edge / I2C START):
  the Web UI's Logic card with the I2C decoded over the traces, `dmctl.py la -o cap.vcd --i2c`
  (PulseView), the TUI's `/la`, and live on the display (the port's View → logic).
  **I2C device simulator:** the Mate answers as one sensor — DS3231 RTC (time from the PC),
  AHT20, SHT4x, BMP280, BME280, BMP388, INA226, MAX17048 or PCF8574, at any of its addresses —
  with the values you set (`dmctl.py i2c device bmp280 --at 0x76 --temp 31 --press 990`, the
  Web UI), so a driver can be developed and checked without the hardware in hand; reads of any
  length work (the answer goes out byte by byte as the master clocks it) and the sniffer keeps
  logging and decoding what the master got — on the XIAO port this drives the target's bus, so
  it is an explicit mode.
- **No WiFi / BLE:** the board has no antenna (the ESP32-S3 `LNA_IN` pin is not connected,
  `docs/HARDWARE.md` §9), so the radio is not used.

## Screens

A guide to the pages, the ports and their modes: [`docs/USAGE.md`](docs/USAGE.md).

The wheel browses at the current level, a click acts or goes deeper, a long press goes one level up.

| | | |
|---|---|---|
| ![menu](docs/img/menu.png) | ![UART live view](docs/img/port-uart.png) | ![UART settings](docs/img/port-uart-settings.png) |
| Menu: port (mode in the title), power, the board in the socket | Port, UART: the target's log | Port settings (click; rows follow the mode) |
| ![I2C](docs/img/port-i2c-device.png) | ![I2C settings](docs/img/port-i2c-settings.png) | ![IO](docs/img/port-io.png) |
| I2C sniff / device: one line per transaction | I2C on XIAO: sniff or an emulated device | IO levels: level, frequency, edges |
| ![I2C devices](docs/img/port-i2c-devices.png) | ![logic view](docs/img/port-i2c-logic.png) | ![View setting](docs/img/port-i2c-view.png) |
| I2C sniff, devices: every device on the bus with its decoded values | Logic view: both pins live, the newest transactions with their meaning | View: the mode's own view, the log or logic |
| ![U I P](docs/img/power-u.png) | ![low power](docs/img/power-low.png) | ![statistics](docs/img/power-stats.png) |
| Power: U / I / P | Low power view | Statistics of the session |
| ![graph](docs/img/power-graph.png) | ![board](docs/img/board.png) | ![pins](docs/img/pins.png) |
| Current graph (log), click = time base | Board: chip, firmware, bootloader (SWD) | Pins of a XIAO nRF52840 as it sits in the Mate |

## Requirements

To install a release only esptool is needed (see *Install a release*); to build:

- Linux (other hosts are not supported).
- [ESP-IDF](https://docs.espressif.com/projects/esp-idf/) of the exact version pinned in
  `main/idf_component.yml`, installed as `~/.espressif/v<x.y>/esp-idf` for x.y.0 or
  `~/.espressif/v<x.y.z>/esp-idf` for patch releases (or point `IDF_EXPORT` at its `export.sh`).
- [uv](https://docs.astral.sh/uv/) for the host tools (`tools/*.py` declare their dependencies inline).
- USB access without root: the OpenOCD udev rules (they match `*CMSIS-DAP*` products) are enough for
  `dmctl.py` and OpenOCD. The USB ID is `303a:8440`, allocated to this firmware under Espressif's VID
  ([espressif/usb-pids](https://github.com/espressif/usb-pids/blob/master/allocated-pids.txt)); without
  those rules, `SUBSYSTEM=="usb", ATTRS{idVendor}=="303a", ATTRS{idProduct}=="8440", TAG+="uaccess"`
  in a file under `/etc/udev/rules.d/` does it. Builds before v0.2.0 used TinyUSB's default `303a:4001`.

## Before you flash anything

The power meter's factory calibration lives in an I²C EEPROM (0x50) on each unit. This firmware
**only reads it**, but keep a copy anyway, together with the stock firmware:

1. Put the Mate into the ROM bootloader: hold **BOOT** while connecting USB. It appears as
   `/dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_<MAC>-if00`.
2. Back up the whole flash (8 MB):
   `python -m esptool --chip esp32s3 -p /dev/serial/by-id/usb-Espressif_…-if00 read-flash 0 ALL backup/stock-flash.bin`
3. Dump the EEPROM with the RAM-only app (nothing is written to flash): see `tools/eeprom_dump/dump.py`.

Keep both outside version control (`backup/` is in `.gitignore`). To go back to stock, write
`backup/stock-flash.bin` to address 0 with `esptool write-flash 0 …` from the ROM bootloader.

Always select serial ports via `/dev/serial/by-id/`, never raw `/dev/ttyACM*`.

## Install a release

Each release also carries `xiao-console-<tag>.uf2`: a test target for a XIAO nRF52840 in the Mate's socket
(an interactive UART console, known current patterns and an I2C bus exerciser; it identifies itself to the
Mate). Double-tap the XIAO's RESET and copy it to the `XIAO-SENSE` drive; the bootloader stays.

A Mate that already runs a release with the USB update (v0.3.0 and newer) updates itself:

```bash
tools/dmctl.py update            # the latest release (`--check` only compares the versions)
tools/dmctl.py update debug-mate-fw-<tag>.zip   # or a downloaded release / build/debug-mate-fw.bin
```

The Web UI (`dmctl.py web`) offers the same under Settings → Firmware. It writes the app into the
other app slot, verifies it (image checksum and SHA-256, project name) and only then reboots into it;
the settings are kept. A new firmware confirms itself once the PC enumerates it; if it crashes or
resets before that, the bootloader goes back to the previous one (with the bootloader of v0.3.0 or
newer — installed by the esptool route below). Installing an older release than v0.3.0 this way
works too, but as it does not confirm itself the Mate goes back at its next reset.

The first install, a bootloader update, a new partition table (v0.3.0 adds the `coredump`
partition: install it once this way, the settings stay) or a Mate that does not start goes through
the ROM bootloader.
Every [release](https://github.com/TeTeHacko/debug-mate-fw/releases) carries the firmware of its tag,
built with the pinned ESP-IDF (with `SHA256SUMS`):

| Asset | What it is |
|---|---|
| `debug-mate-fw-<tag>.zip` | bootloader, partition table, otadata and app with their `flash_args`: an update that **keeps the settings** (backlight, display corners, port mode) |
| `debug-mate-fw-<tag>-merged.bin` | one image for address 0x0: a clean install, **erases the settings** |
| `debug-mate-fw-<tag>.elf` | the app's ELF: `dmctl.py coredump` decodes a crash of this release with it (it fetches it itself) |

Neither touches the calibration EEPROM. Enter the ROM bootloader first: over the stock firmware
hold **BOOT** while connecting USB; with this firmware running `tools/dmctl.py bootloader` does it.
Then, with [uv](https://docs.astral.sh/uv/) (or the esptool of an ESP-IDF install):

```bash
port=/dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_<MAC>-if00
unzip debug-mate-fw-<tag>.zip && cd debug-mate-fw-<tag>
uvx esptool --chip esp32s3 -p "$port" --after watchdog-reset write-flash @flash_args
# or a clean install:
uvx esptool --chip esp32s3 -p "$port" --after watchdog-reset write-flash 0x0 debug-mate-fw-<tag>-merged.bin
```

`--after watchdog-reset` matters: a hard reset leaves the S3 in download mode when it got there by
BOOT. The Mate then comes up as `/dev/serial/by-id/usb-*_XIAO_Debug_Mate_*-if00`.

## Build and flash

```bash
tools/build.sh                 # build (sources the pinned ESP-IDF)
tools/flash.sh                 # build + flash; with this firmware running no BOOT button is needed
make -C tests/native test      # host tests of the pure logic (components/dm_core)
```

The first flash over the stock firmware is done from the ROM bootloader (hold BOOT while connecting
USB, then `tools/flash.sh`). Afterwards `tools/flash.sh` reboots the running firmware into the
bootloader itself (1200 bps touch).

## Usage

```bash
tools/dmctl.py status                    # measurement, UART and sampler status
tools/dmctl.py target grove|xiao         # UART bridge port
tools/dmctl.py port uart|i2c|io [--type …] [--role …] [--pullups on|off]  # what the bridge pins do (XIAO: UART, I2C sniff / device, IO levels)
tools/dmctl.py i2c scan | read 0x77 0x00 1 | write 0x44 0xfd   # Grove I2C tester
tools/dmctl.py io [levels|dht|ultrasonic|output] [--watch]    # IO mode
tools/dmctl.py baud 115200 | baud auto   # bridge baud rate / measure the target's rate
tools/dmctl.py log -n 50 --ts            # UART scrollback kept on the Mate
tools/dmctl.py stream --csv run.csv --duration 60
tools/dmctl.py plot --duration 10 -o run.png
tools/dmctl.py board / pins --watch      # the board in the XIAO socket, its pin state (nRF52840)
tools/dmctl.py tui                       # full-screen terminal UI: power, graph, UART log + console
tools/dmctl.py web                       # Web UI on http://localhost:8080/
tools/dmctl.py update [--check]          # firmware update over USB from the latest release
tools/dmctl.py coredump                  # the last crash: reason, task and backtrace (a core dump in flash)
tools/dmctl.py --help                    # everything else
```

SWD with the OpenOCD shipped with ESP-IDF, e.g. for a XIAO nRF52840:

```bash
ocd=(~/.espressif/tools/openocd-esp32/*/openocd-esp32); O="${ocd[-1]}"
"$O/bin/openocd" -s "$O/share/openocd/scripts" -f tools/openocd/debug-mate.cfg \
  -f target/nordic/nrf52.cfg -c "adapter speed 4000"
```

On the device one grammar holds on every page: the **wheel browses** at the current level (pages,
views, history, rows, values) and never leaves it, a **click acts or goes deeper** (enter, change,
confirm, probe again), a **long press goes one level up** (back / cancel; in the menu it calibrates the
display's rounded corners). Details per page: `components/dm_core/include/dm_ui.h`.

## Repository layout

| Path | What |
|---|---|
| `main/` | firmware: drivers, USB composite (CDC + CMSIS-DAP + sample stream), UI, remote requests |
| `components/dm_core/` | pure logic without ESP-IDF (current conversion, statistics, UI state, protocols), host-tested |
| `components/cmsis_dap/` | ARM CMSIS-DAP core (Apache-2.0) + the ESP32-S3 port |
| `tests/native/` | host unit tests of `dm_core` (`make -C tests/native test`) |
| `tests/tools/` | tests of the host tools (fake USB device, the Web UI API) |
| `tools/` | `dmctl.py` (remote control), `dmtui.py` (terminal UI), `dmplot.py`, `web/` (Web UI), build/flash scripts, test targets |
| `docs/HARDWARE.md` | the hardware as verified from the schematic, with references |
| `AGENTS.md` | conventions and architecture notes for contributors (and coding agents) |

## Issues and contributions

Please use the GitHub repository (TeTeHacko/debug-mate-fw) for issues and pull requests. The public
repository is generated from the development repository: accepted changes are applied there and
come back here with the next update.

## License

Apache License 2.0 — see `LICENSE` and `NOTICE` (third-party parts and their licenses). No code from
the stock firmware is included; the current conversion is a reimplementation verified against hashes
of the stock outputs.
