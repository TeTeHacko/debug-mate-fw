//! Pure input logic: the BOOT button (debounce, short / long press) and the encoder wheel's
//! full-step quadrature decoder — port of `dm_input.c`.
//!
//! Compared to stock: a long press is reported right after 1000 ms of holding (stock: only on
//! release), a short press on release within 500 ms, 500–1000 ms is ignored (like stock).

/// Debounce time of the button, ms.
pub const BTN_DEBOUNCE_MS: u32 = 50;
/// A release within this time after the press is a short press, ms.
pub const BTN_SHORT_MAX_MS: u32 = 500;
/// Holding this long reports a long press, ms.
pub const BTN_LONG_MS: u32 = 1000;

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

// The quadrature code is a Gray code: from the detent (A/B = 3) one direction walks 3 → 2 → 0 → 1 → 3, the
// other 3 → 1 → 0 → 2 → 3, one pin changing per edge. The decoder follows that walk: P1..P3 = 1..3 edges done
// in the positive direction (standing in pin state 2, 0, 1), N1..N3 the same in the negative one (1, 0, 2).
// Per state, NEXT[state][pin state]:
//   - the pin state it is standing in: nothing happened (repeated sample, contact chatter);
//   - the next state of the walk: progress;
//   - the previous one: the wheel went back one edge;
//   - the detent (3) before the end: the detent was not turned through, forget it, no step;
//   - any other state: an edge was skipped, the walk cannot be trusted, forget it, no step.
// Only P3 / N3 reaching the detent is a step. Same table as `dm_input.c`.
const REST: u8 = 0;
const P1: u8 = 1;
const P2: u8 = 2;
const P3: u8 = 3;
const N1: u8 = 4;
const N2: u8 = 5;
const N3: u8 = 6;

#[rustfmt::skip]
const NEXT: [[u8; 4]; 7] = [
    // pin state:  0     1     2     3
    /* REST */ [REST, N1,   P1,   REST], // 2: first edge positive, 1: first edge negative
    /* P1   */ [P2,   REST, P1,   REST], // at 2: 0 = on, 3 = back to the detent, 1 = skipped
    /* P2   */ [P2,   P3,   P1,   REST], // at 0: 1 = on, 2 = back one edge, 3 = skipped
    /* P3   */ [P2,   P3,   REST, REST], // at 1: 3 = the step, 0 = back one edge, 2 = skipped
    /* N1   */ [N2,   N1,   REST, REST], // at 1: 0 = on, 3 = back to the detent, 2 = skipped
    /* N2   */ [N2,   N1,   N3,   REST], // at 0: 2 = on, 1 = back one edge, 3 = skipped
    /* N3   */ [N2,   REST, N3,   REST], // at 2: 3 = the step, 0 = back one edge, 1 = skipped
];

/// The wheel: a full-step quadrature state machine. A step is emitted only when a whole cycle has
/// been walked in one direction and the pins are back in the detent state (A/B = 3): bounce, a
/// half-turned detent that falls back and a skipped (illegal) transition all return to the start
/// without a step. No timing, no counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Encoder {
    state: u8,
}

impl Encoder {
    /// A decoder resting in the detent.
    #[must_use]
    pub const fn new() -> Self {
        Self { state: REST }
    }

    /// Feeds the A/B state (bit 0 = A, bit 1 = B) after every edge; returns 0, +1 or -1. +1 is the
    /// direction 3 → 2 → 0 → 1 → 3 (the PCNT's positive direction of this unit).
    pub fn feed(&mut self, pins: u8) -> i32 {
        let pin = pins & 3;
        let from = self.state;
        self.state = NEXT[usize::from(from).min(6)][usize::from(pin)];
        match (from, pin) {
            (P3, 3) => 1,
            (N3, 3) => -1,
            _ => 0,
        }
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
