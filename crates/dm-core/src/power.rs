//! Measurement statistics (min/max, charge, energy, time), EEPROM calibration validation and value
//! formatting with an automatic unit — port of `dm_power.c`.
//!
//! Compared to stock (`FunctionPowerState.cpp`): integration divides correctly by 3600 (stock:
//! `/ 360` → Wh/Ah 10× too high) and Ah/Wh are shown with an automatic prefix instead of `"%.4f"`
//! (a µA load showed 0.0000 in stock).

use crate::current::Calib;

/// Session statistics (`dm_stats_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    /// A first sample was added.
    pub started: bool,
    /// Time of the first sample, µs (at kS/s consecutive samples are < 1 ms apart).
    pub start_us: u64,
    /// Time of the latest sample, µs.
    pub last_us: u64,
    /// Smallest current, A.
    pub min_a: f64,
    /// Largest current, A.
    pub max_a: f64,
    /// Smallest power, W.
    pub min_w: f64,
    /// Largest power, W.
    pub max_w: f64,
    /// Integrated charge, Ah.
    pub charge_ah: f64,
    /// Integrated energy, Wh.
    pub energy_wh: f64,
    /// Number of samples added.
    pub samples: u32,
    /// The window is stopped ([`Stats::stop`]): samples change nothing, the time stands still.
    pub stopped: bool,
}

impl Stats {
    /// Port of `dm_stats_reset()`: a clean window, running.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Port of `dm_stats_add()`: adds a sample. Rectangular integration: current sample × time
    /// since the previous one (like stock).
    pub fn add(&mut self, current_a: f64, power_w: f64, now_us: u64) {
        if self.stopped {
            return;
        }
        if !self.started {
            self.started = true;
            self.start_us = now_us;
            self.last_us = now_us;
            self.min_a = current_a;
            self.max_a = current_a;
            self.min_w = power_w;
            self.max_w = power_w;
            self.samples = 1;
            return;
        }
        // A timestamp from the past integrates nothing (no unsigned wrap).
        let now_us = now_us.max(self.last_us);
        // µs → h (stock: ms/1000/360, 10× off)
        let dt_h = (now_us - self.last_us) as f64 / 3600e6;
        self.charge_ah += current_a * dt_h;
        self.energy_wh += power_w * dt_h;
        self.last_us = now_us;
        // `f64::min` / `max` ignore a NaN operand like C `fmin` / `fmax`.
        self.min_a = self.min_a.min(current_a);
        self.max_a = self.max_a.max(current_a);
        self.min_w = self.min_w.min(power_w);
        self.max_w = self.max_w.max(power_w);
        self.samples = self.samples.wrapping_add(1);
    }

    /// Stops the measured window: it keeps what it has, further samples are ignored and the
    /// elapsed time ends at the last sample. [`Stats::reset`] starts a new one.
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    /// Port of `dm_stats_elapsed_s()`: session length in seconds (0 before the first sample; a
    /// stopped window's length is up to its last sample).
    #[must_use]
    pub fn elapsed_s(&self, now_us: u64) -> u32 {
        if self.started && self.stopped {
            (self.last_us.saturating_sub(self.start_us) / 1_000_000) as u32
        } else if self.started {
            (now_us.wrapping_sub(self.start_us) / 1_000_000) as u32
        } else {
            0
        }
    }

    /// Port of `dm_stats_mean_A()`: average current of the session = charge / integrated time
    /// (first to last sample); 0 before two samples.
    #[must_use]
    pub fn mean_a(&self) -> f64 {
        if !self.started || self.last_us <= self.start_us {
            return 0.0;
        }
        self.charge_ah * 3600.0 / ((self.last_us - self.start_us) as f64 / 1e6)
    }
}

/// The numbers the U / I / P and low-power views show: the displayed (smoothed) values and the
/// unsmoothed current that colours them red above 1 A.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Readout {
    /// Unsmoothed current, A.
    pub current_a: f64,
    /// Displayed voltage, V.
    pub voltage_v: f64,
    /// Displayed current, A.
    pub disp_current_a: f64,
    /// Displayed power, W.
    pub power_w: f64,
}

/// The Power page's HOLD: a copy of the readout taken when it was engaged. Only the display is
/// frozen - sampling, the statistics and the stream do not know of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hold {
    copy: Option<Readout>,
}

impl Hold {
    /// A hold that shows nothing frozen.
    #[must_use]
    pub const fn new() -> Self {
        Self { copy: None }
    }

    /// Engages the hold on `shown`, the values on the screen at the click.
    pub fn engage(&mut self, shown: Readout) {
        self.copy = Some(shown);
    }

    /// What to show: `live` normally, the copy while `held`. Releasing (`held` false) forgets the
    /// copy; a hold with no copy (the click was missed) freezes the next `live`.
    pub fn apply(&mut self, held: bool, live: Readout) -> Readout {
        if !held {
            self.copy = None;
            return live;
        }
        *self.copy.get_or_insert(live)
    }
}

/// Port of `dm_stock_average_current()`: stock average of N current samples, values ≤ 1 µA → 0.
#[must_use]
pub fn stock_average_current(current_a: &[f64]) -> f64 {
    if current_a.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0;
    for &c in current_a {
        sum += c;
    }
    let cur = sum / current_a.len() as f64;
    if cur <= 0.000001 { 0.0 } else { cur }
}

/// Port of `dm_calib_valid()`: EEPROM calibration is usable — all values finite, |v| < 1000 mA
/// and not all 0.
#[must_use]
pub fn calib_valid(c: &Calib) -> bool {
    let mut any_nonzero = false;
    for &v in &c.value {
        if !v.is_finite() || v.abs() >= 1000.0 {
            return false;
        }
        any_nonzero |= v != 0.0;
    }
    any_nonzero
}

