//! Port modes — the Rust counterpart of `main/port.c` (stage A of the port's phase 5): the bridge pins
//! IO43 / IO44 are the UART, an I²C master or IO. In I²C / IO mode the UART is taken off the pins
//! (GPIO matrix: IO43's output becomes a plain GPIO, U1RXD reads a constant high) and they are
//! plain open-drain GPIOs: only ever driven low; Grove's level shifter has its own pull-ups, on the
//! XIAO port the ESP's internal pull-ups are switched on for the master (and on request).
//!
//! - **I²C master** (`dm_core::swi2c`, ~100 kHz, pin 1 = SCL IO44, pin 2 = SDA IO43): every second
//!   a bus check (+ recovery of a stuck SDA), a scan of 0x08..0x77, identification of new devices
//!   and one measurement of each sensor `dm_core::i2cdev` knows; raw transfers on request
//!   (`dmctl i2c`). On the XIAO port the lines follow the board's wiring (swapped once only the
//!   swapped bus answers).
//! - **IO levels**: level, rising edges and frequency of both pins (PCNT units 1 and 2).
//! - **IO output** on pin 1: open drain, low driven, high released.
//!
//! - **I²C sniff**: `crate::sniff` (the `LCD_CAM` sampler, also the logic analyzer in any mode).
//!
//! - **I²C device**: `crate::emu` (an emulated sensor / RTC / expander on I²C0 as a slave).
//!
//! - **IO DHT / ultrasonic** (Grove pin 1): a start pulse / trigger, the answer captured by RMT
//!   channel 6 on the RX pin (from `bridge::start`), decoded by `dm_core::io`.

use core::cell::RefCell;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use dm_core::i2cdev::{self, Bmp3Calib, Bmp280Calib};
use dm_core::io::Pulse;
use dm_core::swi2c::{self, I2cStatus, Pins};
use dm_core::target::FixedStr;
use dm_core::ui::{I2cRole, IoType, PortMode, port_enter, port_keeps_device, port_normalize};
use embassy_futures::yield_now;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_time::{Duration, Instant, Timer};
use esp_hal::Async;
use esp_hal::gpio::{Flex, Level};
use esp_hal::pcnt::channel::{CtrlMode, EdgeMode};
use esp_hal::pcnt::unit::Unit;
use esp_hal::peripherals::{GPIO, GPIO43, GPIO44, IO_MUX};
use esp_hal::rmt::{Channel, PulseCode, Rx};

use crate::bridge;

/// Pin 1 = IO44 (Grove pin 1 / XIAO D6, the UART's RX), pin 2 = IO43 (Grove pin 2 / XIAO D7, TX).
const PIN1: usize = 44;
const PIN2: usize = 43;
const BIT1: u32 = 1 << (PIN1 - 32);
const BIT2: u32 = 1 << (PIN2 - 32);
/// GPIO-matrix indices (S3): U1TXD out, U1RXD in, a plain GPIO output, a constant-high input.
const SIG_U1TXD: u16 = 15;
const SIG_U1RXD: usize = 15;
const SIG_GPIO_OUT: u16 = 256;
const IN_CONST_HIGH: u8 = 56;
/// The master's half bit time (~100 kHz with the GPIO overhead).
const HALF_US: u32 = 4;
const I2C_PERIOD_MS: u64 = 1000;
/// The edge counters return to 0 here.
const COUNT_LIMIT: i32 = 30_000;
const MAX_DEV: usize = 16;
/// Largest raw transfer (`PORT_I2C_MAX`).
pub const I2C_MAX: usize = 32;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Other,
    Sht4x,
    Sht3x,
    Aht20,
    Bmp3(Bmp3Calib),
    Bmp280(Bmp280Calib),
    Ina226,
    Max17048,
}

#[derive(Clone, Copy)]
struct Found {
    addr: u8,
    kind: Kind,
    name: FixedStr<20>,
    value: FixedStr<40>,
}

#[derive(Clone, Copy)]
struct Raw {
    pending: bool,
    addr: u8,
    w: [u8; I2C_MAX],
    wn: usize,
    rn: usize,
    r: [u8; I2C_MAX],
    status: u8,
    seq: u8,
}

struct State {
    mode: PortMode,
    io: IoType,
    role: I2cRole,
    dev: [Option<Found>; MAX_DEV],
    note: FixedStr<64>,
    swapped: bool,
    raw: Raw,
    level: [bool; 2],
    rise_total: [u32; 2],
    freq: [f64; 2],
    /// DHT / ultrasonic: the last result (live text) and its short form (menu tile).
    io_text: FixedStr<64>,
    io_short: FixedStr<16>,
}

static STATE: Mutex<CriticalSectionRawMutex, RefCell<State>> = Mutex::new(RefCell::new(State {
    mode: PortMode::Uart,
    io: IoType::Levels,
    role: I2cRole::Master,
    dev: [None; MAX_DEV],
    note: FixedStr::new(),
    swapped: false,
    raw: Raw {
        pending: false,
        addr: 0,
        w: [0; I2C_MAX],
        wn: 0,
        rn: 0,
        r: [0; I2C_MAX],
        status: 0,
        seq: 0,
    },
    level: [true; 2],
    rise_total: [0; 2],
    freq: [0.0; 2],
    io_text: FixedStr::new(),
    io_short: FixedStr::new(),
}));
/// Bumped by every `set`: the task drops a half-done round.
static GEN: AtomicU32 = AtomicU32::new(0);
static PULLUP: AtomicBool = AtomicBool::new(false);
static MASTER_PU: AtomicBool = AtomicBool::new(false);
static IO_OUT: AtomicBool = AtomicBool::new(true);

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.lock(|s| f(&mut s.borrow_mut()))
}

