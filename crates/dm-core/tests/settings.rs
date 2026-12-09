//! Settings defaults / validation and the deferred NVS save — the Rust twin of
//! `tests/native/test_settings.cpp`.
use dm_core::settings::{BACKLIGHT_MAX, BACKLIGHT_MIN, Saver, Settings, backlight_duty};
use dm_core::ui::{I2cRole, POWER_VIEWS, PortMode};

fn st(
    grove: bool,
    baud: u32,
    power_view: u8,
    backlight: u8,
    port_mode: u8,
    i2c_role: u8,
) -> Settings {
    Settings {
        grove,
        baud,
        power_view,
        backlight,
        port_mode,
        i2c_role,
        pullups: false,
        corner_r: dm_core::settings::CORNER_R_DEFAULT,
    }
}

#[test]
fn defaults_sanitize() {
    let mut s = Settings::default();
    assert!(
        s.grove && s.baud == 9600 && s.power_view == 0 && s.backlight == 100,
        "defaults Grove/9600/0/100 %"
    );
    assert!(!s.sanitize(), "defaults are valid");

    let mut bad = st(false, 0, 200, 50, 0, 0);
    assert!(bad.sanitize(), "fixed something");
    assert!(
        bad.baud == 9600 && bad.power_view == 0 && !bad.grove,
        "bad fields reset, valid kept: {} {}",
        bad.baud,
        bad.power_view
    );
    assert_eq!(bad.backlight, 50, "valid backlight kept");
    let mut custom = st(true, 250_000, (POWER_VIEWS - 1) as u8, 5, 0, 0);
    assert!(
        !custom.sanitize() && custom.baud == 250_000,
        "host-set non-preset baud is kept"
    );
    let mut huge = st(true, 6_000_000, 0, 100, 0, 0);
    assert!(huge.sanitize() && huge.baud == 9600, "> 5 MBd rejected");
}

#[test]
fn port_mode() {
    let mut s = Settings::default();
    assert_eq!(
        s.port_mode,
        PortMode::Uart as u8,
        "boots as UART by default"
    );
    s.port_mode = PortMode::I2c as u8;
    s.i2c_role = I2cRole::Sniff as u8;
    assert!(!s.sanitize(), "I2C sniff kept");
    s.i2c_role = I2cRole::Device as u8;
    assert!(
        s.sanitize() && s.i2c_role == I2cRole::Sniff as u8,
        "an emulated device comes back as sniff"
    );
    s.grove = false;
    s.i2c_role = I2cRole::Master as u8;
    assert!(
        s.sanitize() && s.port_mode == PortMode::I2c as u8 && s.i2c_role == I2cRole::Sniff as u8,
        "XIAO has no I2C master: sniff"
    );
    s.pullups = true;
    assert!(
        !s.sanitize() && s.pullups,
        "XIAO I2C sniff keeps its pull-ups"
    );
    s.grove = true;
    assert!(s.sanitize() && !s.pullups, "Grove has its own: off");
    s.grove = false;
    s.pullups = true;
    s.port_mode = 9;
    assert!(
        s.sanitize() && s.port_mode == PortMode::Uart as u8 && !s.pullups,
        "garbage → UART, no pull-ups"
    );
    let a = Settings::default();
    let mut b = a;
    b.port_mode = PortMode::Io as u8;
    assert!(a != b, "a mode change is a change (saved)");
}

#[test]
fn backlight() {
    let mut s = st(true, 9600, 0, 4, 0, 0);
    assert!(s.sanitize() && s.backlight == 100, "4 % → default");
    s.backlight = 101;
    assert!(s.sanitize() && s.backlight == 100, "101 % → default");
    let max = 1023;
    assert_eq!(backlight_duty(100, max), max, "100 % = full");
    assert_eq!(backlight_duty(200, max), max, "clamped high");
    assert_eq!(
        backlight_duty(50, max),
        256,
        "50 % ≈ quarter duty (gamma 2)"
    );
    assert!(
        backlight_duty(0, max) == backlight_duty(u32::from(BACKLIGHT_MIN), max)
            && backlight_duty(0, max) >= 1,
        "clamped low, never dark: {}",
        backlight_duty(0, max)
    );
    let mut prev = 0;
    let mut mono = true;
    for p in u32::from(BACKLIGHT_MIN)..=u32::from(BACKLIGHT_MAX) {
        let d = backlight_duty(p, max);
        mono = mono && d >= prev;
        prev = d;
    }
    assert!(mono, "monotonic");
    // Saver persists a backlight change like any other field.
    let a = Settings::default();
    let mut b = a;
    b.backlight = 40;
    assert!(a != b, "backlight is part of equality");
}

