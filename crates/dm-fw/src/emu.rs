//! The emulated I²C device (port stage C): the Mate answers as a sensor / RTC / expander on the
//! bridge pins — the Rust counterpart of `main/i2cslave.c` and `main/port.c`'s emulator part. What
//! each device answers is `dm_core::i2cemu`; this is the I²C0 slave under it and its lifecycle.
//!
//! I²C0 only reads the calibration EEPROM at boot (`calib::load`), so it is free here and gets the
//! bridge pins (IO43 / IO44 through the GPIO matrix; the EEPROM's IO1 / IO2 are never touched).
//!
//! **The slave at register level**, as C's `i2cslave.c` (not a driver): the S3 slave moves the next
//! TX FIFO byte into its shift path ahead of time, so whatever a master does not read of a queued
//! answer would start the next one. Here an answer is computed at the address match (SCL stretched
//! meanwhile) and goes out one byte at a time: the FIFO holds one byte, and the slave stretches SCL
//! with "TX FIFO empty" whenever the master wants the next. A master that reads less leaves
//! nothing behind. The interrupt runs from flash: during a flash write the slave just stretches.

use core::cell::RefCell;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use dm_core::i2cemu::{EMU_VALUES, Emu, EmuKind};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use esp_hal::Blocking;
use esp_hal::i2c::master::{Config as I2cConfig, I2c};
use esp_hal::interrupt::{self, Priority};
use esp_hal::peripherals::{GPIO, I2C0, IO_MUX, Interrupt};

/// The longest write / answer (C `I2CS_MAX`).
const MAX: usize = 64;
/// GPIO-matrix signals of I²C0 (in and out alike).
const SIG_SCL: u8 = 89;
const SIG_SDA: u8 = 90;
/// The bridge pins: pin 1 = IO44 (SCL unless swapped), pin 2 = IO43.
const PIN1: u8 = 44;
const PIN2: u8 = 43;
const FIFO_LEN: u8 = 32;
/// `sr.stretch_cause`: why the slave holds SCL.
const STRETCH_ADDRESS_MATCH: u8 = 0;
const STRETCH_TX_EMPTY: u8 = 1;

/// What the master sends / reads, between the interrupt and nothing else (the interrupt is the
/// only user while the slave runs).
struct Slave {
    rx: [u8; MAX],
    rxn: usize,
    tx: [u8; MAX],
    txn: usize,
    txpos: usize,
    reading: bool,
}

static SLAVE: Mutex<CriticalSectionRawMutex, RefCell<Slave>> = Mutex::new(RefCell::new(Slave {
    rx: [0; MAX],
    rxn: 0,
    tx: [0; MAX],
    txn: 0,
    txpos: 0,
    reading: false,
}));

/// The emulated device, shared by the interrupt (bus traffic) and the tasks (values, live text).
static EMU: Mutex<CriticalSectionRawMutex, RefCell<Option<Emu>>> = Mutex::new(RefCell::new(None));
/// The kind and the address chosen (0 = the kind's default).
static CHOSEN: Mutex<CriticalSectionRawMutex, RefCell<(EmuKind, u8)>> =
    Mutex::new(RefCell::new((EmuKind::Ds3231, 0)));

static WANT: AtomicBool = AtomicBool::new(false);
static RESTART: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);
static WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

static READS: AtomicU32 = AtomicU32::new(0);
static BYTES_READ: AtomicU32 = AtomicU32::new(0);
static WRITES: AtomicU32 = AtomicU32::new(0);
static OVERRUNS: AtomicU32 = AtomicU32::new(0);

fn now_s() -> u64 {
    Instant::now().as_secs()
}

/// I²C0's registers (the PAC type is not re-exported by esp-hal: inferred where used).
macro_rules! regs {
    () => {
        I2C0::regs()
    };
}

// ── the interrupt ──

fn drain_rx(s: &mut Slave) {
    let r = regs!();
    let mut n = r.sr().read().rxfifo_cnt().bits();
    while n > 0 {
        let b = r.data().read().fifo_rdata().bits();
        if s.rxn < MAX {
            s.rx[s.rxn] = b;
            s.rxn += 1;
        }
        n -= 1;
    }
}