// ── pins ──

pub(crate) fn pullups_on() -> bool {
    (PULLUP.load(Ordering::Relaxed) || MASTER_PU.load(Ordering::Relaxed)) && !bridge::grove()
}

fn set_pullups(on: bool) {
    for n in [PIN1, PIN2] {
        IO_MUX::regs().gpio(n).modify(|_, w| w.fun_wpu().bit(on));
    }
}

/// The UART off the pins: IO43 a plain GPIO output, U1RXD fed a constant high (C `bridge_attach`).
fn uart_detach() {
    let g = GPIO::regs();
    g.func_in_sel_cfg(SIG_U1RXD).write(|w| unsafe {
        w.sel().set_bit();
        w.in_sel().bits(IN_CONST_HIGH)
    });
    g.func_out_sel_cfg(PIN2).write(|w| unsafe {
        w.out_sel().bits(SIG_GPIO_OUT);
        w.oen_sel().set_bit()
    });
}

/// The UART back on the pins (push-pull TX, RX from IO44).
fn uart_attach() {
    let g = GPIO::regs();
    for n in [PIN1, PIN2] {
        g.pin(n).modify(|_, w| w.pad_driver().clear_bit());
    }
    set_pullups(false);
    IO_MUX::regs()
        .gpio(PIN1)
        .modify(|_, w| w.fun_wpu().set_bit()); // the UART RX's own pull-up
    // IO44 is the UART's RX: an input only (the master left its output driver on — found on HW:
    // back in UART after I2C, the Mate held the target's TX line high).
    g.enable1_w1tc().write(|w| unsafe { w.bits(BIT1) });
    g.out1_w1ts().write(|w| unsafe { w.bits(BIT2) });
    g.enable1_w1ts().write(|w| unsafe { w.bits(BIT2) });
    g.func_out_sel_cfg(PIN2).write(|w| unsafe {
        w.out_sel().bits(SIG_U1TXD);
        w.oen_sel().set_bit()
    });
    g.func_in_sel_cfg(SIG_U1RXD).write(|w| unsafe {
        w.sel().set_bit();
        w.in_sel().bits(PIN1 as u8)
    });
}

/// Both pins open drain, released (high = pulled up), outputs on (`drive` = the master / output).
fn pins_od(drive: bool) {
    let g = GPIO::regs();
    for n in [PIN1, PIN2] {
        g.pin(n).modify(|_, w| w.pad_driver().set_bit());
    }
    g.func_out_sel_cfg(PIN1).write(|w| unsafe {
        w.out_sel().bits(SIG_GPIO_OUT);
        w.oen_sel().set_bit()
    });
    g.out1_w1ts().write(|w| unsafe { w.bits(BIT1 | BIT2) });
    if drive {
        g.enable1_w1ts().write(|w| unsafe { w.bits(BIT1 | BIT2) });
    } else {
        g.enable1_w1tc().write(|w| unsafe { w.bits(BIT1 | BIT2) });
    }
    set_pullups(pullups_on());
}

#[inline(always)]
fn level(bit: u32) -> bool {
    GPIO::regs().in1().read().bits() & bit != 0
}

#[inline(always)]
fn drive(bit: u32, high: bool) {
    let g = GPIO::regs();
    if high {
        g.out1_w1ts().write(|w| unsafe { w.bits(bit) });
    } else {
        g.out1_w1tc().write(|w| unsafe { w.bits(bit) });
    }
}

fn delay_us(us: u32) {
    let start = xtensa_lx::timer::get_cycle_count();
    let cycles = us * 240;
    while xtensa_lx::timer::get_cycle_count().wrapping_sub(start) < cycles {}
}

/// The master's bus: SCL on pin 1, SDA on pin 2 — or the other way round (`swapped`).
struct Bus {
    swapped: bool,
}

impl Bus {
    fn scl(&self) -> u32 {
        if self.swapped { BIT2 } else { BIT1 }
    }
    fn sda(&self) -> u32 {
        if self.swapped { BIT1 } else { BIT2 }
    }
}

impl Pins for Bus {
    fn set_scl(&mut self, high: bool) {
        drive(self.scl(), high);
    }
    fn set_sda(&mut self, high: bool) {
        drive(self.sda(), high);
    }
    fn get_scl(&mut self) -> bool {
        level(self.scl())
    }
    fn get_sda(&mut self) -> bool {
        level(self.sda())
    }
    fn half(&mut self) {
        delay_us(HALF_US);
    }
}

// ── API ──

/// The port's mode (C `port_get`): grove, mode, IO type, I²C role.
pub fn get() -> (bool, PortMode, IoType, I2cRole) {
    let (m, io, r) = with(|s| (s.mode, s.io, s.role));
    (bridge::grove(), m, io, r)
}

