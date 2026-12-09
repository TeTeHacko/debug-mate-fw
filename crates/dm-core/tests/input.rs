//! Port of `test_button()` / `test_encoder()` in `tests/native/test_ui.cpp`.
use dm_core::input::{BtnAction, Button, encoder_steps};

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
