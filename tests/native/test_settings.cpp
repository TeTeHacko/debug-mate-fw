// Host tests: settings defaults/validation and the deferred NVS save.
#include "check.h"
#include "dm_settings.h"
#include "dm_ui.h"

#include <initializer_list>

static void test_defaults_sanitize()
{
    dm_settings_t s;
    dm_settings_defaults(&s);
    CHECK(s.grove && s.baud == 9600 && s.power_view == 0 && s.backlight == 100, "defaults Grove/9600/0/100 %%");
    CHECK(!dm_settings_sanitize(&s), "defaults are valid");

    dm_settings_t bad = {false, 0, 200, 50, 0, 0, false, 10, true, 0, 0, 0, false};
    CHECK(dm_settings_sanitize(&bad), "fixed something");
    CHECK(bad.baud == 9600 && bad.power_view == 0 && !bad.grove, "bad fields reset, valid kept: %u %u", bad.baud,
          bad.power_view);
    CHECK(bad.backlight == 50, "valid backlight kept");
    dm_settings_t custom = {true, 250000, DM_POWER_VIEWS - 1, 5, 0, 0, false, 10, true, 0, 0, 0, false};
    CHECK(!dm_settings_sanitize(&custom) && custom.baud == 250000, "host-set non-preset baud is kept");
    dm_settings_t huge = {true, 6000000, 0, 100, 0, 0, false, 10, true, 0, 0, 0, false};
    CHECK(dm_settings_sanitize(&huge) && huge.baud == 9600, "> 5 MBd rejected");
}

static void test_prefs_fields()
{
    dm_settings_t s;
    dm_settings_defaults(&s);
    CHECK(s.saver_min == 10 && s.back_leds, "defaults: saver 10 min, back LEDs on (an old NVS without the keys)");
    for (unsigned m : {0u, 1u, 5u, 10u, 30u}) {
        s.saver_min = (uint8_t)m;
        CHECK(!dm_settings_sanitize(&s) && s.saver_min == m, "saver %u is valid", m);
    }
    for (unsigned m : {2u, 7u, 15u, 60u, 255u}) {
        s.saver_min = (uint8_t)m;
        CHECK(dm_settings_sanitize(&s) && s.saver_min == 10, "saver %u → the default", m);
    }
    dm_settings_t a, b;
    dm_settings_defaults(&a);
    b = a;
    b.back_leds = false;
    CHECK(!dm_settings_equal(&a, &b), "back LEDs are part of equality (saved)");
    b = a;
    b.saver_min = 0;
    CHECK(!dm_settings_equal(&a, &b), "saver minutes are part of equality (saved)");
    b = a;
    b.rotation = 1;
    CHECK(!dm_settings_equal(&a, &b), "rotation is part of equality (saved)");

    dm_settings_defaults(&s);
    CHECK(s.rotation == 0, "default rotation: normal");
    s.rotation = 1;
    CHECK(!dm_settings_sanitize(&s) && s.rotation == 1, "180 degrees is valid");
    s.rotation = 2;
    CHECK(dm_settings_sanitize(&s) && s.rotation == 0, "an invalid rotation -> normal");

    dm_settings_defaults(&s);
    CHECK(s.boot_screen == 0 && s.last_page == 0, "defaults: boot to the menu (an old NVS without the keys)");
    for (unsigned v = 0; v <= 3; v++) {
        s.boot_screen = (uint8_t)v;
        s.last_page = (uint8_t)v;
        CHECK(!dm_settings_sanitize(&s) && s.boot_screen == v && s.last_page == v, "boot / last page %u valid", v);
    }
    s.boot_screen = 4;
    CHECK(dm_settings_sanitize(&s) && s.boot_screen == 0 && s.last_page == 3, "an invalid boot screen -> menu");
    s.last_page = 9;
    CHECK(dm_settings_sanitize(&s) && s.last_page == 0, "an invalid last page -> menu");
    dm_settings_defaults(&a);
    b = a;
    b.boot_screen = 2;
    CHECK(!dm_settings_equal(&a, &b), "the boot screen is part of equality (saved)");
    b = a;
    b.last_page = 1;
    CHECK(!dm_settings_equal(&a, &b), "the last page is part of equality (saved)");
    CHECK(!a.wheel_invert, "default physical wheel direction: not inverted (an old NVS without the key)");
    b = a;
    b.wheel_invert = true;
    CHECK(!dm_settings_equal(&a, &b), "the wheel inversion is part of equality (saved)");
    b.wheel_invert = true;
    CHECK(!dm_settings_sanitize(&b) && b.wheel_invert, "wheel inversion is valid");
}

