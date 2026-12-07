#include "dm_bridge.h"

void dm_monitor_init(dm_monitor_t *m)
{
    m->head = 0;
    m->len = 0;
}

void dm_monitor_append(dm_monitor_t *m, const uint8_t *data, size_t n)
{
    for (size_t i = 0; i < n; i++) {
        uint8_t c = data[i];
        if (c == '\r') {
            continue;
        }
        if (c != '\n' && (c < 0x20 || c > 0x7E)) {
            c = '.';
        }
        m->buf[m->head] = (char)c;
        m->head = (m->head + 1) % DM_MONITOR_SIZE;
        if (m->len < DM_MONITOR_SIZE) {
            m->len++;
        }
    }
}

size_t dm_monitor_tail(const dm_monitor_t *m, char *out, size_t out_len)
{
    if (out_len == 0) {
        return 0;
    }
    size_t n = m->len < out_len - 1 ? m->len : out_len - 1;
    size_t start = (m->head + DM_MONITOR_SIZE - n) % DM_MONITOR_SIZE;
    for (size_t i = 0; i < n; i++) {
        out[i] = m->buf[(start + i) % DM_MONITOR_SIZE];
    }
    out[n] = '\0';
    return n;
}

void dm_touch_init(dm_touch_t *t)
{
    t->baud = 0;
    t->dtr = false;
}

bool dm_touch_line_coding(dm_touch_t *t, uint32_t baud)
{
    /* Merely switching to 1200 Bd triggers nothing: a terminal talking to the target at 1200 Bd must not reset the Mate.
     * The trigger is the falling edge of DTR at 1200 Bd (pyserial: open(1200) + close). */
    t->baud = baud;
    return false;
}

bool dm_touch_line_state(dm_touch_t *t, bool dtr)
{
    bool falling = t->dtr && !dtr;
    t->dtr = dtr;
    return falling && t->baud == DM_TOUCH_BAUD;
}

void dm_hostbaud_init(dm_hostbaud_t *h)
{
    h->coding = 0;
    h->dtr = false;
}

static uint32_t applicable(uint32_t baud)
{
    return (baud != 0 && baud != DM_TOUCH_BAUD) ? baud : 0;
}

uint32_t dm_hostbaud_line_coding(dm_hostbaud_t *h, uint32_t baud)
{
    h->coding = baud;
    return h->dtr ? applicable(baud) : 0;
}

uint32_t dm_hostbaud_line_state(dm_hostbaud_t *h, bool dtr)
{
    bool rising = dtr && !h->dtr;
    h->dtr = dtr;
    return rising ? applicable(h->coding) : 0;
}

bool dm_activity_update(dm_activity_t *a, uint32_t counter, uint32_t now_ms)
{
    if (!a->init) {
        a->init = true;
        a->last = counter;
        a->lit = false;
        return false;
    }
    if (counter != a->last) {
        a->last = counter;
        a->until_ms = now_ms + DM_ACTIVITY_HOLD_MS;
        a->lit = true;
    } else if (a->lit && (int32_t)(now_ms - a->until_ms) >= 0) {
        a->lit = false;
    }
    return a->lit;
}
