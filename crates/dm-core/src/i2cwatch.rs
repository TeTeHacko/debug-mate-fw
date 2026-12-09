//! What the devices on a sniffed I²C bus are saying — port of `dm_i2cwatch.c` (pure logic).
//!
//! Fed with the sniffer's transaction lines (`"0x40 W 02 | R 13 A0"`, `"0x44 W FD"`,
//! `"0x44 R 66 66 93 80 00 A2"`); per address it keeps the last command / register pointer (a
//! measurement is often read in a later transaction), the calibration a master reads at start-up,
//! and decodes the values of the devices it knows:
//!
//! | device | address | decoded |
//! |---|---|---|
//! | `SHT4x` / `SHT3x` | 0x44-0x46 | T + RH after a measurement command (CRC checked) |
//! | AHT20 / DHT20 | 0x38 | T + RH (7 bytes with CRC, or 6 without) |
//! | BMP280 / BME280 | 0x76/77 | T + p once the master read the calibration (0x88) |
//! | BMP388 / BMP390 | 0x76/77 | T + p with the calibration at 0x31 |
//! | INA219 / INA226 | 0x40-4F | bus voltage, shunt voltage (the type from the config register) |
//! | DS3231 | 0x68 | the time |
//! | MAX17048 | 0x36 | cell voltage, state of charge |
//! | anything else | | the last register read and its bytes |
//!
//! Text outputs are written `snprintf`-style into a byte slice (truncated, NUL-terminated; the
//! return value is the length without the NUL).

#![allow(clippy::many_single_char_names)] // the C code's short names (d, t, r, a, …) are kept for comparison

use crate::i2cdev::{
    Bmp3Calib, Bmp280Calib, aht20_decode, crc8_sensirion, hint, max17048_soc, max17048_volts,
    sht3x_decode, sht4x_decode,
};
use crate::target::FixedStr;
use core::fmt::Write;

/// Number of devices the watch tracks (`DM_WATCH_DEVS`).
pub const WATCH_DEVS: usize = 16;

/// What a watched device was recognised as (`dm_watch_kind_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(missing_docs)] // the device names are the documentation
pub enum WatchKind {
    #[default]
    Unknown,
    Sht4x,
    Sht3x,
    Aht20,
    Bmp280,
    Bmp3,
    Ina219,
    Ina226,
    Ds3231,
    Max17048,
}

const WATCH_NAMES: [&str; 10] = [
    "", "SHT4x", "SHT3x", "AHT20", "BMP280", "BMP3xx", "INA219", "INA226", "DS3231", "MAX17048",
];

impl WatchKind {
    /// Display name (`""` for unknown). Port of `dm_watch_name()`.
    #[must_use]
    pub fn name(self) -> &'static str {
        WATCH_NAMES[self as usize]
    }
}

/// `dm_watch_name()` for a raw value: out-of-range (also negative) is `""`, not past the table.
#[must_use]
pub fn watch_name(k: i32) -> &'static str {
    usize::try_from(k)
        .ok()
        .and_then(|i| WATCH_NAMES.get(i))
        .copied()
        .unwrap_or("")
}

/// One watched device (`dm_watch_dev_t`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WatchDev {
    /// 7-bit address.
    pub addr: u8,
    /// What it was recognised as.
    pub kind: WatchKind,
    /// Transactions it acknowledged.
    pub acks: u32,
    /// Transactions it did not.
    pub nacks: u32,
    /// Answers with a failed CRC.
    pub crc_errors: u32,
    /// Time of the last acknowledged transaction.
    pub last_ms: u32,
    /// The last bytes written (a command or a register pointer).
    pub cmd: [u8; 3],
    /// How many of `cmd` are valid.
    pub cmd_n: u8,
    /// BMP280 / BME280 calibration seen.
    pub c2: Bmp280Calib,
    /// BMP388 / BMP390 calibration seen.
    pub c3: Bmp3Calib,
    /// A calibration was read (`c2` or `c3`, as the kind says).
    pub has_cal: bool,
    /// INA: last bus voltage in V.
    pub bus_v: f64,
    /// INA: last shunt voltage in mV.
    pub shunt_mv: f64,
    /// INA: `bus_v` is valid.
    pub has_bus: bool,
    /// INA: `shunt_mv` is valid.
    pub has_shunt: bool,
    /// The decoded value, ready to show.
    pub value: FixedStr<47>,
    /// Start of the rate window.
    pub win_ms: u32,
    /// Transactions in the current window.
    pub win_n: u32,
    /// Transactions per second of the last full window.
    pub per_s: u32,
}

