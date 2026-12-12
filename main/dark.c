#include "dark.h"

#include "display.h"
#include "dm_dark.h"
#include "leds.h"

static uint8_t s_flags;

static void apply(void)
{
    leds_set_dark(s_flags & DM_DARK_LEDS);
    display_set_dark(s_flags & DM_DARK_BACKLIGHT);
}

uint8_t dark_request(uint16_t wValue)
{
    uint8_t before = s_flags;
    dm_dark_request(&s_flags, wValue);
    if (s_flags != before) {
        apply();
    }
    return s_flags;
}

void dark_local_input(void)
{
    if (s_flags) {
        dm_dark_local_input(&s_flags);
        apply();
    }
}

void dark_backlight_set(void)
{
    if (s_flags & DM_DARK_BACKLIGHT) {
        dm_dark_backlight_set(&s_flags);
        apply();
    }
}
