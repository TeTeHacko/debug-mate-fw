# The Mate display protocol

A board sends frames over its UART; a receiver shows them and sends the keys back over the same UART.
The receiver today is `dmctl display` on the PC: the board in the XIAO socket talks through the Mate's
UART bridge, or a board on its own USB serial port talks to it directly (`--port`). A "display" port mode
of the Mate itself, showing them on its screen, is planned and will speak the same protocol.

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
| `0x01` | HELLO | `w:u16 h:u16 format:u8 aspect_w:u8 aspect_h:u8` | the frame's size; format 0 = 8-bit palette indices. aspect = the shape the picture is shown at (Doom's 320×200 is 4:3); 0:0 = square pixels. Resets the frame buffer to index 0. Send it at start and whenever the mode changes; sending it again now and then lets a receiver that started late join. |
| `0x02` | PALETTE | `first:u8 rgb[n×3]` | colours `first … first+n-1`, 8 bits per channel |
| `0x03` | PIXELS | `offset:u32 encoding:u8 data` | encoding 0: `data` are indices written to the frame buffer from pixel `offset` (= y × w + x) on, across rows. Rows, a changed span, a whole frame in several packets — the sender chooses. Other encodings are reserved. |
| `0x04` | FRAME | `n:u16` | the frame is complete: show it. `n` counts frames (wraps). |

A receiver ignores packet types it does not know (a newer sender), and pixels past the end of the
frame or in an unknown encoding (counted as errors).

## Receiver → board

| Type | Name | Payload | Meaning |
|---|---|---|---|
| `0x10` | KEY | `usage:u8 state:u8` | a key went down (state 1) or up (0): USB HID usage, keyboard page (0x07) — `a` 0x04 … `z` 0x1D, `1` 0x1E … `0` 0x27, Enter 0x28, Esc 0x29, Backspace 0x2A, Tab 0x2B, Space 0x2C, F1 0x3A … F12 0x45, Right 0x4F, Left 0x50, Down 0x51, Up 0x52, Left Ctrl 0xE0, Left Shift 0xE1, Left Alt 0xE2, Right Ctrl 0xE4, Right Shift 0xE5, Right Alt 0xE6 |

Usages name physical keys, not characters: the board maps them to its own actions (Doom: arrows to
move, Ctrl to fire, Space to open, …). On exit the receiver releases every key it pressed.

Which keys `dmctl display` can report depends on the terminal: with the kitty keyboard protocol
(kitty, foot, WezTerm, Ghostty) every press and release, Ctrl / Shift / Alt alone too; in other
terminals a key is "down" while its auto-repeat comes, and the modifiers alone are not seen — map
the game's actions to letter keys there.

## Throughput

UART at 921600 Bd moves ~90 KB/s (the Mate's bridge is verified lossless up to that rate; faster
rates are to be measured). A 320×200 frame is 64 000 pixels: send only the rows that changed, or a
smaller frame (160×100 with aspect 4:3). Packets of a few rows keep the loss of one damaged packet
small; resend the whole frame now and then.

## Sending it

A sender needs COBS, CRC-16 and a write to the UART: about 60 lines of C. `tools/dmdisplay.py`
holds a reference implementation in Python (`packet`, `hello`, `palette`, `pixels`, `frame`) and a demo
sender (`dmctl display --demo`: colour bars, the arrows move a box, Space turns it white).