impl WatchDev {
    fn new(addr: u8) -> Self {
        // C: memset to zero (the calibrations are only used once `has_cal` is set)
        Self {
            addr,
            kind: WatchKind::Unknown,
            acks: 0,
            nacks: 0,
            crc_errors: 0,
            last_ms: 0,
            cmd: [0; 3],
            cmd_n: 0,
            c2: Bmp280Calib {
                t1: 0,
                p1: 0,
                t2: 0,
                t3: 0,
                p2: 0,
                p3: 0,
                p4: 0,
                p5: 0,
                p6: 0,
                p7: 0,
                p8: 0,
                p9: 0,
            },
            c3: Bmp3Calib {
                t1: 0.0,
                t2: 0.0,
                t3: 0.0,
                p1: 0.0,
                p2: 0.0,
                p3: 0.0,
                p4: 0.0,
                p5: 0.0,
                p6: 0.0,
                p7: 0.0,
                p8: 0.0,
                p9: 0.0,
                p10: 0.0,
                p11: 0.0,
            },
            has_cal: false,
            bus_v: 0.0,
            shunt_mv: 0.0,
            has_bus: false,
            has_shunt: false,
            value: FixedStr::new(),
            win_ms: 0,
            win_n: 0,
            per_s: 0,
        }
    }
}

/// The set of watched devices (`dm_i2cwatch_t`), sorted by address.
#[derive(Debug, Clone, PartialEq)]
pub struct Watch {
    /// The devices; only `dev[..n]` are in use.
    pub dev: [WatchDev; WATCH_DEVS],
    /// How many devices are known.
    pub n: usize,
    /// MAX17048: the cell-voltage half of the value (the two halves arrive in separate reads).
    /// A function-local `static` in C, shared by all watches; here per watch.
    max_v: FixedStr<15>,
    /// MAX17048: the state-of-charge half.
    max_soc: FixedStr<15>,
}

impl Default for Watch {
    fn default() -> Self {
        Self::new()
    }
}

