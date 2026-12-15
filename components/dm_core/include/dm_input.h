/*
 * dm_input — pure input logic: the BOOT button (debounce, short / long press)
 * and conversion of PCNT quadrature counters into encoder steps.
 *
 * Compared to stock: a long press is reported right after 1000 ms of holding (stock: only on release),
 * a short press on release within 500 ms, 500–1000 ms is ignored (like stock).
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_BTN_DEBOUNCE_MS 50
#define DM_BTN_SHORT_MAX_MS 500
#define DM_BTN_LONG_MS 1000
#define DM_ENC_COUNTS_PER_DETENT 4

typedef enum {
    DM_BTN_NONE = 0,
    DM_BTN_SHORT,
    DM_BTN_LONG,
} dm_btn_action_t;

typedef struct {
    bool stable;        /* debounced state (true = pressed) */
    bool raw;           /* last raw sample */
    uint32_t raw_since; /* when the raw state last changed */
    uint32_t pressed_at;
    bool long_fired;
} dm_button_t;

void dm_button_init(dm_button_t *b);

/* Call periodically (e.g. every 5 ms) with the raw state and the time in ms. */
dm_btn_action_t dm_button_update(dm_button_t *b, bool pressed, uint32_t now_ms);

/* Rest time of the A/B pins after which the wheel counts as resting in a detent. */
#define DM_ENC_REST_MS 20

typedef struct {
    int32_t accum;  /* counts not yet turned into a step */
    uint8_t ab;     /* last raw A/B state (bit 0 = A, bit 1 = B) */
    uint32_t since; /* when it last changed */
    bool rested;    /* the current state has already been handled as a rest */
} dm_encoder_t;

void dm_encoder_init(dm_encoder_t *e);

/*
 * Call every poll with the PCNT count delta (x4 quadrature), the raw A/B pin state and the time in ms; returns
 * the steps to emit (+ = CW). While moving a step is a full DM_ENC_COUNTS_PER_DETENT counts. When the pins have
 * rested for DM_ENC_REST_MS (whichever state, so no detent position is assumed) a leftover of 2 or more counts
 * gives one more step and the remainder is cleared: every detent ends on a step boundary, so bounce, a missed
 * edge or a detent off a multiple of 4 never leaves an error behind.
 */
int dm_encoder_update(dm_encoder_t *e, int32_t delta_counts, unsigned ab, uint32_t now_ms);

/*
 * Maps the decoder's steps to UI steps for the physical wheel: the unit's wiring direction
 * (`wiring_invert`, the compile-time ENC_INVERT / INVERT of the board) flipped by the stored
 * wheel-inversion setting. Applied only when physical detents become CW / CCW events; remote
 * INPUT events (ui_inject) are literal and bypass it.
 */
int dm_encoder_map(int steps, bool wiring_invert, bool wheel_invert);

#ifdef __cplusplus
}
#endif
