//! UART bridge: CDC-ACM ↔ UART1 (TX GPIO43, RX GPIO44, mux GPIO48: low = XIAO, high = Grove) — the
//! Rust counterpart of `main/bridge.c`.
//!
//! **RX goes through UHCI + GDMA into a ring in internal RAM** ([`RX_RING`] bytes). Flash erases
//! and writes (OTA, settings) run with interrupts disabled for up to ~45 ms per sector, so an
//! interrupt-driven RX (the C firmware's IRAM ISR) would lose data once the 128-byte FIFO fills
//! (1.4 ms at 921600 Bd); the DMA keeps filling the ring without the CPU. 32 KB covers a sector
//! erase at 5 Mbaud (~23 KB).
//!
//! The ring is circular (`rxring.rs`), [`RX_DESCS`] = 256 descriptors of 128 B. Found on HW: esp-hal's
//! stream buffer is a linear chain the CPU re-extends, and under bursty traffic (an idle EOF closes
//! a descriptor at every pause) the DMA ran off its NULL end and stopped silently, the UART FIFO
//! overflowing; and a few large descriptors were eaten by small transfers, each EOF using up a
//! whole one. A task drains *everything* the DMA closed on every turn (1 ms) into the monitor, the
//! scrollback (PSRAM) or the display view's queue, and into [`CDC_OUT`]. It runs on core 0's
//! interrupt executor beside the CDC task, above the UI and the other thread-executor tasks: among
//! them it was polled only between their awaits, turns of up to 45 ms, and the ring overran at
//! 5 Mbaud. The RX side never waits for the host: what the pipe cannot take is dropped and
//! counted. If the ring truly fills, the DMA stops
//! at the owner check, the task counts an overrun and restarts it; if UHCI stops taking the UART's
//! bytes without any stop flag, a full RX FIFO with nothing arriving restarts it too (the stall
//! detector, a safety net: 0 restarts in the bursty and continuous 5 Mbaud tests).
//!
//! To the host, [`cdc_task`] sends [`CDC_OUT`] as a two-buffer pipeline of up to 2 KB transfers (one
//! fills while the other is in flight; an idle pipe gathers for 2 ms first), the driver refilling
//! the endpoint's FIFO during a transfer. [`CDC_OUT`] is a byte ring in PSRAM (`cdcring.rs`); its
//! write handles the wrap itself (embassy's `Pipe::try_write`, used for `TX`, stops at the end of
//! its ring and drops the rest — found on HW, hence [`try_write_all`]). A closing port
//! ends a write that waits for the host. Result: 245 / 392 / 489 KiB/s at 250 / 400 / 500 KB/s in,
//! no decode errors, as the C firmware.
//!
//! `DIAG` (`usb.rs`, tools/rxdiag.py): "RXD1" UART events and decoder counters, "CDC1" transfers /
//! bytes / gathers, "HST1" pipe-full drop events and the largest pipe fill.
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
use core::pin::pin;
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
use embassy_usb::class::cdc_acm::{ControlChanged, Receiver, Sender};
use esp_hal::Async;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::peripherals::{DMA_CH0, GPIO43, GPIO44, GPIO48, RMT, UART1, UHCI0};
use esp_hal::rmt::{Channel, PulseCode, Rmt, Rx, RxChannelConfig, RxChannelCreator};
use esp_hal::time::Rate;
use esp_hal::uart::uhci::{Uhci, UhciDmaRxTransfer, UhciRx};
use esp_hal::uart::{ClockSource, Config, Uart, UartTx};
use static_cell::StaticCell;

use crate::cdcring::CdcRing;
use crate::rxring::CircRxBuf;
use crate::usb::{REBOOT, UsbDriver};

