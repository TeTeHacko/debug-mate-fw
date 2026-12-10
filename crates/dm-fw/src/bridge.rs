//! UART bridge: CDC-ACM ↔ UART1 (TX GPIO43, RX GPIO44, mux GPIO48: low = XIAO, high = Grove) — the
//! Rust counterpart of `main/bridge.c`.
//!
//! **RX goes through UHCI + GDMA into a ring in internal RAM** ([`RX_RING`] bytes). Flash erases
//! and writes (OTA, settings) run with interrupts disabled for up to ~45 ms per sector, so an
//! interrupt-driven RX (the C firmware's IRAM ISR) would lose data once the 128-byte FIFO fills
//! (1.4 ms at 921600 Bd); the DMA keeps filling the ring without the CPU. 32 KB covers a sector
//! erase at 5 Mbaud (~23 KB). A task drains the ring every millisecond into the monitor, the
//! scrollback (PSRAM) and the CDC port; if the ring ever fills, the DMA stops, the task counts an
//! overrun and restarts it.
//!
//! Auto-baud: RMT RX on the same RX pin (the GPIO matrix feeds both) captures pulse widths at 25 ns
//! while the target talks; `dm_core::uartlog::autobaud_from_pulses` finds the bit time (the UART's
//! own autobaud counters do not work with an external signal on the S3 — verified on HW in C).
//!
//! Self-setup (`dm_core::rxsense`): bytes that are mostly neither text nor display
//! packets start an auto-baud by themselves; the display protocol and text after it go to the UI
//! ([`sense_take`]), which switches the port's view.
//!
//! TX (host → target) goes through a pipe that the CDC port and EP0 `UART_TX` feed.
//! Line coding from the host sets the baud rate (`dm_core::bridge::HostBaud`), the 1200 bps touch
//! reboots into the ROM bootloader (`dm_core::bridge::Touch`).

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use core::sync::atomic::AtomicU8;
use dm_core::bridge::{HostBaud, Monitor, Touch};
use dm_core::uartlog::{Line, Scrollback};
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::pipe::Pipe;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use embassy_usb::class::cdc_acm::{CdcAcmClass, ControlChanged, Receiver, Sender};
use esp_hal::Async;
use esp_hal::dma::DmaRxStreamBuf;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::peripherals::{DMA_CH0, GPIO43, GPIO44, GPIO48, RMT, UART1, UHCI0};
use esp_hal::rmt::{Channel, PulseCode, Rmt, Rx, RxChannelConfig, RxChannelCreator};
use esp_hal::time::Rate;
use esp_hal::uart::uhci::{Uhci, UhciDmaRxTransfer, UhciRx};
use esp_hal::uart::{ClockSource, Config, Uart, UartTx};
use static_cell::StaticCell;

use crate::usb::{REBOOT, UsbDriver};

/// The DMA ring for received bytes (internal RAM).
const RX_RING: usize = 32 * 1024;
/// Bytes per DMA descriptor. Data becomes visible to the CPU only when the DMA closes a descriptor
/// — full, or at an EOF, which UHCI raises when the RX line goes idle (the UART's RX timeout). An
/// EOF closes the descriptor however little it holds, so small descriptors (64 × 512 B) keep a
/// chatty target's short bursts from eating the ring 4 KB at a time.
const RX_CHUNK: usize = 512;
/// Scrollback lines in PSRAM (× 104 B ≈ 2 MB), as the C firmware.
const SB_LINES: usize = 20_000;
/// Host → target bytes waiting for the UART.
const TX_PIPE: usize = 1024;
/// Full-speed CDC packet.
const PACKET: usize = 64;
/// Auto-baud: enough pulses for a stable average (~10 text characters) …
const AB_PULSES: usize = 600;
/// … within this time.
const AB_TIMEOUT_MS: u64 = 5000;
/// RMT tick: 25 ns (921600 Bd = 43 ticks per bit).
const AB_RES_HZ: u32 = 40_000_000;
/// A capture ends after 800 µs of a constant level (idle between characters / lines).
const AB_IDLE_TICKS: u16 = 32_000;