fn flush_write(s: &mut Slave) {
    if s.rxn > 0 {
        WRITES.fetch_add(1, Ordering::Relaxed);
        let (rx, n) = (s.rx, s.rxn);
        EMU.lock(|e| {
            if let Some(e) = e.borrow_mut().as_mut() {
                e.rx(&rx[..n], now_s());
            }
        });
        s.rxn = 0;
    }
}

fn push_one(s: &mut Slave) {
    // past the answer: what a missing device would read
    let b = if s.txpos < s.txn { s.tx[s.txpos] } else { 0xFF };
    s.txpos += 1;
    regs!().data().write(|w| unsafe { w.bits(u32::from(b)) });
}

fn end_read(s: &mut Slave) {
    if s.reading {
        s.reading = false;
        // each byte the master clocks out was asked for (C verified reads of 1-24 B)
        let n = s.txpos;
        READS.fetch_add(1, Ordering::Relaxed);
        BYTES_READ.fetch_add(n as u32, Ordering::Relaxed);
        if n > s.txn {
            OVERRUNS.fetch_add(1, Ordering::Relaxed); // the master read past the answer
        }
        EMU.lock(|e| {
            if let Some(e) = e.borrow_mut().as_mut() {
                e.read_done(n);
            }
        });
    }
}

fn tx_fifo_reset() {
    regs!().fifo_conf().modify(|_, w| w.tx_fifo_rst().set_bit());
    regs!()
        .fifo_conf()
        .modify(|_, w| w.tx_fifo_rst().clear_bit());
}

#[esp_hal::handler(priority = Priority::Priority2)]
fn isr() {
    let r = regs!();
    let m = r.int_st().read().bits();
    r.int_clr().write(|w| unsafe { w.bits(m) });
    SLAVE.lock(|s| {
        let s = &mut *s.borrow_mut();
        if m & int_bit::RXFIFO_WM != 0 {
            drain_rx(s);
        }
        if m & int_bit::SLAVE_STRETCH != 0 {
            let sr = r.sr().read();
            match sr.stretch_cause().bits() {
                STRETCH_ADDRESS_MATCH => {
                    drain_rx(s);
                    flush_write(s); // a register pointer before a repeated START
                    end_read(s);
                    tx_fifo_reset();
                    if sr.slave_rw().bit() {
                        // read by the master: the whole answer now, then byte by byte
                        let mut tx = [0u8; MAX];
                        let n =
                            EMU.lock(|e| e.borrow().as_ref().map_or(0, |e| e.tx(&mut tx, now_s())));
                        s.tx = tx;
                        s.txn = n;
                        s.txpos = 0;
                        s.reading = true;
                        push_one(s);
                    }
                }
                STRETCH_TX_EMPTY => push_one(s),
                _ => drain_rx(s),
            }
            r.scl_stretch_conf()
                .modify(|_, w| w.slave_scl_stretch_clr().set_bit());
        }
        if m & int_bit::TRANS_COMPLETE != 0 {
            drain_rx(s);
            flush_write(s);
            end_read(s);
        }
    });
}

/// `int_*` bit positions (the PAC's `int_raw`: `rxfifo_wm` 0, `trans_complete` 7, `slave_stretch` 16).
mod int_bit {
    pub const RXFIFO_WM: u32 = 1 << 0;
    pub const TRANS_COMPLETE: u32 = 1 << 7;
    pub const SLAVE_STRETCH: u32 = 1 << 16;
}

// ── the slave ──

/// One bridge pin as an open-drain I²C0 line (out and in through the GPIO matrix).
fn pin(io: u8, sig: u8, pullup: bool) {
    let g = GPIO::regs();
    let bit = 1u32 << (io - 32);
    g.pin(usize::from(io))
        .modify(|_, w| w.pad_driver().set_bit());
    g.out1_w1ts().write(|w| unsafe { w.bits(bit) });
    g.enable1_w1ts().write(|w| unsafe { w.bits(bit) });
    IO_MUX::regs().gpio(usize::from(io)).modify(|_, w| {
        w.fun_ie().set_bit();
        w.fun_wpu().bit(pullup);
        w.fun_wpd().clear_bit()
    });
    g.func_out_sel_cfg(usize::from(io)).write(|w| unsafe {
        w.out_sel().bits(u16::from(sig));
        w.oen_sel().set_bit()
    });
    g.func_in_sel_cfg(usize::from(sig)).write(|w| unsafe {
        w.sel().set_bit();
        w.in_sel().bits(io)
    });
}

