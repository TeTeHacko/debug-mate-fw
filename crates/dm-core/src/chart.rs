//! Current history for the Power graph and the LED bar graph — port of `dm_chart.c`.
//!
//! The sampler feeds every sample into a few charts with different time bases; each chart
//! decimates samples into columns `{min, max, mean}` (one column per display pixel), so short
//! spikes stay visible however long the time window is. The display uses a log Y axis
//! (µA … A in one view) with an auto range in whole decades.

use core::fmt::Write;

/// Number of columns of a chart (`DM_CHART_COLS`).
pub const COLS: usize = 240;

/// One decimated column (`dm_chart_col_t`); all fields are NaN for a gap without samples.
#[derive(Clone, Copy, Debug, Default)]
pub struct Col {
    /// Smallest current of the bin (A).
    pub min_a: f32,
    /// Largest current of the bin (A).
    pub max_a: f32,
    /// Mean current of the bin (A).
    pub mean_a: f32,
}

impl Col {
    const GAP: Self = Self {
        min_a: f32::NAN,
        max_a: f32::NAN,
        mean_a: f32::NAN,
    };
}

/// Decimating chart (`dm_chart_t`).
#[derive(Clone, Debug)]
pub struct Chart {
    bin_us: u32,
    bin_start: u64,
    open: bool,
    sum: f64,
    n: u32,
    mn: f32,
    mx: f32,
    col: [Col; COLS],
    head: u16,
    count: u16,
}

impl Chart {
    /// Port of `dm_chart_init()`; a zero `bin_us` becomes 1.
    #[must_use]
    pub const fn new(bin_us: u32) -> Self {
        Self {
            bin_us: if bin_us == 0 { 1 } else { bin_us },
            bin_start: 0,
            open: false,
            sum: 0.0,
            n: 0,
            mn: 0.0,
            mx: 0.0,
            col: [Col {
                min_a: 0.0,
                max_a: 0.0,
                mean_a: 0.0,
            }; COLS],
            head: 0,
            count: 0,
        }
    }

    /// Port of `dm_chart_clear()`: forgets everything, keeps the time base.
    pub fn clear(&mut self) {
        *self = Self::new(self.bin_us);
    }

    /// Time base: microseconds per column.
    #[must_use]
    pub fn bin_us(&self) -> u32 {
        self.bin_us
    }

    /// Start time of the bin being filled (µs).
    #[must_use]
    pub fn bin_start(&self) -> u64 {
        self.bin_start
    }

    /// Number of valid columns (≤ [`COLS`]).
    #[must_use]
    pub fn count(&self) -> usize {
        usize::from(self.count)
    }

    fn push(&mut self, col: Col) {
        self.col[usize::from(self.head)] = col;
        self.head = ((usize::from(self.head) + 1) % COLS) as u16;
        if usize::from(self.count) < COLS {
            self.count += 1;
        }
    }

    /// Port of `dm_chart_add()`: adds one sample and returns the number of columns completed
    /// (0, 1, or more after a gap — missing bins become NaN columns, at most [`COLS`] of them).
    pub fn add(&mut self, t_us: u64, current_a: f64) -> u32 {
        let mut pushed = 0;
        if !self.open {
            self.open = true;
            self.bin_start = t_us;
        } else if t_us >= self.bin_start.wrapping_add(u64::from(self.bin_us)) {
            self.push(Col {
                min_a: self.mn,
                max_a: self.mx,
                mean_a: (self.sum / f64::from(self.n)) as f32,
            });
            pushed += 1;
            let bins = (t_us - self.bin_start) / u64::from(self.bin_us); // >= 1
            let mut k = 1;
            while k < bins && k <= COLS as u64 {
                self.push(Col::GAP);
                pushed += 1;
                k += 1;
            }
            self.bin_start = self
                .bin_start
                .wrapping_add(bins.wrapping_mul(u64::from(self.bin_us)));
            self.n = 0;
        }
        let f = current_a as f32;
        if self.n == 0 {
            self.mn = f;
            self.mx = f;
            self.sum = 0.0;
        } else {
            self.mn = if f < self.mn { f } else { self.mn };
            self.mx = if f > self.mx { f } else { self.mx };
        }
        self.sum += current_a;
        self.n += 1;
        pushed
    }