/// Switches the port (C `port_set`): the rules of `dm_core::ui` (arriving in I²C on the XIAO port
/// starts as the sniffer; what a port does not allow falls back), then the pins.
pub fn set(grove: bool, mode: PortMode, io: IoType, role: I2cRole) {
    let (was_grove, was_mode, was_role) = (bridge::grove(), with(|s| s.mode), with(|s| s.role));
    let (mut mode, mut io, mut role) = (mode, io, role);
    port_enter(was_grove, was_mode, grove, mode, &mut role);
    port_normalize(grove, &mut mode, &mut io, &mut role);
    MASTER_PU.store(
        !grove && mode == PortMode::I2c && role == I2cRole::Master,
        Ordering::Relaxed,
    );
    if grove || mode == PortMode::Uart {
        PULLUP.store(false, Ordering::Relaxed);
    }
    if mode != PortMode::Uart && was_mode == PortMode::Uart {
        uart_detach();
    }
    bridge::set_grove(grove); // the mux after the UART left the pins, before it comes back
    let master = mode == PortMode::I2c && role == I2cRole::Master;
    let sniff = mode == PortMode::I2c && !master;
    let device = mode == PortMode::I2c && role == I2cRole::Device;
    // the device role chosen again (each `dmctl i2c device …`): the slave keeps its pins and goes
    // on — reconfiguring them cut a transfer in flight (a STOP inside a byte, see `emu.rs`)
    let device_kept = crate::emu::running()
        && port_keeps_device(was_grove, was_mode, was_role, grove, mode, role);
    if !device {
        // the slave lets go of the pins before anything else configures them
        crate::emu::stop_now();
    }
    if !sniff {
        crate::sniff::enable(false);
    }
    match mode {
        PortMode::Uart if was_mode != PortMode::Uart => uart_attach(),
        PortMode::Uart => {}
        // the master, the output, DHT and the ultrasonic ranger drive pin 1 (open drain)
        _ if master || (mode == PortMode::Io && io != IoType::Levels) => {
            pins_od(true);
            if mode == PortMode::Io {
                GPIO::regs()
                    .enable1_w1tc()
                    .write(|w| unsafe { w.bits(BIT2) }); // pin 2 stays an input
            }
        }
        _ if device_kept => {}
        _ => pins_od(false),
    }
    with(|s| {
        if mode != s.mode || io != s.io || role != s.role {
            s.dev = [None; MAX_DEV];
            s.note = FixedStr::new();
            s.rise_total = [0; 2];
            s.freq = [0.0; 2];
            s.io_text = FixedStr::new();
            s.io_short = FixedStr::new();
            IO_OUT.store(true, Ordering::Relaxed);
        }
        s.mode = mode;
        s.io = io;
        s.role = role;
        s.swapped = false; // the wiring is found again
    });
    if sniff {
        crate::sniff::enable(true);
    }
    if device && !device_kept {
        crate::emu::enable(true);
    }
    GEN.fetch_add(1, Ordering::Relaxed);
}

/// `PULLUP`: the XIAO port's internal pull-ups in I²C / IO (C `port_set_pullups`).
pub fn set_pullup(on: bool) {
    PULLUP.store(on, Ordering::Relaxed);
    if with(|s| s.mode) != PortMode::Uart {
        set_pullups(pullups_on());
    }
}

/// The user's pull-up choice as it applies now (C `port_get_pullups`).
pub fn pullup() -> bool {
    PULLUP.load(Ordering::Relaxed) && with(|s| s.mode) != PortMode::Uart && !bridge::grove()
}

/// `IO_OUT`: the output's level (high = released).
pub fn io_out(high: bool) {
    IO_OUT.store(high, Ordering::Relaxed);
}

/// The output's level.
pub fn io_out_level() -> bool {
    IO_OUT.load(Ordering::Relaxed)
}

/// `I2C`: a raw transfer for the master (address, write bytes, bytes to read); false = refused.
pub fn i2c_request(addr: u8, w: &[u8], rn: usize) -> bool {
    if w.len() > I2C_MAX || rn > I2C_MAX || addr > 0x7F {
        return false;
    }
    with(|s| {
        let ok = s.mode == PortMode::I2c && s.role == I2cRole::Master && !s.raw.pending;
        if ok {
            s.raw.addr = addr;
            s.raw.w[..w.len()].copy_from_slice(w);
            s.raw.wn = w.len();
            s.raw.rn = rn;
            s.raw.pending = true;
        }
        ok
    })
}

/// `I2C_RESULT`: seq, status (0xFF = pending), read length, data.
pub fn i2c_result(out: &mut [u8]) -> usize {
    if out.len() < 3 {
        return 0;
    }
    with(|s| {
        out[0] = s.raw.seq;
        out[1] = if s.raw.pending { 0xFF } else { s.raw.status };
        out[2] = s.raw.rn as u8;
        let n = s.raw.rn.min(out.len() - 3);
        out[3..3 + n].copy_from_slice(&s.raw.r[..n]);
        3 + n
    })
}

/// A `core::fmt` sink into a byte buffer, cut where it is full.
struct Out<'a> {
    buf: &'a mut [u8],
    n: usize,
}

impl core::fmt::Write for Out<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let k = s.len().min(self.buf.len() - self.n);
        self.buf[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);
        self.n += k;
        Ok(())
    }
}

