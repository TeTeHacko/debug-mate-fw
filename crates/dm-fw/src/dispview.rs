//! The port's display view — the Rust counterpart of `main/dispview.c`: a board draws into the
//! Mate's screen over the UART bridge (Mate display protocol, `docs/DISPLAY.md`, decoded by
//! `dm_core::display`), and the wheel / button go back to it as HID key events.
//!
//! While the view is shown the bridge's RX task hands the received bytes here instead of to the
//! scrollback (frames are not text). It only copies them into [`QUEUE`] (64 KB of PSRAM, ~130 ms at
//! 5 Mbaud; what does not fit is dropped and counted) and [`task`] decodes them, as C's stream
//! buffer and decoder task. Decoding in the RX task itself made it wait for [`STATE`] while the UI
//! drew a frame and for the DEFLATE packets: RX turns of up to 45 ms, the UART's DMA ring overran
//! and its RX FIFO overflowed at 5 Mbaud (found on HW).
//! On a loss (bytes dropped, a damaged packet, a gap in the frame numbers) the view asks the board
//! for its mode and a whole frame ("hello"), at most once a second, as C does.

use core::cell::{RefCell, UnsafeCell};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use dm_core::display::{Rx, RxEvent, Screen, Wheel};
use dm_ui::fb::Canvas;
use embassy_sync::blocking_mutex::Mutex as BlockingMutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_time::Instant;
use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};

use crate::bridge;
use crate::cdcring::CdcRing;

/// The largest mode taken (pixels, one byte each: a palette index), as C's `CAP`.
const CAP: usize = 320 * 240;
/// "hello": the board answers with its mode and a whole frame (with the literal's trailing 0).
const HELLO: &[u8] = b"\0hello\r\n\0";
/// Received bytes waiting for the decoder (PSRAM), as C's `QUEUE`.
const QUEUE_LEN: usize = 64 * 1024;
/// Enter + Ctrl stay down this long (a game reads keys once a tic).
const CLICK_MS: u32 = 120;

struct State {
    rx: Rx,
    screen: Screen<&'static mut [u8]>,
    /// Loss counters already answered with a "hello".
    loss_seen: u32,
    last_hello_ms: u32,
    click_up_ms: Option<u32>,
}

static STATE: Mutex<CriticalSectionRawMutex, Option<State>> = Mutex::new(None);
/// The wheel's held key. Not in [`STATE`]: a detent must not wait for a frame draw or a decode
/// (both hold that lock for milliseconds), it goes out from the input task at once.
static WHEEL: BlockingMutex<CriticalSectionRawMutex, RefCell<Wheel>> =
    BlockingMutex::new(RefCell::new(Wheel {
        held: 0,
        release_ms: 0,
    }));
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// A new picture to show: the UI draws on it instead of polling (C's LVGL redraws on an
/// invalidation; a 10 ms redraw loop kept core 0 busy and USB waiting behind it).
pub static NEW_FRAME: embassy_sync::signal::Signal<CriticalSectionRawMutex, ()> =
    embassy_sync::signal::Signal::new();
/// The next decoded chunk starts the decoder afresh (nothing was fed while inactive).
static RESET: AtomicBool = AtomicBool::new(false);
/// Bytes from the RX task to [`task`]: producer [`feed`] (the RX task), consumer [`task`].
static QUEUE: CdcRing = CdcRing::new();
/// Bytes [`feed`] dropped because [`QUEUE`] was full (the decoder behind): a loss for the resync.
static DROPPED: AtomicU32 = AtomicU32::new(0);

/// Decoder counters since boot, for `DIAG` ([`diag`]): bytes fed, packets decoded, damaged packets
/// (`Rx::errors`), packets that did not fit (`Screen::bad`), gaps in the frame numbers
/// (`Screen::lost`), frames shown (`Screen::frames`), the longest decode of one chunk in µs.
static FED: AtomicU32 = AtomicU32::new(0);
static PACKETS: AtomicU32 = AtomicU32::new(0);
static RX_ERRORS: AtomicU32 = AtomicU32::new(0);
static BAD: AtomicU32 = AtomicU32::new(0);
static LOST: AtomicU32 = AtomicU32::new(0);
static FRAMES: AtomicU32 = AtomicU32::new(0);
static FEED_MAX_US: AtomicU32 = AtomicU32::new(0);
/// `Rx::errors` of decoders already replaced by a reset (keeps the counter cumulative).
static RX_ERRORS_OLD: AtomicU32 = AtomicU32::new(0);

