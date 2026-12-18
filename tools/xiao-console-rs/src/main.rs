//! tools/xiao-console-rs: the XIAO nRF52840 test console in Rust — a 1:1 port of
//! `tools/xiao-console/console.c`: the same commands, output, timing and registers, so the
//! Mate's bench drives either, and their current patterns can be compared on the power meter.
//!
//! UART0 115200 8N1: TX = P1.11 (XIAO D6), RX = P1.12 (XIAO D7) — the Mate's XIAO target pins.
//! Prompt "xiao> ", characters are echoed, backspace works, a line ends with CR or LF. The commands
//! and what the Mate should see for each are in `console.c`'s header; `help` lists them.
//!
//! Bare metal, no crates but `dm-core`'s display test picture and `dm-panel-patterns`: HFINT clock, RTC1 at 32768 Hz on
//! LFRC for time; an application at 0x27000 started by the UF2 bootloader. The banner carries
//! "FW-ID: xiao-console-rs <version>" (the C one: "xiao-console").
//! Panel (`panel`): the shared pattern sequence (`dm-panel-patterns`, also on the Mate), full
//! 296x240 frames with the rounded corner mask, 30 Hz changed pixels only.
#![no_std]
#![no_main]

use core::panic::PanicInfo;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicUsize, Ordering};

use dm_core::display::dispenc;
use xiao_console_rs::panel::Session;
use xiao_console_rs::{ConsoleRx, i2c_args, parse_u32, word};

mod diagnostics;
use diagnostics::*;

// ── registers ───────────────────────────────────────────────────────────────────────────────

fn rd(a: u32) -> u32 {
    // SAFETY: a peripheral register of the nRF52840 (addresses from its product specification).
    unsafe { read_volatile(a as *const u32) }
}

fn wr(a: u32, v: u32) {
    // SAFETY: as `rd`.
    unsafe { write_volatile(a as *mut u32, v) }
}

/// UART0 (legacy, no DMA).
const UART0: u32 = 0x4000_2000;
const UART_STARTRX: u32 = UART0;
const UART_STOPRX: u32 = UART0 + 0x004;
const UART_STARTTX: u32 = UART0 + 0x008;
const UART_STOPTX: u32 = UART0 + 0x00C;
const UART_RXDRDY: u32 = UART0 + 0x108;
const UART_TXDRDY: u32 = UART0 + 0x11C;
const UART_INTENSET: u32 = UART0 + 0x304;
const UART_ENABLE: u32 = UART0 + 0x500;
const UART_PSEL_TXD: u32 = UART0 + 0x50C;
const UART_PSEL_RXD: u32 = UART0 + 0x514;
const UART_RXD: u32 = UART0 + 0x518;
const UART_TXD: u32 = UART0 + 0x51C;
const UART_BAUDRATE: u32 = UART0 + 0x524;
const UART0_IRQ: u32 = 2;
const SCB_VTOR: u32 = 0xE000_ED08;
const NVIC_ISER0: u32 = 0xE000_E100;

/// GPIO.
const P0_OUTSET: u32 = 0x5000_0508;
const P0_OUTCLR: u32 = 0x5000_050C;
const P0_DIRSET: u32 = 0x5000_0518;
const P1_OUTSET: u32 = 0x5000_0808;
const P1_DIRSET: u32 = 0x5000_0818;
const fn p1_pin_cnf(n: u32) -> u32 {
    0x5000_0A00 + 4 * n
}
const TX_PIN: u32 = 11; // P1.11 = D6
const RX_PIN: u32 = 12; // P1.12 = D7

/// Clock, power, RTC1, TEMP, FICR, NVIC / SCB.
const CLOCK_LFCLKSTART: u32 = 0x4000_0008;
const CLOCK_LFCLKSRC: u32 = 0x4000_0518;
const POWER_RESETREAS: u32 = 0x4000_0400;
const POWER_SYSTEMOFF: u32 = 0x4000_0500;
const RESETREAS_OFF: u32 = 1 << 16; // woken from System OFF by GPIO DETECT
const RTC1: u32 = 0x4001_1000;
const RTC1_START: u32 = RTC1;
const RTC1_OVRFLW: u32 = RTC1 + 0x104;
const RTC1_COMPARE0: u32 = RTC1 + 0x140;
const RTC1_INTENSET: u32 = RTC1 + 0x304;
const RTC1_EVTENSET: u32 = RTC1 + 0x344;
const RTC1_COUNTER: u32 = RTC1 + 0x504;
const RTC1_PRESCALER: u32 = RTC1 + 0x508;
const RTC1_CC0: u32 = RTC1 + 0x540;
const RTC1_IRQ: u32 = 17;
const TEMP_START: u32 = 0x4000_C000;
const TEMP_DATARDY: u32 = 0x4000_C100;
const TEMP_VALUE: u32 = 0x4000_C508;
const FICR_DEVICEID0: u32 = 0x1000_0060;
const FICR_DEVICEID1: u32 = 0x1000_0064;
const SCB_SCR: u32 = 0xE000_ED10;
const SCR_SEVONPEND: u32 = 1 << 4;
const NVIC_ICPR0: u32 = 0xE000_E280;
const NVIC_ICER0: u32 = 0xE000_E180;
const NVIC_ICER1: u32 = 0xE000_E184;

