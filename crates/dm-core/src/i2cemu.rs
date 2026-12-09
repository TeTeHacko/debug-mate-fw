//! I²C devices the Mate can pretend to be — port of `dm_i2cemu.c` (pure logic; the answers decode
//! back with [`crate::i2cdev`], the conversions the sniffer and the tester use).
//!
//! The firmware's slave passes every write to [`Emu::rx`], asks [`Emu::tx`] for the answer when a
//! read starts (it sends as much of it as the master reads, byte by byte) and reports how much was
//! read with [`Emu::read_done`].
//!
//! | kind | address | behaviour |
//! |---|---|---|
//! | DS3231 | 0x68 | RTC: time follows the Mate's clock plus an offset; OSF set until a time is set |
//! | AHT20 / DHT20 | 0x38 | `AC 33 00` → status + 20-bit RH + 20-bit T + CRC |
//! | `SHT4x` | 0x44-0x46 | `FD` / `F6` / `E0` (and the heater commands) → T + RH with CRCs; `89` serial |
//! | BMP280 / BME280 | 0x76/0x77 | chip id 0x58 / 0x60, calibration at 0x88, data at 0xF7 |
//! | BMP388 | 0x76/0x77 | chip id 0x50, calibration at 0x31, data at 0x04 |
//! | INA226 | 0x40-0x4F | shunt / bus / current / power registers |
//! | MAX17048 | 0x36 | VCELL, SOC, CRATE, VERSION, CONFIG, … (16-bit, even byte addresses) |
//! | PCF8574 | 0x20-0x27, 0x38-0x3F | quasi-bidirectional port: read = written latch & inputs |
//!
//! Raw register values are computed when a value is set (the Bosch ones by searching the raw value
//! that compensates to it), so a read in the interrupt only copies bytes.

use crate::i2cdev::{Bmp3Calib, Bmp280Calib, TempPressure, crc8_sensirion};
use core::fmt::Write;

/// Number of device kinds (`DM_EMU_KINDS`).
pub const EMU_KINDS: usize = 9;
/// Values per device (`DM_EMU_VALUES`).
pub const EMU_VALUES: usize = 4;

/// A kind of emulated device (`dm_emu_kind_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the device names are the documentation
pub enum EmuKind {
    Ds3231,
    Aht20,
    Sht4x,
    Bmp280,
    Bme280,
    Bmp388,
    Ina226,
    Max17048,
    Pcf8574,
}

/// `dm_emu_name`: the display names, by kind index.
pub const EMU_NAME: [&str; EMU_KINDS] = [
    "DS3231", "AHT20", "SHT4x", "BMP280", "BME280", "BMP388", "INA226", "MAX17048", "PCF8574",
];
/// `dm_emu_addr`: the default addresses, by kind index.
pub const EMU_ADDR: [u8; EMU_KINDS] = [0x68, 0x38, 0x44, 0x77, 0x77, 0x77, 0x40, 0x36, 0x20];
/// `dm_emu_value_name`: what a kind measures (name with unit, `""` = unused), by kind index.
pub const EMU_VALUE_NAME: [[&str; EMU_VALUES]; EMU_KINDS] = [
    ["T °C", "", "", ""],
    ["T °C", "RH %", "", ""],
    ["T °C", "RH %", "", ""],
    ["T °C", "p hPa", "", ""],
    ["T °C", "p hPa", "RH %", ""],
    ["T °C", "p hPa", "", ""],
    ["bus V", "I A", "shunt Ω", ""],
    ["cell V", "SoC %", "rate %/h", ""],
    ["inputs", "", "", ""],
];
/// `dm_emu_value_default`: the values after init (single precision like in C), by kind index.
pub const EMU_VALUE_DEFAULT: [[f32; EMU_VALUES]; EMU_KINDS] = [
    [25.0, 0.0, 0.0, 0.0],
    [22.0, 45.0, 0.0, 0.0],
    [22.0, 45.0, 0.0, 0.0],
    [22.0, 1013.25, 0.0, 0.0],
    [22.0, 1013.25, 45.0, 0.0],
    [22.0, 1013.25, 0.0, 0.0],
    [5.0, 0.1, 0.1, 0.0],
    [3.9, 80.0, -1.0, 0.0],
    [255.0, 0.0, 0.0, 0.0],
];