// The visible window of the 320 x 240 RAM (296 x 240 shown, x gap 12): turned 180 degrees it must stay on
// the glass, so the gap moves to the other end of the RAM axis.
static void test_panel_gap()
{
    CHECK(dm_panel_gap(320, 296, 12, false) == 12, "normal: the gap as it is");
    CHECK(dm_panel_gap(320, 296, 12, true) == 12, "turned: 320 - 296 - 12 = 12 (symmetric here)");
    CHECK(dm_panel_gap(320, 296, 20, true) == 4, "turned: the other side of the RAM");
    CHECK(dm_panel_gap(240, 240, 0, true) == 0, "a fully visible axis stays at 0");
    CHECK(dm_panel_gap(320, 296, 0, true) == 24 && dm_panel_gap(320, 296, 24, true) == 0, "mirrored pair");
}

static void test_port_mode()
{
    dm_settings_t s;
    dm_settings_defaults(&s);
    CHECK(s.port_mode == DM_PORT_UART, "boots as UART by default");
    s.port_mode = DM_PORT_I2C, s.i2c_role = DM_I2C_SNIFF;
    CHECK(!dm_settings_sanitize(&s), "I2C sniff kept");
    s.i2c_role = DM_I2C_DEVICE;
    CHECK(dm_settings_sanitize(&s) && s.i2c_role == DM_I2C_SNIFF, "an emulated device comes back as sniff");
    s.grove = false, s.i2c_role = DM_I2C_MASTER;
    CHECK(dm_settings_sanitize(&s) && s.port_mode == DM_PORT_I2C && s.i2c_role == DM_I2C_SNIFF,
          "XIAO has no I2C master: sniff");
    s.pullups = true;
    CHECK(!dm_settings_sanitize(&s) && s.pullups, "XIAO I2C sniff keeps its pull-ups");
    s.grove = true;
    CHECK(dm_settings_sanitize(&s) && !s.pullups, "Grove has its own: off");
    s.grove = false;
    s.pullups = true;
    s.port_mode = 9;
    CHECK(dm_settings_sanitize(&s) && s.port_mode == DM_PORT_UART && !s.pullups, "garbage → UART, no pull-ups");
    dm_settings_t a, b;
    dm_settings_defaults(&a);
    b = a;
    b.port_mode = DM_PORT_IO;
    CHECK(!dm_settings_equal(&a, &b), "a mode change is a change (saved)");
}

static void test_backlight_rounding()
{
    // a value set remotely is applied in steps of 5 %, 5 .. 100
    CHECK(dm_backlight_round(42) == 40 && dm_backlight_round(43) == 45 && dm_backlight_round(45) == 45, "nearest 5");
    CHECK(dm_backlight_round(0) == 5 && dm_backlight_round(1) == 5 && dm_backlight_round(2) == 5, "never below the minimum");
    CHECK(dm_backlight_round(98) == 100 && dm_backlight_round(100) == 100, "up to 100");
    CHECK(dm_backlight_round(250) == 100 && dm_backlight_round(0xFFFFFFFFu) == 100, "never above the maximum, no overflow");
    for (unsigned p = 0; p <= 70000; p++) {
        unsigned r = dm_backlight_round(p);
        CHECK(r % 5 == 0 && r >= 5 && r <= 100, "%u -> %u", p, r);
    }
    // an older stored value that is not a multiple is rounded at load
    dm_settings_t s;
    dm_settings_defaults(&s);
    s.backlight = 42;
    CHECK(dm_settings_sanitize(&s) && s.backlight == 40, "42 %% stored -> 40 %%");
    CHECK(!dm_settings_sanitize(&s), "a multiple is left alone");
}

