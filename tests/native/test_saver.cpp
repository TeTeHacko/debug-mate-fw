// Host tests: the screen saver (dm_saver), the DM_REQ_PREFS wValue and the back-LED frames (dm_leds).
#include "check.h"
#include "dm_leds.h"
#include "dm_saver.h"

#include <initializer_list>

static void test_dim_and_wake()
{
    dm_saver_t s;
    dm_saver_init(&s, 5, 1000);
    CHECK(!dm_saver_tick(&s, 1000 + 5 * 60000 - 1) && !s.dimmed, "not yet");
    CHECK(dm_saver_tick(&s, 1000 + 5 * 60000) && s.dimmed, "dims after 5 minutes");
    CHECK(!dm_saver_tick(&s, 1000 + 6 * 60000), "dims once");
    CHECK(dm_saver_input(&s, 400000) && !s.dimmed, "the first input only wakes (swallowed)");
    CHECK(!dm_saver_input(&s, 400100), "the next one acts");
    CHECK(!dm_saver_tick(&s, 400100 + 5 * 60000 - 1), "the timer restarted by the input");
    CHECK(dm_saver_tick(&s, 400100 + 5 * 60000), "and dims again");
}

static void test_input_keeps_awake()
{
    dm_saver_t s;
    dm_saver_init(&s, 1, 0);
    for (uint32_t t = 30000; t < 600000; t += 30000) { // an input every 30 s
        CHECK(!dm_saver_input(&s, t) && !dm_saver_tick(&s, t), "never dims while used (%u)", t);
    }
}

static void test_never_and_wake()
{
    dm_saver_t s;
    dm_saver_init(&s, 0, 0);
    CHECK(!dm_saver_tick(&s, 0xFFFFFFF0u) && !s.dimmed, "0 = never dims");
    dm_saver_init(&s, 1, 0);
    dm_saver_tick(&s, 60000);
    CHECK(s.dimmed, "dimmed");
    CHECK(dm_saver_wake(&s, 70000) && !s.dimmed, "a remote wake undims and says it was dimmed");
    CHECK(!dm_saver_wake(&s, 70001), "waking an awake screen reports false");
    CHECK(!dm_saver_tick(&s, 70001 + 59999) && dm_saver_tick(&s, 70001 + 60000), "the wake restarted the timer");
}

static void test_set_minutes()
{
    dm_saver_t s;
    dm_saver_init(&s, 10, 0);
    dm_saver_tick(&s, 10 * 60000);
    CHECK(s.dimmed, "dimmed");
    CHECK(dm_saver_set_minutes(&s, 1, 700000) && s.minutes == 1 && !s.dimmed, "changing the time wakes");
    CHECK(!dm_saver_tick(&s, 700000 + 59999) && dm_saver_tick(&s, 700000 + 60000), "and restarts the timer");
    CHECK(!dm_saver_set_minutes(&s, 7, 800000) && s.minutes == 1, "an invalid value is ignored");
    dm_saver_wake(&s, 800000);
    CHECK(dm_saver_set_minutes(&s, 0, 800001) && s.minutes == 0, "never");
    CHECK(!dm_saver_tick(&s, 0xFFFFFFF0u), "never stays awake");
    dm_saver_init(&s, 99, 0);
    CHECK(s.minutes == 10, "an invalid initial value -> the default");
}

static void test_wrap()
{
    dm_saver_t s;
    dm_saver_init(&s, 1, 0xFFFFFF00u);
    CHECK(!dm_saver_tick(&s, 0xFFFFFF00u + 59000u) && dm_saver_tick(&s, 0xFFFFFF00u + 60000u), "millis wrap");
}

