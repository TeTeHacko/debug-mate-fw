//! Inputs — the Rust counterpart of `main/input.c`: the encoder wheel through PCNT (x4 quadrature,
//! glitch filter) and the BOOT button (GPIO0). Debounce, short / long press and counts → detents
//! are `dm_core::input` (host-tested). Events go to [`EVENTS`]; EP0 `INPUT` injects into it too.

use dm_core::input::{BtnAction, Button, encoder_steps};
use dm_core::ui::Ev;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant, Timer};
use esp_hal::gpio::{Input, InputConfig, Pull};
use esp_hal::pcnt::channel::{CtrlMode, EdgeMode};
use esp_hal::pcnt::unit::Unit;
use esp_hal::peripherals::{GPIO0, GPIO17, GPIO18};

const PERIOD_MS: u64 = 5;
/// The counter wraps back to 0 at ±LIMIT; deltas are unwrapped against it.
const LIMIT: i16 = 1000;
/// A right turn counted negative on this unit (C, 2026-12-06): flip so CW is positive.
const INVERT: bool = true;

/// UI input events (wheel, click, long press), in order.
pub static EVENTS: Channel<CriticalSectionRawMutex, Ev, 32> = Channel::new();

/// The encoder's counter unit and the button.
pub struct Hw {
    unit: Unit<'static, 0>,
    button: Input<'static>,
    _a: Input<'static>,
    _b: Input<'static>,
}

impl Hw {
    /// Encoder A = GPIO18, B = GPIO17 on PCNT unit 0 (both channels: x4), BOOT = GPIO0 (active low,
    /// external pull-up).
    pub fn new(
        unit: Unit<'static, 0>,
        a: GPIO18<'static>,
        b: GPIO17<'static>,
        boot: GPIO0<'static>,
    ) -> Self {
        let _ = unit.set_low_limit(Some(-LIMIT));
        let _ = unit.set_high_limit(Some(LIMIT));
        // 1 µs glitch filter (C: max_glitch_ns = 1000) at the 80 MHz APB clock.
        let _ = unit.set_filter(Some(80));
        unit.clear();
        let cfg = InputConfig::default().with_pull(Pull::Up);
        let a = Input::new(a, cfg);
        let b = Input::new(b, cfg);
        // As C: channel A counts on A's edges (rising −, falling +), B on B's (rising +, falling −);
        // the other signal's low level reverses the direction.
        let ch_a = &unit.channel0;
        ch_a.set_edge_signal(a.peripheral_input());
        ch_a.set_ctrl_signal(b.peripheral_input());
        ch_a.set_input_mode(EdgeMode::Increment, EdgeMode::Decrement);
        ch_a.set_ctrl_mode(CtrlMode::Reverse, CtrlMode::Keep);
        let ch_b = &unit.channel1;
        ch_b.set_edge_signal(b.peripheral_input());
        ch_b.set_ctrl_signal(a.peripheral_input());
        ch_b.set_input_mode(EdgeMode::Decrement, EdgeMode::Increment);
        ch_b.set_ctrl_mode(CtrlMode::Reverse, CtrlMode::Keep);
        unit.resume();
        let button = Input::new(boot, InputConfig::default());
        Self {
            unit,
            button,
            _a: a,
            _b: b,
        }
    }
}

/// Injects an event (EP0 `INPUT`, `dmctl press`); false when the queue is full.
pub fn inject(ev: Ev) -> bool {
    EVENTS.try_send(ev).is_ok()
}

/// Polls the encoder and the button every 5 ms.
#[embassy_executor::task]
pub async fn task(hw: Hw) -> ! {
    let mut btn = Button::new();
    let mut last = hw.unit.value();
    let mut accum = 0i32;
    loop {
        let now = hw.unit.value();
        let mut delta = i32::from(now) - i32::from(last);
        let lim = i32::from(LIMIT);
        if delta > lim / 2 {
            delta -= lim;
        } else if delta < -lim / 2 {
            delta += lim;
        }
        last = now;
        let mut steps = encoder_steps(&mut accum, delta);
        if INVERT {
            steps = -steps;
        }
        for _ in 0..steps.unsigned_abs() {
            let _ = EVENTS.try_send(if steps > 0 { Ev::Cw } else { Ev::Ccw });
        }
        let now_ms = Instant::now().as_millis() as u32;
        match btn.update(hw.button.is_low(), now_ms) {
            BtnAction::Short => {
                let _ = EVENTS.try_send(Ev::Click);
            }
            BtnAction::Long => {
                let _ = EVENTS.try_send(Ev::Long);
            }
            BtnAction::None => {}
        }
        Timer::after(Duration::from_millis(PERIOD_MS)).await;
    }
}
