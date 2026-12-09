//! Parity of the current conversion with the stock firmware — the Rust twin of
//! `tests/native/test_current.cpp`.
//!
//! The stock outputs are represented by FNV-1a hashes in `tests/native/golden_current.h` (generated
//! from the stock `Tool.cpp`, which has no license and is not part of the public tree); the port's
//! outputs must hash to exactly the same values. The golden hashes and the real calibration vector
//! are read from the C test headers, so both ports are checked against one source.
use dm_core::current::{
    CALIB_N_VALUES, Calib, CompMode, Range, clamp_shunt_voltage, comp_by_shunt_voltage,
    compensation_a, current_a, range_stuck_hint, stock_current_a, stock_load_voltage_v,
};
use dm_core::ina228;

const GOLDEN_H: &str = include_str!("../../../tests/native/golden_current.h");
const VECTORS_H: &str = include_str!("../../../tests/native/current_vectors.h");

/// The text between the first `{` after `name` and its matching `}`.
fn c_initializer<'a>(src: &'a str, name: &str) -> &'a str {
    let start = src.find(name).unwrap_or_else(|| panic!("{name} not found"));
    let body = &src[start..];
    let open = body.find('{').expect("{");
    let mut depth = 0;
    for (i, c) in body[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return &body[open + 1..open + i];
                }
            }
            _ => {}
        }
    }
    panic!("unterminated initializer of {name}");
}

