//! What sits at an I²C address and what it measures — port of `dm_i2cdev.c` (pure logic, tested
//! against datasheet examples).
//!
//! The bus work (which bytes to send, when to wait) lives in the firmware's port code; here are the
//! address hints, the CRC and the conversions of the sensors the tester measures:
//!
//! | sensor | address | measures | wire format |
//! |---|---|---|---|
//! | `SHT4x` | 0x44-0x46 | T + RH | cmd 0xFD, 6 B with CRC-8 |
//! | `SHT3x` | 0x44/0x45 | T + RH | cmd 0x2400, 6 B with CRC-8 |
//! | AHT20 / DHT20 | 0x38 | T + RH | cmd AC 33 00, 7 B (status, 5 data, CRC-8) |
//! | BMP388 / BMP390 | 0x76/0x77 | T + p | 21 B calibration at 0x31, data 6 B at 0x04 |
//! | BMP280 / BME280 | 0x76/0x77 | T + p | 24 B calibration at 0x88, data 6 B at 0xF7 |
//! | MAX17048 | 0x36 | cell V + `SoC` | VCELL 0x02 (78.125 µV), SOC 0x04 (1/256 %) |
//!
//! # API shape (relied on by `i2cemu` and `i2cwatch`)
//!
//! * [`hint`] — `&'static str`, `""` when the address is unknown (as in C).
//! * [`crc8_sensirion`] — takes a slice.
//! * Decoders take the exact wire-sized arrays (`&[u8; 6]` / `&[u8; 7]`) and return `Option`
//!   (`None` where C returned `false`): [`sht4x_decode`], [`sht3x_decode`] → [`TempRh`],
//!   [`aht20_decode`] → [`TempRh`].
//! * Bosch calibration is a plain struct built by `from_nvm` from the raw NVM bytes
//!   ([`Bmp3Calib::from_nvm`], [`Bmp280Calib::from_nvm`]); compensation is a method on it
//!   returning [`TempPressure`] ([`Bmp3Calib::compensate`], [`Bmp280Calib::compensate`] /
//!   [`Bmp280Calib::decode`]). All struct fields are `pub` so a caller (e.g. an emulated device)
//!   may build calibrations directly.
//! * MAX17048: [`max17048_volts`], [`max17048_soc`] take the already byte-swapped 16-bit register.

/// Temperature and relative humidity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TempRh {
    /// Temperature in °C.
    pub t_c: f64,
    /// Relative humidity in %.
    pub rh: f64,
}

/// Temperature and pressure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TempPressure {
    /// Temperature in °C.
    pub t_c: f64,
    /// Pressure in Pa.
    pub p_pa: f64,
}

/// Usual devices at an address (`"SHT3x / SHT4x"`, `"OLED SSD1306 / SH1106"`, …); `""` when unknown.
/// Port of `dm_i2c_hint()`.
#[must_use]
pub fn hint(addr: u8) -> &'static str {
    match addr {
        0x0D | 0x1E => "magnetometer",
        0x18 | 0x19 => "LIS3DH accel",
        0x1D => "ADXL345 accel",
        0x53 => "ADXL345 / EEPROM",
        0x23 => "BH1750 light / IO exp.",
        0x20..=0x22 => "IO expander",
        0x24..=0x27 => "IO exp. / LCD backpack",
        0x29 => "VL53L0X / TSL2591",
        0x36 => "MAX1704x fuel gauge",
        0x38 => "AHT20 / DHT20",
        0x39 => "APDS9960 / TSL2561",
        0x3C | 0x3D => "OLED SSD1306 / SH1106",
        0x40 => "INA219 / HDC1080 / SHT2x",
        0x44 | 0x45 => "SHT3x / SHT4x",
        0x46 => "SHT4x",
        0x48..=0x4B => "ADS1115 / TMP102",
        0x50..=0x52 | 0x54..=0x56 => "EEPROM",
        0x57 => "EEPROM / MAX3010x",
        0x5A => "MLX90614 / CCS811",
        0x5C => "BH1750 / AM2320",
        0x60 => "SI1145 / MPL3115",
        0x61 => "SCD30 CO2",
        0x62 => "SCD4x CO2",
        0x68 | 0x69 => "MPU6050 / DS3231 RTC",
        0x70 => "TCA9548A mux",
        0x76 | 0x77 => "BMP/BME280 / BMP3xx",
        _ => "",
    }
}

