#include "dm_sampler.h"

void dm_window_reset(dm_window_t *w)
{
    *w = (dm_window_t){0};
}

void dm_window_add_current(dm_window_t *w, double a)
{
    if (w->n == 0) {
        w->min_A = w->max_A = a;
    } else {
        w->min_A = a < w->min_A ? a : w->min_A;
        w->max_A = a > w->max_A ? a : w->max_A;
    }
    w->sum_A += a;
    w->n++;
}

void dm_window_add_voltage(dm_window_t *w, double v)
{
    w->sum_V += v;
    w->n_v++;
}

double dm_window_mean_A(const dm_window_t *w)
{
    return w->n ? w->sum_A / w->n : 0.0;
}

double dm_window_mean_V(const dm_window_t *w)
{
    return w->n_v ? w->sum_V / w->n_v : 0.0;
}

void dm_blank_init(dm_blank_t *b, uint8_t blank_n)
{
    *b = (dm_blank_t){.range = -1, .blank_n = blank_n};
}

double dm_blank_filter(dm_blank_t *b, int range, double current_A, bool *blanked)
{
    if (b->range >= 0 && range != b->range) {
        b->left = b->blank_n;
        b->switches++;
    }
    b->range = range;
    if (b->left > 0) {
        b->left--;
        *blanked = true;
        return b->hold_A;
    }
    *blanked = false;
    b->hold_A = current_A;
    return current_A;
}