/// Starts the slave at `addr` (C `i2cs_start`); SDA / SCL on the given pins.
fn slave_start(sda: u8, scl: u8, addr: u8, pullups: bool) {
    slave_stop();
    // the statistics are the current device's (C `i2cs_start`)
    for c in [&READS, &BYTES_READ, &WRITES, &OVERRUNS] {
        c.store(0, Ordering::Relaxed);
    }
    SLAVE.lock(|s| {
        let s = &mut *s.borrow_mut();
        s.rxn = 0;
        s.txn = 0;
        s.txpos = 0;
        s.reading = false;
    });
    let r = regs!();
    r.int_ena().write(|w| unsafe { w.bits(0) });
    r.int_clr().write(|w| unsafe { w.bits(0x3FFF) });
    r.clk_conf().modify(|_, w| {
        w.sclk_active().set_bit();
        w.sclk_sel().clear_bit() // XTAL
    });
    r.ctr().modify(|_, w| {
        w.ms_mode().clear_bit(); // slave
        w.sda_force_out().set_bit(); // open drain
        w.scl_force_out().set_bit();
        w.arbitration_en().clear_bit();
        w.tx_lsb_first().clear_bit();
        w.rx_lsb_first().clear_bit();
        w.rx_full_ack_level().clear_bit();
        w.slv_tx_auto_start_en().set_bit() // the IDF driver's workaround for an S3 erratum
    });
    r.fifo_conf().modify(|_, w| unsafe {
        w.nonfifo_en().clear_bit();
        w.fifo_prt_en().set_bit();
        w.txfifo_wm_thrhd().bits(1);
        w.rxfifo_wm_thrhd().bits(FIFO_LEN / 2)
    });
    tx_fifo_reset();
    r.fifo_conf().modify(|_, w| w.rx_fifo_rst().set_bit());
    r.fifo_conf().modify(|_, w| w.rx_fifo_rst().clear_bit());
    r.slave_addr().write(|w| unsafe {
        w.addr_10bit_en().clear_bit();
        w.slave_addr().bits(u16::from(addr))
    });
    r.to()
        .modify(|_, w| unsafe { w.time_out_value().bits(0x1F) });
    r.sda_hold().write(|w| unsafe { w.time().bits(10) });
    r.sda_sample().write(|w| unsafe { w.time().bits(10) });
    r.scl_stretch_conf().modify(|_, w| unsafe {
        w.stretch_protect_num().bits(0x3FF);
        w.slave_scl_stretch_en().set_bit();
        w.slave_scl_stretch_clr().set_bit()
    });
    r.ctr().modify(|_, w| w.conf_upgate().set_bit());
    pin(sda, SIG_SDA, pullups);
    pin(scl, SIG_SCL, pullups);
    interrupt::bind_handler(Interrupt::I2C_EXT0, isr);
    r.int_ena().write(|w| unsafe {
        w.bits(int_bit::TRANS_COMPLETE | int_bit::RXFIFO_WM | int_bit::SLAVE_STRETCH)
    });
    RUNNING.store(true, Ordering::Release);
}

/// Stops the slave; the pins go back to plain inputs (nothing of ours drives the bus).
fn slave_stop() {
    if !RUNNING.swap(false, Ordering::AcqRel) {
        return;
    }
    regs!().int_ena().write(|w| unsafe { w.bits(0) });
    interrupt::disable(esp_hal::system::Cpu::ProCpu, Interrupt::I2C_EXT0);
    let g = GPIO::regs();
    for io in [PIN1, PIN2] {
        g.func_out_sel_cfg(usize::from(io)).write(|w| unsafe {
            w.out_sel().bits(256); // plain GPIO
            w.oen_sel().set_bit()
        });
    }
    g.enable1_w1tc()
        .write(|w| unsafe { w.bits(1 << (PIN1 - 32) | 1 << (PIN2 - 32)) });
    for sig in [SIG_SCL, SIG_SDA] {
        g.func_in_sel_cfg(usize::from(sig)).write(|w| unsafe {
            w.sel().set_bit();
            w.in_sel().bits(0x38) // constant high: an idle bus
        });
    }
}

