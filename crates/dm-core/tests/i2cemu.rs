//! Emulated I²C devices driven the way their usual drivers do; the answers are decoded back with
#![allow(clippy::many_single_char_names)] // mirrors the C test's short names (e, r, d, c, …)
//! the sniffer's / tester's own conversions — the Rust twin of `tests/native/test_i2cemu.cpp`.
use dm_core::i2cdev::{
    Bmp3Calib, Bmp280Calib, aht20_decode, crc8_sensirion, max17048_soc, max17048_volts,
    sht4x_decode,
};
use dm_core::i2cemu::{Civil, EMU_ADDR, Emu, EmuKind, civil_from_unix, unix_from_civil};

/// A master transaction: write `w` (may be empty), then read `r.len()` bytes (as the slave sends
/// them; past its answer 0xFF). Returns the length of the slave's answer.
fn xfer(e: &mut Emu, w: &[u8], r: &mut [u8], now: u64) -> usize {
    if !w.is_empty() {
        e.rx(w, now);
    }
    if r.is_empty() {
        return 0;
    }
    let mut a = [0u8; 64];
    let k = e.tx(&mut a, now);
    for (i, b) in r.iter_mut().enumerate() {
        *b = if i < k { a[i] } else { 0xFF };
    }
    e.read_done(r.len());
    k
}

fn be(r: &[u8]) -> u16 {
    u16::from(r[0]) << 8 | u16::from(r[1])
}

#[test]
fn civil() {
    let v = [
        (
            1_796_596_245u32,
            Civil {
                year: 2026,
                month: 12,
                day: 6,
                hour: 22,
                min: 30,
                sec: 45,
                wday: 0,
            },
        ),
        (
            946_684_800,
            Civil {
                year: 2000,
                month: 1,
                day: 1,
                hour: 0,
                min: 0,
                sec: 0,
                wday: 6,
            },
        ),
        (
            4_102_444_799,
            Civil {
                year: 2099,
                month: 12,
                day: 31,
                hour: 23,
                min: 59,
                sec: 59,
                wday: 4,
            },
        ),
        (
            1_709_208_000,
            Civil {
                year: 2024,
                month: 2,
                day: 29,
                hour: 12,
                min: 0,
                sec: 0,
                wday: 4,
            },
        ),
    ];
    for (t, want) in v {
        let c = civil_from_unix(t);
        assert_eq!(c, want, "calendar (incl. a leap day and 2099)");
        assert_eq!(unix_from_civil(&c), t, "and back");
    }
}

#[test]
fn ds3231() {
    let mut e = Emu::new(EmuKind::Ds3231, 0);
    assert_eq!(e.addr, 0x68);
    let mut r = [0u8; 8];
    // RTClib lostPower(): read 0x0F → OSF set before a time is known
    xfer(&mut e, &[0x0F], &mut r[..1], 100);
    assert!(r[0] & 0x80 != 0, "OSF set at start: {:02x}", r[0]);

    e.set_time(1_796_596_245, 1000);
    xfer(&mut e, &[0x00], &mut r[..7], 1003); // 3 s later: 22:30:48, Sunday 6 Dec 2026
    assert_eq!(r[..7], [0x48, 0x30, 0x22, 7, 0x06, 0x12, 0x26], "now()");
    assert_eq!(e.ptr, 7, "the pointer moved by what was read");
    xfer(&mut e, &[], &mut r[..1], 1003);
    assert_eq!(
        r[0], 0x00,
        "a read without a pointer continues at 0x07 (alarm 1)"
    );
    xfer(&mut e, &[0x0F], &mut r[..1], 1003);
    assert!(r[0] & 0x80 == 0, "OSF cleared by setting the time");

    // RTClib adjust(): pointer 0 + 7 bytes (2024-02-29 12:00:00 Thu)
    xfer(
        &mut e,
        &[0x00, 0x00, 0x00, 0x12, 4, 0x29, 0x02, 0x24],
        &mut [],
        5000,
    );
    assert_eq!(e.time(5010), 1_709_208_010, "adjust");
    xfer(&mut e, &[0x12], &mut r[..2], 5000);
    assert_eq!(r[1], 0x00, "the pointer wraps past 0x12 to the seconds");
    // temperature: read-only, set as a value; OSF can only be cleared
    e.set(0, -3.25);
    xfer(&mut e, &[0x11, 99, 0], &mut [], 5000);
    xfer(&mut e, &[0x0F, 0x80], &mut [], 5000);
    xfer(&mut e, &[0x0F], &mut r[..4], 5000);
    assert!(
        r[0] & 0x80 == 0 && r[2] as i8 == -4 && r[3] == 0xC0,
        "status {:02x}, temp {} {:02x}",
        r[0],
        r[2] as i8,
        r[3]
    );
}

