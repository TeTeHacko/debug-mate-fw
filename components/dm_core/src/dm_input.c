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

/* The quadrature code is a Gray code: from the detent (A/B = 3) one direction walks 3 -> 2 -> 0 -> 1 -> 3, the other
 * 3 -> 1 -> 0 -> 2 -> 3, one pin changing per edge. The decoder follows that walk: S_P1..S_P3 = 1..3 edges done in
 * the positive direction (standing in pin state 2, 0, 1), S_N1..S_N3 the same in the negative one (1, 0, 2). Per
 * state, next[pin state]:
 *   - the pin state it is standing in: nothing happened (repeated sample, contact chatter);
 *   - the next state of the walk: progress;
 *   - the previous one: the wheel went back one edge;
 *   - the detent (3) before the end: the detent was not turned through, forget it, no step;
 *   - any other state: an edge was skipped, the walk cannot be trusted, forget it, no step.
 * Only S_P3 / S_N3 reaching the detent is a step. A bounce around the detent, a half-turned detent that falls back
 * and a lost edge therefore never leave anything behind, and no time is involved. */
enum { S_REST, S_P1, S_P2, S_P3, S_N1, S_N2, S_N3 };

static const uint8_t k_next[7][4] = {
    /* pin state:      0     1     2     3 */
    /* S_REST */ {S_REST, S_N1, S_P1, S_REST},   /* 2: first edge positive, 1: first edge negative */
    /* S_P1   */ {S_P2, S_REST, S_P1, S_REST},   /* at 2: 0 = on, 3 = back to the detent, 1 = skipped */
    /* S_P2   */ {S_P2, S_P3, S_P1, S_REST},     /* at 0: 1 = on, 2 = back one edge, 3 = skipped */
    /* S_P3   */ {S_P2, S_P3, S_REST, S_REST},   /* at 1: 3 = the step, 0 = back one edge, 2 = skipped */
    /* S_N1   */ {S_N2, S_N1, S_REST, S_REST},   /* at 1: 0 = on, 3 = back to the detent, 2 = skipped */
    /* S_N2   */ {S_N2, S_N1, S_N3, S_REST},     /* at 0: 2 = on, 1 = back one edge, 3 = skipped */
    /* S_N3   */ {S_N2, S_REST, S_N3, S_REST},   /* at 2: 3 = the step, 0 = back one edge, 1 = skipped */
};

void dm_encoder_init(dm_encoder_t *e)
{
    e->state = S_REST;
}

int dm_encoder_feed(dm_encoder_t *e, unsigned ab)
{
    unsigned pin = ab & 3u;
    uint8_t from = e->state < 7 ? e->state : (uint8_t)S_REST;
    e->state = k_next[from][pin];
    if (pin == 3u && from == S_P3) {
        return 1;
    }
    if (pin == 3u && from == S_N3) {
        return -1;
    }
    return 0;
}

int dm_encoder_map(int steps, bool wiring_invert, bool wheel_invert)
{
    return (wiring_invert != wheel_invert) ? -steps : steps;
}
