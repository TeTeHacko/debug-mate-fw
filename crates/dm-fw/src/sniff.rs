//! The port sampler (stage B of phase 5): the I²C sniffer and the logic analyzer — the Rust
//! counterpart of `main/port.c`'s `LCD_CAM` sampler, `sniff_task` and the `port_la_*` functions.
//!
//! The bridge pins are sampled continuously at 4 MS/s by the `LCD_CAM` peripheral as a camera that
//! never ends a frame: its D0 / D1 inputs come from the pins through the GPIO matrix (bit 0 = SCL,
//! bit 1 = SDA — `dm_core::i2csniff`'s 2-bit sample), D2..D7 and the enables are constants, its
//! pixel clock is LEDC timer 1 / channel 1 at 4 MHz out on the unconnected pad IO46 and back in,
//! its VSYNC (inverted) the other unconnected pad IO45, which stays low (a strapping pin). GDMA
//! writes one byte per sample into a chain of PSRAM buffers (4 MB, ~1 s of slack) with no CPU
//! in between; a task packs each buffer 4 samples per byte into 16 KB blocks for the decoders
//! (I²C transactions and a 115200 Bd UART on each line into the scrollback, the bus watch and
//! census) and the logic analyzer. Nothing is driven: it only reads, whatever drives the pins.
//!
//! PSRAM written by DMA is read back after invalidating the cache over it (esp-hal's stream
//! buffer does that only for cached internal RAM, not for PSRAM on the S3).

use core::cell::RefCell;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use dm_core::i2ccensus::{Census, Event};
use dm_core::i2csniff::{Lines, Sniffer};
use dm_core::i2cwatch::Watch;
use dm_core::la::{La, State as LaState, Trigger};
use dm_core::steps::SamplerState;
use dm_core::uartrx::UartRx;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};
use esp_hal::dma::{
    BurstConfig, DmaDescriptor, DmaRxBuffer, ExternalBurstConfig, InternalBurstConfig, Preparation,
};
use esp_hal::gpio::{Flex, Level};
use esp_hal::lcd_cam::LcdCam;
use esp_hal::lcd_cam::cam::{Camera, CameraTransfer, Config as CamConfig, EofMode};
use esp_hal::ledc::channel::{self, ChannelIFace};
use esp_hal::ledc::timer::{self, TimerIFace};
use esp_hal::ledc::{LSGlobalClkSource, Ledc, LowSpeed};
use esp_hal::peripherals::{DMA_CH2, GPIO, GPIO45, GPIO46, LCD_CAM, LEDC};
use esp_hal::time::Rate;
use static_cell::{ConstStaticCell, StaticCell};

use crate::bridge;

/// Samples per second.
pub const HZ: u32 = 4_000_000;
/// Packed bytes handled at once: 64 k samples = 16 ms.
pub const BLOCK: usize = 16 * 1024;
/// DMA buffers of the ring and their size (a multiple of 64 — the PSRAM cache line — and of 4).
/// A buffer is 1 ms of samples, so the ring is ~1 s: the reader fell ~345 ms behind in the first
/// seconds of a 400 kHz bus with an emulated device (bench `i2cfast`, measured on HW), which the
/// former 256 buffers (an overrun at 240 waiting) did not always survive. The descriptors take
/// 16 B each of internal RAM.
const DESC: usize = 1024;
const DESC_BYTES: usize = 4032;
/// The analyzer's memory: 32 blocks = 512 KB = 2 M samples = 0.5 s.
pub const LA_MEM: usize = 32 * BLOCK;
/// GPIO-matrix input signals of the camera's D0 / D1 (S3).
const SIG_CAM_D0: usize = 133;
const SIG_CAM_D1: usize = 134;
/// A host reading the analyzer keeps it alive this long (C `PORT_LA_HOST_MS`).
const LA_HOST_MS: u64 = 3000;

unsafe extern "C" {
    /// ROM: invalidate the data cache over a range (so DMA-written PSRAM is read fresh).
    fn Cache_Invalidate_Addr(addr: u32, size: u32) -> i32;
}

/// The decoders: the sampler task's own (never locked — a block takes up to ~20 ms to decode, and a
/// lock shared with core 0 would hold USB, OTA and the UI off with interrupts masked meanwhile).
struct Decoders {
    sn: Sniffer,
    urx: [UartRx; 2],
}

/// A flash operation wants the camera stopped (`hold`).
static HOLD: AtomicBool = AtomicBool::new(false);

