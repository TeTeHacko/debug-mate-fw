//! The power sampler's INA228 reads driven by I2C1's own interrupt (core 1): `DIAG_ALRT` (it ends
//! the alert) and right after it `VSHUNT`, chained in the interrupt handler, one wake-up of the
//! sampler task per sample.
//!
//! esp-hal's async transaction of both took ~200 µs: thirteen commands in batches of the
//! controller's eight, each batch's end waited for through the executor, which on core 1 also
//! runs the port sampler (the rate fell to ~3.5 kS/s while sniffing); polled, the read held the
//! core for ~150 µs a sample (the sniffer overran). Here each read is C's `read_poll` command list
//! (restart, address + register, restart, address | read, the bytes, stop: seven commands), started
//! by the handler of the previous one's end. esp-hal's driver (blocking mode) still sets the bus up
//! and does the rare other transfers (init, VBUS, `serve_ina_req`) — never while a chain runs: the
//! chain is started and awaited by the sampler task, which does those too.

use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, with_timeout};
use esp_hal::interrupt::{self, Priority};
use esp_hal::peripherals::{I2C1, Interrupt};

use crate::ina228::{ADDR, REG_DIAG_ALRT, REG_VSHUNT};

/// `int_raw` / `int_ena` bits (ESP32-S3 I²C): `arbitration_lost` 5, `trans_complete` 7,
/// `time_out` 8, `nack` 10.
const ARB_LOST: u32 = 1 << 5;
const COMPLETE: u32 = 1 << 7;
const TIME_OUT: u32 = 1 << 8;
const NACK: u32 = 1 << 10;
const END: u32 = COMPLETE | TIME_OUT | NACK | ARB_LOST;
/// Every interrupt bit of the controller.
const ALL: u32 = 0x3_FFFF;

/// Command opcodes (`I2C_LL_CMD_*`, ESP32-S3).
const OP_RESTART: u32 = 6;
const OP_WRITE: u32 = 1;
const OP_READ: u32 = 3;
const OP_STOP: u32 = 2;

/// `comd` register: byte count 0..=7, `ack_check_en` 8, `ack_exp` 9, `ack_value` 10, opcode 11..=13.
const fn cmd(op: u32, bytes: u32, ack_check: bool, ack_value: bool) -> u32 {
    op << 11 | (ack_value as u32) << 10 | (ack_check as u32) << 8 | bytes
}

/// What the chain is doing: idle, reading `DIAG_ALRT` (then `VSHUNT`), reading the last register.
const IDLE: u8 = 0;
const FIRST: u8 = 1;
const LAST: u8 = 2;
static STAGE: AtomicU8 = AtomicU8::new(IDLE);
/// The register the chain reads after `DIAG_ALRT` and its byte count (`reg | n << 8`).
static NEXT: AtomicU32 = AtomicU32::new(0);
/// The chain's end: the last register's bytes (big endian, as a number), `None` on a bus error.
static DONE: Signal<CriticalSectionRawMutex, Option<u32>> = Signal::new();

/// I²C1's registers (the PAC type is not re-exported by esp-hal: inferred where used).
macro_rules! regs {
    () => {
        I2C1::regs()
    };
}