/// Limits of `set()` per kind and value: `[lo, hi]`.
const LIMITS: [[[f64; 2]; EMU_VALUES]; EMU_KINDS] = [
    [[-40.0, 85.0], [0.0; 2], [0.0; 2], [0.0; 2]],
    [[-40.0, 85.0], [0.0, 100.0], [0.0; 2], [0.0; 2]],
    [[-40.0, 125.0], [0.0, 100.0], [0.0; 2], [0.0; 2]],
    [[-40.0, 85.0], [300.0, 1100.0], [0.0; 2], [0.0; 2]],
    [[-40.0, 85.0], [300.0, 1100.0], [0.0, 100.0], [0.0; 2]],
    [[-40.0, 85.0], [300.0, 1250.0], [0.0; 2], [0.0; 2]],
    [[0.0, 40.95], [-8.0, 8.0], [0.001, 100.0], [0.0; 2]],
    [[0.0, 5.12], [0.0, 255.99], [-6815.0, 6815.0], [0.0; 2]],
    [[0.0, 255.0], [0.0; 2], [0.0; 2], [0.0; 2]],
];

impl EmuKind {
    /// All kinds in index order.
    pub const ALL: [EmuKind; EMU_KINDS] = [
        EmuKind::Ds3231,
        EmuKind::Aht20,
        EmuKind::Sht4x,
        EmuKind::Bmp280,
        EmuKind::Bme280,
        EmuKind::Bmp388,
        EmuKind::Ina226,
        EmuKind::Max17048,
        EmuKind::Pcf8574,
    ];

    /// The kind with this index; anything out of range (also a negative value) falls back to the
    /// first device, as `dm_i2cemu_init()` does.
    #[must_use]
    pub fn from_raw(k: i32) -> Self {
        usize::try_from(k)
            .ok()
            .and_then(|i| Self::ALL.get(i).copied())
            .unwrap_or(EmuKind::Ds3231)
    }

    /// Index into the tables ([`EMU_NAME`], …).
    #[must_use]
    pub fn index(self) -> usize {
        self as usize
    }

    /// Display name (`dm_emu_name[kind]`).
    #[must_use]
    pub fn name(self) -> &'static str {
        EMU_NAME[self.index()]
    }

    /// Default address (`dm_emu_addr[kind]`).
    #[must_use]
    pub fn default_addr(self) -> u8 {
        EMU_ADDR[self.index()]
    }

    /// Whether the kind can sit at `a`. Port of `dm_emu_addr_ok()`.
    #[must_use]
    pub fn addr_ok(self, a: u8) -> bool {
        match self {
            EmuKind::Sht4x => (0x44..=0x46).contains(&a),
            EmuKind::Bmp280 | EmuKind::Bme280 | EmuKind::Bmp388 => a == 0x76 || a == 0x77,
            EmuKind::Ina226 => (0x40..=0x4F).contains(&a),
            EmuKind::Pcf8574 => (0x20..=0x27).contains(&a) || (0x38..=0x3F).contains(&a),
            _ => a == self.default_addr(),
        }
    }
}

/// A calendar time (`dm_civil_t`), UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Civil {
    /// Year (2000-2099 for the DS3231's century bit).
    pub year: i32,
    /// Month 1-12.
    pub month: i32,
    /// Day of month 1-31.
    pub day: i32,
    /// Hour 0-23.
    pub hour: i32,
    /// Minute 0-59.
    pub min: i32,
    /// Second 0-59.
    pub sec: i32,
    /// Day of the week, 0 = Sunday.
    pub wday: i32,
}