/// `PORT_LIVE` / the port page's live text (C `port_live_text`).
#[allow(
    clippy::needless_range_loop,
    reason = "pin i indexes names, levels, counts alike"
)]
pub fn live_text(out: &mut [u8]) -> usize {
    let mut o = Out { buf: out, n: 0 };
    let grove = bridge::grove();
    with(|s| match s.mode {
        PortMode::I2c if s.role == I2cRole::Device => {
            o.n += crate::emu::live_text(&mut o.buf[o.n..]);
            o.n += crate::sniff::live_text(&mut o.buf[o.n..], grove);
        }
        PortMode::I2c if s.role != I2cRole::Master => {
            o.n += crate::sniff::live_text(&mut o.buf[o.n..], grove);
        }
        PortMode::I2c => {
            if !s.note.as_str().is_empty() {
                let _ = writeln!(o, "{}", s.note.as_str());
            }
            let n = s.dev.iter().flatten().count();
            let note = s.note.as_str();
            if n == 0 && !note.contains("stuck") && !note.contains("using it") {
                let _ = writeln!(o, "no device answers 0x08-0x77");
            }
            if !grove {
                let (scl, sda) = if s.swapped { (7, 6) } else { (6, 7) };
                let _ = writeln!(o, "(SCL = D{scl}, SDA = D{sda}, 100 kHz)");
            } else if n == 0 {
                let _ = writeln!(o, "(pin 1 SCL, pin 2 SDA, 100 kHz)");
            }
            for d in s.dev.iter().flatten() {
                let name = if d.name.as_str().is_empty() {
                    "?"
                } else {
                    d.name.as_str()
                };
                let sep = if d.value.as_str().is_empty() {
                    ""
                } else {
                    "  "
                };
                let _ = writeln!(o, "0x{:02X} {}{}{}", d.addr, name, sep, d.value.as_str());
            }
        }
        PortMode::Io => {
            let name = if grove {
                ["pin 1", "pin 2"]
            } else {
                ["D6", "D7"]
            };
            match s.io {
                IoType::Output => {
                    let lvl = if io_out_level() {
                        "H (released)"
                    } else {
                        "L (driven)"
                    };
                    let _ = writeln!(o, "{} output: {}\n(wheel: CW high, CCW low)", name[0], lvl);
                }
                IoType::Levels => {}
                _ => {
                    let t = s.io_text.as_str();
                    let _ = writeln!(o, "{}", if t.is_empty() { "measuring..." } else { t });
                }
            }
            let first = usize::from(s.io != IoType::Levels);
            for i in first..2 {
                let mut f = [0u8; 16];
                let fl = if s.freq[i] > 0.0 {
                    dm_core::power::fmt_si(&mut f, s.freq[i], "Hz")
                } else {
                    f[..4].copy_from_slice(b"0 Hz");
                    4
                };
                let fs = core::str::from_utf8(&f[..fl]).unwrap_or("");
                let lv = if s.level[i] { 'H' } else { 'L' };
                let _ = writeln!(o, "{}  {}  {}  {} edges", name[i], lv, fs, s.rise_total[i]);
            }
        }
        PortMode::Uart => {}
    });
    o.n
}

/// The menu tile's second line in I²C / IO mode (C `port_tile_text`).
pub fn tile_text(out: &mut [u8]) -> usize {
    let mut o = Out { buf: out, n: 0 };
    with(|s| {
        if s.mode == PortMode::I2c && s.role != I2cRole::Master {
            let _ = write!(o, "{} {}", s.role.name(), crate::sniff::lines());
        } else if s.mode == PortMode::I2c {
            let n = s.dev.iter().flatten().count();
            let note = s.note.as_str();
            if note.contains("stuck") && !note.contains("recovered") {
                let _ = write!(o, "bus stuck");
            } else if let (1, Some(d)) = (n, s.dev.iter().flatten().next()) {
                let name = d.name.as_str();
                let _ = write!(o, "{}", &name[..name.len().min(10)]);
            } else {
                let _ = write!(o, "{} device{}", n, if n == 1 { "" } else { "s" });
            }
        } else if s.io == IoType::Levels {
            let c = |b| if b { 'H' } else { 'L' };
            let _ = write!(o, "{} {}", c(s.level[0]), c(s.level[1]));
        } else if s.io == IoType::Output {
            let _ = write!(o, "out {}", if io_out_level() { 'H' } else { 'L' });
        } else {
            let short = s.io_short.as_str();
            let _ = write!(o, "{}", if short.is_empty() { s.io.name() } else { short });
        }
    });
    o.n
}

// ── I²C master ──

fn xfer(bus: &mut Bus, addr: u8, w: &[u8], r: &mut [u8]) -> I2cStatus {
    swi2c::xfer(bus, addr, w, r)
}

fn reg_read(bus: &mut Bus, addr: u8, reg: u8, r: &mut [u8]) -> bool {
    xfer(bus, addr, &[reg], r) == I2cStatus::Ok
}

async fn cmd_then_read(bus: &mut Bus, addr: u8, cmd: &[u8], wait_ms: u64, r: &mut [u8]) -> bool {
    if xfer(bus, addr, cmd, &mut []) != I2cStatus::Ok {
        return false;
    }
    Timer::after(Duration::from_millis(wait_ms)).await;
    xfer(bus, addr, &[], r) == I2cStatus::Ok
}

