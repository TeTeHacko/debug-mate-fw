//! Pin state of a XIAO nRF52840 read over SWD — port of `dm_nrfpins.c` (pure logic).
//!
//! The firmware reads the 32-bit registers listed in [`ADDR`] (GPIO P0/P1 OUT/IN/DIR, `PIN_CNF` of
//! the D-pins, ENABLE and PSEL of the serial peripherals, PWM, SAADC channels and GPIOTE), all
//! reads while the core keeps running, and [`decode`] turns the values into what each XIAO pin
//! D0..D10 does: which peripheral owns it, direction, pull and level.

use core::fmt::{self, Write};

/// XIAO D0..D10.
pub const PINS: usize = 11;

/// XIAO nRF52840 D0..D10 → absolute nRF52840 pins (Seeed variant: D0 P0.02 … D5 P0.05 SCL,
/// D6 P1.11 TX … D10 P1.15 MOSI).
const DPIN: [u8; PINS] = [2, 3, 28, 29, 4, 5, 43, 44, 45, 46, 47];

// nRF52840 product specification: register addresses.
const P0: u32 = 0x5000_0000;
const P1: u32 = 0x5000_0300;
const GPIO_OUT: u32 = 0x504;
const GPIO_IN: u32 = 0x510;
const GPIO_DIR: u32 = 0x514;
const GPIO_CNF: u32 = 0x700;
const ENABLE: u32 = 0x500;
/// First PSEL of the serial peripherals (4 consecutive registers).
const PSEL0: u32 = 0x508;

/// Serial peripheral bases; ENABLE + 4 PSEL registers at 0x508..0x514, the meaning of the PSELs
/// depends on the ENABLE value (the instances share their address space). `(base, instance)`.
const SERIAL: [(u32, u8); 6] = [
    (0x4000_2000, b'0'), // UART(E)0
    (0x4002_8000, b'1'), // UARTE1
    (0x4000_3000, b'0'), // SPI(M/S)0 / TWI(M/S)0
    (0x4000_4000, b'1'), // SPI(M/S)1 / TWI(M/S)1
    (0x4002_3000, b'2'), // SPI(M/S)2
    (0x4002_F000, b'3'), // SPIM3
];
const N_SERIAL: usize = SERIAL.len();
const PWM_BASE: [u32; 4] = [0x4001_C000, 0x4002_1000, 0x4002_2000, 0x4002_D000];
const N_PWM: usize = PWM_BASE.len();
const PWM_PSEL: u32 = 0x560;
const SAADC: u32 = 0x4000_7000;
/// First `PSELP` (+ 16 per channel).
const SAADC_PSELP: u32 = 0x510;
const GPIOTE_CONFIG: u32 = 0x4000_6510;

// Layout of the value array (indices into `ADDR`).
const R_P0_OUT: usize = 0;
const R_P0_IN: usize = 1;
const R_P0_DIR: usize = 2;
const R_P1_OUT: usize = 3;
const R_P1_IN: usize = 4;
const R_P1_DIR: usize = 5;
const R_CNF: usize = 6; // PINS registers
const R_SERIAL: usize = R_CNF + PINS; // N_SERIAL × (ENABLE, PSEL0..3)
const R_PWM: usize = R_SERIAL + 5 * N_SERIAL; // N_PWM × (ENABLE, OUT0..3)
const R_SAADC: usize = R_PWM + 5 * N_PWM; // ENABLE, PSELP 0..7
const R_GPIOTE: usize = R_SAADC + 9; // CONFIG 0..7
/// Number of registers in [`ADDR`].
pub const COUNT: usize = R_GPIOTE + 8;

#[allow(clippy::many_single_char_names)]
const fn build_addr() -> [u32; COUNT] {
    let mut a = [0u32; COUNT];
    a[R_P0_OUT] = P0 + GPIO_OUT;
    a[R_P0_IN] = P0 + GPIO_IN;
    a[R_P0_DIR] = P0 + GPIO_DIR;
    a[R_P1_OUT] = P1 + GPIO_OUT;
    a[R_P1_IN] = P1 + GPIO_IN;
    a[R_P1_DIR] = P1 + GPIO_DIR;
    let mut d = 0;
    while d < PINS {
        let abs = DPIN[d] as u32;
        let base = if abs >= 32 { P1 } else { P0 };
        a[R_CNF + d] = base + GPIO_CNF + 4 * (abs & 31);
        d += 1;
    }
    let mut i = 0;
    while i < N_SERIAL {
        let b = SERIAL[i].0;
        a[R_SERIAL + 5 * i] = b + ENABLE;
        let mut k = 0;
        while k < 4 {
            a[R_SERIAL + 5 * i + 1 + k] = b + PSEL0 + 4 * k as u32;
            k += 1;
        }
        i += 1;
    }
    i = 0;
    while i < N_PWM {
        let b = PWM_BASE[i];
        a[R_PWM + 5 * i] = b + ENABLE;
        let mut k = 0;
        while k < 4 {
            a[R_PWM + 5 * i + 1 + k] = b + PWM_PSEL + 4 * k as u32;
            k += 1;
        }
        i += 1;
    }
    a[R_SAADC] = SAADC + ENABLE;
    i = 0;
    while i < 8 {
        a[R_SAADC + 1 + i] = SAADC + SAADC_PSELP + 0x10 * i as u32;
        a[R_GPIOTE + i] = GPIOTE_CONFIG + 4 * i as u32;
        i += 1;
    }
    a
}