/// Comma-separated C literals, `//` comments and braces dropped.
fn c_literals(init: &str) -> Vec<&str> {
    init.lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .flat_map(|l| l.split([',', '{', '}']))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

fn golden_comp() -> [[u64; 4]; 4] {
    let v: Vec<u64> = c_literals(c_initializer(GOLDEN_H, "kGoldenComp"))
        .iter()
        .map(|s| {
            u64::from_str_radix(s.trim_start_matches("0x").trim_end_matches("ull"), 16).unwrap()
        })
        .collect();
    assert_eq!(v.len(), 16);
    core::array::from_fn(|k| core::array::from_fn(|r| v[k * 4 + r]))
}

fn golden_scalar(name: &str) -> &str {
    let line = GOLDEN_H.lines().find(|l| l.contains(name)).unwrap();
    line.split('=').nth(1).unwrap().trim().trim_end_matches(';')
}

fn real_calib() -> Calib {
    let v: Vec<f64> = c_literals(c_initializer(VECTORS_H, "kRealCalib["))
        .iter()
        .map(|s| s.parse().unwrap())
        .collect();
    assert_eq!(v.len(), CALIB_N_VALUES);
    Calib {
        value: v.try_into().unwrap(),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Zero,
    Random,
    Sparse,
    Real,
}
const KINDS: [Kind; 4] = [Kind::Zero, Kind::Random, Kind::Sparse, Kind::Real];

/// The EEPROM sets of `current_vectors.h`: the same LCG, seed and order.
fn make_calibs() -> [Calib; 4] {
    let mut rng: u64 = 0x9E3779B97F4A7C15;
    let mut rnd_unit = move || {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (rng >> 11) as f64 / (1u64 << 53) as f64
    };
    KINDS.map(|kind| {
        if kind == Kind::Real {
            return real_calib();
        }
        let mut c = Calib::ZERO;
        for (i, v) in c.value.iter_mut().enumerate() {
            *v = if kind == Kind::Zero {
                0.0
            } else {
                (rnd_unit() - 0.5) * 0.1
            };
            if kind == Kind::Sparse && i >= 37 && i % 2 == 0 {
                *v = 0.0;
            }
        }
        c
    })
}

/// FNV-1a 64 over the exact bit patterns (little-endian, as on the x86 host that made the hashes).
struct Fnv(u64);
impl Fnv {
    fn new() -> Self {
        Self(0xcbf29ce484222325)
    }
    fn bytes(&mut self, b: &[u8]) {
        for &x in b {
            self.0 = (self.0 ^ u64::from(x)).wrapping_mul(0x100000001b3);
        }
    }
    fn f64(&mut self, v: f64) {
        self.bytes(&v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.bytes(&v.to_le_bytes());
    }
}

/// (MOS1, MOS2) in the order of `kRanges` in `current_vectors.h`.
const RANGES: [(bool, bool); 4] = [(false, false), (true, false), (true, true), (false, true)];

#[test]
fn range_from_mos() {
    assert_eq!(Range::from_mos(false, false), Range::Low);
    assert_eq!(Range::from_mos(true, false), Range::Mid);
    assert_eq!(Range::from_mos(true, true), Range::High);
    assert_eq!(Range::from_mos(false, true), Range::Invalid);
    let offsets = [Range::Low, Range::Mid, Range::High, Range::Invalid].map(Range::offset);
    assert_eq!(offsets, [0, 12, 24, 0]);
}

/// Main parity test: all VSHUNT codes × ranges × EEPROM sets, hashed and compared with stock.
#[test]
fn compensation_exhaustive() {
    let golden = golden_comp();
    let calibs = make_calibs();
    for (k, calib) in calibs.iter().enumerate() {
        for (ri, &(m1, m2)) in RANGES.iter().enumerate() {
            let range = Range::from_mos(m1, m2);
            let mut h = Fnv::new();
            let mut nonzero = 0u32;
            for code in 0..1u32 << 20 {
                let got = compensation_a(ina228::shunt_mv(code << 4, false), range, calib);
                h.f64(got);
                nonzero += u32::from(got != 0.0);
            }
            assert_eq!(
                h.0, golden[k][ri],
                "calib {k} range {range:?}: hash {:016x}",
                h.0
            );
            if !(KINDS[k] == Kind::Zero && range == Range::Invalid) {
                assert!(
                    nonzero > 1000,
                    "calib {k} range {range:?}: only {nonzero} non-zero"
                );
            }
        }
    }
}

const FIFTH_SEGS: [(f64, f64); 4] = [
    (0.010019594, 0.021018875),
    (0.021018875, 0.02638275),
    (0.02638275, 0.047608391),
    (0.076459006, 0.101737855),
];

/// Stock computes fifth index 5 at the upper end of these segments; the port clamps to 4.
fn stock_fifth_is_5(u: f64) -> bool {
    FIFTH_SEGS
        .iter()
        .find(|&&(lo, hi)| u > lo && u <= hi)
        .is_some_and(|&(lo, hi)| ((u - lo) / ((hi - lo) / 5.0)) as i32 >= 5)
}

/// No real VSHUNT code reaches fifth no. 5, so the clamp does not affect parity.
#[test]
fn fifth_index_unreachable() {
    let ranges = [Range::Low, Range::Mid, Range::High, Range::Invalid];
    for code in 0..1u32 << 20 {
        let mv = ina228::shunt_mv(code << 4, false);
        for rg in ranges {
            let u = clamp_shunt_voltage(f64::from(mv / 1000.0), rg);
            assert!(
                !stock_fifth_is_5(u),
                "code {code:#x} range {rg:?} hits fifth no. 5"
            );
        }
    }
}

#[test]
fn fifth_index_clamped() {
    let calib = Calib {
        value: [1.0; CALIB_N_VALUES],
    };
    let r = comp_by_shunt_voltage(0.101737855, 12, &calib);
    assert!(matches!(r.seg_idx, Some(52..=56)), "{r:?}");
    let r = comp_by_shunt_voltage(0.021018875, 24, &calib);
    assert!(matches!(r.seg_idx, Some(37..=41)), "{r:?}");
}

const SEG_BOUNDS: [f64; 15] = [
    0.0,
    1e-06,
    9.86e-05,
    0.002075875,
    0.00213061,
    0.005489525,
    0.00795575,
    0.010019594,
    0.021018875,
    0.02638275,
    0.047608391,
    0.076459006,
    0.101737855,
    0.104738533,
    0.1075482,
];

/// Dense sweep directly through the segment lookup (off the ADC grid, the exact boundaries and their
/// neighbouring doubles), hashed like the stock `calCompensationByShuntVol()`.
#[test]
fn segments_sweep() {
    let calib = make_calibs()[2]; // sparse
    let mut h = Fnv::new();
    let mut compared = 0i64;
    let mut visit = |u: f64| {
        for offset in [0, 12, 24] {
            if stock_fifth_is_5(u) && offset != 0 {
                continue; // the intentional deviation (index 5 → 4)
            }
            let got = comp_by_shunt_voltage(u, offset, &calib);
            h.f64(got.base_ma);
            h.i32(got.seg_idx.map_or(-1, |i| i as i32));
            compared += 1;
        }
    };
    for b in SEG_BOUNDS {
        let mut x = b;
        for _ in 0..4 {
            x = x.next_down();
        }
        for _ in 0..9 {
            visit(x);
            x = x.next_up();
        }
    }
    let mut u = -0.01;
    while u < 0.2 {
        visit(u);
        u += 1.3e-7;
    }
    assert_eq!(
        compared,
        golden_scalar("kGoldenSweepCount").parse::<i64>().unwrap()
    );
    let want = u64::from_str_radix(
        golden_scalar("kGoldenSweep ")
            .trim_start_matches("0x")
            .trim_end_matches("ull"),
        16,
    );
    assert_eq!(h.0, want.unwrap(), "segment sweep hash {:016x}", h.0);
}

#[test]
fn known_values() {
    let zero = Calib::ZERO;
    // The µA range at U=0 falls into CLAMP_10[0]: stock clamps the base 0 to cmax.
    assert_eq!(
        compensation_a(0.0, Range::Low, &zero),
        -4.69616047198e-05 / 1000.0
    );
    for rg in [Range::Mid, Range::High, Range::Invalid] {
        assert_eq!(compensation_a(0.0, rg, &zero), 0.0, "{rg:?}");
    }
    assert_eq!(compensation_a(-1.0, Range::Low, &zero), 0.0);
    assert_eq!(compensation_a(-1.0, Range::High, &zero), 0.0);
    assert_eq!(clamp_shunt_voltage(0.5, Range::Low), 0.020702038);
    assert_eq!(clamp_shunt_voltage(0.0, Range::Mid), 0.004849256);
    assert_eq!(clamp_shunt_voltage(0.5, Range::Mid), 0.130323311);
    assert_eq!(clamp_shunt_voltage(0.5, Range::High), 0.5);
    for code in (0..1u32 << 20).step_by(97) {
        let mv = ina228::shunt_mv(code << 4, false);
        for rg in [Range::Low, Range::Mid, Range::High] {
            let c = compensation_a(mv, rg, &zero);
            assert!(c.abs() < 0.003, "comp {c} A at {mv} mV {rg:?}");
        }
    }
}

#[test]
fn stock_composition() {
    for c in [0.0f32, -0.0, 1.5, -0.2, 123.456, -1e-9, 1500.0, f32::NAN] {
        for k in [0.0, -0.0, 1e-5, -2e-4, 3.3e-3, -1e-3] {
            let b = f64::from(c / 1000.0) + k;
            let want = if 0.0 > b { 0.0 } else { b };
            let got = stock_current_a(c, k);
            assert!(
                want.to_bits() == got.to_bits() || (want.is_nan() && got.is_nan()),
                "{c} {k}"
            );
        }
    }
    for b in [0.0f32, 3300000.0, 5012345.6, 195.3125] {
        for s in [0.0f32, 12.5, -0.3, 163.0] {
            let want = f64::from((b / 1000.0 - s) / 1000.0);
            assert_eq!(
                want.to_bits(),
                stock_load_voltage_v(b, s).to_bits(),
                "{b} {s}"
            );
        }
    }
}

#[test]
fn comp_mode() {
    assert_eq!(CompMode::default(), CompMode::Raw);
    assert!(range_stuck_hint(Range::Mid, 154e-6) && range_stuck_hint(Range::Mid, 0.0));
    assert!(range_stuck_hint(Range::Mid, -2e-6));
    assert!(!range_stuck_hint(Range::Mid, 7.4e-3) && !range_stuck_hint(Range::Mid, 1e-3));
    assert!(!range_stuck_hint(Range::Low, 9e-6) && !range_stuck_hint(Range::High, 0.0));
    assert!(!range_stuck_hint(Range::Invalid, 0.0));
    assert_eq!(
        current_a(1.5, 7.6e-7, CompMode::Stock),
        stock_current_a(1.5, 7.6e-7)
    );
    assert_eq!(current_a(1.5, 7.6e-7, CompMode::Raw), 1.5e-3);
    assert!(current_a(-0.0003, 0.0, CompMode::Raw) < 0.0);
    assert_eq!(current_a(-0.0003, 0.0, CompMode::Stock), 0.0);
}
