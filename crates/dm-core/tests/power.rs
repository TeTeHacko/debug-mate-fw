//! Port of `tests/native/test_power.cpp`: statistics (Ah/Wh integration with the correct /3600),
//! calibration validation, formatting.
use dm_core::current::Calib;
use dm_core::power::{
    Hold, Readout, Stats, calib_valid, display_filter, ema, fmt_hms, fmt_si, stock_average_current,
};

fn near(a: f64, b: f64, rel: f64) -> bool {
    (a - b).abs() <= rel * b.abs()
}

fn si(v: f64, unit: &str) -> String {
    let mut b = [0u8; 32];
    let n = fmt_si(&mut b, v, unit);
    assert_eq!(b[n], 0, "NUL terminated");
    String::from_utf8(b[..n].to_vec()).unwrap()
}

#[test]
fn stats_constant_load() {
    // 100 mA at 5 V for 1 h, samples every 200 ms (5 Hz like stock) -> 0.1 Ah, 0.5 Wh.
    let mut s = Stats::default();
    s.reset();
    let mut t: u32 = 12345;
    for _ in 0..=5 * 3600 {
        s.add(0.1, 0.5, u64::from(t) * 1000);
        t += 200;
    }
    assert!(near(s.charge_ah, 0.1, 1e-9), "Ah={:.12}", s.charge_ah);
    assert!(near(s.energy_wh, 0.5, 1e-9), "Wh={:.12}", s.energy_wh);
    assert_eq!(s.elapsed_s(u64::from(t - 200) * 1000), 3600, "time");
    // Stock bug: /1000/360 would give 10x too much - a safeguard that we do not have it.
    assert!(!near(s.charge_ah, 1.0, 0.01), "stock /360 bug");
}

#[test]
fn stats_pulses() {
    // 10 uA background + a 50 mA pulse of 5 ms every second (BLE TX), sampled every 1 ms, 10 min.
    let mut s = Stats::default();
    let mut expect_ah = 0.0;
    for ms in 0..=600_000u32 {
        let i = if ms % 1000 < 5 { 0.050 } else { 10e-6 };
        if ms > 0 {
            expect_ah += i / 3_600_000.0;
        }
        s.add(i, i * 3.3, u64::from(ms) * 1000);
    }
    assert!(
        near(s.charge_ah, expect_ah, 1e-9),
        "pulses Ah={} exp={expect_ah}",
        s.charge_ah
    );
    assert!(
        s.max_a == 0.050 && s.min_a == 10e-6,
        "min/max {} {}",
        s.min_a,
        s.max_a
    );
    assert!(
        near(
            s.charge_ah * 1000.0,
            (0.050 * 0.005 + 10e-6 * 0.995) / 3.6 * 600.0 / 1000.0 * 1000.0,
            1e-3
        ),
        "pulses ~ analytic: {} mAh",
        s.charge_ah * 1000.0
    );
}

#[test]
fn stats_misc() {
    let mut s = Stats::default();
    assert_eq!(s.elapsed_s(5_000_000), 0, "before a sample");
    s.add(0.2, 1.0, 1_000_000);
    assert!(
        s.charge_ah == 0.0 && s.samples == 1,
        "the first sample does not integrate"
    );
    s.add(0.1, 0.5, 2_000_000);
    assert!(
        s.min_a == 0.1 && s.max_a == 0.2 && s.min_w == 0.5 && s.max_w == 1.0,
        "min/max"
    );
    s.reset();
    // us resolution: kS/s samples 200 us apart must integrate (ms resolution would give dt = 0)
    let mut us = 0u64;
    while us <= 3_600_000_000 {
        s.add(1.0, 1.0, 10_000_000_000 + us);
        us += 200;
    }
    assert!(
        near(s.charge_ah, 1.0, 1e-9),
        "5 kS/s for 1 h at 1 A = 1 Ah: {}",
        s.charge_ah
    );
    assert_eq!(s.elapsed_s(10_000_000_000 + 3_600_000_000), 3600, "elapsed");
}

#[test]
fn average() {
    let a = [0.001, 0.002, 0.003];
    assert_eq!(stock_average_current(&a), 0.002, "avg");
    assert_eq!(
        stock_average_current(&[0.0000005, 0.000001]),
        0.0,
        "<= 1 uA -> 0"
    );
    assert_eq!(stock_average_current(&[]), 0.0, "empty");
}

#[test]
fn calib_validation() {
    let mut c = Calib::ZERO;
    assert!(!calib_valid(&c), "all zeros");
    c.value[30] = 5.209837;
    assert!(calib_valid(&c), "real value");
    c.value[3] = f64::NAN;
    assert!(!calib_valid(&c), "NaN (blank EEPROM 0xFF...)");
    c.value = [f64::from_bits(u64::MAX); 57]; // memset 0xFF: NaN
    assert!(!calib_valid(&c), "0xFF");
    c = Calib::ZERO;
    c.value[0] = 1e6;
    assert!(!calib_valid(&c), "garbage");
}