/// Auto-baud state on the wire (`bridge_autobaud_state_t`).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum AbState {
    Idle = 0,
    Running = 1,
    Ok = 2,
    Failed = 3,
}

type Shared<T> = Mutex<CriticalSectionRawMutex, RefCell<T>>;

struct Log {
    monitor: Monitor,
    scrollback: Option<Scrollback<'static>>,
}

static LOG: Shared<Log> = Mutex::new(RefCell::new(Log {
    monitor: Monitor::new(),
    scrollback: None,
}));
static MUX: Shared<Option<Output<'static>>> = Mutex::new(RefCell::new(None));
static TX: Pipe<CriticalSectionRawMutex, TX_PIPE> = Pipe::new();
static BAUD_REQ: Signal<CriticalSectionRawMutex, u32> = Signal::new();
static BAUD: AtomicU32 = AtomicU32::new(0);
static GROVE: AtomicBool = AtomicBool::new(true);
static OPEN: AtomicBool = AtomicBool::new(false);
static RX_BYTES: AtomicU32 = AtomicU32::new(0);
static TX_BYTES: AtomicU32 = AtomicU32::new(0);
static OVERRUNS: AtomicU32 = AtomicU32::new(0);
/// RX task diagnostics (`DIAG`): loop turns, last `is_done`, bytes the ring reported available.
static RX_TURNS: AtomicU32 = AtomicU32::new(0);
static RX_DONE: AtomicBool = AtomicBool::new(false);
static RX_AVAIL: AtomicU32 = AtomicU32::new(0);
static AB_START: Signal<CriticalSectionRawMutex, ()> = Signal::new();
static AB_STATE: AtomicU8 = AtomicU8::new(AbState::Idle as u8);
/// `measured, raw[3]` of the last run: estimate, then shortest pulse, bit time ×16, pulse count.
static AB_RESULT: Shared<[u32; 4]> = Mutex::new(RefCell::new([0; 4]));
/// The running auto-baud was started by the garbage sense, from this rate (0 = by a person).
static AB_AUTO_FROM: AtomicU32 = AtomicU32::new(0);
/// An automatic auto-baud found no other rate: the sense holds off (a binary protocol).
static AB_SAME: AtomicBool = AtomicBool::new(false);
/// What the board started to send, for the UI: 0 none, 1 display frames, 2 text.
static SENSE_EV: AtomicU8 = AtomicU8::new(0);

/// UART target: true = Grove, false = the XIAO socket's D6/D7.
pub fn set_grove(grove: bool) {
    MUX.lock(|m| {
        if let Some(m) = m.borrow_mut().as_mut() {
            m.set_level(Level::from(grove));
        }
    });
    GROVE.store(grove, Ordering::Relaxed);
}

/// The UART target (true = Grove).
pub fn grove() -> bool {
    GROVE.load(Ordering::Relaxed)
}

/// Requests a baud rate (applied by the RX task, which owns the UART's receive side).
pub fn set_baud(baud: u32) {
    if baud != 0 {
        BAUD_REQ.signal(baud);
    }
}

/// The bridge's baud rate.
pub fn baud() -> u32 {
    BAUD.load(Ordering::Relaxed)
}

/// Bytes to the target (EP0 `UART_TX`); false when they do not fit right now.
pub fn write(data: &[u8]) -> bool {
    if TX.free_capacity() < data.len() {
        return false;
    }
    TX.try_write(data).is_ok_and(|n| n == data.len())
}

/// `(rx bytes, tx bytes, host port open)` for `GET_STATUS`.
pub fn stats() -> (u32, u32, bool) {
    (
        RX_BYTES.load(Ordering::Relaxed),
        TX_BYTES.load(Ordering::Relaxed),
        OPEN.load(Ordering::Relaxed),
    )
}