/// Port of `dm_nrfpins_addr[]`: the addresses to read; `vals[i]` passed to [`decode`] is the value
/// read from `ADDR[i]`.
pub const ADDR: [u32; COUNT] = build_addr();

/// A PSEL register: connected (CONNECT bit 31 clear) to the absolute pin.
fn psel_is(v: u32, abs_pin: u8) -> bool {
    v & 0x8000_0000 == 0 && (v & 0x3F) == u32::from(abs_pin)
}

/// Analog input n (1..=8 in PSELP = AIN0..7) → absolute pin.
const AIN_PIN: [u8; 8] = [2, 3, 4, 5, 28, 29, 30, 31];
const PWM_ROLE: [&str; 4] = ["out0", "out1", "out2", "out3"];
const AIN_ROLE: [&str; 8] = [
    "AIN0", "AIN1", "AIN2", "AIN3", "AIN4", "AIN5", "AIN6", "AIN7",
];

/// Pull configuration of a pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Pull {
    /// Pull-down (C: -1).
    Down,
    /// No pull (C: 0).
    #[default]
    None,
    /// Pull-up (C: 1).
    Up,
}

/// What one XIAO pin does (`dm_nrf_pin_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Pin {
    /// XIAO pin number: 4 = "D4".
    pub d: u8,
    /// nRF port, 0 / 1.
    pub port: u8,
    /// Pin within the port, 0..31.
    pub pin: u8,
    /// Owner: "TWIM", "UARTE", "SPIM", "PWM", "SAADC", "GPIOTE", "GPIO", ...
    pub func: &'static str,
    /// Instance digit of the owner (ASCII), `None` for SAADC / GPIOTE / GPIO.
    pub func_inst: Option<u8>,
    /// Role: "SDA", "TX", "SCK", "out2", "AIN2", "in", "out", "off".
    pub role: &'static str,
    /// Drives the pin (GPIO DIR or a peripheral output).
    pub output: bool,
    /// Pull configuration.
    pub pull: Pull,
    /// `Some(level)`, `None` = not readable (input buffer disconnected and not an output, analog).
    pub level: Option<bool>,
}

impl fmt::Display for Pin {
    /// The text line without the newline: `"D4 P0.04 TWIM0 SDA in up 1"`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "D{} P{}.{:02} {}",
            self.d, self.port, self.pin, self.func
        )?;
        if let Some(i) = self.func_inst {
            f.write_char(char::from(i))?;
        }
        write!(
            f,
            " {} {} {} {}",
            self.role,
            if self.output { "out" } else { "in" },
            match self.pull {
                Pull::Up => "up",
                Pull::Down => "down",
                Pull::None => "-",
            },
            match self.level {
                None => '-',
                Some(true) => '1',
                Some(false) => '0',
            }
        )
    }
}