/// The counters for `DIAG`, in order: bytes fed, packets decoded, damaged packets, packets that
/// did not fit, lost frames, frames shown, the longest decode of one chunk (µs).
pub fn diag() -> [u32; 7] {
    [
        FED.load(Ordering::Relaxed),
        PACKETS.load(Ordering::Relaxed),
        RX_ERRORS.load(Ordering::Relaxed),
        BAD.load(Ordering::Relaxed),
        LOST.load(Ordering::Relaxed),
        FRAMES.load(Ordering::Relaxed),
        FEED_MAX_US.load(Ordering::Relaxed),
    ]
}

/// The decompressor's state (~11 KB) for `inflate`.
struct Inflater(UnsafeCell<Option<DecompressorOxide>>);
// SAFETY: only `inflate` touches it, and `inflate` runs only inside `decode`, under `STATE`'s lock.
unsafe impl Sync for Inflater {}
static INFLATER: Inflater = Inflater(UnsafeCell::new(None));

/// DEFLATE-encoded pixels straight into the frame being built (raw deflate, as C's tinfl call).
fn inflate(input: &[u8], out: &mut [u8]) -> Option<usize> {
    // SAFETY: see `Inflater` — one caller at a time.
    let d = unsafe { &mut *INFLATER.0.get() }.as_mut()?;
    d.init();
    let (st, _, n) = decompress(
        d,
        input,
        out,
        0,
        inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
    );
    (st == TINFLStatus::Done).then_some(n)
}

fn now_ms() -> u32 {
    Instant::now().as_millis() as u32
}

/// Takes the frame buffers from PSRAM (once, at boot); without them the view stays "no frames".
pub fn init() {
    let (Some(build), Some(shown)) = (crate::psram::take(CAP, 0u8), crate::psram::take(CAP, 0u8))
    else {
        return;
    };
    let Some(queue) = crate::psram::take(QUEUE_LEN, 0u8) else {
        return;
    };
    QUEUE.init(queue);
    // SAFETY: before any `decode` (boot), so nobody else touches it.
    unsafe { *INFLATER.0.get() = Some(DecompressorOxide::new()) };
    let mut screen = Screen::new(build, shown);
    screen.inflate = Some(inflate);
    if let Ok(mut s) = STATE.try_lock() {
        *s = Some(State {
            rx: Rx::new(),
            screen,
            loss_seen: 0,
            last_hello_ms: 0,
            click_up_ms: None,
        });
    }
}

/// Shown or not (each UI tick); becoming active greets the board.
pub fn set_active(on: bool) {
    if on == ACTIVE.swap(on, Ordering::Relaxed) {
        return;
    }
    if on {
        RESET.store(true, Ordering::Relaxed);
        let _ = bridge::write(HELLO);
    }
}

/// The view is shown: received bytes belong here.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Received bytes (from the bridge's RX task): only queued, never waits.
pub fn feed(data: &[u8]) {
    let k = QUEUE.try_write(data);
    if k < data.len() {
        DROPPED.fetch_add((data.len() - k) as u32, Ordering::Relaxed);
    }
}

/// Decodes what [`feed`] queued on core 1's thread executor, below the power sampler.
#[embassy_executor::task]
pub async fn task() -> ! {
    let mut buf = [0u8; 2048];
    loop {
        let n = QUEUE.read(&mut buf).await;
        decode(&buf[..n]).await;
    }
}

