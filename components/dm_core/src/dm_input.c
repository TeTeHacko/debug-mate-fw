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

int dm_encoder_steps(int32_t *accum, int32_t delta_counts)
{
    *accum += delta_counts;
    int steps = *accum / DM_ENC_COUNTS_PER_DETENT; /* truncation toward zero → the remainder keeps the sign */
    *accum -= steps * DM_ENC_COUNTS_PER_DETENT;
    return steps;
}
