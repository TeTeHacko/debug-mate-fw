//! UART scrollback and auto-baud logic — port of `dm_uartlog.c`.
//!
//! Scrollback: a ring of fixed-size line slots (storage supplied by the caller, PSRAM on the
//! device). Each line keeps the time of its first character. `\n` ends a line, `\r` is dropped,
//! tab becomes a space, other non-printable bytes become `.`. Lines longer than [`LINE_MAX`]
//! continue in the next slot (flag [`F_CONT`]). The line being received is visible as the newest
//! entry.
//!
//! Auto-baud: the UART hardware measures the shortest low / high pulse on RX (in clock cycles);
//! the shortest pulse is one bit. The estimate is snapped to the nearest standard rate.

/// Characters per line slot (`DM_SB_LINE_MAX`).
pub const LINE_MAX: usize = 96;
/// [`Line::flags`] bit: continuation of the previous (too long) line (`DM_SB_F_CONT`).
pub const F_CONT: u8 = 1 << 0;

/// One scrollback slot (`dm_sb_line_t`).
#[derive(Clone, Copy, Debug)]
pub struct Line {
    /// Time of the line's first character (ms).
    pub t_ms: u32,
    /// Number of valid bytes in [`Line::text`].
    pub len: u8,
    /// Flags, see [`F_CONT`].
    pub flags: u8,
    /// Sanitised characters (not NUL-terminated).
    pub text: [u8; LINE_MAX],
}

impl Line {
    /// An empty slot, for initialising caller-supplied storage.
    pub const EMPTY: Self = Self {
        t_ms: 0,
        len: 0,
        flags: 0,
        text: [0; LINE_MAX],
    };

    /// The valid part of the line.
    #[must_use]
    pub fn text(&self) -> &[u8] {
        &self.text[..usize::from(self.len)]
    }
}

/// Scrollback ring over caller-supplied slots (`dm_sb_t`).
#[derive(Debug)]
pub struct Scrollback<'a> {
    slots: &'a mut [Line],
    newest: u32,
    count: u32,
    seq: u32,
    open: bool,
}

impl<'a> Scrollback<'a> {
    /// Port of `dm_sb_init()`; the capacity is `slots.len()` (zero makes it inert).
    #[must_use]
    pub fn new(slots: &'a mut [Line]) -> Self {
        Self {
            slots,
            newest: 0,
            count: 0,
            seq: u32::MAX, // the first line gets 0
            open: false,
        }
    }

    /// Port of `dm_sb_clear()`.
    pub fn clear(&mut self) {
        self.newest = 0;
        self.count = 0;
        self.seq = u32::MAX;
        self.open = false;
    }

    /// Valid lines incl. the open one (≤ capacity).
    #[must_use]
    pub fn count(&self) -> u32 {
        self.count
    }

    /// Whether the newest line is still being received.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.open
    }

    fn cap(&self) -> u32 {
        self.slots.len() as u32
    }

    fn new_line(&mut self, now_ms: u32, flags: u8) {
        if self.count > 0 {
            self.newest = (self.newest + 1) % self.cap();
        }
        if self.count < self.cap() {
            self.count += 1;
        }
        self.seq = self.seq.wrapping_add(1);
        self.open = true;
        let l = &mut self.slots[self.newest as usize];
        l.t_ms = now_ms;
        l.len = 0;
        l.flags = flags;
    }

    /// Port of `dm_sb_feed()`.
    pub fn feed(&mut self, data: &[u8], now_ms: u32) {
        if self.slots.is_empty() {
            return;
        }
        for &c in data {
            if c == b'\r' {
                continue;
            }
            if c == b'\n' {
                if !self.open {
                    self.new_line(now_ms, 0); // an empty line is still a line
                }
                self.open = false;
                continue;
            }
            if !self.open {
                self.new_line(now_ms, 0);
            } else if usize::from(self.slots[self.newest as usize].len) == LINE_MAX {
                self.new_line(now_ms, F_CONT);
            }
            let l = &mut self.slots[self.newest as usize];
            l.text[usize::from(l.len)] = if c == b'\t' {
                b' '
            } else if !(0x20..=0x7E).contains(&c) {
                b'.'
            } else {
                c
            };
            l.len += 1;
        }
    }

    /// Port of `dm_sb_get()`: the line `back` positions before the newest (0 = newest) with its
    /// sequence number; `None` when out of range.
    #[must_use]
    pub fn get(&self, back: u32) -> Option<(&Line, u32)> {
        if back >= self.count {
            return None;
        }
        let idx = (self.newest + self.cap() - back) % self.cap();
        Some((&self.slots[idx as usize], self.seq.wrapping_sub(back)))
    }
    /// Oldest complete line after the cursor, within the newest `limit` complete lines.
    /// The cursor starts at -1, before sequence zero.
    #[must_use]
    pub fn next_complete(&self, last: i64, limit: u32) -> Option<(&Line, u32)> {
        let open = u32::from(self.open);
        let count = (self.count - open).min(limit);
        if count == 0 {
            return None;
        }
        let newest = i64::from(self.seq.wrapping_sub(open));
        let next = (last + 1).max(newest - i64::from(count) + 1);
        if next > newest {
            return None;
        }
        self.get(open + (newest - next) as u32)
    }
}