static void test_backlight()
{
    dm_settings_t s = {true, 9600, 0, 4, 0, 0, false, 10, true, 0, 0, 0, false};
    CHECK(dm_settings_sanitize(&s) && s.backlight == 100, "4 %% → default");
    s.backlight = 101;
    CHECK(dm_settings_sanitize(&s) && s.backlight == 100, "101 %% → default");
    const uint32_t max = 1023;
    CHECK(dm_backlight_duty(100, max) == max, "100 %% = full");
    CHECK(dm_backlight_duty(200, max) == max, "clamped high");
    CHECK(dm_backlight_duty(50, max) == 256, "50 %% ≈ quarter duty (gamma 2): %u", dm_backlight_duty(50, max));
    CHECK(dm_backlight_duty(0, max) == dm_backlight_duty(DM_BACKLIGHT_MIN, max) && dm_backlight_duty(0, max) >= 1,
          "clamped low, never dark: %u", dm_backlight_duty(0, max));
    uint32_t prev = 0;
    bool mono = true;
    for (unsigned p = DM_BACKLIGHT_MIN; p <= DM_BACKLIGHT_MAX; p++) {
        uint32_t d = dm_backlight_duty(p, max);
        mono = mono && d >= prev;
        prev = d;
    }
    CHECK(mono, "monotonic");
    // Saver persists a backlight change like any other field.
    dm_settings_t a, b;
    dm_settings_defaults(&a);
    b = a;
    b.backlight = 40;
    CHECK(!dm_settings_equal(&a, &b), "backlight is part of equality");
}

static void test_saver()
{
    dm_settings_t loaded;
    dm_settings_defaults(&loaded);
    dm_settings_saver_t sv;
    dm_settings_saver_init(&sv, &loaded);
    uint32_t t = 1000;

    CHECK(!dm_settings_saver_update(&sv, &loaded, t + 5000), "no change → never save");

    // Spinning through baud rates: every change restarts the delay, nothing written meanwhile.
    dm_settings_t cur = loaded;
    int saves = 0;
    const uint32_t bauds[] = {19200, 38400, 57600, 115200};
    for (uint32_t b : bauds) {
        cur.baud = b;
        for (int i = 0; i < 5; i++, t += 100) {
            saves += dm_settings_saver_update(&sv, &cur, t);
        }
    }
    CHECK(saves == 0, "no save while changing (%d)", saves);
    // The last change happened 5 samples (500 ms) before t. Stable < 2 s → nothing; ≥ 2 s → save.
    const uint32_t changed = t - 500;
    CHECK(!dm_settings_saver_update(&sv, &cur, changed + 1900), "1.9 s");
    CHECK(dm_settings_saver_update(&sv, &cur, changed + 2000), "2.0 s → save");
    dm_settings_saver_saved(&sv);
    CHECK(!dm_settings_saver_update(&sv, &cur, t + 9000), "saved → not again");
    CHECK(sv.saved.baud == 115200, "saved value");

    // Change and change back before the delay → nothing to write.
    cur.grove = false;
    dm_settings_saver_update(&sv, &cur, t + 10000);
    cur.grove = true;
    dm_settings_saver_update(&sv, &cur, t + 10500);
    CHECK(!dm_settings_saver_update(&sv, &cur, t + 20000), "reverted → no write");

    // millis wrap-around
    dm_settings_saver_init(&sv, &loaded);
    cur = loaded;
    cur.power_view = 2;
    dm_settings_saver_update(&sv, &cur, 0xFFFFFF00u);
    CHECK(dm_settings_saver_update(&sv, &cur, 0xFFFFFF00u + 2100u), "wrap");
}

int main()
{
    test_defaults_sanitize();
    test_panel_gap();
    test_prefs_fields();
    test_port_mode();
    test_backlight();
    test_backlight_rounding();
    test_saver();
    return check_summary();
}