async fn decode(data: &[u8]) {
    let mut g = STATE.lock().await;
    let Some(s) = g.as_mut() else { return };
    let started = Instant::now();
    if RESET.swap(false, Ordering::Relaxed) {
        RX_ERRORS_OLD.fetch_add(s.rx.errors, Ordering::Relaxed);
        s.rx = Rx::new();
    }
    let mut fresh = false;
    for &b in data {
        if let RxEvent::Packet { ty, payload } = s.rx.byte(b) {
            PACKETS.fetch_add(1, Ordering::Relaxed);
            fresh |= s.screen.apply(ty, payload, true);
        }
    }
    fresh |= s.screen.publish();
    if fresh {
        NEW_FRAME.signal(());
    }
    FED.fetch_add(data.len() as u32, Ordering::Relaxed);
    RX_ERRORS.store(
        RX_ERRORS_OLD.load(Ordering::Relaxed) + s.rx.errors,
        Ordering::Relaxed,
    );
    BAD.store(s.screen.bad, Ordering::Relaxed);
    LOST.store(s.screen.lost, Ordering::Relaxed);
    FRAMES.store(s.screen.frames, Ordering::Relaxed);
    FEED_MAX_US.fetch_max(started.elapsed().as_micros() as u32, Ordering::Relaxed);
    let loss = DROPPED.load(Ordering::Relaxed) + s.rx.errors + s.screen.bad + s.screen.lost;
    let now = now_ms();
    if loss != s.loss_seen && now.wrapping_sub(s.last_hello_ms) >= 1000 {
        s.loss_seen = loss;
        s.last_hello_ms = now;
        let _ = bridge::write(HELLO);
    }
}

/// Draws the board's picture if there is one (else false: the page shows its "no frames" text).
/// `corner_r` > 0 keeps the picture inside the rounded cut-out ("inside" fit).
pub async fn draw(canvas: &mut Canvas<'_>, corner_r: i32) -> bool {
    let g = STATE.lock().await;
    let Some(s) = g.as_ref() else { return false };
    if !s.screen.have {
        return false;
    }
    dm_ui::pages::dispview::draw_frame(canvas, &s.screen, corner_r);
    true
}

fn send(events: &[dm_core::display::KeyEvent]) {
    let mut out = [0u8; 64];
    let mut n = 0;
    for e in events {
        if let Some(k) = dm_core::display::key(e.usage, e.down, &mut out[n..]) {
            n += k;
        }
    }
    if n > 0 {
        let _ = bridge::write(&out[..n]);
    }
}

/// A wheel detent: HID Keypad 4 / 6 held while the wheel turns (`dispview_wheel`). Synchronous: the
/// key packet is written to the bridge before this returns.
pub fn wheel_now(usage: u8) {
    WHEEL.lock(|w| {
        let (ev, n) = w.borrow_mut().turn(usage, now_ms());
        send(&ev[..n]);
    });
}

/// The wheel's held key goes up when it stops (or the view closes).
pub fn wheel_tick() {
    let now = now_ms();
    let closed = !active();
    WHEEL.lock(|w| {
        if let Some(e) = w.borrow_mut().tick(now, closed) {
            send(&[e]);
        }
    });
}

/// The button: Enter + Ctrl down, up after `CLICK_MS` (`dispview_click`).
pub async fn click() {
    let mut g = STATE.lock().await;
    let Some(s) = g.as_mut() else { return };
    if s.click_up_ms.is_some() {
        return;
    }
    let ctrl = dm_core::display::KeyEvent {
        usage: 0xE0,
        down: true,
    };
    let enter = dm_core::display::KeyEvent {
        usage: 0x28,
        down: true,
    };
    send(&[ctrl, enter]);
    s.click_up_ms = Some(now_ms().wrapping_add(CLICK_MS));
}

/// Every UI tick: the button's keys go up after `CLICK_MS` or when the view closes.
pub async fn tick() {
    let mut g = STATE.lock().await;
    let Some(s) = g.as_mut() else { return };
    let now = now_ms();
    let closed = !active();
    if let Some(up) = s.click_up_ms
        && (closed || now.wrapping_sub(up) as i32 >= 0)
    {
        let enter = dm_core::display::KeyEvent {
            usage: 0x28,
            down: false,
        };
        let ctrl = dm_core::display::KeyEvent {
            usage: 0xE0,
            down: false,
        };
        send(&[enter, ctrl]);
        s.click_up_ms = None;
    }
}