#[test]
fn aht20() {
    let mut e = Emu::new(EmuKind::Aht20, 0);
    e.set(0, 23.4);
    e.set(1, 45.6);
    let mut r = [0u8; 7];
    xfer(&mut e, &[0x71], &mut r[..1], 0);
    assert_eq!(r[0], 0x18, "status: calibrated");
    xfer(&mut e, &[0xAC, 0x33, 0x00], &mut r, 0);
    let d = aht20_decode(&r).expect("decoded");
    assert!(
        (d.t_c - 23.4).abs() < 0.01 && (d.rh - 45.6).abs() < 0.01,
        "decoded: {:.3} C {:.3} %",
        d.t_c,
        d.rh
    );
    xfer(&mut e, &[], &mut r[..1], 0);
    assert_eq!(
        r[0], 0x18,
        "after the measurement a read is the status again"
    );
}

#[test]
fn sht4x() {
    let e = Emu::new(EmuKind::Sht4x, 0x45);
    assert_eq!(e.addr, 0x45, "the SHT4x's B address");
    let mut e = Emu::new(EmuKind::Sht4x, 0x50);
    assert_eq!(e.addr, 0x44, "an address it cannot have → the default");
    e.set(0, -12.5);
    e.set(1, 87.0);
    let mut r = [0u8; 6];
    for cmd in [0xFD, 0xF6, 0xE0, 0x39] {
        xfer(&mut e, &[cmd], &mut r, 0);
        let d = sht4x_decode(&r).expect("decoded");
        assert!(
            (d.t_c + 12.5).abs() < 0.01 && (d.rh - 87.0).abs() < 0.01,
            "cmd {cmd:02x}: {:.3} C {:.3} %",
            d.t_c,
            d.rh
        );
    }
    xfer(&mut e, &[0x89], &mut r, 0);
    assert!(
        r[2] == crc8_sensirion(&r[..2]) && r[5] == crc8_sensirion(&r[3..5]),
        "serial number with CRCs"
    );
    let mut a = [0u8; 8];
    xfer(&mut e, &[0x94], &mut [], 0);
    assert_eq!(
        e.tx(&mut a, 0),
        0,
        "no answer without a measurement command"
    );
}

