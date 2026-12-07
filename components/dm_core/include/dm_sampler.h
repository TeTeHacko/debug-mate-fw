/*
 * dm_sampler — pure logic of the fast INA228 sampler:
 *  - dm_window: running mean/min/max over a display window (all samples, not 10 reads),
 *  - dm_blank: range-switch transient handling — after MOS1/MOS2 change, the next samples
 *    are not trusted (the in-flight conversion mixed two shunts); they are replaced by the
 *    last valid value and flagged.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    double sum_A, min_A, max_A;
    double sum_V;
    uint32_t n, n_v;
} dm_window_t;

void dm_window_reset(dm_window_t *w);
void dm_window_add_current(dm_window_t *w, double current_A);
void dm_window_add_voltage(dm_window_t *w, double voltage_V);
double dm_window_mean_A(const dm_window_t *w);
double dm_window_mean_V(const dm_window_t *w);

typedef struct {
    int range;       /* last seen range (-1 = none yet) */
    uint8_t left;    /* samples still to blank */
    uint8_t blank_n; /* samples blanked after each switch */
    double hold_A;   /* last valid current */
    uint32_t switches;
} dm_blank_t;

void dm_blank_init(dm_blank_t *b, uint8_t blank_n);

/* Feed one sample (range read at the time of the sample). Returns the current to use and sets
 * *blanked when it was replaced by the held value. */
double dm_blank_filter(dm_blank_t *b, int range, double current_A, bool *blanked);

#ifdef __cplusplus
}
#endif