/// Howard Hinnant's `days_from_civil`.
fn days_from_civil(y: i32, m: i32, d: i32) -> i64 {
    let y = i64::from(y - i32::from(m <= 2));
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let doy = (153 * i64::from(m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Unix seconds → calendar. Port of `dm_civil_from_unix()`.
#[must_use]
pub fn civil_from_unix(t: u32) -> Civil {
    let mut z = i64::from(t / 86400);
    let s = i64::from(t % 86400);
    let wday = ((z + 4) % 7) as i32; // 1970-01-01 was a Thursday
    z += 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as i32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as i32;
    Civil {
        year: (yoe + era * 400 + i64::from(month <= 2)) as i32,
        month,
        day,
        hour: (s / 3600) as i32,
        min: (s / 60 % 60) as i32,
        sec: (s % 60) as i32,
        wday,
    }
}

/// Calendar → Unix seconds. Port of `dm_unix_from_civil()`.
#[must_use]
pub fn unix_from_civil(c: &Civil) -> u32 {
    let d = days_from_civil(c.year, c.month, c.day);
    // the time of day is plain `int` arithmetic in C
    let tod = c
        .hour
        .wrapping_mul(3600)
        .wrapping_add(c.min.wrapping_mul(60))
        .wrapping_add(c.sec);
    (d * 86400 + i64::from(tod)) as u32
}

fn bcd(v: i32) -> u8 {
    ((v / 10) << 4 | (v % 10)) as u8
}

fn unbcd(v: u8) -> i32 {
    i32::from(v >> 4) * 10 + i32::from(v & 15)
}

fn clampd(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

fn lround_clamp(v: f64, lo: i64, hi: i64) -> i64 {
    libm::floor(clampd(v, lo as f64, hi as f64) + 0.5) as i64
}

/// BMP280 datasheet §3.11.2 example calibration.
const BMP280_CAL: [i32; 12] = [
    27504, 26435, -1000, 36477, -10685, 3024, 2855, 140, -7, 15500, -14600, 6000,
];
/// BME280 humidity: H1, H2, H3, H4, H5, H6.
const BME280_HUM: [i32; 6] = [75, 362, 0, 313, 50, 30];
/// BMP388 NVM: T1 T2 T3 P1 .. P11.
const BMP388_CAL: [i32; 14] = [
    27575, 19194, -7, -342, -2797, 35, 0, 25349, 30285, -10, -2, 15218, 22, -60,
];
/// Sizes of the above in bytes (negative = signed).
const BMP388_SIZE: [i8; 14] = [2, 2, -1, -2, -2, -1, -1, 2, 2, -1, -1, -2, -1, -1];

fn put_le16(p: &mut [u8], v: i32) {
    p[0] = v as u8;
    p[1] = (v >> 8) as u8;
}

/// The raw value in `[0, top]` whose `f()` is closest to `want` (`f` monotonic, either direction).
fn search(f: impl Fn(i32) -> f64, top: i32, want: f64) -> i32 {
    let (mut lo, mut hi) = (0, top);
    let up = f(hi) > f(lo);
    while hi - lo > 1 {
        let m = lo + (hi - lo) / 2;
        if (f(m) < want) == up {
            lo = m;
        } else {
            hi = m;
        }
    }
    if libm::fabs(f(lo) - want) <= libm::fabs(f(hi) - want) {
        lo
    } else {
        hi
    }
}

/// 0x80000 is the BMP280's "measurement skipped" raw value: compensation refuses it and a driver
/// shows no reading. The search stands its neighbour in for it, and never emits it.
fn bmp280_raw(v: i32) -> i32 {
    if v == 0x80000 { v + 1 } else { v }
}

/// BMP280 compensation for the search ([`bmp280_raw`] for both values).
fn bmp280_comp(c: &Bmp280Calib, adc_t: i32, adc_p: i32) -> TempPressure {
    c.compensate(bmp280_raw(adc_t), bmp280_raw(adc_p))
        .unwrap_or(TempPressure {
            t_c: 0.0,
            p_pa: 0.0,
        })
}

fn bmp388_data(up: i32, ut: i32) -> [u8; 6] {
    [
        up as u8,
        (up >> 8) as u8,
        (up >> 16) as u8,
        ut as u8,
        (ut >> 8) as u8,
        (ut >> 16) as u8,
    ]
}

/// `snprintf` sink: truncates silently, always leaves room for the NUL.
struct Trunc<'a> {
    out: &'a mut [u8],
    len: usize,
}

impl Write for Trunc<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let room = self.out.len().saturating_sub(1).saturating_sub(self.len);
        let n = s.len().min(room);
        self.out[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

fn sht4x_measures(c: u8) -> bool {
    matches!(
        c,
        0xFD | 0xF6 | 0xE0 | 0x39 | 0x32 | 0x2F | 0x24 | 0x1E | 0x15
    )
}

/// One emulated device (`dm_i2cemu_t`).
#[derive(Debug, Clone, PartialEq)]
pub struct Emu {
    /// Which device.
    pub kind: EmuKind,
    /// Its I²C address.
    pub addr: u8,
    /// The values (see [`EMU_VALUE_NAME`]).
    pub v: [f64; EMU_VALUES],
    /// Register pointer (a byte address; INA226: a 16-bit register).
    pub ptr: u8,
    /// AHT20 / `SHT4x`: the last command; PCF8574: the output latch.
    pub cmd: u8,
    /// AHT20: a measurement waits to be read.
    pub fresh: bool,
    /// Byte registers (DS3231, BMP280/BME280, BMP388).
    pub reg: [u8; 256],
    /// 16-bit registers (INA226: by register, MAX17048: at their even address).
    pub w: [u16; 256],
    /// `SHT4x` / AHT20 raw words, computed by `set`.
    pub meas: [u8; 6],
    /// DS3231: RTC time = `now_s + offset_s`.
    pub offset_s: i64,
    /// DS3231: a time was set.
    pub time_set: bool,
    /// Number of reads.
    pub reads: u32,
    /// Number of writes.
    pub writes: u32,
}

impl Emu {
    /// A device of this kind at `addr` (0 or an address it cannot have = the default). Port of
    /// `dm_i2cemu_init()`.
    #[must_use]
    pub fn new(kind: EmuKind, addr: u8) -> Self {
        let mut v = [0.0; EMU_VALUES];
        for (d, s) in v.iter_mut().zip(EMU_VALUE_DEFAULT[kind.index()]) {
            *d = f64::from(s);
        }
        let mut e = Self {
            kind,
            addr: if kind.addr_ok(addr) {
                addr
            } else {
                kind.default_addr()
            },
            v,
            ptr: 0,
            cmd: 0,
            fresh: false,
            reg: [0; 256],
            w: [0; 256],
            meas: [0; 6],
            offset_s: 946_684_800, // DS3231: 2000-01-01 00:00:00 at now_s = 0
            time_set: false,
            reads: 0,
            writes: 0,
        };
        e.reset_regs();
        e
    }

    fn calib280(&self) -> Bmp280Calib {
        let mut n = [0u8; 24];
        n.copy_from_slice(&self.reg[0x88..0xA0]);
        Bmp280Calib::from_nvm(&n)
    }

    fn calib388(&self) -> Bmp3Calib {
        let mut n = [0u8; 21];
        n.copy_from_slice(&self.reg[0x31..0x46]);
        Bmp3Calib::from_nvm(&n)
    }

    /// BME280 datasheet §8.1, double precision: the humidity for the raw `adc_h` at `adc_t`.
    fn bme280_h(&self, adc_t: i32, adc_h: i32) -> f64 {
        let r = &self.reg;
        let s8 = |i: usize| i32::from(r[i] as i8);
        let h1 = f64::from(r[0xA1]);
        let h2 = f64::from((u16::from(r[0xE2]) << 8 | u16::from(r[0xE1])) as i16);
        let h3 = f64::from(r[0xE3]);
        let h4 = f64::from(((s8(0xE4) * 16) | i32::from(r[0xE5] & 0x0F)) as i16);
        let h5 = f64::from(((s8(0xE6) * 16) | i32::from(r[0xE5] >> 4)) as i16);
        let h6 = f64::from(r[0xE7] as i8);
        let c = self.calib280();
        let t_fine = bmp280_comp(&c, adc_t, 0x40000).t_c * 5120.0;
        let mut v = t_fine - 76800.0;
        v = (f64::from(adc_h) - (h4 * 64.0 + h5 / 16384.0 * v))
            * (h2 / 65536.0 * (1.0 + h6 / 67108864.0 * v * (1.0 + h3 / 67108864.0 * v)));
        v *= 1.0 - h1 * v / 524288.0;
        clampd(v, 0.0, 100.0)
    }

    fn ina226_derived(&mut self) {
        let shunt = i64::from(self.w[1] as i16);
        let cur = (shunt * i64::from(self.w[5]) / 2048).clamp(-32768, 32767);
        self.w[4] = cur as i16 as u16;
        let pw = cur.abs() * i64::from(self.w[2]) / 20000;
        self.w[3] = pw.min(0xFFFF) as u16;
    }

    fn recompute(&mut self) {
        let v = self.v;
        match self.kind {
            EmuKind::Ds3231 => {
                let q = lround_clamp(v[0] * 4.0, -128 * 4, 127 * 4 + 3); // 0.25 °C
                self.reg[0x11] = (q >> 2) as i8 as u8;
                self.reg[0x12] = ((q & 3) << 6) as u8;
            }
            EmuKind::Aht20 => {
                let h = lround_clamp(v[1] / 100.0 * 1048576.0, 0, 0xFFFFF);
                let t = lround_clamp((v[0] + 50.0) / 200.0 * 1048576.0, 0, 0xFFFFF);
                self.meas[0] = (h >> 12) as u8;
                self.meas[1] = (h >> 4) as u8;
                self.meas[2] = ((h & 15) << 4 | t >> 16) as u8;
                self.meas[3] = (t >> 8) as u8;
                self.meas[4] = t as u8;
            }
            EmuKind::Sht4x => {
                let t = lround_clamp((v[0] + 45.0) / 175.0 * 65535.0, 0, 65535);
                let h = lround_clamp((v[1] + 6.0) / 125.0 * 65535.0, 0, 65535);
                self.meas[0] = (t >> 8) as u8;
                self.meas[1] = t as u8;
                self.meas[2] = (h >> 8) as u8;
                self.meas[3] = h as u8;
            }
            EmuKind::Bmp280 | EmuKind::Bme280 => {
                let c = self.calib280();
                let adc_t = bmp280_raw(search(|t| bmp280_comp(&c, t, 0x40000).t_c, 0xFFFFF, v[0]));
                let adc_p = bmp280_raw(search(
                    |p| bmp280_comp(&c, adc_t, p).p_pa,
                    0xFFFFF,
                    v[1] * 100.0,
                ));
                self.reg[0xF7] = (adc_p >> 12) as u8;
                self.reg[0xF8] = (adc_p >> 4) as u8;
                self.reg[0xF9] = ((adc_p & 15) << 4) as u8;
                self.reg[0xFA] = (adc_t >> 12) as u8;
                self.reg[0xFB] = (adc_t >> 4) as u8;
                self.reg[0xFC] = ((adc_t & 15) << 4) as u8;
                if self.kind == EmuKind::Bme280 {
                    let adc_h = search(|h| self.bme280_h(adc_t, h), 0xFFFF, v[2]);
                    self.reg[0xFD] = (adc_h >> 8) as u8;
                    self.reg[0xFE] = adc_h as u8;
                }
            }
            EmuKind::Bmp388 => {
                let c = self.calib388();
                let adc_t = search(|t| c.compensate(&bmp388_data(0, t)).t_c, 0xFFFFFF, v[0]);
                let up = search(
                    |p| c.compensate(&bmp388_data(p, adc_t)).p_pa,
                    0xFFFFFF,
                    v[1] * 100.0,
                );
                self.reg[0x04..0x0A].copy_from_slice(&bmp388_data(up, adc_t));
            }
            EmuKind::Ina226 => {
                self.w[1] = lround_clamp(v[1] * v[2] / 2.5e-6, -32768, 32767) as i16 as u16;
                self.w[2] = lround_clamp(v[0] / 1.25e-3, 0, 0x7FFF) as u16;
                self.ina226_derived();
            }
            EmuKind::Max17048 => {
                self.w[0x02] = lround_clamp(v[0] / 78.125e-6, 0, 0xFFFF) as u16;
                self.w[0x04] = lround_clamp(v[1] * 256.0, 0, 0xFFFF) as u16;
                self.w[0x16] = lround_clamp(v[2] / 0.208, -32768, 32767) as i16 as u16;
            }
            EmuKind::Pcf8574 => {}
        }
    }

    fn reset_regs(&mut self) {
        self.reg = [0; 256];
        self.w = [0; 256];
        self.ptr = 0;
        self.fresh = false;
        match self.kind {
            EmuKind::Ds3231 => {
                self.reg[0x0E] = 0x1C; // control after power-up: INTCN, RS2, RS1
                self.reg[0x0F] = 0x88; // status: OSF (time not valid yet), EN32kHz
            }
            EmuKind::Bmp280 | EmuKind::Bme280 => {
                self.reg[0xD0] = if self.kind == EmuKind::Bme280 {
                    0x60
                } else {
                    0x58
                };
                for (i, c) in BMP280_CAL.iter().enumerate() {
                    put_le16(&mut self.reg[0x88 + 2 * i..], *c);
                }
                if self.kind == EmuKind::Bme280 {
                    let h = BME280_HUM;
                    self.reg[0xA1] = h[0] as u8;
                    put_le16(&mut self.reg[0xE1..], h[1]);
                    self.reg[0xE3] = h[2] as u8;
                    self.reg[0xE4] = (h[3] >> 4) as u8;
                    self.reg[0xE5] = ((h[4] & 15) << 4 | (h[3] & 15)) as u8;
                    self.reg[0xE6] = (h[4] >> 4) as u8;
                    self.reg[0xE7] = h[5] as u8;
                }
            }
            EmuKind::Bmp388 => {
                self.reg[0x00] = 0x50;
                self.reg[0x03] = 0x70; // cmd_rdy, drdy_press, drdy_temp
                self.reg[0x10] = 0x01; // EVENT: por_detected
                self.reg[0x1C] = 0x02; // OSR, ODR, CONFIG: reset values
                self.reg[0x1D] = 0x00;
                let mut at = 0x31;
                for (c, sz) in BMP388_CAL.iter().zip(BMP388_SIZE) {
                    let n = usize::from(sz.unsigned_abs());
                    self.reg[at] = *c as u8;
                    if n == 2 {
                        self.reg[at + 1] = (*c >> 8) as u8;
                    }
                    at += n;
                }
            }
            EmuKind::Ina226 => {
                self.w[0x00] = 0x4127;
                self.w[0x06] = 0x0008; // CVRF: a conversion is ready
                self.w[0xFE] = 0x5449; // "TI"
                self.w[0xFF] = 0x2260;
            }
            EmuKind::Max17048 => {
                self.w[0x06] = 0x0000;
                self.w[0x08] = 0x0012;
                self.w[0x0A] = 0x8030;
                self.w[0x0C] = 0x971C;
                self.w[0x14] = 0x00FF;
                self.w[0x18] = 0x9600;
            }
            EmuKind::Pcf8574 => self.cmd = 0xFF, // the latch after power-up: all released (high)
            EmuKind::Aht20 | EmuKind::Sht4x => {}
        }
        self.recompute();
    }

    /// Value `i` (in [`EMU_VALUE_NAME`] order); values out of range are clamped to what the
    /// device can show. Unused slots and NaN are ignored. Port of `dm_i2cemu_set()`.
    pub fn set(&mut self, i: usize, value: f64) {
        if i >= EMU_VALUES || EMU_VALUE_NAME[self.kind.index()][i].is_empty() || value.is_nan() {
            return;
        }
        let [lo, hi] = LIMITS[self.kind.index()][i];
        self.v[i] = clampd(value, lo, hi);
        if self.kind == EmuKind::Pcf8574 {
            self.v[i] = libm::floor(self.v[i]);
        }
        self.recompute();
    }

    /// DS3231: set the time (Unix seconds, UTC) as of `now_s`; clears OSF. Port of
    /// `dm_i2cemu_set_time()`.
    pub fn set_time(&mut self, unix_s: u32, now_s: u64) {
        self.offset_s = i64::from(unix_s) - now_s as i64;
        self.time_set = true;
        self.reg[0x0F] &= !0x80;
    }

    /// DS3231: the time at `now_s` (Unix seconds). Port of `dm_i2cemu_time()`.
    #[must_use]
    pub fn time(&self, now_s: u64) -> u32 {
        (now_s as i64).wrapping_add(self.offset_s) as u32
    }

    fn ds3231_time_regs(&self, now_s: u64) -> [u8; 7] {
        let c = civil_from_unix(self.time(now_s));
        [
            bcd(c.sec),
            bcd(c.min),
            bcd(c.hour), // 24 h mode
            if c.wday == 0 { 7 } else { c.wday as u8 },
            bcd(c.day),
            bcd(c.month) | if c.year >= 2100 { 0x80 } else { 0 },
            bcd(c.year % 100),
        ]
    }

    fn ds3231_rx(&mut self, d: &[u8], now_s: u64) {
        let mut p = d[0] % 0x13;
        let mut t = self.ds3231_time_regs(now_s);
        let mut time_written = false;
        for &b in &d[1..] {
            if p < 7 {
                t[usize::from(p)] = b;
                time_written = true;
            } else if p == 0x0F {
                let r = &mut self.reg[usize::from(p)];
                *r = (*r & b & 0x80) | (b & 0x7F); // OSF can only be cleared
            } else if p != 0x11 && p != 0x12 {
                self.reg[usize::from(p)] = b; // temperature: read-only
            }
            p = (p + 1) % 0x13;
        }
        if time_written {
            let c = Civil {
                year: 2000 + unbcd(t[6]) + if t[5] & 0x80 != 0 { 100 } else { 0 },
                month: unbcd(t[5] & 0x1F),
                day: unbcd(t[4]),
                hour: unbcd(t[2] & 0x3F),
                min: unbcd(t[1]),
                sec: unbcd(t[0]),
                wday: 0,
            };
            self.offset_s = i64::from(unix_from_civil(&c)) - now_s as i64;
            self.time_set = true;
        }
        self.ptr = p;
    }

    /// BMP280 / BME280 / BMP388: a write is a register address and then address / data pairs.
    fn bosch_write(&mut self, r: u8, v: u8) {
        let ri = usize::from(r);
        if self.kind == EmuKind::Bmp388 {
            if r == 0x7E && v == 0xB6 {
                self.reset_regs();
            } else if r == 0x1B {
                // forced mode (01 / 10) measures once and is back in sleep at once
                self.reg[ri] = if v & 0x30 == 0x30 { v } else { v & 0x03 };
                self.reg[0x03] = 0x70;
            } else if (0x15..=0x1F).contains(&r) {
                self.reg[ri] = v;
            }
            return;
        }
        if r == 0xE0 && v == 0xB6 {
            self.reset_regs();
        } else if r == 0xF4 {
            self.reg[ri] = if v & 3 == 3 { v } else { v & 0xFC }; // forced: done at once, back to sleep
        } else if r == 0xF5 || (r == 0xF2 && self.kind == EmuKind::Bme280) {
            self.reg[ri] = v;
        }
    }

    fn word_writable(&self, r: u8) -> bool {
        if self.kind == EmuKind::Ina226 {
            return matches!(r, 0x00 | 0x05 | 0x06 | 0x07);
        }
        matches!(r, 0x06 | 0x0A | 0x0C | 0x14 | 0x18 | 0x1A | 0xFE)
    }

    fn word_write(&mut self, r: u8, v: u16) {
        if !self.word_writable(r) {
            return;
        }
        if (self.kind == EmuKind::Ina226 && r == 0x00 && v & 0x8000 != 0)
            || (self.kind == EmuKind::Max17048 && r == 0xFE && v == 0x5400)
        {
            self.reset_regs(); // INA226 RST bit / MAX17048 power-on reset command
            return;
        }
        if self.kind == EmuKind::Max17048 && r == 0xFE {
            return; // other commands: nothing to keep
        }
        self.w[usize::from(r)] = v;
        if self.kind == EmuKind::Ina226 {
            self.ina226_derived();
        }
    }

    /// The master wrote `d` (a register pointer / command, then data). `now_s` = the Mate's
    /// clock. Port of `dm_i2cemu_rx()`.
    pub fn rx(&mut self, d: &[u8], now_s: u64) {
        if d.is_empty() {
            return;
        }
        self.writes = self.writes.wrapping_add(1);
        match self.kind {
            EmuKind::Ds3231 => self.ds3231_rx(d, now_s),
            EmuKind::Aht20 => {
                self.cmd = d[0];
                self.fresh = d[0] == 0xAC;
            }
            EmuKind::Sht4x => self.cmd = d[0],
            EmuKind::Bmp280 | EmuKind::Bme280 | EmuKind::Bmp388 => {
                self.ptr = d[0];
                let mut i = 0;
                while i + 1 < d.len() {
                    self.bosch_write(d[i], d[i + 1]);
                    i += 2;
                }
            }
            EmuKind::Ina226 | EmuKind::Max17048 => {
                self.ptr = d[0];
                // data words; the MAX17048 moves on to the next register (2 byte addresses), the
                // INA226 stays
                let mut r = d[0];
                let mut i = 1;
                while i + 1 < d.len() {
                    self.word_write(r, u16::from(d[i]) << 8 | u16::from(d[i + 1]));
                    if self.kind == EmuKind::Max17048 {
                        r = r.wrapping_add(2);
                    }
                    i += 2;
                }
            }
            EmuKind::Pcf8574 => self.cmd = d[d.len() - 1],
        }
    }

    /// A read starts: up to `out.len()` bytes of the answer into `out` (state unchanged);
    /// returns their number (the master reading past it gets 0xFF). Port of `dm_i2cemu_tx()`.
    pub fn tx(&self, out: &mut [u8], now_s: u64) -> usize {
        let mut a = [0u8; 40];
        let mut n = 0;
        match self.kind {
            EmuKind::Ds3231 => {
                let t = self.ds3231_time_regs(now_s);
                let mut p = self.ptr;
                while n < a.len() {
                    a[n] = if p < 7 {
                        t[usize::from(p)]
                    } else {
                        self.reg[usize::from(p)]
                    };
                    n += 1;
                    p = (p + 1) % 0x13;
                }
            }
            EmuKind::Aht20 => {
                a[0] = 0x18; // calibrated, not busy
                n = 1;
                if self.fresh {
                    a[1..6].copy_from_slice(&self.meas[..5]);
                    a[6] = crc8_sensirion(&a[..6]);
                    n = 7;
                }
            }
            EmuKind::Sht4x => {
                if sht4x_measures(self.cmd) || self.cmd == 0x89 || self.cmd == 0x8F {
                    const SERIAL: [u8; 4] = [0x0F, 0x5D, 0x3A, 0x19];
                    let s: &[u8] = if sht4x_measures(self.cmd) {
                        &self.meas
                    } else {
                        &SERIAL
                    };
                    for i in 0..2 {
                        a[3 * i] = s[2 * i];
                        a[3 * i + 1] = s[2 * i + 1];
                        a[3 * i + 2] = crc8_sensirion(&a[3 * i..3 * i + 2]);
                    }
                    n = 6;
                }
            }
            EmuKind::Bmp280 | EmuKind::Bme280 | EmuKind::Bmp388 => {
                let mut p = self.ptr;
                while n < a.len() {
                    a[n] = self.reg[usize::from(p)];
                    n += 1;
                    p = p.wrapping_add(1);
                }
            }
            // register pointer, no auto-increment: the same register again
            EmuKind::Ina226 => {
                while n + 1 < a.len() {
                    let w = self.w[usize::from(self.ptr)];
                    a[n] = (w >> 8) as u8;
                    a[n + 1] = w as u8;
                    n += 2;
                }
            }
            // byte addresses (VCELL = 02h-03h), auto-increment
            EmuKind::Max17048 => {
                let mut b = self.ptr;
                while n < a.len() {
                    a[n] = if b & 1 != 0 {
                        self.w[usize::from(b - 1)] as u8
                    } else {
                        (self.w[usize::from(b)] >> 8) as u8
                    };
                    n += 1;
                    b = b.wrapping_add(1);
                }
            }
            EmuKind::Pcf8574 => {
                while n < 8 {
                    a[n] = self.cmd & (self.v[0] as u8);
                    n += 1;
                }
            }
        }
        let n = n.min(out.len());
        out[..n].copy_from_slice(&a[..n]);
        n
    }

    /// Takes back what [`Emu::set`] / [`Emu::set_time`] changed on a copy: `after` is `before` with
    /// the new values. The values, the derived raw words, the time and every register that changed
    /// come over; the bus state (register pointer, command, counters) stays as the master left it.
    /// The firmware computes on a copy (the Bosch ones search raw values for ~1 ms, too long with
    /// the slave's interrupt held off) and merges under the lock. Port of `port_emu_set`'s merge.
    pub fn adopt_values(&mut self, before: &Emu, after: &Emu) {
        self.v = after.v;
        self.meas = after.meas;
        for i in 0..self.reg.len() {
            if after.reg[i] != before.reg[i] {
                self.reg[i] = after.reg[i];
            }
            if after.w[i] != before.w[i] {
                self.w[i] = after.w[i];
            }
        }
        self.offset_s = after.offset_s;
        self.time_set = after.time_set;
    }

    /// The master read `n` bytes of it: the register pointer moves on, a measurement is
    /// consumed. Port of `dm_i2cemu_read_done()`.
    pub fn read_done(&mut self, n: usize) {
        self.reads = self.reads.wrapping_add(1);
        match self.kind {
            EmuKind::Ds3231 => self.ptr = ((usize::from(self.ptr) + n) % 0x13) as u8,
            // read once; then reads are the status again
            EmuKind::Aht20 if n >= 6 => self.fresh = false,
            EmuKind::Bmp280 | EmuKind::Bme280 | EmuKind::Bmp388 | EmuKind::Max17048 => {
                self.ptr = (usize::from(self.ptr) + n) as u8;
            }
            _ => {}
        }
    }

    /// One line, `snprintf`-style into `out` (truncated, NUL-terminated; returns the length
    /// without the NUL): `"BMP280 at 0x77: 22.00 °C  1013.25 hPa"`. Port of `dm_i2cemu_text()`.
    pub fn text(&self, out: &mut [u8]) -> usize {
        if out.is_empty() {
            return 0;
        }
        let v = &self.v;
        let mut w = Trunc { out, len: 0 };
        let _ = write!(w, "{} at 0x{:02X}:", self.kind.name(), self.addr);
        let _ = match self.kind {
            EmuKind::Ds3231 => write!(w, " {:.2} °C", v[0]),
            EmuKind::Aht20 | EmuKind::Sht4x => write!(w, " {:.2} °C  {:.1} %RH", v[0], v[1]),
            EmuKind::Bmp280 | EmuKind::Bmp388 => write!(w, " {:.2} °C  {:.2} hPa", v[0], v[1]),
            EmuKind::Bme280 => write!(w, " {:.2} °C  {:.2} hPa  {:.1} %RH", v[0], v[1], v[2]),
            EmuKind::Ina226 => write!(w, " {:.3} V  {:.4} A  (shunt {:.3} Ω)", v[0], v[1], v[2]),
            EmuKind::Max17048 => write!(w, " {:.3} V  {:.1} %  {:+.1} %/h", v[0], v[1], v[2]),
            EmuKind::Pcf8574 => write!(w, " outputs {:02X}  inputs {:02X}", self.cmd, v[0] as u32),
        };
        let n = w.len;
        out[n] = 0;
        n
    }
}