/// UART self-test: TX looped back to RX inside the chip (`LOOPBACK`, `dmctl` bench test).
pub fn set_loopback(on: bool) {
    // The UART belongs to the RX / TX tasks; this one configuration bit is safe to flip beside them.
    let uart = esp_hal::peripherals::UART1::regs();
    uart.conf0().modify(|_, w| w.loopback().bit(on));
    // The S3 UART core runs in its own clock domain: a CONF0 change takes effect only after a
    // register sync (C: uart_ll_update; found on HW — without it the loopback never closed).
    uart.id().modify(|_, w| w.reg_update().set_bit());
    while uart.id().read().reg_update().bit_is_set() {}
}

/// Starts an auto-baud measurement unless one runs (`AUTOBAUD` wValue 1).
pub fn autobaud_start() {
    if AB_STATE.load(Ordering::Relaxed) != AbState::Running as u8 {
        AB_STATE.store(AbState::Running as u8, Ordering::Relaxed);
        AB_START.signal(());
    }
}

/// `AUTOBAUD` reply: state, measured rate, shortest pulse, bit time ×16 ticks, pulses (17 B, LE).
pub fn autobaud_status() -> [u8; 17] {
    let r = AB_RESULT.lock(|r| *r.borrow());
    let mut out = [0u8; 17];
    out[0] = AB_STATE.load(Ordering::Relaxed);
    for (i, v) in r.iter().enumerate() {
        out[1 + 4 * i..5 + 4 * i].copy_from_slice(&v.to_le_bytes());
    }
    out
}

/// What the board started to send (`bridge_sense_take`): the display protocol or text after it;
/// each once.
pub fn sense_take() -> Option<dm_core::rxsense::Event> {
    match SENSE_EV.swap(0, Ordering::Relaxed) {
        1 => Some(dm_core::rxsense::Event::Display),
        2 => Some(dm_core::rxsense::Event::Text),
        _ => None,
    }
}

/// Times the RX DMA stopped and was restarted (an overrun, or a line error).
/// RX diagnostics for `DIAG`: overruns, RX task turns, last `is_done`, available bytes.
pub fn rx_diag() -> [u32; 4] {
    [
        OVERRUNS.load(Ordering::Relaxed),
        RX_TURNS.load(Ordering::Relaxed),
        u32::from(RX_DONE.load(Ordering::Relaxed)),
        RX_AVAIL.load(Ordering::Relaxed),
    ]
}

/// The monitor's tail (`GET_MONITOR`).
pub fn monitor_tail(out: &mut [u8]) -> usize {
    LOG.lock(|l| l.borrow().monitor.tail(out))
}

/// A line of the Mate's own into the scrollback (`bridge_log_text`: the sniffer's transactions,
/// its notes), timestamped now.
pub fn log_text(line: &str) {
    let now = embassy_time::Instant::now().as_millis() as u32;
    LOG.lock(|l| {
        if let Some(sb) = l.borrow_mut().scrollback.as_mut() {
            if sb.is_open() && sb.count() > 0 {
                sb.feed(b"\n", now); // a line of its own, not after a half-received one
            }
            sb.feed(line.as_bytes(), now);
            sb.feed(b"\n", now);
        }
    });
}

/// Lines in the scrollback (`bridge_log_count`).
pub fn log_count() -> u32 {
    LOG.lock(|l| l.borrow().scrollback.as_ref().map_or(0, Scrollback::count))
}

/// The monitor's lines, oldest first: `scroll + k` back from the newest for k = n-1 … 0 (missing
/// ones skipped); returns how many were filled.
pub fn monitor_lines(scroll: u32, out: &mut [Line]) -> usize {
    LOG.lock(|l| {
        let l = l.borrow();
        let Some(sb) = l.scrollback.as_ref() else {
            return 0;
        };
        let mut n = 0;
        for k in (0..out.len() as u32).rev() {
            if let Some((line, _)) = sb.get(scroll + k) {
                out[n] = *line;
                n += 1;
            }
        }
        n
    })
}

