//! INA228 register scaling vs. the `Adafruit_INA228.cpp` expressions — the Rust twin of
//! `test_ina228_scaling` in `tests/native/test_current.cpp`.
use dm_core::ina228;

/// Adafruit's expressions with C's promotions spelled out (float op double → double).
mod ada {
    fn sext(raw: u32) -> i32 {
        let mut v = raw as i32;
        if v & 0x80_0000 != 0 {
            v |= 0xFF00_0000u32 as i32;
        }
        v
    }
    pub fn shunt_cal(shunt_res: f32, max_current: f32, adcrange: bool) -> u32 {
        let scale: f32 = if adcrange { 4.0 } else { 1.0 };
        let lsb = max_current / (1u32 << 19) as f32;
        let cal =
            (13107.2 * 1000000.0 * f64::from(shunt_res) * f64::from(lsb) * f64::from(scale)) as f32;
        cal as u32
    }
    pub fn shunt_mv(raw: u32, adcrange: bool) -> f32 {
        let scale: f32 = if adcrange { 78.125 } else { 312.5 };
        (f64::from(sext(raw) as f32) / 16.0 * f64::from(scale) / 1000000.0) as f32
    }
    pub fn bus_uv(raw: u32) -> f32 {
        (f64::from((raw >> 4) as f32) * 195.3125) as f32
    }
    pub fn current_ma(raw: u32, lsb: f32) -> f32 {
        (f64::from(sext(raw) as f32) / 16.0 * f64::from(lsb) * 1000.0) as f32
    }
}

const RANGES: [(f32, f32); 3] = [(9.936290, 0.0070), (1.023875, 0.1394), (0.1075482, 1.5)];

#[test]
fn shunt_cal() {
    for (ohm, max) in RANGES {
        for adc in [false, true] {
            let want = ada::shunt_cal(ohm, max, adc);
            assert!(want < 0x8000);
            assert_eq!(
                u32::from(ina228::shunt_cal(ohm, max, adc)),
                want,
                "{ohm} Ω {max} A adc={adc}"
            );
        }
    }
    // 13107.2e6 * R * Imax / 2^19, truncated.
    assert_eq!(ina228::shunt_cal(9.936290, 0.0070, false), 1738);
    assert_eq!(ina228::shunt_cal(1.023875, 0.1394, false), 3568);
    assert_eq!(ina228::shunt_cal(0.1075482, 1.5, false), 4033);
}

#[test]
fn register_scaling_all_codes() {
    let lsbs = RANGES.map(|(_, max)| ina228::current_lsb(max));
    for code in 0..1u32 << 20 {
        let raw = code << 4;
        for adc in [false, true] {
            assert_eq!(
                ina228::shunt_mv(raw, adc).to_bits(),
                ada::shunt_mv(raw, adc).to_bits(),
                "{raw:#x}"
            );
        }
        assert_eq!(
            ina228::bus_uv(raw).to_bits(),
            ada::bus_uv(raw).to_bits(),
            "{raw:#x}"
        );
        for lsb in lsbs {
            assert_eq!(
                ina228::current_ma(raw, lsb).to_bits(),
                ada::current_ma(raw, lsb).to_bits(),
                "{raw:#x}"
            );
        }
    }
    assert!(ina228::shunt_mv(0x7F_FFF0, false) > 163.83);
    assert_eq!(ina228::shunt_mv(0x80_0000, false), -163.84);
    assert_eq!(ina228::bus_uv(0x10), 195.3125);
}

fn raw24(v20: i32) -> u32 {
    ((v20 as u32) << 4) & 0xFF_FFFF
}
fn s20(r: u32) -> i32 {
    ((r << 8) as i32) >> 12
}

#[test]
fn current_from_vshunt() {
    // HW pair (mA range, SHUNT_CAL 3568): VSHUNT 33276 → device 38199/38200 (±1 LSB).
    assert_eq!(
        s20(ina228::current_raw_from_vshunt(raw24(33276), 3568)),
        38200
    );
    assert_eq!(
        s20(ina228::current_raw_from_vshunt(raw24(24217), 3568)),
        27800
    ); // 27800.68 truncated
    assert_eq!(
        s20(ina228::current_raw_from_vshunt(raw24(-1000), 3568)),
        -1147
    ); // toward zero
    assert_eq!(ina228::current_raw_from_vshunt(raw24(0), 3568), 0);
    assert_eq!(ina228::current_raw_from_vshunt(raw24(5000), 0), 0);
    assert_eq!(
        s20(ina228::current_raw_from_vshunt(raw24(0x7FFFF), 1000)),
        0x7FFFF
    ); // saturates
    assert_eq!(
        s20(ina228::current_raw_from_vshunt(raw24(-0x80000), 1000)),
        -0x80000
    );
    let lsb = ina228::current_lsb(0.1394);
    let ma = ina228::current_ma(ina228::current_raw_from_vshunt(raw24(33276), 3568), lsb);
    assert!((ma - 38200.0 * lsb * 1000.0).abs() < 1e-3, "{ma}");
}
