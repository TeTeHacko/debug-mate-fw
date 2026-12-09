//! Sensor conversions and address hints — the Rust twin of `test_sensors()` in
//! `tests/native/test_i2c.cpp`.
use dm_core::i2cdev::{
    Bmp3Calib, Bmp280Calib, aht20_decode, crc8_sensirion, hint, max17048_soc, max17048_volts,
    sht3x_decode, sht4x_decode,
};

fn near(a: f64, b: f64, eps: f64) -> bool {
    (a - b).abs() < eps
}

#[test]
fn sensors() {
    assert_eq!(
        crc8_sensirion(&[0xBE, 0xEF]),
        0x92,
        "Sensirion datasheet CRC example"
    );

    let sht = [0x66, 0x66, 0x93, 0x80, 0x00, 0xA2];
    let r = sht4x_decode(&sht).expect("SHT4x");
    assert!(
        near(r.t_c, 25.0, 1e-9) && near(r.rh, 56.50095, 1e-4),
        "SHT4x {r:?}"
    );
    let r = sht3x_decode(&sht).expect("SHT3x");
    assert!(
        near(r.t_c, 25.0, 1e-9) && near(r.rh, 50.00076, 1e-4),
        "SHT3x {r:?}"
    );
    let mut bad = sht;
    bad[5] ^= 1;
    assert!(sht4x_decode(&bad).is_none(), "CRC error rejected");

    let aht = [0x1C, 0x80, 0x00, 0x06, 0x00, 0x00, 0x4E];
    let r = aht20_decode(&aht).expect("AHT20");
    assert!(
        near(r.t_c, 25.0, 1e-9) && near(r.rh, 50.0, 1e-9),
        "AHT20 {r:?}"
    );
    let mut busy = aht;
    busy[0] |= 0x80;
    assert!(aht20_decode(&busy).is_none(), "busy rejected");

    // BMP280 datasheet §8.1 example
    let dig: [i32; 12] = [
        27504, 26435, -1000, 36477, -10685, 3024, 2855, 140, -7, 15500, -14600, 6000,
    ];
    let mut nvm = [0u8; 24];
    for (i, d) in dig.iter().enumerate() {
        nvm[2 * i] = (d & 0xFF) as u8;
        nvm[2 * i + 1] = ((d >> 8) & 0xFF) as u8;
    }
    let c2 = Bmp280Calib::from_nvm(&nvm);
    assert!(
        c2.t1 == 27504 && c2.t3 == -1000 && c2.p1 == 36477 && c2.p8 == -14600,
        "BMP280 calibration"
    );
    let r = c2.compensate(519888, 415148).expect("BMP280");
    assert!(
        near(r.t_c, 25.08, 0.01) && near(r.p_pa, 100653.27, 0.1),
        "BMP280 {r:?}"
    );
    // the same raw values as data registers (press msb lsb xlsb, temp msb lsb xlsb)
    let d280 = [
        (415148 >> 12) as u8,
        ((415148 >> 4) & 0xFF) as u8,
        ((415148 % 16) << 4) as u8,
        (519888 >> 12) as u8,
        ((519888 >> 4) & 0xFF) as u8,
        ((519888 % 16) << 4) as u8,
    ];
    let r = c2.decode(&d280).expect("BMP280 data bytes");
    assert!(near(r.t_c, 25.08, 0.01), "BMP280 data bytes");
    assert!(
        c2.compensate(0x80000, 415148).is_none(),
        "skipped measurement rejected"
    );

    // BMP388: an NVM image and raw values cross-checked with an independent implementation of the
    // datasheet formulas (§9.1-9.3): T = 24.9514 °C, p = 98486.64 Pa.
    let nvm3 = [
        0xCC, 0x6A, 0x25, 0x4B, 0xF9, 0x3B, 0xF7, 0x1A, 0xF4, 0x23, 0x00, 0x4D, 0x62, 0x58, 0x76,
        0x03, 0xF9, 0x9F, 0x42, 0x09, 0xC4,
    ];
    let c3 = Bmp3Calib::from_nvm(&nvm3);
    let d3 = [0x10, 0x5E, 0x5F, 0xC8, 0x16, 0x80];
    let r = c3.compensate(&d3);
    assert!(
        near(r.t_c, 24.951356948901093, 1e-9) && near(r.p_pa, 98486.64457506027, 1e-6),
        "BMP388 {r:?}"
    );

    assert!(
        near(max17048_volts(0xC350), 3.90625, 1e-9) && near(max17048_soc(0x5780), 87.5, 1e-9),
        "MAX17048"
    );

    assert!(
        hint(0x44) == "SHT3x / SHT4x" && hint(0x3C).starts_with("OLED") && hint(0x01).is_empty(),
        "hints"
    );
}

/// Beyond the C test: every address of `dm_i2c_hint()` against a table written out from the C
/// switch, so a slip in the `match` ranges shows up.
#[test]
fn hint_table() {
    let mut want = [""; 128];
    let mut set = |addrs: &[u8], s: &'static str| {
        for &a in addrs {
            want[usize::from(a)] = s;
        }
    };
    set(&[0x0D, 0x1E], "magnetometer");
    set(&[0x18, 0x19], "LIS3DH accel");
    set(&[0x1D], "ADXL345 accel");
    set(&[0x53], "ADXL345 / EEPROM");
    set(&[0x20, 0x21, 0x22], "IO expander");
    set(&[0x23], "BH1750 light / IO exp.");
    set(&[0x24, 0x25, 0x26, 0x27], "IO exp. / LCD backpack");
    set(&[0x29], "VL53L0X / TSL2591");
    set(&[0x36], "MAX1704x fuel gauge");
    set(&[0x38], "AHT20 / DHT20");
    set(&[0x39], "APDS9960 / TSL2561");
    set(&[0x3C, 0x3D], "OLED SSD1306 / SH1106");
    set(&[0x40], "INA219 / HDC1080 / SHT2x");
    set(&[0x44, 0x45], "SHT3x / SHT4x");
    set(&[0x46], "SHT4x");
    set(&[0x48, 0x49, 0x4A, 0x4B], "ADS1115 / TMP102");
    set(&[0x50, 0x51, 0x52, 0x54, 0x55, 0x56], "EEPROM");
    set(&[0x57], "EEPROM / MAX3010x");
    set(&[0x5A], "MLX90614 / CCS811");
    set(&[0x5C], "BH1750 / AM2320");
    set(&[0x60], "SI1145 / MPL3115");
    set(&[0x61], "SCD30 CO2");
    set(&[0x62], "SCD4x CO2");
    set(&[0x68, 0x69], "MPU6050 / DS3231 RTC");
    set(&[0x70], "TCA9548A mux");
    set(&[0x76, 0x77], "BMP/BME280 / BMP3xx");
    for a in 0..=255u8 {
        let w = if a < 128 { want[usize::from(a)] } else { "" };
        assert_eq!(hint(a), w, "hint 0x{a:02X}");
    }
}
