//! A UART receiver over sampled pins (pure logic) — port of `dm_uartrx.c`.
//!
//! The I²C sniffer's 4 MS/s capture (`i2csniff::feed`'s format: 4 samples per byte, the first in
//! the top bits, 2 bits each) decoded as 8N1 on one of the two lines. Only whole printable lines
//! are passed on — a board saying "FW-ID: …" or its ESP ROM banner on D6 at boot while the port
//! listens as an I²C sniffer; I²C traffic on the same line decodes as garbage and is dropped
//! (framing errors, non-printable bytes, too short a line).

/// Longest line kept, incl. room for the terminator in C (`DM_UARTRX_LINE`).
pub const LINE: usize = 96;
/// Shorter lines are not passed on: noise that happened to decode (`DM_UARTRX_MIN`).
pub const MIN: usize = 6;

/// 8N1 receiver state (`dm_uartrx_t`).
#[derive(Clone, Debug)]
pub struct UartRx {
    spb_q8: u32,
    shift: u8,
    active: bool,
    t_q8: u32,
    next_q8: u32,
    bit: u8,
    half_ok: bool,
    byte: u8,
    prev: u8,
    bad: bool,
    idle: u32,
    line: [u8; LINE],
    len: usize,
}

impl UartRx {
    /// Port of `dm_uartrx_init()`: `rate` samples/s, `baud`, `line_bit`: 0 = pin 1 / D6 (bit 0 of
    /// a sample), non-zero = pin 2 / D7 (bit 1).
    #[must_use]
    pub fn new(rate: u32, baud: u32, line_bit: u8) -> Self {
        Self {
            spb_q8: ((u64::from(rate) << 8) / u64::from(baud.max(1))) as u32,
            shift: u8::from(line_bit != 0),
            active: false,
            t_q8: 0,
            next_q8: 0,
            bit: 0,
            half_ok: false,
            byte: 0,
            prev: 1,
            bad: false,
            idle: 0,
            line: [0; LINE],
            len: 0,
        }
    }

    /// Port of `dm_uartrx_gap()`: samples were lost here (the gap between two DMA blocks is
    /// several bits long). A line being received is dropped — it could miss characters; an idle
    /// line between two lines loses nothing.
    pub fn gap(&mut self) {
        if self.active || self.len != 0 {
            self.bad = true;
        }
        self.active = false;
    }

    fn end_char(&mut self, stop_ok: bool, emit: &mut impl FnMut(&str)) {
        let c = self.byte;
        let junk = !stop_ok || ((!(0x20..=0x7E).contains(&c)) && c != b'\n' && c != b'\r');
        if junk && self.len == 0 {
            return; // before a line starts: a glitch (a reset, a pin changing hands) — ignored
        }
        if !stop_ok {
            self.bad = true; // framing error inside a line: not this baud rate, or not a UART at all
            return;
        }
        if c == b'\n' {
            if !self.bad && self.len >= MIN {
                // Only printable ASCII is ever stored, so this always succeeds.
                if let Ok(s) = core::str::from_utf8(&self.line[..self.len]) {
                    emit(s);
                }
            }
            self.len = 0;
            self.bad = false;
        } else if c == b'\r' {
            // dropped
        } else if !(0x20..=0x7E).contains(&c) || self.len + 1 >= LINE {
            self.bad = true;
        } else {
            self.line[self.len] = c;
            self.len += 1;
        }
    }

    /// A pause or a break ends a line: what comes after it is new (garbage forgotten).
    fn idle_check(&mut self) {
        if self.idle >= (self.spb_q8 >> 8) * 20 {
            self.len = 0;
            self.bad = false;
        }
    }

    /// Port of `dm_uartrx_feed()`: decodes `buf`, calling `emit` with every whole printable line.
    pub fn feed(&mut self, buf: &[u8], emit: impl FnMut(&str)) {
        self.feed_impl::<true>(buf, emit);
    }

    /// [`feed`](Self::feed) one sample at a time, what C does: the reference its jumps are tested
    /// against.
    #[doc(hidden)]
    pub fn feed_stepwise(&mut self, buf: &[u8], emit: impl FnMut(&str)) {
        self.feed_impl::<false>(buf, emit);
    }

    fn feed_impl<const JUMP: bool>(&mut self, buf: &[u8], mut emit: impl FnMut(&str)) {
        let idle = if self.shift != 0 { 0xAAu8 } else { 0x55 }; // the line high in all four samples
        let idle4 = u32::from(idle) * 0x0101_0101;
        let n = buf.len();
        let mut i = 0;
        while i < n {
            // a quiet stretch (the line high, or held low, as before), 16 samples at a time
            // (C does this only on 4-byte aligned addresses; the result is the same)
            if !self.active {
                let want = if self.prev != 0 { idle4 } else { 0 };
                while i + 4 <= n {
                    let w = u32::from_ne_bytes([buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]);
                    if (w & idle4) != want {
                        break;
                    }
                    self.idle += 16;
                    i += 4;
                }
                self.idle_check();
                if i >= n {
                    break;
                }
            }
            if JUMP && self.active {
                // Inside a character only two samples matter: the middle of the start bit (a
                // spike check) and each bit's sampling instant; the ones between just count time
                // and leave their level in `prev`. Skip the whole bytes of them (on I²C traffic,
                // which decodes as an endless run of garbage characters, this is most of the
                // work).
                let due = if self.bit == 0 && !self.half_ok {
                    self.spb_q8 / 2
                } else {
                    self.next_q8
                };
                let until = (due.saturating_sub(self.t_q8)).div_ceil(256).max(1) - 1;
                let bytes = ((until / 4) as usize).min(n - i);
                if bytes > 0 {
                    self.t_q8 += 1024 * bytes as u32;
                    i += bytes;
                    self.prev = (buf[i - 1] >> self.shift) & 1;
                    if i >= n {
                        break;
                    }
                }
            }
            let b = buf[i];
            i += 1;
            if !self.active {
                let lv = b & idle;
                if self.prev != 0 && lv == idle {
                    self.idle += 4; // idle line
                    self.idle_check();
                    continue;
                }
                if self.prev == 0 && lv == 0 {
                    self.idle += 4; // the line held low (a break, or not a UART now): nothing starts
                    self.idle_check();
                    continue;
                }
            }
            self.idle = 0;
            for k in [6u8, 4, 2, 0] {
                let v = (b >> (k + self.shift)) & 1;
                if self.active {
                    self.t_q8 += 256;
                    if self.bit == 0 && !self.half_ok && self.t_q8 >= self.spb_q8 / 2 {
                        if v != 0 {
                            self.active = false; // high again in the middle of the start bit: a spike
                            self.prev = v;
                            continue;
                        }
                        self.half_ok = true;
                    }
                    if self.t_q8 >= self.next_q8 {
                        if self.bit < 8 {
                            self.byte |= v << self.bit;
                            self.bit += 1;
                            self.next_q8 += self.spb_q8;
                        } else {
                            self.active = false;
                            self.end_char(v != 0, &mut emit);
                        }
                    }
                } else if self.prev != 0 && v == 0 {
                    // the start bit's falling edge
                    self.active = true;
                    self.t_q8 = 0;
                    self.next_q8 = self.spb_q8 + self.spb_q8 / 2; // the middle of data bit 0
                    self.bit = 0;
                    self.byte = 0;
                    self.half_ok = false;
                }
                self.prev = v;
            }
        }
    }
}
