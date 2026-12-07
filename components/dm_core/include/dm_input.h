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

/* Adds the counter delta (x4 quadrature) and returns whole steps (+ = CW), leaving the remainder in *accum. */
int dm_encoder_steps(int32_t *accum, int32_t delta_counts);

#ifdef __cplusplus
}
#endif
