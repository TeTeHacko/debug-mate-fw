# The Mate display protocol

A board sends frames over its UART; a receiver shows them and sends the keys back over the same UART.
Two receivers: `dmctl display` on the PC (the board in the XIAO socket talks through the Mate's
UART bridge, or a board on its own USB serial port talks to it directly: `--port`), and the Mate itself —
the port's **display view** (UART mode, Port → View → display, or `dmctl view display`) draws the
board's frames on its screen, scaled to fit (296×222 for 4:3), while the PC still gets the same bytes, so
both can show it at once. The Mate's wheel holds Keypad 4 / Keypad 6 (KP Left / KP Right: a board can tell it from a keyboard's
arrows; treat them as Left / Right, or e.g. as Up / Down in a menu) down while it turns and its click sends Enter + Ctrl; the Mate's UART
must run at the board's rate — it measures and sets it by itself when the bytes make no sense, and
switches to its display view on the first packet (or by hand: `dmctl baud 5000000`, Baud in the port
settings).

The protocol is small enough for any MCU: COBS framing, CRC-16, 8-bit indexed pixels at an offset.

## Framing

Every packet on the wire is

```
0x00  COBS( type:u8  payload  crc:u16le )  0x00
```

- **COBS** (Consistent Overhead Byte Stuffing) removes every `0x00` from the packet, so `0x00` only
  ever delimits packets. Overhead: 1 byte per 254.
- **crc** is CRC-16/CCITT-FALSE (polynomial 0x1021, initial value 0xFFFF, no reflection, no final XOR;
  `"123456789"` → `0x29B1`) of `type` and `payload`, little-endian.
- The `0x00` before the packet ends whatever came before it: plain text the board prints between
  packets (a boot log, `printf` debugging) arrives as a "packet" that fails the CRC. The receiver
  shows it as text (`dmctl display` in its status line) and does not count it as an error; binary
  runs that fail are counted as errors (a line error hit a packet).
- A decoded packet (type + payload + CRC) is at most **8192 bytes**.

All numbers are little-endian.

## Board → receiver

