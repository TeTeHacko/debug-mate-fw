//! Passive I²C bus decoder — port of `dm_i2csniff.c` (pure logic; ISR-safe: no allocation, no
//! blocking). Fed with bus events:
//!
//! * [`Sniffer::start`]: SDA fell while SCL was high (START or repeated START),
//! * [`Sniffer::stop`]: SDA rose while SCL was high (STOP),
//! * [`Sniffer::bit`]: SCL rose — the SDA level at that moment.
//!
//! A transaction (START … STOP) becomes one text line, e.g.
//!
//! * `"0x44 W FD"` — a write
//! * `"0x44 W FD | R 66 66 93 80 00 A2"` — a write, repeated START, a read
//! * `"0x38 W NACK"` — nobody at the address
//! * `"0x76 W F4!"` — `!` = a written byte not acknowledged; `" ..."` = too long
//!
//! A partial byte at a START / STOP (the SCL rise right before them) is dropped.
//!
//! Edge-interrupt sampling (lossy) mode, [`Sniffer::edge_tolerant`]: an interrupt can arrive after
//! the short START hold time (the START is then not seen) and one SDA interrupt can cover a STOP
//! followed by the next START. So: clocks after an idle bus begin a transaction by themselves,
//! and a START inside a transaction closes its line and opens a new one (a repeated START shows
//! as two lines).
//!
//! # Line output
//!
//! C copied a NUL-terminated line into `out[cap]`. Here `out: &mut [u8]` plays that role and the
//! functions that finish a line return `Option<usize>`: `Some(n)` = a line was completed, `n`
//! bytes of text were written to `out` (a NUL follows when it fits); `Some(0)` with an empty `out`
//! means "completed, nowhere to put it", exactly like C's `true` with `out == NULL`.
//! Use [`Sniffer::stop_line`] / [`Sniffer::start_line`] for `&str` access to the result.

/// Size of the line buffer (`DM_I2CSNIFF_LINE`); an output buffer of `LINE + 8` always suffices.
pub const LINE: usize = 112;
/// Samples (250 µs at 4 MS/s): both lines moving = a bus talking.
pub const BOTH: u32 = 1000;

const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// Orientation verdict of [`Sniffer::lines`] (`dm_lines_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lines {
    /// Not enough traffic yet.
    Unknown,
    /// Bit 0 is the clock, as the decoder expects.
    Ok,
    /// Bit 1 is the clock: the lines are crossed.
    Swapped,
}

/// The decoder state (`dm_i2csniff_t`).
#[allow(clippy::struct_excessive_bools)] // the flags of the C struct, kept 1:1
#[derive(Debug, Clone)]
pub struct Sniffer {
    /// Inside START … STOP.
    pub active: bool,
    /// The next byte is an address.
    pub addr_phase: bool,
    /// Current segment direction.
    pub reading: bool,
    /// The address was not acknowledged: the rest is noise.
    pub nacked: bool,
    /// Bits of the current byte received (0..8, the 9th = ACK).
    pub bit: u8,
    /// The byte being assembled.
    pub byte: u8,
    line: [u8; LINE],
    /// Bytes of text in the current line.
    pub len: usize,
    /// The line got too long (`" ..."` appended at the end).
    pub overflow: bool,
    /// Edge-interrupt (lossy) mode, see the module docs.
    pub edge_tolerant: bool,
    /// Samples: the previous one (bit 1 = SDA, bit 0 = SCL); 3 = idle.
    pub prev: u8,
    /// Sampled edges of bit 0 (SCL) and bit 1 (SDA), for [`Sniffer::lines`].
    pub edges: [u32; 2],
    /// `prev` is the assumed idle after a gap, not a real sample: no edge to count.
    pub after_gap: bool,
    /// Samples fed (wraps).
    pub t: u32,
    /// The sample of each line's last edge.
    pub last: [u32; 2],
}

impl Default for Sniffer {
    fn default() -> Self {
        Self::new()
    }
}

impl Sniffer {
    /// Fresh decoder on an idle bus. Port of `dm_i2csniff_init()`.
    #[must_use]
    pub fn new() -> Self {
        let t = 0u32;
        let idle = t.wrapping_sub(BOTH).wrapping_sub(1);
        Self {
            active: false,
            addr_phase: false,
            reading: false,
            nacked: false,
            bit: 0,
            byte: 0,
            line: [0; LINE],
            len: 0,
            overflow: false,
            edge_tolerant: false,
            prev: 3,
            edges: [0; 2],
            after_gap: false,
            t,
            last: [idle; 2],
        }
    }

