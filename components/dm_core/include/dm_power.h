/*
 * dm_power — measurement statistics (min/max, charge, energy, time), EEPROM
 * calibration validation and value formatting with an automatic unit.
 *
 * Compared to stock (FunctionPowerState.cpp): integration divides correctly by 3600 (stock: / 360 →
 * Wh/Ah 10× too high) and Ah/Wh are shown with an automatic prefix instead of "%.4f" (a µA load
 * showed 0.0000 in stock).
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dm_current.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    bool started;
    uint64_t start_us, last_us; /* µs: at kS/s consecutive samples are < 1 ms apart */
    double min_A, max_A, min_W, max_W;
    double charge_Ah, energy_Wh;
    uint32_t samples;
    bool stopped; /* the window is stopped (dm_stats_stop): samples change nothing, the time stands still */
} dm_stats_t;

/* A clean window, running. */
void dm_stats_reset(dm_stats_t *s);

/* Stops the measured window: it keeps what it has, further samples are ignored and the elapsed time ends at
 * the last sample. dm_stats_reset starts a new one. */
void dm_stats_stop(dm_stats_t *s);

/* Adds a sample. Rectangular integration: current sample × time since the previous one (like stock). */
void dm_stats_add(dm_stats_t *s, double current_A, double power_W, uint64_t now_us);

/* Session length in seconds (0 before the first sample; a stopped window's length is up to its last sample). */
uint32_t dm_stats_elapsed_s(const dm_stats_t *s, uint64_t now_us);

/* Average current of the session = charge / integrated time (first to last sample); 0 before two samples. */
double dm_stats_mean_A(const dm_stats_t *s);

/* The numbers the U / I / P and low-power views show: the displayed (smoothed) values and the unsmoothed
 * current that colours them red above 1 A. */
typedef struct {
    double current_A;      /* unsmoothed */
    double voltage_V;      /* displayed */
    double disp_current_A; /* displayed */
    double power_W;        /* displayed */
} dm_readout_t;

/* The Power page's HOLD: a copy of the readout taken when it was engaged. Only the display is frozen -
 * sampling, the statistics and the stream do not know of it. */
typedef struct {
    bool have;
    dm_readout_t copy;
} dm_hold_t;

/* Engages the hold on `shown`, the values on the screen at the click. */
void dm_hold_engage(dm_hold_t *h, const dm_readout_t *shown);

/* What to show: `live` normally, the copy while `held`. Releasing (held false) forgets the copy; a hold with
 * no copy (the click was missed) freezes the next `live`. */
dm_readout_t dm_hold_apply(dm_hold_t *h, bool held, const dm_readout_t *live);

/* Stock: average of N current samples, values ≤ 1 µA → 0. */
double dm_stock_average_current(const double *current_A, size_t n);

/* EEPROM calibration is usable: all values finite, |v| < 1000 mA and not all 0. */
bool dm_calib_valid(const dm_calib_t *c);

/* "12.34 mA", "987.6 µA", "1.234 A" — 4 significant digits, prefix µ/m/(none)/k (UTF-8). */
void dm_fmt_si(char *buf, size_t len, double value, const char *unit);

/* The same value split for a table: the number, the prefix ("m", "k", "µ" or "") and the unit letter,
 * so the display can put each part in a fixed column and a changing value never moves the layout. */
void dm_fmt_si_parts(char *num, size_t nlen, char *prefix, size_t plen, char *unit, size_t ulen,
                     double value, const char *suffix);

/* Exponential average: the first sample (*init == false) is taken as is, then prev + alpha·(x − prev). */
double dm_ema(double prev, double x, double alpha, bool *init);

/* Display filter: EMA, but on a jump larger than jump_rel·|prev| (and also > jump_abs)
 * the value is taken over immediately — a calm number in steady state, instant reaction to change. */
double dm_display_filter(double prev, double x, double alpha, double jump_rel, double jump_abs, bool *init);

/* "hh:mm:ss" */
void dm_fmt_hms(char *buf, size_t len, uint32_t seconds);

#ifdef __cplusplus
}
#endif