/// Scrollback line `back` lines from the newest (`LOG`): `seq, t_ms, flags, len, text`.
pub fn log_line(back: u32, out: &mut [u8]) -> Option<usize> {
    LOG.lock(|l| {
        let l = l.borrow();
        let (line, seq): (&Line, u32) = l.scrollback.as_ref()?.get(back)?;
        let n = 10 + usize::from(line.len);
        if out.len() < n {
            return None;
        }
        out[..4].copy_from_slice(&seq.to_le_bytes());
        out[4..8].copy_from_slice(&line.t_ms.to_le_bytes());
        out[8] = line.flags;
        out[9] = line.len;
        out[10..n].copy_from_slice(line.text());
        Some(n)
    })
}

/// The pins and peripherals the bridge owns.
pub struct Hw {
    /// UART1.
    pub uart: UART1<'static>,
    /// UHCI0: UART ↔ GDMA.
    pub uhci: UHCI0<'static>,
    /// The GDMA channel of the RX ring.
    pub dma: DMA_CH0<'static>,
    /// TX to the target.
    pub tx: GPIO43<'static>,
    /// RX from the target.
    pub rx: GPIO44<'static>,
    /// The XIAO / Grove mux.
    pub mux: GPIO48<'static>,
    /// RMT: auto-baud pulse capture on the RX pin.
    pub rmt: RMT<'static>,
}

/// The RX pin, kept configured for the UART and the RMT that read it.
static RX_PIN: StaticCell<Input<'static>> = StaticCell::new();

/// Starts the bridge at `baud` towards `grove` (from the settings).
pub fn start(
    spawner: embassy_executor::Spawner,
    hw: Hw,
    cdc: CdcAcmClass<'static, UsbDriver>,
    baud: u32,
    grove: bool,
) -> Option<Channel<'static, Async, Rx>> {
    MUX.lock(|m| {
        *m.borrow_mut() = Some(Output::new(
            hw.mux,
            Level::from(grove),
            OutputConfig::default(),
        ));
    });
    GROVE.store(grove, Ordering::Relaxed);
    if let Some(slots) = crate::psram::take(SB_LINES, Line::EMPTY) {
        LOG.lock(|l| l.borrow_mut().scrollback = Some(Scrollback::new(slots)));
    }

    // The RX pin feeds both the UART and the RMT (auto-baud) through the GPIO matrix.
    let rx_pin = RX_PIN.init(Input::new(
        hw.rx,
        InputConfig::default().with_pull(Pull::Up),
    ));
    let uart = Uart::new(hw.uart, uart_config(baud))
        .expect("constant UART config")
        .with_tx(hw.tx)
        .with_rx(rx_pin.peripheral_input());
    BAUD.store(baud, Ordering::Relaxed);
    let uhci = Uhci::new(uart, hw.uhci, hw.dma).into_async();
    // esp-hal's init clears CONF0: without an EOF on idle, a few received bytes would sit in an open
    // descriptor until 512 more arrive (found on HW: nothing reached the host).
    esp_hal::peripherals::UHCI0::regs()
        .conf0()
        .modify(|_, w| w.uart_idle_eof_en().set_bit());
    let (rx, tx) = uhci.split();
    // Static, DMA-aligned, in internal RAM.
    let ring = esp_hal::dma_rx_stream_buffer!(RX_RING, RX_CHUNK);

    let (sender, receiver, control) = cdc.split_with_control();
    spawner.spawn(rx_task(rx, ring, sender).expect("spawned once"));
    spawner.spawn(tx_task(tx.uart_tx).expect("spawned once"));
    spawner.spawn(host_task(receiver, control).expect("spawned once"));

    let rmt = Rmt::new(hw.rmt, Rate::from_mhz(80))
        .expect("constant RMT clock")
        .into_async();
    // Channel 4 with blocks 4-5 (the channel captures in turns), channel 6 with 6-7 for the port.
    let cfg = RxChannelConfig::default()
        .with_clk_divider(2) // 80 MHz / 2 = AB_RES_HZ
        .with_idle_threshold(AB_IDLE_TICKS)
        .with_memsize(2);
    match rmt.channel4.configure_rx(&cfg) {
        Ok(ch) => spawner
            .spawn(autobaud_task(ch.with_pin(rx_pin.peripheral_input())).expect("spawned once")),
        Err(_) => AB_STATE.store(AbState::Failed as u8, Ordering::Relaxed),
    }
    // The port's DHT / ultrasonic captures on pin 1 = the same RX pin: 1 µs ticks, done after
    // 30 ms of a constant level (C: 1 MHz, a signal of up to 30 ms).
    let io_cfg = RxChannelConfig::default()
        .with_clk_divider(80)
        .with_idle_threshold(30_000)
        .with_memsize(2);
    rmt.channel6
        .configure_rx(&io_cfg)
        .ok()
        .map(|ch| ch.with_pin(rx_pin.peripheral_input()))
}