fn bmp280_check(kind: EmuKind) {
    let mut e = Emu::new(kind, 0x76);
    let mut id = [0u8; 1];
    xfer(&mut e, &[0xD0], &mut id, 0);
    assert_eq!(
        id[0],
        if kind == EmuKind::Bme280 { 0x60 } else { 0x58 },
        "chip id"
    );
    e.set(0, 31.7);
    e.set(1, 987.65);
    let mut cal = [0u8; 24];
    let mut d = [0u8; 6];
    xfer(&mut e, &[0x88], &mut cal, 0); // one burst (BMP280 driver); Adafruit reads it 2 bytes at a time:
    let mut cal2 = [0u8; 24];
    for i in (0..24).step_by(2) {
        xfer(&mut e, &[0x88 + i as u8], &mut cal2[i..i + 2], 0);
    }
    assert_eq!(
        cal, cal2,
        "the calibration is the same whatever the read length"
    );
    xfer(&mut e, &[0xF4, 0x25], &mut [], 0); // forced, T x1, p x1
    let mut mode = [0u8; 1];
    xfer(&mut e, &[0xF4], &mut mode, 0);
    assert_eq!(
        mode[0], 0x24,
        "forced measurement done at once (back in sleep)"
    );
    xfer(&mut e, &[0xF7], &mut d, 0);
    let c = Bmp280Calib::from_nvm(&cal);
    let tp = c.decode(&d).expect("decoded");
    assert!(
        (tp.t_c - 31.7).abs() < 0.01 && (tp.p_pa - 98765.0).abs() < 1.0,
        "decoded: {:.3} C {:.2} Pa",
        tp.t_c,
        tp.p_pa
    );
    // reads continue where the last one ended (auto-increment): 0xF7 + 6 = 0xFD
    assert_eq!(e.ptr, 0xFD, "pointer after the data");
    xfer(&mut e, &[0xE0, 0xB6], &mut [], 0);
    xfer(&mut e, &[0xF4], &mut mode, 0);
    assert_eq!(mode[0], 0x00, "soft reset");
}

#[test]
fn bmp280() {
    bmp280_check(EmuKind::Bmp280);
}

/// 0x80000 is the BMP280's "skipped" raw value (compensation refuses it, a driver shows no
/// reading): values right at it must come out as its neighbour 0x80001.
#[test]
fn bmp280_skipped_raw() {
    let mut e = Emu::new(EmuKind::Bmp280, 0x76);
    let mut cal = [0u8; 24];
    let mut d = [0u8; 6];
    xfer(&mut e, &[0x88], &mut cal, 0);
    let c = Bmp280Calib::from_nvm(&cal);
    let at = c
        .compensate(0x80001, 0x80001)
        .expect("compensate at 0x80001");
    e.set(0, at.t_c); // the temperature / pressure right at the skipped raw value
    e.set(1, at.p_pa / 100.0);
    xfer(&mut e, &[0xF4, 0x25], &mut [], 0);
    xfer(&mut e, &[0xF7], &mut d, 0);
    let raw_p = i32::from(d[0]) << 12 | i32::from(d[1]) << 4 | i32::from(d[2]) >> 4;
    let raw_t = i32::from(d[3]) << 12 | i32::from(d[4]) << 4 | i32::from(d[5]) >> 4;
    assert_eq!(
        (raw_t, raw_p),
        (0x80001, 0x80001),
        "raw t {raw_t:#x} p {raw_p:#x}"
    );
}

#[test]
fn bme280() {
    bmp280_check(EmuKind::Bme280);
}

#[test]
fn bme280_humidity() {
    let mut e = Emu::new(EmuKind::Bme280, 0);
    e.set(0, 24.0);
    e.set(2, 63.5);
    let mut r = [0u8; 32];
    xfer(&mut e, &[0xA1], &mut r[..1], 0);
    let h1 = f64::from(r[0]);
    xfer(&mut e, &[0xE1], &mut r[..7], 0);
    let h2 = f64::from((u16::from(r[1]) << 8 | u16::from(r[0])) as i16);
    let h3 = f64::from(r[2]);
    let h4 = f64::from(((i32::from(r[3] as i8) * 16) | i32::from(r[4] & 15)) as i16);
    let h5 = f64::from(((i32::from(r[5] as i8) * 16) | i32::from(r[4] >> 4)) as i16);
    let h6 = f64::from(r[6] as i8);
    let mut cal = [0u8; 24];
    let mut d = [0u8; 8];
    xfer(&mut e, &[0x88], &mut cal, 0);
    xfer(&mut e, &[0xF7], &mut d, 0); // BME280: p, T, H in one burst
    let c = Bmp280Calib::from_nvm(&cal);
    let tp = c.decode(d[..6].try_into().unwrap()).expect("decoded");
    // BME280 datasheet §8.1 (double), as a driver computes it
    let mut v = tp.t_c * 5120.0 - 76800.0;
    let adc_h = f64::from(u16::from(d[6]) << 8 | u16::from(d[7]));
    v = (adc_h - (h4 * 64.0 + h5 / 16384.0 * v))
        * (h2 / 65536.0 * (1.0 + h6 / 67108864.0 * v * (1.0 + h3 / 67108864.0 * v)));
    v *= 1.0 - h1 * v / 524288.0;
    assert!(
        (tp.t_c - 24.0).abs() < 0.01 && (v - 63.5).abs() < 0.05,
        "BME280: {:.3} C {v:.3} %RH",
        tp.t_c
    );
}

