use super::*;
use xiao_console_rs::{Pwm, PwmPin, RX_ENTRIES, RxEntry, RxStat, rx_line};

const CLOCK_HFCLKSTART: u32 = 0x4000_0000;
const CLOCK_HFCLKSTOP: u32 = 0x4000_0004;
const CLOCK_HFCLKSTARTED: u32 = 0x4000_0100;
const CLOCK_HFCLKSTAT: u32 = 0x4000_040C;
const UART_ERRORSRC: u32 = UART0 + 0x480;
const TIMER1: u32 = 0x4000_9000;
const TIMER2: u32 = 0x4000_A000;
const TIMER_START: u32 = 0;
const TIMER_STOP: u32 = 4;
const TIMER_CLEAR: u32 = 0x00C;
const TIMER_CAPTURE: u32 = 0x040;
const TIMER_COMPARE: u32 = 0x140;
const TIMER_SHORTS: u32 = 0x200;
const TIMER_MODE: u32 = 0x504;
const TIMER_BITMODE: u32 = 0x508;
const TIMER_PRESCALER: u32 = 0x510;
const TIMER_CC: u32 = 0x540;
const PPI_ENABLE: u32 = 0x4001_F504;
const PPI_DISABLE: u32 = 0x4001_F508;
const PPI_EEP: u32 = 0x4001_F510;
const PPI_TEP: u32 = 0x4001_F514;
const GPIOTE_SET: u32 = 0x4000_6030;
const GPIOTE_CLR: u32 = 0x4000_6060;
const GPIOTE_CONFIG: u32 = 0x4000_6510;

#[used]
#[unsafe(link_section = ".rxstat")]
static mut RX_STAT: RxStat = RxStat::EMPTY;
static mut XTAL: bool = false;

fn ppi(channel: u32, event: u32, task: u32) {
    wr(PPI_EEP + 8 * channel, event);
    wr(PPI_TEP + 8 * channel, task);
}

fn timer_setup(timer: u32, prescaler: u32) {
    wr(timer + TIMER_MODE, 0);
    wr(timer + TIMER_BITMODE, 3); // 32 bits
    wr(timer + TIMER_PRESCALER, prescaler);
}

pub fn timer1_on() {
    timer_setup(TIMER1, 4); // 16 MHz / 16 = 1 MHz
    wr(TIMER1 + TIMER_START, 1);
}

fn timer_us() -> u32 {
    wr(TIMER1 + TIMER_CAPTURE, 1);
    rd(TIMER1 + TIMER_CC)
}

pub fn delay_us(us: u32) {
    let start = timer_us();
    while timer_us().wrapping_sub(start) < us {}
}

pub fn uart_timestamps_on() {
    timer1_on();
    ppi(0, UART_RXDRDY, TIMER1 + TIMER_CAPTURE + 4);
    wr(PPI_ENABLE, 1);
}

pub fn uart_timestamps_off() {
    wr(PPI_DISABLE, 1);
    wr(TIMER1 + TIMER_STOP, 1);
}

pub fn rxstat_clear() {
    // SAFETY: this firmware is single-threaded. SWD can inspect this memory asynchronously.
    unsafe { write_volatile(&raw mut RX_STAT, RxStat::EMPTY) };
}

fn rx_total() -> u32 {
    // SAFETY: see rxstat_clear.
    unsafe { read_volatile(&raw const RX_STAT.total) }
}

fn rx_errors() -> [u32; 4] {
    // SAFETY: see rxstat_clear.
    unsafe { read_volatile(&raw const RX_STAT.errors) }
}

#[inline(always)]
pub fn uart_take() -> u8 {
    let read_us = timer_us();
    let arrive_us = rd(TIMER1 + TIMER_CC + 4);
    let byte = rd(UART_RXD) as u8;
    let error = rd(UART_ERRORSRC) & 15;
    wr(UART_ERRORSRC, error); // write-1-to-clear
    let total = rx_total();
    let entry = RxEntry {
        read_us,
        arrive_us,
        byte,
        error: error as u8,
        pad: [0; 2],
    };
    // SAFETY: see rxstat_clear. The remainder is always a valid ring index.
    unsafe {
        let ring = (&raw mut RX_STAT.ring).cast::<RxEntry>();
        write_volatile(ring.add(total as usize % RX_ENTRIES), entry);
        write_volatile(&raw mut RX_STAT.total, total.wrapping_add(1));
        for bit in 0..4 {
            let counter = (&raw mut RX_STAT.errors).cast::<u32>().add(bit);
            write_volatile(
                counter,
                read_volatile(counter).wrapping_add((error >> bit) & 1),
            );
        }
    }
    byte
}