#[allow(
    clippy::collapsible_match,
    reason = "one arm per address range, as port.c's identify"
)]
async fn identify(bus: &mut Bus, addr: u8) -> Found {
    let mut d = Found {
        addr,
        kind: Kind::Other,
        name: FixedStr::from_bytes(i2cdev::hint(addr).as_bytes()),
        value: FixedStr::new(),
    };
    let mut b = [0u8; 24];
    let name = |s: &str| FixedStr::from_bytes(s.as_bytes());
    match addr {
        0x44..=0x46 => {
            if cmd_then_read(bus, addr, &[0x89], 2, &mut b[..6]).await
                && i2cdev::crc8_sensirion(&b[..2]) == b[2]
                && i2cdev::crc8_sensirion(&b[3..5]) == b[5]
            {
                d.kind = Kind::Sht4x;
                d.name = name("SHT4x");
            } else if cmd_then_read(bus, addr, &[0xF3, 0x2D], 1, &mut b[..3]).await
                && i2cdev::crc8_sensirion(&b[..2]) == b[2]
            {
                d.kind = Kind::Sht3x;
                d.name = name("SHT3x");
            }
        }
        0x38 => {
            if xfer(bus, addr, &[], &mut b[..1]) == I2cStatus::Ok {
                d.kind = Kind::Aht20;
                d.name = name("AHT20 / DHT20");
            }
        }
        0x76 | 0x77 => {
            if reg_read(bus, addr, 0x00, &mut b[..1]) && (b[0] == 0x50 || b[0] == 0x60) {
                let id = b[0];
                let mut nvm = [0u8; 21];
                if reg_read(bus, addr, 0x31, &mut nvm) {
                    d.kind = Kind::Bmp3(Bmp3Calib::from_nvm(&nvm));
                    d.name = name(if id == 0x60 { "BMP390" } else { "BMP388" });
                }
            } else if reg_read(bus, addr, 0xD0, &mut b[..1]) {
                let id = b[0];
                let mut nvm = [0u8; 24];
                if (id == 0x58 || id == 0x60) && reg_read(bus, addr, 0x88, &mut nvm) {
                    d.kind = Kind::Bmp280(Bmp280Calib::from_nvm(&nvm));
                }
                d.name = name(match id {
                    0x58 => "BMP280",
                    0x60 => "BME280",
                    0x55 => "BMP180",
                    _ => i2cdev::hint(addr),
                });
            }
        }
        0x40..=0x4F => {
            // INA226: manufacturer "TI" (0xFE) and die id 0x226x (0xFF) — read-only registers
            if reg_read(bus, addr, 0xFE, &mut b[..2])
                && b[0] == 0x54
                && b[1] == 0x49
                && reg_read(bus, addr, 0xFF, &mut b[..2])
                && (u16::from(b[0]) << 4 | u16::from(b[1]) >> 4) == 0x226
            {
                d.kind = Kind::Ina226;
                d.name = name("INA226");
            }
        }
        0x36 => {
            if reg_read(bus, addr, 0x08, &mut b[..2]) && b[0] == 0 && (b[1] & 0xF0) == 0x10 {
                d.kind = Kind::Max17048;
                d.name = name("MAX17048");
            }
        }
        _ => {}
    }
    d
}

