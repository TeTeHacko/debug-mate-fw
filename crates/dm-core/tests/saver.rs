//! The screen saver's idle timer, wake rules and the `PREFS` argument parsing.

use dm_core::saver::{
    DEFAULT_MINUTES, ScreenSaver, prefs, prefs_disp_inside, prefs_uart_ts, prefs_wheel_invert,
    step, valid,
};

const MIN: u64 = 60_000;

#[test]
fn dims_after_the_idle_time_not_before() {
    let mut s = ScreenSaver::new(5, 1000);
    assert!(!s.tick(1000 + 5 * MIN - 1));
    assert!(s.tick(1000 + 5 * MIN));
    assert!(s.dimmed());
}

#[test]
fn never_does_not_dim() {
    let mut s = ScreenSaver::new(0, 0);
    assert!(!s.tick(100 * 60 * MIN));
}

#[test]
fn local_input_restarts_the_timer() {
    let mut s = ScreenSaver::new(1, 0);
    assert!(!s.local_input(50_000), "awake: the event acts");
    assert!(!s.tick(MIN + 10_000), "restarted at 50 s");
    assert!(s.tick(50_000 + MIN));
}

#[test]
fn the_first_input_while_dimmed_only_wakes() {
    let mut s = ScreenSaver::new(1, 0);
    assert!(s.tick(MIN));
    assert!(s.local_input(MIN + 5), "swallowed");
    assert!(!s.dimmed());
    assert!(!s.local_input(MIN + 10), "the next one acts");
    assert!(
        !s.tick(2 * MIN + 9),
        "the timer restarted by the second input"
    );
    assert!(s.tick(2 * MIN + 10));
}

#[test]
fn remote_wake_undims_and_restarts() {
    let mut s = ScreenSaver::new(1, 0);
    assert!(s.tick(MIN));
    s.wake(MIN + 1);
    assert!(!s.dimmed());
    assert!(!s.tick(2 * MIN));
    assert!(s.tick(2 * MIN + 1));
}

#[test]
fn changing_the_time_wakes_and_restarts_an_invalid_one_is_ignored() {
    let mut s = ScreenSaver::new(1, 0);
    assert!(s.tick(MIN));
    s.set_minutes(7, MIN + 1);
    assert_eq!(s.minutes(), 1);
    assert!(s.dimmed(), "nothing changed");
    s.set_minutes(30, MIN + 2);
    assert_eq!(s.minutes(), 30);
    assert!(!s.dimmed());
    assert!(!s.tick(MIN + 2 + 29 * MIN));
    assert!(s.tick(MIN + 2 + 30 * MIN));
    s.set_minutes(0, 40 * MIN);
    assert!(!s.tick(1000 * MIN), "never");
}

#[test]
fn same_value_does_not_restart() {
    let mut s = ScreenSaver::new(1, 0);
    s.set_minutes(1, 30_000);
    assert!(s.tick(MIN), "the timer kept running");
}

#[test]
fn new_with_garbage_is_the_default() {
    assert_eq!(ScreenSaver::new(3, 0).minutes(), DEFAULT_MINUTES);
    assert!(valid(0) && valid(1) && valid(5) && valid(10) && valid(30));
    assert!(!valid(2) && !valid(60) && !valid(0xFF));
}

#[test]
fn wheel_steps_stay_at_the_ends() {
    assert_eq!(step(0, false), 0);
    assert_eq!(step(0, true), 1);
    assert_eq!(step(10, true), 30);
    assert_eq!(step(30, true), 30);
    assert_eq!(step(5, false), 1);
    assert_eq!(step(77, true), 30, "garbage counts as the default 10");
}

#[test]
fn the_request_number_is_the_shared_one() {
    assert_eq!(dm_core::remote::req::PREFS, 0x30);
}

