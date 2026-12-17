//! Port of `test_button()` / `test_encoder()` in `tests/native/test_ui.cpp`.
use dm_core::input::{BtnAction, Button, Encoder, map_steps};

/// Simulates holding the button, sampling every 5 ms.
#[derive(Default)]
struct BtnRun {
    shorts: u32,
    longs: u32,
    t: u32,
    b: Button,
}

impl BtnRun {
    fn hold(&mut self, pressed: bool, ms: u32) {
        let end = self.t + ms;
        while self.t < end {
            match self.b.update(pressed, self.t) {
                BtnAction::Short => self.shorts += 1,
                BtnAction::Long => self.longs += 1,
                BtnAction::None => {}
            }
            self.t += 5;
        }
    }
}

#[test]
fn button() {
    let mut r = BtnRun::default(); // short click
    r.hold(false, 100);
    r.hold(true, 200);
    r.hold(false, 100);
    assert_eq!((r.shorts, r.longs), (1, 0), "short");

    let mut r = BtnRun::default(); // long press: reported while held, only once, release does nothing
    r.hold(true, 1100);
    assert_eq!(r.longs, 1, "long while held");
    r.hold(true, 2000);
    r.hold(false, 100);
    assert_eq!((r.shorts, r.longs), (0, 1), "long");

    let mut r = BtnRun::default(); // 500-1000 ms: nothing (stock "release")
    r.hold(true, 700);
    r.hold(false, 100);
    assert_eq!((r.shorts, r.longs), (0, 0), "medium");

    let mut r = BtnRun::default(); // bounces shorter than the debounce are ignored
    for _ in 0..10 {
        r.hold(true, 10);
        r.hold(false, 10);
    }
    r.hold(false, 100);
    assert_eq!((r.shorts, r.longs), (0, 0), "bounces");

    let mut r = BtnRun::default(); // two clicks in a row
    r.hold(true, 100);
    r.hold(false, 100);
    r.hold(true, 100);
    r.hold(false, 100);
    assert_eq!(r.shorts, 2, "two clicks");

    // millis (u32) overflow in the middle of a press
    let mut b = Button::new();
    let mut t: u32 = 0xFFFF_FF00;
    let mut longs = 0;
    for _ in 0..300 {
        if b.update(true, t) == BtnAction::Long {
            longs += 1;
        }
        t = t.wrapping_add(5);
    }
    assert_eq!(longs, 1, "wrap");
}

/// A wheel fed pin state by pin state (what the edge interrupts see), starting in the detent.
struct Wheel {
    e: Encoder,
    steps: i32,
}

impl Wheel {
    fn new() -> Self {
        Self {
            e: Encoder::new(),
            steps: 0,
        }
    }
    fn to(&mut self, states: &[u8]) {
        for &s in states {
            self.steps += self.e.feed(s);
        }
    }
    /// The counter's positive direction.
    fn cw(&mut self) {
        self.to(&[2, 0, 1, 3]);
    }
    fn ccw(&mut self) {
        self.to(&[1, 0, 2, 3]);
    }
}

#[test]
fn encoder_clean_detents() {
    let mut w = Wheel::new();
    (0..3).for_each(|_| w.cw());
    assert_eq!(w.steps, 3);
    (0..2).for_each(|_| w.ccw());
    assert_eq!(w.steps, 1);
}

#[test]
fn encoder_bounce_at_a_detent_is_nothing() {
    let mut w = Wheel::new();
    w.to(&[2, 3, 2, 3, 1, 3, 1, 3]);
    assert_eq!(w.steps, 0);
    assert_eq!(w.e, Encoder::new());
}

#[test]
fn encoder_chatter_inside_a_cycle_is_one_step() {
    let mut w = Wheel::new();
    w.to(&[2, 3, 2, 0, 2, 0, 1, 0, 1, 3]);
    assert_eq!(w.steps, 1);
}

#[test]
fn encoder_half_detent_falls_back() {
    let mut w = Wheel::new();
    w.to(&[2, 0, 2, 3]);
    assert_eq!(w.steps, 0);
    assert_eq!(w.e, Encoder::new());
    w.to(&[2, 0, 1, 0, 2, 3]);
    assert_eq!(w.steps, 0, "three quarters and back");
    w.cw();
    assert_eq!(w.steps, 1, "the next one is exact");
}

#[test]
fn encoder_skipped_state_drops_that_detent_only() {
    let mut w = Wheel::new();
    w.to(&[2, 1, 3]); // 2 → 1 is two edges at once
    assert_eq!(w.steps, 0);
    w.cw();
    assert_eq!(w.steps, 1);
}

#[test]
fn encoder_reversal_inside_a_cycle() {
    let mut w = Wheel::new();
    w.to(&[2, 0, 2, 3]);
    w.ccw();
    assert_eq!(w.steps, -1);
}

#[test]
fn encoder_slow_detents_with_pauses_are_one_step_each() {
    // the jumpy wheel: the old decoder gave 10 steps for these (a pause mid-detent was a rest)
    let mut w = Wheel::new();
    (0..5).for_each(|_| w.ccw());
    assert_eq!(w.steps, -5);
}

#[test]
fn encoder_recorded_slow_run() {
    // the unit, 2026-12-17: a slow counter-clockwise run, the pin states in order
    let mut w = Wheel::new();
    w.to(&[1, 0, 2, 3, 1, 0, 2, 3, 1, 0, 2, 3, 1, 0, 2, 3]);
    assert_eq!(w.steps, -4);
    // the wheel hesitating at 0: repeated identical states are no edges
    let mut v = Wheel::new();
    v.to(&[1, 1, 0, 0, 0, 2, 2, 3, 3]);
    assert_eq!(v.steps, -1);
}

#[test]
fn encoder_twenty_slow_and_twenty_fast() {
    let mut w = Wheel::new();
    (0..20).for_each(|_| w.cw());
    assert_eq!(w.steps, 20, "20 slow cw");
    (0..20).for_each(|_| w.ccw());
    assert_eq!(w.steps, 0, "20 fast ccw");
    (0..20).for_each(|_| w.to(&[2, 0, 1, 3]));
    assert_eq!(w.steps, 20, "20 fast cw, back to back");
}

#[test]
fn wheel_inversion_maps_only_the_physical_steps() {
    assert_eq!(map_steps(1, true, false), -1, "the wiring direction alone");
    assert_eq!(map_steps(1, true, true), 1, "the stored setting flips it");
    assert_eq!(map_steps(-2, true, true), -2, "both ways");
    assert_eq!(map_steps(3, false, false), 3);
    assert_eq!(map_steps(3, false, true), -3);
    assert_eq!(map_steps(0, true, true), 0);
}