fn hexv(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'A'..=b'F' => Some(c - b'A' + 10),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

/// A parsed sniffer line: `"0x40 W 02 | R 13 A0"` → address, written bytes, read bytes, address
/// NACK. Only the first write and the first read segment count (a register read is
/// `"W reg | R data"`).
#[derive(Default)]
struct Txn {
    addr: u8,
    nack: bool,
    w: [u8; 8],
    r: [u8; 32],
    wn: usize,
    rn: usize,
    has_w: bool,
    has_r: bool,
}

fn parse(line: &str) -> Option<Txn> {
    let s = line.as_bytes();
    // reads past the end give 0, like the C string's NUL
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let mut t = Txn::default();
    if at(0) != b'0' || at(1) != b'x' {
        return None;
    }
    let (hi, lo) = (hexv(at(2))?, hexv(at(3))?);
    t.addr = (hi << 4 | lo) & 0x7F;
    let mut p = 4;
    let mut seg = -1; // 0 = W, 1 = R
    while at(p) != 0 {
        while at(p) == b' ' || at(p) == b'|' {
            p += 1;
        }
        if at(p) == 0 {
            break;
        }
        if (at(p) == b'W' || at(p) == b'R') && (at(p + 1) == b' ' || at(p + 1) == 0) {
            seg = i32::from(at(p) == b'R');
            if seg == 1 && t.has_r {
                break; // a second read: ignore
            }
            if seg == 1 {
                t.has_r = true;
            } else if !t.has_w {
                t.has_w = true;
            } else {
                seg = -1;
            }
            p += 1;
            continue;
        }
        if s[p..].starts_with(b"NACK") {
            if t.wn == 0 && t.rn == 0 {
                t.nack = true;
            }
            p += 4;
            continue;
        }
        if let (Some(h), Some(l)) = (hexv(at(p)), hexv(at(p + 1))) {
            let v = h << 4 | l;
            if seg == 0 && t.wn < t.w.len() {
                t.w[t.wn] = v;
                t.wn += 1;
            } else if seg == 1 && t.rn < t.r.len() {
                t.r[t.rn] = v;
                t.rn += 1;
            }
            p += 2;
            if at(p) == b'!' {
                p += 1;
            }
            continue;
        }
        while at(p) != 0 && at(p) != b' ' {
            p += 1; // "..." etc.
        }
    }
    Some(t)
}

fn be16(b: &[u8]) -> u16 {
    u16::from(b[0]) << 8 | u16::from(b[1])
}

/// `snprintf` sink over a byte slice: truncates silently, always leaves room for the NUL.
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

fn ina_text(d: &mut WatchDev) {
    let mut v = FixedStr::<47>::new();
    if d.has_bus {
        let _ = write!(v, "{:.3} V", d.bus_v);
    }
    if d.has_bus && d.has_shunt {
        let _ = write!(v, "  ");
    }
    if d.has_shunt {
        let _ = write!(v, "{:.3} mV", d.shunt_mv);
    }
    d.value = v;
}

/// Port of the static `decode()`: updates the device from one transaction.
#[allow(clippy::too_many_lines)] // one switch over the device kinds, as in C
fn decode(d: &mut WatchDev, t: &Txn, max_v: &mut FixedStr<15>, max_soc: &mut FixedStr<15>) {
    let a = d.addr;
    let r = &t.r;
    let reg = if t.wn > 0 {
        t.w[0]
    } else if d.cmd_n > 0 {
        d.cmd[0]
    } else {
        0xFF
    };
    // the device's kind from what it says
    if (0x44..=0x46).contains(&a) && d.kind == WatchKind::Unknown {
        d.kind = WatchKind::Sht4x;
    } else if a == 0x38 {
        d.kind = WatchKind::Aht20;
    } else if a == 0x68 {
        d.kind = WatchKind::Ds3231;
    } else if a == 0x36 {
        d.kind = WatchKind::Max17048;
    }
    if (a == 0x76 || a == 0x77) && t.has_r && t.rn == 1 {
        if reg == 0xD0 && (r[0] == 0x58 || r[0] == 0x60) {
            d.kind = WatchKind::Bmp280;
        } else if reg == 0x00 && (r[0] == 0x50 || r[0] == 0x60) {
            d.kind = WatchKind::Bmp3;
        }
    }
    if (0x40..=0x4F).contains(&a) && t.rn == 2 {
        let v = be16(r);
        if (reg == 0x00 && v == 0x4127) || (reg == 0xFE && v == 0x5449) {
            d.kind = WatchKind::Ina226;
        } else if reg == 0x00 && v == 0x399F && d.kind == WatchKind::Unknown {
            d.kind = WatchKind::Ina219;
        }
    }
    if !t.has_r || t.rn == 0 {
        return;
    }
    let mut val = FixedStr::<47>::new();
    match d.kind {
        WatchKind::Sht4x | WatchKind::Sht3x => {
            if t.rn == 6 && d.cmd_n > 0 {
                let sht3 = d.cmd_n >= 2 && (d.cmd[0] == 0x24 || d.cmd[0] == 0x2C);
                let sht4 = d.cmd[0] == 0xFD || d.cmd[0] == 0xF6 || d.cmd[0] == 0xE0;
                if sht3 {
                    d.kind = WatchKind::Sht3x;
                }
                let six: &[u8; 6] = r[..6].try_into().unwrap_or(&[0; 6]);
                let dec = if sht3 { sht3x_decode(six) } else { None }
                    .or_else(|| if sht4 { sht4x_decode(six) } else { None });
                if let Some(v) = dec {
                    let _ = write!(val, "{:.1} °C  {:.0} %", v.t_c, v.rh);
                    d.value = val;
                } else if sht3 || sht4 {
                    d.crc_errors += 1;
                }
            }
        }
        WatchKind::Aht20 => {
            if t.rn >= 6 && r[0] & 0x80 == 0 {
                let mut b = [0u8; 7];
                b[..6].copy_from_slice(&r[..6]);
                // 6 bytes: a read without the CRC
                b[6] = if t.rn >= 7 {
                    r[6]
                } else {
                    crc8_sensirion(&r[..6])
                };
                if let Some(v) = aht20_decode(&b) {
                    let _ = write!(val, "{:.1} °C  {:.0} %", v.t_c, v.rh);
                    d.value = val;
                } else {
                    d.crc_errors += 1;
                }
            }
        }
        WatchKind::Bmp280 => {
            if reg == 0x88 && t.rn >= 24 {
                d.c2 = Bmp280Calib::from_nvm(r[..24].try_into().unwrap_or(&[0; 24]));
                d.has_cal = true;
            } else if reg == 0xF7 && t.rn >= 6 {
                let dec = if d.has_cal {
                    d.c2.decode(r[..6].try_into().unwrap_or(&[0; 6]))
                } else {
                    None
                };
                if let Some(v) = dec {
                    let _ = write!(val, "{:.1} °C  {:.1} hPa", v.t_c, v.p_pa / 100.0);
                } else {
                    let _ = write!(val, "data (no cal. seen)");
                }
                d.value = val;
            }
        }
        WatchKind::Bmp3 => {
            if reg == 0x31 && t.rn >= 21 {
                d.c3 = Bmp3Calib::from_nvm(r[..21].try_into().unwrap_or(&[0; 21]));
                d.has_cal = true;
            } else if reg == 0x04 && t.rn >= 6 {
                if d.has_cal {
                    let v = d.c3.compensate(r[..6].try_into().unwrap_or(&[0; 6]));
                    let _ = write!(val, "{:.1} °C  {:.1} hPa", v.t_c, v.p_pa / 100.0);
                } else {
                    let _ = write!(val, "data (no cal. seen)");
                }
                d.value = val;
            }
        }
        WatchKind::Ina219 | WatchKind::Ina226 => {
            if t.rn == 2 && (reg == 0x01 || reg == 0x02) {
                let raw = be16(r);
                let i226 = d.kind == WatchKind::Ina226;
                if reg == 0x02 {
                    d.bus_v = if i226 {
                        f64::from(raw) * 1.25e-3
                    } else {
                        f64::from(raw >> 3) * 4e-3
                    };
                    d.has_bus = true;
                } else {
                    d.shunt_mv = f64::from(raw as i16) * if i226 { 2.5e-3 } else { 10e-3 };
                    d.has_shunt = true;
                }
                ina_text(d);
            } else if d.value.is_empty() {
                let _ = write!(
                    val,
                    "reg {reg:02X} = {:02X} {:02X}",
                    r[0],
                    if t.rn > 1 { r[1] } else { 0 }
                );
                d.value = val;
            }
        }
        WatchKind::Ds3231 => {
            if reg == 0x00 && t.rn >= 7 {
                let _ = write!(
                    val,
                    "20{:02X}-{:02X}-{:02X} {:02X}:{:02X}:{:02X}",
                    r[6],
                    r[5] & 0x1F,
                    r[4],
                    r[2] & 0x3F,
                    r[1],
                    r[0]
                );
                d.value = val;
            }
        }
        WatchKind::Max17048 => {
            if t.rn == 2 && (reg == 0x02 || reg == 0x04) {
                if reg == 0x02 {
                    *max_v = FixedStr::new();
                    let _ = write!(max_v, "{:.3} V", max17048_volts(be16(r)));
                } else {
                    *max_soc = FixedStr::new();
                    let _ = write!(max_soc, "{:.0} %", max17048_soc(be16(r)));
                }
                let _ = write!(
                    val,
                    "{}{}{}",
                    max_v.as_str(),
                    if !max_v.is_empty() && !max_soc.is_empty() {
                        "  "
                    } else {
                        ""
                    },
                    max_soc.as_str()
                );
                d.value = val;
            }
        }
        WatchKind::Unknown => {
            if t.wn > 0 {
                let _ = write!(val, "reg {reg:02X}:");
                for b in r.iter().take(t.rn.min(6)) {
                    let _ = write!(val, " {b:02X}");
                }
                d.value = val;
            }
        }
    }
}

impl Watch {
    /// An empty watch. Port of `dm_i2cwatch_init()`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            dev: [WatchDev::new(0); WATCH_DEVS],
            n: 0,
            max_v: FixedStr::new(),
            max_soc: FixedStr::new(),
        }
    }

    /// The known devices, sorted by address.
    #[must_use]
    pub fn devices(&self) -> &[WatchDev] {
        &self.dev[..self.n]
    }

    /// Index of the device at `addr`, created (sorted by address) when `create` and there is room.
    fn dev_of(&mut self, addr: u8, create: bool) -> Option<usize> {
        if let Some(i) = self.devices().iter().position(|d| d.addr == addr) {
            return Some(i);
        }
        if !create || self.n >= WATCH_DEVS {
            return None;
        }
        // keep them sorted by address
        let mut i = self.n;
        self.n += 1;
        while i > 0 && self.dev[i - 1].addr > addr {
            self.dev[i] = self.dev[i - 1];
            i -= 1;
        }
        self.dev[i] = WatchDev::new(addr);
        Some(i)
    }

    /// Feeds one sniffer transaction line. Port of `dm_i2cwatch_feed()`.
    pub fn feed(&mut self, line: &str, now_ms: u32) {
        let Some(t) = parse(line) else { return };
        let Some(i) = self.dev_of(t.addr, !t.nack && (t.rn > 0 || t.wn > 0 || t.has_w)) else {
            return;
        };
        let Self {
            dev,
            max_v,
            max_soc,
            ..
        } = self;
        let d = &mut dev[i];
        if t.nack {
            d.nacks += 1;
            return;
        }
        d.acks += 1;
        d.last_ms = now_ms;
        if now_ms.wrapping_sub(d.win_ms) >= 1000 {
            d.per_s = d.win_n;
            d.win_n = 0;
            d.win_ms = now_ms;
        }
        d.win_n += 1;
        if t.wn > 0 && !t.has_r {
            // a command / pointer for a later read
            let n = t.wn.min(d.cmd.len());
            d.cmd_n = n as u8;
            d.cmd[..n].copy_from_slice(&t.w[..n]);
        }
        decode(d, &t, max_v, max_soc);
        if t.wn > 0 && t.has_r {
            d.cmd_n = 1;
            d.cmd[0] = t.w[0];
        }
    }

    /// One line per device that answered: `"0x44 SHT4x  23.4 °C 45 %"`. Port of
    /// `dm_i2cwatch_text()`.
    pub fn text(&self, out: &mut [u8]) -> usize {
        let cap = out.len();
        if cap == 0 {
            return 0;
        }
        out[0] = 0;
        let mut n = 0;
        for d in self.devices() {
            if n + 1 >= cap {
                break;
            }
            if d.acks < 2 {
                continue; // a glitch answers once
            }
            let name = if d.kind == WatchKind::Unknown {
                hint(d.addr)
            } else {
                d.kind.name()
            };
            let mut w = Trunc {
                out: &mut out[n..],
                len: 0,
            };
            let _ = writeln!(
                w,
                "0x{:02X} {}{}{}{}",
                d.addr,
                if name.is_empty() { "?" } else { name },
                if d.value.is_empty() { "" } else { "  " },
                d.value.as_str(),
                if d.crc_errors > 0 { "  CRC!" } else { "" }
            );
            let k = w.len;
            n += k;
            out[n] = 0;
        }
        n
    }
}