/// Stops the sampler for a flash operation and returns once it is stopped (true = it was running;
/// then call [`release`] after). The camera's DMA writes PSRAM, and the cache is off during the
/// operation: with the camera running, the next USB control transfer after a settings save arrived
/// with garbage data (an OTA begin with a wrong size — found on HW). The sampler stops its own
/// transfer (core 1); stopping it from here by its registers left it hung (watchdog). The samples
/// have a gap, as the cache-off time stalls C's reader too.
pub async fn hold() -> bool {
    HOLD.store(true, Ordering::SeqCst);
    if !ON.load(Ordering::SeqCst) {
        HOLD.store(false, Ordering::SeqCst);
        return false;
    }
    while ON.load(Ordering::SeqCst) {
        embassy_futures::yield_now().await;
    }
    true
}

/// The flash operation is done: the sampler starts again (after [`hold`] returned true).
pub fn release() {
    HOLD.store(false, Ordering::SeqCst);
    WAKE.signal(());
}

/// The sniffer is wanted (port in I²C sniff / device role).
static WANT: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);
/// What the sampler is doing (`dm_core::steps::SamplerState`): `Failed` after its setup (the
/// ring, the camera) or a start failed — the one-time setup is not retried (its memory comes
/// from the PSRAM bump allocator and is never given back), so that one lasts until the next
/// boot; a start that failed is tried again at the next wake-up.
static STATE: AtomicU8 = AtomicU8::new(SamplerState::Stopped as u8);

fn set_state(s: SamplerState) {
    STATE.store(s as u8, Ordering::Relaxed);
}

/// The sampler's state, as the logic analyzer's status reports it.
pub fn state() -> SamplerState {
    SamplerState::from_u8(STATE.load(Ordering::Relaxed))
}
static WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
static LINES: AtomicU32 = AtomicU32::new(0);
static OVF: AtomicU32 = AtomicU32::new(0);
static CUT: AtomicU32 = AtomicU32::new(0);
/// Buffers the reader gives up at (the DMA is about to lap it): an overrun.
const BACKLOG_LIMIT: usize = DESC - 16;
/// How long the DMA takes to fill a buffer, µs (one byte per sample).
const BUFFER_US: u32 = (DESC_BYTES as u64 * 1_000_000 / HZ as u64) as u32;
/// The reader's margin since boot, for the live text and the bench: the most buffers waiting
/// unread at once, the longest pause between two of its turns (ms), and the longest decoding of
/// one block (µs of CPU time; the block is `BLOCK * 4` samples = 16.4 ms of data).
static PEAK_BACKLOG: AtomicU32 = AtomicU32::new(0);
static LONGEST_PAUSE: AtomicU32 = AtomicU32::new(0);
static LONGEST_BLOCK_US: AtomicU32 = AtomicU32::new(0);
/// The target's bus wired the other way round (its SDA on pin 1), found from the traffic.
static SWAP: AtomicBool = AtomicBool::new(false);
/// What the bus is known to carry (the watch's values, the census): shared with `PORT_LIVE`, locked
/// for one transaction at a time.
static BUS: Mutex<CriticalSectionRawMutex, RefCell<Option<(Watch, Census)>>> =
    Mutex::new(RefCell::new(None));
