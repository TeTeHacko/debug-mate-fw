#include "dm_uartlog.h"

#include <string.h>

void dm_sb_init(dm_sb_t *sb, dm_sb_line_t *slots, uint32_t cap)
{
    sb->slots = slots;
    sb->cap = cap;
    dm_sb_clear(sb);
}

void dm_sb_clear(dm_sb_t *sb)
{
    sb->newest = 0;
    sb->count = 0;
    sb->seq = UINT32_MAX; /* the first line gets 0 */
    sb->open = false;
}

static dm_sb_line_t *new_line(dm_sb_t *sb, uint32_t now_ms, uint8_t flags)
{
    if (sb->count > 0) {
        sb->newest = (sb->newest + 1) % sb->cap;
    }
    if (sb->count < sb->cap) {
        sb->count++;
    }
    sb->seq++;
    sb->open = true;
    dm_sb_line_t *l = &sb->slots[sb->newest];
    l->t_ms = now_ms;
    l->len = 0;
    l->flags = flags;
    return l;
}

void dm_sb_feed(dm_sb_t *sb, const uint8_t *data, size_t n, uint32_t now_ms)
{
    if (sb->cap == 0) {
        return;
    }
    for (size_t i = 0; i < n; i++) {
        uint8_t c = data[i];
        if (c == '\r') {
            continue;
        }
        if (c == '\n') {
            if (!sb->open) {
                new_line(sb, now_ms, 0); /* an empty line is still a line */
            }
            sb->open = false;
            continue;
        }
        dm_sb_line_t *l = &sb->slots[sb->newest];
        if (!sb->open) {
            l = new_line(sb, now_ms, 0);
        } else if (l->len == DM_SB_LINE_MAX) {
            l = new_line(sb, now_ms, DM_SB_F_CONT);
        }
        l->text[l->len++] = (char)(c == '\t' ? ' ' : (c < 0x20 || c > 0x7E) ? '.' : c);
    }
}

const dm_sb_line_t *dm_sb_get(const dm_sb_t *sb, uint32_t back, uint32_t *seq)
{
    if (back >= sb->count) {
        return NULL;
    }
    if (seq) {
        *seq = sb->seq - back;
    }
    return &sb->slots[(sb->newest + sb->cap - back) % sb->cap];
}

const dm_sb_line_t *dm_sb_next_complete(const dm_sb_t *sb, int64_t last, uint32_t limit, uint32_t *seq)
{
    uint32_t open = sb->open;
    uint32_t count = sb->count - open;
    if (count > limit) {
        count = limit;
    }
    if (!count) {
        return NULL;
    }
    int64_t newest = (uint32_t)(sb->seq - open);
    int64_t oldest = newest - count + 1;
    if (last >= newest) {
        return NULL;
    }
    int64_t next = last + 1 < oldest ? oldest : last + 1;
    return dm_sb_get(sb, open + (uint32_t)(newest - next), seq);
}

/* Pulses within [u, 1.3 u): a real bit time shows up repeatedly, a glitch does not. */
static size_t count_near(const uint32_t *t, size_t n, uint32_t u)
{
    size_t c = 0;
    for (size_t i = 0; i < n; i++) {
        c += t[i] >= u && (uint64_t)t[i] * 10 < (uint64_t)u * 13;
    }
    return c;
}

uint32_t dm_autobaud_from_pulses(const uint32_t *ticks, size_t n, uint32_t res_hz, uint32_t *unit_x16)
{
    if (unit_x16) {
        *unit_x16 = 0;
    }
    if (n < DM_AUTOBAUD_MIN_EDGES || res_hz == 0) {
        return 0;
    }
    /* Seed: the shortest pulse value that repeats (≥ 3 and ≥ 2 % of the pulses near it). */
    size_t need = n / 50 > 3 ? n / 50 : 3;
    uint32_t floor_ = 0, seed = 0;
    for (int tries = 0; tries < 32 && !seed; tries++) {
        uint32_t m = UINT32_MAX;
        for (size_t i = 0; i < n; i++) {
            if (ticks[i] > floor_ && ticks[i] < m) {
                m = ticks[i];
            }
        }
        if (m == UINT32_MAX) {
            return 0;
        }
        if (count_near(ticks, n, m) >= need) {
            seed = m;
        }
        floor_ = m;
    }
    if (!seed) {
        return 0;
    }
    /* Refine: least-squares-free average bit time over pulses that are a clean multiple of it. */
    double u = seed;
    size_t used = 0;
    for (int pass = 0; pass < 3; pass++) {
        double sum_d = 0, sum_k = 0;
        used = 0;
        for (size_t i = 0; i < n; i++) {
            double k = (double)(uint32_t)((double)ticks[i] / u + 0.5);
            if (k < 1 || k > 10) {
                continue;
            }
            double err = (double)ticks[i] - k * u;
            if (err < 0) {
                err = -err;
            }
            if (err > 0.3 * u) {
                continue;
            }
            sum_d += ticks[i];
            sum_k += k;
            used++;
        }
        if (sum_k == 0) {
            return 0;
        }
        u = sum_d / sum_k;
    }
    if (used < DM_AUTOBAUD_MIN_EDGES) {
        return 0;
    }
    if (unit_x16) {
        *unit_x16 = (uint32_t)(u * 16 + 0.5);
    }
    return (uint32_t)((double)res_hz / u + 0.5);
}

uint32_t dm_autobaud_snap(uint32_t measured)
{
    static const uint32_t k_std[] = {300,    600,    1200,   2400,   4800,    9600,    14400,   19200,
                                     28800,  38400,  57600,  76800,  115200,  230400,  250000,  460800,
                                     500000, 576000, 921600, 1000000, 1500000, 2000000, 3000000, 4000000,
                                     5000000};
    uint32_t best = 0;
    uint64_t best_ppm = 60000; /* ±6 % */
    for (size_t i = 0; i < sizeof k_std / sizeof k_std[0]; i++) {
        uint64_t err = measured > k_std[i] ? measured - k_std[i] : k_std[i] - measured;
        uint64_t ppm = err * 1000000u / k_std[i];
        if (ppm <= best_ppm) {
            best = k_std[i];
            best_ppm = ppm;
        }
    }
    return best;
}