#[test]
fn fmt() {
    let cases = [
        (0.012345, "A", "12.35 mA"),
        (987.6e-6, "A", "987.6 µA"),
        (1.2345, "A", "1.234 A"),
        (0.0, "A", "0.000 A"),
        (5.01234, "V", "5.012 V"),
        (0.0009999, "A", "999.9 µA"),
        (0.00099999, "A", "1.000 mA"),
        (-0.0025, "A", "-2.500 mA"),
        (1234.5, "Wh", "1.234 kWh"),
        (1e-9, "Ah", "0.001 µAh"),
    ];
    for (v, unit, want) in cases {
        assert_eq!(si(v, unit), want, "{v} {unit}");
    }
    let mut b = [0u8; 32];
    let n = fmt_hms(&mut b, 3 * 3600 + 25 * 60 + 7);
    assert_eq!(&b[..n], b"03:25:07");
}

/// Extra checks on `fmt_si` / `fmt_hms` edges where the C relies on libc `snprintf`.
#[test]
fn fmt_edges() {
    // Exact-binary rounding like glibc: 0.125 is a tie -> even, 2.675 is below the tie in binary.
    assert_eq!(si(0.125, "A"), "125.0 mA");
    assert_eq!(si(1.0005, "V"), "1.000 V"); // 1.000499999999999989... in binary
    assert_eq!(si(2.5e-3, "A"), "2.500 mA");
    assert_eq!(si(-0.0, "A"), "-0.000 A");
    assert_eq!(si(99.9949, "W"), "99.99 W");
    assert_eq!(si(99.995, "W"), "100.0 W");
    assert_eq!(si(1e9, "W"), "1000000.0 kW");
    assert_eq!(si(f64::NAN, "A"), "nan kA");
    assert_eq!(si(f64::INFINITY, "A"), "inf kA");
    assert_eq!(si(f64::NEG_INFINITY, "A"), "-inf kA");
    // snprintf truncation keeps the NUL
    let mut b = [0xAAu8; 5];
    assert_eq!(fmt_si(&mut b, 1.2345, "A"), 4);
    assert_eq!(&b, b"1.23\0");
    assert_eq!(fmt_si(&mut [], 1.0, "A"), 0);
    // hours past two digits
    let mut b = [0u8; 32];
    let n = fmt_hms(&mut b, u32::MAX);
    assert_eq!(&b[..n], b"1193046:28:15");
}

#[test]
fn ema_filter() {
    let mut init = false;
    let mut v = ema(0.0, 5.0, 0.2, &mut init);
    assert!(init && v == 5.0, "first sample");
    // +-3 mV noise around 5.010 V: EMA alpha=0.2 keeps the deviation under 2 mV
    let mut maxdev: f64 = 0.0;
    for k in 0..1000 {
        v = ema(
            v,
            5.010 + if k % 2 == 1 { 0.003 } else { -0.003 },
            0.2,
            &mut init,
        );
        if k > 50 {
            maxdev = maxdev.max((v - 5.010).abs());
        }
    }
    assert!(maxdev < 0.002, "EMA noise {maxdev:.4}");
    // a 5 V -> 3.3 V step settles (< 1 mV) within 40 samples (8 s at 5 Hz)
    for _ in 0..40 {
        v = ema(v, 3.3, 0.2, &mut init);
    }
    assert!((v - 3.3).abs() < 0.001, "step {v:.4}");
}

#[test]
fn display_filter_behaviour() {
    let mut init = false;
    let mut v = display_filter(0.0, 0.00742, 0.2, 0.1, 1e-6, &mut init);
    assert_eq!(v, 0.00742, "first sample");
    // steady 7.42 mA with +-0.05 mA noise -> the display holds +-0.02 mA
    let mut maxdev: f64 = 0.0;
    for k in 0..500 {
        v = display_filter(
            v,
            0.00742 + if k % 2 == 1 { 5e-5 } else { -5e-5 },
            0.2,
            0.1,
            1e-6,
            &mut init,
        );
        if k > 30 {
            maxdev = maxdev.max((v - 0.00742).abs());
        }
    }
    assert!(maxdev < 2e-5, "noise {maxdev:.2e}");
    // 7 mA -> 40 mA step (TX): immediate
    v = display_filter(v, 0.040, 0.2, 0.1, 1e-6, &mut init);
    assert_eq!(v, 0.040, "step up immediate");
    // step back -> immediate
    v = display_filter(v, 0.00742, 0.2, 0.1, 1e-6, &mut init);
    assert_eq!(v, 0.00742, "step down immediate");
    // uA noise around zero below jump_abs is only averaged
    init = false;
    v = display_filter(0.0, 0.0, 0.2, 0.1, 1e-6, &mut init);
    v = display_filter(v, 5e-7, 0.2, 0.1, 1e-6, &mut init);
    assert!(v > 0.0 && v < 5e-7, "below jump_abs it filters: {v}");
}

