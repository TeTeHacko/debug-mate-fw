//! Current conversion — port of `dm_current.c` (itself a port of the stock `Tool.cpp`).
//!
//! Stock current (`FunctionPowerState.cpp`):
//! `I [A] = max(0, ina228.readCurrent() [mA] / 1000 + getCompensation() [A])`,
//! where `getCompensation()` = clamp(polynomial(`U_shunt`) × range correction) + EEPROM coefficient.
//!
//! Constants and the order of operations are verbatim: the tests compare every output bit for bit
//! with hashes of the stock outputs (`tests/native/golden_current.h`). Do not rewrite the polynomials
//! into "more readable" forms — that changes rounding. Rust never contracts `a * b + c` into an FMA,
//! so no compiler flag is needed for that (the C build needs `-ffp-contract=off`).
//!
//! Difference from stock (intentional, results unchanged): stock reads MOS1/MOS2 twice, here one
//! snapshot of the range is passed in.

/// Number of `f64` coefficients of the factory calibration (456 B from address 0 of EEPROM 0x50).
pub const CALIB_N_VALUES: usize = 57;

/// Factory calibration, layout identical to stock `EEPROM_VALUE_T`.
///
/// Indices: `[0..12]` µA range (offset 0), `[12..24]` mA (offset 12), `[24..36]` A (offset 24),
/// `[37..51]` fifths of segments 6/7/8 for the A range, `[52..56]` fifths of segment 10 for the mA
/// range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calib {
    /// The coefficients in mA.
    pub value: [f64; CALIB_N_VALUES],
}

impl Calib {
    /// All coefficients zero (no EEPROM / unreadable EEPROM).
    pub const ZERO: Self = Self {
        value: [0.0; CALIB_N_VALUES],
    };
}

/// HW auto-range by (MOS1, MOS2). Shunt values = stock `DisplayContext::updateShuntOfINA()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Range {
    /// (0,0): 9.936290 Ω, max 7 mA — µA range.
    Low = 0,
    /// (1,0): 1.023875 Ω, max 139.4 mA — mA range.
    Mid = 1,
    /// (1,1): 0.1075482 Ω, max 1.5 A — A range.
    High = 2,
    /// (0,1): stock does not handle this (offset 0, clamp to [0,0]).
    Invalid = 3,
}

impl Range {
    /// The range from the levels of the MOS1 / MOS2 inputs.
    #[must_use]
    pub fn from_mos(mos1: bool, mos2: bool) -> Self {
        match (mos1, mos2) {
            (false, false) => Self::Low,
            (true, false) => Self::Mid,
            (true, true) => Self::High,
            (false, true) => Self::Invalid,
        }
    }

    /// Stock offset into the EEPROM table (0 / 12 / 24; `Invalid` → 0).
    #[must_use]
    pub fn offset(self) -> usize {
        match self {
            Self::Mid => 12,
            Self::High => 24,
            Self::Low | Self::Invalid => 0,
        }
    }
}

/// Result of `calCompensationByShuntVol()`: base correction \[mA\] and an index into [`Calib`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompSeg {
    /// Base correction from the segment's polynomial, mA.
    pub base_ma: f64,
    /// Index of the EEPROM coefficient (`None` = no correction).
    pub seg_idx: Option<usize>,
}

struct ClampSeg {
    umin: f64,
    umax: f64,
    cmin_ma: f64,
    cmax_ma: f64,
}

const fn cs(umin: f64, umax: f64, cmin_ma: f64, cmax_ma: f64) -> ClampSeg {
    ClampSeg {
        umin,
        umax,
        cmin_ma,
        cmax_ma,
    }
}

#[rustfmt::skip]
const CLAMP_10: [ClampSeg; 8] = [
    cs(0.0, 9.86e-05, -8.48112692237e-05, -4.69616047198e-05),
    cs(9.86e-05, 0.002075875, -8.61787944278e-04, -8.48112692237e-05),
    cs(0.002075875, 0.00213061, -9.52794616127e-03, -8.61787944278e-04),
    cs(0.00213061, 0.005489525, -9.52794616127e-03, -5.97878307524e-04),
    cs(0.005489525, 0.00795575, -5.97878307524e-04, 1.41867587583e-02),
    cs(0.00795575, 0.010019594, -1.56392297064e-02, 1.41867587583e-02),
    cs(0.010019594, 0.021018875, -1.56392297064e-02, 4.45660115955e-03),
    cs(0.021018875, 0.02638275, 4.45660115955e-03, 4.45660115955e-03),
];

