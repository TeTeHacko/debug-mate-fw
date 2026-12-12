#include "dm_saver.h"

const uint8_t dm_saver_choices[DM_SAVER_CHOICES] = {0, 1, 5, 10, 30};

bool dm_saver_minutes_valid(unsigned minutes)
{
    for (int i = 0; i < DM_SAVER_CHOICES; i++) {
        if (dm_saver_choices[i] == minutes) {
            return true;
        }
    }
    return false;
}

void dm_saver_init(dm_saver_t *s, uint8_t minutes, uint32_t now_ms)
{
    s->minutes = dm_saver_minutes_valid(minutes) ? minutes : (uint8_t)DM_SAVER_DEFAULT_MIN;
    s->dimmed = false;
    s->idle_since_ms = now_ms;
}

bool dm_saver_wake(dm_saver_t *s, uint32_t now_ms)
{
    bool was = s->dimmed;
    s->dimmed = false;
    s->idle_since_ms = now_ms;
    return was;
}

bool dm_saver_input(dm_saver_t *s, uint32_t now_ms)
{
    return dm_saver_wake(s, now_ms);
}

bool dm_saver_tick(dm_saver_t *s, uint32_t now_ms)
{
    if (s->minutes == 0 || s->dimmed) {
        return false;
    }
    if ((uint32_t)(now_ms - s->idle_since_ms) >= (uint32_t)s->minutes * 60000u) {
        s->dimmed = true;
        return true;
    }
    return false;
}

bool dm_saver_set_minutes(dm_saver_t *s, unsigned minutes, uint32_t now_ms)
{
    if (!dm_saver_minutes_valid(minutes)) {
        return false;
    }
    if (minutes != s->minutes) {
        s->minutes = (uint8_t)minutes;
        dm_saver_wake(s, now_ms);
    }
    return true;
}

unsigned dm_prefs_request(uint8_t *minutes, bool *back_leds, uint8_t *rotation, uint8_t *boot, uint16_t wValue,
                          uint16_t wIndex)
{
    unsigned changed = 0;
    unsigned m = wValue & 0xFF;
    unsigned b = wValue >> 8;
    if (m != 0xFF && dm_saver_minutes_valid(m) && m != *minutes) {
        *minutes = (uint8_t)m;
        changed |= DM_PREFS_SAVER_CHANGED;
    }
    if (b <= 1 && (b != 0) != *back_leds) {
        *back_leds = b != 0;
        changed |= DM_PREFS_LEDS_CHANGED;
    }
    unsigned r = (wIndex >> 8) & 3u;
    if (r == 1 || r == 2) {
        uint8_t rot = (uint8_t)(r - 1);
        if (rot != *rotation) {
            *rotation = rot;
            changed |= DM_PREFS_ROT_CHANGED;
        }
    }
    unsigned bsel = (wIndex >> 12) & 7u;
    if (bsel >= 1 && bsel <= 4) {
        uint8_t bs = (uint8_t)(bsel - 1);
        if (bs != *boot) {
            *boot = bs;
            changed |= DM_PREFS_BOOT_CHANGED;
        }
    }
    return changed;
}