static LA_STATE: Mutex<CriticalSectionRawMutex, RefCell<Option<(La<'static>, u32)>>> =
    Mutex::new(RefCell::new(None));
static LA_HOST_MS_AT: AtomicU32 = AtomicU32::new(0);

fn la_busy() -> bool {
    LA_STATE.lock(|l| {
        l.borrow()
            .as_ref()
            .is_some_and(|(la, _)| matches!(la.state, LaState::Armed | LaState::Capturing))
    })
}

/// The bus is wired the other way round (its SDA on pin 1), as the sniffer found it.
pub fn swapped() -> bool {
    SWAP.load(Ordering::Relaxed)
}

/// The camera's inputs from the bus pins again (the emulated device took the pads).
pub fn reroute() {
    route();
}

/// Sniffer on / off (C `sniff_enable`).
pub fn enable(on: bool) {
    WANT.store(on, Ordering::Relaxed);
    if on {
        WAKE.signal(());
    }
}

/// The sampler is running (C `port_sampling`).
#[expect(dead_code, reason = "used by the port's logic view (next step)")]
pub fn sampling() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Transactions logged (C `port_sniff_count`).
pub fn lines() -> u32 {
    LINES.load(Ordering::Relaxed)
}

/// The sniffer's part of `PORT_LIVE` (C `port_live_text`'s sniff branch).
pub fn live_text(out: &mut [u8], grove: bool) -> usize {
    let mut n = BUS.lock(|b| {
        let b = b.borrow();
        let Some((watch, census)) = b.as_ref() else {
            return 0;
        };
        let mut n = watch.text(out);
        for a in 0x08..=0x77u8 {
            if census.is_lost(a) {
                let mut o = Out {
                    buf: &mut out[n..],
                    n: 0,
                };
                let _ = writeln!(
                    o,
                    "0x{a:02X} LOST: unplugged / unpowered / SDA-SCL swapped?"
                );
                n += o.n;
            }
        }
        n
    });
    let mut o = Out {
        buf: &mut out[n..],
        n: 0,
    };
    if n == 0 {
        let _ = writeln!(o, "listening... nothing answered yet");
    }
    let _ = write!(o, "{} transactions", lines());
    let ovf = OVF.load(Ordering::Relaxed);
    if ovf > 0 {
        let _ = write!(o, "  {} overruns, {} cut", ovf, CUT.load(Ordering::Relaxed));
    }
    let peak = PEAK_BACKLOG.load(Ordering::Relaxed);
    let _ = write!(
        o,
        "  backlog peak {peak}/{BACKLOG_LIMIT} buffers ({} of {} ms), longest pause {} ms, longest block {} of {} us",
        peak * BUFFER_US / 1000,
        BACKLOG_LIMIT as u32 * BUFFER_US / 1000,
        LONGEST_PAUSE.load(Ordering::Relaxed),
        LONGEST_BLOCK_US.load(Ordering::Relaxed),
        (BLOCK * 4) as u32 / (HZ / 1_000_000)
    );
    let swap = if SWAP.load(Ordering::Relaxed) {
        if grove { "  SCL = pin 2" } else { "  SCL = D7" }
    } else {
        ""
    };
    let _ = writeln!(o, "{swap}");
    n += o.n;
    n
}

/// A watch line explained (`dmctl i2c explain`, C `port_i2c_explain`).
#[expect(dead_code, reason = "used by the port's logic view (next step)")]
pub fn explain(line: &str, out: &mut [u8]) -> usize {
    BUS.lock(|b| b.borrow().as_ref().map_or(0, |(w, _)| w.explain(line, out)))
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

// ── logic analyzer ──

/// `LA` wValue 1: arm with `trigger` for `bytes` of capture (C `port_la_arm`).
pub fn la_arm(trigger: u8, bytes: usize) -> bool {
    let trig = match trigger {
        0 => Trigger::Now,
        1 => Trigger::Edge,
        2 => Trigger::Start,
        _ => return false,
    };
    let ok = LA_STATE.lock(|l| {
        let mut l = l.borrow_mut();
        // no capture memory: the setup failed (state `Failed`), nothing could ever capture
        let Some((la, _)) = l.as_mut() else {
            return false;
        };
        let min = if trig == Trigger::Now {
            BLOCK
        } else {
            2 * BLOCK
        };
        let bytes = if bytes < min || bytes > LA_MEM {
            LA_MEM
        } else {
            bytes
        };
        la.cap = bytes / BLOCK * BLOCK;
        la.arm(trig);
        true
    });
    if ok {
        WAKE.signal(()); // starts the sampler if the sniffer is not running it
    }
    ok
}

/// A host polls the analyzer (keeps the logic view's capture alive).
pub fn la_host() {
    LA_HOST_MS_AT.store(
        (Instant::now().as_millis() as u32).max(1),
        Ordering::Relaxed,
    );
}

/// A host read the analyzer recently (C `port_la_host_busy`).
pub fn la_host_busy() -> bool {
    let t = LA_HOST_MS_AT.load(Ordering::Relaxed);
    t != 0 && u64::from((Instant::now().as_millis() as u32).wrapping_sub(t)) < LA_HOST_MS
}

/// `LA` status: state, trigger, len, trig, rate, block, cap, seq (26 bytes, LE), then the
/// sampler's state (0 stopped, 1 running, 2 failed; appended: a host reads the first 26 bytes
/// from a firmware without it).
pub fn la_status() -> [u8; 27] {
    let mut b = [0u8; 27];
    LA_STATE.lock(|l| {
        if let Some((la, seq)) = l.borrow().as_ref() {
            b[0] = la.state as u8;
            b[1] = la.trigger as u8;
            b[2..6].copy_from_slice(&(la.len as u32).to_le_bytes());
            b[6..10].copy_from_slice(&(la.trig as u32).to_le_bytes());
            b[18..22].copy_from_slice(&(la.cap as u32).to_le_bytes());
            b[22..26].copy_from_slice(&seq.to_le_bytes());
        }
    });
    b[10..14].copy_from_slice(&HZ.to_le_bytes());
    b[14..18].copy_from_slice(&(BLOCK as u32).to_le_bytes());
    b[26] = state() as u8;
    b
}

/// `LA_READ`: captured bytes from `off` (only when done).
pub fn la_read(off: usize, out: &mut [u8]) -> usize {
    LA_STATE.lock(|l| {
        let l = l.borrow();
        let Some((la, _)) = l.as_ref() else { return 0 };
        if la.state != LaState::Done || off >= la.len {
            return 0;
        }
        let n = out.len().min(la.len - off);
        out[..n].copy_from_slice(&la.mem()[off..off + n]);
        n
    })
}

/// The capture for the logic view: `f(capture, len, trig, state, seq)` under the lock.
pub fn la_with<T>(f: impl FnOnce(&[u8], usize, usize, LaState, u32) -> T) -> Option<T> {
    LA_STATE.lock(|l| {
        l.borrow()
            .as_ref()
            .map(|(la, seq)| f(la.mem(), la.len, la.trig, la.state, *seq))
    })
}

// ── the sampler ──

/// The camera's D0 / D1 from the bus pins (bit 0 = SCL, bit 1 = SDA; swapped with `SWAP`).
fn route() {
    let swap = SWAP.load(Ordering::Relaxed);
    let (scl, sda) = if swap { (43u8, 44u8) } else { (44, 43) };
    // the pads' inputs on (an output pad, e.g. the UART's TX, has its input off): only reading
    for pin in [43, 44] {
        esp_hal::peripherals::IO_MUX::regs()
            .gpio(pin)
            .modify(|_, w| w.fun_ie().set_bit());
    }
    let g = GPIO::regs();
    for (sig, pin) in [(SIG_CAM_D0, scl), (SIG_CAM_D1, sda)] {
        g.func_in_sel_cfg(sig).write(|w| unsafe {
            w.sel().set_bit();
            w.in_sel().bits(pin)
        });
    }
}

/// The peripherals the sampler owns.
pub struct Hw {
    /// The camera.
    pub lcd_cam: LCD_CAM<'static>,
    /// Its GDMA channel (0 = UART RX, 1 = display).
    pub dma: DMA_CH2<'static>,
    /// PCLK out and back in (unconnected).
    pub pclk: GPIO46<'static>,
    /// VSYNC (unconnected strapping pin).
    pub vsync: GPIO45<'static>,
}

/// GDMA channel 2 stopped (error EOF, descriptor error, out of descriptors): an overrun.
fn dma_stopped() -> bool {
    let raw = esp_hal::peripherals::DMA::regs()
        .ch(2)
        .in_int()
        .raw()
        .read();
    raw.in_err_eof().bit() || raw.in_dscr_err().bit() || raw.in_dscr_empty().bit()
}

fn dma_clear() {
    esp_hal::peripherals::DMA::regs()
        .ch(2)
        .in_int()
        .clr()
        .write(|w| {
            w.in_err_eof().clear_bit_by_one();
            w.in_dscr_err().clear_bit_by_one();
            w.in_dscr_empty().clear_bit_by_one()
        });
}

fn emit_i2c(line: &str) {
    let now = Instant::now().as_millis() as u32;
    let mut what = [0u8; 96];
    let Some((wn, (ev, addr))) = BUS.lock(|b| {
        let mut b = b.borrow_mut();
        let (watch, census) = b.as_mut()?;
        watch.feed(line, now);
        Some((watch.explain(line, &mut what), census.feed(line)))
    }) else {
        return;
    };
    // The line and what it means after "  = ", copied rather than formatted: a busy 400 kHz bus
    // has thousands of lines a second.
    let what = &what[..wn];
    let mut full = [0u8; 224];
    let mut n = line.len().min(full.len());
    full[..n].copy_from_slice(&line.as_bytes()[..n]);
    if !what.is_empty() {
        for part in [&b"  = "[..], what] {
            let m = part.len().min(full.len() - n);
            full[n..n + m].copy_from_slice(&part[..m]);
            n += m;
        }
    }
    let s = core::str::from_utf8(&full[..n]).unwrap_or("");
    // the scrollback keeps printable ASCII (it is built for a target's raw UART output)
    let mut ascii = [0u8; 224];
    let text = if s.is_ascii() {
        s
    } else {
        let mut k = 0;
        for ch in s.chars() {
            let rep: &[u8] = match ch {
                '→' => b"->",
                '←' => b"<-",
                '°' => b"",
                '…' => b"...",
                c if c.is_ascii() => &[c as u8][..],
                _ => b"?",
            };
            for &b in rep {
                if k < ascii.len() {
                    ascii[k] = b;
                    k += 1;
                }
            }
        }
        core::str::from_utf8(&ascii[..k]).unwrap_or("")
    };
    bridge::log_text(text);
    LINES.fetch_add(1, Ordering::Relaxed);
    let mut t = [0u8; 112];
    let mut o = Out { buf: &mut t, n: 0 };
    match (ev, addr) {
        (Event::New, Some(a)) => {
            let hint = dm_core::i2cdev::hint(a);
            let _ = write!(
                o,
                "(i2c: 0x{a:02X} answers{}{})",
                if hint.is_empty() { "" } else { ": " },
                hint
            );
        }
        (Event::Lost, Some(a)) => {
            let _ = write!(
                o,
                "(i2c: 0x{a:02X} stopped answering: unplugged, unpowered or SDA/SCL swapped?)"
            );
        }
        (Event::Back, Some(a)) => {
            let _ = write!(o, "(i2c: 0x{a:02X} answers again)");
        }
        _ => {}
    }
    let n = o.n;
    if n > 0 {
        bridge::log_text(core::str::from_utf8(&t[..n]).unwrap_or(""));
    }
}

fn emit_uart(k: usize, line: &str) {
    let pin = k ^ usize::from(SWAP.load(Ordering::Relaxed));
    let grove = bridge::grove();
    let name = match (pin, grove) {
        (0, true) => "pin 1",
        (0, false) => "D6",
        (_, true) => "pin 2",
        (_, false) => "D7",
    };
    let mut t = [0u8; 128];
    let mut o = Out { buf: &mut t, n: 0 };
    let _ = write!(o, "{name}> {line}");
    let n = o.n;
    bridge::log_text(core::str::from_utf8(&t[..n]).unwrap_or(""));
}

/// Packed bytes decoded between two yields: the power sampler shares core 1, and a whole
/// block's decoding (several ms) held it off — its rate fell to ~1.8 kS/s in a soak (found on HW).
const DECODE_STEP: usize = 256;
/// Words of a DMA buffer packed between two yields (a quarter of it), for the same reason.
const PACK_STEP: usize = DESC_BYTES / 4 / 4;

/// A packed block to the analyzer; true when the decoders want it too ([`decode`], in steps).
fn block(d: &mut Decoders, b: &[u8], ovf: bool, held_shown: &mut u8) -> bool {
    LA_STATE.lock(|l| {
        if let Some((la, seq)) = l.borrow_mut().as_mut()
            && matches!(la.state, LaState::Armed | LaState::Capturing)
            && la.feed(b)
        {
            *seq = seq.wrapping_add(1);
        }
    });
    if !WANT.load(Ordering::Relaxed) {
        return false; // capturing only
    }
    // a line never high through a whole block (16 ms): held low, not clocking
    let any = b.iter().fold(0u8, |a, &x| a | x);
    let held = u8::from(any & 0x55 == 0) | u8::from(any & 0xAA == 0) << 1;
    if held != *held_shown {
        bridge::log_text(match held {
            0 => "(i2c bus released)",
            1 => "(i2c bus: SCL held low)",
            2 => "(i2c bus: SDA held low)",
            _ => "(i2c bus: SCL and SDA held low: driven low, no pull-ups or not powered?)",
        });
        *held_shown = held;
    }
    if ovf {
        if d.sn.gap() {
            CUT.fetch_add(1, Ordering::Relaxed);
        }
        for u in &mut d.urx {
            u.gap();
        }
    }
    true
}

/// A step of a block to the decoders; false when it found the lines swapped (and rerouted them):
/// the rest of the block, sampled the old way round, is dropped.
fn decode(d: &mut Decoders, b: &[u8]) -> bool {
    d.sn.feed(b, emit_i2c);
    for (k, u) in d.urx.iter_mut().enumerate() {
        u.feed(b, |line| emit_uart(k, line));
    }
    let swapped = d.sn.lines() == Lines::Swapped;
    if swapped {
        d.sn = Sniffer::new(); // what was decoded so far was the wrong way round
    }
    if swapped {
        let swap = !SWAP.load(Ordering::Relaxed);
        SWAP.store(swap, Ordering::Relaxed);
        route();
        crate::emu::rewire(); // the emulated device's lines follow
        let grove = bridge::grove();
        bridge::log_text(match (swap, grove) {
            (true, true) => "(i2c: SDA on pin 1, SCL on pin 2 here: decoding them that way)",
            (true, false) => "(i2c: SDA on D6, SCL on D7 here: decoding them that way)",
            _ => "(i2c: SCL on pin 1 / D6 again)",
        });
    }
    !swapped
}

/// A PSRAM cache line: the ring's unit of allocation (64-byte aligned for the DMA and the cache).
#[repr(C, align(64))]
#[derive(Clone, Copy)]
struct Line([u8; 64]);

/// The sampler's DMA ring: `DESC` buffers of `DESC_BYTES` in PSRAM, their descriptors (internal
/// RAM) in a real circle, the owner bit not checked — the DMA never stops, as C's
/// `GDMA_FINAL_LINK_TO_HEAD`. (esp-hal's `DmaRxStreamBuf` links them in a line and re-links a
/// consumed one at the tail; the GDMA had already read the tail's empty `next` by then and stopped
/// every second or so — found on HW.) The reader finds the DMA's position from the GDMA's
/// "last EOF descriptor" register.
struct Ring {
    descs: &'static mut [DmaDescriptor; DESC],
    mem: &'static mut [u8],
}

// SAFETY: the descriptors and the buffers are 'static and stay valid while the camera owns the
// ring; each descriptor points at its own DESC_BYTES of the 64-byte aligned PSRAM memory.
unsafe impl DmaRxBuffer for Ring {
    type View = Ring;
    type Final = Ring;

    fn prepare(&mut self) -> Preparation {
        let base = self.descs.as_mut_ptr();
        for (i, d) in self.descs.iter_mut().enumerate() {
            d.reset_for_rx();
            d.set_size(DESC_BYTES);
            d.buffer = self.mem[i * DESC_BYTES..].as_mut_ptr();
            // SAFETY: (i + 1) % DESC is within the array.
            d.next = unsafe { base.add((i + 1) % DESC) };
        }
        Preparation {
            start: base,
            accesses_psram: true,
            burst_transfer: BurstConfig {
                external_memory: ExternalBurstConfig::Size32,
                internal_memory: InternalBurstConfig::Disabled,
            },
            check_owner: Some(false),
            auto_write_back: true,
        }
    }

    fn into_view(self) -> Ring {
        self
    }

    fn from_view(view: Ring) -> Ring {
        view
    }
}

/// The descriptor the GDMA last finished (its "last EOF descriptor" register), if it is ours.
fn dma_last(base: usize) -> Option<usize> {
    let a = esp_hal::peripherals::DMA::regs()
        .ch(2)
        .in_suc_eof_des_addr()
        .read()
        .bits() as usize;
    let d = size_of::<DmaDescriptor>();
    (a >= base && a < base + DESC * d && (a - base).is_multiple_of(d)).then(|| (a - base) / d)
}

/// The camera ring and the analyzer's capture memory.
pub struct Buffers {
    ring: &'static mut [Line],
    analyzer: &'static mut [u8],
}

/// Reserve and initialize the sampler's PSRAM before starting core 1. Initializing the
/// ring from its first task poll faulted in the ROM copy loop during clean OTA boots.
pub fn buffers() -> Option<Buffers> {
    Some(Buffers {
        ring: crate::psram::take(DESC * DESC_BYTES / 64, Line([0; 64]))?,
        analyzer: crate::psram::take(LA_MEM, 0u8)?,
    })
}

/// Sets the pixel clock up, then samples whenever the sniffer or the analyzer wants it.
#[embassy_executor::task]
#[allow(
    clippy::too_many_lines,
    reason = "one setup and one sampling loop, as sniff_task"
)]
pub async fn task(hw: Hw, buffers: Option<Buffers>) -> ! {
    // Static, not locals: an async fn builds a local array on the stack before moving it into the
    // future — 16 KB on core 1's stack overflowed it into whatever lay below (USB data corrupted
    // during OTA while sniffing, found on HW).
    static PACKED: ConstStaticCell<[u8; BLOCK]> = ConstStaticCell::new([0; BLOCK]);
    static PART: ConstStaticCell<[u8; DESC_BYTES / 4]> = ConstStaticCell::new([0; DESC_BYTES / 4]);
    static TIMER1: StaticCell<timer::Timer<'static, LowSpeed>> = StaticCell::new();
    static DESCS: StaticCell<[DmaDescriptor; DESC]> = StaticCell::new();
    let Some(Buffers { ring, analyzer }) = buffers else {
        bridge::log_text("(port sampler: no PSRAM for its ring)");
        set_state(SamplerState::Failed);
        loop {
            Timer::after(Duration::from_secs(3600)).await;
        }
    };
    LA_STATE.lock(|l| *l.borrow_mut() = Some((La::new(analyzer, BLOCK), 0)));
    // SAFETY: the lines are plain bytes; same memory, same lifetime.
    let mem: &'static mut [u8] =
        unsafe { core::slice::from_raw_parts_mut(ring.as_mut_ptr().cast::<u8>(), ring.len() * 64) };
    let mem_addr = mem.as_ptr() as usize;
    let descs = DESCS.init([DmaDescriptor::EMPTY; DESC]);
    let desc_addr = descs.as_ptr() as usize;
    let buf = Ring { descs, mem };

    // The pixel clock: LEDC timer 1 / channel 1 at 4 MHz on IO46, back in as PCLK. The LEDC is
    // shared with the backlight (timer 0 / channel 0); its clock is already on.
    let (pclk_in, pclk_out) = Flex::new(hw.pclk).split();
    // SAFETY: only timer 1 / channel 1 are touched here; the display owns timer 0 / channel 0.
    let mut ledc = Ledc::new(unsafe { LEDC::steal() });
    ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
    let t1 = TIMER1.init(ledc.timer::<LowSpeed>(timer::Number::Timer1));
    let _ = t1.configure(timer::config::Config {
        duty: timer::config::Duty::Duty1Bit,
        clock_source: timer::LSClockSource::APBClk,
        frequency: Rate::from_hz(HZ),
    });
    let mut ch1 = ledc.channel::<LowSpeed>(channel::Number::Channel1, pclk_out);
    let _ = ch1.configure(channel::config::Config {
        timer: &*t1,
        duty_pct: 50,
        drive_mode: esp_hal::gpio::DriveMode::PushPull,
    });

    // VSYNC: IO45 driven by us, inverted into the camera (high for a moment to start a frame).
    let mut vs = Flex::new(hw.vsync);
    vs.set_level(Level::Low);
    vs.set_input_enable(true);
    vs.set_output_enable(true);
    let vs_in = vs.peripheral_input().with_input_inverter(true);

    // The camera: its own clock 40 MHz (it samples PCLK), an EOF every DMA buffer.
    let lcd_cam = LcdCam::new(hw.lcd_cam);
    let cfg = CamConfig::default()
        .with_frequency(Rate::from_mhz(40))
        .with_eof_mode(EofMode::ByteLen((DESC_BYTES - 1) as u16));
    let Ok(cam) = Camera::new(lcd_cam.cam, hw.dma, cfg) else {
        bridge::log_text("(port sampler: no LCD_CAM)");
        set_state(SamplerState::Failed);
        loop {
            Timer::after(Duration::from_secs(3600)).await;
        }
    };
    // D0 / D1 come from the bus pins through the GPIO matrix (`route()` at every start) — not
    // through pin drivers: taking the pins (`Flex::new`) would reset them and cut the UART's TX off
    // IO43 (found on HW). The rest constant.
    let mut cam = cam
        .with_pixel_clock(pclk_in)
        .with_vsync(vs_in)
        .with_hsync(Level::High)
        .with_h_enable(Level::High)
        .with_data0(Level::Low)
        .with_data1(Level::Low)
        .with_data2(Level::Low)
        .with_data3(Level::Low)
        .with_data4(Level::Low)
        .with_data5(Level::Low)
        .with_data6(Level::Low)
        .with_data7(Level::Low);
    let mut buf = buf;
    let packed = PACKED.take();
    let part = PART.take();

    let mut dec = Decoders {
        sn: Sniffer::new(),
        urx: [UartRx::new(HZ, 115_200, 0), UartRx::new(HZ, 115_200, 1)],
    };
    // The last run was stopped by a flash operation (`hold`): carry on where it was, with a gap.
    let mut resume = false;
    loop {
        WAKE.wait().await;
        if !WANT.load(Ordering::Relaxed) && !la_busy() {
            resume = false;
            continue;
        }
        // Running from here (`hold` waits for ON to drop); a hold that came first wins.
        ON.store(true, Ordering::SeqCst);
        if HOLD.load(Ordering::SeqCst) {
            // a flash operation runs: try again after it (`release` may not come — `hold`
            // returned false when it saw the sampler not running yet)
            ON.store(false, Ordering::SeqCst);
            Timer::after(Duration::from_millis(1)).await;
            WAKE.signal(());
            continue;
        }
        let mut held_shown = 0u8;
        if resume {
            if dec.sn.gap() {
                CUT.fetch_add(1, Ordering::Relaxed);
            }
            for u in &mut dec.urx {
                u.gap();
            }
        } else {
            SWAP.store(false, Ordering::Relaxed);
            dec = Decoders {
                sn: Sniffer::new(),
                urx: [UartRx::new(HZ, 115_200, 0), UartRx::new(HZ, 115_200, 1)],
            };
            BUS.lock(|b| *b.borrow_mut() = Some((Watch::new(), Census::new())));
        }
        route();
        dma_clear();
        // the register still names the last run's descriptor until the first EOF of this one
        let stale = dma_last(desc_addr);
        vs.set_level(Level::High); // VSYNC (inverted) low…
        let transfer: CameraTransfer<'static, Ring> = match cam.receive(buf) {
            Ok(t) => t,
            Err((_, c, b)) => {
                cam = c;
                buf = b;
                bridge::log_text("(port sampler: the camera did not start)");
                set_state(SamplerState::Failed);
                ON.store(false, Ordering::SeqCst);
                continue;
            }
        };
        embassy_time::block_for(Duration::from_micros(10));
        vs.set_level(Level::Low); // …and high: the frame starts, every PCLK is a sample
        set_state(SamplerState::Running);
        let mut fill = 0;
        let mut ovf_seen = OVF.load(Ordering::Relaxed);
        let mut next = 0usize; // the next descriptor to read
        let mut started = false;
        let mut t_last = Instant::now();
        while WANT.load(Ordering::Relaxed) || la_busy() {
            let gap = t_last.elapsed().as_millis() as u32;
            t_last = Instant::now();
            if HOLD.load(Ordering::SeqCst) {
                break; // a flash operation: `release` restarts it
            }
            if dma_stopped() {
                OVF.fetch_add(1, Ordering::Relaxed);
                break; // restarted below
            }
            let last = dma_last(desc_addr);
            started |= last.is_some() && last != stale;
            let avail = match last {
                Some(l) if started => (l + 1 + DESC - next) % DESC,
                _ => 0,
            };
            if started {
                PEAK_BACKLOG.fetch_max(avail as u32, Ordering::Relaxed);
                LONGEST_PAUSE.fetch_max(gap, Ordering::Relaxed);
            }
            if avail == 0 {
                Timer::after(Duration::from_millis(2)).await;
                continue;
            }
            // The DMA is about to lap the reader (or did, unseen, over a long pause): what is
            // there now is partly overwritten — skip to the DMA's position, a gap for the decoders.
            if avail > BACKLOG_LIMIT || u64::from(gap) > 200 {
                OVF.fetch_add(1, Ordering::Relaxed);
                next = last.map_or(0, |l| (l + 1) % DESC);
                continue;
            }
            let at = mem_addr + next * DESC_BYTES;
            // SAFETY: invalidating the cache over memory only the DMA writes drops stale lines;
            // the descriptor is finished and the DMA is ≥ 16 buffers away from it. The buffers
            // are 64-byte aligned (`Line`), read as words.
            let chunk = unsafe {
                Cache_Invalidate_Addr(at as u32, DESC_BYTES as u32);
                core::slice::from_raw_parts(at as *const u32, DESC_BYTES / 4)
            };
            // in quarters (~30 µs each): the power sampler waits for each step at every await
            for (src, dst) in chunk.chunks(PACK_STEP).zip(part.chunks_mut(PACK_STEP)) {
                dm_core::la::pack_words(src, dst);
                embassy_futures::yield_now().await;
            }
            next = (next + 1) % DESC;
            let mut left = &part[..];
            while !left.is_empty() {
                let n = (BLOCK - fill).min(left.len());
                packed[fill..fill + n].copy_from_slice(&left[..n]);
                fill += n;
                left = &left[n..];
                if fill == BLOCK {
                    fill = 0;
                    let o = OVF.load(Ordering::Relaxed);
                    let ovf = o != ovf_seen;
                    ovf_seen = o;
                    if block(&mut dec, &packed[..], ovf, &mut held_shown) {
                        let mut cpu_us = 0;
                        for step in packed.chunks(DECODE_STEP) {
                            let t = Instant::now();
                            let more = decode(&mut dec, step);
                            cpu_us += t.elapsed().as_micros();
                            embassy_futures::yield_now().await;
                            if !more {
                                break;
                            }
                        }
                        LONGEST_BLOCK_US.fetch_max(cpu_us as u32, Ordering::Relaxed);
                    }
                }
            }
            embassy_futures::yield_now().await;
        }
        let (c, b) = transfer.stop();
        cam = c;
        buf = b;
        ON.store(false, Ordering::SeqCst);
        set_state(SamplerState::Stopped);
        // still wanted: a flash operation or the DMA stopped it — carry on (with a gap) when
        // `release` signals or right away
        let wanted = WANT.load(Ordering::Relaxed) || la_busy();
        resume |= wanted;
        if wanted && !HOLD.load(Ordering::SeqCst) {
            WAKE.signal(());
        }
    }
}