/// Fewest usable pulses [`autobaud_from_pulses`] accepts (`DM_AUTOBAUD_MIN_EDGES`).
pub const AUTOBAUD_MIN_EDGES: usize = 40;

/// Result of [`autobaud_from_pulses`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Autobaud {
    /// Estimated baud rate (Bd), not snapped.
    pub baud: u32,
    /// Bit time in 1/16 ticks (diagnostics; `*unit_x16` in C).
    pub unit_x16: u32,
}

/// Pulses within `[u, 1.3 u)`: a real bit time shows up repeatedly, a glitch does not.
fn count_near(t: &[u32], u: u32) -> usize {
    t.iter()
        .filter(|&&x| x >= u && u64::from(x) * 10 < u64::from(u) * 13)
        .count()
}

/// Port of `dm_autobaud_from_pulses()`: baud estimate from measured RX pulse durations (both
/// levels, in ticks of `res_hz`; e.g. RMT RX). Every pulse of a UART signal is a whole number of
/// bit times: the bit time is seeded from the shortest pulse that is not an isolated glitch, then
/// refined over all pulses of 1…10 bits (longer ones are idle gaps). `None` (C: 0) with fewer than
/// [`AUTOBAUD_MIN_EDGES`] usable pulses.
#[must_use]
pub fn autobaud_from_pulses(ticks: &[u32], res_hz: u32) -> Option<Autobaud> {
    let n = ticks.len();
    if n < AUTOBAUD_MIN_EDGES || res_hz == 0 {
        return None;
    }
    // Seed: the shortest pulse value that repeats (>= 3 and >= 2 % of the pulses near it).
    let need = if n / 50 > 3 { n / 50 } else { 3 };
    let mut floor = 0u32;
    let mut seed = 0u32;
    let mut tries = 0;
    while tries < 32 && seed == 0 {
        let mut m = u32::MAX;
        for &t in ticks {
            if t > floor && t < m {
                m = t;
            }
        }
        if m == u32::MAX {
            return None;
        }
        if count_near(ticks, m) >= need {
            seed = m;
        }
        floor = m;
        tries += 1;
    }
    if seed == 0 {
        return None;
    }
    // Refine: least-squares-free average bit time over pulses that are a clean multiple of it.
    let mut u = f64::from(seed);
    let mut used = 0usize;
    for _ in 0..3 {
        let mut sum_d = 0.0f64;
        let mut sum_k = 0.0f64;
        used = 0;
        for &t in ticks {
            let k = f64::from((f64::from(t) / u + 0.5) as u32);
            if !(1.0..=10.0).contains(&k) {
                continue;
            }
            let err = (f64::from(t) - k * u).abs();
            if err > 0.3 * u {
                continue;
            }
            sum_d += f64::from(t);
            sum_k += k;
            used += 1;
        }
        if sum_k == 0.0 {
            return None;
        }
        u = sum_d / sum_k;
    }
    if used < AUTOBAUD_MIN_EDGES {
        return None;
    }
    Some(Autobaud {
        baud: (f64::from(res_hz) / u + 0.5) as u32,
        unit_x16: (u * 16.0 + 0.5) as u32,
    })
}

/// Standard rates [`autobaud_snap`] snaps to.
const STD_RATES: [u32; 25] = [
    300, 600, 1200, 2400, 4800, 9600, 14400, 19200, 28800, 38400, 57600, 76800, 115200, 230400,
    250000, 460800, 500000, 576000, 921600, 1000000, 1500000, 2000000, 3000000, 4000000, 5000000,
];

/// Port of `dm_autobaud_snap()`: nearest standard rate (300 … 5 000 000: the display protocol runs
/// at up to 5 Mbaud) within ±6 %, else `None`
/// (C: 0). Ties go to the higher rate, as in C (`<=`).
#[must_use]
pub fn autobaud_snap(measured: u32) -> Option<u32> {
    let mut best = None;
    let mut best_ppm = 60000u64; // ±6 %
    for &std in &STD_RATES {
        let err = u64::from(measured.abs_diff(std));
        let ppm = err * 1_000_000 / u64::from(std);
        if ppm <= best_ppm {
            best = Some(std);
            best_ppm = ppm;
        }
    }
    best
}
