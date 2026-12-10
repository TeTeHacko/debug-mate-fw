//! Port of `test_leds()` in `tests/native/test_ui.cpp`: LED frame vs. stock `updateBaudLED()`.
use dm_core::leds::{self, BACKLIGHT, BAUD_COUNT, BAUD_GROUPS, BAUD_RATES};

/// Stock `DisplayContext::updateBaudLED()` verbatim, except that it returns `(dataB << 8) | dataA`.
fn stock_baud_frame(baud_index: i32, background: bool) -> u16 {
    let mut data_a: u8 = 0;
    let mut data_b: u8 = if background { 0b1000_0000 } else { 0 };
    if baud_index <= 6 {
        data_a |= 2 << baud_index;
    } else {
        data_b |= 1 << (baud_index - 7);
    }
    (u16::from(data_b) << 8) | u16::from(data_a)
}

#[test]
fn leds() {
    for i in 0..BAUD_GROUPS as i32 {
        for bg in [false, true] {
            assert_eq!(
                leds::baud_frame(i, bg),
                stock_baud_frame(i, bg),
                "idx={i} bg={bg}"
            );
        }
    }
    assert_eq!(leds::baud_frame(-1, true), BACKLIGHT, "no group");
    // the fast rates light the last group, "921600 and up"
    for i in BAUD_GROUPS as i32..BAUD_COUNT as i32 {
        assert_eq!(
            leds::baud_frame(i, false),
            leds::group_bit(BAUD_GROUPS as i32 - 1),
            "idx={i}"
        );
    }
    assert_eq!(
        leds::baud_frame(BAUD_COUNT as i32, false),
        0,
        "out of range"
    );
    assert_eq!(leds::bar_frame(0, false), 0, "bar 0");
    assert_eq!(leds::bar_frame(9, false), 0x03FE, "bar 9 = all 9 groups");
    assert_eq!(leds::bar_frame(42, true), 0x03FE | BACKLIGHT, "bar clamp");
    assert_eq!(leds::bar_frame(3, false), 0x000E, "bar 3");
    assert_eq!(leds::baud_index(115_200), Some(5));
    assert_eq!(leds::baud_index(4800), Some(0));
    assert_eq!(leds::baud_index(921_600), Some(8));
    assert_eq!(leds::baud_index(12345), None, "unknown baud");
    assert_eq!(leds::baud_index(1_000_000), Some(9));
    assert_eq!(leds::baud_index(5_000_000), Some(BAUD_COUNT - 1));
    assert_eq!(BAUD_RATES[BAUD_COUNT - 1], 5_000_000);
}
