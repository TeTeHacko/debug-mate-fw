# dmctl command reference

Generated from `tools/dmctl.py` by `tools/dmctl.py docs > docs/CLI.md` — do not edit by hand.
The guide to what each feature is for: [`USAGE.md`](USAGE.md).

**Power**

| Command | What |
|---|---|
| [`status`](#status) | measurement, UART and sampler state (default command) |
| [`stream`](#stream) | raw sample stream (bulk IN 0x84) |
| [`plot`](#plot) | record the stream and render a PNG |
| [`reset-stats`](#reset-stats) | start a new statistics window, running (charge, energy, min/max; also after STOP on the Mate) |
| [`comp`](#comp) | current conversion: stock compensation or raw INA228 |
| [`ina-read`](#ina-read) | raw INA228 register (diagnostics, read-only) |

**UART bridge**

| Command | What |
|---|---|
| [`target`](#target) | the bridge port: XIAO socket (D6/D7) or Grove |
| [`baud`](#baud) | UART bridge baud rate, or measure the target's (auto) |
| [`log`](#log) | UART scrollback (history kept on the Mate) |
| [`send`](#send) | send a line to the target UART (console) |
| [`monitor`](#monitor) | the last ≤ 512 characters the target sent |
| [`loopback`](#loopback) | UART TX→RX loopback inside the Mate (self-test; no value = print state, newer firmware) |

**Port modes, I2C, IO, logic analyzer**

| Command | What |
|---|---|
| [`port`](#port) | what the bridge pins do: UART, I2C (role), IO (type); pull-ups |
| [`i2c`](#i2c) | I2C: tester (scan, read, write), sniffer, simulated device |
| [`io`](#io) | IO mode: levels, DHT, ultrasonic, output |
| [`la`](#la) | logic analyzer on the port's two pins (any mode) |

**The board in the XIAO socket, SWD**

| Command | What |
|---|---|
| [`board`](#board) | the board in the XIAO socket: chip and firmware |
| [`pins`](#pins) | XIAO nRF52840 pin state over SWD |
| [`swd`](#swd) | OpenOCD through the Mate (under the lease): run commands on the target, or a GDB server |

**User interfaces and the display**

| Command | What |
|---|---|
| [`web`](#web) | serve the Web UI locally over USB |
| [`tui`](#tui) | full-screen terminal UI (tools/dmtui.py) |
| [`display`](#display) | the board's frames in the terminal, the PC's keys back (tools/dmdisplay.py, docs/DISPLAY.md) |
| [`press`](#press) | remote wheel / button: cw ccw click long (several allowed); down / up hold and release the button itself (its real press timing, Rust firmware), a number waits that many ms |
| [`view`](#view) | show a Power page view, a port page, the board page or the menu; no value = print the active view |
| [`screenshot`](#screenshot) | save the display as PNG |
| [`backlight`](#backlight) | display backlight in percent, steps of 5 (saved in the Mate) |
| [`leds`](#leds) | switch all LEDs off or on (not saved; a wheel turn or click lights them again); `leds back on|off` = the LEDs on the back for good (saved) |
| [`saver`](#saver) | screen saver: the backlight dims after N idle minutes (saved); the first touch only wakes it |
| [`rotate`](#rotate) | turn the display 180 degrees in the controller (saved; the screenshots and the UI are unchanged) |
| [`boot`](#boot) | the page the Mate shows after a start: menu, power, port or last (the page it was on; saved) |
| [`wheel`](#wheel) | physical wheel direction on the Mate: normal or inverted (saved; remote presses stay literal) |
| [`timestamps`](#timestamps) | UART log timestamps on the Mate's screen: on or off (runtime, not saved) |
| [`fit`](#fit) | display view on the Mate: fill the screen or fit inside the rounded corners (runtime, not saved) |
| [`wake`](#wake) | restart the screen saver's idle timer and brighten the display (remote requests alone never do) |

**Sharing the Mate between sessions**

| Command | What |
|---|---|
| [`lock`](#lock) | share the Mate between sessions: take / release a lease, status (who holds it), run a command under it |

**Firmware, crashes, recovery**

| Command | What |
|---|---|
| [`version`](#version) | the firmware version |
| [`update`](#update) | firmware update over USB (latest release) |
| [`coredump`](#coredump) | the last crash: summary, backtrace, the dump |
| [`diag`](#diag) | reason of the last reset + a firmware breadcrumb |
| [`bootloader`](#bootloader) | reboot the Mate into its ROM bootloader (esptool) |

**Display calibration**

| Command | What |
|---|---|
| [`pattern`](#pattern) | display calibration frame of a corner radius (0 = hide) |
| [`corner`](#corner) | the display's rounded-corner mask radius (saved) |

**Shell**

| Command | What |
|---|---|
| [`completion`](#completion) | print the shell's tab completion for dmctl (tools/install-agent.sh installs it) |

Global options: `--serial MAC` picks one Mate when several are connected.

## status

```
usage: dmctl status [-h] [--watch S] [--json]

options:
  -h, --help  show this help message and exit
  --watch S   repeat every S seconds
  --json      everything the Web UI shows, as JSON
```

## stream

```
usage: dmctl stream [-h] [--csv FILE] [--plot] [--decimate N] [--duration S]

options:
  -h, --help    show this help message and exit
  --csv FILE    write every sample to a CSV file
  --plot        print "current_mA,voltage_V" lines to stdout
  --decimate N  --plot: every N-th sample
  --duration S  stop after S seconds
```

## plot

```
usage: dmctl plot [-h] [--duration S] [-o OUT] [--csv FILE] [--title TITLE]

options:
  -h, --help     show this help message and exit
  --duration S   seconds (default 10)
  -o, --out OUT  PNG (default mate-<date>-<time>.png)
  --csv FILE     also keep the samples as CSV
  --title TITLE  plot title
```

## reset-stats

```
usage: dmctl reset-stats [-h]

options:
  -h, --help  show this help message and exit
```

## comp

```
usage: dmctl comp [-h] {stock,raw}

positional arguments:
  {stock,raw}

options:
  -h, --help   show this help message and exit
```

## ina-read

```
usage: dmctl ina-read [-h] reg [nbytes]

positional arguments:
  reg
  nbytes

options:
  -h, --help  show this help message and exit
```

## target

```
usage: dmctl target [-h] {grove,xiao}

positional arguments:
  {grove,xiao}

options:
  -h, --help    show this help message and exit
```

## baud

```
usage: dmctl baud [-h] rate

positional arguments:
  rate        Bd or "auto"

options:
  -h, --help  show this help message and exit
```

## log

```
usage: dmctl log [-h] [-n N] [--ts] [-f]

options:
  -h, --help    show this help message and exit
  -n N          lines (default 50)
  --ts          prefix lines with local time
  -f, --follow  keep printing new lines
```

## send

```
usage: dmctl send [-h] [--eol {none,cr,lf,crlf}] text

positional arguments:
  text                  text to send

options:
  -h, --help            show this help message and exit
  --eol {none,cr,lf,crlf}
                        line ending (default lf)
```

## monitor

```
usage: dmctl monitor [-h]

options:
  -h, --help  show this help message and exit
```

## loopback

```
usage: dmctl loopback [-h] [{on,off}]

positional arguments:
  {on,off}    no value = print

options:
  -h, --help  show this help message and exit
```

## port

```
usage: dmctl port [-h] [--type {levels,dht,ultrasonic,output}] [--role {master,sniff,device}]
                  [--pullups {on,off}]
                  [{uart,i2c,io}]

positional arguments:
  {uart,i2c,io}

options:
  -h, --help            show this help message and exit
  --type {levels,dht,ultrasonic,output}
                        IO mode
  --role {master,sniff,device}
                        I2C role (default: master on Grove, sniff on XIAO; master / device on XIAO
                        drive D6 / D7)
  --pullups {on,off}    XIAO port, I2C / IO: the Mate's internal pull-ups on D6 / D7 (~45 kΩ)
```

## i2c

```
usage: dmctl i2c [-h] [--xiao] [--at AT] [--temp TEMP] [--rh RH] [--press PRESS] [--volts VOLTS]
                 [--current CURRENT] [--shunt SHUNT] [--soc SOC] [--rate RATE] [--inputs INPUTS]
                 {scan,read,write,sniff,device} [addr] [bytes ...]

positional arguments:
  {scan,read,write,sniff,device}
  addr                  7-bit address (read / write)
  bytes                 read: [REG…] N; write: bytes

options:
  -h, --help            show this help message and exit
  --xiao                scan / read / write as the master on the XIAO port (D6 SCL, D7 SDA): the
                        board in the socket as a slave, or a 3.3 V sensor on the header (5V+ /
                        5V−) with the socket empty
  --at AT               device: its address (e.g. 0x76, 0x45; default the usual one)
  --temp TEMP           device: °C
  --rh RH               device: % RH
  --press PRESS         device: hPa
  --volts VOLTS         device: INA226 bus / MAX17048 cell V
  --current CURRENT     device: INA226 A
  --shunt SHUNT         device: INA226 shunt Ω
  --soc SOC             device: MAX17048 %
  --rate RATE           device: MAX17048 %/h
  --inputs INPUTS       device: PCF8574 input levels 0-255
```

## io

```
usage: dmctl io [-h] [--set {0,1}] [--watch] [{levels,dht,ultrasonic,output}]

positional arguments:
  {levels,dht,ultrasonic,output}

options:
  -h, --help            show this help message and exit
  --set {0,1}           output: pin 1 low / high
  --watch               refresh continuously
```

## la

```
usage: dmctl la [-h] [--trigger {now,edge,start}] [--ms MS] [--timeout TIMEOUT] [-o OUTPUT]
                [--i2c]

options:
  -h, --help            show this help message and exit
  --trigger {now,edge,start}
  --ms MS               length (0 = all memory, 0.5 s)
  --timeout TIMEOUT     s to wait for the trigger
  -o, --output OUTPUT   write a VCD file
  --i2c                 decode I2C (pin 1 SCL, pin 2 SDA)
```

## board

```
usage: dmctl board [-h] [--probe] [-v] [--json]

options:
  -h, --help     show this help message and exit
  --probe        probe it now over SWD
  -v, --verbose  all fields
  --json         all fields as JSON
```

## pins

```
usage: dmctl pins [-h] [--watch] [--json]

options:
  -h, --help  show this help message and exit
  --watch     refresh every second
  --json      the pins as JSON (age_ms, pins)
```

## swd

```
usage: dmctl swd [-h] [--target TARGET] [--speed SPEED] [--keep-debug] [commands ...]

positional arguments:
  commands         OpenOCD commands, each one argument ("reset halt" "mdw 0x10000060 2"); none: a
                   server

options:
  -h, --help       show this help message and exit
  --target TARGET  OpenOCD target config (default nordic/nrf52)
  --speed SPEED    SWD clock in kHz (default 4000)
  --keep-debug     leave the nRF52 debug domain powered (by default it is powered down: ~1 mA
                   less)

dmctl swd "mdw 0x10000060 2" · dmctl swd "program fw.hex verify reset" · dmctl swd (then gdb:
target extended-remote :3333)
```

## web

```
usage: dmctl web [-h] [--port PORT] [--bind BIND]

options:
  -h, --help   show this help message and exit
  --port PORT
  --bind BIND  address (default localhost only)
```

## tui

```
usage: dmctl tui [-h]

options:
  -h, --help  show this help message and exit
```

## display

```
usage: dmctl display [-h] [--port PORT | --demo] [--baud BAUD] [--colors {truecolor,256}]
                     [--keys {auto,legacy,x11}] [--hold S] [--fps FPS] [--send TEXT] [--measure S]
                     [--rate LIST] [--sweep BAUDS] [--target {xiao,grove}]

options:
  -h, --help            show this help message and exit
  --port PORT           a serial port (default: the Mate's CDC port, by-id)
  --demo                a test pattern, no hardware
  --baud BAUD           the link's rate (opening the port sets the Mate's UART to it); default:
                        through the Mate its current rate, else 921600
  --colors {truecolor,256}
  --keys {auto,legacy,x11}
                        auto: the kitty keyboard protocol when the terminal has it, else the X
                        server's key state (X11), else the terminal's bytes (legacy: auto-repeat)
  --hold S              legacy keys: how long a key stays down waiting for its first auto-repeat
  --fps FPS             redraw at most this often
  --send TEXT           a text command for the board at start (repeatable), e.g. "mode rows" for
                        tools/display-sender; with --measure sent before each window, after "mode
                        full" (e.g. "mode count")
  --measure S           no picture: receive for S seconds, print frames / lost / errors / rate as
                        JSON
  --rate LIST           with --measure: comma-separated sender byte rates ("rate N", 0 = no cap),
                        one measurement per baud and rate
  --sweep BAUDS         with --measure: switch the sender (and the link) through these rates, e.g.
                        921600,2000000
  --target {xiao,grove}
                        the UART the frames come from (default xiao: the board in the socket)
```

## press

```
usage: dmctl press [-h] {cw,ccw,click,long,down,up} [{cw,ccw,click,long,down,up} ...]

positional arguments:
  {cw,ccw,click,long,down,up}

options:
  -h, --help            show this help message and exit
```

## view

```
usage: dmctl view [-h]
                  [{u,low,stats,graph,board,pins,display,port,log,logic,settings,prefs,menu,splash}]
                  [timebase]

positional arguments:
  {u,low,stats,graph,board,pins,display,port,log,logic,settings,prefs,menu,splash}
  timebase              graph: 0=2.4 s 1=12 s 2=60 s 3=5 min; settings: the selected row (0 =
                        Port)

options:
  -h, --help            show this help message and exit
```

## screenshot

```
usage: dmctl screenshot [-h] [--scale SCALE] [out]

positional arguments:
  out

options:
  -h, --help     show this help message and exit
  --scale SCALE  integer upscale (default 2)
```

## backlight

```
usage: dmctl backlight [-h] [percent]

positional arguments:
  percent     5-100 (rounded to a multiple of 5; prints the value the Mate applied), or 0 =
              backlight off (back on with a percent); no value = print

options:
  -h, --help  show this help message and exit
```

## leds

```
usage: dmctl leds [-h] [{on,off,back}] [{on,off}]

positional arguments:
  {on,off,back}  no value = print
  {on,off}       back: on / off (none = print)

options:
  -h, --help     show this help message and exit
```

## saver

```
usage: dmctl saver [-h] [{off,1,5,10,30}]

positional arguments:
  {off,1,5,10,30}  idle minutes, or off = never dim; no value = print

options:
  -h, --help       show this help message and exit
```

## rotate

```
usage: dmctl rotate [-h] [{0,180}]

positional arguments:
  {0,180}     no value = print

options:
  -h, --help  show this help message and exit
```

## boot

```
usage: dmctl boot [-h] [{menu,power,port,last}]

positional arguments:
  {menu,power,port,last}
                        no value = print

options:
  -h, --help            show this help message and exit
```

## wheel

```
usage: dmctl wheel [-h] [{normal,inverted}]

positional arguments:
  {normal,inverted}  no value = print

options:
  -h, --help         show this help message and exit
```

## timestamps

```
usage: dmctl timestamps [-h] [{on,off}]

positional arguments:
  {on,off}    no value = print

options:
  -h, --help  show this help message and exit
```

## fit

```
usage: dmctl fit [-h] [{fill,inside}]

positional arguments:
  {fill,inside}  no value = print

options:
  -h, --help     show this help message and exit
```

## wake

```
usage: dmctl wake [-h]

options:
  -h, --help  show this help message and exit
```

## lock

```
usage: dmctl lock [-h] [--wait] [--timeout SEC] [--json] [--who WHO] [--ttl TTL] [--force]
                  [{show,status,who,take,release,check,run}]

positional arguments:
  {show,status,who,take,release,check,run}

options:
  -h, --help            show this help message and exit
  --wait                take / run / check: wait while another session holds it (stderr says who)
  --timeout SEC         with --wait: give up after SEC seconds (exit 75); default: wait for ever
  --json                status: the lease as JSON ({held, lease})
  --who WHO             who holds it, what for
  --ttl TTL             minutes without use until it expires (default 30; a renewal keeps it)
  --force               release: also someone else's lease

run: dmctl lock run --who TEXT -- COMMAND … (the command after --)
```

## version

```
usage: dmctl version [-h]

options:
  -h, --help  show this help message and exit
```

## update

```
usage: dmctl update [-h] [--check] [--rust] [--force] [--bootloader] [--only {bootloader,table}]
                    [--via-rom] [--port PORT]
                    [source]

positional arguments:
  source                a release .zip or an app .bin instead (with --bootloader: a release .zip
                        or a bootloader.bin / partition-table.bin)

options:
  -h, --help            show this help message and exit
  --check               only compare the versions
  --rust                select the latest Rust prerelease
  --force               install even the same version (--bootloader: also an older bootloader, or
                        a table update that erases the Rust firmware's settings)
  --bootloader          update the boot area instead of the app: the 2nd-stage bootloader and the
                        partition table, through the running firmware (a plain update never
                        touches them)
  --only {bootloader,table}
                        with --bootloader: just the bootloader or just the partition table
  --via-rom             with --bootloader: through the ROM download mode (no firmware support
                        needed; the repair path); the Mate may already be in it
  --port PORT           with --via-rom: the ROM's port (/dev/serial/by-id/usb-
                        Espressif_USB_JTAG_serial_debug_unit_…) when no Mate is running
```

## coredump

```
usage: dmctl coredump [-h] [-o OUTPUT] [--elf ELF] [--erase] [--crash-test]

options:
  -h, --help           show this help message and exit
  -o, --output OUTPUT  save the raw dump (esp-coredump, --core-format raw)
  --elf ELF            the crashed build's app ELF (default: found by its SHA)
  --erase              erase the stored dump afterwards
  --crash-test         crash the Mate on purpose first
```

## diag

```
usage: dmctl diag [-h]

options:
  -h, --help  show this help message and exit
```

## bootloader

```
usage: dmctl bootloader [-h]

options:
  -h, --help  show this help message and exit
```

## pattern

```
usage: dmctl pattern [-h] radius [inset]

positional arguments:
  radius
  inset

options:
  -h, --help  show this help message and exit
```

## corner

```
usage: dmctl corner [-h] [radius]

positional arguments:
  radius      no value = print the current one

options:
  -h, --help  show this help message and exit
```

## completion

```
usage: dmctl completion [-h] {bash,zsh}

positional arguments:
  {bash,zsh}

options:
  -h, --help  show this help message and exit
```

