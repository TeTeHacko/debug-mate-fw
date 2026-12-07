#include "dm_chart.h"

#include <math.h>
#include <stdio.h>
#include <string.h>

void dm_chart_init(dm_chart_t *c, uint32_t bin_us)
{
    memset(c, 0, sizeof *c);
    c->bin_us = bin_us ? bin_us : 1;
}

void dm_chart_clear(dm_chart_t *c)
{
    dm_chart_init(c, c->bin_us);
}

static void push(dm_chart_t *c, dm_chart_col_t col)
{
    c->col[c->head] = col;
    c->head = (uint16_t)((c->head + 1) % DM_CHART_COLS);
    if (c->count < DM_CHART_COLS) {
        c->count++;
    }
}

unsigned dm_chart_add(dm_chart_t *c, uint64_t t_us, double current_A)
{
    unsigned pushed = 0;
    if (!c->open) {
        c->open = true;
        c->bin_start = t_us;
    } else if (t_us >= c->bin_start + c->bin_us) {
        push(c, (dm_chart_col_t){c->mn, c->mx, (float)(c->sum / c->n)});
        pushed++;
        uint64_t bins = (t_us - c->bin_start) / c->bin_us; /* ≥ 1 */
        for (uint64_t k = 1; k < bins && k <= DM_CHART_COLS; k++) {
            push(c, (dm_chart_col_t){NAN, NAN, NAN});
            pushed++;
        }
        c->bin_start += bins * c->bin_us;
        c->n = 0;
    }
    float f = (float)current_A;
    if (c->n == 0) {
        c->mn = c->mx = f;
        c->sum = 0;
    } else {
        c->mn = f < c->mn ? f : c->mn;
        c->mx = f > c->mx ? f : c->mx;
    }
    c->sum += current_A;
    c->n++;
    return pushed;
}

size_t dm_chart_copy(const dm_chart_t *c, dm_chart_col_t *out, size_t max)
{
    size_t n = c->count < max ? c->count : max;
    size_t start = (c->head + DM_CHART_COLS - n) % DM_CHART_COLS;
    for (size_t i = 0; i < n; i++) {
        out[i] = c->col[(start + i) % DM_CHART_COLS];
    }
    return n;
}

void dm_chart_autoscale(const dm_chart_col_t *cols, size_t n, double floor_A, int min_span, int *lo, int *hi)
{
    double mn = INFINITY, mx = -INFINITY;
    for (size_t i = 0; i < n; i++) {
        if (isnan(cols[i].min_A)) {
            continue;
        }
        double a = cols[i].min_A < floor_A ? floor_A : cols[i].min_A;
        double b = cols[i].max_A < floor_A ? floor_A : cols[i].max_A;
        mn = a < mn ? a : mn;
        mx = b > mx ? b : mx;
    }
    if (mn > mx) { /* no data */
        mn = mx = floor_A;
    }
    int l = (int)floor(log10(mn) + 1e-9);
    int h = (int)ceil(log10(mx) - 1e-9);
    if (h <= l) {
        h = l + 1;
    }
    while (h - l < min_span) { /* grow upwards first, data usually sits near the floor */
        if ((h - l) % 2 == 0) {
            l--;
        } else {
            h++;
        }
    }
    *lo = l;
    *hi = h;
}

int dm_chart_y(double current_A, int lo, int hi, int height)
{
    if (height <= 1 || hi <= lo) {
        return 0;
    }
    double v = current_A > 0 ? log10(current_A) : (double)lo;
    double frac = (v - lo) / (hi - lo);
    int y = (int)lround((1.0 - frac) * (height - 1));
    return y < 0 ? 0 : (y > height - 1 ? height - 1 : y);
}

int dm_chart_led_level(double current_A)
{
    if (!(current_A >= 1e-6)) {
        return 0;
    }
    int level = 1 + (int)floor(log10(current_A / 1e-6) / (log10(5e5) / 8) + 1e-9);
    return level > 9 ? 9 : level;
}

void dm_chart_decade_label(int d, char *out, size_t n)
{
    static const char *const prefix[] = {"n", "µ", "m", ""}; /* 1e-9, 1e-6, 1e-3, 1 */
    int k = (d + 9 >= 0) ? (d + 9) / 3 : -1;
    if (k < 0 || k > 3) {
        snprintf(out, n, "1e%d A", d);
        return;
    }
    static const char *const mult[] = {"1", "10", "100"};
    snprintf(out, n, "%s %sA", mult[(d + 9) % 3], prefix[k]);
}
