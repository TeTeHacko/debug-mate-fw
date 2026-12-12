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

int dm_leds_rate_group(uint32_t baud)
{
    if (baud == 0) {
        return -1;
    }
    if (baud >= dm_baud_rates[DM_BAUD_GROUPS - 1]) {
        return DM_BAUD_GROUPS - 1;
    }
    int best = 0;
    double best_ratio = 1e9;
    for (int i = 0; i < DM_BAUD_GROUPS; i++) {
        double r = (double)baud / dm_baud_rates[i];
        r = r < 1.0 ? 1.0 / r : r;
        if (r < best_ratio) {
            best_ratio = r;
            best = i;
        }
    }
    return best;
}

void dm_leds_activity_update(dm_leds_activity_t *a, uint32_t count, uint32_t now_ms)
{
    if (a->seeded && count != a->last_count) {
        a->until_ms = now_ms + DM_LEDS_ACTIVITY_MS;
    }
    a->last_count = count;
    a->seeded = true;
}

uint16_t dm_leds_frame(const dm_leds_scene_t *s, uint32_t now_ms)
{
    if (!s->back_leds) {
        return 0;
    }
    if (s->page == DM_LEDS_PAGE_POWER) {
        return dm_leds_bar_frame(s->bar, true);
    }
    if (s->page == DM_LEDS_PAGE_BAUD) {
        bool on = (now_ms / DM_LEDS_BAUD_BLINK_MS) % 2 == 0;
        return dm_leds_baud_frame(s->cursor_idx, on);
    }
    uint16_t f = dm_leds_group_bit(s->set_group);
    if (s->measured_group >= 0 && s->measured_group != s->set_group && (now_ms / DM_LEDS_BLINK_MS) % 2 == 0) {
        f |= dm_leds_group_bit(s->measured_group);
    }
    if ((int32_t)(s->active_until_ms - now_ms) > 0) {
        f |= DM_LEDS_BACKLIGHT;
    }
    return f;
}