/// The DMA ring for received bytes (internal RAM).
const RX_RING: usize = 32 * 1024;
/// DMA descriptors over [`RX_RING`] (12 B each, internal RAM; at most 4095 B of buffer per
/// descriptor). Data becomes visible to the CPU only when the DMA closes a descriptor — full, or at
/// an EOF, which UHCI raises when the RX line goes idle (the UART's RX timeout). An EOF closes the
/// descriptor however little it holds, so many small descriptors keep a chatty target's short
/// bursts from using the ring up in descriptor count long before in bytes.
const RX_DESCS: usize = 256;
/// Bytes per DMA descriptor.
const RX_CHUNK: usize = RX_RING / RX_DESCS;
/// Scrollback lines in PSRAM (× 104 B ≈ 2 MB), as the C firmware.
const SB_LINES: usize = 20_000;
/// Host → target bytes waiting for the UART.
const TX_PIPE: usize = 1024;
/// Target → host bytes waiting for the CDC port (~65 ms at 5 Mbaud): a board's bursts above what
/// the host takes wait here, and so does a host that pauses reading (a script decoding).
const CDC_PIPE: usize = 32 * 1024;
/// Full-speed CDC packet.
const PACKET: usize = 64;
/// The CDC data IN endpoint's TX FIFO, words: five packets (`usb.rs`) …
pub const CDC_FIFO_WORDS: u16 = 80;
/// … refilled (by the OTG core's DMA) during transfers of up to this many bytes.
pub const CDC_XFER: usize = 2048;
/// A CDC transfer is held back this long after its first byte to collect more (bursty senders
/// otherwise cost one transfer — about a USB frame behind a hub — per few hundred bytes).
const CDC_GATHER: Duration = Duration::from_millis(2);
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
/// Signalled when the host closes the port (DTR false): ends the CDC write waiting for the host.
static CDC_CLOSED: Signal<CriticalSectionRawMutex, ()> = Signal::new();
static RX_BYTES: AtomicU32 = AtomicU32::new(0);
static TX_BYTES: AtomicU32 = AtomicU32::new(0);
static OVERRUNS: AtomicU32 = AtomicU32::new(0);
/// CDC task diagnostics (`DIAG`, "CDC1"): transfers started, bytes in them, the longest
/// `write_packet` (µs), gathers that ended by [`CDC_GATHER`]'s timeout and by a full buffer.
static CDC_XFERS: AtomicU32 = AtomicU32::new(0);
static CDC_XFER_BYTES: AtomicU32 = AtomicU32::new(0);
static CDC_WRITE_MAX_US: AtomicU32 = AtomicU32::new(0);
static CDC_GATHER_TIMEOUTS: AtomicU32 = AtomicU32::new(0);
static CDC_GATHER_FULL: AtomicU32 = AtomicU32::new(0);
/// Pipe-full drop events (`DIAG`, "HST1": writes into [`CDC_OUT`] that could not take everything)
/// and the largest fill the CDC task saw.
static CDC_DROP_EVENTS: AtomicU32 = AtomicU32::new(0);
static CDC_FILL_MAX: AtomicU32 = AtomicU32::new(0);
/// RX task diagnostics (`DIAG`): loop turns.
static RX_TURNS: AtomicU32 = AtomicU32::new(0);
/// UART1 line events the RX task counted from `INT_RAW` (`DIAG`): RX FIFO overflow (bytes lost
/// before the DMA took them), framing errors, parity errors, glitches on the line.
static UART_EVENTS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
/// The longest RX task turn that had data, µs since boot (`DIAG`): what the decoder takes from
/// the ring's draining.
static RX_TURN_MAX_US: AtomicU32 = AtomicU32::new(0);
/// Received bytes dropped because [`CDC_OUT`] was full: the host did not take them (`DIAG`).
static CDC_DROPS: AtomicU32 = AtomicU32::new(0);
/// Bytes the CDC task discarded because the port closed (or was not open) or its write failed (`DIAG`).
static CDC_CLOSE_DROPS: AtomicU32 = AtomicU32::new(0);
/// CDC writes that failed (the endpoint disabled, e.g. a USB reset or unplug) (`DIAG`).
static CDC_ERRS: AtomicU32 = AtomicU32::new(0);
/// Received bytes on their way to the CDC port. The RX task only puts them here (what does not
/// fit is dropped); the CDC task sends them: the DMA ring and the display view never wait for the
/// host (writing the port itself, the RX task waited for it between packets and overran the ring
/// at 5 Mbaud — found on HW).
static CDC_OUT: CdcRing = CdcRing::new();
/// The last RX stall ([`rx_stuck`]) for `DIAG`: stalls so far, then UART1 `STATUS`, `INT_RAW`,
/// GDMA channel 0 `IN_STATE`, `INFIFO_STATUS` when it was found.
static RX_STALL: Shared<[u32; 5]> = Mutex::new(RefCell::new([0; 5]));
/// The UART's RX FIFO holding this many bytes while nothing reaches the ring …
const STALL_FIFO: u32 = 64;
/// … for this many RX task turns (~1 ms each) is an RX stall.
const STALL_TURNS: u32 = 3;
static AB_START: Signal<CriticalSectionRawMutex, ()> = Signal::new();
static AB_STATE: AtomicU8 = AtomicU8::new(AbState::Idle as u8);
/// `measured, raw[3]` of the last run: estimate, then shortest pulse, bit time ×16, pulse count.
static AB_RESULT: Shared<[u32; 4]> = Mutex::new(RefCell::new([0; 4]));
/// The running auto-baud was started by the garbage sense, from this rate (0 = by a person).
static AB_AUTO_FROM: AtomicU32 = AtomicU32::new(0);
/// An automatic auto-baud found no other rate: the sense holds off (a binary protocol).
static AB_SAME: AtomicBool = AtomicBool::new(false);
/// The rate the board really sends, as the last auto-baud measured it (0 = unknown): the back
/// LEDs blink its group when it differs from the set rate. Forgotten when the set rate changes.
static MEASURED: AtomicU32 = AtomicU32::new(0);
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