#[allow(clippy::match_same_arms)] // a table by device kind: identical names are kept per kind
fn reg_name(k: WatchKind, r: u8) -> Option<&'static str> {
    use WatchKind as K;
    Some(match (k, r) {
        (K::Ina219 | K::Ina226, 0x00) => "config",
        (K::Ina219 | K::Ina226, 0x01) => "shunt",
        (K::Ina219 | K::Ina226, 0x02) => "bus",
        (K::Ina219 | K::Ina226, 0x03) => "power",
        (K::Ina219 | K::Ina226, 0x04) => "current",
        (K::Ina219 | K::Ina226, 0x05) => "calibration",
        (K::Ina219 | K::Ina226, 0x06) => "mask/enable",
        (K::Ina219 | K::Ina226, 0x07) => "alert limit",
        (K::Ina219 | K::Ina226, 0xFE) => "manufacturer id",
        (K::Ina219 | K::Ina226, 0xFF) => "die id",
        (K::Bmp280, 0xD0) => "chip id",
        (K::Bmp280, 0x88) => "calibration",
        (K::Bmp280, 0xE0) => "reset",
        (K::Bmp280, 0xF3) => "status",
        (K::Bmp280, 0xF4) => "ctrl_meas",
        (K::Bmp280, 0xF5) => "config",
        (K::Bmp280, 0xF7) => "data",
        (K::Bmp280, 0xE1) => "humidity calibration",
        (K::Bmp280, 0xF2) => "ctrl_hum",
        (K::Bmp3, 0x00) => "chip id",
        (K::Bmp3, 0x03) => "status",
        (K::Bmp3, 0x04) => "data",
        (K::Bmp3, 0x1B) => "pwr_ctrl",
        (K::Bmp3, 0x1C) => "osr",
        (K::Bmp3, 0x1D) => "odr",
        (K::Bmp3, 0x1F) => "config",
        (K::Bmp3, 0x31) => "calibration",
        (K::Bmp3, 0x7E) => "command",
        (K::Ds3231, 0x00) => "time",
        (K::Ds3231, 0x07) => "alarm 1",
        (K::Ds3231, 0x0B) => "alarm 2",
        (K::Ds3231, 0x0E) => "control",
        (K::Ds3231, 0x0F) => "status",
        (K::Ds3231, 0x10) => "aging",
        (K::Ds3231, 0x11) => "temperature",
        (K::Max17048, 0x02) => "VCELL",
        (K::Max17048, 0x04) => "SOC",
        (K::Max17048, 0x06) => "MODE",
        (K::Max17048, 0x08) => "VERSION",
        (K::Max17048, 0x0C) => "CONFIG",
        (K::Max17048, 0x1A) => "STATUS",
        (K::Max17048, 0xFE) => "CMD",
        _ => return None,
    })
}