/// One auto-baud run per [`autobaud_start`]; a found rate becomes the bridge's.
#[embassy_executor::task]
async fn autobaud_task(mut ch: Channel<'static, Async, Rx>) -> ! {
    let mut pulses = [0u32; AB_PULSES + 2 * 256];
    let mut codes = [PulseCode::default(); 256];
    loop {
        AB_START.wait().await;
        let deadline = Instant::now() + Duration::from_millis(AB_TIMEOUT_MS);
        let mut n = 0;
        while n < AB_PULSES {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            // No (more) traffic, or an RMT error: done.
            let Ok(Ok(got)) = with_timeout(deadline - now, ch.receive(&mut codes)).await else {
                break;
            };
            for c in &codes[..got] {
                for len in [c.length1(), c.length2()] {
                    if len != 0 && n < pulses.len() {
                        pulses[n] = u32::from(len);
                        n += 1;
                    }
                }
            }
        }
        let p = &pulses[..n];
        let ab = dm_core::uartlog::autobaud_from_pulses(p, AB_RES_HZ);
        let measured = ab.map_or(0, |a| a.baud);
        let min = p.iter().copied().min().unwrap_or(0);
        AB_RESULT
            .lock(|r| *r.borrow_mut() = [measured, min, ab.map_or(0, |a| a.unit_x16), n as u32]);
        let snapped = dm_core::uartlog::autobaud_snap(measured);
        let from = AB_AUTO_FROM.swap(0, Ordering::Relaxed);
        if from != 0 {
            // say it in the log, where the person sees the garbage stop
            let mut line: dm_core::target::FixedStr<96> = dm_core::target::FixedStr::new();
            match snapped {
                Some(b) if b != from => {
                    let _ = core::fmt::write(
                        &mut line,
                        format_args!(
                            "[Mate] undecodable bytes at {from} Bd: the board sends {b} Bd"
                        ),
                    );
                }
                _ => {
                    let _ = core::fmt::write(
                        &mut line,
                        format_args!("[Mate] undecodable bytes at {from} Bd, no other rate found"),
                    );
                    AB_SAME.store(true, Ordering::Relaxed);
                }
            }
            log_text(line.as_str());
        }
        let state = match snapped {
            Some(b) => {
                set_baud(b);
                AbState::Ok
            }
            None => AbState::Failed,
        };
        AB_STATE.store(state as u8, Ordering::Relaxed);
    }
}

/// APB (80 MHz) as the clock, as ESP-IDF's default on the S3 (the C firmware's UART timing).
fn uart_config(baud: u32) -> Config {
    Config::default()
        .with_baudrate(baud)
        .with_clock_source(ClockSource::Apb)
}

