#include "dm_input.h"

void dm_button_init(dm_button_t *b)
{
    *b = (dm_button_t){0};
}

dm_btn_action_t dm_button_update(dm_button_t *b, bool pressed, uint32_t now_ms)
{
    if (pressed != b->raw) {
        b->raw = pressed;
        b->raw_since = now_ms;
    }

    if (b->raw != b->stable && (uint32_t)(now_ms - b->raw_since) >= DM_BTN_DEBOUNCE_MS) {
        b->stable = b->raw;
        if (b->stable) {
            b->pressed_at = b->raw_since;
            b->long_fired = false;
        } else if (!b->long_fired && (uint32_t)(b->raw_since - b->pressed_at) < DM_BTN_SHORT_MAX_MS) {
            return DM_BTN_SHORT;
        }
        return DM_BTN_NONE;
    }

    if (b->stable && !b->long_fired && (uint32_t)(now_ms - b->pressed_at) >= DM_BTN_LONG_MS) {
        b->long_fired = true;
        return DM_BTN_LONG;
    }
    return DM_BTN_NONE;
}

void dm_encoder_init(dm_encoder_t *e)
{
    e->accum = 0;
    e->ab = 0;
    e->since = 0;
    e->rested = true;
}

int dm_encoder_update(dm_encoder_t *e, int32_t delta_counts, unsigned ab, uint32_t now_ms)
{
    e->accum += delta_counts;
    int steps = e->accum / DM_ENC_COUNTS_PER_DETENT; /* truncation toward zero: the remainder keeps the sign */
    e->accum -= steps * DM_ENC_COUNTS_PER_DETENT;

    if ((ab & 3u) != e->ab || delta_counts != 0) {
        e->ab = (uint8_t)(ab & 3u);
        e->since = now_ms;
        e->rested = false;
    } else if (!e->rested && (uint32_t)(now_ms - e->since) >= DM_ENC_REST_MS) {
        e->rested = true;
        if (e->accum >= 2) {
            steps++;
        } else if (e->accum <= -2) {
            steps--;
        }
        e->accum = 0;
    }
    return steps;
}

int dm_encoder_map(int steps, bool wiring_invert, bool wheel_invert)
{
    return (wiring_invert != wheel_invert) ? -steps : steps;
}
