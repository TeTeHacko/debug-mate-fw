# debug-mate-fw

Alternative firmware (ESP-IDF) for the
[Seeed Studio XIAO Debug Mate](https://www.seeedstudio.com/Seeed-Studio-XIAO-Debug-Mate-p-6588.html):
ESP32-S3 + INA228 power meter + 2.01" TFT + 36 LEDs + SWD (CMSIS-DAP) + UART bridge.

It keeps what the stock firmware does and turns the Mate into a bench tool you can drive entirely
from a Linux PC: fast current measurement, the target's UART with scrollback, SWD, I2C tools that
sniff, test or simulate sensors, a logic analyzer, and updates over USB.

> Not affiliated with or endorsed by Seeed Studio. Flashing it replaces the stock firmware; back up
> your unit first (below) so you can always go back.

## What it does

| You want to… | On the Mate | From the PC | Guide |
|---|---|---|---|
| measure a board's current / power | POWER: U I P and low power (click = HOLD), statistics (a measured window: RUN / STOP / new), graph | `dmctl status`, `stream --csv`, `plot`, Web UI | [Measuring power](docs/USAGE.md#measuring-power) |
| see and talk to its UART | the port's live view + 20 000-line scrollback | serial port, `dmctl log`, `send`, `baud auto` | [UART bridge](docs/USAGE.md#talking-to-the-target-the-uart-bridge) |
| flash and debug it over SWD | — | `dmctl swd` (OpenOCD) + GDB (CMSIS-DAP v2, ~140 KiB/s) | [SWD](docs/USAGE.md#flashing-and-debugging-swd) |
| check an I2C sensor / module | Port → I2C master (Grove; a 3.3 V sensor on the XIAO header) | `dmctl i2c scan`, `read`, `write` [`--xiao`] | [I2C tester](docs/USAGE.md#the-i2c-master-on-the-xiao-port) |
| talk to the board's I2C slave firmware | Port → I2C master on XIAO | `dmctl i2c read 0x42 0x00 1 --xiao` | [I2C master on XIAO](docs/USAGE.md#the-i2c-master-on-the-xiao-port) |
| watch a board's own I2C bus | Port → I2C sniff | `dmctl i2c sniff`, `log -f`, Web UI | [sniffer](docs/USAGE.md#the-two-ports-and-their-modes) |
| develop a driver without the sensor | Port → I2C device | `dmctl i2c device bmp280 --temp 31 …` | [simulated sensors](docs/USAGE.md#simulated-i2c-sensors) |
| see signals on two pins | Port → View → logic | `dmctl la -o cap.vcd --i2c`, Web UI | [logic analyzer](docs/USAGE.md#the-logic-analyzer) |
| read levels, a DHT, an ultrasonic ranger | Port → IO | `dmctl io …` | [IO](docs/USAGE.md#the-two-ports-and-their-modes) |
| know what is in the socket | BOARD: chip, firmware, bootloader, pins | `dmctl board`, `pins` | [the board](docs/USAGE.md#the-board-in-the-xiao-socket) |
| show the board's own picture, play with the PC's keys | Port → View → display | `dmctl display`, Web UI ([protocol](docs/DISPLAY.md): COBS frames over the UART) | [display](docs/USAGE.md#the-boards-own-picture-dmctl-display) |
| leave it on a desk, or upside down | Settings: screen saver (dims when idle), back LEDs (the set and the measured baud rate, UART activity; switchable off), display rotation 180°, corner radius, boot screen, physical wheel direction (Normal / Inverted), log timestamps and display fit | `dmctl saver`, `leds back`, `rotate`, `boot`, `wheel`, `timestamps`, `fit`, `wake`, Web UI | [screen saver and LEDs](docs/USAGE.md#screen-saver-and-the-leds-on-the-back) |
| use it from a browser / terminal | — | `dmctl web` (localhost:8080), `dmctl tui` | [getting around](docs/USAGE.md#getting-around) |
| update it (stable C, Rust prerelease, or boot area), inspect a crash | — | `dmctl update [--rust \| --bootloader]`, `dmctl coredump` | [updates, crashes](docs/USAGE.md#updates-crashes-and-troubleshooting) |
| share it between agents / scripts | — | `dmctl lock take --who …`, `--lock T`, `--wait`, `lock status`, `lock release` | [sharing](docs/USAGE.md#sharing-the-mate-between-sessions) |

Every `dmctl` command: [`docs/CLI.md`](docs/CLI.md). For coding agents (Claude Code, opencode):
[`skills/debug-mate/SKILL.md`](skills/debug-mate/SKILL.md), installed with `tools/install-agent.sh`.
The board has no antenna, so there is no WiFi / BLE ([`docs/HARDWARE.md`](docs/HARDWARE.md) §9).

## Screens

The wheel browses at the current level, a click acts or goes deeper, a long press goes one level up.

<table>
<tr>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/splash.gif" alt="boot splash" width="296"><br>Boot splash (<code>dmctl view splash</code>)</td>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-menu.png" alt="menu" width="296"><br>Menu: port (mode in the title), power, the board in the socket; along the bottom <a href="docs/USAGE.md#what-the-pictograms-at-the-bottom-of-the-menu-mean">what the PC does</a></td>
</tr>
<tr>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-port-uart.png" alt="UART live view" width="296"><br>Port, UART: the target's log</td>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-port-uart-settings.png" alt="UART settings" width="296"><br>Settings (click in the port's live view; the port's rows follow the mode)</td>
</tr>
<tr>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-port-i2c-device.png" alt="I2C" width="296"><br>I2C sniff / device: one line per transaction</td>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-port-i2c-settings.png" alt="I2C settings" width="296"><br>I2C on XIAO: sniff or a simulated sensor</td>
</tr>
<tr>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-port-i2c-devices.png" alt="I2C devices" width="296"><br>I2C sniff, devices: every device on the bus with its decoded values</td>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-port-i2c-logic.png" alt="logic view" width="296"><br>Logic view: both pins live, the newest transactions with their meaning</td>
</tr>
<tr>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-port-i2c-view.png" alt="View setting" width="296"><br>View: the mode's own view, the log or logic</td>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-port-io.png" alt="IO" width="296"><br>IO levels: level, frequency, edges</td>
</tr>
<tr>
<td width="296" valign="top"><img src="docs/img/port-display.png" alt="display view" width="296"><br>Display view: the board's own picture (Doom on a XIAO ESP32-S3, 320×200 at 5 Mbaud)</td>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-port-display-settings.png" alt="display settings" width="296"><br>Its settings: Fit fill / inside, View</td>
</tr>
<tr>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-power-u.png" alt="U I P" width="296"><br>Power: U / I / P</td>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-power-low.png" alt="low power" width="296"><br>Low power view</td>
</tr>
<tr>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-power-stats.png" alt="statistics" width="296"><br>Statistics of the session</td>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-power-graph.png" alt="graph" width="296"><br>Current graph (log), click = time base</td>
</tr>
<tr>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-board.png" alt="board" width="296"><br>Board: chip, firmware, bootloader (SWD)</td>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-pins.png" alt="pins" width="296"><br>Pins of a XIAO nRF52840 as it sits in the Mate</td>
</tr>
</table>

The display view's frames in the Web UI (`dmctl web`), the PC's keys to the board:

![Web UI board display](docs/img/web-board-display.png)

## Quick start

1. [Back up](#before-you-flash-anything) the stock firmware and [install a release](#install-a-release).
2. Install the host tools: [uv](https://docs.astral.sh/uv/), then `tools/install-agent.sh` (puts
   `dmctl` on your PATH with its bash tab completion; optional) — or call `tools/dmctl.py` directly.
3. Plug in a board and look:

```bash
dmctl status                 # U, I, P, UART, sampler
dmctl board                  # what sits in the XIAO socket
dmctl web                    # the Web UI on http://localhost:8080/
dmctl log -f --ts            # the target's UART
```

## Requirements

- Linux (other hosts are not supported).
- [uv](https://docs.astral.sh/uv/) for the host tools (`tools/*.py` declare their dependencies inline).
- USB access without root: the OpenOCD udev rules (they match `*CMSIS-DAP*` products) are enough for
  `dmctl` and OpenOCD. The USB ID is `303a:8440`, allocated to this firmware under Espressif's VID
  ([espressif/usb-pids](https://github.com/espressif/usb-pids/blob/master/allocated-pids.txt)); without
  those rules, `SUBSYSTEM=="usb", ATTRS{idVendor}=="303a", ATTRS{idProduct}=="8440", TAG+="uaccess"`
  in a file under `/etc/udev/rules.d/` does it. Builds before v0.2.0 used TinyUSB's default `303a:4001`.
- To build: [ESP-IDF](https://docs.espressif.com/projects/esp-idf/) of the exact version pinned in
  `main/idf_component.yml`, as `~/.espressif/v<x.y>/esp-idf` for x.y.0 or `~/.espressif/v<x.y.z>/esp-idf`
  for patch releases (or point `IDF_EXPORT` at its `export.sh`).

## Before you flash anything

The power meter's factory calibration lives in an I²C EEPROM (0x50) on each unit. This firmware
**only reads it**, but keep a copy anyway, together with the stock firmware:

1. Put the Mate into the ROM bootloader: hold **BOOT** while connecting USB. It appears as
   `/dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_<MAC>-if00`.
2. Back up the whole flash (8 MB):
   `uvx esptool --chip esp32s3 -p /dev/serial/by-id/usb-Espressif_…-if00 read-flash 0 ALL backup/stock-flash.bin`
3. Dump the EEPROM with the RAM-only app (nothing is written to flash): see `tools/eeprom_dump/dump.py`.

Keep both outside version control (`backup/` is in `.gitignore`). To go back to stock, write
`backup/stock-flash.bin` to address 0 with `esptool write-flash 0 …` from the ROM bootloader.
Always select serial ports via `/dev/serial/by-id/`, never raw `/dev/ttyACM*`.

## Install a release

A Mate running v0.3.0 or newer updates itself over USB:

```bash
dmctl update                     # the latest release (--check only compares the versions)
dmctl update debug-mate-fw-<tag>.zip   # or a downloaded release / build/debug-mate-fw.bin
```

Also the Web UI's Settings → Firmware. It writes the other app slot, verifies it and only then
reboots into it; the settings stay; a new firmware that resets before the PC sees it rolls back.

A newer bootloader or partition table (v0.3.0 added the `coredump` partition) is updated on request:
`dmctl update --bootloader` (a plain update never touches them). The first install or a Mate that does
not start goes through the ROM bootloader. Every
[release](https://git.rfa.cz/tth-pub/debug-mate-fw/releases) (also on the [GitHub mirror](https://github.com/TeTeHacko/debug-mate-fw/releases)) carries (with `SHA256SUMS`):

| Asset | What it is |
|---|---|
| `debug-mate-fw-<tag>.zip` | bootloader, partition table, otadata and app with their `flash_args`: an install that **keeps the settings** |
| `debug-mate-fw-<tag>-merged.bin` | one image for address 0x0: a clean install, **erases the settings** |
| `debug-mate-fw-<tag>.elf` | the app's ELF: `dmctl coredump` decodes a crash of this release with it (it fetches it itself) |
| `xiao-console-<tag>.uf2` / `.hex` | a test target for a XIAO nRF52840 in the socket (UART console, current patterns, I2C bus exerciser); copy the UF2 to its UF2 drive (`XIAO-SENSE` or `XIAO-BOOT`) |

None touches the calibration EEPROM. Enter the ROM bootloader (over the stock firmware hold **BOOT**
while connecting USB; with this firmware running `dmctl bootloader`), then:

```bash
port=/dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_<MAC>-if00
unzip debug-mate-fw-<tag>.zip && cd debug-mate-fw-<tag>
uvx esptool --chip esp32s3 -p "$port" --after watchdog-reset write-flash @flash_args
# or a clean install:
uvx esptool --chip esp32s3 -p "$port" --after watchdog-reset write-flash 0x0 debug-mate-fw-<tag>-merged.bin
```

`--after watchdog-reset` matters: a hard reset leaves the S3 in download mode when it got there by
BOOT. The Mate then comes up as `/dev/serial/by-id/usb-*_XIAO_Debug_Mate_*-if00`. Behind a USB 2.0
hub, esptool's watchdog fires while the port is still open, which can wedge the hub's port: from a
checkout, `--after no-reset` followed by `tools/romreset.py "$port"` resets only after the port is closed.

## Rust firmware (experimental)

A port of this firmware to Rust (esp-hal + Embassy, no ESP-IDF) lives on the
[`rust` branch](https://git.rfa.cz/tth-pub/debug-mate-fw/src/branch/rust). Its builds are published as
**pre-releases** (`vX.Y.Z-rust.N`, an app image `debug-mate-fw-rust-<tag>.bin`).
`dmctl update --rust --check` checks the latest Rust prerelease and `dmctl update --rust` installs it.
`dmctl update` selects the stable C release. Use `dmctl update --force` to return to C even if its
version is older. To install a local Rust app image, use `dmctl update debug-mate-fw-rust-<tag>.bin`.

The Rust XIAO nRF52840 console is published separately as `xiao-console-rs-<tag>.uf2` and
`xiao-console-rs-<tag>.hex`. See [XIAO console installation and UART settings](docs/USAGE.md#rust-xiao-console).

The same Mate and test XIAO, measured 2026-12-11 through a USB 2.0 hub by `tools/fwcompare.py --release`:
4 rounds alternating the released builds C v0.4.0 and Rust v0.4.0-rust.1 (5 min at rest and 5 min
streaming each at backlight 5 % on the menu page, then the performance parts of the bench). The power
rows read a USB meter in front of the Mate. The UART rows come from the bench's `display5m` part (a
XIAO ESP32-S3 streaming the display protocol at 5 Mbaud, the PC reading the CDC port). Without a hub,
some USB 3 controllers make every request over EP0 about ten times slower for both firmwares
([USAGE](docs/USAGE.md#updates-crashes-and-troubleshooting)).

| Metric | C | Rust | Unit | Note |
|---|---:|---:|---|---|
| Power, idle | 102 | 98.4 | mA | whole Mate, backlight 5 %, menu page, 4 × 5 min each |
| Power, streaming samples | 103 | 98.6 | mA | `dmctl stream` running, 4 × 5 min each |
| Sample stream | 4577 | 4997 | S/s | no frame lost in either |
| INA228 sampler, idle | 4695 | 5000 | S/s | median |
| INA228 sampler, I2C sniffer on | 4555 | 4994 | S/s | median; minimum 4431 vs 4981 |
| SWD read | 160 | 193 | KiB/s | OpenOCD `dump_image` of 256 KB nRF52840 flash |
| Firmware update, receiving | 155 | 146 | KB/s | the other build's image: 767 KB in 5.0 s, 1043 KB in 6.2 s |
| Firmware image | 1043 | 767 | KB | |
| UART at 5 Mbaud, 250 KB/s from the board | 244 | 245.5 | KiB/s | to the PC through the CDC port, no loss |
| UART at 5 Mbaud, 400 KB/s from the board | 391 | 392.3 | KiB/s | to the PC through the CDC port, no loss |
| UART at 5 Mbaud, 500 KB/s from the board | 488.5 | 489.4 | KiB/s | to the PC through the CDC port, no loss |
| Display protocol frames | 5.4 | 5.3 | s | the bench's display part |
| Screenshot in the display view | 0.25 | 0.30 | s | 142 KB over EP0 |
| Unexpected restarts | 0 | 0 | | |

## Build and flash

```bash
tools/build.sh                 # build (sources the pinned ESP-IDF)
tools/flash.sh                 # build + flash; with this firmware running no BOOT button is needed
make -C tests/native test      # host tests of the pure logic (components/dm_core)
```

Run `make -C tests/native lint-multiplication` to check the native tests for
implicit widening after integer multiplication, as in Gitea's `pr-check`.
Install `clang-tidy` (LLVM 17 or newer) and the host test build dependencies first.

The first flash over the stock firmware is done from the ROM bootloader (hold BOOT while connecting
USB, then `tools/flash.sh`). Before a release, `tools/bench_test.py` runs the hardware regression on
a Mate with a test XIAO.

## Repository layout

| Path | What |
|---|---|
| `main/` | firmware: drivers, USB composite (CDC + CMSIS-DAP + sample stream), UI, remote requests |
| `components/dm_core/` | pure logic without ESP-IDF (current conversion, statistics, UI state, protocols, simulated sensors), host-tested |
| `components/cmsis_dap/` | ARM CMSIS-DAP core (Apache-2.0) + the ESP32-S3 port |
| `tests/` | host unit tests of `dm_core` (`tests/native`) and of the host tools (`tests/tools`) |
| `tools/` | `dmctl.py` (CLI), `dmtui.py`, `dmplot.py`, `dmdisplay.py`, `web/` (Web UI), `bench_test.py`, build / flash scripts, `xiao-console/` (test target) |
| `skills/` | the skill for coding agents |
| `docs/` | `USAGE.md` (the guide), `CLI.md` (every command), `HARDWARE.md` (the hardware, verified from the schematic), `DISPLAY.md` (the display protocol) |
| `AGENTS.md` | conventions and architecture notes for contributors (and coding agents) |

## Issues and contributions

The public repository is [git.rfa.cz/tth-pub/debug-mate-fw](https://git.rfa.cz/tth-pub/debug-mate-fw), mirrored to GitHub
([TeTeHacko/debug-mate-fw](https://github.com/TeTeHacko/debug-mate-fw)): please use the GitHub mirror
for issues and pull requests. Both are generated from the development repository: accepted changes
are applied there and come back with the next update.

## License

Apache License 2.0 — see `LICENSE` and `NOTICE` (third-party parts and their licenses). No code from
the stock firmware is included; the current conversion is a reimplementation verified against hashes
of the stock outputs.