/// Sensirion CRC-8 (poly 0x31, init 0xFF) — also AHT20. Port of `dm_crc8_sensirion()`.
#[must_use]
pub fn crc8_sensirion(d: &[u8]) -> u8 {
    let mut crc = 0xFFu8;
    for &b in d {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x31
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// The two words of a Sensirion 6-byte answer, `None` on a CRC error.
#[allow(clippy::trivially_copy_pass_by_ref)] // keeps the callers uniform with the public decoders
fn sensirion_words(d: &[u8; 6]) -> Option<(u16, u16)> {
    if crc8_sensirion(&d[0..2]) != d[2] || crc8_sensirion(&d[3..5]) != d[5] {
        return None;
    }
    Some((
        u16::from_be_bytes([d[0], d[1]]),
        u16::from_be_bytes([d[3], d[4]]),
    ))
}

/// `SHT4x` 6-byte answer (T msb lsb crc, RH msb lsb crc); `None` on a CRC error.
/// Port of `dm_sht4x_decode()`.
#[must_use]
pub fn sht4x_decode(d: &[u8; 6]) -> Option<TempRh> {
    let (t, h) = sensirion_words(d)?;
    Some(TempRh {
        t_c: -45.0 + 175.0 * f64::from(t) / 65535.0,
        rh: (-6.0 + 125.0 * f64::from(h) / 65535.0).clamp(0.0, 100.0),
    })
}

/// `SHT3x` 6-byte answer; `None` on a CRC error. Port of `dm_sht3x_decode()`.
#[must_use]
pub fn sht3x_decode(d: &[u8; 6]) -> Option<TempRh> {
    let (t, h) = sensirion_words(d)?;
    Some(TempRh {
        t_c: -45.0 + 175.0 * f64::from(t) / 65535.0,
        rh: (100.0 * f64::from(h) / 65535.0).clamp(0.0, 100.0),
    })
}

/// AHT20 / DHT20 7-byte answer; `None` while busy (status bit 7) or on a CRC error.
/// Port of `dm_aht20_decode()`.
#[must_use]
pub fn aht20_decode(d: &[u8; 7]) -> Option<TempRh> {
    if d[0] & 0x80 != 0 || crc8_sensirion(&d[0..6]) != d[6] {
        return None;
    }
    let h = u32::from(d[1]) << 12 | u32::from(d[2]) << 4 | u32::from(d[3] >> 4);
    let t = u32::from(d[3] & 0x0F) << 16 | u32::from(d[4]) << 8 | u32::from(d[5]);
    Some(TempRh {
        rh: f64::from(h) * 100.0 / 1048576.0,
        t_c: f64::from(t) * 200.0 / 1048576.0 - 50.0,
    })
}

/// Bosch BMP3 (BMP388/390) calibration, scaled to floating point (datasheet §9.1).
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(missing_docs)] // PAR_T1.. / PAR_P1.. of the datasheet
pub struct Bmp3Calib {
    pub t1: f64,
    pub t2: f64,
    pub t3: f64,
    pub p1: f64,
    pub p2: f64,
    pub p3: f64,
    pub p4: f64,
    pub p5: f64,
    pub p6: f64,
    pub p7: f64,
    pub p8: f64,
    pub p9: f64,
    pub p10: f64,
    pub p11: f64,
}

impl Bmp3Calib {
    /// Calibration from the 21 NVM bytes at 0x31. Port of `dm_bmp3_calib()`.
    #[must_use]
    pub fn from_nvm(d: &[u8; 21]) -> Self {
        let u16_at = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
        let i16_at = |i: usize| i16::from_le_bytes([d[i], d[i + 1]]);
        let i8_at = |i: usize| d[i] as i8;
        Self {
            t1: f64::from(u16_at(0)) * 256.0,                   // / 2^-8
            t2: f64::from(u16_at(2)) / 1073741824.0,            // / 2^30
            t3: f64::from(i8_at(4)) / 281474976710656.0,        // / 2^48
            p1: (f64::from(i16_at(5)) - 16384.0) / 1048576.0,   // (- 2^14) / 2^20
            p2: (f64::from(i16_at(7)) - 16384.0) / 536870912.0, // (- 2^14) / 2^29
            p3: f64::from(i8_at(9)) / 4294967296.0,             // / 2^32
            p4: f64::from(i8_at(10)) / 137438953472.0,          // / 2^37
            p5: f64::from(u16_at(11)) * 8.0,                    // / 2^-3
            p6: f64::from(u16_at(13)) / 64.0,                   // / 2^6
            p7: f64::from(i8_at(15)) / 256.0,                   // / 2^8
            p8: f64::from(i8_at(16)) / 32768.0,                 // / 2^15
            p9: f64::from(i16_at(17)) / 281474976710656.0,      // / 2^48
            p10: f64::from(i8_at(19)) / 281474976710656.0,      // / 2^48
            p11: f64::from(i8_at(20)) / 36893488147419103232.0, // / 2^65
        }
    }

    /// Compensation of the 24-bit raw values; `d` = data bytes 0x04..0x09 (press xlsb lsb msb,
    /// temp xlsb lsb msb). Port of `dm_bmp3_compensate()`.
    #[must_use]
    pub fn compensate(&self, d: &[u8; 6]) -> TempPressure {
        let c = self;
        let up = f64::from(u32::from(d[2]) << 16 | u32::from(d[1]) << 8 | u32::from(d[0]));
        let ut = f64::from(u32::from(d[5]) << 16 | u32::from(d[4]) << 8 | u32::from(d[3]));
        let d1 = ut - c.t1;
        let t = d1 * c.t2 + d1 * d1 * c.t3;
        let o1 = c.p5 + c.p6 * t + c.p7 * t * t + c.p8 * t * t * t;
        let o2 = up * (c.p1 + c.p2 * t + c.p3 * t * t + c.p4 * t * t * t);
        let o3 = up * up * (c.p9 + c.p10 * t) + up * up * up * c.p11;
        TempPressure {
            t_c: t,
            p_pa: o1 + o2 + o3,
        }
    }
}

/// Bosch BMP280 / BME280 calibration (the 12 `dig_*` words).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // dig_T1.. / dig_P1.. of the datasheet
pub struct Bmp280Calib {
    pub t1: u16,
    pub p1: u16,
    pub t2: i16,
    pub t3: i16,
    pub p2: i16,
    pub p3: i16,
    pub p4: i16,
    pub p5: i16,
    pub p6: i16,
    pub p7: i16,
    pub p8: i16,
    pub p9: i16,
}

impl Bmp280Calib {
    /// Calibration from the 24 bytes at 0x88 (little endian words). Port of `dm_bmp280_calib()`.
    #[must_use]
    pub fn from_nvm(d: &[u8; 24]) -> Self {
        let u = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
        let s = |i: usize| i16::from_le_bytes([d[i], d[i + 1]]);
        Self {
            t1: u(0),
            t2: s(2),
            t3: s(4),
            p1: u(6),
            p2: s(8),
            p3: s(10),
            p4: s(12),
            p5: s(14),
            p6: s(16),
            p7: s(18),
            p8: s(20),
            p9: s(22),
        }
    }

    /// BMP280 datasheet §8.1, the double-precision compensation of the 20-bit raw values.
    /// `None` for an empty calibration or a skipped value (0x80000). Port of
    /// `dm_bmp280_compensate()`.
    #[must_use]
    pub fn compensate(&self, adc_t: i32, adc_p: i32) -> Option<TempPressure> {
        let c = self;
        if c.t1 == 0 || c.p1 == 0 || adc_t == 0x80000 || adc_p == 0x80000 {
            return None;
        }
        let (t1, p1) = (f64::from(c.t1), f64::from(c.p1));
        let (t2, t3) = (f64::from(c.t2), f64::from(c.t3));
        let (p2, p3, p4, p5, p6) = (
            f64::from(c.p2),
            f64::from(c.p3),
            f64::from(c.p4),
            f64::from(c.p5),
            f64::from(c.p6),
        );
        let (p7, p8, p9) = (f64::from(c.p7), f64::from(c.p8), f64::from(c.p9));
        let at = f64::from(adc_t);
        let mut v1 = (at / 16384.0 - t1 / 1024.0) * t2;
        let mut v2 = (at / 131072.0 - t1 / 8192.0) * (at / 131072.0 - t1 / 8192.0) * t3;
        let t_fine = v1 + v2;
        let t_c = t_fine / 5120.0;
        v1 = t_fine / 2.0 - 64000.0;
        v2 = v1 * v1 * p6 / 32768.0;
        v2 += v1 * p5 * 2.0;
        v2 = v2 / 4.0 + p4 * 65536.0;
        v1 = (p3 * v1 * v1 / 524288.0 + p2 * v1) / 524288.0;
        v1 = (1.0 + v1 / 32768.0) * p1;
        if v1 == 0.0 {
            return None;
        }
        let mut p = 1048576.0 - f64::from(adc_p);
        p = (p - v2 / 4096.0) * 6250.0 / v1;
        v1 = p9 * p * p / 2147483648.0;
        v2 = p * p8 / 32768.0;
        Some(TempPressure {
            t_c,
            p_pa: p + (v1 + v2 + p7) / 16.0,
        })
    }

    /// Compensation of the data bytes 0xF7..0xFC (press msb lsb xlsb, temp msb lsb xlsb).
    /// Port of `dm_bmp280_decode()`.
    #[must_use]
    pub fn decode(&self, d: &[u8; 6]) -> Option<TempPressure> {
        let p = (u32::from(d[0]) << 12 | u32::from(d[1]) << 4 | u32::from(d[2] >> 4)) as i32;
        let t = (u32::from(d[3]) << 12 | u32::from(d[4]) << 4 | u32::from(d[5] >> 4)) as i32;
        self.compensate(t, p)
    }
}

/// MAX17048 VCELL register (78.125 µV per LSB) → volts. Port of `dm_max17048_volts()`.
#[must_use]
pub fn max17048_volts(vcell: u16) -> f64 {
    f64::from(vcell) * 78.125e-6
}

/// MAX17048 SOC register (1/256 % per LSB) → percent. Port of `dm_max17048_soc()`.
#[must_use]
pub fn max17048_soc(soc: u16) -> f64 {
    f64::from(soc) / 256.0
}