async fn measure(bus: &mut Bus, d: &mut Found) {
    let mut b = [0u8; 8];
    let mut v = FixedStr::<40>::new();
    let mut o = Out {
        buf: &mut [0u8; 40],
        n: 0,
    };
    let ok = match d.kind {
        Kind::Other => return,
        Kind::Sht4x => {
            cmd_then_read(bus, d.addr, &[0xFD], 10, &mut b[..6]).await
                && i2cdev::sht4x_decode(b[..6].try_into().unwrap_or(&[0; 6]))
                    .is_some_and(|m| write!(o, "{:.1} °C  {:.0} %", m.t_c, m.rh).is_ok())
        }
        Kind::Sht3x => {
            cmd_then_read(bus, d.addr, &[0x24, 0x00], 16, &mut b[..6]).await
                && i2cdev::sht3x_decode(b[..6].try_into().unwrap_or(&[0; 6]))
                    .is_some_and(|m| write!(o, "{:.1} °C  {:.0} %", m.t_c, m.rh).is_ok())
        }
        Kind::Aht20 => {
            cmd_then_read(bus, d.addr, &[0xAC, 0x33, 0x00], 80, &mut b[..7]).await
                && i2cdev::aht20_decode(b[..7].try_into().unwrap_or(&[0; 7]))
                    .is_some_and(|m| write!(o, "{:.1} °C  {:.0} %", m.t_c, m.rh).is_ok())
        }
        Kind::Bmp3(c) => {
            let mut ok = xfer(bus, d.addr, &[0x1B, 0x13], &mut []) == I2cStatus::Ok; // press + temp, forced
            for _ in 0..20 {
                if !ok {
                    break;
                }
                Timer::after(Duration::from_millis(5)).await;
                if reg_read(bus, d.addr, 0x03, &mut b[..1]) && (b[0] & 0x60) == 0x60 {
                    break;
                }
            }
            ok = ok && reg_read(bus, d.addr, 0x04, &mut b[..6]);
            ok && {
                let m = c.compensate(b[..6].try_into().unwrap_or(&[0; 6]));
                write!(o, "{:.1} °C  {:.1} hPa", m.t_c, m.p_pa / 100.0).is_ok()
            }
        }
        Kind::Bmp280(c) => {
            let forced = (1 << 5) | (1 << 2) | 1; // T x1, p x1, forced
            let mut ok = xfer(bus, d.addr, &[0xF4, forced], &mut []) == I2cStatus::Ok;
            for _ in 0..20 {
                if !ok {
                    break;
                }
                Timer::after(Duration::from_millis(5)).await;
                if reg_read(bus, d.addr, 0xF3, &mut b[..1]) && b[0] & 0x08 == 0 {
                    break;
                }
            }
            ok = ok && reg_read(bus, d.addr, 0xF7, &mut b[..6]);
            ok && c
                .decode(b[..6].try_into().unwrap_or(&[0; 6]))
                .is_some_and(|m| write!(o, "{:.1} °C  {:.1} hPa", m.t_c, m.p_pa / 100.0).is_ok())
        }
        Kind::Max17048 => {
            let mut s = [0u8; 2];
            reg_read(bus, d.addr, 0x02, &mut b[..2]) && reg_read(bus, d.addr, 0x04, &mut s) && {
                let volts = i2cdev::max17048_volts(u16::from_be_bytes([b[0], b[1]]));
                let soc = i2cdev::max17048_soc(u16::from_be_bytes(s));
                write!(o, "{volts:.3} V  {soc:.0} %").is_ok()
            }
        }
        Kind::Ina226 => {
            let mut sh = [0u8; 2];
            reg_read(bus, d.addr, 0x02, &mut b[..2]) && reg_read(bus, d.addr, 0x01, &mut sh) && {
                let bus_v = f64::from(u16::from_be_bytes([b[0], b[1]])) * 1.25e-3;
                let shunt = f64::from(i16::from_be_bytes(sh)) * 2.5e-3;
                write!(o, "{bus_v:.3} V  shunt {shunt:.3} mV").is_ok()
            }
        }
    };
    if ok {
        v.push_bytes(&o.buf[..o.n]);
    } else {
        v.push_bytes(b"answers, measurement failed");
    }
    d.value = v;
}

fn run_raw(bus: &mut Bus) {
    let Some((addr, w, wn, rn)) = with(|s| {
        s.raw
            .pending
            .then_some((s.raw.addr, s.raw.w, s.raw.wn, s.raw.rn))
    }) else {
        return;
    };
    let mut r = [0u8; I2C_MAX];
    let st = xfer(bus, addr, &w[..wn], &mut r[..rn]);
    with(|s| {
        s.raw.r = r;
        s.raw.status = st as u8;
        s.raw.seq = s.raw.seq.wrapping_add(1);
        s.raw.pending = false;
    });
}

/// One scan + measurement round; dropped half-way when the mode changes.
async fn i2c_cycle(round: u32) {
    let mut bus = Bus {
        swapped: with(|s| s.swapped),
    };
    let mut found: [Option<Found>; MAX_DEV] = [None; MAX_DEV];
    let mut n = 0;
    let mut note = FixedStr::<64>::new();
    let rec = swi2c::recover(&mut bus);
    if rec.status == I2cStatus::Ok {
        if rec.sda_low {
            note.push_bytes(b"SDA was stuck low, recovered");
        }
        for a in 0x08..=0x77u8 {
            if n >= MAX_DEV || GEN.load(Ordering::Relaxed) != round {
                break;
            }
            run_raw(&mut bus);
            if xfer(&mut bus, a, &[], &mut []) != I2cStatus::Ok {
                continue;
            }
            // keep what was identified at this address last time
            let known = with(|s| s.dev.iter().flatten().find(|d| d.addr == a).copied());
            found[n] = Some(match known {
                Some(d) => d,
                None => identify(&mut bus, a).await,
            });
            n += 1;
            yield_now().await;
        }
        for d in found.iter_mut().flatten() {
            if GEN.load(Ordering::Relaxed) != round {
                return;
            }
            run_raw(&mut bus);
            measure(&mut bus, d).await;
        }
        if n == 0 {
            // Nothing answers: does a device answer with SDA / SCL the other way round?
            let mut other = Bus {
                swapped: !bus.swapped,
            };
            let sw = (0x08..=0x77u8).find(|&a| xfer(&mut other, a, &[], &mut []) == I2cStatus::Ok);
            if let Some(a) = sw {
                let mut t = Out {
                    buf: &mut [0u8; 64],
                    n: 0,
                };
                if bridge::grove() {
                    let _ = write!(
                        t,
                        "0x{a:02X} answers with SDA/SCL SWAPPED: check the wiring"
                    );
                } else {
                    with(|s| s.swapped = other.swapped); // follow the board's wiring
                    let d = if other.swapped { 6 } else { 7 };
                    let _ = write!(t, "0x{a:02X} answers with SDA on D{d}: using it that way");
                }
                note = FixedStr::from_bytes(&t.buf[..t.n]);
            }
        }
    } else {
        let line = if rec.scl_low { "SCL" } else { "SDA" };
        let mut t = Out {
            buf: &mut [0u8; 64],
            n: 0,
        };
        let _ = write!(t, "bus stuck: {line} held low");
        note = FixedStr::from_bytes(&t.buf[..t.n]);
    }
    with(|s| {
        if GEN.load(Ordering::Relaxed) == round {
            s.dev = found;
            s.note = note;
        }
    });
}

