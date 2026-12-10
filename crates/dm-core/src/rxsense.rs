//! What the target sends over the UART, sensed from the received bytes — the port of
//! `dm_rxsense.c`: the display protocol switches the port to its display view, text
//! after the frames stop switches it back, and bytes that are mostly neither text nor packets (the
//! UART at a rate the board does not send) start an auto-baud.
//!
//! Unlike C's `dm_rxsense_t` (which keeps a whole `dm_disp_rx_t`, ~33 KB) the packets are checked
//! by a streaming COBS decoder with a running CRC: a few bytes of state, nothing buffered, the same
//! verdict (a run between two `0x00` that decodes to type + payload + a matching CRC-16, at most
//! [`MAX_PACKET`] bytes).

use crate::display::{MAX_PACKET, crc16};

/// The decision window, ms (`DM_SENSE_WINDOW_MS`).
pub const WINDOW_MS: u32 = 500;
/// Fewer bytes in a window say nothing (`DM_SENSE_MIN_BYTES`).
pub const MIN_BYTES: u32 = 64;
/// This share of a window's bytes neither text nor packets is garbage (`DM_SENSE_GARBAGE_PCT`).
pub const GARBAGE_PCT: u32 = 30;
/// No display packet this long: the frames stopped (`DM_SENSE_QUIET_MS`).
pub const QUIET_MS: u32 = 3000;
/// This many text lines after they stopped: back to text (`DM_SENSE_TEXT_LINES`).
pub const TEXT_LINES: u32 = 2;
/// A garbage report at most this often (`DM_SENSE_RETRY_MS`).
pub const RETRY_MS: u32 = 10_000;

/// What the bytes started to say (`dm_sense_event_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The first valid display packet (after none for [`QUIET_MS`]).
    Display,
    /// The frames stopped and text lines came.
    Text,
    /// A window of mostly undecodable bytes: probably the wrong baud rate.
    Garbage,
}

/// A streaming check of the display protocol's packets: COBS decoded byte by byte into a running
/// CRC-16, the last two decoded bytes held back (they are the CRC).
#[derive(Clone, Copy, Debug, Default)]
struct Framer {
    /// Bytes until the next COBS code byte (0 = the next byte is one).
    left: u8,
    /// The current block's code (0xFF: no implicit zero after it).
    code: u8,
    /// A run is in progress (a byte since the last delimiter).
    any: bool,
    /// Decoded bytes of the run.
    n: usize,
    crc: u16,
    tail: [u8; 2],
    bad: bool,
}

impl Framer {
    fn out(&mut self, x: u8) {
        if self.n >= 2 {
            self.crc = crc16(&[self.tail[0]], self.crc);
        }
        self.tail = [self.tail[1], x];
        self.n += 1;
        if self.n > MAX_PACKET {
            self.bad = true;
        }
    }

    /// One byte; true when it closed a valid packet.
    fn byte(&mut self, b: u8) -> bool {
        if b == 0 {
            let ok = self.any && !self.bad && self.left == 0 && self.n >= 3 && {
                // the CRC is the last two bytes, little endian
                u16::from_le_bytes(self.tail) == self.crc
            };
            *self = Self {
                crc: 0xFFFF,
                ..Self::default()
            };
            return ok;
        }
        if !self.any {
            self.any = true;
            self.crc = 0xFFFF;
        }
        if self.left == 0 {
            // the zero a previous code byte below 0xFF stands for (the last block's is the end)
            if self.code != 0 && self.code != 0xFF {
                self.out(0);
            }
            self.code = b;
            self.left = b - 1;
        } else {
            self.out(b);
            self.left -= 1;
        }
        false
    }
}

/// The sense's state (`dm_rxsense_t`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Sense {
    framer: Framer,
    started: bool,
    /// The display protocol is coming.
    pub display: bool,
    t0_ms: u32,
    bytes: u32,
    bad: u32,
    packets: u32,
    last_packet_ms: u32,
    text_lines: u32,
    line_len: u32,
    line_bad: u32,
    utf8_more: u8,
    holdoff_until_ms: u32,
}

fn after(now: u32, t: u32) -> bool {
    now.wrapping_sub(t) as i32 >= 0
}

impl Sense {
    /// Nothing seen yet (`dm_rxsense_init`).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How a byte changes the count of undecodable ones: printable ASCII, the usual whitespace and
    /// well-formed UTF-8 are text; a lead byte counts as undecodable until its last continuation
    /// byte came (then -1 takes it back).
    fn bad_delta(&mut self, b: u8) -> i32 {
        if b < 0x80 {
            self.utf8_more = 0;
            return i32::from(!((0x20..0x7F).contains(&b) || matches!(b, b'\n' | b'\r' | b'\t')));
        }
        if b < 0xC0 {
            if self.utf8_more == 0 {
                return 1;
            }
            self.utf8_more -= 1;
            return if self.utf8_more == 0 { -1 } else { 0 };
        }
        self.utf8_more = match b {
            0xC2..=0xDF => 1,
            0xE0..=0xEF => 2,
            0xF0..=0xF4 => 3,
            _ => 0,
        };
        1
    }

    /// The bytes received at `now_ms`; the event they completed, if any (one per call, display
    /// first) — `dm_rxsense_feed`.
    pub fn feed(&mut self, data: &[u8], now_ms: u32) -> Option<Event> {
        let mut ev = None;
        if !self.started {
            self.started = true;
            self.t0_ms = now_ms;
            self.bytes = 0;
            self.bad = 0;
            self.packets = 0;
        }
        for &b in data {
            if self.framer.byte(b) {
                self.packets += 1;
                self.last_packet_ms = now_ms;
                self.text_lines = 0;
                if !self.display {
                    self.display = true;
                    ev = Some(Event::Display);
                }
            }
            self.bytes += 1;
            let d = self.bad_delta(b);
            self.bad = self.bad.wrapping_add_signed(d);
            if b == b'\n' {
                if self.line_len >= 4 && self.line_bad == 0 {
                    self.text_lines += 1;
                }
                self.line_len = 0;
                self.line_bad = 0;
            } else {
                self.line_len += 1;
                self.line_bad = self.line_bad.wrapping_add_signed(d);
            }
        }
        if self.display
            && after(now_ms, self.last_packet_ms.wrapping_add(QUIET_MS))
            && self.text_lines >= TEXT_LINES
        {
            self.display = false;
            ev = ev.or(Some(Event::Text));
        }
        if !after(now_ms, self.t0_ms.wrapping_add(WINDOW_MS)) {
            return ev;
        }
        let garbage = self.bytes >= MIN_BYTES
            && self.packets == 0
            && u64::from(self.bad) * 100 >= u64::from(self.bytes) * u64::from(GARBAGE_PCT);
        self.started = false;
        if garbage && after(now_ms, self.holdoff_until_ms) && ev.is_none() {
            self.holdoff_until_ms = now_ms.wrapping_add(RETRY_MS);
            ev = Some(Event::Garbage);
        }
        ev
    }

    /// No garbage report for `ms` from `now_ms` (`dm_rxsense_holdoff`).
    pub fn holdoff(&mut self, now_ms: u32, ms: u32) {
        self.holdoff_until_ms = now_ms.wrapping_add(ms);
    }

    /// The rate changed: the window starts over (`dm_rxsense_rate_changed`).
    pub fn rate_changed(&mut self) {
        self.started = false;
        self.line_len = 0;
        self.line_bad = 0;
        self.utf8_more = 0;
        self.framer = Framer::default();
    }
}