/// Bounded writer with `snprintf` semantics: leaves room for the NUL, truncates silently.
struct Out<'a> {
    buf: &'a mut [u8],
    n: usize,
}

impl<'a> Out<'a> {
    /// `None` for an empty buffer (`snprintf` with `len == 0` writes nothing).
    fn new(buf: &'a mut [u8]) -> Option<Self> {
        if buf.is_empty() {
            return None;
        }
        buf[0] = 0;
        Some(Self { buf, n: 0 })
    }

    fn put(&mut self, s: &[u8]) {
        let room = self.buf.len() - self.n - 1;
        let take = s.len().min(room);
        self.buf[self.n..self.n + take].copy_from_slice(&s[..take]);
        self.n += take;
        self.buf[self.n] = 0;
    }

    /// Unsigned decimal, zero-padded to at least `width` digits (`%0{width}u`).
    fn put_dec(&mut self, mut v: u128, width: usize) {
        let mut tmp = [0u8; 40];
        let mut i = tmp.len();
        while v > 0 || tmp.len() - i < width.max(1) {
            i -= 1;
            tmp[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        self.put(&tmp[i..]);
    }
}

/// `value` rounded to `decimals` places exactly as glibc `printf("%.*f")` does (the exact binary
/// value, ties to even), as a scaled integer `round(value × 10^decimals)`. Magnitudes beyond
/// 2^117 saturate (physically impossible for a current / voltage / energy).
fn round_scaled(av: f64, decimals: u32) -> u128 {
    let bits = av.to_bits();
    let exp = ((bits >> 52) & 0x7FF) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    // av = m × 2^e
    let (mant, e) = if exp == 0 {
        (frac, -1074)
    } else {
        (frac | (1u64 << 52), exp - 1075)
    };
    let n = u128::from(mant) * 10u128.pow(decimals);
    if e >= 0 {
        if e > 64 {
            return u128::MAX;
        }
        return n << e;
    }
    let s = (-e) as u32;
    if s >= 64 {
        return 0; // n < 2^63 ≤ half of 2^s: rounds down
    }
    let q = n >> s;
    let rem = n & ((1u128 << s) - 1);
    let half = 1u128 << (s - 1);
    if rem > half || (rem == half && q & 1 == 1) {
        q + 1
    } else {
        q
    }
}

/// Port of `dm_fmt_si()`: "12.34 mA", "987.6 µA", "1.234 A" — 4 significant digits, prefix
/// µ/m/(none)/k (UTF-8). Writes a NUL-terminated string into `buf`, truncating like `snprintf`,
/// and returns the number of bytes stored (without the NUL).
///
/// Non-finite values print like glibc (`nan`, `-nan`, `inf`, `-inf`).
pub fn fmt_si(buf: &mut [u8], value: f64, unit: &str) -> usize {
    const K: [(f64, &str); 4] = [(1e3, "k"), (1.0, ""), (1e-3, "m"), (1e-6, "µ")];
    let Some(mut out) = Out::new(buf) else {
        return 0;
    };
    let abs = value.abs();
    let mut idx = 0;
    while idx + 1 < K.len() && abs < K[idx].0 * 0.99995 {
        idx += 1;
    }
    if abs == 0.0 {
        idx = 1; // "0.000 A", not "0.000 µA"
    }
    let scaled = value / K[idx].0;
    let av = scaled.abs();
    if scaled.is_sign_negative() {
        out.put(b"-");
    }
    if scaled.is_nan() {
        out.put(b"nan");
    } else if av.is_infinite() {
        out.put(b"inf");
    } else {
        let decimals: u32 = if av >= 99.995 {
            1
        } else if av >= 9.9995 {
            2
        } else {
            3
        };
        let q = round_scaled(av, decimals);
        let p = 10u128.pow(decimals);
        out.put_dec(q / p, 1);
        out.put(b".");
        out.put_dec(q % p, decimals as usize);
    }
    out.put(b" ");
    out.put(K[idx].1.as_bytes());
    out.put(unit.as_bytes());
    out.n
}

/// Port of `dm_ema()`: exponential average — the first sample (`*init == false`) is taken as is,
/// then `prev + alpha·(x − prev)`.
pub fn ema(prev: f64, x: f64, alpha: f64, init: &mut bool) -> f64 {
    if !*init {
        *init = true;
        return x;
    }
    prev + alpha * (x - prev)
}

/// Port of `dm_display_filter()`: EMA, but on a jump larger than `jump_rel·|prev|` (and also
/// above `jump_abs`) the value is taken over immediately — a calm number in steady state,
/// instant reaction to change.
pub fn display_filter(
    prev: f64,
    x: f64,
    alpha: f64,
    jump_rel: f64,
    jump_abs: f64,
    init: &mut bool,
) -> f64 {
    if *init {
        let d = (x - prev).abs();
        if d > jump_abs && d > jump_rel * prev.abs() {
            return x;
        }
    }
    ema(prev, x, alpha, init)
}

/// Port of `dm_fmt_hms()`: "hh:mm:ss" (hours grow past two digits like `%02lu`). Writes a
/// NUL-terminated string into `buf`, truncating like `snprintf`, and returns the bytes stored.
pub fn fmt_hms(buf: &mut [u8], seconds: u32) -> usize {
    let Some(mut o) = Out::new(buf) else {
        return 0;
    };
    o.put_dec(u128::from(seconds / 3600), 2);
    o.put(b":");
    o.put_dec(u128::from(seconds / 60 % 60), 2);
    o.put(b":");
    o.put_dec(u128::from(seconds % 60), 2);
    o.n
}