/// Target → host: drains the DMA ring into the monitor, the scrollback and the CDC port.
#[embassy_executor::task]
async fn rx_task(
    rx: UhciRx<'static, Async>,
    ring: DmaRxStreamBuf,
    mut cdc: Sender<'static, UsbDriver>,
) -> ! {
    let mut transfer = start_rx(rx, ring);
    let mut buf = [0u8; 512];
    // The DMA stops only when every descriptor is full (an EOF just closes one and it moves on):
    // a nearly full ring is the one sign of an overrun, and then the transfer is restarted.
    let mut near_full = false;
    let mut sense = dm_core::rxsense::Sense::new();
    loop {
        if let Some(baud) = BAUD_REQ.try_take() {
            // Registers, not a transfer restart: a cancelled UHCI transfer did not receive again
            // (found on HW).
            set_baud_regs(baud);
            if baud != BAUD.swap(baud, Ordering::Relaxed) {
                sense.rate_changed(); // the window's bytes came at the old rate
            }
        }
        RX_TURNS.fetch_add(1, Ordering::Relaxed);
        let avail = transfer.available_bytes();
        RX_AVAIL.store(avail as u32, Ordering::Relaxed);
        RX_DONE.store(rx_dma_stopped(), Ordering::Relaxed);
        near_full |= avail + 2 * RX_CHUNK >= RX_RING;
        let n = transfer.pop(&mut buf);
        if n == 0 {
            // The DMA stopped: every descriptor full (an overrun) or a line error ended the
            // transfer (framing errors at a baud change — found on HW). `is_done()` is no guide:
            // it is also set by each ordinary EOF, and restarting then loses bytes. Start over
            // from a clean UHCI / UART RX state only on the GDMA channel's stop reasons.
            if near_full || rx_dma_stopped() {
                OVERRUNS.fetch_add(1, Ordering::Relaxed);
                near_full = false;
                transfer = restart_rx(transfer);
            }
            Timer::after(Duration::from_millis(1)).await;
            continue;
        }
        let data = &buf[..n];
        RX_BYTES.fetch_add(n as u32, Ordering::Relaxed);
        let now_ms = embassy_time::Instant::now().as_millis() as u32;
        if AB_SAME.swap(false, Ordering::Relaxed) {
            sense.holdoff(now_ms, 60_000); // a binary protocol at the right rate: leave it
        }
        match sense.feed(data, now_ms) {
            Some(dm_core::rxsense::Event::Garbage)
                if AB_STATE.load(Ordering::Relaxed) != AbState::Running as u8 =>
            {
                AB_AUTO_FROM.store(BAUD.load(Ordering::Relaxed), Ordering::Relaxed);
                autobaud_start();
            }
            Some(dm_core::rxsense::Event::Display) => SENSE_EV.store(1, Ordering::Relaxed),
            Some(dm_core::rxsense::Event::Text) => SENSE_EV.store(2, Ordering::Relaxed),
            _ => {}
        }
        if crate::dispview::active() {
            // Frames, not text: the scrollback would fill with noise.
            crate::dispview::feed(data).await;
        } else {
            LOG.lock(|l| {
                let mut l = l.borrow_mut();
                l.monitor.append(data);
                if let Some(sb) = l.scrollback.as_mut() {
                    sb.feed(data, now_ms);
                }
            });
        }
        if OPEN.load(Ordering::Relaxed) {
            for p in data.chunks(PACKET) {
                // An error = the host went away; the rest of the chunk is dropped.
                if cdc.write_packet(p).await.is_err() {
                    break;
                }
            }
        }
    }
}

/// The baud divider `sclk / baud` in 1/16 steps, as esp-hal / ESP-IDF compute it: its integral
/// part has 12 bits, so slow rates (9600 Bd from 80 MHz = 8333) also need the clock pre-divider
/// `SCLK_DIV_NUM`. The core takes the new values after a register sync.
fn set_baud_regs(baud: u32) {
    const CLKDIV_MAX: u64 = 4095;
    let uart = esp_hal::peripherals::UART1::regs();
    // CLK_CONF.SCLK_SEL: 1 = APB 80 MHz (ours), 2 = RC_FAST, 3 = XTAL 40 MHz.
    let sclk_hz: u64 = if uart.clk_conf().read().sclk_sel().bits() == 3 {
        40_000_000
    } else {
        80_000_000
    };
    let baud = u64::from(baud.max(1));
    let pre = sclk_hz.div_ceil(CLKDIV_MAX * baud).clamp(1, 256);
    let x16 = (sclk_hz * 16 + pre * baud / 2) / (pre * baud);
    uart.clk_conf()
        .modify(|_, w| unsafe { w.sclk_div_num().bits((pre - 1) as u8) });
    uart.clkdiv().write(|w| unsafe {
        w.clkdiv().bits((x16 >> 4) as u16);
        w.frag().bits((x16 & 15) as u8)
    });
    uart.id().modify(|_, w| w.reg_update().set_bit());
    while uart.id().read().reg_update().bit_is_set() {}
}