pub fn rxstat_print() {
    let total = rx_total();
    let n = total.min(RX_ENTRIES as u32);
    puts("rxstat: ");
    putu(total);
    for (label, count) in [" bytes, ovr=", " par=", " frm=", " brk="]
        .into_iter()
        .zip(rx_errors())
    {
        puts(label);
        putu(count);
    }
    puts(" (last ");
    putu(n);
    puts(", oldest first: byte err read_us arrive_us; at 0x2003E000)\n");
    let hex = b"0123456789abcdef";
    for i in total - n..total {
        // SAFETY: see rxstat_clear. The remainder is always a valid ring index.
        let entry = unsafe {
            read_volatile(
                (&raw const RX_STAT.ring)
                    .cast::<RxEntry>()
                    .add(i as usize % RX_ENTRIES),
            )
        };
        putu(i);
        putc(b' ');
        putc(hex[usize::from(entry.byte >> 4)]);
        putc(hex[usize::from(entry.byte & 15)]);
        for value in [u32::from(entry.error), entry.read_us, entry.arrive_us] {
            putc(b' ');
            putu(value);
        }
        puts("\n");
    }
}

pub fn rxtest(n: u32) {
    static mut BUFFER: [u8; 16_384] = [0; 16_384];
    // SAFETY: this function is called serially from cmd, with interrupts disabled.
    let buffer_ptr = &raw mut BUFFER;
    let buffer = unsafe { &mut *buffer_ptr };
    puts("rxtest: ready, ");
    putu(n);
    puts(" lines\n");
    let before = rx_errors();
    let (mut length, mut lines, mut spin) = (0, 0, 0u32);
    let (mut seen, mut last_ms, mut got) = (rx_total(), now_ms(), false);
    loop {
        if rd(UART_RXDRDY) != 0 {
            wr(UART_RXDRDY, 0);
            wr(NVIC_ICPR0, 1 << UART0_IRQ);
            let byte = uart_take();
            if length < buffer.len() {
                buffer[length] = byte;
                length += 1;
            }
            if byte == b'\n' {
                lines += 1;
                if lines >= n {
                    break;
                }
            }
        } else {
            spin = spin.wrapping_add(1);
            if spin & 0x3FFF == 0 {
                let total = rx_total();
                if total != seen {
                    seen = total;
                    last_ms = now_ms();
                    got = true;
                } else if now_ms().wrapping_sub(last_ms) > if got { 2000 } else { 5000 } {
                    break;
                }
            }
        }
    }

    // Defer CRC and line checking until RX finishes so the six-byte FIFO can keep up.
    let (mut ok, mut bad, mut last) = (0, 0, 0);
    let mut line = [0u8; 95];
    let mut used = 0;
    for &byte in &buffer[..length] {
        if byte == b'\n' {
            if used != 0 {
                if let Some(i) = rx_line(&line[..used], n).filter(|&i| i > last && i <= n) {
                    ok += 1;
                    last = i;
                } else {
                    bad += 1;
                }
            }
            used = 0;
        } else if byte != b'\r' && used < line.len() {
            line[used] = byte;
            used += 1;
        }
    }
    let errors = rx_errors();
    puts("rxtest: ");
    putu(ok);
    putc(b'/');
    putu(n);
    puts(" lines, ");
    putu(bad);
    puts(" bad, ");
    putu(n.saturating_sub(ok + bad));
    puts(" lost, errors ovr=");
    putu(errors[0].wrapping_sub(before[0]));
    puts(" frm=");
    putu(errors[2].wrapping_sub(before[2]));
    puts(" par/brk=");
    putu(
        errors[1]
            .wrapping_sub(before[1])
            .wrapping_add(errors[3].wrapping_sub(before[3])),
    );
    puts("\n");
}