#[test]
fn saver() {
    let loaded = Settings::default();
    let mut sv = Saver::new(&loaded);
    let mut t = 1000u32;

    assert!(!sv.update(&loaded, t + 5000), "no change → never save");

    // Spinning through baud rates: every change restarts the delay, nothing written meanwhile.
    let mut cur = loaded;
    let mut saves = 0;
    for b in [19_200, 38_400, 57_600, 115_200] {
        cur.baud = b;
        for _ in 0..5 {
            saves += i32::from(sv.update(&cur, t));
            t += 100;
        }
    }
    assert_eq!(saves, 0, "no save while changing");
    // The last change happened 5 samples (500 ms) before t. Stable < 2 s → nothing; ≥ 2 s → save.
    let changed = t - 500;
    assert!(!sv.update(&cur, changed + 1900), "1.9 s");
    assert!(sv.update(&cur, changed + 2000), "2.0 s → save");
    sv.saved();
    assert!(!sv.update(&cur, t + 9000), "saved → not again");
    assert_eq!(sv.saved.baud, 115_200, "saved value");

    // Change and change back before the delay → nothing to write.
    cur.grove = false;
    sv.update(&cur, t + 10_000);
    cur.grove = true;
    sv.update(&cur, t + 10_500);
    assert!(!sv.update(&cur, t + 20_000), "reverted → no write");

    // millis wrap-around
    sv = Saver::new(&loaded);
    cur = loaded;
    cur.power_view = 2;
    sv.update(&cur, 0xFFFF_FF00);
    assert!(sv.update(&cur, 0xFFFF_FF00u32.wrapping_add(2100)), "wrap");
}

#[test]
fn record_round_trip() {
    let s = st(
        false,
        115_200,
        2,
        40,
        PortMode::I2c as u8,
        I2cRole::Sniff as u8,
    );
    let s = Settings { pullups: true, ..s };
    let b = s.to_bytes();
    assert_eq!(b[0], 1);
    assert_eq!(b.len(), dm_core::settings::RECORD_SIZE);
    assert_eq!(&b[2..6], &115_200u32.to_le_bytes());
    assert_eq!(Settings::from_bytes(&b), Some(s));
    assert_eq!(
        Settings::from_bytes(&Settings::default().to_bytes()),
        Some(Settings::default())
    );
}

#[test]
fn record_rejects_wrong_version_and_short_input() {
    let mut b = Settings::default().to_bytes();
    b[0] = 2;
    assert_eq!(Settings::from_bytes(&b), None);
    b[0] = 0;
    assert_eq!(Settings::from_bytes(&b), None);
    let good = Settings::default().to_bytes();
    // 11 bytes = a record from before corner_r (valid); anything shorter is not
    assert_eq!(Settings::from_bytes(&good[..good.len() - 2]), None);
    assert_eq!(Settings::from_bytes(&[]), None);
    // a longer record (newer writer) still reads
    let mut long = [0u8; 16];
    long[..good.len()].copy_from_slice(&good);
    assert_eq!(Settings::from_bytes(&long), Some(Settings::default()));
}

#[test]
fn record_out_of_range_values_are_fixed_by_sanitize() {
    let mut b = Settings::default().to_bytes();
    b[2..6].copy_from_slice(&1u32.to_le_bytes()); // baud
    b[6] = 200; // power view
    b[7] = 0; // backlight
    b[8] = 99; // port mode
    let mut s = Settings::from_bytes(&b).unwrap();
    assert!(s.sanitize());
    let d = Settings::default();
    assert_eq!(
        (s.baud, s.power_view, s.backlight),
        (d.baud, d.power_view, d.backlight)
    );
    assert_eq!(
        (s.port_mode, s.i2c_role),
        (PortMode::Uart as u8, I2cRole::Master as u8)
    );
}

#[test]
fn corner_r_round_trip_and_old_records() {
    use dm_core::settings::{CORNER_R_DEFAULT, RECORD_SIZE, Settings};
    let s = Settings {
        corner_r: 64,
        ..Settings::default()
    };
    let b = s.to_bytes();
    assert_eq!(b.len(), RECORD_SIZE);
    assert_eq!(Settings::from_bytes(&b), Some(s));
    // A record written before corner_r (11 bytes) reads with the default radius.
    let old = Settings::from_bytes(&b[..RECORD_SIZE - 1]).expect("old record");
    assert_eq!(old.corner_r, CORNER_R_DEFAULT);
    let mut bad = s;
    bad.corner_r = 0;
    assert!(bad.sanitize());
    assert_eq!(bad.corner_r, CORNER_R_DEFAULT);
    bad.corner_r = 200;
    assert!(bad.sanitize());
    assert_eq!(bad.corner_r, CORNER_R_DEFAULT);
}
