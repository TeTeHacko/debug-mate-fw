#include "dm_power.h"

#include <math.h>
#include <stdio.h>

void dm_stats_reset(dm_stats_t *s)
{
    *s = (dm_stats_t){0};
}

void dm_stats_stop(dm_stats_t *s)
{
    s->stopped = true;
}

void dm_stats_add(dm_stats_t *s, double current_A, double power_W, uint64_t now_us)
{
    if (s->stopped) {
        return;
    }
    if (!s->started) {
        s->started = true;
        s->start_us = s->last_us = now_us;
        s->min_A = s->max_A = current_A;
        s->min_W = s->max_W = power_W;
        s->samples = 1;
        return;
    }
    if (now_us < s->last_us) {
        now_us = s->last_us; /* a timestamp from the past integrates nothing (no unsigned wrap) */
    }
    double dt_h = (double)(now_us - s->last_us) / 3600e6; /* µs → h (stock: ms/1000/360, 10× off) */
    s->charge_Ah += current_A * dt_h;
    s->energy_Wh += power_W * dt_h;
    s->last_us = now_us;
    s->min_A = fmin(s->min_A, current_A);
    s->max_A = fmax(s->max_A, current_A);
    s->min_W = fmin(s->min_W, power_W);
    s->max_W = fmax(s->max_W, power_W);
    s->samples++;
}

uint32_t dm_stats_elapsed_s(const dm_stats_t *s, uint64_t now_us)
{
    if (s->started && s->stopped) {
        return (uint32_t)((s->last_us - s->start_us) / 1000000u);
    }
    return s->started ? (uint32_t)((now_us - s->start_us) / 1000000u) : 0;
}

double dm_stats_mean_A(const dm_stats_t *s)
{
    if (!s->started || s->last_us <= s->start_us) {
        return 0;
    }
    return s->charge_Ah * 3600.0 / ((double)(s->last_us - s->start_us) / 1e6);
}

void dm_hold_engage(dm_hold_t *h, const dm_readout_t *shown)
{
    h->copy = *shown;
    h->have = true;
}

dm_readout_t dm_hold_apply(dm_hold_t *h, bool held, const dm_readout_t *live)
{
    if (!held) {
        h->have = false;
        return *live;
    }
    if (!h->have) {
        dm_hold_engage(h, live);
    }
    return h->copy;
}

double dm_stock_average_current(const double *current_A, size_t n)
{
    if (n == 0) {
        return 0;
    }
    double sum = 0;
    for (size_t i = 0; i < n; i++) {
        sum += current_A[i];
    }
    double cur = sum / (double)n;
    return (cur <= 0.000001) ? 0 : cur;
}

bool dm_calib_valid(const dm_calib_t *c)
{
    bool any_nonzero = false;
    for (int i = 0; i < DM_CALIB_N_VALUES; i++) {
        double v = c->value[i];
        if (!isfinite(v) || fabs(v) >= 1000.0) {
            return false;
        }
        any_nonzero |= (v != 0.0);
    }
    return any_nonzero;
}

void dm_fmt_si_parts(char *num, size_t nlen, char *prefix, size_t plen, char *unit, size_t ulen,
                     double value, const char *suffix)
{
    static const struct {
        double scale;
        const char *prefix;
    } k[] = {{1e3, "k"}, {1.0, ""}, {1e-3, "m"}, {1e-6, "µ"}};
    double a = fabs(value);
    size_t i = 0;
    while (i + 1 < sizeof k / sizeof k[0] && a < k[i].scale * 0.99995) {
        i++;
    }
    if (a == 0.0) {
        i = 1; /* "0.000 A", not "0.000 µA" */
    }
    double v = value / k[i].scale;
    double av = fabs(v);
    int decimals = av >= 99.995 ? 1 : av >= 9.9995 ? 2 : 3;
    snprintf(num, nlen, "%.*f", decimals, v);
    snprintf(prefix, plen, "%s", k[i].prefix);
    snprintf(unit, ulen, "%s", suffix);
}

void dm_fmt_si(char *buf, size_t len, double value, const char *unit)
{
    char num[24], prefix[4], sym[8];
    dm_fmt_si_parts(num, sizeof num, prefix, sizeof prefix, sym, sizeof sym, value, unit);
    snprintf(buf, len, "%s %s%s", num, prefix, sym);
}

double dm_ema(double prev, double x, double alpha, bool *init)
{
    if (!*init) {
        *init = true;
        return x;
    }
    return prev + alpha * (x - prev);
}

double dm_display_filter(double prev, double x, double alpha, double jump_rel, double jump_abs, bool *init)
{
    if (*init) {
        double d = fabs(x - prev);
        if (d > jump_abs && d > jump_rel * fabs(prev)) {
            return x;
        }
    }
    return dm_ema(prev, x, alpha, init);
}

void dm_fmt_hms(char *buf, size_t len, uint32_t seconds)
{
    snprintf(buf, len, "%02lu:%02lu:%02lu", (unsigned long)(seconds / 3600), (unsigned long)(seconds / 60 % 60),
             (unsigned long)(seconds % 60));
}