// ── IO ──

/// The two edge counters (PCNT units 1, 2: rising edges of pin 1 / pin 2).
pub struct Counters {
    u1: Unit<'static, 1>,
    u2: Unit<'static, 2>,
    _p1: Flex<'static>,
    _p2: Flex<'static>,
}

impl Counters {
    /// Counts rising edges of IO44 (unit 1) and IO43 (unit 2) through the GPIO matrix, beside the
    /// UART that owns the pins.
    pub fn new(u1: Unit<'static, 1>, u2: Unit<'static, 2>) -> Self {
        // SAFETY: only input signals are taken from these pins (their IO MUX setup — the UART's —
        // stays); nothing here drives them.
        let (p1, p2) = unsafe { (Flex::new(GPIO44::steal()), Flex::new(GPIO43::steal())) };
        let _ = u1.set_high_limit(Some(COUNT_LIMIT as i16));
        let _ = u2.set_high_limit(Some(COUNT_LIMIT as i16));
        u1.channel0.set_edge_signal(p1.peripheral_input());
        u1.channel0
            .set_input_mode(EdgeMode::Hold, EdgeMode::Increment);
        u1.channel0.set_ctrl_mode(CtrlMode::Keep, CtrlMode::Keep);
        u2.channel0.set_edge_signal(p2.peripheral_input());
        u2.channel0
            .set_input_mode(EdgeMode::Hold, EdgeMode::Increment);
        u2.channel0.set_ctrl_mode(CtrlMode::Keep, CtrlMode::Keep);
        u1.clear();
        u2.clear();
        u1.resume();
        u2.resume();
        Self {
            u1,
            u2,
            _p1: p1,
            _p2: p2,
        }
    }
}

/// The edge counters' running totals: PCNT counts only up to [`COUNT_LIMIT`] and then returns to 0,
/// so [`Acc::poll`] has to run at least every ~10 ms (3 MHz) to keep the frequency right.
#[derive(Default)]
struct Acc {
    last: [i16; 2],
    total: [u32; 2],
}

impl Acc {
    fn poll(&mut self, c: &Counters) {
        let now = [c.u1.value(), c.u2.value()];
        for ((t, &last), &now) in self.total.iter_mut().zip(&self.last).zip(&now) {
            *t = t.wrapping_add(dm_core::io::count_delta(last, now, COUNT_LIMIT));
        }
        self.last = now;
    }
}

/// Sleeps `ms`, reading the counters every 10 ms meanwhile.
async fn nap(c: &Counters, acc: &mut Acc, ms: u64) {
    let mut left = ms;
    while left > 0 {
        let step = left.min(10);
        Timer::after(Duration::from_millis(step)).await;
        acc.poll(c);
        left -= step;
    }
}

/// A pulse capture on pin 1 around `start` (the stimulus), as C's `capture`: the receiver is armed
/// first, then `start` runs, then up to `wait_ms` for the capture (it ends after 30 ms of a
/// constant level).
async fn capture(
    ch: &mut Channel<'static, Async, Rx>,
    start: impl FnOnce(),
    wait_ms: u64,
    out: &mut [Pulse],
) -> usize {
    let mut codes = [PulseCode::default(); 96];
    let got = {
        let mut rx = core::pin::pin!(ch.receive(&mut codes));
        // arm the receiver before the stimulus
        if embassy_futures::poll_once(rx.as_mut()).is_ready() {
            return 0; // an error at once
        }
        start();
        match embassy_time::with_timeout(Duration::from_millis(wait_ms), rx).await {
            Ok(Ok(n)) => n,
            _ => 0,
        }
    };
    let mut n = 0;
    for c in &codes[..got.min(codes.len())] {
        for (level, len) in [(c.level1(), c.length1()), (c.level2(), c.length2())] {
            if len != 0 && n < out.len() {
                out[n] = Pulse {
                    level: u8::from(level == Level::High),
                    us: u32::from(len),
                };
                n += 1;
            }
        }
    }
    drive(BIT1, true); // released
    n
}

fn set_io_result(text: core::fmt::Arguments<'_>, short: core::fmt::Arguments<'_>) {
    let mut t = [0u8; 64];
    let mut o = Out { buf: &mut t, n: 0 };
    let _ = o.write_fmt(text);
    let tn = o.n;
    let mut sh = [0u8; 16];
    let mut o = Out { buf: &mut sh, n: 0 };
    let _ = o.write_fmt(short);
    let sn = o.n;
    with(|s| {
        s.io_text = FixedStr::from_bytes(&t[..tn]);
        s.io_short = FixedStr::from_bytes(&sh[..sn]);
    });
}

