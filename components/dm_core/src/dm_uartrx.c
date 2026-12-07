/* dm_uartrx — 8N1 over sampled pins (dm_uartrx.h). */
#include "dm_uartrx.h"

#include <string.h>

void dm_uartrx_init(dm_uartrx_t *u, uint32_t rate, uint32_t baud, int line_bit)
{
    memset(u, 0, sizeof *u);
    u->spb_q8 = (uint32_t)(((uint64_t)rate << 8) / (baud ? baud : 1));
    u->shift = (uint8_t)(line_bit ? 1 : 0);
    u->prev = 1;
}

void dm_uartrx_gap(dm_uartrx_t *u)
{
    if (u->active || u->len) {
        u->bad = true; /* characters may be missing (the gap is several bits): not trusted */
    }
    u->active = false;
}

static void end_char(dm_uartrx_t *u, bool stop_ok, void (*emit)(const char *, void *), void *ctx)
{
    uint8_t c = u->byte;
    bool junk = !stop_ok || ((c < 0x20 || c > 0x7E) && c != '\n' && c != '\r');
    if (junk && u->len == 0) {
        return; /* before a line starts: a glitch (a reset, a pin changing hands) — ignored */
    }
    if (!stop_ok) {
        u->bad = true; /* framing error inside a line: not this baud rate, or not a UART at all */
        return;
    }
    if (c == '\n') {
        if (!u->bad && u->len >= DM_UARTRX_MIN && emit) {
            u->line[u->len] = 0;
            emit(u->line, ctx);
        }
        u->len = 0;
        u->bad = false;
    } else if (c == '\r') {
        /* dropped */
    } else if (c < 0x20 || c > 0x7E || u->len + 1 >= DM_UARTRX_LINE) {
        u->bad = true;
    } else {
        u->line[u->len++] = (char)c;
    }
}

void dm_uartrx_feed(dm_uartrx_t *u, const uint8_t *buf, size_t n, void (*emit)(const char *line, void *ctx),
                    void *ctx)
{
    const uint8_t idle = u->shift ? 0xAA : 0x55; /* the line high in all four samples */
    const uint32_t idle4 = idle * 0x01010101u;
    const uint32_t spb = u->spb_q8 >> 8;
    for (size_t i = 0; i < n; i++) {
        /* a quiet stretch (the line high, or held low, as before), 16 samples at a time */
        if (!u->active && ((uintptr_t)(buf + i) & 3) == 0) {
            const uint32_t want = u->prev ? idle4 : 0;
            while (i + 4 <= n) {
                uint32_t w = *(const uint32_t *)(const void *)(buf + i);
                if ((w & idle4) != want) {
                    break;
                }
                u->idle += 16;
                i += 4;
            }
            if (u->idle >= spb * 20) {
                u->len = 0; /* a long pause or break: whatever comes next is a new line */
                u->bad = false;
            }
            if (i >= n) {
                break;
            }
        }
        uint8_t b = buf[i];
        if (!u->active) {
            uint8_t lv = b & idle;
            if (u->prev && lv == idle) {
                u->idle += 4; /* idle line */
                if (u->idle >= (u->spb_q8 >> 8) * 20) {
                    u->len = 0; /* a pause: whatever comes next is a new line (garbage forgotten) */
                    u->bad = false;
                }
                continue;
            }
            if (!u->prev && lv == 0) {
                u->idle += 4; /* the line held low (a break, or not a UART now): nothing starts */
                if (u->idle >= (u->spb_q8 >> 8) * 20) {
                    u->len = 0; /* a break ends a line too: what comes after it is new */
                    u->bad = false;
                }
                continue;
            }
        }
        u->idle = 0;
        for (int k = 6; k >= 0; k -= 2) {
            uint8_t v = (uint8_t)((b >> (k + u->shift)) & 1);
            if (!u->active) {
                if (u->prev && !v) { /* the start bit's falling edge */
                    u->active = true;
                    u->t_q8 = 0;
                    u->next_q8 = u->spb_q8 + u->spb_q8 / 2; /* the middle of data bit 0 */
                    u->bit = 0;
                    u->byte = 0;
                    u->half_ok = false;
                }
            } else {
                u->t_q8 += 256;
                if (u->bit == 0 && !u->half_ok && u->t_q8 >= u->spb_q8 / 2) {
                    if (v) {
                        u->active = false; /* high again in the middle of the start bit: a spike */
                        u->prev = v;
                        continue;
                    }
                    u->half_ok = true;
                }
                if (u->t_q8 >= u->next_q8) {
                    if (u->bit < 8) {
                        u->byte |= (uint8_t)(v << u->bit);
                        u->bit++;
                        u->next_q8 += u->spb_q8;
                    } else {
                        u->active = false;
                        end_char(u, v, emit, ctx);
                    }
                }
            }
            u->prev = v;
        }
    }
}
