// Host tests: the dark-mode flags (dm_dark) — set from wValue, query, local input, backlight set.
#include "check.h"
#include "dm_dark.h"

int main()
{
    uint8_t f = 0;
    CHECK(dm_dark_request(&f, DM_DARK_QUERY) == 0, "query of lit");
    CHECK(dm_dark_request(&f, 1) == DM_DARK_LEDS && f == DM_DARK_LEDS, "LEDs off");
    CHECK(dm_dark_request(&f, DM_DARK_QUERY) == DM_DARK_LEDS, "query keeps the flags");
    CHECK(dm_dark_request(&f, 3) == 3, "both off");
    CHECK(dm_dark_request(&f, 2) == DM_DARK_BACKLIGHT, "the request sets both flags: LEDs back on");
    CHECK(dm_dark_request(&f, 0xFFF4) == 0, "unknown bits are ignored");
    CHECK(dm_dark_request(&f, 0) == 0, "0 = all on");

    dm_dark_request(&f, 3);
    CHECK(dm_dark_backlight_set(&f) == DM_DARK_LEDS, "a backlight set clears only its flag");
    CHECK(dm_dark_backlight_set(&f) == DM_DARK_LEDS, "idempotent");

    dm_dark_request(&f, 3);
    CHECK(dm_dark_local_input(&f) == 0 && f == 0, "local input clears both");
    return check_summary();
}
