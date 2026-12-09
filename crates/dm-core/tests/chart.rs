//! Current chart decimation, log axis, LED bar level — port of `tests/native/test_chart.cpp`.
use dm_core::chart::{self, COLS, Chart, Col};

fn col(a: f32, b: f32, c: f32) -> Col {
    Col {
        min_a: a,
        max_a: b,
        mean_a: c,
    }
}

#[test]
fn decimation() {
    let mut c = Chart::new(1000); // 1 ms per column
    // 5 samples per ms, one spike in the second bin.
    let mut pushed = 0;
    for k in 0..15u64 {
        let i = if k == 7 {
            0.1
        } else {
            0.001 * (k % 5 + 1) as f64
        };
        pushed += c.add(10000 + k * 200, i);
    }
    assert_eq!(pushed, 2, "two complete bins");
    let mut out = [Col::default(); COLS];
    let n = c.copy(&mut out);
    assert_eq!(n, 2);
    assert!(
        out[0].min_a == 0.001f32
            && out[0].max_a == 0.005f32
            && (out[0].mean_a - 0.003f32).abs() < 1e-7,
        "bin 0"
    );
    assert_eq!(out[1].max_a, 0.1f32, "spike kept in max");
    assert!(
        (f64::from(out[1].mean_a) - (0.001 + 0.002 + 0.1 + 0.004 + 0.005) / 5.0).abs() < 1e-7,
        "bin 1 mean {}",
        out[1].mean_a
    );
}

#[test]
fn gaps_and_wrap() {
    let mut c = Chart::new(1000);
    c.add(0, 1e-3);
    let p = c.add(3500, 2e-3); // bins 0 done, 1 and 2 empty, now in bin 3
    assert_eq!(p, 3, "gap pushes NAN columns");
    let mut out = [Col::default(); COLS];
    let n = c.copy(&mut out);
    assert!(
        n == 3 && out[0].max_a == 1e-3f32 && out[1].min_a.is_nan() && out[2].mean_a.is_nan(),
        "gap columns"
    );
    // A huge gap is capped at one screen of NAN columns.
    let p = c.add(3500 + 10_000_000, 1e-3);
    assert_eq!(p as usize, 1 + COLS, "capped gap");
    assert_eq!(c.count(), COLS, "full ring");
    assert_eq!(c.bin_start() % 1000, 0, "grid kept");
    // Wrap: oldest -> newest order.
    let mut c = Chart::new(10);
    for k in 0..=COLS + 50 {
        c.add(k as u64 * 10, k as f64);
    }
    let n = c.copy(&mut out);
    assert!(
        n == COLS && out[0].mean_a == 50.0 && out[COLS - 1].mean_a == (COLS + 49) as f32,
        "ring order {} .. {}",
        out[0].mean_a,
        out[COLS - 1].mean_a
    );
    let n = c.copy(&mut out[..10]);
    assert!(
        n == 10 && out[9].mean_a == (COLS + 49) as f32,
        "copy newest 10"
    );
    c.clear();
    assert!(
        c.count() == 0 && c.bin_us() == 10,
        "clear keeps the time base"
    );
}

#[test]
fn axis() {
    let nan = f32::NAN;
    let cols = [
        col(5e-6, 2e-5, 1e-5),
        col(nan, nan, nan),
        col(3e-6, 4e-3, 1e-3),
    ];
    assert_eq!(chart::autoscale(&cols, 1e-7, 2), (-6, -2), "3 uA .. 4 mA");
    assert_eq!(
        chart::autoscale(&cols[..1], 1e-7, 2),
        (-6, -4),
        "5..20 uA, span 2"
    );
    let z = [col(0.0, 0.0, 0.0)];
    assert_eq!(
        chart::autoscale(&z, 1e-7, 2),
        (-7, -5),
        "zeros sit on the floor, span grows up"
    );
    let (lo, hi) = chart::autoscale(&cols[1..2], 1e-7, 3);
    assert_eq!(hi - lo, 3, "no data -> floor, span 3");
    let exact = [col(1e-3, 1e-3, 1e-3)];
    assert_eq!(chart::autoscale(&exact, 1e-7, 1), (-3, -2), "exact decade");

    assert_eq!(chart::y(1e-2, -6, -2, 101), 0, "top");
    assert_eq!(chart::y(1e-6, -6, -2, 101), 100, "bottom");
    assert_eq!(chart::y(1e-4, -6, -2, 101), 50, "middle");
    assert!(
        chart::y(0.0, -6, -2, 101) == 100 && chart::y(-1.0, -6, -2, 101) == 100,
        "<= 0 at bottom"
    );
    assert!(
        chart::y(10.0, -6, -2, 101) == 0 && chart::y(1e-9, -6, -2, 101) == 100,
        "clamped"
    );
}

#[test]
fn led_level() {
    assert!(
        chart::led_level(0.0) == 0
            && chart::led_level(0.9e-6) == 0
            && chart::led_level(f64::NAN) == 0,
        "off"
    );
    assert_eq!(chart::led_level(1e-6), 1, "1 uA");
    assert!(
        chart::led_level(5e-6) == 1 && chart::led_level(5.3e-6) == 2,
        "step x5.18"
    );
    assert!(
        chart::led_level(0.49) == 8 && chart::led_level(0.5) == 9 && chart::led_level(2.0) == 9,
        "top"
    );
    let mut prev = 0;
    let mut mono = true;
    let mut i = 1e-7;
    while i < 3.0 {
        let l = chart::led_level(i);
        mono = mono && l >= prev;
        prev = l;
        i *= 1.01;
    }
    assert!(mono, "monotonic");
    // Typical loads land on distinct levels: sleeping MCU ~uA, idle radio node ~5 mA, LoRa TX ~100 mA.
    assert!(
        chart::led_level(10e-6) == 2 && chart::led_level(5e-3) == 6 && chart::led_level(0.1) == 8,
        "{} {} {}",
        chart::led_level(10e-6),
        chart::led_level(5e-3),
        chart::led_level(0.1)
    );
}

#[test]
fn decade_label() {
    let t = [
        (-9, "1 nA"),
        (-7, "100 nA"),
        (-6, "1 µA"),
        (-5, "10 µA"),
        (-4, "100 µA"),
        (-3, "1 mA"),
        (-1, "100 mA"),
        (0, "1 A"),
        (1, "10 A"),
        (2, "100 A"),
        (-10, "1e-10 A"),
        (3, "1e3 A"),
    ];
    for (d, s) in t {
        let mut b = [0u8; 16];
        let n = chart::decade_label(d, &mut b);
        assert_eq!(std::str::from_utf8(&b[..n]).unwrap(), s, "{d}");
        assert_eq!(b[n], 0);
    }
}