/// DHT11 / DHT22 on pin 1: an 18 ms start pulse, the answer captured (C `io_dht`).
async fn io_dht(ch: &mut Channel<'static, Async, Rx>) {
    let mut p = [Pulse { level: 0, us: 0 }; 192];
    drive(BIT1, false);
    Timer::after(Duration::from_millis(18)).await;
    // end of the start pulse: the sensor answers
    let n = capture(ch, || drive(BIT1, true), 60, &mut p).await;
    match dm_core::io::dht_decode(&p[..n]) {
        Some(r) => set_io_result(
            format_args!(
                "{}  {:.1} °C  {:.1} %",
                if r.dht11 { "DHT11" } else { "DHT22" },
                r.t_c,
                r.rh
            ),
            format_args!("{:.1}° {:.0}%", r.t_c, r.rh),
        ),
        None if n > 4 => set_io_result(
            format_args!("DHT: bad frame ({n} edges)"),
            format_args!("no answer"),
        ),
        None => set_io_result(format_args!("DHT: no answer"), format_args!("no answer")),
    }
}

/// The ultrasonic ranger on pin 1: a ~10 µs trigger, the echo captured (C `io_ultrasonic`).
async fn io_ultrasonic(ch: &mut Channel<'static, Async, Rx>) {
    let mut p = [Pulse { level: 0, us: 0 }; 192];
    let trigger = || {
        drive(BIT1, false);
        delay_us(4);
        drive(BIT1, true); // released: the module side's pull-up makes the trigger pulse
        delay_us(10);
        drive(BIT1, false);
        delay_us(20);
        drive(BIT1, true); // the module drives the line from here
    };
    let n = capture(ch, trigger, 60, &mut p).await;
    if let Some(cm) = dm_core::io::ultrasonic_cm(&p[..n]) {
        set_io_result(
            format_args!("distance  {cm:.1} cm"),
            format_args!("{cm:.1} cm"),
        );
        return;
    }
    // what came instead: the first pulses
    let mut t = [0u8; 64];
    let mut o = Out { buf: &mut t, n: 0 };
    let _ = write!(o, "no echo:");
    for q in p[..n].iter().take(6) {
        let _ = write!(o, " {}{}", if q.level != 0 { 'H' } else { 'L' }, q.us);
    }
    let tn = o.n;
    set_io_result(
        format_args!("{}", core::str::from_utf8(&t[..tn]).unwrap_or("")),
        format_args!("no echo"),
    );
}

/// The port's work (C `port_task`), on core 0.
#[embassy_executor::task]
pub async fn task(c: Counters, rmt: Option<Channel<'static, Async, Rx>>) -> ! {
    // The pins as `uart_attach` leaves them, at boot too: as the UART driver set them up, the
    // target got garbled or no bytes until the first switch away from UART and back (found on HW).
    if with(|s| s.mode) == PortMode::Uart {
        uart_attach();
    }
    let mut rmt = rmt;
    let mut io_gen = u32::MAX;
    let mut acc = Acc::default();
    let mut mark = [0u32; 2];
    let mut last_us = Instant::now().as_micros();
    loop {
        let (mode, io, role) = with(|s| (s.mode, s.io, s.role));
        let round = GEN.load(Ordering::Relaxed);
        match mode {
            PortMode::I2c if role == I2cRole::Master => {
                i2c_cycle(round).await;
                let mut bus = Bus {
                    swapped: with(|s| s.swapped),
                };
                for _ in 0..I2C_PERIOD_MS / 10 {
                    if GEN.load(Ordering::Relaxed) != round {
                        break;
                    }
                    run_raw(&mut bus);
                    Timer::after(Duration::from_millis(10)).await;
                }
            }
            PortMode::Io => {
                let fresh = round != io_gen;
                io_gen = round;
                let now = Instant::now().as_micros();
                acc.poll(&c);
                let window = now - last_us;
                with(|s| {
                    s.level = [level(BIT1), level(BIT2)];
                    if fresh {
                        s.rise_total = [0; 2];
                        s.freq = [0.0; 2];
                    } else if window >= 1_000_000 {
                        #[allow(clippy::needless_range_loop)] // i indexes four arrays
                        for i in 0..2 {
                            let d = acc.total[i].wrapping_sub(mark[i]);
                            s.rise_total[i] += d;
                            s.freq[i] = dm_core::io::io_freq(d, window as u32);
                        }
                    }
                });
                if fresh || window >= 1_000_000 {
                    mark = acc.total;
                    last_us = now;
                }
                match (io, rmt.as_mut()) {
                    (IoType::Output, _) => {
                        drive(BIT1, io_out_level());
                        nap(&c, &mut acc, 50).await;
                    }
                    (IoType::Dht, Some(ch)) => {
                        io_dht(ch).await;
                        // a DHT wants >= 2 s between reads
                        let until = Instant::now() + Duration::from_secs(2);
                        while Instant::now() < until && GEN.load(Ordering::Relaxed) == round {
                            nap(&c, &mut acc, 10).await;
                        }
                    }
                    (IoType::Ultrasonic, Some(ch)) => {
                        io_ultrasonic(ch).await;
                        nap(&c, &mut acc, 150).await;
                    }
                    _ => nap(&c, &mut acc, 100).await,
                }
            }
            _ => {
                io_gen = u32::MAX;
                Timer::after(Duration::from_millis(50)).await;
            }
        }
    }
}