/// Requests a baud rate (applied by the RX task, which owns the UART's receive side). The bridge's
/// rate is the requested one from now on: a request compared with the rate the RX task has not
/// applied yet would be lost (the host's line coding 115200 then 5 Mbaud in quick succession left
/// the UART at 115200 — found on HW).
pub fn set_baud(baud: u32) {
    // An unchanged rate is not written again: the register sync restarts the divider, and a
    // second auto-baud run (the garbage sense fires again on bytes of the old rate still in the
    // ring) re-applied the rate it had just found while the host's first bytes were going out -
    // they reached the target garbled ("t 20" instead of "burst 20").
    // One critical section: the check and the register writes of two callers (EP0, host task,
    // auto-baud) cannot interleave. The divider is written here, now: found on HW, when rx_task
    // wrote it on its next turn (longer since it drains everything), the first bytes to the
    // target after a switch still went out at the old rate ("urst" instead of "burst"). The
    // signal only tells rx_task to reset its sense window.
    let changed = critical_section::with(|_| {
        let cur = BAUD.load(Ordering::Relaxed);
        let ch = dm_core::bridge::baud_needs_write(cur, baud);
        if ch {
            BAUD.store(baud, Ordering::Relaxed);
            set_baud_regs(baud);
        }
        ch
    });
    if changed {
        MEASURED.store(0, Ordering::Relaxed);
        BAUD_REQ.signal(baud);
    }
}

/// The bridge's baud rate.
pub fn baud() -> u32 {
    BAUD.load(Ordering::Relaxed)
}

/// The rate the board really sends as last measured (auto-baud, the garbage sense), 0 = unknown.
pub fn measured_baud() -> u32 {
    MEASURED.load(Ordering::Relaxed)
}

/// Forgets the measured rate (the port left UART mode).
pub fn forget_measured() {
    MEASURED.store(0, Ordering::Relaxed);
}

/// Bytes to the target (EP0 `UART_TX`); false when they do not fit right now.
pub fn write(data: &[u8]) -> bool {
    // One critical section: the capacity check and the writes cannot interleave with the CDC
    // side's `write_all` into the same pipe, so what was promised to fit does fit.
    critical_section::with(|_| {
        TX.free_capacity() >= data.len() && try_write_all(&TX, data) == data.len()
    })
}

