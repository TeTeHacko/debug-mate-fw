//! The back LEDs' frames: the set rate steady, the measured one blinking, the line as UART
//! activity, the persisted off switch, and the Power / BAUD pages.
use dm_core::leds::{
    self, ACTIVITY_MS, BACKLIGHT, BLINK_MS, Traffic, View, back_frame, bar_frame, baud_frame,
    group_bit, group_of_baud,
};

const ON: u32 = 0; // (now / 250) even: the blink is on
const OFF: u32 = BLINK_MS; // … odd: off

#[test]
fn set_rate_is_steady_and_the_line_follows_activity() {
    // 115200 = index 5; no measurement; no traffic: the group only, the line dark
    for now in [ON, OFF] {
        assert_eq!(
            back_frame(View::Other, 5, None, false, now, true),
            group_bit(5)
        );
    }
    // traffic: the line lights too
    assert_eq!(
        back_frame(View::Other, 5, None, true, OFF, true),
        group_bit(5) | BACKLIGHT
    );
}

#[test]
fn a_different_measured_group_blinks_beside_the_steady_one() {
    let m = Some(2); // 19200
    assert_eq!(
        back_frame(View::Other, 5, m, false, ON, true),
        group_bit(5) | group_bit(2)
    );
    assert_eq!(
        back_frame(View::Other, 5, m, false, OFF, true),
        group_bit(5)
    );
    // 250 ms on / 250 ms off
    assert_eq!(
        back_frame(View::Other, 5, m, false, 2 * BLINK_MS, true),
        group_bit(5) | group_bit(2)
    );
}

#[test]
fn a_measured_rate_in_the_set_group_does_not_blink() {
    for now in [ON, OFF] {
        assert_eq!(
            back_frame(View::Other, 5, Some(5), false, now, true),
            group_bit(5)
        );
    }
    // 1 Mbaud set (index 9) and 2 Mbaud measured: both are "921600 and up"
    let g = group_of_baud(2_000_000);
    for now in [ON, OFF] {
        assert_eq!(
            back_frame(View::Other, 9, g, false, now, true),
            group_bit(8)
        );
    }
}

#[test]
fn back_leds_off_is_frame_zero_on_every_page() {
    for v in [View::Power(9), View::Baud(3), View::Other] {
        for now in [ON, OFF] {
            assert_eq!(back_frame(v, 5, Some(2), true, now, false), 0);
        }
    }
}

#[test]
fn power_and_baud_pages_are_as_before() {
    assert_eq!(
        back_frame(View::Power(4), 5, Some(2), false, OFF, true),
        bar_frame(4, true)
    );
    assert_eq!(
        back_frame(View::Baud(3), 5, None, false, ON, true),
        baud_frame(3, true)
    );
    assert_eq!(
        back_frame(View::Baud(3), 5, None, true, OFF, true),
        baud_frame(3, false)
    );
}

#[test]
fn group_of_a_measured_rate() {
    assert_eq!(group_of_baud(0), None);
    for (i, &r) in leds::BAUD_RATES.iter().take(9).enumerate() {
        assert_eq!(group_of_baud(r), Some(i as i32));
    }
    assert_eq!(group_of_baud(5_000_000), Some(8));
    assert_eq!(
        group_of_baud(74_880),
        Some(4),
        "57600 is nearer than 115200"
    );
    assert_eq!(group_of_baud(100_000), Some(5));
    assert_eq!(group_of_baud(300), Some(0));
}

#[test]
fn traffic_lights_the_line_for_60_ms_and_continuous_traffic_keeps_it() {
    let mut t = Traffic::new();
    assert!(!t.update(100, 0), "the first call only latches");
    assert!(!t.update(100, 50), "no traffic");
    assert!(t.update(101, 100), "a byte moved");
    assert!(t.update(101, 100 + ACTIVITY_MS - 1));
    assert!(!t.update(101, 100 + ACTIVITY_MS), "off again");
    // continuous traffic: lit at every look
    let mut c = 101;
    for now in (200..400).step_by(20) {
        c += 5;
        assert!(t.update(c, now));
    }
    assert!(!t.update(c, 400 + ACTIVITY_MS));
}

#[test]
fn traffic_survives_a_wrapping_clock_and_counter() {
    let mut t = Traffic::new();
    t.update(u32::MAX, u32::MAX - 10);
    assert!(t.update(0, u32::MAX - 5), "counter wrapped");
    assert!(t.update(0, 20), "clock wrapped, still inside 60 ms");
    assert!(!t.update(0, 70));
}
