//! Port of `test_button()` / `test_encoder()` in `tests/native/test_ui.cpp`.
use dm_core::input::{
    BTN_CAL, BTN_DEBOUNCE_MS, BTN_FOLLOW_MS, BTN_LONG_MS, BtnAction, Button, Cadence, Encoder,
    HeldLong, map_steps,
};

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

/// Feeds press timings into a [`Cadence`] through a real [`Button`] (1 ms samples): `steps` are
/// (held, ms) pairs; returns how many times the reference matched.
fn feed(steps: &[(bool, u32)]) -> u32 {
    let mut b = Button::new();
    let mut c = Cadence::new();
    let (mut t, mut held, mut hits) = (1000u32, false, 0);
    for &(pressed, ms) in steps {
        for _ in 0..ms {
            let _ = b.update(pressed, t);
            if b.held() != held {
                held = b.held();
                if c.edge(held, t, &BTN_CAL) {
                    hits += 1;
                }
            }
            t += 1;
        }
    }
    hits
}

/// Press-length groups (in units) for the cadence tests.
const GROUPS: [&[u32]; 3] = [&[3], &[3], &[1, 1, 1, 1]];

/// Press timings for `groups` at `unit` ms per short press, the presses of a group one unit apart,
/// the groups `group_gap` units apart; `jitter` (percent, alternating sign) on every press and gap.
fn rhythm_of(groups: &[&[u32]], unit: u32, jitter: u32, group_gap: u32) -> Vec<(bool, u32)> {
    let mut v = vec![(false, 3000)];
    let mut sign = 1i64;
    let mut j = |ms: u32| {
        sign = -sign;
        (i64::from(ms) + sign * i64::from(ms) * i64::from(jitter) / 100) as u32
    };
    for (g, group) in groups.iter().enumerate() {
        if g > 0 {
            v.push((false, j(group_gap * unit)));
        }
        for (i, &len) in group.iter().enumerate() {
            if i > 0 {
                v.push((false, j(unit)));
            }
            v.push((true, j(len * unit)));
        }
    }
    v.push((false, 500));
    v
}

/// The reference timings.
fn rhythm(unit: u32, jitter: u32, group_gap: u32) -> Vec<(bool, u32)> {
    rhythm_of(&GROUPS, unit, jitter, group_gap)
}

#[test]
fn cadence_matches_at_any_speed() {
    for unit in [70, 100, 150, 200, 280, 400] {
        assert_eq!(feed(&rhythm(unit, 0, 3)), 1, "unit {unit} ms");
        assert_eq!(feed(&rhythm(unit, 20, 3)), 1, "unit {unit} ms, 20 % jitter");
    }
}

#[test]
fn cadence_accepts_independent_timing_variation() {
    let nominal = [720, 800, 720, 800, 200, 180, 200, 180, 200, 180, 200];
    // Test both ends of each interval independently through the button debouncer.
    for mask in 0..1 << nominal.len() {
        let mut steps = [(false, 0); 12];
        for (i, &ms) in nominal.iter().enumerate() {
            let percent = if mask & (1 << i) == 0 { 70 } else { 130 };
            steps[i] = (i % 2 == 0, ms * percent / 100);
        }
        steps[nominal.len()] = (false, BTN_DEBOUNCE_MS + 1);
        assert_eq!(feed(&steps), 1, "timing variant {mask:#x}");
    }
}

#[test]
fn cadence_rejects_regular_presses_even_with_separated_groups() {
    // Even the longest ordinary presses followed by the shortest ones in the same ±30% range
    // must not match, including when navigation leaves gaps between groups.
    let steps = [
        (true, 260),
        (false, 800),
        (true, 260),
        (false, 800),
        (true, 140),
        (false, 180),
        (true, 140),
        (false, 180),
        (true, 140),
        (false, 180),
        (true, 140),
        (false, 51),
    ];
    assert_eq!(feed(&steps), 0);
}

#[test]
fn cadence_long_parts_may_be_long_presses() {
    // at 400 ms per short press the long ones (1200 ms) pass the long press threshold
    assert!(u32::from(BTN_CAL[1]) > 3 * 400 && 3 * 400 > BTN_LONG_MS);
    assert!(u32::from(BTN_CAL[0]) <= dm_core::input::BTN_DEBOUNCE_MS);
    assert_eq!(feed(&rhythm(400, 10, 3)), 1);
}

#[test]
fn cadence_learns_the_speed_from_the_presses() {
    // the same timing slow after a fast one: each attempt carries its own short press length
    let mut steps = rhythm(80, 10, 3);
    steps.extend(rhythm(250, 10, 4));
    assert_eq!(feed(&steps), 2);
}