| Type | Name | Payload | Meaning |
|---|---|---|---|
| `0x01` | HELLO | `w:u16 h:u16 format:u8 aspect_w:u8 aspect_h:u8` | the frame's size; format 0 = 8-bit palette indices. aspect = the shape the picture is shown at (Doom's 320×200 is 4:3); 0:0 = square pixels. Resets the frame buffer to index 0. Send it at start, whenever the mode changes and when a receiver joins (below). |
| `0x02` | PALETTE | `first:u8 rgb[n×3]` | colours `first … first+n-1`, 8 bits per channel |
| `0x03` | PIXELS | `offset:u32 encoding:u8 data` | encoding 0: `data` are indices written to the frame buffer from pixel `offset` (= y × w + x) on, across rows. Rows, a changed span, a whole frame in several packets — the sender chooses. Encoding 1: `data` is raw DEFLATE (RFC 1951, no zlib header) of the indices, written from `offset` on (the ESP32's ROM has both ends, miniz `tdefl` / `tinfl`); a stream that does not inflate or would run past the frame is a damaged packet. Other encodings are reserved. |
| `0x04` | FRAME | `n:u16` | the frame is complete: show it. A receiver shows only complete frames — what PIXELS / PALETTE / HELLO change after it waits for the next FRAME. `n` counts frames (wraps); a gap = frames lost. |

A receiver ignores packet types it does not know (a newer sender), and pixels past the end of the
frame or in an unknown encoding (counted as errors).

## Joining

A receiver that starts (or restarts) announces itself with a text line between packets, `hello`
(`dmctl display` sends `\0hello\r\n\0`). The sender answers with HELLO, PALETTE and a whole frame.
Do not resend whole frames periodically instead: at 921600 Bd one takes 0.7 s, and a sender busy
with it reads no keys.

## Receiver → board

| Type | Name | Payload | Meaning |
|---|---|---|---|
| `0x10` | KEY | `usage:u8 state:u8` | a key went down (state 1) or up (0): USB HID usage, keyboard page (0x07) — `a` 0x04 … `z` 0x1D, `1` 0x1E … `0` 0x27, Enter 0x28, Esc 0x29, Backspace 0x2A, Tab 0x2B, Space 0x2C, F1 0x3A … F12 0x45, Right 0x4F, Left 0x50, Down 0x51, Up 0x52, Keypad 4 0x5C / Keypad 6 0x5E (the Mate's wheel), Left Ctrl 0xE0, Left Shift 0xE1, Left Alt 0xE2, Right Ctrl 0xE4, Right Shift 0xE5, Right Alt 0xE6 |

Usages name physical keys, not characters: the board maps them to its own actions (Doom: arrows to
move, Ctrl to fire, Space to open, …). On exit the receiver releases every key it pressed.

Which keys `dmctl display` can report depends on the terminal: with the kitty keyboard protocol
(kitty, foot, WezTerm, Ghostty) every press and release, Ctrl / Shift / Alt alone too; in other
terminals a key is "down" while its auto-repeat comes, and the modifiers alone are not seen — map
the game's actions to letter keys there.

## Throughput

Measured through the Mate's bridge (`dmctl display --measure`, `tools/display-sender` in the XIAO
socket, whole 64 KB frames):

| UART | KiB/s | frames/s (320×200, every row) | lost / damaged |
|---|---|---|---|
| 921600 Bd | 90 | 1.4 | 0 |
| 2 Mbaud | 195 | 3.1 | 0 |
| 3 Mbaud | 293 | 4.6 | 0 |
| 4 Mbaud | 390 | 6.2 | 0 |
| 5 Mbaud | 488 | 7.7 | 0 in 30 s |

Doom (a doomgeneric port on a XIAO ESP32-S3, sending this protocol) through the Mate at 5 Mbaud, the attract demo: 320×200 raw changed rows 54 KiB a frame
(9 fps), RLE would make 40 KiB (12 fps), DEFLATE level 1 23 KiB (~21 fps); 160×100 raw 13.5 KiB (~35 fps).

Up to 5 Mbaud the bridge passes everything (its UART interrupt fires at 64 of the FIFO's 128 bytes).
More frames per second come from sending less: only the rows that changed, or a smaller frame
(160×100 with aspect 4:3). Packets of a few rows keep the loss of one damaged packet small.

## Sending it

A sender needs COBS, CRC-16 and a write to the UART. `components/dm_core/src/dm_display.c` (with
`include/dm_display.h`; Apache-2.0 OR MIT, so a GPL program may copy it) is the C implementation:
the encoder and the receiver's decoder, host-tested byte for byte against `tools/dmdisplay.py`.

**`tools/display-sender/`** is a test sender for a XIAO ESP32-S3: a 320×200 picture to UART0
(D6 / D7, the Mate's XIAO port) and to its own USB port (once the host there has written something:
`dmctl display` does), the arrows move a box, Space colours it. Text commands, as a line between
packets: `baud N`, `mode full` (every frame new: measures the link) or `mode rows` (only the changed
rows), `fps N`. For measuring the bridge: `rate N` caps everything written to UART0 at N bytes/s
(0 = no cap), `mode count` is `full` with every row a pure function of a frame counter (row r of frame f
is `(f*7+r)%254+2`, never black; row 0's first 4 bytes are f, little endian) so a receiver verifies each
row. A once-a-second line reports fps, bytes/s out, time held back by the cap and by a full TX queue
(nothing is dropped), bytes the USB port did not take, baud, mode and rate. `DEFAULT_BAUD` in
`sender.c` is the boot rate (921600).

```bash
tools/display-sender/run.sh /dev/serial/by-id/usb-Espressif_USB_JTAG_serial_debug_unit_…-if00   # build + flash
dmctl display --port /dev/serial/by-id/usb-Espressif_…-if00   # its own USB, no Mate
dmctl display                                                  # in the Mate's socket, D6 / D7
dmctl display --measure 5 --sweep 921600,2000000,5000000       # no picture: frames / lost / errors per rate
```

`--measure S` prints one JSON line per rate (frames, frames lost, damaged packets, KiB/s and the
sender's own report); `--sweep` tells the sender to switch (`baud N`) and follows it. Rates above
4 Mbaud are set with termios2 (the Mate's UART takes up to 5 Mbaud).

`dmctl display --demo` is a sender inside the viewer, for trying the terminal without hardware.
