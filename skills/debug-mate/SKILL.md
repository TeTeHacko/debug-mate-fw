---
name: debug-mate
description: "Drive a Seeed XIAO Debug Mate running debug-mate-fw from the Linux host with `dmctl`: measure a board's current / voltage / power (also over time, to CSV or a plot), read and write the target's UART, identify the board in the XIAO socket and its nRF52840 pin state, flash / debug it over SWD with OpenOCD, sniff its I2C bus, test or simulate I2C sensors, capture two pins with the logic analyzer, update the Mate's firmware and decode its crashes. Use whenever a task needs power consumption, a UART log, SWD access, or I2C / signal checks of a board plugged into a Debug Mate — even when the request just says 'measure the current', 'what does the board print', 'flash it through the Mate'."
license: Apache-2.0
metadata:
  version: "1.0"
---

# XIAO Debug Mate (debug-mate-fw) from the host

`dmctl` talks to the Mate over USB vendor requests: it never needs the serial port and changes no
baud rate, so it works beside a terminal on the target's UART. The full reference of every command
is `docs/CLI.md` (or `dmctl <command> --help`); the guide by task is `docs/USAGE.md` — both in the
debug-mate-fw repository.

## Before you start

```bash
dmctl version            # the Mate answers? (prints e.g. v0.3.0)
```