#[rustfmt::skip]
const CLAMP_1L: [ClampSeg; 2] = [
    cs(0.005489525, 0.00795575, -1.92964802838e-03, 2.35871423428e-02),
    cs(0.00795575, 0.010000000, -3.32966809910e-02, 2.35871423428e-02),
];

#[rustfmt::skip]
const CLAMP_1H: [ClampSeg; 8] = [
    cs(0.010000000, 0.010019594, 1.99173356672e-02, 1.99174131238e-02),
    cs(0.010019594, 0.021018875, 1.99174131238e-02, 2.00495119225e-02),
    cs(0.021018875, 0.02638275, 1.96273396812e-02, 2.00495119225e-02),
    cs(0.02638275, 0.047608391, 1.92620376901e-02, 1.96273396812e-02),
    cs(0.047608391, 0.076459006, 1.92620376901e-02, 1.97879914415e-02),
    cs(0.076459006, 0.101737855, 1.95208084211e-02, 1.97879914415e-02),
    cs(0.101737855, 0.104738533, 1.95208084211e-02, 1.99486497893e-02),
    cs(0.104738533, 0.1075482, 1.87823399531e-02, 1.99486497893e-02),
];

#[rustfmt::skip]
const CLAMP_01: [ClampSeg; 7] = [
    cs(0.010019594, 0.021018875, -3.26653169049e-01, -3.22430462952e-02),
    cs(0.021018875, 0.02638275, -3.26653169049e-01, 6.14246995043e-01),
    cs(0.02638275, 0.047608391, 6.14246995043e-01, 1.42839977400e+00),
    cs(0.047608391, 0.076459006, 2.56200556005e-01, 1.42839977400e+00),
    cs(0.076459006, 0.101737855, 2.56200556005e-01, 8.51674448332e-01),
    cs(0.101737855, 0.104738533, -1.01860564654e-01, 8.51674448332e-01),
    cs(0.104738533, 0.1075482, -1.01860564654e-01, 2.49750767675e+00),
];

/// Index of the fifth of segment `[lo, hi]` for the EEPROM fine calibration. Stock does not check
/// that the quotient stays below 5 — at the upper bound it gives 5, which for segment 10 (base 52)
/// reads `value[57]` out of bounds. Clamped to 4; a test shows no real VSHUNT code lands there.
fn fifth_idx(u: f64, lo: f64, hi: f64) -> usize {
    let seg_interval = (hi - lo) / 5.0;
    let idx = ((u - lo) / seg_interval) as i32; // C (int): truncation toward zero
    idx.clamp(0, 4) as usize
}

fn fine_or_base(calib: &Calib, fine_idx: usize, base_idx: usize) -> usize {
    if calib.value[fine_idx] == 0.0 {
        base_idx
    } else {
        fine_idx
    }
}