fn sht_cmd(w: &[u8]) -> Option<&'static str> {
    if w.len() == 1 {
        return match w[0] {
            0xFD => Some("measure T+RH (high precision)"),
            0xF6 => Some("measure T+RH (medium)"),
            0xE0 => Some("measure T+RH (low precision)"),
            0x89 => Some("read the serial number"),
            0x94 => Some("soft reset"),
            _ => None,
        };
    }
    if w.len() >= 2 {
        return match be16(w) {
            0x2400 | 0x2C06 => Some("measure T+RH (high repeatability)"),
            0x240B | 0x2C0D => Some("measure T+RH (medium)"),
            0x2416 | 0x2C10 => Some("measure T+RH (low)"),
            0xF32D => Some("read the status"),
            0x30A2 => Some("soft reset"),
            _ => None,
        };
    }
    None
}

impl Watch {
    /// What one sniffed transaction means, for a person: `"BMP280: chip id → BMP280"`,
    /// `"INA226: bus → 5.000 V"`, `"SHT4x: measure T+RH (high precision)"`, `"nobody at 0x08"`.
    /// Uses what the watch knows about the device (feed the line first). Writes nothing (returns
    /// 0, `out` starts with a NUL) when there is nothing to add. Port of `dm_i2cwatch_explain()`.
    #[allow(clippy::too_many_lines)] // one decision list, as in C
    pub fn explain(&self, line: &str, out: &mut [u8]) -> usize {
        if out.is_empty() {
            return 0;
        }
        out[0] = 0;
        let Some(t) = parse(line) else { return 0 };
        if t.nack {
            let h = hint(t.addr);
            let mut w = Trunc { out, len: 0 };
            let _ = write!(
                w,
                "nobody at 0x{:02X}{}{}{}",
                t.addr,
                if h.is_empty() { "" } else { " (" },
                h,
                if h.is_empty() { "" } else { "?)" }
            );
            let n = w.len;
            out[n] = 0;
            return n;
        }
        let d = self.devices().iter().rev().find(|d| d.addr == t.addr);
        // C keeps the last match, addresses are unique anyway
        let k = d.map_or(WatchKind::Unknown, |d| d.kind);
        let name = if k == WatchKind::Unknown {
            hint(t.addr)
        } else {
            k.name()
        };
        let dval = d.map(|d| d.value.as_str()).filter(|v| !v.is_empty());
        let mut what = FixedStr::<95>::new();
        let sht = k == WatchKind::Sht4x || k == WatchKind::Sht3x;
        if t.wn == 0 && t.rn == 1 && !t.has_w && k != WatchKind::Aht20 {
            let _ = write!(what, "present");
        } else if sht && t.wn > 0 && !t.has_r {
            let _ = write!(what, "{}", sht_cmd(&t.w[..t.wn]).unwrap_or("command"));
        } else if sht && t.rn == 6 {
            let _ = write!(what, "→ {}", dval.unwrap_or("6 bytes"));
        } else if k == WatchKind::Aht20 {
            if t.wn > 0 && t.w[0] == 0xAC {
                let _ = write!(what, "start a measurement");
            } else if t.wn > 0 && t.w[0] == 0xBE {
                let _ = write!(what, "initialize");
            } else if t.wn > 0 && t.w[0] == 0xBA {
                let _ = write!(what, "soft reset");
            } else if t.wn > 0 && t.w[0] == 0x71 {
                let _ = write!(what, "ask the status");
            } else if t.rn == 1 {
                let _ = write!(
                    what,
                    "status {:02X} ({}{})",
                    t.r[0],
                    if t.r[0] & 0x80 != 0 { "busy" } else { "idle" },
                    if t.r[0] & 0x08 != 0 {
                        ", calibrated"
                    } else {
                        ", NOT calibrated"
                    }
                );
            } else if t.rn >= 6 {
                let _ = write!(what, "→ {}", dval.unwrap_or("data"));
            }
        } else if t.wn > 0 {
            let reg = t.w[0];
            let mut rs = FixedStr::<23>::new();
            match reg_name(k, reg) {
                Some(rn) => {
                    let _ = write!(rs, "{rn}");
                }
                None => {
                    let _ = write!(rs, "reg {reg:02X}");
                }
            }
            let rs = rs.as_str();
            if !t.has_r && t.wn == 1 {
                let _ = write!(what, "point at {rs}");
            } else if !t.has_r && k == WatchKind::Bmp280 && reg == 0xF4 && t.wn == 2 {
                const MODE: [&str; 4] = ["sleep", "forced", "forced", "normal"];
                const OS: [u8; 8] = [0, 1, 2, 4, 8, 16, 16, 16];
                let v = t.w[1];
                let _ = write!(
                    what,
                    "start: {}, T x{}, p x{}",
                    MODE[usize::from(v & 3)],
                    OS[usize::from(v >> 5)],
                    OS[usize::from((v >> 2) & 7)]
                );
            } else if !t.has_r {
                let _ = write!(
                    what,
                    "{rs} ← {:02X}{}",
                    t.w[1],
                    if t.wn > 2 { " …" } else { "" }
                );
            } else if t.rn > 0 {
                let v = if t.rn >= 2 {
                    be16(&t.r)
                } else {
                    u16::from(t.r[0])
                };
                if (k == WatchKind::Ina226 || k == WatchKind::Ina219)
                    && (reg == 0x01 || reg == 0x02)
                    && t.rn == 2
                {
                    let i226 = k == WatchKind::Ina226;
                    if reg == 0x02 {
                        let volts = if i226 {
                            f64::from(v) * 1.25e-3
                        } else {
                            f64::from(v >> 3) * 4e-3
                        };
                        let _ = write!(what, "bus → {volts:.3} V");
                    } else {
                        let mv = f64::from(v as i16) * if i226 { 2.5e-3 } else { 10e-3 };
                        let _ = write!(what, "shunt → {mv:.4} mV");
                    }
                } else if (k == WatchKind::Bmp280 && reg == 0xD0)
                    || (k == WatchKind::Bmp3 && reg == 0x00)
                {
                    let id = match t.r[0] {
                        0x58 => "BMP280",
                        0x60 if k == WatchKind::Bmp3 => "BMP390",
                        0x60 => "BME280",
                        0x50 => "BMP388",
                        _ => "?",
                    };
                    let _ = write!(what, "chip id → {id}");
                } else if (k == WatchKind::Bmp280 && reg == 0xF7)
                    || (k == WatchKind::Bmp3 && reg == 0x04)
                    || (k == WatchKind::Ds3231 && reg == 0x00)
                    || (k == WatchKind::Max17048 && (reg == 0x02 || reg == 0x04))
                {
                    let _ = write!(what, "{rs} → {}", dval.unwrap_or("…"));
                } else if t.rn > 4 {
                    let _ = write!(what, "{rs} ({} bytes)", t.rn);
                } else if t.rn >= 2 {
                    let _ = write!(what, "{rs} → {v:04X}{}", if t.rn > 2 { " …" } else { "" });
                } else {
                    let _ = write!(what, "{rs} → {:02X}", t.r[0]);
                }
            }
        } else if t.rn > 0 {
            let _ = write!(
                what,
                "read {} byte{}",
                t.rn,
                if t.rn == 1 { "" } else { "s" }
            );
        }
        if what.is_empty() {
            return 0;
        }
        let mut w = Trunc { out, len: 0 };
        let _ = write!(
            w,
            "{}{}{}",
            name,
            if name.is_empty() { "" } else { ": " },
            what.as_str()
        );
        let n = w.len;
        out[n] = 0;
        n
    }
}