static void test_prefs_request()
{
    uint8_t m = 10, r = 0, bs = 0;
    bool b = true, w = false, ts = false, fit = false;
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0) == 0 && m == 10 && b && r == 0, "0xFFFF = query only");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFF05, 0) == DM_PREFS_SAVER_CHANGED && m == 5 && b, "saver only (LEDs keep)");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0x00FF, 0) == DM_PREFS_LEDS_CHANGED && m == 5 && !b, "LEDs only (saver keeps)");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0x0100 | 30, 0) == (DM_PREFS_SAVER_CHANGED | DM_PREFS_LEDS_CHANGED) && m == 30 && b,
          "both");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0x0100 | 30, 0) == 0, "no change reported when equal");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0x0200 | 7, 0) == 0 && m == 30 && b, "invalid values are kept");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFF00, 0) == DM_PREFS_SAVER_CHANGED && m == 0 && b, "0 = never is valid");
    // rotation: wIndex bits 8..9 (0 keep, 1 = 0 degrees, 2 = 180 degrees); bit 0 (wake) is not its business
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0200) == DM_PREFS_ROT_CHANGED && r == 1 && m == 0 && b, "180 degrees");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0200) == 0 && r == 1, "no change reported when equal");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0001) == 0 && r == 1, "wake only: rotation kept");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0300) == 0 && r == 1, "3 is invalid: kept");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0101) == DM_PREFS_ROT_CHANGED && r == 0, "0 degrees (with a wake)");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFF0A, 0x0200) == (DM_PREFS_SAVER_CHANGED | DM_PREFS_ROT_CHANGED) && m == 10 && r == 1,
          "saver and rotation together");
    // boot screen: wIndex bits 12..14 (0 keep, 1 menu, 2 power, 3 port, 4 last; 5..7 ignored)
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x3000) == DM_PREFS_BOOT_CHANGED && bs == 2, "boot: port");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x3000) == 0 && bs == 2, "no change reported when equal");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x4000) == DM_PREFS_BOOT_CHANGED && bs == 3, "boot: last");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x1000) == DM_PREFS_BOOT_CHANGED && bs == 0, "boot: menu");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x2000) == DM_PREFS_BOOT_CHANGED && bs == 1, "boot: power");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0000) == 0 && bs == 1, "0 keeps");
    for (unsigned v : {5u, 6u, 7u}) {
        CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, (uint16_t)(v << 12)) == 0 && bs == 1, "%u is ignored", v);
    }
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x4101) == (DM_PREFS_BOOT_CHANGED | DM_PREFS_ROT_CHANGED) && bs == 3 &&
              r == 0,
          "boot, rotation and wake bits are independent");
    // physical wheel direction: wIndex bits 1..2 (0 keep, 1 normal, 2 inverted, 3 ignored)
    CHECK(!w, "default wheel direction is not inverted");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0004) == DM_PREFS_WHEEL_CHANGED && w, "wheel inverted");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0004) == 0 && w, "no change reported when equal");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0002) == DM_PREFS_WHEEL_CHANGED && !w, "wheel normal");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0006) == 0 && !w, "3 is invalid: kept");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0001) == 0 && !w, "wake bit does not change the wheel");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFF1E, 0x0204) ==
              (DM_PREFS_SAVER_CHANGED | DM_PREFS_ROT_CHANGED | DM_PREFS_WHEEL_CHANGED) && m == 30 && r == 1 && w,
          "saver, rotation and wheel together");
    // runtime UI options: wIndex bits 4..5 = UART timestamps, bits 6..7 = display fit (0 keep, 1 off/fill, 2 on/inside, 3 ignored)
    CHECK(!ts && !fit, "runtime options default off");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0020) == DM_PREFS_UART_TS_CHANGED && ts && !fit,
          "UART timestamps on");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0020) == 0 && ts, "equal: no change");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0080) == DM_PREFS_DISP_INSIDE_CHANGED && fit,
          "display fit inside");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0050) ==
              (DM_PREFS_UART_TS_CHANGED | DM_PREFS_DISP_INSIDE_CHANGED) && !ts && !fit,
          "both off: 1 in each field");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0010) == 0 && !ts, "1 = off when already off");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0020) == DM_PREFS_UART_TS_CHANGED && ts, "2 = on");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0010) == DM_PREFS_UART_TS_CHANGED && !ts,
          "1 = off again");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0030) == 0 && !ts, "3 is invalid: kept");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x00C0) == 0 && !fit, "3 is invalid: kept (fit)");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0080) == DM_PREFS_DISP_INSIDE_CHANGED && fit,
          "2 = inside");
    CHECK(dm_prefs_request(&m, &b, &r, &bs, &w, &ts, &fit, 0xFFFF, 0x0040) == DM_PREFS_DISP_INSIDE_CHANGED && !fit,
          "1 = fill");
}

static dm_leds_scene_t other(int set, int measured, uint32_t until)
{
    dm_leds_scene_t s = {};
    s.page = DM_LEDS_PAGE_OTHER;
    s.back_leds = true;
    s.set_group = set;
    s.measured_group = measured;
    s.active_until_ms = until;
    return s;
}

