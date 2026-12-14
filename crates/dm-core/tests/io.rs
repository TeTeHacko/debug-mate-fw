//! Port of `tests/native/test_io.cpp`: DHT11 / DHT22 frames, ultrasonic echo, frequency.
use dm_core::io::{Pulse, count_delta, dht_decode, io_freq, ultrasonic_cm};

fn p(level: u8, us: u32) -> Pulse {
    Pulse { level, us }
}

fn dht_frame(b: [u8; 5], one_us: u32) -> Vec<Pulse> {
    // host release, response low / high
    let mut v = vec![p(1, 30), p(0, 82), p(1, 78)];
    for i in 0..40 {
        let bit = (b[i / 8] >> (7 - i % 8)) & 1 != 0;
        v.push(p(0, 52));
        v.push(p(1, if bit { one_us } else { 27 }));
    }
    v.push(p(0, 54));
    v
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn dht() {
    // AM2302 datasheet example: RH 65.2 %, T 35.1 C
    let dht22 = [0x02, 0x8C, 0x01, 0x5F, 0xEE];
    let r = dht_decode(&dht_frame(dht22, 70)).expect("DHT22");
    assert!(
        !r.dht11 && near(r.rh, 65.2) && near(r.t_c, 35.1),
        "DHT22 {r:?}"
    );
    // negative temperature: -10.1 C
    let neg = [
        0x02,
        0x8C,
        0x80,
        0x65,
        0x02u8
            .wrapping_add(0x8C)
            .wrapping_add(0x80)
            .wrapping_add(0x65),
    ];
    let r = dht_decode(&dht_frame(neg, 70)).expect("DHT22 negative");
    assert!(near(r.t_c, -10.1), "DHT22 negative {r:?}");
    // DHT11: 45 % 23.4 C
    let dht11 = [45, 0, 23, 4, 72];
    let r = dht_decode(&dht_frame(dht11, 68)).expect("DHT11");
    assert!(
        r.dht11 && near(r.rh, 45.0) && near(r.t_c, 23.4),
        "DHT11 {r:?}"
    );
    // checksum error, truncated frame, no response
    let bad = [0x02, 0x8C, 0x01, 0x5F, 0xEF];
    assert!(dht_decode(&dht_frame(bad, 70)).is_none(), "checksum");
    let mut v = dht_frame(dht22, 70);
    v.truncate(40);
    assert!(dht_decode(&v).is_none(), "truncated");
    assert!(dht_decode(&[p(1, 30000)]).is_none(), "nothing connected");
    assert!(dht_decode(&[]).is_none(), "empty");
}

#[test]
fn ultrasonic() {
    // our trigger (short), the module holds low, then the echo: 1160 us = 20 cm
    let v = [p(1, 10), p(0, 450), p(1, 1160), p(0, 100)];
    let cm = ultrasonic_cm(&v).expect("20 cm");
    assert!(near(cm, 20.0), "20 cm: {cm}");
    assert!(
        ultrasonic_cm(&[p(1, 10), p(1, 30000)]).is_none(),
        "no module"
    );
    assert!(
        ultrasonic_cm(&[p(0, 400), p(1, 31000)]).is_none(),
        "out of range"
    );
}

#[test]
fn frequency() {
    assert!(
        near(io_freq(250, 250_000), 1000.0) && io_freq(5, 0) == 0.0,
        "frequency"
    );
}

#[test]
fn counter_wrap() {
    assert_eq!(count_delta(100, 600, 30_000), 500, "no wrap");
    assert_eq!(
        count_delta(29_900, 400, 30_000),
        500,
        "one wrap, back to 0 at the limit"
    );
    assert_eq!(count_delta(7, 7, 30_000), 0, "nothing counted");
}