/// Port of `calCompensationByShuntVol(U [V], offset)`.
#[must_use]
#[rustfmt::skip]
pub fn comp_by_shunt_voltage(u: f64, offset: usize, calib: &Calib) -> CompSeg {
    let (i, seg) = if u > 0.0 && u <= 1e-06 {
        (0.0, None)
    } else if u > 1e-06 && u <= 9.86e-05 {
        (-4.96717885515552e-05 + u * (-1.15024973780837) + u * u * (7.50380233713587e+03), Some(0))
    } else if u > 9.86e-05 && u <= 0.002075875 {
        (-1.17572123826341e-04 + u * (-3.76425950965523e-01) + u * u * (-2.64636863429469e+01), Some(1))
    } else if u > 0.002075875 && u <= 0.00213061 {
        (4.00173135933271e-01 + u * (-1.93091389761448e+02) + u * u * (-8.12502147858271e-01), Some(2))
    } else if u > 0.00213061 && u <= 0.005489525 {
        (2.80464450771294e+01 + u * (-1.06774687954604e+04) + u * u * (1.01433693037010e+06), Some(3))
    } else if u > 0.005489525 && u <= 0.00795575 {
        (4.15192674006609e-01 + u * (-1.37494120471743e+02) + u * u * (1.11074715236611e+04), Some(4))
    } else if u > 0.00795575 && u <= 0.010019594 {
        (4.73398883967983e+01 + u * (-9.45635027923620e+03) + u * u * (4.71917518500573e+05), Some(5))
    } else if u > 0.010019594 && u <= 0.021018875 {
        let seg = if offset == 24 { fine_or_base(calib, 37 + fifth_idx(u, 0.010019594, 0.021018875), 6) } else { 6 };
        (-4.94687661493529e+00 + u * (7.42737702877842e+02) + u * u * (-2.48740191915014e+04), Some(seg))
    } else if u > 0.021018875 && u <= 0.02638275 {
        let seg = if offset == 24 { fine_or_base(calib, 42 + fifth_idx(u, 0.021018875, 0.02638275), 7) } else { 7 };
        (-7.42724335142089e+02 + u * (6.33783048995403e+04) + u * u * (-1.33432949251484e+06), Some(seg))
    } else if u > 0.02638275 && u <= 0.047608391 {
        let seg = if offset == 24 { fine_or_base(calib, 47 + fifth_idx(u, 0.02638275, 0.047608391), 8) } else { 8 };
        (5.94080582648901e+01 + u * (-2.80934246583276e+03) + u * u * (3.34248352232072e+04), Some(seg))
    } else if u > 0.047608391 && u <= 0.076459006 {
        (-2.69169784448099e+01 + u * (8.67709858761791e+02) + u * u * (-6.70079569468977e+03), Some(9))
    } else if u > 0.076459006 && u <= 0.101737855 {
        let seg = if offset == 12 { fine_or_base(calib, 52 + fifth_idx(u, 0.076459006, 0.101737855), 10) } else { 10 };
        (9.49616304079839e+01 + u * (-2.16873837281881e+03) + u * u * (1.22241630543939e+04), Some(seg))
    } else if u > 0.101737855 && u <= 0.104738533 {
        (2.25813965130917e+03 + u * (-4.64186589084307e+04) + u * u * (2.37333030351984e+05), Some(11))
    } else if u > 0.104738533 && u <= 0.1075482 {
        // Same polynomial as segment 11 — in stock too.
        (2.25813965130917e+03 + u * (-4.64186589084307e+04) + u * u * (2.37333030351984e+05), Some(12))
    } else {
        (0.0, None)
    };
    CompSeg { base_ma: i, seg_idx: seg }
}

/// Port of `getShuntVoltage()` without reading HW: `U_shunt` \[V\] clamped per range.
#[must_use]
#[allow(clippy::manual_clamp)] // stock order of the two comparisons, NaN passes through
pub fn clamp_shunt_voltage(mut shunt_v: f64, range: Range) -> f64 {
    match range {
        Range::Low => {
            if shunt_v > 0.020702038 {
                shunt_v = 0.020702038;
            }
        }
        Range::Mid => {
            if shunt_v < 0.004849256 {
                shunt_v = 0.004849256;
            }
            if shunt_v > 0.130323311 {
                shunt_v = 0.130323311;
            }
        }
        Range::High | Range::Invalid => {}
    }
    shunt_v
}

fn find_clamp(tab: &[ClampSeg], u: f64, cmin: &mut f64, cmax: &mut f64) {
    if let Some(s) = tab.iter().find(|s| u >= s.umin && u < s.umax) {
        *cmin = s.cmin_ma;
        *cmax = s.cmax_ma;
    }
}