pub fn clock_name() -> &'static str {
    if rd(CLOCK_HFCLKSTAT) & 1 != 0 {
        "xtal (HFXO)\n"
    } else {
        "rc (HFINT)\n"
    }
}

fn hfclk(xtal: bool) {
    if xtal {
        wr(CLOCK_HFCLKSTARTED, 0);
        wr(CLOCK_HFCLKSTART, 1);
        let end = now_ms().wrapping_add(100);
        while rd(CLOCK_HFCLKSTARTED) == 0 && end.wrapping_sub(now_ms()).cast_signed() > 0 {}
    } else {
        wr(CLOCK_HFCLKSTOP, 1); // the UART still requests HFINT
    }
    // SAFETY: single-threaded, interrupts disabled.
    unsafe { write_volatile(&raw mut XTAL, xtal) };
}

pub fn clock(xtal: bool) {
    hfclk(xtal);
    puts(if xtal {
        "clock: xtal (HFXO)\n"
    } else {
        "clock: rc (HFINT)\n"
    });
}

pub fn pwm(args: &[u8]) {
    let Some(pwm) = Pwm::parse(args) else {
        puts("usage: pwm <hz 1-1000000> [duty 1-99] [d6|d7|both] [seconds 1-3600, default 5]\n");
        return;
    };
    let (compare, d7_high) = pwm.timer();
    // SAFETY: single-threaded, interrupts disabled.
    let was_xtal = unsafe { read_volatile(&raw const XTAL) };
    puts("pwm: ");
    putu(pwm.hz);
    puts(" Hz, ");
    putu(pwm.duty);
    puts(" %, ");
    puts(match pwm.pin {
        PwmPin::D6 => "D6",
        PwmPin::D7 => "D7",
        PwmPin::Both => "D6 + D7 (D7 a quarter period later)",
    });
    puts(", ");
    putu(pwm.secs);
    puts(" s; the UART is off meanwhile\n");
    sleep_ms(3); // let the last character out
    uart_off();
    hfclk(true);
    timer_setup(TIMER2, 0);
    wr(TIMER2 + TIMER_SHORTS, 1); // COMPARE0 -> CLEAR
    for (i, ticks) in compare.into_iter().enumerate() {
        wr(TIMER2 + TIMER_CC + 4 * i as u32, ticks);
        wr(TIMER2 + TIMER_COMPARE + 4 * i as u32, 0);
    }
    let mut channels = 0;
    for (i, pin, start_high, enabled) in [
        (0, TX_PIN, true, pwm.pin != PwmPin::D7),
        (1, RX_PIN, d7_high, pwm.pin != PwmPin::D6),
    ] {
        if enabled {
            // GPIOTE task mode, port 1, with the level at count zero.
            wr(
                GPIOTE_CONFIG + 4 * i,
                3 | (pin << 8) | (1 << 13) | (u32::from(start_high) << 20),
            );
            ppi(
                1 + 2 * i,
                TIMER2 + TIMER_COMPARE + 8 * i,
                GPIOTE_SET + 4 * i,
            );
            ppi(
                2 + 2 * i,
                TIMER2 + TIMER_COMPARE + 8 * i + 4,
                GPIOTE_CLR + 4 * i,
            );
            channels |= 3 << (1 + 2 * i);
        }
    }
    wr(PPI_ENABLE, channels);
    wr(TIMER2 + TIMER_CLEAR, 1);
    wr(TIMER2 + TIMER_START, 1);
    sleep_ms(pwm.secs * 1000);
    wr(TIMER2 + TIMER_STOP, 1);
    wr(PPI_DISABLE, channels);
    wr(TIMER2 + TIMER_SHORTS, 0);
    wr(GPIOTE_CONFIG, 0);
    wr(GPIOTE_CONFIG + 4, 0);
    hfclk(was_xtal);
    wr(P1_OUTSET, 1 << TX_PIN);
    wr(P1_DIRSET, 1 << TX_PIN);
    wr(p1_pin_cnf(RX_PIN), 3 << 2);
    uart_on();
    puts("pwm done\n");
}
