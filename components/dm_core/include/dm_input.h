/*
 * dm_input — pure input logic: the BOOT button (debounce, short / long press)
 * and the encoder wheel's quadrature decoder.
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

/*
 * The wheel: a full-step quadrature state machine (7 states x 4 pin states, derived from the Gray code walk). A/B
 * are the raw pins (bit 0 = A, bit 1 = B); the detent sits at A/B = 3. A step is emitted only when a whole
 * cycle has been walked in one direction and the pins are back in the detent state: bounce, a half-turned
 * detent that falls back, a skipped (illegal) transition — all return to the start without a step. No timing,
 * no counters. +1 = the direction that goes 3 -> 2 -> 0 -> 1 -> 3 (the PCNT's positive direction of this
 * unit), -1 = the other one.
 */
typedef struct {
    uint8_t state; /* 0 = start (resting in the detent), 1..6 = inside a cycle */
} dm_encoder_t;

void dm_encoder_init(dm_encoder_t *e);

/* Feed the A/B state after every edge (or at any rate that sees every state); returns 0, +1 or -1. */
int dm_encoder_feed(dm_encoder_t *e, unsigned ab);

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