/// How long a restart waits for the bus to go idle before it stops the slave anyway.
const IDLE_WAIT: Duration = Duration::from_millis(100);

/// No transfer to the slave in flight: not addressed (from the address match to the STOP, reads
/// and writes alike), no address match waiting for the interrupt. Found on HW: `sr.bus_busy` is
/// the master's only (always 0 here) and `sr.scl_main_state_last` keeps the last state after a
/// STOP, so neither tells.
fn slave_idle() -> bool {
    let r = regs!();
    !r.sr().read().slave_addressed().bit()
        && r.int_raw().read().bits() & int_bit::SLAVE_STRETCH == 0
}

/// Stops the slave between two transfers (a restart: a new kind / address / wiring). Stopped in
/// the middle of one, it let go of SDA while SCL was high — a STOP inside a byte — and the XIAO
/// console's TWIM never finished a transfer again until it was disabled (found on HW, the bench's
/// simulator → probe hand-over: the device switched from the previous part's kind to a BMP280
/// while the console read the old one). The check and the stop run with interrupts off; a START
/// right after it meets a slave that is gone before the address byte ends (a NACK, a clean end).
/// A bus that does not go idle is cut after [`IDLE_WAIT`].
async fn stop_when_idle() {
    let end = Instant::now() + IDLE_WAIT;
    loop {
        let late = Instant::now() >= end;
        let (stopped, idle) = critical_section::with(|_| {
            let idle = slave_idle();
            if idle || late {
                slave_stop();
            }
            (idle || late, idle)
        });
        if stopped {
            if !idle {
                crate::bridge::log_text("(i2c device: restarted in the middle of a transfer)");
            }
            return;
        }
        Timer::after(Duration::from_micros(200)).await;
    }
}

// ── the API (port.rs, usb.rs, ui.rs) ──

/// The device role on / off (C `emu_enable`): the task starts / stops the slave.
pub fn enable(on: bool) {
    let was = WANT.swap(on, Ordering::AcqRel);
    if on && was && RUNNING.load(Ordering::Acquire) {
        RESTART.store(true, Ordering::Release); // a new kind / address / wiring
    }
    WAKE.signal(());
}

/// Stops the slave now (C waits for its task): before another mode takes the pins.
pub fn stop_now() {
    WANT.store(false, Ordering::Release);
    slave_stop();
}

/// The device answers (C `s_slave`).
pub fn running() -> bool {
    RUNNING.load(Ordering::Acquire)
}

/// The sniffer found the bus wired the other way round: the slave follows.
pub fn rewire() {
    if WANT.load(Ordering::Acquire) {
        RESTART.store(true, Ordering::Release);
        WAKE.signal(());
    }
}

/// The emulated kind (C `port_emu_kind`).
pub fn kind() -> EmuKind {
    CHOSEN.lock(|c| c.borrow().0)
}