#[test]
fn stats_mean() {
    let mut s = Stats::default();
    assert_eq!(s.mean_a(), 0.0, "empty");
    s.add(0.010, 0.05, 1_000_000);
    assert_eq!(s.mean_a(), 0.0, "one sample");
    // 1 s at 1 mA, then 1 s at 9 mA (5 kS/s): mean 5 mA.
    let mut t = 1_000_000u64;
    for k in 1..=10_000 {
        t += 200;
        s.add(if k <= 5000 { 0.001 } else { 0.009 }, 0.0, t);
    }
    assert!((s.mean_a() - 0.005).abs() < 1e-9, "mean {:.9}", s.mean_a());
}

#[test]
fn stats_time_going_back() {
    let mut s = Stats::default();
    s.add(0.1, 0.5, 2_000_000);
    s.add(0.1, 0.5, 3_000_000);
    let q = s.charge_ah;
    s.add(0.1, 0.5, 1_000_000); // from the past: must not wrap into a huge interval
    assert!(
        s.charge_ah == q && s.last_us == 3_000_000,
        "charge {} (was {q}), last {}",
        s.charge_ah,
        s.last_us
    );
    s.add(0.1, 0.5, 4_000_000);
    assert!(
        (s.charge_ah - 0.1 * 2.0 / 3600.0).abs() < 1e-15,
        "integration continues: {}",
        s.charge_ah
    );
}

#[test]
fn stats_stopped_window_is_frozen() {
    // 100 mA at 5 V, a sample every 100 ms for 10 s, then the window is stopped.
    let mut s = Stats::default();
    for k in 0..=100u64 {
        s.add(0.1, 0.5, 1_000_000 + k * 100_000);
    }
    s.stop();
    let frozen = s;
    assert!(s.stopped);
    assert_eq!(s.elapsed_s(11_000_000), 10);
    // more samples, bigger ones, later ones: nothing changes (time, average, max, Ah, Wh)
    for k in 101..=300u64 {
        s.add(2.0, 10.0, 1_000_000 + k * 100_000);
    }
    assert_eq!(s, frozen, "a stopped window ignores samples");
    assert_eq!(s.elapsed_s(1_000_000_000), 10, "and its time stands still");
    assert!(near(s.mean_a(), 0.1, 1e-9));
    assert!(near(s.max_a, 0.1, 1e-9));
    // a reset starts a clean window that runs again
    s.reset();
    assert!(!s.stopped && !s.started);
    s.add(0.5, 2.5, 5_000_000);
    s.add(0.5, 2.5, 6_000_000);
    assert!(s.started && s.samples == 2 && near(s.max_a, 0.5, 1e-9));
}

#[test]
fn stats_stopped_before_a_sample() {
    // stopping an empty window keeps it empty
    let mut s = Stats::default();
    s.stop();
    s.add(0.1, 0.5, 1000);
    assert!(!s.started);
    assert_eq!(s.elapsed_s(5_000_000), 0);
}

fn readout(i: f64) -> Readout {
    Readout {
        current_a: i,
        voltage_v: 3.3,
        disp_current_a: i,
        power_w: 3.3 * i,
    }
}

#[test]
fn hold_freezes_the_copy_taken_at_the_click() {
    let mut h = Hold::new();
    assert_eq!(
        h.apply(false, readout(0.1)),
        readout(0.1),
        "live without a hold"
    );
    h.engage(readout(0.1)); // the click: what was on the screen
    assert_eq!(h.apply(true, readout(0.2)), readout(0.1), "frozen");
    assert_eq!(h.apply(true, readout(5.0)), readout(0.1), "still frozen");
    assert_eq!(
        h.apply(false, readout(0.3)),
        readout(0.3),
        "released: live again"
    );
    assert_eq!(h.apply(false, readout(0.4)), readout(0.4));
}

#[test]
fn hold_without_a_copy_freezes_the_next_values() {
    // the page state says HOLD but the copy was never taken (e.g. after a view change race)
    let mut h = Hold::new();
    assert_eq!(h.apply(true, readout(0.2)), readout(0.2));
    assert_eq!(h.apply(true, readout(0.9)), readout(0.2), "then it stays");
    // a release forgets it, a new hold takes a new copy
    h.apply(false, readout(0.5));
    h.engage(readout(0.5));
    assert_eq!(h.apply(true, readout(0.6)), readout(0.5));
}
