//! Pure input logic: the BOOT button (debounce, short / long press) and conversion of PCNT
//! quadrature counters into encoder steps — port of `dm_input.c`.
//!
//! Compared to stock: a long press is reported right after 1000 ms of holding (stock: only on
//! release), a short press on release within 500 ms, 500–1000 ms is ignored (like stock).

/// Debounce time of the button, ms.
pub const BTN_DEBOUNCE_MS: u32 = 50;
/// A release within this time after the press is a short press, ms.
pub const BTN_SHORT_MAX_MS: u32 = 500;
/// Holding this long reports a long press, ms.
pub const BTN_LONG_MS: u32 = 1000;
/// Quadrature counts per encoder detent.
pub const ENC_COUNTS_PER_DETENT: i32 = 4;
/// The A/B pins unchanged for this long mean the wheel rests (at a detent), ms.
pub const ENC_REST_MS: u32 = 20;

/// Result of [`Button::update`] (`dm_btn_action_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BtnAction {
    /// Nothing happened (`DM_BTN_NONE`).
    None,
    /// Short press, reported on release (`DM_BTN_SHORT`).
    Short,
    /// Long press, reported while held (`DM_BTN_LONG`).
    Long,
}

/// Debouncer and press classifier (`dm_button_t`). Times are wrapping `u32` milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Button {
    stable: bool,
    raw: bool,
    raw_since: u32,
    pressed_at: u32,
    long_fired: bool,
}

impl Button {
    /// Port of `dm_button_init()`: released, all times zero.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            stable: false,
            raw: false,
            raw_since: 0,
            pressed_at: 0,
            long_fired: false,
        }
    }

    /// Port of `dm_button_update()`: call periodically (e.g. every 5 ms) with the raw state and
    /// the time in ms.
    pub fn update(&mut self, pressed: bool, now_ms: u32) -> BtnAction {
        if pressed != self.raw {
            self.raw = pressed;
            self.raw_since = now_ms;
        }

        if self.raw != self.stable && now_ms.wrapping_sub(self.raw_since) >= BTN_DEBOUNCE_MS {
            self.stable = self.raw;
            if self.stable {
                self.pressed_at = self.raw_since;
                self.long_fired = false;
            } else if !self.long_fired
                && self.raw_since.wrapping_sub(self.pressed_at) < BTN_SHORT_MAX_MS
            {
                return BtnAction::Short;
            }
            return BtnAction::None;
        }

        if self.stable && !self.long_fired && now_ms.wrapping_sub(self.pressed_at) >= BTN_LONG_MS {
            self.long_fired = true;
            return BtnAction::Long;
        }
        BtnAction::None
    }
}

/// Port of `dm_encoder_steps()`: adds the counter delta (×4 quadrature) and returns whole steps
/// (+ = CW), leaving the remainder in `accum`.
pub fn encoder_steps(accum: &mut i32, delta_counts: i32) -> i32 {
    *accum = accum.wrapping_add(delta_counts);
    // Truncation toward zero: the remainder keeps the sign.
    let steps = *accum / ENC_COUNTS_PER_DETENT;
    *accum -= steps * ENC_COUNTS_PER_DETENT;
    steps
}

/// Wheel decoder that re-synchronises at every detent (the PCNT keeps counting; the A/B pin
/// levels tell when the wheel rests). With [`encoder_steps`] alone a bounce, a missed edge or a
/// detent that is not at a multiple of 4 counts leaves a remainder that never goes away, and
/// later detents fire early, late, twice or not at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Encoder {
    accum: i32,
    pins: u8,
    since: u32,
    rested: bool,
}

impl Encoder {
    /// A decoder with nothing counted.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            accum: 0,
            pins: 0,
            since: 0,
            rested: false,
        }
    }

    /// Call periodically (every 5 ms) with the counter delta since the last call, the raw levels
    /// of A / B (bit 0 / bit 1) and the time in ms; returns the steps (+ = the counter's
    /// positive direction). While the wheel moves a step is a full 4 counts; when the pins have
    /// been stable for [`ENC_REST_MS`] (a rest state: which one it is does not matter, it is
    /// learned) a leftover of 2 or more counts is one more step and the leftover is dropped, so
    /// every detent ends on a step boundary and a wobble that returns to its detent emits nothing.
    pub fn update(&mut self, delta_counts: i32, pins: u8, now_ms: u32) -> i32 {
        // any movement (a pin change or counted edges) restarts the rest timer
        if pins != self.pins || delta_counts != 0 {
            self.pins = pins;
            self.since = now_ms;
            self.rested = false;
        }
        let mut steps = encoder_steps(&mut self.accum, delta_counts);
        if !self.rested && now_ms.wrapping_sub(self.since) >= ENC_REST_MS {
            self.rested = true;
            if self.accum.abs() >= ENC_COUNTS_PER_DETENT / 2 {
                steps += self.accum.signum();
            }
            self.accum = 0;
        }
        steps
    }
}

/// Maps decoder steps to UI steps for the physical wheel: the unit's wiring direction (`INVERT`
/// in the firmware) flipped by the stored wheel-inversion setting. Applied only when physical
/// detents become CW / CCW; remote `INPUT` events are literal and bypass it.
#[must_use]
pub fn map_steps(steps: i32, wiring_invert: bool, wheel_invert: bool) -> i32 {
    if wiring_invert == wheel_invert {
        steps
    } else {
        -steps
    }
}