/// `EMU`: kind, address (0 = keep / default), the DS3231's time (0 = keep), the values (NaN =
/// keep). C `port_emu_set`: the values are set on a copy (the Bosch ones search raw values: ~1 ms,
/// too long with the slave's interrupt held off) and merged back.
pub fn set(kind: EmuKind, addr: u8, unix_s: u32, v: Option<[f32; EMU_VALUES]>) {
    let now = now_s();
    let restart = CHOSEN.lock(|c| {
        let mut c = c.borrow_mut();
        let restart = kind != c.0 || (addr > 0 && addr != c.1);
        let new_addr = if addr > 0 {
            addr
        } else if kind != c.0 {
            0 // another kind: its default
        } else {
            c.1
        };
        *c = (kind, new_addr);
        restart
    });
    let chosen_addr = CHOSEN.lock(|c| c.borrow().1);
    let current = EMU.lock(|e| e.borrow().clone());
    if restart || current.is_none() {
        let keep = current.as_ref().filter(|e| e.time_set).map(|e| e.time(now));
        let mut fresh = Emu::new(kind, chosen_addr);
        if let Some(t) = keep {
            fresh.set_time(t, now);
        }
        EMU.lock(|e| *e.borrow_mut() = Some(fresh));
    }
    let Some(before) = EMU.lock(|e| e.borrow().clone()) else {
        return;
    };
    let mut after = before.clone();
    if unix_s != 0 && after.kind == EmuKind::Ds3231 {
        after.set_time(unix_s, now);
    }
    if let Some(v) = v {
        for (i, x) in v.iter().enumerate() {
            after.set(i, f64::from(*x)); // NaN / unused: kept
        }
    }
    EMU.lock(|e| {
        if let Some(e) = e.borrow_mut().as_mut() {
            e.adopt_values(&before, &after);
        }
    });
    if restart && WANT.load(Ordering::Acquire) {
        RESTART.store(true, Ordering::Release);
        WAKE.signal(());
    }
}

/// The device role's part of `PORT_LIVE` (C `port_live_text`).
pub fn live_text(out: &mut [u8]) -> usize {
    let Some(e) = EMU.lock(|e| e.borrow().clone()) else {
        return 0;
    };
    let mut o = Out { buf: out, n: 0 };
    let mut line = [0u8; 96];
    let n = e.text(&mut line);
    let _ = writeln!(
        o,
        "emulating {}",
        core::str::from_utf8(&line[..n]).unwrap_or("")
    );
    if e.kind == EmuKind::Ds3231 {
        let c = dm_core::i2cemu::civil_from_unix(e.time(now_s()));
        let _ = writeln!(
            o,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC{}",
            c.year,
            c.month,
            c.day,
            c.hour,
            c.min,
            c.sec,
            if e.time_set {
                ""
            } else {
                " (not set: dmctl i2c device ds3231)"
            }
        );
    }
    let _ = writeln!(
        o,
        "{} reads ({} bytes), {} writes{}",
        READS.load(Ordering::Relaxed),
        BYTES_READ.load(Ordering::Relaxed),
        WRITES.load(Ordering::Relaxed),
        if OVERRUNS.load(Ordering::Relaxed) > 0 {
            ", read past the answer"
        } else {
            ""
        }
    );
    o.n
}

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

/// Starts and stops the slave as the port wants it (C `emu_task`). Holds I²C0's clock through an
/// esp-hal driver it never uses otherwise.
#[embassy_executor::task]
pub async fn task(i2c0: I2C0<'static>) -> ! {
    let _clock: Option<I2c<'static, Blocking>> = I2c::new(i2c0, I2cConfig::default()).ok();
    loop {
        let _ =
            embassy_futures::select::select(WAKE.wait(), Timer::after(Duration::from_millis(100)))
                .await;
        let want = WANT.load(Ordering::Acquire);
        // a start consumes a pending restart too (C clears `s_slave_restart` before each start): a
        // kind set before the first start is in it already, and a second start a moment later cut
        // whatever transfer was in flight
        let restart = RESTART.swap(false, Ordering::AcqRel);
        if want && (!running() || restart) {
            if running() {
                stop_when_idle().await;
            }
            if EMU.lock(|e| e.borrow().is_none()) {
                set(kind(), 0, 0, None);
            }
            let addr = EMU.lock(|e| e.borrow().as_ref().map_or(0x68, |e| e.addr));
            // SDA on pin 2, SCL on pin 1 — or as the sniffer found the board wired
            let swap = crate::sniff::swapped();
            let (sda, scl) = if swap { (PIN1, PIN2) } else { (PIN2, PIN1) };
            slave_start(sda, scl, addr, crate::port::pullups_on());
            // the sniffer keeps listening: its inputs come from the same pads
            crate::sniff::reroute();
        } else if !want && running() {
            slave_stop();
        }
    }
}