/// GDMA channel 0 (the RX ring's) stopped: an error EOF, a descriptor error, or out of descriptors.
fn rx_dma_stopped() -> bool {
    let raw = esp_hal::peripherals::DMA::regs()
        .ch(0)
        .in_int()
        .raw()
        .read();
    raw.in_err_eof().bit() || raw.in_dscr_err().bit() || raw.in_dscr_empty().bit()
}

/// Cancels the transfer, resets UHCI's RX side and the UART RX FIFO, and starts receiving again.
/// A bare cancel + read did not receive anything afterwards (found on HW).
fn restart_rx(
    transfer: UhciDmaRxTransfer<'static, Async, DmaRxStreamBuf>,
) -> UhciDmaRxTransfer<'static, Async, DmaRxStreamBuf> {
    let (rx, ring) = transfer.cancel();
    esp_hal::peripherals::DMA::regs()
        .ch(0)
        .in_int()
        .clr()
        .write(|w| {
            w.in_err_eof().clear_bit_by_one();
            w.in_dscr_err().clear_bit_by_one();
            w.in_dscr_empty().clear_bit_by_one()
        });
    let uhci = esp_hal::peripherals::UHCI0::regs();
    uhci.conf0().modify(|_, w| w.rx_rst().set_bit());
    uhci.conf0().modify(|_, w| w.rx_rst().clear_bit());
    let uart = esp_hal::peripherals::UART1::regs();
    uart.conf0().modify(|_, w| w.rxfifo_rst().set_bit());
    uart.conf0().modify(|_, w| w.rxfifo_rst().clear_bit());
    start_rx(rx, ring)
}

fn start_rx(
    rx: UhciRx<'static, Async>,
    ring: DmaRxStreamBuf,
) -> UhciDmaRxTransfer<'static, Async, DmaRxStreamBuf> {
    match rx.read(ring) {
        Ok(t) => t,
        // Only a misconfigured channel fails here; nothing can receive without it.
        Err((_, _, _)) => panic!("UART RX DMA did not start"),
    }
}

/// Host → target: the TX pipe into the UART.
#[embassy_executor::task]
async fn tx_task(mut uart: UartTx<'static, Async>) -> ! {
    let mut buf = [0u8; 256];
    loop {
        let n = TX.read(&mut buf).await;
        let mut off = 0;
        while off < n {
            match uart.write_async(&buf[off..n]).await {
                Ok(k) => off += k,
                Err(_) => break,
            }
        }
        TX_BYTES.fetch_add(n as u32, Ordering::Relaxed);
    }
}

/// The CDC port: line state / coding (baud, 1200 bps touch) and data from the host.
#[embassy_executor::task]
async fn host_task(mut rx: Receiver<'static, UsbDriver>, control: ControlChanged<'static>) -> ! {
    let mut touch = Touch::new();
    let mut host_baud = HostBaud::new();
    let mut pkt = [0u8; PACKET];
    loop {
        match select(control.control_changed(), rx.read_packet(&mut pkt)).await {
            Either::First(()) => {
                let dtr = control.dtr();
                let coding = rx.line_coding().data_rate();
                OPEN.store(dtr, Ordering::Relaxed);
                touch.line_coding(coding);
                if touch.line_state(dtr) {
                    REBOOT.signal(());
                }
                // 0 / None while the port is closed: the host's rate applies only to an open port.
                let b = host_baud.line_coding(coding).or(host_baud.line_state(dtr));
                if let Some(b) = b.filter(|&b| b != baud()) {
                    set_baud(b);
                }
            }
            Either::Second(Ok(n)) => {
                // The pipe gives back-pressure: the host waits while the UART is behind.
                TX.write_all(&pkt[..n]).await;
            }
            Either::Second(Err(_)) => rx.wait_connection().await,
        }
    }
}