/// Writes as much of `data` into `pipe` as fits right now and returns how many bytes it took.
/// `Pipe::try_write` copies only up to the end of its internal ring and returns a short count when
/// a write wraps (the pipe is not full then), so it is repeated while it makes progress — found on
/// HW: every wrap of the CDC pipe dropped the tail of a chunk.
fn try_write_all<const N: usize>(pipe: &Pipe<CriticalSectionRawMutex, N>, data: &[u8]) -> usize {
    let mut off = 0;
    while off < data.len() {
        match pipe.try_write(&data[off..]) {
            Ok(k) if k > 0 => off += k,
            _ => break,
        }
    }
    off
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

/// The actual UART loopback state (reads the register `set_loopback` toggles; reported in
/// `GET_STATUS` flags when known).
pub fn loopback() -> bool {
    esp_hal::peripherals::UART1::regs()
        .conf0()
        .read()
        .loopback()
        .bit()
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

/// Bytes the CDC task discarded: the port closed, or its write failed (`DIAG`).
pub fn cdc_close_drops() -> u32 {
    CDC_CLOSE_DROPS.load(Ordering::Relaxed)
}

/// RX diagnostics for `DIAG`: RX DMA restarts (an overrun, or a line error), RX task turns, CDC
/// bytes dropped (the pipe was full: the host did not take them), CDC writes that failed.
pub fn rx_diag() -> [u32; 4] {
    [
        OVERRUNS.load(Ordering::Relaxed),
        RX_TURNS.load(Ordering::Relaxed),
        CDC_DROPS.load(Ordering::Relaxed),
        CDC_ERRS.load(Ordering::Relaxed),
    ]
}

/// UART line events for `DIAG`: RX FIFO overflows, framing errors, parity errors, glitches.
pub fn uart_events() -> [u32; 4] {
    core::array::from_fn(|i| UART_EVENTS[i].load(Ordering::Relaxed))
}

/// CDC transfer statistics for `DIAG`: transfers, bytes, longest `write_packet` (µs), gathers ended
/// by the timeout, gathers ended by a full buffer.
pub fn cdc_diag() -> [u32; 5] {
    [
        CDC_XFERS.load(Ordering::Relaxed),
        CDC_XFER_BYTES.load(Ordering::Relaxed),
        CDC_WRITE_MAX_US.load(Ordering::Relaxed),
        CDC_GATHER_TIMEOUTS.load(Ordering::Relaxed),
        CDC_GATHER_FULL.load(Ordering::Relaxed),
    ]
}

/// CDC pipe diagnostics for `DIAG` ("HST1"): pipe-full drop events, the largest pipe fill seen.
pub fn cdc_pipe() -> [u32; 2] {
    [
        CDC_DROP_EVENTS.load(Ordering::Relaxed),
        CDC_FILL_MAX.load(Ordering::Relaxed),
    ]
}

/// The longest RX task turn with data (µs) for `DIAG`.
pub fn rx_turn_max_us() -> u32 {
    RX_TURN_MAX_US.load(Ordering::Relaxed)
}

/// The last RX stall for `DIAG`: stalls, then UART `STATUS`, `INT_RAW`, GDMA `IN_STATE`,
/// `INFIFO_STATUS` at the time.
pub fn rx_stall() -> [u32; 5] {
    RX_STALL.lock(|r| *r.borrow())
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
    fast: embassy_executor::SendSpawner,
    hw: Hw,
    cdc: (Receiver<'static, UsbDriver>, ControlChanged<'static>),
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
    // The CDC queue is CPU-only traffic: PSRAM, not the internal RAM the main stack lives in.
    if let Some(mem) = crate::psram::take(CDC_PIPE, 0u8) {
        CDC_OUT.init(mem);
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
    let ring = CircRxBuf::new(esp_hal::dma_rx_stream_buffer!(RX_RING, RX_CHUNK));

    let (receiver, control) = cdc;
    // On the CDC task's interrupt executor (core 0, `main.rs`): above the UI, the display decoder
    // and everything else of core 0's thread executor, so the ring is drained every ~1 ms whatever
    // they do (between their awaits it waited up to 45 ms and overran at 5 Mbaud).
    fast.spawn(rx_task(RxHw(rx, ring)).expect("spawned once"));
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
        // after `set_baud`, which forgets the old measurement: a standard rate, else what the
        // pulses said
        if let Some(b) = snapped.or((measured != 0).then_some(measured)) {
            MEASURED.store(b, Ordering::Relaxed);
        }
        AB_STATE.store(state as u8, Ordering::Relaxed);
    }
}

/// APB (80 MHz) as the clock, as ESP-IDF's default on the S3 (the C firmware's UART timing).
fn uart_config(baud: u32) -> Config {
    Config::default()
        .with_baudrate(baud)
        .with_clock_source(ClockSource::Apb)
}

/// The RX side's UHCI channel and DMA ring, moved to [`rx_task`] on its interrupt executor.
struct RxHw(UhciRx<'static, Async>, CircRxBuf);

// SAFETY: made on core 0 by `start` and used only by `rx_task`, which runs on core 0's interrupt
// executor: the peripheral and its ring never cross cores, they only change owner once.
unsafe impl Send for RxHw {}

/// Target → host: drains the DMA ring into the monitor, the scrollback (or the display view's
/// queue) and [`CDC_OUT`]. Never waits for anything but its 1 ms timer.
#[embassy_executor::task]
async fn rx_task(hw: RxHw) -> ! {
    let RxHw(rx, ring) = hw;
    let mut transfer = start_rx(rx, ring);
    let mut buf = [0u8; 2048];
    // The DMA stops only when every descriptor is full (an EOF just closes one and it moves on):
    // a nearly full ring is the one sign of an overrun, and then the transfer is restarted.
    let mut near_full = false;
    let mut sense = dm_core::rxsense::Sense::new();
    let mut applied = BAUD.load(Ordering::Relaxed);
    let mut fifo_turns = 0u32;
    loop {
        if let Some(baud) = BAUD_REQ.try_take() {
            // The divider is already written by `set_baud` (a transfer restart would not receive
            // again — found on HW); here only the sense window follows the new rate.
            if baud != applied {
                applied = baud;
                sense.rate_changed(); // the window's bytes came at the old rate
            }
        }
        RX_TURNS.fetch_add(1, Ordering::Relaxed);
        let avail = transfer.available_bytes();
        count_uart_events();
        let turn_start = embassy_time::Instant::now();
        near_full |= avail + 2 * RX_CHUNK >= RX_RING;
        let mut n = transfer.pop(&mut buf);
        if n == 0 {
            // The DMA stopped: every descriptor full (an overrun) or a line error ended the
            // transfer (framing errors at a baud change — found on HW). `is_done()` is no guide:
            // it is also set by each ordinary EOF, and restarting then loses bytes. Start over
            // from a clean UHCI / UART RX state only on the GDMA channel's stop reasons.
            if near_full || rx_dma_stopped() {
                OVERRUNS.fetch_add(1, Ordering::Relaxed);
                near_full = false;
                fifo_turns = 0;
                transfer = restart_rx(transfer);
            } else if rx_stuck(&mut fifo_turns) {
                transfer = restart_rx(transfer);
            }
            Timer::after(Duration::from_millis(1)).await;
            continue;
        }
        fifo_turns = 0;
        // Drain everything the DMA has closed, chunk by chunk, so a burst of small descriptors does
        // not wait one turn per 2 KB while the ring fills.
        while n > 0 {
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
                crate::dispview::feed(data);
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
                let k = CDC_OUT.try_write(data);
                if k < n {
                    CDC_DROPS.fetch_add((n - k) as u32, Ordering::Relaxed);
                    CDC_DROP_EVENTS.fetch_add(1, Ordering::Relaxed);
                }
            }
            n = transfer.pop(&mut buf);
        }
        RX_TURN_MAX_US.fetch_max(turn_start.elapsed().as_micros() as u32, Ordering::Relaxed);
    }
}

/// Counts the UART's RX FIFO overflow, framing, parity and glitch events (`INT_RAW`) for `DIAG` and
/// clears exactly those bits — the others (UHCI, esp-hal) stay as they are.
fn count_uart_events() {
    let uart = esp_hal::peripherals::UART1::regs();
    let raw = uart.int_raw().read();
    let hit = [
        raw.rxfifo_ovf().bit(),
        raw.frm_err().bit(),
        raw.parity_err().bit(),
        raw.glitch_det().bit(),
    ];
    if hit.iter().any(|&h| h) {
        for (c, _) in UART_EVENTS.iter().zip(hit).filter(|(_, h)| *h) {
            c.fetch_add(1, Ordering::Relaxed);
        }
        uart.int_clr().write(|w| {
            w.rxfifo_ovf().bit(hit[0]);
            w.frm_err().bit(hit[1]);
            w.parity_err().bit(hit[2]);
            w.glitch_det().bit(hit[3])
        });
    }
}

/// The CDC port's IN side for [`cdc_task`] on core 1.
pub struct CdcTx(pub Sender<'static, UsbDriver>);

// SAFETY: a `Sender` is not `Send` only for its reference to the class's `ControlShared`, whose
// `RefCell` holds the waker of `ControlChanged` (`host_task`, core 0). `cdc_task` uses nothing of
// it — only `write_packet`, i.e. the IN endpoint, which the driver guards with critical sections
// (multi-core safe on the S3), as the update's OUT endpoint that core 1 also reads.
unsafe impl Send for CdcTx {}

/// How one in-flight CDC write ended ([`cdc_flight`]).
enum Flight {
    Done,
    /// The endpoint is disabled (USB reset, unplug).
    Failed,
    /// The port closed while the write waited for the host.
    Closed,
}

/// Writes `src` to the CDC port and, while the write is in flight, fills `dst` from [`CDC_OUT`]
/// (no timer: whatever arrives meanwhile goes out right after). Returns how it ended and how many
/// bytes `dst` holds. The pipe's `read` is cancel-safe (it copies only in the poll that returns
/// the data), so dropping its future when the write wins loses nothing.
async fn cdc_flight(
    cdc: &mut Sender<'static, UsbDriver>,
    src: &[u8],
    dst: &mut [u8],
) -> (Flight, usize) {
    let write = pin!(cdc.write_packet(src));
    let closed = pin!(CDC_CLOSED.wait());
    let mut end = select(write, closed);
    let mut nb = 0;
    let started = Instant::now();
    let res = loop {
        let r = if nb < dst.len() {
            match select(&mut end, CDC_OUT.read(&mut dst[nb..])).await {
                Either::First(r) => r,
                Either::Second(k) => {
                    nb += k;
                    continue;
                }
            }
        } else {
            (&mut end).await
        };
        break match r {
            Either::First(Ok(())) => Flight::Done,
            Either::First(Err(_)) => Flight::Failed,
            Either::Second(()) => Flight::Closed,
        };
    };
    let us = started.elapsed().as_micros();
    CDC_WRITE_MAX_US.fetch_max(us as u32, Ordering::Relaxed);
    (res, nb)
}

/// Target → host: [`CDC_OUT`] to the CDC port while it is open. On its own interrupt executor
/// (`main.rs`): beside the RX task it waited for that task's turns (the display view decoding a
/// 5 Mbaud stream) between transfers, ~100 KB/s.
///
/// A two-buffer pipeline: while one buffer's write is in flight the other fills from the pipe,
/// and the next write starts the moment the previous one ends. Serial (gather, write, gather
/// again with the timer restarted) every cycle cost ~4.5 ms whatever its size, and the output
/// barely matched a 250 KB/s input — found on HW. The gather timer now only runs when the pipe
/// was idle.
#[embassy_executor::task]
pub async fn cdc_task(cdc: CdcTx) -> ! {
    let CdcTx(mut cdc) = cdc;
    // Up to 2 KB per transfer, the driver refilling the endpoint's FIFO (five packets) while it
    // goes out: the host finds the next packet ready. One packet per transfer went ~1 per ms.
    // Two separate arrays: one is borrowed shared (in flight), the other mutably (filling).
    let mut buf_a = [0u8; CDC_XFER];
    let mut buf_b = [0u8; CDC_XFER];
    let mut a_front = true; // which buffer holds the next write
    let mut n = 0; // its bytes
    loop {
        let fill = CDC_OUT.len();
        CDC_FILL_MAX.fetch_max(fill as u32, Ordering::Relaxed);
        let (front, back) = if a_front {
            (&mut buf_a, &mut buf_b)
        } else {
            (&mut buf_b, &mut buf_a)
        };
        if n == 0 {
            // Idle: wait for the first byte, then collect more for up to CDC_GATHER, so a bursty
            // sender's pieces go out as one transfer (every transfer end costs a USB frame); the
            // wait is a timer, not a poll.
            n = CDC_OUT.read(&mut front[..]).await;
            let deadline = Instant::now() + CDC_GATHER;
            while n < CDC_XFER {
                let left = deadline.saturating_duration_since(Instant::now());
                if left == Duration::from_ticks(0) {
                    CDC_GATHER_TIMEOUTS.fetch_add(1, Ordering::Relaxed);
                    break;
                }
                if let Ok(k) = with_timeout(left, CDC_OUT.read(&mut front[n..])).await {
                    n += k;
                } else {
                    CDC_GATHER_TIMEOUTS.fetch_add(1, Ordering::Relaxed);
                    break;
                }
            }
            if n >= CDC_XFER {
                CDC_GATHER_FULL.fetch_add(1, Ordering::Relaxed);
            }
        }
        if !OPEN.load(Ordering::Relaxed) {
            CDC_OUT.clear(); // what came while it closed is not for the next one to open it
            CDC_CLOSE_DROPS.fetch_add(n as u32, Ordering::Relaxed);
            n = 0;
            continue;
        }
        // No timeout, as the C firmware: while the port is open the write waits for the host
        // (back-pressure) — a host that pauses reading for a while (a script decoding) loses
        // nothing as long as `CDC_OUT` has room, and the RX task drops only at the full pipe.
        // A host that keeps the port open but never reads again blocks only the write: nothing
        // else waits for it, the RX side just drops at the full pipe. The wait ends when the
        // port closes (`CDC_CLOSED`); the dropped write future makes the driver abort the
        // transfer and flush the endpoint's FIFO.
        CDC_XFERS.fetch_add(1, Ordering::Relaxed);
        CDC_XFER_BYTES.fetch_add(n as u32, Ordering::Relaxed);
        let (res, nb) = cdc_flight(&mut cdc, &front[..n], &mut back[..]).await;
        match res {
            Flight::Done => {}
            Flight::Failed => {
                CDC_ERRS.fetch_add(1, Ordering::Relaxed);
                CDC_CLOSE_DROPS.fetch_add(n as u32, Ordering::Relaxed);
            }
            Flight::Closed => {
                CDC_OUT.clear();
                CDC_CLOSE_DROPS.fetch_add((n + nb) as u32, Ordering::Relaxed);
                n = 0;
                continue;
            }
        }
        // The buffer filled meanwhile is the next write (empty: back to idle on that one).
        a_front = !a_front;
        n = nb;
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

/// The UART's RX FIFO fills while nothing reaches the ring: UHCI / the GDMA stopped taking bytes
/// without any of the channel's stop reasons (found on HW at 5 Mbaud: FIFO full at 128, ring
/// empty, no interrupt flag — RX dead until a restart of the Mate). A working DMA keeps the FIFO
/// near empty; `turns` counts the turns it has been this full. True: restart the RX (and the stall
/// is recorded for `DIAG`).
fn rx_stuck(turns: &mut u32) -> bool {
    let uart = esp_hal::peripherals::UART1::regs();
    let status = uart.status().read();
    if u32::from(status.rxfifo_cnt().bits()) < STALL_FIFO {
        *turns = 0;
        return false;
    }
    *turns += 1;
    if *turns < STALL_TURNS {
        return false;
    }
    *turns = 0;
    let ch = esp_hal::peripherals::DMA::regs().ch(0);
    let snap = [
        status.bits(),
        uart.int_raw().read().bits(),
        ch.in_state().read().bits(),
        ch.infifo_status().read().bits(),
    ];
    RX_STALL.lock(|r| {
        let mut r = r.borrow_mut();
        r[0] += 1;
        r[1..].copy_from_slice(&snap);
    });
    true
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
    transfer: UhciDmaRxTransfer<'static, Async, CircRxBuf>,
) -> UhciDmaRxTransfer<'static, Async, CircRxBuf> {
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
    // the channel's own FSM and FIFO too: UHCI and the UART alone did not always bring it back
    let ch = esp_hal::peripherals::DMA::regs().ch(0);
    ch.in_conf0().modify(|_, w| w.in_rst().set_bit());
    ch.in_conf0().modify(|_, w| w.in_rst().clear_bit());
    let uhci = esp_hal::peripherals::UHCI0::regs();
    uhci.conf0().modify(|_, w| w.rx_rst().set_bit());
    uhci.conf0().modify(|_, w| w.rx_rst().clear_bit());
    let uart = esp_hal::peripherals::UART1::regs();
    uart.conf0().modify(|_, w| w.rxfifo_rst().set_bit());
    uart.conf0().modify(|_, w| w.rxfifo_rst().clear_bit());
    // RXFIFO_OVF, frame / parity errors of the old stream
    uart.int_clr().write(|w| unsafe { w.bits(0xFFFF_FFFF) });
    start_rx(rx, ring)
}

fn start_rx(
    rx: UhciRx<'static, Async>,
    ring: CircRxBuf,
) -> UhciDmaRxTransfer<'static, Async, CircRxBuf> {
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
                if dtr {
                    // A close from before must not abort the first write of this session.
                    CDC_CLOSED.reset();
                    OPEN.store(true, Ordering::Relaxed);
                } else {
                    OPEN.store(false, Ordering::Relaxed);
                    CDC_CLOSED.signal(());
                }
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
