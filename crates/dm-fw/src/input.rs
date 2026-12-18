//! Inputs — the Rust counterpart of `main/input.c`: the encoder wheel (pins sampled into the full-step
//! quadrature decoder) and the BOOT button (GPIO0). Debounce, short / long press and the decoder
//! are `dm_core::input` (host-tested). Events go to [`EVENTS`]; EP0 `INPUT` injects into it too.

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use dm_core::input::{BTN_CAL, BtnAction, Button, Cadence, Encoder};
use dm_core::ui::Ev;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant, Timer};
use esp_hal::gpio::{Input, InputConfig, Pull};
use esp_hal::peripherals::{GPIO0, GPIO17, GPIO18};

const PERIOD_MS: u64 = 1;
/// A right turn counted negative on this unit (C, 2026-12-06): the wiring direction, flipped by
/// the stored physical wheel-inversion setting at mapping time (`dm_core::input::map_steps`).
const INVERT: bool = true;

/// UI input events (wheel, click, long press), in order.
pub static EVENTS: Channel<CriticalSectionRawMutex, Ev, 32> = Channel::new();

/// The encoder's pins and the button.
pub struct Hw {
    button: Input<'static>,
    a: Input<'static>,
    b: Input<'static>,
}

impl Hw {
    /// Encoder A = GPIO18, B = GPIO17 (pull-ups), BOOT = GPIO0 (active
    /// low, external pull-up).
    pub fn new(a: GPIO18<'static>, b: GPIO17<'static>, boot: GPIO0<'static>) -> Self {
        let cfg = InputConfig::default().with_pull(Pull::Up);
        let a = Input::new(a, cfg);
        let b = Input::new(b, cfg);
        let button = Input::new(boot, InputConfig::default());
        Self { button, a, b }
    }
}

/// Injects an event (EP0 `INPUT`, `dmctl press`); false when the queue is full.
pub fn inject(ev: Ev) -> bool {
    EVENTS.try_send(ev).is_ok()
}

/// The button held from the PC (EP0 `INPUT` 4 / 5, `dmctl press down|up`): it goes through the
/// same debounce and press timing as the real one.
static REMOTE_HELD: AtomicBool = AtomicBool::new(false);
/// When the PC pressed it (ms): a hold nobody releases ends after [`REMOTE_HOLD_MAX_MS`].
static REMOTE_SINCE: AtomicU32 = AtomicU32::new(0);
const REMOTE_HOLD_MAX_MS: u32 = 3000;

/// EP0 `INPUT`: 0..3 an event (CW, CCW, click, long press), 4 / 5 hold / release the button
/// itself (the PC times the press); false for anything else or a full queue.
pub fn request(value: u16) -> bool {
    const EVS: [Ev; 4] = [Ev::Cw, Ev::Ccw, Ev::Click, Ev::Long];
    match value {
        4 | 5 => {
            remote_hold(value == 4);
            true
        }
        v => EVS.get(usize::from(v)).is_some_and(|&ev| inject(ev)),
    }
}

/// Holds (`true`) or releases the button from the PC.
fn remote_hold(held: bool) {
    REMOTE_SINCE.store(Instant::now().as_millis() as u32, Ordering::Relaxed);
    REMOTE_HELD.store(held, Ordering::Relaxed);
}

/// Press timing is followed while the UI says so ([`listen`]).
static LISTEN: AtomicBool = AtomicBool::new(false);
/// The timing matched; the UI takes it ([`take_match`]).
static MATCHED: AtomicBool = AtomicBool::new(false);

/// Follow press timing (while the UI asks) or not.
pub fn listen(on: bool) {
    LISTEN.store(on, Ordering::Relaxed);
}

/// Press starts since boot (wrapping) and the time of the last release (ms, wrapping).
static PRESSES: AtomicU32 = AtomicU32::new(0);
static RELEASED_AT: AtomicU32 = AtomicU32::new(0);
static HELD: AtomicBool = AtomicBool::new(false);