#[test]
fn prefs_keep_query_and_invalid() {
    assert_eq!(prefs(0xFFFF, 10, true), (10, true), "query");
    assert_eq!(prefs(0xFFFF, 0, false), (0, false));
    assert_eq!(prefs(0x01_05, 10, false), (5, true));
    assert_eq!(prefs(0x00_00, 10, true), (0, false), "never + LEDs off");
    assert_eq!(prefs(0x01_FF, 10, false), (10, true), "0xFF saver = keep");
    assert_eq!(prefs(0xFF_01, 10, false), (1, false), "0xFF LEDs = keep");
    assert_eq!(prefs(0x00_FF, 10, true), (10, false), "0xFF low = keep");
    assert_eq!(
        prefs(0x00_03, 10, true),
        (10, false),
        "invalid minutes kept"
    );
    assert_eq!(prefs(0x02_05, 10, true), (5, true), "invalid LEDs kept");
}

#[test]
fn prefs_rotation_from_windex() {
    use dm_core::saver::prefs_rotation;
    assert_eq!(prefs_rotation(0x0000, 1), 1, "0 keeps 180°");
    assert_eq!(prefs_rotation(0x0000, 0), 0, "0 keeps 0°");
    assert_eq!(prefs_rotation(0x0100, 1), 0, "1 → 0°");
    assert_eq!(prefs_rotation(0x0200, 0), 1, "2 → 180°");
    assert_eq!(prefs_rotation(0x0300, 1), 1, "3 is invalid: kept");
    assert_eq!(prefs_rotation(0x0201, 0), 1, "bit 0 (wake) does not matter");
    assert_eq!(prefs_rotation(0xFC00, 1), 1, "bits above 9 are ignored");
}

#[test]
fn prefs_boot_from_windex() {
    use dm_core::saver::prefs_boot;
    assert_eq!(prefs_boot(0x0000, 2), 2, "0 keeps");
    assert_eq!(prefs_boot(0x1000, 3), 0, "1 = menu");
    assert_eq!(prefs_boot(0x2000, 0), 1, "2 = power");
    assert_eq!(prefs_boot(0x3000, 0), 2, "3 = port");
    assert_eq!(prefs_boot(0x4000, 0), 3, "4 = last");
    for v in 5..8u16 {
        assert_eq!(prefs_boot(v << 12, 2), 2, "{v} ignored");
    }
    assert_eq!(
        prefs_boot(0x2201, 0),
        1,
        "rotation and wake bits do not matter"
    );
    assert_eq!(prefs_boot(0x8000, 2), 2, "bit 15 is not a boot bit");
}

#[test]
fn prefs_wheel_from_windex() {
    assert!(prefs_wheel_invert(0x0000, true), "0 keeps inverted");
    assert!(!prefs_wheel_invert(0x0000, false), "0 keeps normal");
    assert!(!prefs_wheel_invert(0x0002, true), "1 = normal");
    assert!(prefs_wheel_invert(0x0004, false), "2 = inverted");
    assert!(!prefs_wheel_invert(0x0006, false), "3 is invalid: kept");
    assert!(
        prefs_wheel_invert(0x0204, false),
        "bits 1..2 independent of rotation/wake"
    );
}

#[test]
fn prefs_runtime_ui_options_from_windex() {
    assert!(prefs_uart_ts(0x0000, true), "0 keeps timestamps on");
    assert!(!prefs_uart_ts(0x0000, false), "0 keeps off");
    assert!(!prefs_uart_ts(0x0010, true), "1 = off");
    assert!(prefs_uart_ts(0x0020, false), "2 = on");
    assert!(prefs_uart_ts(0x0030, true), "3 is invalid: kept");
    assert!(prefs_disp_inside(0x0000, true), "0 keeps inside");
    assert!(!prefs_disp_inside(0x0000, false), "0 keeps fill");
    assert!(!prefs_disp_inside(0x0040, true), "1 = fill");
    assert!(prefs_disp_inside(0x0080, false), "2 = inside");
    assert!(prefs_disp_inside(0x00C0, true), "3 is invalid: kept");
    assert!(
        prefs_uart_ts(0x00A0, false) && prefs_disp_inside(0x00A0, false),
        "both bits independent"
    );
}
