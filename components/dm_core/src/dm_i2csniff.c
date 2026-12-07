#include "dm_i2csniff.h"

#include <string.h>

static const char k_hex[] = "0123456789ABCDEF";

static void put(dm_i2csniff_t *s, const char *t)
{
    size_t n = strlen(t);
    if (s->len + n + 4 >= sizeof s->line) { /* keep room for the "…" */
        s->overflow = true;
        return;
    }
    memcpy(s->line + s->len, t, n);
    s->len += n;
    s->line[s->len] = 0;
}

static void put_hex(dm_i2csniff_t *s, uint8_t v)
{
    char t[3] = {k_hex[v >> 4], k_hex[v & 15], 0};
    put(s, t);
}

void dm_i2csniff_init(dm_i2csniff_t *s)
{
    memset(s, 0, sizeof *s);
    s->prev = 3;
    s->last[0] = s->last[1] = s->t - DM_I2CSNIFF_BOTH - 1;
}

bool dm_i2csniff_start(dm_i2csniff_t *s, char *out, size_t cap)
{
    bool closed = false;
    if (s->active && s->len) {
        if (s->edge_tolerant) {
            closed = dm_i2csniff_stop(s, out, cap); /* maybe a STOP that was not seen */
        } else {
            put(s, " |"); /* repeated START */
        }
    }
    s->active = true;
    s->addr_phase = true;
    s->nacked = false;
    s->bit = 0;
    s->byte = 0;
    return closed;
}

bool dm_i2csniff_stop(dm_i2csniff_t *s, char *out, size_t cap)
{
    bool had = s->active && s->len > 0;
    if (had && out && cap) {
        size_t n = s->len < cap - 1 ? s->len : cap - 1;
        memcpy(out, s->line, n);
        out[n] = 0;
        if (s->overflow && n + 5 <= cap) {
            memcpy(out + n, " ...", 5);
        }
    }
    s->active = false;
    s->len = 0;
    s->line[0] = 0;
    s->overflow = false;
    s->bit = 0;
    return had;
}

void dm_i2csniff_bit(dm_i2csniff_t *s, bool sda)
{
    if (!s->active && s->edge_tolerant) {
        dm_i2csniff_start(s, NULL, 0); /* the START came before the interrupt could see it */
    }
    if (!s->active || s->nacked) {
        return;
    }
    if (s->bit < 8) {
        s->byte = (uint8_t)(s->byte << 1 | sda);
        s->bit++;
        return;
    }
    /* the 9th clock: ACK (SDA low) / NACK */
    bool ack = !sda;
    if (s->addr_phase) {
        s->reading = s->byte & 1;
        if (s->len == 0) {
            put(s, "0x");
            put_hex(s, s->byte >> 1);
        }
        put(s, s->reading ? " R" : " W");
        if (!ack) {
            put(s, " NACK");
            s->nacked = true;
        }
        s->addr_phase = false;
    } else {
        put(s, " ");
        put_hex(s, s->byte);
        if (!ack && !s->reading) {
            put(s, "!"); /* a written byte refused (a read ends with the master's NACK: normal) */
        }
    }
    s->bit = 0;
    s->byte = 0;
}

void dm_i2csniff_feed(dm_i2csniff_t *s, const uint8_t *buf, size_t n, void (*emit)(const char *line, void *ctx),
                      void *ctx)
{
    char line[DM_I2CSNIFF_LINE + 8];
    uint8_t prev = s->prev;
    for (size_t i = 0; i < n; i++) {
        if (((uintptr_t)(buf + i) & 3) == 0) { /* no edge in 16 samples at a time (an idle bus) */
            const uint32_t same = (uint32_t)(prev * 0x55) * 0x01010101u;
            while (i + 4 <= n && *(const uint32_t *)(const void *)(buf + i) == same) {
                s->t += 16;
                i += 4;
            }
            if (i >= n) {
                break;
            }
        }
        uint8_t b = buf[i];
        if (b == (uint8_t)(prev * 0x55)) {
            s->t += 4;
            continue; /* four samples equal to the last one: no edge (an idle bus, or lines held) */
        }
        for (int k = 6; k >= 0; k -= 2) {
            uint8_t cur = (uint8_t)((b >> k) & 3);
            s->t++;
            if (cur == prev) {
                continue;
            }
            uint8_t ch = cur ^ prev;
            if (!s->after_gap) {
                for (int l = 0; l < 2; l++) {
                    if (ch >> l & 1) {
                        s->last[l] = s->t;
                    }
                }
                for (int l = 0; l < 2; l++) {
                    if (ch >> l & 1 && s->t - s->last[!l] <= DM_I2CSNIFF_BOTH) {
                        s->edges[l]++; /* the other line moved lately too: a bus, not one UART */
                    }
                }
            }
            s->after_gap = false;
            bool scl0 = prev & 1, sda0 = prev & 2, scl1 = cur & 1, sda1 = cur & 2;
            if (!scl0 && scl1) {
                dm_i2csniff_bit(s, sda1);
            } else if (scl0 && scl1 && sda0 && !sda1) {
                if (dm_i2csniff_start(s, line, sizeof line) && emit) {
                    emit(line, ctx);
                }
            } else if (scl0 && scl1 && !sda0 && sda1) {
                if (dm_i2csniff_stop(s, line, sizeof line) && emit) {
                    emit(line, ctx);
                }
            }
            prev = cur;
        }
    }
    s->prev = prev;
}

bool dm_i2csniff_gap(dm_i2csniff_t *s)
{
    bool dropped = s->active;
    s->active = false;
    s->len = 0;
    s->line[0] = 0;
    s->overflow = false;
    s->bit = 0;
    s->prev = 3; /* the next sample is compared with an idle bus: a START is seen as one */
    s->after_gap = true;
    s->last[0] = s->last[1] = s->t - DM_I2CSNIFF_BOTH - 1; /* what moved before the gap is unknown */
    return dropped;
}

dm_lines_t dm_i2csniff_lines(dm_i2csniff_t *s)
{
    uint32_t a = s->edges[0], b = s->edges[1];
    dm_lines_t r = DM_LINES_UNKNOWN;
    if (a + b < 300) {
        return r; /* a few transactions first */
    }
    if (a * 2 > b * 3) {
        r = DM_LINES_OK;
    } else if (b * 2 > a * 3) {
        r = DM_LINES_SWAPPED;
    } else {
        if (a + b > 2000) { /* no clear clock (noise, not I2C): the old counts fade, new traffic wins */
            s->edges[0] = a / 2;
            s->edges[1] = b / 2;
        }
        return r;
    }
    s->edges[0] = s->edges[1] = 0;
    return r;
}
