/*
 * dm_chart — current history for the Power graph and the LED bar graph.
 *
 * The sampler feeds every sample into a few charts with different time bases; each chart
 * decimates samples into columns {min, max, mean} (one column per display pixel), so short
 * spikes stay visible however long the time window is. The display uses a log Y axis
 * (µA … A in one view) with an auto range in whole decades.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_CHART_COLS 240

typedef struct {
    float min_A, max_A, mean_A; /* NAN for a column without samples (gap) */
} dm_chart_col_t;

typedef struct {
    uint32_t bin_us;
    uint64_t bin_start;
    bool open;
    double sum;
    uint32_t n;
    float mn, mx;
    dm_chart_col_t col[DM_CHART_COLS];
    uint16_t head;  /* next write position */
    uint16_t count; /* valid columns (≤ DM_CHART_COLS) */
} dm_chart_t;

void dm_chart_init(dm_chart_t *c, uint32_t bin_us);
void dm_chart_clear(dm_chart_t *c);

/* Add one sample; returns the number of columns completed (0, 1, or more after a gap —
 * missing bins become NAN columns, at most DM_CHART_COLS of them). */
unsigned dm_chart_add(dm_chart_t *c, uint64_t t_us, double current_A);

/* Copy the columns oldest → newest; returns how many. */
size_t dm_chart_copy(const dm_chart_t *c, dm_chart_col_t *out, size_t max);

/* Log Y axis: decades [lo, hi] (log10 A, integers) covering all finite values of the columns,
 * at least min_span decades, values below floor_A (incl. ≤ 0) count as floor_A. */
void dm_chart_autoscale(const dm_chart_col_t *cols, size_t n, double floor_A, int min_span, int *lo, int *hi);

/* Pixel row (0 = top, height-1 = bottom) for a current on the log axis [lo, hi], clamped. */
int dm_chart_y(double current_A, int lo, int hi, int height);

/* Axis label for the decade 10^d A: "1 µA", "10 µA", "100 µA", "1 mA", …, "10 A". */
void dm_chart_decade_label(int d, char *out, size_t n);

/* LED bar graph level 0..9 on a log scale: 0 below 1 µA, 1 from 1 µA, 9 from 0.5 A
 * (8 equal log steps of ×5.16). */
int dm_chart_led_level(double current_A);

#ifdef __cplusplus
}
#endif
