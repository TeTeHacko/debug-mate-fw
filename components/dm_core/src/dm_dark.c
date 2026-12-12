#include "dm_dark.h"

uint8_t dm_dark_request(uint8_t *flags, uint16_t wValue)
{
    if (wValue != DM_DARK_QUERY) {
        *flags = (uint8_t)(wValue & (DM_DARK_LEDS | DM_DARK_BACKLIGHT));
    }
    return *flags;
}

uint8_t dm_dark_local_input(uint8_t *flags)
{
    *flags = 0;
    return 0;
}

uint8_t dm_dark_backlight_set(uint8_t *flags)
{
    *flags &= (uint8_t)~DM_DARK_BACKLIGHT;
    return *flags;
}
