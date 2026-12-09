//! Decoding the sensors' values from sniffed transactions — the Rust twin of
#![allow(clippy::many_single_char_names, clippy::too_many_lines)] // one test mirroring the C main()
//! `tests/native/test_i2cwatch.cpp`.
use dm_core::i2cwatch::{Watch, WatchDev, WatchKind, watch_name};
use std::fmt::Write;

fn hex(b: &[u8]) -> String {
    let mut s = String::new();
    for x in b {
        write!(s, " {x:02X}").unwrap();
    }
    s
}

fn find(w: &Watch, a: u8) -> Option<&WatchDev> {
    w.devices().iter().find(|d| d.addr == a)
}

fn val(d: Option<&WatchDev>) -> &str {
    d.map_or("", |d| d.value.as_str())
}

fn explain(w: &Watch, line: &str) -> String {
    let mut e = [0u8; 96];
    let n = w.explain(line, &mut e);
    String::from_utf8_lossy(&e[..n]).into_owned()
}

#[test]
fn watch() {
    // names: an out-of-range kind (also a negative one) is "", not past the table
    assert!(watch_name(-1).is_empty(), "negative kind has a name");
    assert!(
        watch_name(WatchKind::Max17048 as i32 + 1).is_empty(),
        "kind past the end has a name"
    );
    assert_eq!(WatchKind::Max17048.name(), "MAX17048");
    assert_eq!(watch_name(WatchKind::Max17048 as i32), "MAX17048");

    let mut w = Watch::new();
    let t = 1000;

    // INA226: the config register tells the type, then bus 0x0FA0 = 5.000 V, shunt 0xFFF4 = -0.030 mV
    w.feed("0x40 W 00 | R 41 27", t);
    w.feed("0x40 W 02 | R 0F A0", t);
    w.feed("0x40 W 01 | R FF F4", t);
    let d = find(&w, 0x40);
    assert!(
        d.is_some_and(|d| d.kind == WatchKind::Ina226) && val(d) == "5.000 V  -0.030 mV",
        "INA226: '{}'",
        val(d)
    );

    // BMP280: chip id, the calibration read at start-up (datasheet example), a forced measurement
    w.feed("0x77 W D0 | R 58", t);
    let dig: [i32; 12] = [
        27504, 26435, -1000, 36477, -10685, 3024, 2855, 140, -7, 15500, -14600, 6000,
    ];
    let mut cal = [0u8; 24];
    for (i, d) in dig.iter().enumerate() {
        cal[2 * i] = (d & 0xFF) as u8;
        cal[2 * i + 1] = ((d >> 8) & 0xFF) as u8;
    }
    w.feed(&format!("0x77 W 88 | R{}", hex(&cal)), t);
    let (p, tt) = (415_148u32, 519_888u32);
    let data = [
        (p >> 12) as u8,
        (p >> 4) as u8,
        ((p & 0xF) << 4) as u8,
        (tt >> 12) as u8,
        (tt >> 4) as u8,
        ((tt & 0xF) << 4) as u8,
    ];
    w.feed("0x77 W F4 25", t);
    w.feed(&format!("0x77 W F7 | R{}", hex(&data)), t);
    let d = find(&w, 0x77);
    assert!(
        d.is_some_and(|d| d.kind == WatchKind::Bmp280) && val(d) == "25.1 °C  1006.5 hPa",
        "BMP280: '{}'",
        val(d)
    );

    // SHT4x: the command in one transaction, the answer in the next (25.0 °C, 56.5 %)
    w.feed("0x44 W FD", t);
    w.feed("0x44 R 66 66 93 80 00 A2", t + 10);
    let d = find(&w, 0x44);
    assert!(
        d.is_some_and(|d| d.kind == WatchKind::Sht4x) && val(d) == "25.0 °C  57 %",
        "SHT4x: '{}'",
        val(d)
    );
    w.feed("0x44 W FD", t);
    w.feed("0x44 R 66 66 94 80 00 A2", t + 20);
    assert_eq!(
        find(&w, 0x44).unwrap().crc_errors,
        1,
        "a CRC error is counted"
    );

    // AHT20 (7 bytes with CRC), DS3231 time, an unknown device
    w.feed("0x38 W AC 33 00", t);
    w.feed("0x38 R 18 74 BC 75 DF 3B F6", t);
    assert_eq!(val(find(&w, 0x38)), "23.4 °C  46 %", "AHT20");
    w.feed("0x68 W 00 | R 06 51 21 07 06 12 26", t);
    assert_eq!(val(find(&w, 0x68)), "2026-12-06 21:51:06", "DS3231");
    w.feed("0x5A W 07 | R 3A 12", t);
    w.feed("0x5A W 07 | R 3A 13", t);
    assert_eq!(val(find(&w, 0x5A)), "reg 07: 3A 13", "unknown");

    // NACKed probes create nothing; the text lists answering devices in address order
    w.feed("0x10 R NACK", t);
    assert!(find(&w, 0x10).is_none(), "a NACK is not a device");
    let mut out = [0u8; 512];
    let n = w.text(&mut out);
    let s = String::from_utf8_lossy(&out[..n]).into_owned();
    let pos = |p: &str| s.find(p).unwrap_or(usize::MAX);
    assert!(
        pos("0x38 AHT20") < pos("0x40 INA226")
            && pos("0x40 INA226") < pos("0x77 BMP280")
            && s.contains("CRC!"),
        "{s}"
    );
    // rate: transactions per second
    for k in 0..5 {
        w.feed("0x40 W 02 | R 0F A0", 3000 + 100 * k);
    }
    w.feed("0x40 W 02 | R 0F A0", 4100);
    assert_eq!(find(&w, 0x40).unwrap().per_s, 5, "per second");

    // what a transaction means (after it was fed)
    let mut say = |line: &str| {
        w.feed(line, 5000);
        explain(&w, line)
    };
    assert_eq!(say("0x77 W D0 | R 58"), "BMP280: chip id → BMP280");
    assert_eq!(say("0x40 W 02 | R 0F A0"), "INA226: bus → 5.000 V");
    assert_eq!(say("0x40 W 00 | R 41 27"), "INA226: config → 4127");
    assert_eq!(say("0x44 W FD"), "SHT4x: measure T+RH (high precision)");
    assert_eq!(say("0x44 R 66 66 93 80 00 A2"), "SHT4x: → 25.0 °C  57 %");
    assert_eq!(say("0x38 R 18"), "AHT20: status 18 (idle, calibrated)");
    assert_eq!(say("0x77 W F4 25"), "BMP280: start: forced, T x1, p x1");
    assert_eq!(say("0x77 W F5 A0"), "BMP280: config ← A0");
    assert_eq!(
        say(
            "0x77 W 88 | R 70 6B 43 67 18 FC 7D 8E 43 D6 D0 0B 27 0B 8C 00 F9 FF 8C 3C F8 C6 70 17"
        ),
        "BMP280: calibration (24 bytes)"
    );
    assert_eq!(
        say("0x68 W 00 | R 06 51 21 07 06 12 26"),
        "DS3231: time → 2026-12-06 21:51:06"
    );
    assert_eq!(say("0x08 R NACK"), "nobody at 0x08");
    assert_eq!(
        say("0x3C R NACK"),
        "nobody at 0x3C (OLED SSD1306 / SH1106?)"
    );
    assert_eq!(say("0x40 R 41"), "INA226: present");
}

/// MAX17048: voltage and `SoC` arrive in separate reads, each half kept per watch — a fresh watch
/// must not show a half another one saw (in C they were function-static).
#[test]
fn max17048_halves_per_watch() {
    let (mut a, mut b) = (Watch::new(), Watch::new());
    a.feed("0x36 W 02 | R D0 00", 0);
    let g = |w: &Watch| {
        w.devices()
            .iter()
            .find(|d| d.addr == 0x36)
            .map(|d| (d.kind, d.value.as_str().to_owned()))
    };
    assert_eq!(g(&a), Some((WatchKind::Max17048, "4.160 V".to_owned())));
    b.feed("0x36 W 04 | R 5A 00", 0);
    assert_eq!(
        g(&b).map(|x| x.1),
        Some("90 %".to_owned()),
        "gauge B, SoC only"
    );
    b.feed("0x36 W 02 | R D0 00", 0);
    assert_eq!(g(&b).map(|x| x.1), Some("4.160 V  90 %".to_owned()));
}