#[test]
fn cadence_rejects_other_rhythms() {
    // groups run together (no separator)
    assert_eq!(feed(&rhythm(120, 0, 1)), 0, "no separator");
    // the groups too far apart: unrelated groups
    assert_eq!(feed(&rhythm(120, 0, 10)), 0, "reset gap");
    // long presses only 1.5 times the short ones (the gaps fit that short press)
    assert_eq!(
        feed(&rhythm_of(&[&[3], &[3], &[2, 2, 2, 2]], 80, 0, 6)),
        0,
        "ratio below the window"
    );
    assert_eq!(
        feed(&rhythm_of(&[&[4], &[4], &[2, 2, 2, 2]], 80, 0, 6)),
        1,
        "the same at twice the short press"
    );
    // other timings differ in count, grouping or order
    for groups in [
        &[&[3][..], &[3], &[1, 1, 1]][..],
        &[&[3, 3], &[1, 1, 1, 1]],
        &[&[1, 1, 1, 1], &[3], &[3]],
        &[&[3, 3, 1], &[3, 3, 1]],
    ] {
        assert_eq!(feed(&rhythm_of(groups, 120, 0, 3)), 0, "{groups:?}");
    }
    // a press past the longest one forgets what came before
    let mut v = rhythm(120, 0, 3);
    v.insert(2, (false, 360));
    v.insert(3, (true, 2600));
    assert_eq!(feed(&v), 0, "a too long hold resets");
}

#[test]
fn cadence_window_slides_over_earlier_presses() {
    let mut v = vec![
        (false, 3000),
        (true, 120),
        (false, 150),
        (true, 400),
        (false, 150),
    ];
    v.extend(rhythm(120, 5, 3));
    assert_eq!(feed(&v), 1);
}

#[test]
fn cadence_match_release_is_also_a_short_press() {
    // The last press of the reference timing is short: the classifier reports a short press on
    // the same release that completes the match, so a host listening for the match must drop that
    // one press instead of forwarding it as a click.
    let mut b = Button::new();
    let mut c = Cadence::new();
    let (mut t, mut held) = (1000u32, false);
    let mut matched_with_short = false;
    for &(pressed, ms) in &rhythm(120, 0, 3) {
        for _ in 0..ms {
            let action = b.update(pressed, t);
            if b.held() != held {
                held = b.held();
                if c.edge(held, t, &BTN_CAL) {
                    matched_with_short = action == BtnAction::Short;
                }
            }
            t += 1;
        }
    }
    assert!(matched_with_short);
}

#[test]
fn held_long_exits_while_still_pressed_after_the_timing_window() {
    let mut button = Button::new();
    let mut held_long = HeldLong::new();
    let last = u32::from(BTN_CAL[1]);
    // Include a clock wrap, and leave the button down after the event.
    for elapsed in 0..last + 100 {
        let now = (u32::MAX - 700).wrapping_add(elapsed);
        let action = button.update(true, now);
        assert_eq!(
            held_long.filter(&button, action, now),
            if elapsed == last + 1 {
                BtnAction::Long
            } else {
                BtnAction::None
            },
            "elapsed {elapsed}"
        );
    }
}

#[test]
fn held_long_waits_for_a_possible_next_press() {
    let last = u32::from(BTN_CAL[1]);
    let deadline = last + BTN_DEBOUNCE_MS + BTN_FOLLOW_MS;
    for next_press in [false, true] {
        let mut button = Button::new();
        let mut held_long = HeldLong::new();
        for now in 0..deadline + 100 {
            // Release at the last valid moment. A following press can still be debouncing
            // just before the deadline.
            let pressed = now < last || (next_press && now >= deadline - 1);
            let action = button.update(pressed, now);
            assert_eq!(
                held_long.filter(&button, action, now),
                if !next_press && now == deadline {
                    BtnAction::Long
                } else {
                    BtnAction::None
                },
                "sample {now}, following press: {next_press}"
            );
        }
    }
}

#[test]
fn multistep_input_keeps_long_presses_in_the_timing_check() {
    let mut button = Button::new();
    let mut held_long = HeldLong::new();
    let mut cadence = Cadence::new();
    let mut now = 0;
    let mut matches = 0;
    for (pressed, ms) in rhythm(400, 0, 3) {
        for _ in 0..ms {
            let was_held = button.held();
            let action = button.update(pressed, now);
            assert_ne!(held_long.filter(&button, action, now), BtnAction::Long);
            if button.held() != was_held && cadence.edge(button.held(), now, &BTN_CAL) {
                matches += 1;
            }
            now += 1;
        }
    }
    assert_eq!(matches, 1);
}
