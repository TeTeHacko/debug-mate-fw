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

/// Press-timing calibration of the button, `BTN_CAL[i]` (see [`Cadence`]): 0 the shortest press
/// that counts and 1 the longest one (ms; past [`BTN_LONG_MS`], so a long press can be part of a
/// timing check); 2 / 3 the window of the long-to-short press ratio and 4 / 5 the gap classes
/// (group separator, reset), both in sixteenths of the short press; 6 / 7 the reference timing
/// code and its group mask.
pub const BTN_CAL: [u16; 8] = [30, 2400, 30, 112, 32, 128, 0x70, 0x03];

/// How long the button has to stay released after a held-back long press ([`HeldLong`]) before
/// it counts, ms: the time another press could still follow.
pub const BTN_FOLLOW_MS: u32 = 1500;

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

impl Button {
    /// The debounced state: true while the button is held.
    #[must_use]
    pub const fn held(&self) -> bool {
        self.stable
    }
}

/// A long press held back while it can still be part of a timing check.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeldLong {
    /// The start time of the press being held back.
    at: Option<u32>,
}

impl HeldLong {
    /// Nothing held back.
    #[must_use]
    pub const fn new() -> Self {
        Self { at: None }
    }

    /// Forgets a held-back long press.
    pub fn clear(&mut self) {
        self.at = None;
    }

    /// Filters the sampled button's action while timing is checked. A new press cancels the
    /// pending action. A hold beyond the longest valid press or a quiet release lets it through.
    pub fn filter(&mut self, button: &Button, action: BtnAction, now_ms: u32) -> BtnAction {
        if action == BtnAction::Long {
            self.at = Some(button.pressed_at);
        }
        let Some(at) = self.at else {
            return action;
        };
        if button.pressed_at != at {
            self.clear();
            return action;
        }
        // Wait for a transition that's still debouncing, so a valid release or a following
        // press near the deadline can reach the timing check.
        if button.raw == button.stable
            && if button.held() {
                now_ms.wrapping_sub(at) > u32::from(BTN_CAL[1])
            } else {
                now_ms.wrapping_sub(button.raw_since) >= BTN_FOLLOW_MS + BTN_DEBOUNCE_MS
            }
        {
            self.clear();
            return BtnAction::Long;
        }
        BtnAction::None
    }
}

/// Most presses a [`Cadence`] window can hold.
const CADENCE_MAX: usize = 15;

/// Press timings compared with the reference of a [`BTN_CAL`]-style table. It needs no fixed
/// speed: the short press's length is learnt from the presses being compared (the mean of the
/// short ones), and the long presses, the ratio and the gaps are judged against it. Feed it the
/// debounced edges ([`Button::held`]); it compares on every release, over the last presses (a
/// sliding window: whatever came before does not matter).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cadence {
    /// Press lengths, oldest first (ms).
    press: [u16; CADENCE_MAX],
    /// The gap before each press (ms, saturated).
    gap: [u16; CADENCE_MAX],
    n: usize,
    down_at: Option<u32>,
    up_at: Option<u32>,
    gap_before: u16,
}

impl Cadence {
    /// Nothing seen yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            press: [0; CADENCE_MAX],
            gap: [0; CADENCE_MAX],
            n: 0,
            down_at: None,
            up_at: None,
            gap_before: u16::MAX,
        }
    }

    /// Forgets the presses seen so far.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// A debounced edge at `now_ms` (`held` = the new state); true when the presses up to this
    /// release match the reference of `cal` (the window then starts over).
    pub fn edge(&mut self, held: bool, now_ms: u32, cal: &[u16; 8]) -> bool {
        if held {
            self.gap_before = self
                .up_at
                .map_or(u16::MAX, |up| sat16(now_ms.wrapping_sub(up)));
            self.down_at = Some(now_ms);
            return false;
        }
        let Some(down) = self.down_at.take() else {
            return false;
        };
        self.up_at = Some(now_ms);
        let len = now_ms.wrapping_sub(down);
        if len < u32::from(cal[0]) {
            return false; // a bounce: as if it was not there
        }
        if len > u32::from(cal[1]) {
            self.n = 0;
            return false;
        }
        if self.n == CADENCE_MAX {
            self.press.copy_within(1.., 0);
            self.gap.copy_within(1.., 0);
            self.n -= 1;
        }
        self.press[self.n] = sat16(len);
        self.gap[self.n] = self.gap_before;
        self.n += 1;
        if self.matches(cal) {
            self.n = 0;
            return true;
        }
        false
    }

    fn matches(&self, cal: &[u16; 8]) -> bool {
        let word = u32::from(cal[6]);
        if word < 2 {
            return false;
        }
        let k = word.ilog2() as usize; // presses in the reference code
        if k > CADENCE_MAX || self.n < k {
            return false;
        }
        let start = self.n - k;
        let long_at = |i: usize| word >> (k - 1 - i) & 1 != 0;
        let (mut short_min, mut short_max, mut short_sum, mut shorts) = (u32::MAX, 0, 0, 0);
        let (mut long_min, mut long_max) = (u32::MAX, 0);
        for i in 0..k {
            let p = u32::from(self.press[start + i]);
            if long_at(i) {
                long_min = long_min.min(p);
                long_max = long_max.max(p);
            } else {
                short_min = short_min.min(p);
                short_max = short_max.max(p);
                short_sum += p;
                shorts += 1;
            }
        }
        if shorts == 0 || shorts == k as u32 {
            return false; // both kinds are needed to learn the speed from
        }
        if long_min * 16 < u32::from(cal[2]) * short_max
            || long_max * 16 > u32::from(cal[3]) * short_min
        {
            return false;
        }
        let unit = short_sum / shorts;
        let mask = u32::from(cal[7]);
        (0..k - 1).all(|i| {
            let g = u32::from(self.gap[start + i + 1]) * 16;
            if mask >> i & 1 != 0 {
                g >= u32::from(cal[4]) * unit && g < u32::from(cal[5]) * unit
            } else {
                g < u32::from(cal[4]) * unit
            }
        })
    }
}

fn sat16(v: u32) -> u16 {
    u16::try_from(v).unwrap_or(u16::MAX)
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
