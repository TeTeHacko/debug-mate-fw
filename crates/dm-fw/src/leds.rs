//! LED shift registers: 2x 74HC595 (36 LEDs on 16 outputs), bit-banged — port of `main/leds.c`.
//!
//! Pins (`main/board.h`): DATA = GPIO9, CLOCK (SHCP) = GPIO7, LATCH (STCP) = GPIO8. A frame is 16
//! bits; which bit lights what (22 baud LEDs in 9 groups, the backlight LED bit 15 = U2 Q7, the
//! power bar graph) is `dm_core::leds`, this module only moves bits out.
//!
//! Callers (not wired yet; in C all of them are `main/ui.c`'s periodic LED update, one tick):
//! - the power page: `dm_core::leds::bar_frame(bar, true)` where the level is
//!   `dm_chart_led_level(power_take_peak())` of the last tick, falling back one group per tick;
//! - the baud page: `baud_frame(cursor, blink)` with the backlight bit blinking, other pages
//!   `baud_frame(current_baud_idx, true)`.
//!
//! The C version takes a mutex because several tasks may call it; here `write` needs `&mut self`,
//! so whoever shares the driver wraps it (an embassy `Mutex`) or keeps one owner task.

use esp_hal::gpio::{Level, Output, OutputConfig};
use esp_hal::peripherals::{GPIO7, GPIO8, GPIO9};

/// Driver of the two cascaded 74HC595.
pub struct Leds<'d> {
    data: Output<'d>,
    clock: Output<'d>,
    latch: Output<'d>,
    /// The last frame shifted out; `None` until the first write, which always goes out.
    last: Option<u16>,
}

impl<'d> Leds<'d> {
    /// Takes the pins by value; clock and latch start low. Nothing is shifted until [`Self::write`].
    #[must_use]
    pub fn new(data: GPIO9<'d>, clock: GPIO7<'d>, latch: GPIO8<'d>) -> Self {
        let cfg = OutputConfig::default();
        Self {
            data: Output::new(data, Level::Low, cfg),
            clock: Output::new(clock, Level::Low, cfg),
            latch: Output::new(latch, Level::Low, cfg),
            last: None,
        }
    }

    /// Shows `frame`; does nothing when it equals the last written one.
    ///
    /// Shifts MSB first (bit 15 ends at U2 Q7), then pulses LATCH. The latch holds the outputs
    /// while shifting, so there is no flicker.
    pub fn write(&mut self, frame: u16) {
        if self.last == Some(frame) {
            return;
        }
        for bit in (0..16).rev() {
            self.data.set_level(Level::from((frame >> bit) & 1 != 0));
            self.clock.set_high();
            self.clock.set_low();
        }
        self.latch.set_high();
        self.latch.set_low();
        self.last = Some(frame);
    }
}