/// TWIM0 (I2C master with `EasyDMA`).
const TWIM0: u32 = 0x4000_3000;
const TWIM_STARTRX: u32 = TWIM0;
const TWIM_STARTTX: u32 = TWIM0 + 0x008;
const TWIM_STOP: u32 = TWIM0 + 0x014;
const TWIM_STOPPED: u32 = TWIM0 + 0x104;
const TWIM_ERROR: u32 = TWIM0 + 0x124;
const TWIM_SHORTS: u32 = TWIM0 + 0x200;
const TWIM_ERRORSRC: u32 = TWIM0 + 0x4C4;
const TWIM_ENABLE: u32 = TWIM0 + 0x500;
const TWIM_PSEL_SCL: u32 = TWIM0 + 0x508;
const TWIM_PSEL_SDA: u32 = TWIM0 + 0x50C;
const TWIM_FREQUENCY: u32 = TWIM0 + 0x524;
const TWIM_RXD_PTR: u32 = TWIM0 + 0x534;
const TWIM_RXD_MAXCNT: u32 = TWIM0 + 0x538;
const TWIM_TXD_PTR: u32 = TWIM0 + 0x544;
const TWIM_TXD_MAXCNT: u32 = TWIM0 + 0x548;
const TWIM_ADDRESS: u32 = TWIM0 + 0x588;
const SHORTS_LASTTX_STARTRX: u32 = 1 << 7;
const SHORTS_LASTTX_STOP: u32 = 1 << 9;
const SHORTS_LASTRX_STOP: u32 = 1 << 12;

/// TWIS0: the same instance as an I2C slave (nRF52840 PS §6.32).
const TWIS_RESUME: u32 = TWIM0 + 0x020;
const TWIS_PREPARERX: u32 = TWIM0 + 0x030;
const TWIS_PREPARETX: u32 = TWIM0 + 0x034;
const TWIS_STOPPED: u32 = TWIM0 + 0x104;
const TWIS_ERROR: u32 = TWIM0 + 0x124;
const TWIS_WRITE: u32 = TWIM0 + 0x164;
const TWIS_READ: u32 = TWIM0 + 0x168;
const TWIS_SHORTS: u32 = TWIM0 + 0x200; // WRITE_SUSPEND bit 13, READ_SUSPEND bit 14
const TWIS_ERRORSRC: u32 = TWIM0 + 0x4D0;
const TWIS_ENABLE: u32 = TWIM0 + 0x500;
const TWIS_PSEL_SCL: u32 = TWIM0 + 0x508;
const TWIS_PSEL_SDA: u32 = TWIM0 + 0x50C;
const TWIS_RXD_PTR: u32 = TWIM0 + 0x534;
const TWIS_RXD_MAXCNT: u32 = TWIM0 + 0x538;
const TWIS_RXD_AMOUNT: u32 = TWIM0 + 0x53C;
const TWIS_TXD_PTR: u32 = TWIM0 + 0x544;
const TWIS_TXD_MAXCNT: u32 = TWIM0 + 0x548;
const TWIS_TXD_AMOUNT: u32 = TWIM0 + 0x54C;
const TWIS_ADDRESS0: u32 = TWIM0 + 0x588;
const TWIS_CONFIG: u32 = TWIM0 + 0x594;
const TWIS_ORC: u32 = TWIM0 + 0x5C0;
const SLAVE_ADDR: u32 = 0x42;

/// The on-board RGB LED: port 0, active low.
const LEDS: [(u8, u32); 3] = [(b'r', 1 << 26), (b'g', 1 << 30), (b'b', 1 << 6)];
const LEDS_ALL: u32 = (1 << 26) | (1 << 30) | (1 << 6);

const RATES: [(u32, u32); 9] = [
    (9600, 0x0027_5000),
    (19200, 0x004E_A000),
    (38400, 0x009D_5000),
    (57600, 0x00EB_F000),
    (115_200, 0x01D7_E000),
    (230_400, 0x03AF_B000),
    (460_800, 0x075F_7000),
    (921_600, 0x0EBE_DFA4),
    (1_000_000, 0x1000_0000),
];

// ── time: RTC1 at 32768 Hz, 24-bit counter extended by counting overflows ──────────────────────

/// RTC overflows counted (C's `s_wraps`).
static mut WRAPS: u32 = 0;

fn wraps() -> u32 {
    // SAFETY: single-threaded, no interrupts (all disabled at start-up).
    unsafe { read_volatile(&raw const WRAPS) }
}

fn wait_for_event() {
    // SAFETY: WFE only sleeps until an event.
    unsafe { core::arch::asm!("wfe") };
}

/// Services the RTC overflow (also a wake-up source, so it is never missed for long).
fn rtc_service() {
    if rd(RTC1_OVRFLW) != 0 {
        wr(RTC1_OVRFLW, 0);
        let _ = rd(RTC1_OVRFLW);
        wr(NVIC_ICPR0, 1 << RTC1_IRQ);
        // SAFETY: as `wraps`.
        unsafe { write_volatile(&raw mut WRAPS, wraps().wrapping_add(1)) };
    }
}

fn now_ms() -> u32 {
    rtc_service();
    rtc_service(); // an overflow between the two reads: take the wrapped value
    let ticks = u64::from(wraps()) << 24 | u64::from(rd(RTC1_COUNTER));
    ((ticks * 1000) >> 15) as u32
}

