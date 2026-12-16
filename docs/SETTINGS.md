# User settings and controls: Mate / PC / API / Android

Every user change is available from the Mate itself, from the PC tools (`dmctl`, the Web
UI, the TUI where it applies) and over the USB API. Android is a separate client of the same
API; the table names the API fields it consumes.

| Choice | Mate (UI) | PC (dmctl / Web UI / TUI) | USB API | Android |
|---|---|---|---|---|
| Port target (XIAO / Grove) | Port row | `dmctl target`, Web UART buttons, `/target` | `SET_TARGET` 0x02; read `PORT` / `GET_STATUS.target` | target + `PORT` polling |
| Port mode (UART / I²C / IO) | Mode row | `dmctl port`, Web mode buttons, `/mode` | `PORT` 0x21 | `PORT` |
| Pull-ups (XIAO I²C / IO) | Pull-ups row (where it acts) | `dmctl port --pullups`, Web checkbox, `/pullups` | `PULLUP` 0x2A / `PORT` byte 4 | `PORT` / `PULLUP` |
| Baud rate | Baud row | `dmctl baud`, Web select, `/baud`, `baud auto` | `SET_BAUD` 0x03; `GET_STATUS.baud`; `AUTOBAUD` 0x14 | `SET_BAUD`, `AUTOBAUD`, `GET_STATUS` |
| IO type (levels / DHT / ultrasonic / output) | Type row (Grove) | `dmctl port --type` / `io`, Web select, `/io` | `PORT` wIndex low byte | `PORT` |
| I²C role (master / sniff / device) | Role row | `dmctl port --role` / `i2c`, Web select, `/role` | `PORT` wIndex high byte (XIAO explicit second step) | `PORT` |
| I²C simulated device | Device row | `dmctl i2c device …`, Web device panel, `/emu` | `EMU` 0x27, read via `PORT_LIVE` | `EMU` / `PORT_LIVE` |
| Live view (main / log / logic / display) | View row | `dmctl view step`, Web own panels | `SET_VIEW` 0x0E, `GET_VIEW` 0x31 | `SET_VIEW` / `GET_VIEW` |
| UART log timestamps (`Timestamps` row) | Timestamps row (runtime) | `dmctl timestamps [on\|off]`, Web UART timestamps | `PREFS` 0x30 wIndex bits 4..5, reply byte 6; read `GET_VIEW` options bit 0 | `PREFS` / `GET_VIEW` (new extension; old FW = unknown) |
| Display fit (`Fit` row) | Fit row (runtime) | `dmctl fit [fill\|inside]`, Web Display fit | `PREFS` wIndex bits 6..7, reply byte 7; read `GET_VIEW` options bit 1 | `PREFS` / `GET_VIEW` (new extension; old FW = unknown) |
| Backlight (5..100 %) | Backlight row | `dmctl backlight`, Web Brightness slider, `/backlight` | `BACKLIGHT` 0x1B; `GET_STATUS` byte 44 | `BACKLIGHT`, `GET_STATUS` |
| Screen saver (off / 1 / 5 / 10 / 30 min) | Screen saver row | `dmctl saver`, Web select | `PREFS` wValue low byte, reply byte 0 | `PREFS` |
| Back LEDs | Back LEDs row | `dmctl leds back`, Web checkbox | `PREFS` wValue high byte, reply byte 1 | `PREFS` |
| Display rotation (0° / 180°) | Rotation row | `dmctl rotate`, Web select | `PREFS` wIndex bits 8..9, reply byte 3 | `PREFS` |
| Corner radius (2..120 px) | Corner radius row (calibration frame) | `dmctl corner [px]`, Web corner radius | `GET_CORNER` 0x0A / `SET_CORNER` 0x09 | `GET_CORNER` / `SET_CORNER` |
| Boot screen (menu / power / port / last) | Boot screen row | `dmctl boot`, Web select | `PREFS` wIndex bits 12..14, reply byte 4 | `PREFS` |
| Physical wheel direction (Normal / Inverted) | Wheel row (appended last) | `dmctl wheel [normal\|inverted]`, Web Wheel, TUI `/wheel` | `PREFS` wIndex bits 1..2, reply byte 5; saved | `PREFS` (old 5 B reply = unknown) |
| Power page view / graph time base | Power page wheel/click | `dmctl view`, `/tb` (TUI sparkline) | `SET_VIEW` / `GET_VIEW`; stored `power_view` in `GET_VIEW` byte 6 on every page | `GET_VIEW` (new byte 6; old FW = unknown) |
| UART loopback self-test | — | `dmctl loopback [on\|off]`, TUI `/loopback [on\|off]` | set `LOOPBACK` 0x16 OUT; read `GET_STATUS.flags` bit 4 with valid bit 7 | `GET_STATUS` (new flags; old FW = unknown) |
| Current conversion (stock / raw) | — | `dmctl comp`, Web conversion, `/comp` | `COMP` 0x17; `GET_STATUS.flags` bit 3 | `COMP` / `GET_STATUS` |
| Dark (LEDs / backlight off) | local input clears | `dmctl leds on\|off`, `backlight 0`, Web Backlight switch / Advanced LED output | `DARK` 0x2F | `DARK` |
| Wake | local input | `dmctl wake`, Web Wake | `PREFS` wIndex bit 0 | `PREFS` |

Diagnostics, OTA, calibration pattern preview and exports remain separate functions (they are not
settings): screenshot, `board`/`pins`, `diag`, `coredump`, `pattern`, `update [--bootloader]`,
stream/log/VCD/CSV exports. The calibration EEPROM `0x50` is read-only and never a settings store.

## Compatibility notes

- `GET_VIEW` `0x31` keeps its 8-byte reply and version 1. Byte 5's bit 7 marks the extension;
  bits 0/1 are `uart_ts` / `disp_inside`, and byte 6 is the stored `power_view`. Old firmware
  writes zeros there: the new fields read as unknown (`None`), never as off/0.
- `PREFS` `0x30` grows from 6 to 8 bytes. Bytes 0..5 and all existing `wIndex` fields are
  unchanged. Old hosts ask for 6 bytes and get the same prefix; new hosts asking 8 bytes from old
  firmware get 3..6 and treat the missing bytes as unknown. `uart_ts` and `disp_inside` are
  runtime UI options (reset to off/fill after a restart).
- `GET_STATUS` keeps its 45-byte reply. `flags` bit 7 (`LOOPBACK_KNOWN`) says bit 4
  (`LOOPBACK`) is valid; old firmware leaves both 0, so the state is unknown, not off.
- The Wheel row is appended at the end of the Settings list, so GET_VIEW settings row indexes
  of all existing rows are unchanged.