static void test_rate_group()
{
    CHECK(dm_leds_rate_group(0) == -1, "no rate");
    CHECK(dm_leds_rate_group(4800) == 0 && dm_leds_rate_group(9600) == 1 && dm_leds_rate_group(115200) == 5,
          "presets");
    CHECK(dm_leds_rate_group(921600) == 8 && dm_leds_rate_group(3000000) == 8 && dm_leds_rate_group(5000000) == 8,
          "921600 and up = the last group");
    CHECK(dm_leds_rate_group(100000) == 5, "100000 -> 115200's group");
    CHECK(dm_leds_rate_group(300) == 0, "below the scale -> the first");
}

static void test_frame_other()
{
    uint16_t g1 = dm_leds_group_bit(1), g5 = dm_leds_group_bit(5);
    dm_leds_scene_t s = other(1, -1, 0);
    CHECK(dm_leds_frame(&s, 0) == g1, "set rate steady, line off without traffic");
    s = other(1, 1, 0);
    CHECK(dm_leds_frame(&s, 0) == g1, "measured = set: no blink");
    s = other(1, 5, 0);
    CHECK(dm_leds_frame(&s, 0) == (g1 | g5), "measured differs: blinks, on phase");
    CHECK(dm_leds_frame(&s, 249) == (g1 | g5), "still on");
    CHECK(dm_leds_frame(&s, 250) == g1, "off phase");
    CHECK(dm_leds_frame(&s, 500) == (g1 | g5), "on again");
    s = other(-1, 5, 0);
    CHECK(dm_leds_frame(&s, 0) == g5, "no set group: the measured one blinks alone");
    s = other(1, -1, 1000);
    CHECK(dm_leds_frame(&s, 999) == (g1 | DM_LEDS_BACKLIGHT), "line lit until the activity ends");
    CHECK(dm_leds_frame(&s, 1000) == g1, "then off");
    s = other(1, -1, 0xFFFFFFF0u);
    CHECK(dm_leds_frame(&s, 0xFFFFFFE0u) == (g1 | DM_LEDS_BACKLIGHT), "activity across the millis wrap");
    CHECK(dm_leds_frame(&s, 5) == g1, "...and ended");
}

static void test_frame_pages_and_off()
{
    dm_leds_scene_t s = {};
    s.back_leds = true;
    s.page = DM_LEDS_PAGE_POWER;
    s.bar = 3;
    CHECK(dm_leds_frame(&s, 0) == dm_leds_bar_frame(3, true), "Power: the bar graph and the line, as before");
    s.page = DM_LEDS_PAGE_BAUD;
    s.cursor_idx = 4;
    CHECK(dm_leds_frame(&s, 0) == dm_leds_baud_frame(4, true), "BAUD: cursor + line, on phase");
    CHECK(dm_leds_frame(&s, 1000) == dm_leds_baud_frame(4, false), "BAUD: 1 Hz");
    for (dm_leds_page_t p : {DM_LEDS_PAGE_OTHER, DM_LEDS_PAGE_BAUD, DM_LEDS_PAGE_POWER}) {
        s = other(1, 5, 100000);
        s.page = p;
        s.bar = 4;
        s.back_leds = false;
        CHECK(dm_leds_frame(&s, 0) == 0, "back LEDs off: frame 0 on page %d", (int)p);
    }
}

static void test_activity()
{
    dm_leds_activity_t a = {};
    dm_leds_activity_update(&a, 100, 1000); // the first sample only seeds (boot-time counters)
    CHECK((int32_t)(a.until_ms - 1000) <= 0, "no activity from the seed");
    dm_leds_activity_update(&a, 100, 1100);
    CHECK((int32_t)(a.until_ms - 1100) <= 0, "no traffic: off");
    dm_leds_activity_update(&a, 104, 1200);
    CHECK(a.until_ms == 1260, "a byte: lit for 60 ms");
    dm_leds_activity_update(&a, 104, 1250);
    CHECK(a.until_ms == 1260, "stays until then");
    dm_leds_activity_update(&a, 900, 1300);
    CHECK(a.until_ms == 1360, "continuous traffic keeps it lit");
    dm_leds_activity_update(&a, 0, 1400);
    CHECK(a.until_ms == 1460, "a counter change in any direction counts (wrap)");
}

int main()
{
    test_dim_and_wake();
    test_input_keeps_awake();
    test_never_and_wake();
    test_set_minutes();
    test_wrap();
    test_prefs_request();
    test_rate_group();
    test_frame_other();
    test_frame_pages_and_off();
    test_activity();
    return check_summary();
}
