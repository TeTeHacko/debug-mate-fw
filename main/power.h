#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dm_chart.h"
#include "dm_current.h"
#include "dm_power.h"

typedef struct {
    bool ina_ok;   /* INA228 responds */
    bool calib_ok; /* EEPROM calibration loaded and valid */
    double voltage_V, current_A, power_W;                /* mean of the last 200 ms window */
    double disp_voltage_V, disp_current_A, disp_power_W; /* smoothed for the display */
    double win_min_A, win_max_A;                         /* min/max sample in that window */
    dm_range_t range;
    dm_stats_t stats; /* integrated from every sample (µs timestamps) */
    uint64_t now_us;  /* snapshot time (for dm_stats_elapsed_s) */
    /* sampler health */
    uint32_t sample_rate;    /* samples/s in the last window */
    uint32_t alert_rate;     /* conversion-ready ALERT edges/s */
    uint32_t i2c_errors;     /* total */
    uint32_t range_switches; /* total */
    uint32_t blanked;        /* total samples replaced after a range switch */
} power_snapshot_t;

/* Loads the calibration (read-only), starts the fast INA228 sampler. */
void power_start(void);
void power_get(power_snapshot_t *out);
void power_reset_stats(void); /* a new statistics window (with the next sample), running */
void power_stop_stats(void);  /* stop the window: it keeps what it has until power_reset_stats */
bool power_stats_stopped(void); /* as the UI and the host set it, at once, before the sampler has seen it */

/* Current history for the graph: time base 0..DM_CHART_TIMEBASES-1, columns oldest → newest. */
size_t power_chart_copy(int tb, dm_chart_col_t *out, size_t max);
uint32_t power_chart_bin_us(int tb);

/* Graph columns of time base tb for DM_REQ_CHART: u32 bin_us, u32 n, n × f32 {min, max, mean} [A]
 * (LE, oldest first). Returns the length (0 if cap < POWER_CHART_MAX). `out` must be aligned for
 * dm_chart_col_t (floats are written in place at out + 8). */
#define POWER_CHART_MAX (8 + DM_CHART_COLS * sizeof(dm_chart_col_t))
size_t power_chart_pack(int tb, uint8_t *out, size_t cap);

/* Highest current since the previous call (LED bar graph). */
float power_take_peak(void);

/* Current conversion: stock compensation (default) or raw INA228 (comparison against references). */
void power_set_comp_mode(dm_comp_mode_t mode);
dm_comp_mode_t power_get_comp_mode(void);
