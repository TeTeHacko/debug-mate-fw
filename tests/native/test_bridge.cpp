// Host tests: UART monitor buffer and 1200 bps touch.
#include <cstring>
#include <string>

#include "check.h"
#include "dm_bridge.h"

static void append(dm_monitor_t *m, const char *s) { dm_monitor_append(m, (const uint8_t *)s, std::strlen(s)); }

static void test_monitor()
{
    dm_monitor_t m;
    dm_monitor_init(&m);
    char out[64];
    CHECK(dm_monitor_tail(&m, out, sizeof out) == 0 && out[0] == '\0', "empty");
    append(&m, "hello\r\nworld\x01\xFF");
    dm_monitor_tail(&m, out, sizeof out);
    CHECK(std::strcmp(out, "hello\nworld..") == 0, "sanitization: '%s'", out);
    dm_monitor_tail(&m, out, 6);
    CHECK(std::strcmp(out, "ld..") == 0 || std::strcmp(out, "rld..") == 0, "tail into a small buffer: '%s'", out);
    CHECK(std::strlen(out) == 5, "length out_len-1: %zu", std::strlen(out));

    // overflow: the last DM_MONITOR_SIZE characters remain
    dm_monitor_init(&m);
    std::string all;
    for (int i = 0; i < 3000; i++) {
        char c = (char)('a' + i % 26);
        dm_monitor_append(&m, (const uint8_t *)&c, 1);
        all += c;
    }
    static char big[DM_MONITOR_SIZE + 16];
    size_t n = dm_monitor_tail(&m, big, sizeof big);
    CHECK(n == DM_MONITOR_SIZE && all.substr(all.size() - n) == big, "wrap: %zu", n);
    CHECK(dm_monitor_tail(&m, big, 0) == 0, "out_len 0");
}

static void test_touch()
{
    dm_touch_t t;
    dm_touch_init(&t);
    // pyserial open(1200): coding 1200, DTR 1; close: DTR 0 → reboot
    CHECK(!dm_touch_line_coding(&t, 1200), "coding alone does nothing");
    CHECK(!dm_touch_line_state(&t, true), "DTR up does nothing");
    CHECK(dm_touch_line_state(&t, false), "DTR low at 1200 → reboot");

    // terminal to the target at 115200: closing the port does nothing
    dm_touch_init(&t);
    dm_touch_line_coding(&t, 115200);
    dm_touch_line_state(&t, true);
    CHECK(!dm_touch_line_state(&t, false), "115200 close");

    // DTR already low and the host switches to 1200 (no edge) → nothing
    dm_touch_init(&t);
    dm_touch_line_state(&t, false);
    CHECK(!dm_touch_line_coding(&t, 1200) && !dm_touch_line_state(&t, false), "no edge, nothing");

    // open terminal, user switches to 1200 Bd → nothing until the port is closed
    dm_touch_init(&t);
    dm_touch_line_coding(&t, 9600);
    dm_touch_line_state(&t, true);
    CHECK(!dm_touch_line_coding(&t, 1200), "switching to 1200 at runtime");
    CHECK(!dm_touch_line_state(&t, true), "DTR stays");
}

static void test_hostbaud()
{
    dm_hostbaud_t h;
    dm_hostbaud_init(&h);
    // Enumeration: cdc_acm sends 9600 with the port closed → must not touch the UART.
    CHECK(dm_hostbaud_line_coding(&h, 9600) == 0, "enumeration coding ignored");
    // Terminal opens at 9600: kernel only raises DTR (coding unchanged) → apply 9600 now.
    CHECK(dm_hostbaud_line_state(&h, true) == 9600, "open applies the host coding");
    // Terminal changes speed while open → applied immediately.
    CHECK(dm_hostbaud_line_coding(&h, 115200) == 115200, "change while open");
    CHECK(dm_hostbaud_line_state(&h, true) == 0, "DTR still high → nothing");
    // Close → nothing; reopen → last coding again.
    CHECK(dm_hostbaud_line_state(&h, false) == 0, "close");
    CHECK(dm_hostbaud_line_state(&h, true) == 115200, "reopen");
    // 1200 Bd = bootloader touch, never applied.
    CHECK(dm_hostbaud_line_coding(&h, 1200) == 0, "1200 not applied");
    dm_hostbaud_line_state(&h, false);
    CHECK(dm_hostbaud_line_state(&h, true) == 0, "reopen at 1200 not applied");
    // No coding ever → DTR alone applies nothing.
    dm_hostbaud_init(&h);
    CHECK(dm_hostbaud_line_state(&h, true) == 0, "no coding yet");
}

static void test_activity()
{
    dm_activity_t a = {};
    CHECK(!dm_activity_update(&a, 500, 0), "first update only latches");
    CHECK(!dm_activity_update(&a, 500, 100), "idle");
    CHECK(dm_activity_update(&a, 501, 200), "one byte lights it");
    CHECK(dm_activity_update(&a, 501, 200 + DM_ACTIVITY_HOLD_MS - 1), "held");
    CHECK(!dm_activity_update(&a, 501, 200 + DM_ACTIVITY_HOLD_MS), "then off");
    CHECK(dm_activity_update(&a, 0, 1000), "counter reset counts as traffic");
    // Continuous traffic keeps it lit, ms wrap-around included.
    dm_activity_t w = {};
    dm_activity_update(&w, 0, 0xFFFFFF00u);
    bool on = true;
    for (uint32_t t = 0xFFFFFF00u, c = 1; c < 10; c++, t += 100) {
        on = on && dm_activity_update(&w, c, t);
    }
    CHECK(on, "steady traffic across the wrap");
    CHECK(!dm_activity_update(&w, 9, 0xFFFFFF00u + 900 + DM_ACTIVITY_HOLD_MS), "off after the wrap");
}

int main()
{
    test_activity();
    test_hostbaud();
    test_monitor();
    test_touch();
    return check_summary();
}
