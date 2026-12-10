#include "dm_leds.h"

const uint32_t dm_baud_rates[DM_BAUD_COUNT] = {4800,   9600,    19200,   38400,   57600,   115200,  230400, 460800,
                                               921600, 1000000, 1500000, 2000000, 3000000, 4000000, 5000000};

int dm_baud_index(uint32_t baud)
{
    for (int i = 0; i < DM_BAUD_COUNT; i++) {
        if (dm_baud_rates[i] == baud) {
            return i;
        }
    }
    return -1;
}

uint16_t dm_leds_group_bit(int group)
{
    if (group < 0 || group >= DM_BAUD_GROUPS) {
        return 0;
    }
    return group <= 6 ? (uint16_t)(1u << (group + 1)) : (uint16_t)(1u << (8 + group - 7));
}

uint16_t dm_leds_baud_frame(int idx, bool backlight)
{
    int group = idx >= DM_BAUD_COUNT ? -1 : idx >= DM_BAUD_GROUPS ? DM_BAUD_GROUPS - 1 : idx;
    return (uint16_t)(dm_leds_group_bit(group) | (backlight ? DM_LEDS_BACKLIGHT : 0));
}

uint16_t dm_leds_bar_frame(int level, bool backlight)
{
    uint16_t f = backlight ? DM_LEDS_BACKLIGHT : 0;
    for (int g = 0; g < level && g < DM_BAUD_GROUPS; g++) {
        f |= dm_leds_group_bit(g);
    }
    return f;
}