    fn put(&mut self, t: &[u8]) {
        let n = t.len();
        if self.len + n + 4 >= LINE {
            // keep room for the "..."
            self.overflow = true;
            return;
        }
        self.line[self.len..self.len + n].copy_from_slice(t);
        self.len += n;
        self.line[self.len] = 0;
    }

    fn put_hex(&mut self, v: u8) {
        self.put(&[HEX[usize::from(v >> 4)], HEX[usize::from(v & 15)]]);
    }

    /// START (or repeated START). In `edge_tolerant` mode a line in progress is closed first and
    /// returned (`Some(n)`, see the module docs); otherwise a repeated START appends `" |"`.
    /// Port of `dm_i2csniff_start()`.
    pub fn start(&mut self, out: &mut [u8]) -> Option<usize> {
        let mut closed = None;
        if self.active && self.len != 0 {
            if self.edge_tolerant {
                closed = self.stop(out); // maybe a STOP that was not seen
            } else {
                self.put(b" |"); // repeated START
            }
        }
        self.active = true;
        self.addr_phase = true;
        self.nacked = false;
        self.bit = 0;
        self.byte = 0;
        closed
    }

    /// STOP. `Some(n)` when a transaction line is complete (`n` bytes copied into `out`, NUL
    /// terminated when it fits). Port of `dm_i2csniff_stop()`.
    pub fn stop(&mut self, out: &mut [u8]) -> Option<usize> {
        let had = self.active && self.len > 0;
        let mut written = 0;
        if had && !out.is_empty() {
            let cap = out.len();
            let mut n = self.len.min(cap - 1);
            out[..n].copy_from_slice(&self.line[..n]);
            out[n] = 0;
            if self.overflow && n + 5 <= cap {
                out[n..n + 5].copy_from_slice(b" ...\0");
                n += 4;
            }
            written = n;
        }
        self.active = false;
        self.len = 0;
        self.line[0] = 0;
        self.overflow = false;
        self.bit = 0;
        had.then_some(written)
    }

