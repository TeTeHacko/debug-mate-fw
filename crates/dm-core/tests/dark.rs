//! The `DARK` request flags: set from wValue, query, cleared by local input / a backlight set.
use dm_core::dark::{BACKLIGHT_OFF, Dark, LEDS_OFF, QUERY};
use dm_core::remote::req;

#[test]
fn request_number() {
    assert_eq!(req::DARK, 0x2f);
}

#[test]
fn set_query_and_reset() {
    let mut d = Dark::new();
    assert_eq!(d.request(QUERY), 0, "starts lit");
    assert_eq!(d.request(3), 3);
    assert!(d.leds_off() && d.backlight_off());
    assert_eq!(d.request(QUERY), 3, "query changes nothing");
    assert_eq!(d.request(2), 2, "the request sets both flags, not just one");
    assert!(!d.leds_off() && d.backlight_off());
    assert_eq!(d.request(1), LEDS_OFF);
    assert_eq!(d.request(0), 0, "0 = everything back on");
    assert_eq!(d.request(0xFF00 | 3), 3, "only bits 0 and 1 count");
    assert_eq!(d.request(0x100), 0, "unknown bits alone are not dark");
}

#[test]
fn local_input_clears_both() {
    let mut d = Dark::new();
    d.request(3);
    d.local_input();
    assert_eq!(d.flags(), 0);
}

#[test]
fn backlight_set_clears_only_backlight_flag() {
    let mut d = Dark::new();
    d.request(3);
    d.backlight_set();
    assert_eq!(d.flags(), LEDS_OFF);
    d.request(BACKLIGHT_OFF.into());
    d.backlight_set();
    assert_eq!(d.flags(), 0);
}