/// CPU asleep (WFE) until `ms` have passed; RTC compare and overflow wake it.
fn sleep_ms(ms: u32) {
    let end = now_ms().wrapping_add(ms);
    loop {
        let left = end.wrapping_sub(now_ms());
        if left.cast_signed() <= 0 {
            return;
        }
        let mut ticks = if left > 100_000 {
            100_000 * 32768 / 1000
        } else {
            (left * 32768).div_ceil(1000)
        };
        if ticks < 3 {
            ticks = 3;
        }
        wr(RTC1_COMPARE0, 0);
        let _ = rd(RTC1_COMPARE0);
        wr(NVIC_ICPR0, 1 << RTC1_IRQ);
        wr(RTC1_CC0, (rd(RTC1_COUNTER) + ticks) & 0xFF_FFFF);
        while rd(RTC1_COMPARE0) == 0 && rd(RTC1_OVRFLW) == 0 {
            wait_for_event();
        }
        rtc_service();
    }
}

/// CPU running flat out for `ms` (the same loop as C's: a multiply-add into a volatile).
fn busy_ms(ms: u32) {
    let end = now_ms().wrapping_add(ms);
    let mut sink = 0u32;
    while end.wrapping_sub(now_ms()).cast_signed() > 0 {
        for i in 0..1000u32 {
            // SAFETY: a local; volatile so the loop is not optimised away (C: `volatile sink`).
            unsafe {
                let v = read_volatile(&raw const sink);
                write_volatile(&raw mut sink, v.wrapping_add(i.wrapping_mul(2_654_435_761)));
            }
        }
    }
}

// ── UART ───────────────────────────────────────────────────────────────────────────────────

fn putc(c: u8) {
    wr(UART_TXDRDY, 0);
    wr(UART_TXD, u32::from(c));
    while rd(UART_TXDRDY) == 0 {}
}

fn try_receive() -> Option<u8> {
    if rd(UART_RXDRDY) == 0 {
        return None;
    }
    wr(UART_RXDRDY, 0);
    let _ = rd(UART_RXDRDY);
    wr(NVIC_ICPR0, 1 << UART0_IRQ);
    Some(uart_take())
}

fn echo(bytes: &[u8], rx: &mut ConsoleRx) {
    // At 1 MBd even a single echoed character ties up TX for 10 us.
    // Drain RX during that wait so back-to-back input fits in the software queue.
    for &byte in bytes {
        wr(UART_TXDRDY, 0);
        wr(UART_TXD, u32::from(byte));
        while rd(UART_TXDRDY) == 0 {
            rx.poll(try_receive);
        }
    }
}

fn puts(s: &str) {
    for &b in s.as_bytes() {
        if b == b'\n' {
            putc(b'\r');
        }
        putc(b);
    }
}