/// Starts reading `n` (1..=3) bytes of register `reg`, its end raising the interrupt.
fn start(reg: u8, n: u32) {
    let r = regs!();
    // The function clock: esp-hal turns it on only for its own transactions (`I2cClockGuard`),
    // and off again — without it the controller does not run (found on HW).
    r.clk_conf().modify(|_, w| w.sclk_active().set_bit());
    r.int_ena().write(|w| unsafe { w.bits(0) });
    r.int_clr().write(|w| unsafe { w.bits(ALL) });
    r.fifo_conf()
        .modify(|_, w| w.tx_fifo_rst().set_bit().rx_fifo_rst().set_bit());
    r.fifo_conf()
        .modify(|_, w| w.tx_fifo_rst().clear_bit().rx_fifo_rst().clear_bit());
    for b in [ADDR << 1, reg, ADDR << 1 | 1] {
        r.data().write(|w| unsafe { w.bits(u32::from(b)) });
    }
    let list = [
        cmd(OP_RESTART, 0, false, false),
        cmd(OP_WRITE, 2, true, false),
        cmd(OP_RESTART, 0, false, false),
        cmd(OP_WRITE, 1, true, false),
        cmd(OP_READ, n - 1, false, false), // acked bytes (none for a 1-byte read: skipped)
        cmd(OP_READ, 1, false, true),      // the last one NACKed
        cmd(OP_STOP, 0, false, false),
    ];
    let mut k = 0;
    for c in list {
        if c == cmd(OP_READ, 0, false, false) {
            continue;
        }
        r.comd(k).write(|w| unsafe { w.bits(c) });
        k += 1;
    }
    r.ctr().modify(|_, w| w.conf_upgate().set_bit());
    r.int_ena().write(|w| unsafe { w.bits(END) });
    r.ctr().modify(|_, w| w.trans_start().set_bit());
}

/// The received bytes, big endian, as a number.
fn received() -> u32 {
    let r = regs!();
    let mut v = 0u32;
    for _ in 0..r.sr().read().rxfifo_cnt().bits() {
        v = v << 8 | u32::from(r.data().read().fifo_rdata().bits());
    }
    v
}

#[esp_hal::handler(priority = Priority::Priority2)]
fn isr() {
    let r = regs!();
    let st = r.int_raw().read().bits();
    r.int_ena().write(|w| unsafe { w.bits(0) });
    r.int_clr().write(|w| unsafe { w.bits(ALL) });
    if st & COMPLETE == 0 || st & (TIME_OUT | NACK | ARB_LOST) != 0 {
        if STAGE.swap(IDLE, Ordering::AcqRel) != IDLE {
            DONE.signal(None);
        }
        return;
    }
    match STAGE.load(Ordering::Acquire) {
        FIRST => {
            let _ = received(); // DIAG_ALRT: read only to end the alert
            let next = NEXT.load(Ordering::Relaxed);
            STAGE.store(LAST, Ordering::Release);
            start(next as u8, next >> 8);
        }
        LAST => {
            let v = received();
            STAGE.store(IDLE, Ordering::Release);
            DONE.signal(Some(v));
        }
        _ => {}
    }
}

/// Binds the interrupt handler on the calling core (the sampler's, core 1), once.
pub fn bind() {
    interrupt::bind_handler(Interrupt::I2C_EXT1, isr);
}

/// Stops a chain that did not end (the bus hung): the controller's state machine reset.
fn abort() {
    let r = regs!();
    r.int_ena().write(|w| unsafe { w.bits(0) });
    STAGE.store(IDLE, Ordering::Release);
    r.ctr().modify(|_, w| w.fsm_rst().set_bit());
    r.ctr().modify(|_, w| w.fsm_rst().clear_bit());
    r.int_clr().write(|w| unsafe { w.bits(ALL) });
}

/// The chain's end; `None` on a bus error or after 2 ms (the controller then reset).
async fn end() -> Option<u32> {
    if let Ok(v) = with_timeout(Duration::from_millis(2), DONE.wait()).await {
        v
    } else {
        abort();
        None
    }
}

/// One sample: `DIAG_ALRT` (ends the alert), then the raw 24-bit `VSHUNT`.
pub async fn alert_and_vshunt() -> Option<u32> {
    DONE.reset();
    NEXT.store(u32::from(REG_VSHUNT) | 3 << 8, Ordering::Relaxed);
    STAGE.store(FIRST, Ordering::Release);
    start(REG_DIAG_ALRT, 2);
    end().await
}

/// `n` (1..=3) bytes of `reg` alone (VBUS; `DIAG_ALRT` to clear an alert left asserted).
pub async fn read(reg: u8, n: u32) -> Option<u32> {
    DONE.reset();
    STAGE.store(LAST, Ordering::Release);
    start(reg, n);
    end().await
}