    /// Like [`Self::start`] but returns the closed line as text (`out` should be [`LINE`]` + 8`
    /// bytes).
    pub fn start_line<'b>(&mut self, out: &'b mut [u8]) -> Option<&'b str> {
        let n = self.start(out)?;
        Some(core::str::from_utf8(&out[..n]).unwrap_or(""))
    }

    /// Like [`Self::stop`] but returns the line as text.
    pub fn stop_line<'b>(&mut self, out: &'b mut [u8]) -> Option<&'b str> {
        let n = self.stop(out)?;
        Some(core::str::from_utf8(&out[..n]).unwrap_or(""))
    }

    /// SCL rose; `sda` = the SDA level at that moment. Port of `dm_i2csniff_bit()`.
    pub fn bit(&mut self, sda: bool) {
        if !self.active && self.edge_tolerant {
            self.start(&mut []); // the START came before the interrupt could see it
        }
        if !self.active || self.nacked {
            return;
        }
        if self.bit < 8 {
            self.byte = self.byte << 1 | u8::from(sda);
            self.bit += 1;
            return;
        }
        // the 9th clock: ACK (SDA low) / NACK
        let ack = !sda;
        if self.addr_phase {
            self.reading = self.byte & 1 != 0;
            if self.len == 0 {
                self.put(b"0x");
                self.put_hex(self.byte >> 1);
            }
            self.put(if self.reading { b" R" } else { b" W" });
            if !ack {
                self.put(b" NACK");
                self.nacked = true;
            }
            self.addr_phase = false;
        } else {
            self.put(b" ");
            self.put_hex(self.byte);
            if !ack && !self.reading {
                self.put(b"!"); // a written byte refused (a read ends with the master's NACK: normal)
            }
        }
        self.bit = 0;
        self.byte = 0;
    }

    /// Sampled bus (SPI dual-line capture): 4 samples per byte, the first in the top bits; each
    /// sample is 2 bits, bit 1 = SDA, bit 0 = SCL. Edges become the events above; every finished
    /// transaction line is passed to `emit`. A byte of four samples equal to the previous one (an
    /// idle bus, lines held low) is skipped quickly. Port of `dm_i2csniff_feed()`.
    pub fn feed(&mut self, buf: &[u8], mut emit: impl FnMut(&str)) {
        let mut line = [0u8; LINE + 8];
        let mut prev = self.prev;
        let n = buf.len();
        let mut i = 0;
        while i < n {
            if i % 4 == 0 {
                // no edge in 16 samples at a time (an idle bus); C keyed this on pointer alignment
                // — only a speed-up, the results are the same
                let same = (u32::from(prev) * 0x55) as u8;
                while i + 4 <= n && buf[i..i + 4] == [same; 4] {
                    self.t = self.t.wrapping_add(16);
                    i += 4;
                }
                if i >= n {
                    break;
                }
            }
            let b = buf[i];
            i += 1;
            if b == (u32::from(prev) * 0x55) as u8 {
                self.t = self.t.wrapping_add(4);
                continue; // four samples equal to the last one: no edge (an idle bus, or lines held)
            }
            for k in [6u8, 4, 2, 0] {
                let cur = (b >> k) & 3;
                self.t = self.t.wrapping_add(1);
                if cur == prev {
                    continue;
                }
                let ch = cur ^ prev;
                if !self.after_gap {
                    for l in 0..2 {
                        if ch >> l & 1 != 0 {
                            self.last[l] = self.t;
                        }
                    }
                    for l in 0..2 {
                        if ch >> l & 1 != 0 && self.t.wrapping_sub(self.last[1 - l]) <= BOTH {
                            // the other line moved lately too: a bus, not one UART
                            self.edges[l] = self.edges[l].wrapping_add(1);
                        }
                    }
                }
                self.after_gap = false;
                let (scl0, sda0, scl1, sda1) =
                    (prev & 1 != 0, prev & 2 != 0, cur & 1 != 0, cur & 2 != 0);
                if !scl0 && scl1 {
                    self.bit(sda1);
                } else if scl0 && scl1 && sda0 && !sda1 {
                    if let Some(l) = self.start_line(&mut line) {
                        emit(l);
                    }
                } else if scl0 && scl1 && !sda0 && sda1 {
                    #[allow(clippy::collapsible_if)] // mirrors the START branch above
                    if let Some(l) = self.stop_line(&mut line) {
                        emit(l);
                    }
                }
                prev = cur;
            }
        }
        self.prev = prev;
    }

    /// Samples were lost here (between two capture buffers): a transaction in flight is dropped
    /// (a cut one would decode as garbage) and decoding resumes at the next START. Returns true
    /// if one was dropped. Port of `dm_i2csniff_gap()`.
    pub fn gap(&mut self) -> bool {
        let dropped = self.active;
        self.active = false;
        self.len = 0;
        self.line[0] = 0;
        self.overflow = false;
        self.bit = 0;
        self.prev = 3; // the next sample is compared with an idle bus: a START is seen as one
        self.after_gap = true;
        // what moved before the gap is unknown
        self.last = [self.t.wrapping_sub(BOTH).wrapping_sub(1); 2];
        dropped
    }

    /// Are the two sampled lines the way round the decoder expects? SCL has two edges per bit,
    /// SDA at most one (plus START / STOP), so on real traffic the clock has at least twice the
    /// edges of the data line. Only edges while the other line moved too (within [`BOTH`]
    /// samples) count: a UART on one of the pins (a board's boot text before its bus starts) is
    /// not a clock. From the edges [`Self::feed`] counted: [`Lines::Unknown`] until there are
    /// enough of them, then [`Lines::Ok`] or [`Lines::Swapped`] (bit 1 is the clock) — and the
    /// count starts over. Port of `dm_i2csniff_lines()`.
    pub fn lines(&mut self) -> Lines {
        let (a, b) = (self.edges[0], self.edges[1]);
        if a.wrapping_add(b) < 300 {
            return Lines::Unknown; // a few transactions first
        }
        let r = if a.wrapping_mul(2) > b.wrapping_mul(3) {
            Lines::Ok
        } else if b.wrapping_mul(2) > a.wrapping_mul(3) {
            Lines::Swapped
        } else {
            if a.wrapping_add(b) > 2000 {
                // no clear clock (noise, not I2C): the old counts fade, new traffic wins
                self.edges = [a / 2, b / 2];
            }
            return Lines::Unknown;
        };
        self.edges = [0, 0];
        r
    }
}