- `dmctl` is on the PATH after `tools/install-agent.sh`; otherwise run `<repo>/tools/dmctl.py`
  (needs `uv`). `ERROR: need exactly one Mate (found: none)`: not connected or no USB permission
  (`lsusb | grep 303a:8440`; udev rule in the repo's README). Several Mates: `--serial <MAC>`.
- Parse JSON, not text: `dmctl status --json`, `dmctl board --json`, `dmctl pins --json`.
- The physical state (what is plugged where) is what the person at the bench says; check with
  `dmctl board` and `ls /dev/serial/by-id/`, do not assume from memory.
- **Before touching the target, look at what is in the socket NOW** (boards get swapped between
  messages): `dmctl board --json` + `dmctl status` (current). Not the board the person named, or no
  SWD answer → stop and ask. A wrong board under OpenOCD gets its SWD pads toggled (on an ESP32 XIAO
  those are GPIOs).

## Rules

- **Take the lock before you change anything — other sessions share this Mate.**

  ```bash
  dmctl lock status              # free?  else: who holds it, since when (exit 75 = someone else)
  F=<this session's scratch dir>/mate.lock
  dmctl --wait --wait-timeout 1800 lock take --who "<agent> <project>: <what>" > "$F"   # e.g. "claude MeshCore: repeater current"
  export DMCTL_LOCK=$(cat "$F")  # in EVERY shell command that uses the Mate
  dmctl …; dmctl swd …           # each command renews the lease (30 min)
  dmctl lock release             # when done
  ```

  Each shell call is a new shell: read the token from the file each time (or `--lock "$T"`). Exit
  code 75 = someone else holds it (or `--wait` ran out): do not work around it (no `--force`) unless
  the person says so. **Busy? Let dmctl wait — do not write your own `sleep` loop:** `--wait` blocks
  until the holder is done (it prints who holds it on stderr; a holder whose process died is dropped
  at once), `--wait-timeout SEC` gives up with exit 75, and `export DMCTL_LOCK_WAIT=1800` does that for
  every dmctl / `lock run` / `flash.sh` / `bench_test.py` of the session. The same
  goes for a command without a lease of its own: `dmctl --wait --wait-timeout 600 port uart`.
  `dmctl swd` (OpenOCD) and `dmctl lock run -- <command>` (anything else that drives the Mate or
  the target) keep the lease alive however long they run. Reading
  (`status`, `log`, `version`, `diag`, `screenshot`) needs no lock. When the person says the Mate is
  busy or "I'll tell you when it is free", do not touch it at all until they do.

- **The target board belongs to someone.** Over SWD only read (identify, `pins`, `mdw`, `dump_image`)
  unless the owner allows writing; back its flash up before overwriting
  (`openocd … -c init -c "dump_image backup/x.bin 0x0 0x100000" -c shutdown`).
- **The XIAO port is a foreign board's pins.** UART, passive IO levels and the I2C sniffer are safe
  there; the I2C master (`i2c … --xiao`) and the simulated sensor (`i2c device`) drive the target's
  D6 / D7 — only when asked for it (a board in the socket as an I2C slave, or the socket empty).
- **Grove is 5 V** (supply and 10 kΩ pull-ups): never wire a bare 3.3 V part or a target pin to it.
- Serial ports only via `/dev/serial/by-id/`, never `/dev/ttyACM*`.
- The Mate's calibration EEPROM is read-only by design; nothing here writes it.
- Measuring current while `pins` / SWD runs adds ~1 mA on an nRF52 (its debug domain) — measure
  without them.

## Recipes

**Current, voltage, power**

```bash
dmctl status --json          # U, I, P, range, stats {I_avg, I_min, I_max, P_max, Q_Ah, E_Wh, t_s}, rate
dmctl reset-stats; sleep 60; dmctl status --json   # averages over exactly that minute
dmctl stream --csv run.csv --duration 30   # every sample (~4.7 kS/s): t_s,current_A,voltage_V,range,flags
dmctl plot --duration 10 -o run.png        # log current + min/max envelope + voltage
```

The hardware range sticks in mA after a load > ~7.4 mA until the target is unplugged: µA readings
are then ±20 µA noisy (`status` says "mA range stuck").

**The target's UART** (XIAO: TX on D6, RX on D7; or Grove)

```bash
dmctl target xiao; dmctl port uart
dmctl baud 115200            # or: dmctl baud auto  (while the target talks)
dmctl log -n 100 --ts        # scrollback kept on the Mate (20 000 lines); -f follows
dmctl send "help"            # a line to the target (--eol cr|lf|crlf|none)
```

**What is in the socket**

```bash
dmctl board --probe --json   # chip, firmware (MeshCore, FW-ID, …), bootloader, SWD IDCODE, device id
dmctl pins --json            # XIAO nRF52840: owner peripheral, direction, pull, level of D0–D10
```

**SWD (flash / debug)** — the Mate is a CMSIS-DAP v2 probe; `dmctl swd` runs ESP-IDF's OpenOCD
with its config, under the lease:

```bash
dmctl swd "mdw 0x10000060 2"                    # FICR DEVICEID: which board this is
dmctl swd "dump_image backup/x.bin 0x0 0x100000"  # back up before writing
dmctl swd "reset halt" "program fw.hex verify" "reset run"
dmctl swd                                       # GDB server: target extended-remote :3333
```

Each argument is one OpenOCD command (no `exit` / `shutdown`: dmctl adds them). On an nRF52 it
powers the debug domain down afterwards (else ~1 mA more; `--keep-debug`). Other targets:
`--target rp2040` (`target/<name>.cfg`). Several Mates: `dmctl --serial <MAC> swd …`.

**The test target** — `TARGET_DEVICEID="<FICR>" <repo>/tools/xiao-console/run.sh --release` puts the
latest release's xiao-console on a XIAO nRF52840 that may be overwritten (no build needed).

**I2C**

```bash
dmctl i2c scan                       # Grove tester: who answers, identified, one real reading each
dmctl i2c read 0x77 0xD0 1; dmctl i2c write 0x44 0xfd
dmctl i2c sniff; dmctl log -f        # every transaction of the port's bus, decoded; nothing driven
dmctl port                           # the current mode + the live view (devices with values)
dmctl i2c device bmp280 --at 0x76 --temp 31 --press 990   # simulate a sensor (XIAO port: explicit!)
dmctl i2c scan --xiao; dmctl i2c read 0x42 0x00 1 --xiao  # the master on D6 SCL / D7 SDA (explicit!)
```

Simulated: ds3231, aht20, sht4x, bmp280, bme280, bmp388, ina226, max17048, pcf8574 (values per kind:
`dmctl i2c --help`). The sniffer keeps decoding what the master got.

**Signals on the port's two pins**

```bash
dmctl la --trigger start --ms 50 --i2c -o cap.vcd    # trigger now|edge|start; VCD for PulseView
```

**The Mate itself**

```bash
dmctl update --check; dmctl update   # firmware update over USB from the latest release
dmctl update --bootloader --check    # does the bootloader / partition table differ from the release's? (drop --check: update them; --via-rom = through the ROM)
dmctl diag; dmctl coredump           # last reset reason; a crash's backtrace with source lines
dmctl screenshot screen.png          # what the display shows
dmctl leds off; dmctl backlight 0    # dark Mate (not saved; the wheel / `leds on` / `backlight N` undo it)
dmctl saver 5; dmctl saver off       # the backlight dims after 5 idle minutes on the Mate (saved); off = never
dmctl leds back off                  # the LEDs on the back off for good (saved); `dmctl wake` brightens a dimmed screen
dmctl rotate 180                     # the display turned 180 degrees (saved); screenshots stay unrotated
dmctl boot last                      # the page shown after a start: menu (default) / power / port / last (saved)
dmctl web                            # Web UI for a human: http://localhost:8080/
```

A test target for experiments: the release asset `xiao-console-<tag>.uf2` on a XIAO nRF52840 (UART
console with `help`, current patterns `busy` / `sleep` / `pulse` / `off`, `i2c` bus exerciser,
`i2cs` I2C slave at 0x42, `disp [n]` test picture for the display view, `pwm` square wave on D6 / D7,
`rxtest` / `rxstat` UART receive counters, `clock xtal`; `help` lists them).
