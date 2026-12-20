# Using the Debug Mate with this firmware

A guide by task: what the Mate can do for you, where to find it on the device, in the Web UI and in
`dmctl`. Every command with all its options: [`CLI.md`](CLI.md). The hardware: [`HARDWARE.md`](HARDWARE.md).

- [Getting around](#getting-around) — the wheel, the pages, [the pictograms at the bottom of the
  menu](#what-the-pictograms-at-the-bottom-of-the-menu-mean), driving it from the PC
- [Measuring power](#measuring-power) — current, voltage, statistics, graphs, the sample stream
- [Talking to the target: the UART bridge](#talking-to-the-target-the-uart-bridge)
- [Flashing and debugging: SWD](#flashing-and-debugging-swd)
- [The two ports and their modes](#the-two-ports-and-their-modes) — I2C tester, sniffer, simulated
  sensors, IO, the logic analyzer
- [The board in the XIAO socket](#the-board-in-the-xiao-socket) — chip, firmware, pin state
- [Sharing the Mate between sessions](#sharing-the-mate-between-sessions) — the lock for agents and scripts
- [Updates, crashes and troubleshooting](#updates-crashes-and-troubleshooting)

`dmctl` below is `tools/dmctl.py` (or `dmctl` on the PATH after `tools/install-agent.sh`, which also
installs its bash tab completion: commands, options, their choices, files; zsh: `eval "$(dmctl
completion zsh)"` in `~/.zshrc`).

## Getting around

One grammar on every page:

| Input | Meaning |
|---|---|
| wheel | browse at the current level: pages, views, history, rows, values (right = next / down / higher) — never leaves the page; every detent is one step, the decoder re-synchronises when the wheel rests |
| click | act on what is shown or go one level deeper: enter, change, confirm, probe again |
| long press | one level up: back / cancel (in the menu: opens **Settings**) |

The pages:

- **Menu:** the port tile (its title is the port's mode), POWER and the board in the XIAO socket (wheel
  order: Port, Power, Board).
- **Port:** the live view of the port's mode; a click opens **Settings** (below); a long press there goes back
  to the live view, another one to the menu.
- **Power:** U / I / P, low power, statistics, graph.
- **Board:** chip, firmware, bootloader; the wheel switches to the **pins** view (below).
- **Settings** (from the port's live view, a long press in the menu, `dmctl view prefs`): one list for everything adjustable on the Mate.
  Every row works the same: the wheel moves over the rows, a click enters the row's value (shown as
  `< value >`), the wheel changes it, a click confirms and leaves it, a long press leaves it too. The list scrolls
  when it is longer than the screen (the selected row stays in the middle where it can); the title, the
  firmware's version (small, dim, under the last row) and the hint stay. The list is finite: the wheel stops on the first
  and the last row. It opens on the port: port (XIAO / Grove), mode (UART / I2C / IO), **Pull-ups** (XIAO port in I2C / IO only), what the mode needs
  (**Baud**, I2C role and device, IO type), **View** (the mode's own view, the raw **log**, or **logic**: both
  pins live with the newest transactions) and what that view needs (the UART log's **Timestamps**, the display
  view's **Fit**). The port's rows apply on the click, so a passing value never drives the
  target's pins; a long press while editing one cancels it. While the baud rate is edited the back LEDs show the
  cursor. **Timestamps** and **Fit** are runtime UI options: `dmctl timestamps on|off` and `dmctl fit fill|inside` set or
  print them too (not saved; off / fill again after a restart). Then the common rows, which apply while the wheel
  turns (saved after 2 s): **Backlight** (5 … 100 %, in steps of 5; a value set by `dmctl backlight` or the Web UI is
  rounded to the nearest step), **Screen saver** (never / 1 / 5 / 10 / 30 min), **Back LEDs** (on / off),
  **Rotation** (0° / 180°), **Corner radius** (2 … 120 px, see below), **Boot screen** (Menu / Power / Port / Last)
  and **Wheel** (Normal / Inverted: the physical wheel detents only; `dmctl press` / `INPUT` stay literal; the same
  stored value as `dmctl wheel` and the Web UI's Wheel setting; saved after 2 s and restored after a restart). The
  Wheel row is appended last, so the existing row numbers stay as they were. The Rust firmware adds a read-only
  **About** row after it: selected, it opens over the list into the firmware's version, the commit it was built
  from, the Mate's serial number (its MAC), the hardware layer and the uptime; a click does nothing there, and a long
  press goes back once the button has stayed released for 1.5 s.
  `dmctl view prefs` opens the list on
  Backlight, `dmctl view settings N` on row N (the port's rows come first), `dmctl view` prints the active page /
  subview and, on newer firmware, the runtime UI options and stored Power view. A long press on the list goes back to
  where it was opened from: the menu after a long press there (which opens it on the first row), the port's live view
  after a click there or a view picked from the PC.

### Screen saver and the LEDs on the back

After the set time (default 10 min) without a wheel turn, click or long press on the Mate the backlight dims to
its minimum (5 %, not off: a dim picture shows it is alive; the saved brightness is not changed). The first touch
only wakes it and does nothing else. Remote requests (`dmctl`, the Web UI, the TUI, `dmctl press`) do not keep it
awake, so a polling Web UI does not hold it lit; `dmctl wake` (or the Web UI's Wake) does. A dark Mate
(`dmctl backlight 0`) stays dark whether it is dimmed or not, and screenshots work while dimmed.

The LEDs on the back (seen from behind: the 22 indicator LEDs in nine groups under the printed baud numbers, and
the 14 LEDs of the line under the scale) show, outside the Power page and the baud edit:

- the **set rate**: its group lights steadily (every rate above 921600 lights the last group);
- the **rate the board really sends**, when it is known (measured by the auto-baud) and falls in another group:
  that group **blinks** (250 ms on / off). It is forgotten when the set rate changes or the port leaves UART mode;
- **UART activity** on the line: lit for ~60 ms after a byte moved in either direction, off without traffic.

On the Power page the scale is the current's bar graph (the line stays lit), while the baud rate is edited in
Settings the cursor and the line blink at 1 Hz. **Back LEDs off** (saved) turns all of them off on every page.

### Corner radius and the boot screen

**Corner radius** is the radius of the rounded-corner mask, the same value as `dmctl corner`. While its value is
edited the red calibration frame is drawn over the page: turn the wheel until the frame follows the visible edge
of the glass or the enclosure's cut-out (the frame is also what `dmctl pattern <radius>` shows). The radius is
stored when the edit ends. (A long press in the menu opens Settings on its first row; the corner calibration is
the Corner radius row.)

**Boot screen** is the page shown after the boot splash: **Menu** (the default), **Power**, **Port** (its live
view) or **Last**, the page the Mate was on when the settings were last saved (Menu, Power, Port or Board; the
Settings page counts as Port). `dmctl boot [menu|power|port|last]` sets or prints it.

### Display rotation

**Rotation** 180° (Settings, `dmctl rotate 180`, the Web UI; saved) turns the picture for a Mate mounted upside
down. The display controller does it (its scan direction and the window position), so nothing else changes:
screenshots, the corner calibration and `dmctl press` stay as they are, and the wheel still turns clockwise =
the next value. It applies at once and also to the boot splash after the next restart. The one picture that
shows a physical arrangement, the Board page's **pins** view (the XIAO as it sits in the socket), is drawn
turned with the rotation: with the Mate upside down the USB connector is on the right and the top row of pins
at the bottom, as the hardware stands. Only positions turn, the text stays upright; the other views (the
logic analyzer's lanes, the IO values) are not arrangements and stay.

### What the pictograms at the bottom of the menu mean

They show what the PC does with the Mate right now: each one while it lasts (a request counts for
3 s), always in this order. With everything at once the line reads:

<img src="img/pcbar/line.png" alt="the menu's status line with every pictogram on">

| | The PC … |
|---|---|
| <img src="img/pcbar/usb.png" width="28" alt="usb"> | has the UART bridge's serial port open (a terminal, `dmctl display`, the Web UI's board display) |
| <img src="img/pcbar/poll.png" width="28" alt="poll"> | reads the state: status, measurements, graph, port view, diagnostics (`dmctl status`, the Web UI, the TUI) |
| <img src="img/pcbar/screen.png" width="28" alt="screen"> | uses the Mate's own screen: screenshot, wheel / button, page, calibration pattern |
| <img src="img/pcbar/log.png" width="28" alt="log"> | reads the target's UART output (`dmctl log`, the Web UI's or TUI's log) |
| <img src="img/pcbar/type.png" width="28" alt="type"> | sends text to the target (`dmctl send`, a console) |
| <img src="img/pcbar/set.png" width="28" alt="set"> | changes a setting: port, mode, baud, pull-ups, backlight, a statistics reset |
| <img src="img/pcbar/bus.png" width="28" alt="bus"> | works the bus: I2C transactions, the simulated sensor, an IO output |
| <img src="img/pcbar/la.png" width="28" alt="la"> | runs the logic analyzer |
| <img src="img/pcbar/board.png" width="28" alt="board"> | probes the board in the socket or reads its pins (not the summary every status poll reads) |
| <img src="img/pcbar/ota.png" width="28" alt="ota"> | updates the firmware, with its progress (`47 %`) |
| <img src="img/pcbar/crash.png" width="28" alt="crash"> | reads the crash core dump (`dmctl coredump -o`), erases it or crashes the Mate on purpose (not the summary every status poll reads) |
| <img src="img/pcbar/stream.png" width="28" alt="stream"> | receives the raw sample stream (`dmctl stream`, `dmctl plot`) |
| <img src="img/pcbar/swd.png" width="28" alt="swd"> | debugs over the SWD probe (OpenOCD, pyOCD, probe-rs; until 1 s after its last packet), with its throughput from 1 KiB/s (`140 KiB/s`) |

Nothing at the bottom: no program on the PC talks to the Mate. (The pictures are drawn from the
firmware's own font by `tools/gen_pcbar_icons.py`.)

Before the pictograms, an icon says **who** talks to the Mate:

| | Client |
|---|---|
| <img src="img/pcbar/client-android.png" width="28" alt="android"> | the Android app |
| <img src="img/pcbar/client-pc.png" width="28" alt="pc"> | `dmctl` on a PC: a command, `dmctl web` or `dmctl tui` |

A client introduces itself when it opens the Mate (vendor request `CLIENT`, `dm_remote.h`) and the
long-running ones (the app, `dmctl web`, `dmctl tui`) repeat it every 2 s; the icon goes 6 s after
the last one, so a single `dmctl` command shows it for 6 s. An older client that does not introduce
itself shows no icon; an older firmware ignores the request. It is informational only: any program
can claim any kind.

### Driving it from the PC

From the PC everything works without touching the Mate:

| | |
|---|---|
| `dmctl web` | the Web UI on http://localhost:8080/: power, graph, UART log + console (clean text with hidden display frames, Show raw ASCII/Hex), port modes, the simulated sensors, the logic analyzer (cursors, PNG/VCD export), the board and its pins, a Mate screenshot, the board's own picture, settings, firmware update |
| `dmctl tui` | a full-screen terminal UI: power, a current sparkline, the UART log and a console (Mate commands start with `/`, `/help`; `/wheel normal\|inverted`, `/loopback on\|off` or `/loopback` to read) |
| `dmctl status [--json]` | one line of everything; `--json` is what the Web UI gets |
| `dmctl press cw\|ccw\|click\|long`, `view [which] [timebase]`, `screenshot F.png` | the wheel (literal), the pages (no value prints the active page/subview, runtime UI options and stored Power view) and the screen remotely |
| `dmctl leds on\|off`, `dmctl backlight 0\|5-100` | the LEDs (all 16 outputs: the ones under the board and the baud / bar-graph groups) and the display backlight, off or on |
| `dmctl saver [off\|1\|5\|10\|30]`, `dmctl leds back [on\|off]`, `dmctl rotate [0\|180]`, `dmctl boot [menu\|power\|port\|last]`, `dmctl wheel [normal\|inverted]`, `dmctl wake` | the screen saver's idle minutes, the back LEDs, the display rotation, the boot screen and the physical wheel direction (all saved; no value = print), and a remote wake (restarts the idle timer, brightens the display) |
| `dmctl timestamps [on\|off]`, `dmctl fit [fill\|inside]`, `dmctl loopback [on\|off]` | the runtime UART timestamps and display-fit UI options (no value = print; not saved) and the UART loopback self-test (no value = print the actual state on newer firmware) |

The Web UI has the Android app's tabs. On wide screens **Workbench** shows Power (readings, the
rolling 1 / 10 / 60 s graph and statistics) beside the UART log and console; on narrow screens they
are separate **Power** and **UART** tabs. **Display** has the board's own frames and the Mate
screenshot, **Port** holds the port routing, the I2C simulator, IO modes, the logic analyzer and
(lower) the board in the XIAO socket with the XIAO pinout SVG (pin states, labels, zoom), and
**Mate** the device preferences and firmware update.

The Power readings show the Mate's smoothed display values (200 ms means with the same display
filter) when the host sample stream is available. The Power graph supports **Hold** (freezes the
whole Power page — values, statistics and graph — while sampling, the stream and the measurement
keep running; the live stream line stays visible), **Log**, **Lock range**, a manual linear range
and two time cursors. The Statistics card adds a host measurement window from the sample stream
(Start / Stop / Reset; min, max, average and RMS of current, voltage and power, charge mAh, energy
mWh, duration); Reset also calls the firmware's `reset-stats`. Current conversion (Stock / Raw) is
here too. On a firmware without the host sample stream the page falls back to the firmware chart
and firmware-only statistics.

The UART log reads the Mate's live CDC stream: display protocol frames (Doom) are hidden by default
and counted in a hint; **Show raw** shows every byte including display frames as **ASCII** (like the
Mate scrollback) or **Hex** (8 bytes per line, offsets, ASCII column, last 8 KiB). The console has
one scroll area with **Follow output** that pauses on a manual scroll and resumes at the bottom.

The Mate settings are grouped as **Display** (Backlight transient switch, Brightness slider, screen
saver) and **Mate UI preferences** (Back LEDs, Rotation, boot page, Wheel, UART timestamps, Display
fit, Corner radius); under **Advanced** is the transient **LED output** switch (`dmctl leds`).

The Web UI server only answers requests whose `Host` is its own address and port, and only accepts changes (every
POST) that carry its own `Origin` and an `X-Dmctl` header, so another web page open in your browser (also by DNS
rebinding) can neither read nor change the Mate; it never sends CORS headers. Scripts use the `dmctl` CLI, not the
Web UI's HTTP API.

A dark Mate (`dmctl leds off`, `dmctl backlight 0`) is for a camera or a dark room: the display keeps
running and `screenshot` still works. Nothing of it is saved (a restart starts lit); a wheel turn,
a click or a long press on the Mate lights everything again, and `dmctl backlight N` brings the
backlight back. Older firmware answers "a newer firmware is needed".

All of them go through USB vendor requests, so they work beside a terminal on the UART port and
change no baud rate. Several Mates: `--serial <MAC>`.

## Measuring power

The Mate measures the current into the target and its supply voltage with an INA228 and three
shunts that the hardware switches by itself (µA / mA / A range), ~4.7 thousand samples a second,
each converted with the unit's own calibration.

| On the device (POWER) | |
|---|---|
| U / I / P | smoothed for reading, 5 updates a second; click = **HOLD**: the shown values freeze (a copy of the readout at the click, `HOLD` beside the status line), a second click releases; the wheel, a long press or a view picked from the PC releases it too. Sampling, statistics and the stream go on |
| low power | mA and µA of the same value; click = HOLD, as above |
| statistics | average / min / max current, max power, charge (Ah), energy (Wh), time — from every sample, a *measured window*: it runs from entering the page (`RUN`), a click stops it and freezes every number (`STOP`; more samples change nothing), the next click starts a new window. The hint line says what the click does (`click = stop` / `click = new`). A stopped window stays on screen through other views, leaving the page and coming back, until the next click. `dmctl reset-stats` starts a new running window. The click no longer resets anything on U / I / P and low power |
| graph | log-scale current, 2.4 s … 5 min (click = time base); the 36 LEDs show a log bar graph |

On the PC:

- `dmctl status` — U, I, P, range, charge, energy, sample rate.
- `dmctl stream --csv run.csv --duration 60` — every sample with its µs timestamp, range and flags;
  `--plot` prints `current_mA,voltage_V` lines for SerialPlot / gnuplot.
- `dmctl plot --duration 10 -o run.png` — record and render a PNG (log current with its min/max
  envelope, voltage).
- The Web UI's graph and statistics; the TUI's sparkline.

Things to know:

- **Range hint:** the hardware stays in the mA range after a load above ~7.4 mA until the target is
  unplugged; µA readings there are ~±20 µA noisy. The display, the Web UI, the TUI and `dmctl
  status` say so.
- **Conversion:** by default the INA228's own current (against reference resistors more accurate at
  low currents); `dmctl comp stock` switches to the stock firmware's per-unit EEPROM compensation,
  bit-identical to stock.
- **SWD and the pins view cost current:** every SWD read powers the target's debug domain for a
  moment (an nRF52 draws ~1 mA more and its System OFF is only emulated) — measure without them.
- The calibration EEPROM is only ever read.

## Talking to the target: the UART bridge

The Mate's USB serial port (`/dev/serial/by-id/usb-*_XIAO_Debug_Mate_<MAC>-if00`) is a bridge to
the target's UART — on the XIAO socket (target TX on D6, RX on D7) or on the Grove connector
(`dmctl target xiao|grove`). Lossless up to 921600 Bd; up to 5 Mbaud for bursts such as the display
protocol (see the view `display`).

- **Baud:** the port settings (4800 … 5 000 000; above 921600 the last baud LED stays lit), `dmctl baud 115200`, the serial program's own setting, or `dmctl baud
  auto` — measured while the target talks.
- **It sets itself up:** when what arrives is mostly neither text nor display packets (the UART at a
  rate the board does not send), the Mate measures the board's rate and switches to it by itself, and
  says so in the log (`[Mate] undecodable bytes at 115200 Bd: the board sends 1000000 Bd`); at most
  every 10 s, and a binary protocol at the right rate is left alone. When the board starts sending the
  [display protocol](DISPLAY.md), the port's view switches to **display**; when its frames stop and
  text comes again, back to the view it had. A view or rate picked by hand afterwards stays.
- **Scrollback:** the Mate keeps the last 20 000 lines with timestamps, whether or not the PC listens:
  the display (wheel = history), `dmctl log -n 50 --ts [-f]`. The Web UI's UART console reads the
  live CDC stream instead (display frames hidden; Show raw for every byte).
- **Sending** without opening the serial port: `dmctl send "help"`, the Web UI's or TUI's console.
- A firmware can name itself for the Mate with a line `FW-ID: <name> <version>`; ESP boards are
  recognized from their boot log (see the BOARD page).

### The board's own picture: `dmctl display`

A board can draw on the PC's terminal through the bridge: it sends frames in the
[display protocol](DISPLAY.md) (COBS packets: a palette, 8-bit pixels, "frame done") over its UART, and
`dmctl display` shows them — every cell a "▀" with two pixels in true colour — and sends the PC's keys
back as key presses and releases. The board's plain log lines between the packets show in the status line.

```bash
dmctl display --demo                # a test pattern without hardware: the arrows move a box
dmctl display                       # the board in the XIAO socket (XIAO + UART, at the Mate's UART rate)
dmctl display --port /dev/serial/by-id/usb-…-if00   # a board on its own USB port, the Mate not used
```

**On the Mate's own screen:** in UART mode the port has a **display** view — the Mate switches to it by
itself when the board's frames arrive, at the board's rate measured by itself too (above); by hand:
Port → View → display, or `dmctl view display`: the board's frames fill the screen while the PC still gets the same bytes, so the
terminal and the Mate can show them at once. The wheel holds Keypad 4 / 6 (KP Left / Right) down while it turns (Doom turns smoothly, or moves through its
menu), a click is the board's key
(Enter + Ctrl: select in Doom's menu, fire in Doom); a long press leaves the board's picture for the menu (Port
there brings it back; the C firmware goes to the settings first, the next long press to the menu).
The **Fit** row (in place of Timestamps) switches between filling the screen and fitting the picture inside the enclosure's rounded corners (the calibrated corner radius), so a status bar at the picture's edge is not cut off.

<table>
<tr>
<td width="296" valign="top"><img src="img/port-display.png" alt="display view" width="296"><br>Doom on a XIAO ESP32-S3 in the display view (320×200 at 5 Mbaud)</td>
<td width="296" valign="top"><img src="https://git.rfa.cz/tth-pub/debug-mate-fw/releases/download/latest/screen-port-display-settings.png" alt="display settings" width="296"><br>Its settings: Fit, View</td>
</tr>
</table>

Keys: in a terminal with the kitty keyboard protocol (kitty, foot, WezTerm, Ghostty; not inside GNU
Screen / tmux) every press and release, Ctrl / Shift / Alt too. Elsewhere under X11 (any terminal, GNU Screen
included) the viewer reads the keyboard from the X server — exact presses and releases, Ctrl alone too — while
the terminal's window has the focus (`--keys x11`, automatic when `DISPLAY` is set); without X a key counts as
held while its auto-repeat comes (`--keys legacy`, `--hold` for the first repeat's delay). `--colors 256` for terminals without
true colour. It takes the Mate's lease itself while it runs (none to type when the Mate is free).
Ctrl+C quits and releases every key. The frames pass through the Mate's scrollback as
binary lines, so `dmctl log` shows noise meanwhile.

**In the Web UI** (`dmctl web`): open **Display**. The **Board display** card draws the frames at full resolution in a
canvas (the aspect from the board's HELLO, fps and lost frames shown). **Start** switches the Mate to
UART mode on the chosen port (XIAO / Grove), opens its CDC port at the Mate's current UART rate and
takes the Mate's lease for as long as the panel runs (the session's, if `dmctl web` got `--lock` /
`DMCTL_LOCK`; refused while someone else holds it); **Stop** (or closing the page) releases the port,
the lease and any key still held. Click the picture to focus it: the browser's key presses *and*
releases go to the board (arrows, letters, digits, Enter, Esc, Space, Tab, Backspace, Ctrl / Shift /
Alt, F1–F12, `-` `=` `,` `.`), and every held key is released when the picture loses focus. Only one
program can read the Mate's CDC port, so `dmctl display` and the panel exclude each other.
The Web UI's UART console and raw view share the board display's CDC reader while the panel is
running. You can send commands and read replies from the same UART target while the picture updates.

![Web UI board display](img/web-board-display.png)

## Flashing and debugging: SWD

The Mate is a CMSIS-DAP v2 probe (~140 KiB/s) for the SWD targets in the XIAO socket (XIAO
nRF52840, SAMD21, RP2040 / RP2350, RA4M1, MG24 — not the ESP32 XIAOs, they have their own USB-JTAG).
`dmctl swd` runs the OpenOCD shipped with ESP-IDF
with the Mate's config, under the [lease](#sharing-the-mate-between-sessions) for its whole run:

```bash
dmctl swd "mdw 0x10000060 2"                        # commands: init, these, shutdown
dmctl swd "reset halt" "program fw.hex verify" "reset run"
dmctl swd                                           # a server: GDB on :3333, telnet on :4444
# then: arm-none-eabi-gdb firmware.elf -ex "target extended-remote :3333"
dmctl swd --target rp2040 "…"                       # another target (target/<name>.cfg)
```

On an nRF52 it powers the debug domain down again at the end (otherwise the target draws ~1 mA more
until it is power-cycled; `--keep-debug` leaves it). By hand it is

```bash
ocd=(~/.espressif/tools/openocd-esp32/*/openocd-esp32); O="${ocd[-1]}"
"$O/bin/openocd" -s "$O/share/openocd/scripts" -f tools/openocd/debug-mate.cfg \
  -f target/nordic/nrf52.cfg -c "adapter speed 4000"
```

Several probes connected: `dmctl --serial <MAC> swd …` (by hand `-c "adapter serial <MAC>"`). `adapter speed` goes after the target's
cfg (it sets its own); 4 MHz is the fastest. A hardware reset through nRESET: `-c "reset_config
srst_only srst_nogate"` (the target must enable pin reset). While OpenOCD has the probe, the Mate's
own board identification waits.

## The two ports and their modes

The Mate's two bridge pins go through a switch either to the XIAO socket or to the Grove connector:

| Port | Pin 1 | Pin 2 | Supply | What may run there |
|---|---|---|---|---|
| XIAO | D6 | D7 | the target's own 3.3 V | a foreign board's pins: UART, passive IO levels, the I2C sniffer; explicitly the I2C master and a simulated I2C sensor |
| Grove | pin 1, yellow (SCL / RX / signal) | pin 2, white (SDA / TX) | **5 V**, always on | a BSS138 level shifter with **10 kΩ pull-ups to 5 V** on the module side; every mode |

**Grove is 5 V.** Use Grove modules there (their own regulator and level shifter). A bare 3.3 V
breakout or a target pin on the Grove connector gets 5 V. 3.3 V sensors belong on the target's I2C
bus (XIAO D6 / D7), where the Mate can sniff or join it. The Grove pins have no ADC.

The modes (`dmctl port uart|i2c|io [--role …] [--type …]`, the port settings, the Web UI):

| Mode | | Port | What it does |
|---|---|---|---|
| UART | | both | the bridge above |
| I2C | **master** — the tester | Grove; XIAO: explicit ([below](#the-i2c-master-on-the-xiao-port)) | bus check (+ recovery of a stuck SDA), scan 0x08–0x77 with hints, identification and one real measurement each of SHT4x / SHT3x, AHT20 / DHT20, BMP388 / BMP390, BMP280 / BME280, MAX17048; retries with SDA / SCL swapped and says so. `dmctl i2c scan`, `dmctl i2c read 0x77 0xD0 1`, `dmctl i2c write 0x44 0xfd` |
| | **sniff** | both | logs every transaction (`0x40 W 00 \| R 41 27`, `0x38 R NACK`), decodes the known sensors' values, tells who answers and who stopped answering; nothing is driven. `dmctl i2c sniff`, then `dmctl log -f` |
| | **device** — a simulated sensor | both (XIAO: explicit) | the Mate answers as a sensor with values you set, the sniffer keeps logging — [below](#simulated-i2c-sensors) |
| IO | levels | both | level, rising edges and frequency of both pins (passive) |
| | DHT / ultrasonic | Grove | a DHT11 / DHT22 or a Grove ultrasonic ranger on pin 1 |
| | output | Grove | pin 1 open drain (low driven, high by the module's pull-up): the wheel or `dmctl io output --set 0\|1` |

**The sniffer** samples both lines at 4 MS/s continuously (the ESP32-S3's camera peripheral, no
gaps): fine for 100 kHz buses, 400 kHz with less margin. It finds which line is SCL from the traffic
(a board with SDA on D6 is decoded the other way round, the devices view shows `SCL = D7`) and
reads the same samples as a 115200 Bd UART: a board's boot text on D6 (an ESP's ROM banner, a
`FW-ID:` line) is logged as `D6> …` and identifies it — while nothing is driven, unlike the UART
mode. A sensor that "stopped answering" after rewiring is unplugged, unpowered or has SDA / SCL
swapped.

**Pull-ups:** on the XIAO port in I2C / IO the Settings list has a **Pull-ups** row (off / on) right after the
mode — the Mate's internal ~45 kΩ pull-ups on D6 / D7 for a bus whose own are weak or missing (slow edges,
sensors that miss their address, phantom answers). On Grove (10 kΩ on the board) and in UART mode the row is
not shown; the choice is kept meanwhile. `dmctl port … --pullups on`, kept over a restart. `XIAO+PU` is only how `dmctl port` / `dmctl status` print
XIAO with the pull-ups on; the Mate itself shows them in the Pull-ups row of its Settings (the menu tile says just XIAO).
Real 4.7 kΩ resistors to 3V3 are still the fix.

### The I2C master on the XIAO port

The tester also runs on the XIAO port — D6 = SCL, D7 = SDA, or the other way round (when only the
swapped bus answers it uses it that way and says so: `SCL = D7, SDA = D6`), 3.3 V logic straight from
the ESP32-S3 (no level shifter), the Mate's internal pull-ups switched on with it — for two cases:

- **The board in the socket is an I2C slave** (you develop its slave firmware): the Mate scans,
  reads and writes it like a sensor. The board must not be a master on D6 / D7 itself.
- **The socket is empty, a sensor on the header:** its 3V3 pin is dead without a XIAO (only a
  pass-through) — a bare 3.3 V breakout there is unpowered and its pull-ups hold both lines low
  ("bus stuck"). Power it from **5V+** if it has its own 3.3 V regulator, or from another board's
  3.3 V; its ground to the header's **GND (5V−)** — its current then flows through the Mate's shunt
  and the Mate measures the sensor's consumption too (if that other board is powered from the same
  PC, its ground is common through USB; else join the grounds too, which bypasses the shunt).
  **Pull-ups to 3.3 V only**: a breakout pulling up to 5 V would harm the ESP32-S3. Identified and
  measured: SHT4x / SHT3x, AHT20, BMP280 / BME280, BMP388 / BMP390, INA226, MAX17048.

It drives the target's pins, so it is an explicit choice: entering I2C on the XIAO port always
starts as the sniffer, the master comes with `dmctl i2c scan|read|write … --xiao` (or `dmctl port
i2c --role master`, the role row on the device, the Web UI's role select) and is never restored
after a restart. `dmctl i2c read 0x42 0x00 1 --xiao`, `dmctl i2c write 0x42 0x10 0x55 --xiao`.

### Simulated I2C sensors

In the I2C role **device** the Mate is one of these sensors, answering a master the way the chip
does (register pointer, auto-increment, commands, reset, CRCs, calibration) with the values you set —
to develop or check a driver without the sensor in hand. Reads of any length work; the sniffer
decodes what the master really got.

| `dmctl i2c device …` | Addresses | Values |
|---|---|---|
| `ds3231` | 0x68 | the time is this PC's (set at every call); `--temp` |
| `aht20` | 0x38 | `--temp --rh` |
| `sht4x` | 0x44–0x46 | `--temp --rh` (measure commands, serial number) |
| `bmp280` / `bme280` | 0x77, 0x76 | `--temp --press` (hPa) / + `--rh`; forced and normal mode |
| `bmp388` | 0x77, 0x76 | `--temp --press`; forced and normal mode |
| `ina226` | 0x40–0x4F | `--volts` (bus) `--current` (A) `--shunt` (Ω); current and power follow the CALIBRATION the master writes |
| `max17048` | 0x36 | `--volts` (cell) `--soc` (%) `--rate` (%/h) |
| `pcf8574` | 0x20–0x27, 0x38–0x3F (A) | `--inputs` (what pulls its pins low, e.g. `0xF0`); a read is the written latch & inputs |

Example: `dmctl i2c device bmp280 --at 0x76 --temp 31 --press 990`. `--at` picks the address (another
kind starts at its default); values not given stay. Also the Web UI (I2C → device: kind, address,
values), the TUI (`/emu bmp280 21.5 1002`) and the port settings on the device (the kind). One
sensor at a time; it stretches SCL briefly at each address byte (most masters wait).

### The logic analyzer

The port's two pins at 4 MS/s in any mode (nothing is driven for it): up to 0.5 s, triggered at
once, on any edge or on an I2C START, with 16 ms before the trigger.

- Web UI: the Logic analyzer card — both traces with the I2C decoded above them, trigger line, time
  axis, zoom buttons and readout, two **Cursors** A/B (times, levels, Δt), **Save VCD** / **Save
  PNG** (wheel = zoom, drag = move, double-click = all; `http://localhost:8080/#la` captures at
  once).
- `dmctl la --trigger start --ms 50 -o cap.vcd --i2c` — a VCD for PulseView / GTKWave and the
  decoded transactions.
- On the device: the port's View → logic; the TUI: `/la`.

## The board in the XIAO socket

The BOARD page, `dmctl board [--probe] [-v|--json]`: chip, core, memories, firmware and bootloader
versions, read over SWD (read-only; the target keeps running). Recognized firmware versions:
MeshCore builds, the UF2 bootloader, any firmware carrying `FW-ID: <name> <version>`; ESP XIAOs from
their UART boot log (bridge or sniffer on the XIAO port while they boot).

For a XIAO nRF52840 also the **pin state** of D0–D10 — which peripheral owns each pin (UARTE, TWIM,
SPIM, PWM, SAADC, GPIOTE, GPIO), direction, pull and level: the pins view, `dmctl pins [--watch]
[--json]`, the Web UI's **Port** tab (Board in the XIAO socket: pinout SVG with pin states, labels,
zoom and a table).

The **pins view** on the Mate draws the XIAO as it sits in the socket with all eleven pins and the power pins
(5V, GND, 3V3) at once; the values not read yet show a "-", and the first SWD read only fills them in, nothing
moves. Without an nRF52840 on SWD (once the probe has finished) the status line says "needs an nRF52840 on SWD";
a click reads again. The field over 5V / GND / 3V3 is the board's supply as the Power page measures it: line 1
the voltage the Mate gives the board (U), line 2 the current through the board's ground (I), with the Power
page's precision (four digits, an SI prefix) and update rate, "-" when the INA228 does not answer. 3V3 is not
measured; the field uses its space.

A ready-made test target: `xiao-console-<tag>.uf2` from each release for a XIAO nRF52840 (double-tap
RESET, copy it to the UF2 drive labeled `XIAO-SENSE` or `XIAO-BOOT`) — a UART console (`help`), known current patterns (`busy`,
`sleep`, `pulse`, `off`), UART bursts and baud switching, `i2c` (an I2C bus exerciser on D6 / D7
that reads the usual sensors — e.g. the Mate's simulated ones) and `i2cs` (an I2C slave at `0x42`
for testing the Mate's XIAO-port master), `disp [n]` (n frames of a test picture in the
[display protocol](DISPLAY.md): colour bars over a frame counter — put the Mate in its display view
first, `dmctl view display`). More: `i2c [100|400] [long]` (400 kHz, reads of 1-32 bytes),
`i2cs [stretch <us>]` (a slave that stretches SCL, a 00 01 02 … pattern at 0x80), `pwm <hz> [duty]
[d6|d7|both] [seconds]` (a square wave from the crystal on D6 / D7), `rxtest <n>` (counts n lines sent
by the Mate), `rxstat` (UART receive errors and the last bytes with their times; also readable over
SWD at RAM address 0x2003E000) and `clock xtal|rc` (the UART's clock; the default is the internal
oscillator). The commands are listed in `help` and described in `tools/xiao-console/console.c`.

### Rust XIAO console

The Rust prerelease publishes `xiao-console-rs-<tag>.uf2` and `xiao-console-rs-<tag>.hex`.
To install over the XIAO's USB port, double-tap its RESET button and copy the UF2 to the
UF2 drive, labeled `XIAO-SENSE` or `XIAO-BOOT` depending on the bootloader. To install over
SWD through the Mate, back up the target first and use its
own FICR DEVICEID in OpenOCD word order:

```sh
TARGET_DEVICEID="<word0> <word1>" tools/xiao-console/run.sh --release v0.6.0-rust.5
```

The script downloads and checks the HEX against the release's `SHA256SUMS`. For a local copy
of that asset, use `run.sh --hex /path/to/xiao-console-rs-v0.6.0-rust.5.hex` with the same
DEVICEID. With the console running, select `dmctl target xiao` and `dmctl baud 115200`.
Send `help` for the console commands. On v0.6.0-rust.5, you can also enter `panel` directly.
It opens the pattern menu in the Mate's
Display view (`dmctl view display`). To switch to 1 Mbaud, issue `baud 1000000` on the XIAO
console, set `dmctl baud 1000000` on the Mate, then press Enter in the console.
The XIAO starts at 115200 after its reset. Set the Mate back to `dmctl baud 115200`
to reconnect if it was still at 1 Mbaud.

## Sharing the Mate between sessions

Several sessions (coding agents, scripts, a person) on one desk must not drive the Mate at the same
time — a firmware update, a port mode or a reset in the middle of someone else's test spoils it. A
session that works with the Mate takes a lease:

```bash
T=$(dmctl lock take --who "claude MeshCore-fw: current of the repeater")  # prints the token
dmctl --lock "$T" port i2c …            # every command with the token (or DMCTL_LOCK=$T) renews it
dmctl --lock "$T" lock release          # done
dmctl lock run --who "openocd flash" -- openocd …   # or: take, run one command, release
dmctl lock status                       # who holds it, since when, until when (exit 75: someone else; --json)
dmctl --wait --wait-timeout 1800 lock take --who "…"   # busy: block until it is free, then take it
```

An agent's shell commands do not share variables: keep the token in a file of the session
(`dmctl lock take … > "$F"`, then `DMCTL_LOCK=$(cat "$F") dmctl …` in each command).
`dmctl lock run` and `dmctl swd` keep the lease alive while their command runs (an OpenOCD or GDB
session, a test loop), however long.

**Waiting instead of refusing.** `--wait` (global, before the command; `dmctl lock take|run|check --wait`
too) blocks while another session holds the Mate and then carries on; `--wait-timeout SEC`
(`lock … --timeout SEC`) bounds it — after that: "gave up after N s", exit 75. `DMCTL_LOCK_WAIT=SEC`
(`inf` = for ever) is the same for every command of a session, including `lock run`, `swd`, `display`,
`tools/flash.sh`, `tools/xiao-console/run.sh` and `tools/bench_test.py`. While it waits, one line on
stderr says who holds it and since when (again every minute and when the holder changes). The lease is
polled twice a second — no busy loop, nothing to clean up — and a holder that ended (its process
gone, or the lease expired) is let go of by the next poll. Write no `sleep` loops around dmctl.

While someone else holds it, every command that changes the Mate or drives the target refuses
(exit 75, saying who holds it); reading (`status`, `log`, `version`, `diag`, `screenshot`) always
works. A lease a process holds for itself (`dmctl web`'s display, `dmctl display`, `dmctl lock run`,
`dmctl swd`, `bench_test.py`) ends with that process — killed, its terminal closed — and the Mate is
free at once. A session's lease (`dmctl lock take`) expires after 30 minutes without use (`--ttl`), so
a session that died does not block the Mate for ever; `dmctl lock release --force` breaks one that is
stale. `tools/flash.sh`,
`tools/xiao-console/run.sh` and `tools/bench_test.py` respect it. Nobody holding it = everything
works as without it.

## Updates, crashes and troubleshooting

- **Update:** `dmctl update [--check]` selects the latest stable C release over USB (~11 s, settings kept),
  also the Web UI's Mate → Firmware. A Mate older than v0.3.0 needs one install through the ROM
  bootloader (README).
- **Rust prerelease:** `dmctl update --rust --check` prints the running version and latest Rust
  prerelease. It exits with 10 when an update is available, or 0 when current. Run
  `dmctl update --rust` to download, verify against `SHA256SUMS`, and install the app over USB.
  Run `dmctl update --force` to return to stable C regardless of version.
- **A new firmware confirms itself, or rolls back:** after an update the new image boots on
  probation and is confirmed once it is healthy: the display drew its first frame, the power
  sampler's loop is running (whatever it measures: a missing INA228, no target or no calibration
  does not count against the image) and a PC enumerated the Mate over USB. If that has not happened
  60 s after boot, or the image crashes or resets before it, the Mate goes back to the previous
  firmware (in the 60 s case it restarts by itself). It needs no PC program running: only the USB
  enumeration. `dmctl update` waits for the verdict (up to 75 s) and prints `confirmed`, or
  `rolled back` with the version the Mate runs again.
- **Boot area update (bootloader and partition table):** a plain update changes only the app. When
  `dmctl version` / `dmctl update` say the bootloader or the partition table differ from the release's
  (a newer bootloader fix, the `coredump` partition of v0.3.0 on a Mate installed from v0.1.0 / v0.2.0),
  `dmctl update --bootloader [--check] [--only bootloader|table]` brings them up to date through the
  running firmware: the bootloader first, then the table, each verified after the Mate's reboot.
  `--via-rom` does it through the ROM download mode instead (a firmware without the support, or a
  repair); `--force` allows an older bootloader or a table change that erases `storage`, where the
  **Rust firmware keeps its settings** (the C firmware's are in NVS and stay). A write that is
  interrupted (a power cut) is finished by `dmctl update --bootloader` again, without hands: the
  Mate shows up as the ROM's USB port. Only if even that fails: hold BOOT while connecting USB, then
  `dmctl update --bootloader --via-rom`. Moving `nvs`, `otadata` or the app slots is refused (a ROM
  install, README).
- **After a crash:** `dmctl diag` names the reason of the last reset; `dmctl coredump` shows the
  panic reason, the task and its backtrace as functions and source lines (the release's ELF is
  fetched by its SHA, or `--elf` of your build); `-o core.bin` saves the dump for `esp-coredump
  info_corefile --core-format raw -c core.bin <app.elf>`, `--erase` clears it.
- **The Mate restarted by itself** (`dmctl diag`: "USB stall"): a program on the PC was killed in the
  middle of a request (e.g. Ctrl+C during `dmctl screenshot`), which leaves the Mate's USB deaf; it
  notices within 3 s and restarts, and the PC finds it again.
- **The Mate does not answer:** replug it; if it does not start, hold BOOT while connecting USB and
  install a release (README).
- **Screenshots, the Web UI and other `dmctl` requests are slow on one PC** (a screenshot takes
  seconds, the display view lags): some USB 3 host controllers (seen on an AMD 600-series chipset)
  serve a full-speed device plugged straight into their port one control transaction per 1 ms USB
  frame — a 4 KB request then takes ~90 ms instead of ~5-10 ms. The Mate has the data ready (measured
  on the Mate itself), so no firmware can help: **put a USB 2.0 hub between them**, whose transaction
  translator brings it to ~5 ms. The UART bridge, SWD and the sample stream are hardly affected.
- **No UART text:** port XIAO vs Grove, the baud (`dmctl baud auto` while the target talks), the mode
  (I2C / IO take the pins off the UART).
- **The I2C tester says "bus stuck":** a line held low — a device crashed mid-transfer (9 clocks were
  already tried) or a module without supply.
- **Current reads ±20 µA noise at µA levels:** the hardware range is stuck in mA (range hint above).