fn putu(mut v: u32) {
    let mut b = [0u8; 10];
    let mut i = 10;
    loop {
        i -= 1;
        b[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    for &c in &b[i..] {
        putc(c);
    }
}

fn puthex(v: u32) {
    for s in (0..8).rev() {
        putc(b"0123456789abcdef"[(v >> (s * 4) & 15) as usize]);
    }
}

fn uart_on() {
    wr(UART_ENABLE, 4);
    wr(UART_STARTTX, 1);
    wr(UART_STARTRX, 1);
    uart_timestamps_on();
}

fn uart_off() {
    uart_timestamps_off();
    wr(UART_STOPRX, 1);
    wr(UART_STOPTX, 1);
    wr(UART_ENABLE, 0); // TX pin falls back to the GPIO: output, high = idle line
    wr(UART_RXDRDY, 0);
    wr(NVIC_ICPR0, 1 << UART0_IRQ);
}

// ── helpers ────────────────────────────────────────────────────────────────────────────────

fn leds(mask: u32, on: bool) {
    wr(if on { P0_OUTCLR } else { P0_OUTSET }, mask);
}

// ── I2C bus exerciser ──────────────────────────────────────────────────────────────────────

/// `EasyDMA` buffers (RAM).
static mut TXB: [u8; 8] = [0; 8];
static mut RXB: [u8; 32] = [0; 32];

/// Writes `w` (empty only together with a read), then reads `r.len()` bytes (repeated START).
/// True on ACKs all the way, false on a NACK / error.
fn twim_xfer(addr: u8, w: &[u8], r: &mut [u8]) -> bool {
    let (wn, rn) = (w.len() as u32, r.len() as u32);
    let txb = &raw mut TXB;
    let rxb = &raw mut RXB;
    for (i, &b) in w.iter().take(8).enumerate() {
        // SAFETY: the buffer is ours; no transfer is running.
        unsafe { write_volatile(txb.cast::<u8>().add(i), b) };
    }
    wr(TWIM_ADDRESS, u32::from(addr));
    wr(TWIM_STOPPED, 0);
    wr(TWIM_ERROR, 0);
    wr(TWIM_ERRORSRC, 7);
    wr(TWIM_TXD_PTR, txb as u32);
    wr(TWIM_TXD_MAXCNT, wn);
    wr(TWIM_RXD_PTR, rxb as u32);
    wr(TWIM_RXD_MAXCNT, rn);
    if wn != 0 && rn != 0 {
        wr(TWIM_SHORTS, SHORTS_LASTTX_STARTRX | SHORTS_LASTRX_STOP);
        wr(TWIM_STARTTX, 1);
    } else if wn != 0 {
        wr(TWIM_SHORTS, SHORTS_LASTTX_STOP);
        wr(TWIM_STARTTX, 1);
    } else {
        wr(TWIM_SHORTS, SHORTS_LASTRX_STOP);
        wr(TWIM_STARTRX, 1);
    }
    let end = now_ms().wrapping_add(20);
    while rd(TWIM_STOPPED) == 0 {
        if rd(TWIM_ERROR) != 0 {
            wr(TWIM_ERROR, 0);
            wr(TWIM_STOP, 1); // after an error the STOP is ours to send
        }
        if end.wrapping_sub(now_ms()).cast_signed() <= 0 {
            wr(TWIM_STOP, 1);
            break;
        }
    }
    let ok = rd(TWIM_STOPPED) != 0 && rd(TWIM_ERRORSRC) & 7 == 0;
    for (i, b) in r.iter_mut().take(32).enumerate() {
        // SAFETY: the transfer is over.
        *b = unsafe { read_volatile(rxb.cast::<u8>().add(i)) };
    }
    ok
}

/// Both bus pins: input connected, pull-up, standard 0 / disconnected 1 (open drain); the UART off.
fn pins_for_i2c() {
    uart_off();
    wr(UART_PSEL_TXD, 0xFFFF_FFFF);
    wr(UART_PSEL_RXD, 0xFFFF_FFFF);
    wr(p1_pin_cnf(TX_PIN), (3 << 2) | (6 << 8));
    wr(p1_pin_cnf(RX_PIN), (3 << 2) | (6 << 8));
}

static mut SLAVE_REGS: [u8; 32] = [0; 32];
static mut SLAVE_RX: [u8; 33] = [0; 33];
static mut SLAVE_TX: [u8; 64] = [0; 64];

/// I2C slave at 0x42, with an 8-bit register pointer and optional stretching after addressing.
fn slave(stretch_us: u32) -> ! {
    puts(
        "I2C slave at 0x42 on D6 SCL / D7 SDA (0x00 = A5, 0x01 = reads, 0x10-0x1F read / write, \
         0x80-0xBF = 00 01 02 ...",
    );
    if stretch_us != 0 {
        puts(", SCL stretched ");
        putu(stretch_us);
        puts(" us after the address");
    }
    puts("); the UART stops now (reset to get it back)\n");
    pins_for_i2c();
    timer1_on();
    let regs = &raw mut SLAVE_REGS;
    let rx = &raw mut SLAVE_RX;
    let tx = &raw mut SLAVE_TX;
    // SAFETY (all accesses below): these buffers are this loop's alone; EasyDMA reads / writes them
    // only between PREPARE and the end of a transfer, and the CPU touches them outside of those.
    let reg = |i: u8| unsafe { read_volatile(regs.cast::<u8>().add(usize::from(i))) };
    let set_reg =
        |i: u8, v: u8| unsafe { write_volatile(regs.cast::<u8>().add(usize::from(i)), v) };
    for i in 0..32 {
        set_reg(i, 0);
    }
    set_reg(0, 0xA5);
    let mut ptr: u8 = 0;
    let (mut rx_pending, mut tx_pending) = (false, false);
    wr(TWIS_PSEL_SCL, 32 + TX_PIN);
    wr(TWIS_PSEL_SDA, 32 + RX_PIN);
    wr(TWIS_ADDRESS0, SLAVE_ADDR);
    wr(TWIS_CONFIG, 1);
    wr(TWIS_ORC, 0xFF); // read past the buffer
    wr(TWIS_SHORTS, (1 << 13) | (1 << 14));
    wr(TWIS_RXD_PTR, rx as u32);
    wr(TWIS_RXD_MAXCNT, 33);
    wr(TWIS_TXD_PTR, tx as u32);
    wr(TWIS_TXD_MAXCNT, 64);
    wr(TWIS_ENABLE, 9);
    wr(TWIS_PREPARERX, 1);
    loop {
        if rd(TWIS_WRITE) != 0 {
            // addressed for a write (suspended): the RX buffer is ready
            wr(TWIS_WRITE, 0);
            wr(TWIS_PREPARERX, 1);
            rx_pending = true;
            delay_us(stretch_us);
            wr(TWIS_RESUME, 1);
        }
        let read = rd(TWIS_READ) != 0;
        let stopped = rd(TWIS_STOPPED) != 0;
        if read || stopped {
            if rx_pending {
                // the pointer (+ data) of the write that ended here
                let n = rd(TWIS_RXD_AMOUNT);
                if n != 0 {
                    let rx_at = |k: u32| unsafe { read_volatile(rx.cast::<u8>().add(k as usize)) };
                    ptr = rx_at(0);
                    for k in 1..n {
                        if (0x10..0x20).contains(&ptr) {
                            set_reg(ptr, rx_at(k));
                        }
                        ptr = ptr.wrapping_add(1);
                    }
                }
                rx_pending = false;
            }
            if tx_pending && stopped {
                // the read that ended: the pointer moves on
                ptr = ptr.wrapping_add(rd(TWIS_TXD_AMOUNT) as u8);
                tx_pending = false;
            }
        }
        if read {
            // addressed for a read (suspended): the answer from the pointer
            wr(TWIS_READ, 0);
            set_reg(1, reg(1).wrapping_add(1));
            for k in 0..64u8 {
                let address = ptr.wrapping_add(k);
                let value = match address {
                    0..=0x1F => reg(address),
                    0x80..=0xBF => address - 0x80,
                    _ => 0,
                };
                unsafe { write_volatile(tx.cast::<u8>().add(usize::from(k)), value) };
            }
            wr(TWIS_PREPARETX, 1);
            tx_pending = true;
            delay_us(stretch_us);
            wr(TWIS_RESUME, 1);
        }
        if stopped {
            wr(TWIS_STOPPED, 0);
            wr(TWIS_PREPARERX, 1);
        }
        if rd(TWIS_ERROR) != 0 {
            wr(TWIS_ERROR, 0);
            wr(TWIS_ERRORSRC, rd(TWIS_ERRORSRC)); // write-1-to-clear
            wr(TWIS_PREPARERX, 1);
        }
    }
}

fn exerciser(crossed: bool, khz: u32, long_reads: bool) -> ! {
    puts(if crossed {
        "I2C master on D6 SDA / D7 SCL (crossed), "
    } else {
        "I2C master on D6 SCL / D7 SDA, "
    });
    putu(khz);
    puts(if long_reads {
        " kHz, long reads too; the UART stops now (reset to get it back)\n"
    } else {
        " kHz; the UART stops now (reset to get it back)\n"
    });
    pins_for_i2c();
    wr(TWIM_PSEL_SCL, 32 + if crossed { RX_PIN } else { TX_PIN });
    wr(TWIM_PSEL_SDA, 32 + if crossed { TX_PIN } else { RX_PIN });
    wr(
        TWIM_FREQUENCY,
        if khz == 400 { 0x0640_0000 } else { 0x0198_0000 },
    );
    wr(TWIM_ENABLE, 6);
    let mut r = [0u8; 32];
    loop {
        leds(1 << 30, true); // green while the bus is busy
        for a in 0x08..=0x77u8 {
            if !twim_xfer(a, &[], &mut r[..1]) {
                continue;
            }
            if (0x44..=0x46).contains(&a) {
                twim_xfer(a, &[0xFD], &mut []);
                busy_ms(10);
                twim_xfer(a, &[], &mut r[..6]);
            } else if a == 0x38 {
                twim_xfer(a, &[0xAC, 0x33, 0x00], &mut []);
                busy_ms(80);
                twim_xfer(a, &[], &mut r[..7]);
            } else if a == 0x68 {
                twim_xfer(a, &[0x00], &mut r[..7]);
            } else if a == 0x76 || a == 0x77 {
                twim_xfer(a, &[0x00], &mut r[..1]); // BMP3xx chip id
                twim_xfer(a, &[0xD0], &mut r[..1]); // BMP280 / BME280 chip id
                if r[0] == 0x58 || r[0] == 0x60 {
                    // calibration, a forced measurement, its data
                    twim_xfer(a, &[0x88], &mut r[..24]);
                    twim_xfer(a, &[0xF4, 0x25], &mut []);
                    busy_ms(10);
                    twim_xfer(a, &[0xF7], &mut r[..6]);
                }
            } else if a == 0x36 {
                twim_xfer(a, &[0x08], &mut r[..2]);
                twim_xfer(a, &[0x02], &mut r[..2]);
            } else if (0x40..=0x4F).contains(&a) {
                // INA219 / INA226: config, shunt, bus
                twim_xfer(a, &[0x00], &mut r[..2]);
                twim_xfer(a, &[0x01], &mut r[..2]);
                twim_xfer(a, &[0x02], &mut r[..2]);
            } else {
                twim_xfer(a, &[0x00], &mut r[..2]);
            }
            if long_reads {
                for length in [1, 2, 7, 16, 32] {
                    twim_xfer(a, &[0], &mut r[..length]);
                }
            }
        }
        leds(1 << 30, false);
        sleep_ms(2000);
    }
}

// ── display test picture ─────────────────────────────────────────────────────────────────────

fn disp_run(frames: u32) {
    puts("disp ");
    putu(frames);
    puts(" frames\n");
    let mut buf = [0u8; dispenc::PACKET_MAX];
    for n in 0..frames {
        dispenc::frame(n as u16, &mut buf, |p| {
            for &b in p {
                putc(b); // raw: no CR insertion
            }
        });
        sleep_ms(100);
    }
    puts("disp done\n");
}

// ── panel (panel.rs): the Mate's display view draws the frames and sends the keys back ──────

static mut SESSION: Session = Session::new();
const RX_RING_LEN: usize = 1024;
static mut RX_RING: [u8; RX_RING_LEN] = [0; RX_RING_LEN];
static RX_HEAD: AtomicUsize = AtomicUsize::new(0);
static RX_TAIL: AtomicUsize = AtomicUsize::new(0);

/// Drains the six-byte FIFO while the pattern loop draws and encodes its frames.
extern "C" fn panel_uart_irq() {
    while rd(UART_RXDRDY) != 0 {
        wr(UART_RXDRDY, 0);
        let _ = rd(UART_RXDRDY);
        let b = uart_take();
        let head = RX_HEAD.load(Ordering::Relaxed);
        let next = (head + 1) % RX_RING_LEN;
        if next != RX_TAIL.load(Ordering::Acquire) {
            // SAFETY: this IRQ is the sole producer. The consumer released this slot.
            unsafe { write_volatile((&raw mut RX_RING).cast::<u8>().add(head), b) };
            RX_HEAD.store(next, Ordering::Release);
        }
    }
}

fn panel_read_input(g: &mut Session) {
    let mut tail = RX_TAIL.load(Ordering::Relaxed);
    let head = RX_HEAD.load(Ordering::Acquire);
    while tail != head {
        // SAFETY: the IRQ published this slot. It cannot write to it again until we release it.
        let b = unsafe { read_volatile((&raw const RX_RING).cast::<u8>().add(tail)) };
        tail = (tail + 1) % RX_RING_LEN;
        RX_TAIL.store(tail, Ordering::Release);
        g.rx_byte(b);
    }
}

fn panel_tx_byte(b: u8) {
    wr(UART_TXDRDY, 0);
    wr(UART_TXD, u32::from(b));
    while rd(UART_TXDRDY) == 0 {}
}

fn panel_run() {
    puts("panel: the Mate display shows the pattern menu (Ctrl-C or a UART command ends)\n");
    // SAFETY: the console is single-threaded; SESSION is this firmware's only Session.
    let session_ptr: *mut Session = &raw mut SESSION;
    let g = unsafe { &mut *session_ptr };
    g.init(now_ms() | 1);
    g.set_rx_poll(Some(panel_read_input));
    RX_HEAD.store(0, Ordering::Relaxed);
    RX_TAIL.store(0, Ordering::Relaxed);
    let old_vtor = rd(SCB_VTOR);
    wr(SCB_VTOR, (&raw const VECTORS) as u32);
    // SAFETY: synchronize the vector base change before enabling the IRQ.
    unsafe { core::arch::asm!("dsb", "isb") };
    wr(NVIC_ISER0, 1 << UART0_IRQ);
    let mut buf = [0u8; dispenc::PACKET_MAX];
    while !g.done() {
        panel_read_input(g);
        if g.done() {
            break;
        }
        g.tick(now_ms());
        if g.dirty() {
            g.draw();
            panel_read_input(g);
            if g.done() {
                break;
            }
            if g.dirty {
                g.draw();
            }
            let _ = g.send(&mut buf, |p| {
                for &b in p {
                    panel_tx_byte(b);
                }
            });
        }
    }
    wr(NVIC_ICER0, 1 << UART0_IRQ);
    wr(SCB_VTOR, old_vtor);
    // SAFETY: synchronize the vector base change before returning to the console.
    unsafe { core::arch::asm!("dsb", "isb") };
    puts("panel done\n");
}

// ── commands ─────────────────────────────────────────────────────────────────────────────────

fn help() {
    puts(
        "power:  busy <ms> | sleep <ms> | pulse <on_ms> <off_ms> <count> [led] | off\n\
         \x20       led r|g|b|all on|off\n\
         uart:   burst <n> | baud <rate> | echo <text> | clock xtal|rc\n\
         \x20       rxtest <n> (expects n lines rx <i>/<n> <pattern> <crc8> from the Mate, counts them)\n\
         \x20       rxstat [clear] (receive counters + the last 64 bytes with errors and times)\n\
         pwm:    pwm <hz> [duty%] [d6|d7|both] [seconds] (square wave on D6 / D7, UART off meanwhile)\n\
         disp:   disp [n] (n frames of a test picture in the Mate display protocol, default 10)\n\
         \x20       panel (pattern menu in the Mate display view)\n\
         info:   help | info | uptime | temp\n\
         i2c:    i2c [100|400] [long] (D6 / D7 become an I2C master scanning + reading the bus every 2 s,\n\
         \x20       until reset; long = also reads of 1, 2, 7, 16, 32 bytes),\n\
         \x20       i2cx [100|400] [long] (the same with SDA on D6, SCL on D7: a bus wired the other way round)\n\
         \x20       i2cs [stretch <us>] (an I2C slave at 0x42 on D6 SCL / D7 SDA for the Mate's master, until reset)\n\
         idle = CPU asleep with the UART receiver on\n",
    );
}

/// Bytes as text (the line holds printable ASCII only).
fn text(b: &[u8]) -> &str {
    core::str::from_utf8(b).unwrap_or("")
}

#[allow(clippy::too_many_lines, reason = "one command table, as C's cmd()")]
fn cmd(line: &[u8]) {
    let skip = line.iter().take_while(|&&c| c == b' ').count();
    let line = &line[skip..];
    if line.is_empty() {
        return;
    }
    if line == b"help" {
        help();
    } else if line == b"info" {
        puts("XIAO test console, nRF52840, device id ");
        puthex(rd(FICR_DEVICEID1));
        puthex(rd(FICR_DEVICEID0));
        puts(", UART on D6/D7, clock ");
        puts(clock_name());
    } else if line == b"uptime" {
        let ms = now_ms();
        puts("uptime ");
        putu(ms / 1000);
        putc(b'.');
        putc(b'0' + (ms / 100 % 10) as u8);
        putc(b'0' + (ms / 10 % 10) as u8);
        putc(b'0' + (ms % 10) as u8);
        puts(" s\n");
    } else if line == b"temp" {
        wr(TEMP_DATARDY, 0);
        wr(TEMP_START, 1);
        while rd(TEMP_DATARDY) == 0 {}
        let mut q = rd(TEMP_VALUE) as i32; // 0.25 °C steps
        puts("die temperature ");
        if q < 0 {
            putc(b'-');
            q = -q;
        }
        putu(q as u32 / 4);
        putc(b'.');
        putu((q % 4) as u32 * 25);
        puts(" C\n");
    } else if let Some(mut a) = word(line, "led") {
        let mut mask = 0;
        if let Some(rest) = word(a, "all") {
            mask = LEDS_ALL;
            a = rest;
        } else {
            for &(name, bit) in &LEDS {
                if a.first() == Some(&name) && (a.get(1) == Some(&b' ') || a.len() == 1) {
                    mask = bit;
                    a = word(a, text(&[name])).unwrap_or(a);
                }
            }
        }
        if mask != 0 && (a == b"on" || a == b"off") {
            leds(mask, a == b"on");
            puts("ok\n");
        } else {
            puts("usage: led r|g|b|all on|off\n");
        }
    } else if let Some(x) = word(line, "busy").and_then(|mut a| parse_u32(&mut a)) {
        puts("busy ");
        putu(x);
        puts(" ms\n");
        busy_ms(x);
        puts("done\n");
    } else if let Some(x) = word(line, "sleep").and_then(|mut a| parse_u32(&mut a)) {
        puts("sleeping ");
        putu(x);
        puts(" ms (UART off)\n");
        uart_off();
        sleep_ms(x);
        uart_on();
        puts("awake\n");
    } else if let Some((x, y, z, rest)) = word(line, "pulse").and_then(|mut a| {
        let x = parse_u32(&mut a)?;
        let y = parse_u32(&mut a)?;
        let z = parse_u32(&mut a)?;
        Some((x, y, z, a))
    }) {
        let led = rest == b"led";
        puts("pulse: ");
        putu(x);
        puts(" ms busy");
        puts(if led { " + LEDs / " } else { " / " });
        putu(y);
        puts(" ms sleep, x");
        putu(z);
        puts(", duty ");
        let sum = x.wrapping_add(y);
        putu(
            x.wrapping_mul(1000)
                .wrapping_add(sum / 2)
                .checked_div(sum)
                .map_or(0, |d| d / 10),
        );
        puts(" %\n");
        uart_off();
        for _ in 0..z {
            leds(LEDS_ALL, led);
            busy_ms(x);
            leds(LEDS_ALL, false);
            sleep_ms(y);
        }
        uart_on();
        puts("done\n");
    } else if line == b"off" {
        puts("System OFF, send any character to wake\n");
        leds(LEDS_ALL, false);
        uart_off();
        wr(p1_pin_cnf(RX_PIN), (3 << 16) | (3 << 2)); // input, pull-up, SENSE low: a start bit wakes
        wr(POWER_SYSTEMOFF, 1);
        loop {
            wait_for_event();
        }
    } else if let Some(x) = word(line, "burst").and_then(|mut a| parse_u32(&mut a)) {
        for i in 1..=x {
            puts("burst ");
            putu(i);
            putc(b'/');
            putu(x);
            puts(" 0123456789abcdefghijklmnopqrstuvwxyz\n");
        }
    } else if let Some(x) = word(line, "baud").and_then(|mut a| parse_u32(&mut a)) {
        if let Some(&(_, reg)) = RATES.iter().find(|&&(b, _)| b == x) {
            puts("switching to ");
            putu(x);
            puts(" Bd\n");
            sleep_ms(20); // let the line go out at the old rate
            wr(UART_BAUDRATE, reg);
            // Beacon at the new rate until a character arrives (max 15 s): gives the Mate's
            // auto-baud traffic to measure. Garbage received at the old rate is dropped.
            wr(UART_RXDRDY, 0);
            for _ in 0..30 {
                puts("now at ");
                putu(x);
                puts(" Bd, press Enter\n");
                let end = now_ms().wrapping_add(500);
                while rd(UART_RXDRDY) == 0 && end.wrapping_sub(now_ms()).cast_signed() > 0 {
                    busy_ms(5);
                }
                if rd(UART_RXDRDY) != 0 {
                    wr(UART_RXDRDY, 0);
                    let _ = uart_take();
                    wr(NVIC_ICPR0, 1 << UART0_IRQ); // else the next RX never wakes the idle WFE
                    break;
                }
            }
            return;
        }
        puts("rates: 9600 19200 38400 57600 115200 230400 460800 921600 1000000\n");
    } else if line == b"disp" {
        disp_run(10);
    } else if let Some(x) = word(line, "disp")
        .and_then(|mut a| parse_u32(&mut a))
        .filter(|&x| x > 0 && x < 100_000)
    {
        disp_run(x);
    } else if line == b"panel" {
        panel_run();
    } else if let Some((khz, long)) = word(line, "i2c").and_then(i2c_args) {
        exerciser(false, khz, long);
    } else if let Some((khz, long)) = word(line, "i2cx").and_then(i2c_args) {
        exerciser(true, khz, long);
    } else if let Some(a) = word(line, "i2cs") {
        let stretch = if a.is_empty() {
            Some(0)
        } else {
            word(a, "stretch").and_then(|mut rest| {
                parse_u32(&mut rest).filter(|&us| rest.is_empty() && us <= 1_000_000)
            })
        };
        if let Some(us) = stretch {
            slave(us);
        }
        puts("usage: i2cs [stretch <us>]\n");
    } else if let Some(a) = word(line, "clock").filter(|&a| a == b"xtal" || a == b"rc") {
        clock(a == b"xtal");
    } else if let Some(n) = word(line, "rxtest")
        .and_then(|mut a| parse_u32(&mut a).filter(|n| a.is_empty() && (1..=250).contains(n)))
    {
        rxtest(n);
    } else if let Some(a) = word(line, "rxstat").filter(|&a| a.is_empty() || a == b"clear") {
        if a.is_empty() {
            rxstat_print();
        } else {
            rxstat_clear();
            puts("rxstat cleared\n");
        }
    } else if let Some(a) = word(line, "pwm") {
        pwm(a);
    } else if let Some(a) = word(line, "echo") {
        puts(text(a));
        puts("\n");
    } else {
        puts("unknown command '");
        puts(text(line));
        puts("', try help\n");
    }
}

/// What the Mate reports for this board: printed in the banner, found in flash over SWD too —
/// NUL-terminated there, as C's string (the probe takes printable characters up to a NUL / CR / LF).
#[used]
static FWID: &str = concat!("FW-ID: xiao-console-rs ", env!("CONSOLE_VERSION"), "\0");

fn main() -> ! {
    // Started by the bootloader: whatever interrupt it left enabled would be forwarded (MBR →
    // SoftDevice) to this image. The ordinary console uses SEVONPEND to wake WFE.
    // Only the panel sequence enables a UART IRQ, with their own vector table.
    wr(NVIC_ICER0, 0xFFFF_FFFF);
    wr(NVIC_ICER1, 0xFFFF_FFFF);
    let reset_reason = rd(POWER_RESETREAS);
    wr(POWER_RESETREAS, reset_reason); // write-1-to-clear

    for &(_, bit) in &LEDS {
        wr(P0_OUTSET, bit); // off
        wr(P0_DIRSET, bit);
    }
    wr(CLOCK_LFCLKSRC, 0); // LFRC
    wr(CLOCK_LFCLKSTART, 1);
    wr(RTC1_PRESCALER, 0); // 32768 Hz
    wr(RTC1_EVTENSET, (1 << 16) | (1 << 1)); // COMPARE0, OVRFLW
    wr(RTC1_INTENSET, (1 << 16) | (1 << 1)); // pending in the NVIC (not enabled) → WFE wake-up
    wr(RTC1_START, 1);
    wr(SCB_SCR, rd(SCB_SCR) | SCR_SEVONPEND);

    wr(P1_OUTSET, 1 << TX_PIN); // idle high also while the UART is off
    wr(P1_DIRSET, 1 << TX_PIN);
    wr(p1_pin_cnf(RX_PIN), 3 << 2); // input, pull-up
    wr(UART_PSEL_TXD, 32 + TX_PIN);
    wr(UART_PSEL_RXD, 32 + RX_PIN);
    wr(UART_BAUDRATE, 0x01D7_E000); // 115200
    wr(UART_INTENSET, 1 << 2); // RXDRDY pending → WFE wake-up
    rxstat_clear();
    uart_on();

    puts(if reset_reason & RESETREAS_OFF != 0 {
        "\nXIAO woke from System OFF\n"
    } else {
        "\nXIAO test console\n"
    });
    // SAFETY: a read of our own static (`#[used]` keeps it in flash for the Mate's SWD probe).
    let fwid = unsafe { read_volatile(&raw const FWID) };
    puts(fwid.trim_end_matches('\0'));
    puts("\n");
    puts("type help\nxiao> ");
    let mut line = [0u8; 80];
    let mut n = 0usize;
    let mut rx = ConsoleRx::new();
    loop {
        let c = loop {
            if let Some(c) = rx.pop().or_else(try_receive) {
                break c;
            }
            // idle: CPU asleep until a character (or an RTC overflow) arrives
            wait_for_event();
            rtc_service();
        };
        if c == b'\r' || c == b'\n' {
            if c == b'\n' && n == 0 {
                continue; // LF after CR
            }
            puts("\n");
            cmd(&line[..n]);
            n = 0;
            puts("xiao> ");
        } else if c == 8 || c == 127 {
            if n != 0 {
                n -= 1;
                echo(b"\x08 \x08", &mut rx);
            }
        } else if (32..127).contains(&c) && n < line.len() - 1 {
            line[n] = c;
            n += 1;
            echo(&[c], &mut rx);
        }
    }
}

// ── start-up ─────────────────────────────────────────────────────────────────────────────────

unsafe extern "C" {
    static _estack: u32;
    static mut _sbss: u32;
    static mut _ebss: u32;
    static mut _sdata: u32;
    static mut _edata: u32;
    static _sidata: u32;
}

/// Zeroes `.bss`, copies `.data` (C left `.bss` as it was and zeroed its one counter by hand),
/// then runs [`main`].
#[unsafe(no_mangle)]
extern "C" fn reset_handler() -> ! {
    // SAFETY: the linker script's symbols bound the RAM sections; nothing has used them yet.
    unsafe {
        let mut p = &raw mut _sbss;
        while p < &raw mut _ebss {
            write_volatile(p, 0);
            p = p.add(1);
        }
        let (mut d, mut s) = (&raw mut _sdata, &raw const _sidata);
        while d < &raw mut _edata {
            write_volatile(d, read_volatile(s));
            d = d.add(1);
            s = s.add(1);
        }
    }
    main()
}

/// Startup vectors and the UART handler used while the panel sequence runs.
#[repr(C, align(256))]
struct Vectors([*const (); 16 + UART0_IRQ as usize + 1]);
// SAFETY: read-only addresses.
unsafe impl Sync for Vectors {}

#[unsafe(link_section = ".vectors")]
#[used]
static VECTORS: Vectors = {
    let mut vectors = [core::ptr::null(); 16 + UART0_IRQ as usize + 1];
    vectors[0] = (&raw const _estack).cast();
    vectors[1] = reset_handler as *const ();
    vectors[16 + UART0_IRQ as usize] = panel_uart_irq as *const ();
    Vectors(vectors)
};

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    loop {
        wait_for_event();
    }
}