#[test]
fn bmp388() {
    let mut e = Emu::new(EmuKind::Bmp388, 0);
    let mut r = [0u8; 21];
    let mut d = [0u8; 6];
    xfer(&mut e, &[0x00], &mut r[..1], 0);
    assert_eq!(r[0], 0x50, "chip id");
    e.set(0, 8.25);
    e.set(1, 1020.4);
    xfer(&mut e, &[0x31], &mut r, 0);
    xfer(&mut e, &[0x1B, 0x13], &mut [], 0); // PWR_CTRL: forced, press + temp on
    let mut pwr = [0u8; 1];
    xfer(&mut e, &[0x1B], &mut pwr, 0);
    assert_eq!(pwr[0], 0x03, "forced mode done at once");
    xfer(&mut e, &[0x04], &mut d, 0);
    let tp = Bmp3Calib::from_nvm(&r).compensate(&d);
    assert!(
        (tp.t_c - 8.25).abs() < 0.01 && (tp.p_pa - 102_040.0).abs() < 1.0,
        "decoded: {:.3} C {:.2} Pa",
        tp.t_c,
        tp.p_pa
    );
    xfer(&mut e, &[0x03], &mut r[..1], 0);
    assert_eq!(r[0], 0x70, "status: data ready");
}

#[test]
fn ina226() {
    let mut e = Emu::new(EmuKind::Ina226, 0x45);
    assert_eq!(e.addr, 0x45, "A0/A1 address");
    let mut r = [0u8; 4];
    xfer(&mut e, &[0xFE], &mut r[..2], 0);
    assert_eq!(be(&r), 0x5449, "manufacturer TI");
    xfer(&mut e, &[0xFF], &mut r[..2], 0);
    assert_eq!(be(&r), 0x2260, "die id");
    xfer(&mut e, &[0x00], &mut r[..2], 0);
    assert_eq!(be(&r), 0x4127, "config after reset");
    e.set(0, 12.0); // bus 12 V
    e.set(1, -0.5); // 0.5 A flowing back
    e.set(2, 0.01); // 10 mΩ
    xfer(&mut e, &[0x05, 0x0A, 0x00], &mut [], 0); // calibration 2560: current LSB 0.2 mA for 10 mΩ
    xfer(&mut e, &[0x01], &mut r[..2], 0);
    assert_eq!(be(&r) as i16, -2000, "shunt: -5 mV = -2000 × 2.5 µV");
    xfer(&mut e, &[0x02], &mut r[..2], 0);
    assert_eq!(be(&r), 9600, "bus: 12 V / 1.25 mV");
    xfer(&mut e, &[0x04], &mut r[..2], 0);
    assert_eq!(be(&r) as i16, -2500, "current: -2000 × 2560 / 2048");
    xfer(&mut e, &[0x03], &mut r[..2], 0);
    assert_eq!(be(&r), 1200, "power: 2500 × 9600 / 20000");
    xfer(&mut e, &[], &mut r, 0);
    assert!(
        be(&r) == 1200 && be(&r[2..]) == 1200,
        "no auto-increment: the same register again"
    );
    xfer(&mut e, &[0x00, 0xC1, 0x27], &mut [], 0); // RST
    xfer(&mut e, &[0x05], &mut r[..2], 0);
    assert_eq!(be(&r), 0, "reset clears the calibration");
}

