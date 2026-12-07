#include "dm_la.h"

#include <string.h>

void dm_la_init(dm_la_t *la, uint8_t *mem, size_t cap, size_t block)
{
    memset(la, 0, sizeof *la);
    la->mem = mem;
    la->block = block;
    la->cap = block ? cap / block * block : 0;
    la->prev = 3;
}

void dm_la_arm(dm_la_t *la, dm_la_trigger_t trigger)
{
    la->trigger = trigger;
    la->len = 0;
    la->trig = 0;
    la->have_pre = false;
    la->fresh = true;
    /* a triggered capture keeps the block before the trigger: two blocks at least; "now" one */
    size_t need = trigger == DM_LA_TRIG_NOW ? la->block : 2 * la->block;
    la->state = la->block && la->cap >= need ? DM_LA_ARMED : DM_LA_IDLE;
}

long dm_la_find(dm_la_trigger_t trigger, uint8_t prev, const uint8_t *b, size_t n)
{
    if (trigger == DM_LA_TRIG_NOW) {
        return 0;
    }
    for (size_t i = 0; i < n; i++) {
        uint8_t byte = b[i];
        if (byte == (uint8_t)(prev * 0x55) && trigger != DM_LA_TRIG_NOW) {
            continue; /* four samples equal to the previous one: nothing happens here */
        }
        for (int k = 6; k >= 0; k -= 2) {
            uint8_t cur = (uint8_t)((byte >> k) & 3);
            bool fire = trigger == DM_LA_TRIG_EDGE ? cur != prev
                                                   : (prev & 3) == 3 && cur == 1; /* SCL high, SDA 1 → 0 */
            if (fire) {
                return (long)(i * 4 + (size_t)(6 - k) / 2);
            }
            prev = cur;
        }
    }
    return -1;
}

static uint8_t last_sample(const uint8_t *b, size_t n)
{
    return n ? (uint8_t)(b[n - 1] & 3) : 3;
}

bool dm_la_feed(dm_la_t *la, const uint8_t *b, size_t n)
{
    if (n != la->block || la->state == DM_LA_IDLE || la->state == DM_LA_DONE) {
        if (n) {
            la->prev = last_sample(b, n);
        }
        return false;
    }
    if (la->state == DM_LA_ARMED) {
        if (la->fresh) {
            /* the lines as they are now, not as they were when the last capture ended: lines
             * sitting low (no pull-ups) must not fire an edge trigger at once */
            la->prev = (uint8_t)(b[0] >> 6);
            la->fresh = false;
        }
        long at = dm_la_find(la->trigger, la->prev, b, n);
        if (at < 0) {
            memcpy(la->mem, b, n); /* the pre-trigger block for later */
            la->have_pre = true;
            la->prev = last_sample(b, n);
            return false;
        }
        if (la->have_pre && la->trigger != DM_LA_TRIG_NOW) {
            la->len = n; /* mem[0..n) already holds the block before */
            la->trig = n * 4 + (size_t)at;
        } else {
            la->len = 0;
            la->trig = (size_t)at;
        }
        la->state = DM_LA_CAPTURING;
    }
    memcpy(la->mem + la->len, b, n);
    la->len += n;
    la->prev = last_sample(b, n);
    if (la->len + n > la->cap) {
        la->state = DM_LA_DONE;
        return true;
    }
    return false;
}

void dm_la_columns(const uint8_t *packed, size_t first, size_t count, int cols, uint8_t *out)
{
    for (int c = 0; c < cols; c++) {
        size_t a = first + count * (size_t)c / (size_t)cols;
        size_t b = first + count * (size_t)(c + 1) / (size_t)cols;
        if (b <= a) {
            b = a + 1;
        }
        uint8_t m = 0;
        for (size_t i = a; i < b; i++) {
            uint8_t s = (uint8_t)((packed[i / 4] >> (6 - 2 * (i % 4))) & 3);
            m |= (uint8_t)((s & 1 ? 1 : 2) | (s & 2 ? 4 : 8));
        }
        out[c] = m;
    }
}