/// The button now: held, press starts since boot, ms since the last release (0 while held).
pub fn press_state() -> (bool, u32, u32) {
    let held = HELD.load(Ordering::Relaxed);
    let since = if held {
        0
    } else {
        (Instant::now().as_millis() as u32).wrapping_sub(RELEASED_AT.load(Ordering::Relaxed))
    };
    (held, PRESSES.load(Ordering::Relaxed), since)
}

/// Whether the press timing matched since the last call.
pub fn take_match() -> bool {
    MATCHED.swap(false, Ordering::Relaxed)
}

/// Drops the queued UI events: the presses of a matched timing check were inputs of that check,
/// not clicks for the panel.
pub fn clear_events() {
    while EVENTS.try_receive().is_ok() {}
}

/// The wheel: the pins are sampled every millisecond (no GPIO interrupt: an edge interrupt next to
/// the flash writes of an update or a settings save ended in "interrupt watchdog" resets) and every
/// sample goes to the full-step decoder (`dm_core::input::Encoder`), which does not care about the
/// rate as long as it sees each Gray-code state — edges of a fast turn are 5 ms apart or more.
/// A detent is sent on at once: in the display view as the key packet to the board (from here,
/// not through the UI loop, which waits for frame draws), elsewhere as an event for the UI.
#[embassy_executor::task]
pub async fn task(hw: Hw) -> ! {
    let mut btn = Button::new();
    let mut enc = Encoder::new();
    let mut cadence = Cadence::new();
    let mut held = false;
    loop {
        let pins = u8::from(hw.a.is_high()) | (u8::from(hw.b.is_high()) << 1);
        let raw = enc.feed(pins);
        // Only the physical detents are mapped here; remote INPUT events stay literal.
        let steps = dm_core::input::map_steps(raw, INVERT, crate::ui::wheel_inverted());
        // a dimmed screen is only woken by the first input: it does not act
        if steps != 0 && !crate::ui::local_input() {
            for _ in 0..steps.unsigned_abs() {
                if crate::dispview::active() {
                    crate::dispview::wheel_now(if steps > 0 { 0x5E } else { 0x5C });
                } else {
                    let _ = EVENTS.try_send(if steps > 0 { Ev::Cw } else { Ev::Ccw });
                }
            }
        }
        crate::dispview::wheel_tick();
        let now_ms = Instant::now().as_millis() as u32;
        let mut remote = REMOTE_HELD.load(Ordering::Relaxed);
        if remote && now_ms.wrapping_sub(REMOTE_SINCE.load(Ordering::Relaxed)) >= REMOTE_HOLD_MAX_MS
        {
            REMOTE_HELD.store(false, Ordering::Relaxed);
            remote = false;
        }
        let action = btn.update(hw.button.is_low() || remote, now_ms);
        let mut matched = false;
        if btn.held() != held {
            held = btn.held();
            if held {
                PRESSES.fetch_add(1, Ordering::Relaxed);
            } else {
                RELEASED_AT.store(now_ms, Ordering::Relaxed);
            }
            HELD.store(held, Ordering::Relaxed);
            if LISTEN.load(Ordering::Relaxed) {
                if cadence.edge(held, now_ms, &BTN_CAL) {
                    MATCHED.store(true, Ordering::Relaxed);
                    matched = true;
                    crate::ui::wake();
                }
            } else {
                cadence.reset();
            }
        }
        match action {
            BtnAction::Short => {
                // the release that completed the check is not a click of its own
                if !matched && !crate::ui::local_input() {
                    let _ = EVENTS.try_send(Ev::Click);
                }
            }
            BtnAction::Long => {
                if !crate::ui::local_input() {
                    let _ = EVENTS.try_send(Ev::Long);
                }
            }
            BtnAction::None => {}
        }
        Timer::after(Duration::from_millis(PERIOD_MS)).await;
    }
}