/// Which serial peripheral owns the pin (ENABLE selects the meaning of the PSELs).
fn serial_owner(v: &[u32; COUNT], pin: u8, p: &mut Pin) -> bool {
    for (i, &(base, inst)) in SERIAL.iter().enumerate() {
        let r = &v[R_SERIAL + 5 * i..R_SERIAL + 5 * i + 5];
        let en = r[0];
        let mut fname = None;
        let mut roles: [Option<&'static str>; 4] = [None; 4];
        let mut outs = [false; 4];
        let uart = base == 0x4000_2000 || base == 0x4002_8000;
        if uart && (en == 4 || en == 8) {
            fname = Some(if en == 8 { "UARTE" } else { "UART" });
            roles = [Some("RTS"), Some("TX"), Some("CTS"), Some("RX")];
            outs[0] = true;
            outs[1] = true;
        } else if !uart && (en == 5 || en == 6 || en == 9) {
            fname = Some(match en {
                6 => "TWIM",
                5 => "TWI",
                _ => "TWIS",
            });
            roles[0] = Some("SCL");
            roles[1] = Some("SDA");
            outs[0] = en != 9; // the master drives SCL (open drain)
        } else if !uart && (en == 1 || en == 7) {
            fname = Some(if en == 7 { "SPIM" } else { "SPI" });
            roles = [Some("SCK"), Some("MOSI"), Some("MISO"), Some("CSN")];
            outs[0] = true;
            outs[1] = true;
            outs[3] = true;
        } else if !uart && en == 2 {
            fname = Some("SPIS");
            roles = [Some("SCK"), Some("MISO"), Some("MOSI"), Some("CSN")];
            outs[1] = true;
        }
        let Some(fname) = fname else { continue };
        for k in 0..4 {
            if let Some(role) = roles[k]
                && psel_is(r[1 + k], pin)
            {
                p.func = fname;
                p.func_inst = Some(inst);
                p.role = role;
                p.output = outs[k];
                return true;
            }
        }
    }
    false
}

/// Port of `dm_nrfpins_decode()`: `vals[i]` = the value read from `ADDR[i]`.
#[must_use]
pub fn decode(v: &[u32; COUNT]) -> [Pin; PINS] {
    let mut out = [Pin::default(); PINS];
    for (d, p) in out.iter_mut().enumerate() {
        let abs_pin = DPIN[d];
        p.d = d as u8;
        p.port = abs_pin >> 5;
        p.pin = abs_pin & 31;
        p.func = "";
        p.role = "";
        let cnf = v[R_CNF + d];
        let bit = 1u32 << p.pin;
        let dir = (if p.port != 0 {
            v[R_P1_DIR]
        } else {
            v[R_P0_DIR]
        }) & bit
            != 0;
        let in_connected = cnf & 2 == 0;
        p.pull = match (cnf >> 2) & 3 {
            3 => Pull::Up,
            1 => Pull::Down,
            _ => Pull::None,
        };

        let mut analog = false;
        if !serial_owner(v, abs_pin, p) {
            let mut owned = false;
            for i in 0..N_PWM {
                if owned {
                    break;
                }
                let r = &v[R_PWM + 5 * i..R_PWM + 5 * i + 5];
                for k in 0..4 {
                    if r[0] != 1 || owned {
                        break;
                    }
                    if psel_is(r[1 + k], abs_pin) {
                        p.func = "PWM";
                        p.func_inst = Some(b'0' + i as u8);
                        p.role = PWM_ROLE[k];
                        p.output = true;
                        owned = true;
                    }
                }
            }
            for ch in 0..8 {
                if owned || v[R_SAADC] != 1 {
                    break;
                }
                let ps = v[R_SAADC + 1 + ch];
                if (1..=8).contains(&ps) && AIN_PIN[ps as usize - 1] == abs_pin {
                    p.func = "SAADC";
                    p.func_inst = None;
                    p.role = AIN_ROLE[ps as usize - 1];
                    owned = true;
                    analog = true;
                }
            }
            for i in 0..8 {
                if owned {
                    break;
                }
                let c = v[R_GPIOTE + i];
                let mode = c & 3;
                if (mode == 1 || mode == 3) && ((c >> 8) & 0x3F) == u32::from(abs_pin) {
                    p.func = "GPIOTE";
                    p.func_inst = None;
                    p.role = if mode == 3 { "out" } else { "in" };
                    p.output = mode == 3;
                    owned = true;
                }
            }
            if !owned {
                p.func = "GPIO";
                p.func_inst = None;
                p.role = if dir {
                    "out"
                } else if in_connected {
                    "in"
                } else {
                    "off"
                };
                p.output = dir;
            }
        }
        let inp = if p.port != 0 { v[R_P1_IN] } else { v[R_P0_IN] };
        let o = if p.port != 0 {
            v[R_P1_OUT]
        } else {
            v[R_P0_OUT]
        };
        p.level = if analog {
            None
        } else if in_connected {
            Some(inp & bit != 0)
        } else if dir {
            Some(o & bit != 0)
        } else {
            None
        };
    }
    out
}

/// Line formatter with a fixed buffer (a pin line is far below 64 bytes).
struct LineBuf {
    buf: [u8; 64],
    len: usize,
}

impl Write for LineBuf {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let n = s.len().min(self.buf.len() - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

/// Port of `dm_nrfpins_text()`: one line per pin, `"D4 P0.04 TWIM0 SDA in up 1\n"` (owner, role,
/// in/out, up/down/-, 0/1/-). Writes into `out` like `snprintf` into a `cap = out.len()` buffer:
/// truncated to `cap - 1` bytes plus a NUL terminator. Returns the length written (without NUL).
pub fn text(pins: &[Pin; PINS], out: &mut [u8]) -> usize {
    let cap = out.len();
    if cap == 0 {
        return 0;
    }
    out[0] = 0;
    let mut n = 0;
    for p in pins {
        if n >= cap - 1 {
            break;
        }
        let mut line = LineBuf {
            buf: [0; 64],
            len: 0,
        };
        let _ = writeln!(line, "{p}");
        let w = line.len.min(cap - n - 1);
        out[n..n + w].copy_from_slice(&line.buf[..w]);
        n += w;
        out[n] = 0;
    }
    n
}
