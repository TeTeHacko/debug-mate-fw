# Using the Debug Mate with this firmware

What the device does page by page, how to wire things to it and how to drive it from the PC.
Screens: see the README. Hardware details: `docs/HARDWARE.md`.

## Controls

One grammar on every page:

| Input | Meaning |
|---|---|
| wheel | browse at the current level: pages, views, history, rows, values (a right turn is next / down / higher) — never leaves the page |
| click | act on what is shown or go one level deeper: enter, change, confirm, probe again |
| long press | one level up: back / cancel (in the menu: calibrate the display's rounded corners) |

Everything is also remote: `tools/dmctl.py press cw|ccw|click|long`, `dmctl.py view …`,
`dmctl.py screenshot F.png`, the Web UI (`dmctl.py web`) and the TUI (`dmctl.py tui`).

## Pages

- **Menu:** the port tile (its title is the port's mode), POWER, and the board in the XIAO socket.
- **Port:** the live view; click opens its settings: port (XIAO / Grove), mode (UART / I2C / IO),
  what the mode needs (baud and timestamps, I2C role and device, IO type) and **View** — what the
  live view shows:
  - the mode's own view: the UART log, the **I2C devices** (sniff / device: every device on the
    bus with its values decoded from the traffic — SHT4x / SHT3x, AHT20, BMP280 / BME280 and
    BMP388 (with the calibration the master reads at start-up), INA219 / INA226, DS3231,
    MAX17048; others with their last register), the I2C tester's results, the IO values;
  - **log**: the raw I2C transactions (sniff / device);
  - **logic**: the logic analyzer of the two pins, re-captured on every edge (like a scope's AUTO
    trigger: after a second without an edge it shows the pins as they are); the wheel picks the
    time base (100 µs … 20 ms); under the traces the newest log lines (the sniffer's transactions
    with their meaning, or the UART text).
- **Power:** U / I / P, low power, statistics, graph (click: time base; in the other views click
  starts a new statistics session).
- **Board:** chip, core, memories, firmware, bootloader, SWD IDCODE, device id; the wheel switches
  to the **pins** view (a XIAO nRF52840 drawn as it sits in the Mate, USB to the left).

## The two ports

The Mate's two bridge pins go through a switch either to the XIAO socket or to the Grove connector:

| Port | Pin 1 (ESP IO44) | Pin 2 (ESP IO43) | Supply | Notes |
|---|---|---|---|---|
| XIAO | D6 | D7 | the target's own 3.3 V | a foreign board's pins: only UART, passive IO levels, the I2C sniffer and (explicit) an emulated I2C device |
| Grove | pin 1, yellow (SCL / RX / signal) | pin 2, white (SDA / TX) | **5 V**, always on | a BSS138 level shifter with **10 kΩ pull-ups to 5 V** on the module side |

**Grove is 5 V.** Use Grove modules (they have their own regulator and level shifter). A bare
3.3 V breakout (SHT41, BMP388, …) on the Grove port gets 5 V supply and 5 V pull-ups. Never wire a
target pin to the Grove connector for the same reason. 3.3 V sensors belong on the target's I2C bus
(XIAO header D6 / D7, 3V3, GND), where the Mate can sniff or join it.

The Grove pins have no ADC: an analog module (soil moisture, potentiometer, light) only reads as a
logic level.

## Port modes

### UART

The USB CDC port is the bridge (`/dev/serial/by-id/usb-*_XIAO_Debug_Mate_<MAC>-if00`). Baud from
the settings, `dmctl.py baud N|auto`, or the host's line coding. The Mate keeps a scrollback
(`dmctl.py log -n 50 --ts`) and can send without the CDC port (`dmctl.py send TEXT`).

### I2C

| Role | Port | What it does |
|---|---|---|
| master | Grove | the **tester**: bus check (+ recovery of a stuck SDA), scan 0x08–0x77, identification and one real measurement each of SHT4x / SHT3x, AHT20 / DHT20, BMP388 / BMP390, BMP280 / BME280, MAX17048; when nothing answers it retries with SDA / SCL swapped and says so. Raw transactions: `dmctl.py i2c read 0x77 0xD0 1`, `dmctl.py i2c write 0x44 0xfd` |
| sniff | both | logs every transaction of the bus (`0x40 W 00 \| R 41 27`, `0x38 R NACK`) and who answers / stopped answering; nothing is driven |
| device | both (XIAO: explicit) | the Mate answers as one **simulated sensor** with the values you set, the sniffer keeps logging (below) |

Which pin is SCL the sniffer finds from the traffic (the clock has twice the edges of the data
line): a board with SDA on D6 / pin 1 is decoded the other way round, the log says so and the
devices view shows `SCL = D7`; the emulated device follows it.

**Pull-ups:** on the XIAO port in I2C / IO the port row also offers **XIAO+PU** — the Mate's
internal pull-ups (~45 kΩ) on D6 / D7 for a bus whose own are weak or missing (a target master
with only its chip's internal pull-ups and sensors without their own: slow edges, sensors that
miss their address, "answers" from addresses nobody has). Also `dmctl.py port … --pullups on`,
the Web UI's port card, `/pullups on` in the TUI; kept over a restart. Real 4.7 kΩ resistors to
3V3 are still the fix; Grove has 10 kΩ to 5 V on its module side and no such option.

The sniffer also reads both pins as a UART (115200 8N1): what a board says there at boot — an ESP's
ROM banner on D6, a `FW-ID:` line — is logged (`D6> …`) and identifies the board, while nothing
is driven. A board that uses D6 / D7 for something else after boot (outputs, a bus) is safe
to watch this way; the UART mode would drive D7.

The sniffer samples at 4 MS/s: fine for 100 kHz buses; 400 kHz works but with less margin. A sensor
that "stopped answering" after rewiring is unplugged, unpowered or has SDA / SCL swapped — on a bus
the Mate does not drive it cannot test the wiring itself.

### IO

Pin 1 / pin 2 as plain IO:

| Type | Port | |
|---|---|---|
| levels | both | level, rising edges, frequency of both pins (passive) |
| DHT | Grove | a DHT11 / DHT22 on pin 1, every 2 s |
| ultrasonic | Grove | a Grove ultrasonic ranger on pin 1 (distance in cm) |
| output | Grove | pin 1 open drain: low driven, high by the module's pull-up; the wheel in the live view (CW high, CCW low) or `dmctl.py io output --set 0\|1` |

### The simulated I2C device

The I2C role **device** makes the Mate one of these, answering a master on the port's bus the way
the chip does (register pointer, auto-increment, commands, reset, CRCs, calibration) with values set
from the PC — for developing or checking a driver without the sensor in hand:

| `dmctl.py i2c device …` | Addresses | Values (options) |
|---|---|---|
| `ds3231` | 0x68 | the time is this PC's (set at every call); `--temp` |
| `aht20` | 0x38 | `--temp --rh` |
| `sht4x` | 0x44-0x46 | `--temp --rh` (measure commands, serial number) |
| `bmp280` / `bme280` | 0x77, 0x76 | `--temp --press` (hPa) / + `--rh`; forced and normal mode |
| `bmp388` | 0x77, 0x76 | `--temp --press`; PWR_CTRL forced and normal mode |
| `ina226` | 0x40-0x4F | `--volts` (bus) `--current` (A) `--shunt` (Ω); current and power follow the CALIBRATION the master writes |
| `max17048` | 0x36 | `--volts` (cell) `--soc` (%) `--rate` (%/h) |
| `pcf8574` | 0x20-0x27, 0x38-0x3F (A) | `--inputs` (what pulls the pins low outside, e.g. `0xF0`); a read is the written latch & inputs |

`--at 0x76` picks the address (another kind starts at its default), values not given stay; on the
Mate the port's Mode page switches the kind. The Bosch sensors carry a fixed plausible calibration
and the raw values that compensate to what you set; the sniffer decodes the traffic, so its view
shows what the master really got. Only one device at a time (the ESP32-S3 has one free I2C
controller), and it stretches SCL for a moment at each address byte (most masters wait for it).

## Logic analyzer

The port's two pins (XIAO D6 / D7 or Grove pin 1 / pin 2) sampled at 4 MS/s, in any port mode
(nothing is driven for it): up to 0.5 s into the Mate's PSRAM, starting at once, on any edge or on
an I2C START, with the 16 ms before the trigger.

- Display: the port's View → logic.
- Web UI: the Logic analyzer card — both traces, the I2C decoded above them, wheel = zoom,
  drag = move. `http://localhost:8080/#la` captures at once.
- `dmctl.py la --trigger start --ms 50 -o cap.vcd --i2c` (the VCD opens in PulseView / GTKWave).
- TUI: `/la [edge|start|now]` writes `la-HHMMSS.vcd` and lists the I2C transactions.

The sampling is continuous (no gaps): samples are only lost when the Mate falls a quarter of a
second behind (a busy CPU), and the I2C devices view then says how often ("overruns").

## The board in the XIAO socket

`dmctl.py board [--probe] [-v]` and the BOARD page: SWD reads only (the core keeps running). ESP
XIAOs are recognized from their UART boot log when the bridge listens on the XIAO port while they
boot (or the port is an I2C sniffer, which decodes the same text passively); any firmware can
identify itself with a line `FW-ID: <name> <version>` on its UART. On an
nRF52 the firmware version is looked for only in the application the Nordic MBR starts: an image
flashed at 0x0 without the MBR shows as `own image at 0x0 (no MBR)` (an older firmware it did not
erase may still lie in the flash above it).

`dmctl.py pins [--watch]` / the pins view: which peripheral owns each D-pin of a XIAO nRF52840,
direction, pull and level. Every read powers the target's debug domain up for a moment (~1 mA more
meanwhile, System OFF only emulated): current measured while the pins view is open or `--watch`
runs is not the target's own.

## Troubleshooting

- `dmctl.py diag`: the reason of the last reset (panic, watchdog, brownout, …).
- After a crash: `dmctl.py coredump` — the firmware keeps a core dump of it in flash; this shows the
  panic reason, the task and its backtrace as functions and source lines (with the release's ELF,
  fetched by its SHA, or `--elf` of your build), `-o core.bin` saves the whole dump for
  `esp-coredump info_corefile --core-format raw -c core.bin <app.elf>`, `--erase` clears it. A Mate
  installed before v0.3.0 has no `coredump` partition yet: install a release once through the ROM
  bootloader (README).
- `dmctl.py update` says the firmware cannot update itself over USB: it is older than v0.3.0 —
  install a release once through the ROM bootloader (README, *Install a release*). An update that
  fails half-way leaves the running firmware as it was; just run it again.
- No UART text: port XIAO vs Grove, the baud (`dmctl.py baud auto` while the target talks), the
  mode (I2C / IO take the pins off the UART).
- I2C tester says "bus stuck": a line held low — a crashed device mid-transfer (the tester
  already tried 9 clocks) or a module without supply.