/// Port of `getCompensation()`: `shunt_mv` = `readShuntVoltage()` (see [`crate::ina228::shunt_mv`]).
/// Returns A. Stock converts to V as `float / int` → `float`; the same here, for bit-exact parity.
#[must_use]
#[allow(clippy::similar_names)] // stock names: cmin / cmax
pub fn compensation_a(shunt_mv: f32, range: Range, calib: &Calib) -> f64 {
    const P0: f64 = 0.945438167;
    const P1: f64 = -45.633764711;
    const DL: f64 = -0.001059181;
    const GL: f64 = 1.011767876;
    const DH: f64 = 0.019902946;
    const GH: f64 = -0.000451617;
    const G01: f64 = 1.006524039;
    let (mut cmin_ma, mut cmax_ma) = (0.0, 0.0);
    let offset = range.offset();

    let shunt_v = clamp_shunt_voltage(f64::from(shunt_mv / 1000.0), range);
    let r = comp_by_shunt_voltage(shunt_v, offset, calib);
    let mut comp = r.base_ma;

    match range {
        Range::Low => {
            comp *= P0 + P1 * shunt_v;
            find_clamp(&CLAMP_10, shunt_v, &mut cmin_ma, &mut cmax_ma);
        }
        Range::Mid => {
            comp = if shunt_v < 0.01 {
                DL + GL * comp
            } else {
                DH + GH * comp
            };
            // Stock walks both tables, 1H overwrites 1L (the ranges do not overlap).
            find_clamp(&CLAMP_1L, shunt_v, &mut cmin_ma, &mut cmax_ma);
            find_clamp(&CLAMP_1H, shunt_v, &mut cmin_ma, &mut cmax_ma);
        }
        Range::High => {
            comp *= G01;
            find_clamp(&CLAMP_01, shunt_v, &mut cmin_ma, &mut cmax_ma);
        }
        // (0,1): stock leaves cmin = cmax = 0 → the base is clamped to 0.
        Range::Invalid => {}
    }

    // Not f64::clamp: that panics on cmin > cmax and differs for NaN.
    if comp < cmin_ma {
        comp = cmin_ma;
    }
    if comp > cmax_ma {
        comp = cmax_ma;
    }

    if let Some(seg) = r.seg_idx {
        comp += if seg > 36 {
            calib.value[seg]
        } else {
            calib.value[offset + seg]
        };
    }

    comp / 1000.0
}

/// Stock composition of one current sample: `max(0.0, current_mA / 1000 + comp_A)` with the same
/// float/double semantics (`float / int` → `float`, then `+ double`). Returns A.
#[must_use]
pub fn stock_current_a(current_ma: f32, comp_a: f64) -> f64 {
    let cur = f64::from(current_ma / 1000.0) + comp_a;
    // Arduino `_max(0.0, cur)`: keeps -0.0 and NaN as they are.
    if 0.0 > cur { 0.0 } else { cur }
}

/// Current conversion mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum CompMode {
    /// Stock compensation (polynomials + EEPROM, clamped at 0).
    Stock = 0,
    /// The INA228 CURRENT value with the nominal shunt only — no compensation, no clamp (a negative
    /// value shows the zero offset). Default: against reference resistors the stock compensation
    /// added a constant ~0.8 µA in the µA range and ~1.8 µA in the mA range at no load.
    #[default]
    Raw = 1,
}

/// One current sample in A by the mode.
#[must_use]
pub fn current_a(current_ma: f32, comp_a: f64, mode: CompMode) -> f64 {
    match mode {
        CompMode::Raw => f64::from(current_ma) / 1000.0,
        CompMode::Stock => stock_current_a(current_ma, comp_a),
    }
}

/// Below this current the mA range deserves a hint (see [`range_stuck_hint`]).
pub const RANGE_HINT_BELOW_A: f64 = 1e-3;

/// The HW auto-range stays in the mA range after a load above ~7.4 mA (its comparator only returns
/// on a reverse current), and below about 1 mA the readings there are ~±20 µA noisy: true when that
/// deserves a hint to the user.
#[must_use]
pub fn range_stuck_hint(range: Range, current_a: f64) -> bool {
    range == Range::Mid && current_a.abs() < RANGE_HINT_BELOW_A
}

/// Stock load voltage: `(bus_uV / 1000 - shunt_mV) / 1000` in `f32` arithmetic. Returns V.
#[must_use]
pub fn stock_load_voltage_v(bus_uv: f32, shunt_mv: f32) -> f64 {
    f64::from((bus_uv / 1000.0 - shunt_mv) / 1000.0)
}