    /// Port of `dm_chart_copy()`: copies the columns oldest → newest into `out` (at most
    /// `out.len()`), returns how many.
    pub fn copy(&self, out: &mut [Col]) -> usize {
        let n = self.count().min(out.len());
        let start = (usize::from(self.head) + COLS - n) % COLS;
        for (i, o) in out.iter_mut().take(n).enumerate() {
            *o = self.col[(start + i) % COLS];
        }
        n
    }
}

/// Port of `dm_chart_autoscale()`: log Y axis decades `(lo, hi)` (log10 A, integers) covering all
/// finite values of `cols`, at least `min_span` decades; values below `floor_a` (incl. ≤ 0) count
/// as `floor_a`.
#[must_use]
pub fn autoscale(cols: &[Col], floor_a: f64, min_span: i32) -> (i32, i32) {
    let mut mn = f64::INFINITY;
    let mut mx = f64::NEG_INFINITY;
    for c in cols {
        if c.min_a.is_nan() {
            continue;
        }
        let a = if f64::from(c.min_a) < floor_a {
            floor_a
        } else {
            f64::from(c.min_a)
        };
        let b = if f64::from(c.max_a) < floor_a {
            floor_a
        } else {
            f64::from(c.max_a)
        };
        mn = if a < mn { a } else { mn };
        mx = if b > mx { b } else { mx };
    }
    if mn > mx {
        // no data
        mn = floor_a;
        mx = floor_a;
    }
    let mut l = libm::floor(libm::log10(mn) + 1e-9) as i32;
    let mut h = libm::ceil(libm::log10(mx) - 1e-9) as i32;
    if h <= l {
        h = l + 1;
    }
    while h - l < min_span {
        // grow upwards first, data usually sits near the floor
        if (h - l) % 2 == 0 {
            l -= 1;
        } else {
            h += 1;
        }
    }
    (l, h)
}

/// Port of `dm_chart_y()`: pixel row (0 = top, `height - 1` = bottom) for a current on the log
/// axis `[lo, hi]`, clamped.
#[must_use]
pub fn y(current_a: f64, lo: i32, hi: i32, height: i32) -> i32 {
    if height <= 1 || hi <= lo {
        return 0;
    }
    let v = if current_a > 0.0 {
        libm::log10(current_a)
    } else {
        f64::from(lo)
    };
    let frac = (v - f64::from(lo)) / f64::from(hi - lo);
    let y = libm::round((1.0 - frac) * f64::from(height - 1)) as i32;
    y.clamp(0, height - 1)
}

/// Port of `dm_chart_led_level()`: LED bar graph level 0..=9 on a log scale — 0 below 1 µA, 1
/// from 1 µA, 9 from 0.5 A (8 equal log steps of ×5.16).
#[must_use]
#[allow(clippy::neg_cmp_op_on_partial_ord)] // NaN must give level 0 like in C
pub fn led_level(current_a: f64) -> i32 {
    if !(current_a >= 1e-6) {
        return 0;
    }
    let level =
        1 + libm::floor(libm::log10(current_a / 1e-6) / (libm::log10(5e5) / 8.0) + 1e-9) as i32;
    level.min(9)
}

/// `snprintf`-like sink: truncates silently, always leaves room for the terminating NUL.
struct Trunc<'a> {
    out: &'a mut [u8],
    len: usize,
}

impl Write for Trunc<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let room = self.out.len().saturating_sub(1).saturating_sub(self.len);
        let n = s.len().min(room);
        self.out[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

const PREFIX: [&str; 4] = ["n", "µ", "m", ""]; // 1e-9, 1e-6, 1e-3, 1
const MULT: [&str; 3] = ["1", "10", "100"];

/// Port of `dm_chart_decade_label()`: axis label for the decade 10^`d` A (`"1 µA"`, `"10 µA"`,
/// `"100 µA"`, `"1 mA"`, …, `"10 A"`; `"1e-10 A"` outside nA … A). Written into `out` like
/// `snprintf` (UTF-8, truncated, NUL-terminated); returns the length without the NUL.
pub fn decade_label(d: i32, out: &mut [u8]) -> usize {
    if out.is_empty() {
        return 0;
    }
    let k = if d + 9 >= 0 { (d + 9) / 3 } else { -1 };
    let mut w = Trunc { out, len: 0 };
    if (0..=3).contains(&k) {
        let _ = write!(
            w,
            "{} {}A",
            MULT[((d + 9) % 3) as usize],
            PREFIX[k as usize]
        );
    } else {
        let _ = write!(w, "1e{d} A");
    }
    let n = w.len;
    out[n] = 0;
    n
}
