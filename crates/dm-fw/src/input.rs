//! Inputs — the Rust counterpart of `main/input.c`: the encoder wheel (pins sampled into the full-step
//! quadrature decoder) and the BOOT button (GPIO0). Debounce, short / long press and the decoder
//! are `dm_core::input` (host-tested). Events go to [`EVENTS`]; EP0 `INPUT` injects into it too.

use dm_core::input::{BtnAction, Button, Encoder};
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
        match btn.update(hw.button.is_low(), now_ms) {
            BtnAction::Short => {
                if !crate::ui::local_input() {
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
