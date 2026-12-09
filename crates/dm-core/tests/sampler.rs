//! Port of `tests/native/test_sampler.cpp`: CURRENT from VSHUNT, display window, range-switch
//! blanking.
use dm_core::ina228;
use dm_core::sampler::{Blank, Window};

fn raw24(v20: i32) -> u32 {
    ((v20 as u32) << 4) & 0xFF_FFFF
}

fn s20(r: u32) -> i32 {
    let mut v = (r & 0xFF_FFFF) as i32;
    if v & 0x80_0000 != 0 {
        v |= 0xFF00_0000u32 as i32;
    }
    v / 16
}

#[test]
fn current_from_vshunt() {
    // HW pair (mA range, SHUNT_CAL 3568): VSHUNT 33276 -> device 38199/38200 (+-1 LSB).
    let f = |v, cal| s20(ina228::current_raw_from_vshunt(raw24(v), cal));
    assert_eq!(f(33276, 3568), 38200, "HW pair");
    assert_eq!(f(24217, 3568), 27800, "24217*4096/3568 = 27800.68 -> 27800");
    assert_eq!(f(-1000, 3568), -1147, "negative truncates to zero");
    assert_eq!(ina228::current_raw_from_vshunt(raw24(0), 3568), 0, "zero");
    assert_eq!(
        ina228::current_raw_from_vshunt(raw24(5000), 0),
        0,
        "cal 0 guarded"
    );
    assert_eq!(f(0x7FFFF, 1000), 0x7FFFF, "saturates high");
    // Through the Adafruit scaling the result must match current_lsb * value.
    let lsb = ina228::current_lsb(0.1394);
    let ma = ina228::current_ma(ina228::current_raw_from_vshunt(raw24(33276), 3568), lsb);
    assert!(
        (f64::from(ma) - f64::from(38200.0f32 * lsb * 1000.0)).abs() < 1e-3,
        "mA {ma}"
    );
}

#[test]
fn window() {
    let mut w = Window::default();
    w.reset();
    assert!(w.mean_a() == 0.0 && w.mean_v() == 0.0, "empty");
    for i in 0..1000 {
        w.add_current(if i % 100 == 0 { 0.050 } else { 0.007 }); // 1 % pulses at 50 mA
    }
    w.add_voltage(5.0);
    w.add_voltage(5.01);
    assert!(
        (w.mean_a() - (0.99 * 0.007 + 0.01 * 0.050)).abs() < 1e-12,
        "mean {}",
        w.mean_a()
    );
    assert!(
        w.min_a == 0.007 && w.max_a == 0.050,
        "min/max keep the pulse"
    );
    assert!((w.mean_v() - 5.005).abs() < 1e-12, "mean V");
}

#[test]
fn blank() {
    let mut b = Blank::new(2);
    assert_eq!(b.filter(0, 0.001), (0.001, false), "first sample valid");
    assert_eq!(b.filter(0, 0.002), (0.002, false), "same range");
    // switch uA -> mA: two samples held at the last valid value, flagged
    assert_eq!(b.filter(1, 0.300), (0.002, true), "blank 1");
    assert_eq!(b.filter(1, 0.020), (0.002, true), "blank 2");
    assert_eq!(b.filter(1, 0.021), (0.021, false), "valid again");
    assert_eq!(b.switches, 1, "switch counted");
    // bouncing back during blanking restarts it
    b.filter(0, 0.5);
    let (_, bl) = b.filter(1, 0.5);
    assert!(
        bl && b.left == 1 && b.switches == 3,
        "re-trigger: left={}",
        b.left
    );
    let mut b = Blank::new(0);
    b.filter(0, 1.0);
    assert_eq!(b.filter(1, 2.0), (2.0, false), "blank_n 0 = off");
}
