//! Pure logic of the fast INA228 sampler — port of `dm_sampler.c`:
//! * [`Window`]: running mean/min/max over a display window (all samples, not 10 reads),
//! * [`Blank`]: range-switch transient handling — after MOS1/MOS2 change, the next samples are not
//!   trusted (the in-flight conversion mixed two shunts); they are replaced by the last valid
//!   value and flagged.
//!
//! The CURRENT-from-VSHUNT conversion the sampler uses lives in [`crate::ina228`].

/// Running statistics over a display window (`dm_window_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Window {
    /// Sum of the current samples, A.
    pub sum_a: f64,
    /// Smallest current sample, A (meaningless while `n == 0`).
    pub min_a: f64,
    /// Largest current sample, A (meaningless while `n == 0`).
    pub max_a: f64,
    /// Sum of the voltage samples, V.
    pub sum_v: f64,
    /// Number of current samples.
    pub n: u32,
    /// Number of voltage samples.
    pub n_v: u32,
}

impl Window {
    /// Port of `dm_window_reset()`.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Port of `dm_window_add_current()`.
    pub fn add_current(&mut self, a: f64) {
        if self.n == 0 {
            self.min_a = a;
            self.max_a = a;
        } else {
            self.min_a = if a < self.min_a { a } else { self.min_a };
            self.max_a = if a > self.max_a { a } else { self.max_a };
        }
        self.sum_a += a;
        self.n = self.n.wrapping_add(1);
    }

    /// Port of `dm_window_add_voltage()`.
    pub fn add_voltage(&mut self, v: f64) {
        self.sum_v += v;
        self.n_v = self.n_v.wrapping_add(1);
    }

    /// Port of `dm_window_mean_A()`: 0 for an empty window.
    #[must_use]
    pub fn mean_a(&self) -> f64 {
        if self.n == 0 {
            0.0
        } else {
            self.sum_a / f64::from(self.n)
        }
    }

    /// Port of `dm_window_mean_V()`: 0 for an empty window.
    #[must_use]
    pub fn mean_v(&self) -> f64 {
        if self.n_v == 0 {
            0.0
        } else {
            self.sum_v / f64::from(self.n_v)
        }
    }
}

/// Range-switch blanking state (`dm_blank_t`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blank {
    /// Last seen range (-1 = none yet; kept as the C `int`, a negative input also means "none").
    pub range: i32,
    /// Samples still to blank.
    pub left: u8,
    /// Samples blanked after each switch.
    pub blank_n: u8,
    /// Last valid current, A.
    pub hold_a: f64,
    /// Number of range switches seen.
    pub switches: u32,
}

impl Blank {
    /// Port of `dm_blank_init()`.
    #[must_use]
    pub const fn new(blank_n: u8) -> Self {
        Self {
            range: -1,
            left: 0,
            blank_n,
            hold_a: 0.0,
            switches: 0,
        }
    }

    /// Port of `dm_blank_filter()`: feed one sample (range read at the time of the sample).
    /// Returns the current to use and whether it was replaced by the held value.
    pub fn filter(&mut self, range: i32, current_a: f64) -> (f64, bool) {
        if self.range >= 0 && range != self.range {
            self.left = self.blank_n;
            self.switches = self.switches.wrapping_add(1);
        }
        self.range = range;
        if self.left > 0 {
            self.left -= 1;
            return (self.hold_a, true);
        }
        self.hold_a = current_a;
        (current_a, false)
    }
}