#[test]
fn max17048() {
    let mut e = Emu::new(EmuKind::Max17048, 0);
    let mut r = [0u8; 4];
    xfer(&mut e, &[0x08], &mut r[..2], 0);
    assert_eq!(be(&r), 0x0012, "VERSION");
    e.set(0, 3.712);
    e.set(1, 57.3);
    e.set(2, -2.5);
    xfer(&mut e, &[0x02], &mut r, 0); // VCELL + SOC in one read (auto-increment)
    let (v, soc) = (max17048_volts(be(&r)), max17048_soc(be(&r[2..])));
    assert!(
        (v - 3.712).abs() < 1e-4 && (soc - 57.3).abs() < 0.01,
        "{v:.4} V {soc:.2} %"
    );
    xfer(&mut e, &[0x16], &mut r[..2], 0);
    assert_eq!(be(&r) as i16, -12, "CRATE: -2.5 %/h / 0.208");
    xfer(&mut e, &[0x0C, 0x97, 0x00], &mut [], 0);
    xfer(&mut e, &[0x0C], &mut r[..2], 0);
    assert_eq!(be(&r), 0x9700, "CONFIG written");
}

#[test]
fn pcf8574() {
    let mut e = Emu::new(EmuKind::Pcf8574, 0x3A);
    assert_eq!(e.addr, 0x3A, "PCF8574A address");
    let mut r = [0u8; 2];
    xfer(&mut e, &[], &mut r[..1], 0);
    assert_eq!(r[0], 0xFF, "power-up: all high");
    e.set(0, f64::from(0xF5)); // inputs 1 and 3 pulled low outside
    xfer(&mut e, &[0x0F], &mut r, 0); // outputs 4-7 low, 0-3 released
    assert!(
        r[0] == 0x05 && r[1] == 0x05,
        "latch & inputs: {:02x} {:02x}",
        r[0],
        r[1]
    );
}

fn text(e: &Emu, cap: usize) -> (usize, std::string::String) {
    let mut s = vec![0u8; cap];
    let n = e.text(&mut s);
    (n, String::from_utf8_lossy(&s[..n]).into_owned())
}

#[test]
fn text_line() {
    let e = Emu::new(EmuKind::Bmp280, 0x76);
    let (_, s) = text(&e, 96);
    assert_eq!(s, "BMP280 at 0x76: 22.00 °C  1013.25 hPa");
    assert_eq!(text(&e, 8).0, 7, "truncated");
    for k in EmuKind::ALL {
        let e = Emu::new(k, 0);
        let (n, s) = text(&e, 96);
        assert!(k.addr_ok(EMU_ADDR[k.index()]) && n > 10, "{s}");
    }
}

/// An out-of-range kind (also a negative one) falls back to the first device, not past the tables.
#[test]
fn bad_kind() {
    assert_eq!(EmuKind::from_raw(-1), EmuKind::Ds3231, "negative kind");
    assert_eq!(EmuKind::from_raw(9), EmuKind::Ds3231, "kind past the end");
    assert_eq!(EmuKind::from_raw(6), EmuKind::Ina226);
}

#[test]
fn adopt_values_keeps_the_bus_state() {
    use dm_core::i2cemu::{Emu, EmuKind};
    let mut live = Emu::new(EmuKind::Bmp280, 0);
    // the master moved the pointer and wrote a config register meanwhile
    live.rx(&[0xF4, 0x27], 0);
    live.rx(&[0xFA], 0);
    let before = live.clone();
    let mut after = before.clone();
    after.set(0, 31.5);
    let mut expect = after.clone();
    live.adopt_values(&before, &after);
    assert_eq!(live.ptr, 0xFA, "pointer kept");
    assert_eq!(live.reg[0xF4], 0x27, "the master's write kept");
    assert_eq!(live.v, after.v);
    expect.ptr = live.ptr;
    expect.cmd = live.cmd;
    expect.reads = live.reads;
    expect.writes = live.writes;
    assert_eq!(live, expect, "everything else as computed on the copy");
}
