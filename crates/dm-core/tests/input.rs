//! Port of `test_button()` / `test_encoder()` in `tests/native/test_ui.cpp`.
use dm_core::input::{BtnAction, Button, Encoder, encoder_steps, map_steps};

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

#[test]
fn encoder() {
    let mut acc = 0;
    assert_eq!((encoder_steps(&mut acc, 3), acc), (0, 3), "incomplete step");
    assert_eq!((encoder_steps(&mut acc, 1), acc), (1, 0), "completed step");
    assert_eq!(
        (encoder_steps(&mut acc, -9), acc),
        (-2, -1),
        "two back + remainder"
    );
    assert_eq!(
        (encoder_steps(&mut acc, 1), acc),
        (0, 0),
        "remainder cancels out"
    );
    assert_eq!(encoder_steps(&mut acc, 2), 0);
    assert_eq!(encoder_steps(&mut acc, -2), 0);
    assert_eq!(acc, 0, "jitter in place");
}

/// Feeds `(delta, pins)` samples every 5 ms and sums the steps; the trailing quiet time lets a rest happen.
fn run(enc: &mut Encoder, t: &mut u32, samples: &[(i32, u8)]) -> i32 {
    let mut steps = 0;
    for &(d, p) in samples {
        *t += 5;
        steps += enc.update(d, p, *t);
    }
    steps
}

/// 30 ms of an unchanged state.
const REST: [(i32, u8); 6] = [(0, 0); 6];

#[test]
fn encoder_clean_detents() {
    let (mut e, mut t) = (Encoder::new(), 0);
    // four counts through the pin states 1, 3, 2, 0, then rest
    assert_eq!(run(&mut e, &mut t, &[(1, 1), (1, 3), (1, 2), (1, 0)]), 1);
    assert_eq!(run(&mut e, &mut t, &REST), 0);
    assert_eq!(
        run(&mut e, &mut t, &[(-1, 2), (-1, 3), (-1, 1), (-1, 0)]),
        -1
    );
    assert_eq!(run(&mut e, &mut t, &REST), 0);
}

#[test]
fn encoder_bounce_at_a_detent_is_nothing() {
    let (mut e, mut t) = (Encoder::new(), 0);
    run(&mut e, &mut t, &REST);
    for d in [1, -1] {
        assert_eq!(run(&mut e, &mut t, &[(d, 1), (-d, 0)]), 0);
        assert_eq!(run(&mut e, &mut t, &REST), 0);
    }
    // a half-turn wobble that returns: +1 only, then at rest nothing more
    assert_eq!(run(&mut e, &mut t, &[(1, 1)]), 0);
    assert_eq!(run(&mut e, &mut t, &[(-1, 0)]), 0);
    assert_eq!(run(&mut e, &mut t, &REST), 0);
}

#[test]
fn encoder_three_count_detent_is_one_step() {
    let (mut e, mut t) = (Encoder::new(), 0);
    assert_eq!(run(&mut e, &mut t, &[(1, 1), (1, 3), (1, 2)]), 0);
    assert_eq!(run(&mut e, &mut t, &[(0, 2); 6]), 1, "rest completes it");
    // and the remainder is gone: the next full detent is exactly one step
    assert_eq!(run(&mut e, &mut t, &[(1, 3), (1, 1), (1, 0), (1, 2)]), 1);
    assert_eq!(run(&mut e, &mut t, &[(0, 2); 6]), 0);
}

#[test]
fn encoder_split_across_a_rest_is_one_step() {
    let (mut e, mut t) = (Encoder::new(), 0);
    assert_eq!(run(&mut e, &mut t, &[(1, 1), (1, 3)]), 0);
    assert_eq!(run(&mut e, &mut t, &[(0, 3); 6]), 1);
    assert_eq!(run(&mut e, &mut t, &[(1, 2), (1, 0)]), 0);
    assert_eq!(run(&mut e, &mut t, &REST), 1);
}

#[test]
fn encoder_fast_spin_and_reversal() {
    let (mut e, mut t) = (Encoder::new(), 0);
    // 5 detents in one burst, wheel never rests: a step per 4 counts
    let burst: Vec<(i32, u8)> = (0..20).map(|i| (1, (i % 4) as u8)).collect();
    assert_eq!(run(&mut e, &mut t, &burst), 5);
    assert_eq!(run(&mut e, &mut t, &REST), 0);
    // reversal mid-detent: +2 then -2 nets nothing
    assert_eq!(run(&mut e, &mut t, &[(1, 1), (1, 3), (-1, 1), (-1, 0)]), 0);
    assert_eq!(run(&mut e, &mut t, &REST), 0);
    // reversal then full detent back
    assert_eq!(
        run(&mut e, &mut t, &[(-1, 2), (-1, 3), (-1, 1), (-1, 0)]),
        -1
    );
}

#[test]
fn encoder_learns_any_rest_state() {
    let (mut e, mut t) = (Encoder::new(), 0);
    // resting in state 3 (a detent between pin transitions) works the same
    assert_eq!(run(&mut e, &mut t, &[(1, 2), (1, 0), (1, 1), (1, 3)]), 1);
    assert_eq!(run(&mut e, &mut t, &[(0, 3); 6]), 0);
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
