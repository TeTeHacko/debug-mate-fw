#include "dm_rxsense.h"

#include <string.h>

static bool after(uint32_t now, uint32_t t)
{
    return (int32_t)(now - t) >= 0;
}

/* How a byte changes the count of undecodable ones: printable ASCII, the usual whitespace and
 * well-formed UTF-8 (a log in another language) are text. At a wrong rate high bytes come often, but
 * rarely as a whole sequence: a lead byte counts as undecodable until its last continuation byte
 * came (then -1 takes it back). */
static int bad_delta(dm_rxsense_t *s, uint8_t b)
{
    if (b < 0x80) {
        s->utf8_more = 0;
        return (b >= 0x20 && b < 0x7F) || b == '\n' || b == '\r' || b == '\t' ? 0 : 1;
    }
    if (b < 0xC0) { /* a continuation byte: text only where a lead byte promised one */
        if (s->utf8_more == 0) {
            return 1;
        }
        return --s->utf8_more == 0 ? -1 : 0;
    }
    bool lead = b >= 0xC2 && b <= 0xF4;
    s->utf8_more = lead ? (b >= 0xF0 ? 3 : b >= 0xE0 ? 2 : 1) : 0;
    return 1;
}

void dm_rxsense_init(dm_rxsense_t *s)
{
    memset(s, 0, sizeof *s);
    dm_disp_rx_init(&s->rx);
}

void dm_rxsense_holdoff(dm_rxsense_t *s, uint32_t now_ms, uint32_t ms)
{
    s->holdoff_until_ms = now_ms + ms;
}

void dm_rxsense_rate_changed(dm_rxsense_t *s)
{
    s->started = false;
    s->line_len = s->line_bad = 0;
    s->utf8_more = 0;
    dm_disp_rx_init(&s->rx);
}

dm_sense_event_t dm_rxsense_feed(dm_rxsense_t *s, const uint8_t *data, size_t n, uint32_t now_ms)
{
    dm_sense_event_t ev = DM_SENSE_NONE;
    if (!s->started) {
        s->started = true;
        s->t0_ms = now_ms;
        s->bytes = s->bad = s->packets = 0;
    }
    for (size_t i = 0; i < n; i++) {
        uint8_t b = data[i];
        if (dm_disp_rx_byte(&s->rx, b) == DM_DISP_RX_PACKET) {
            s->packets++;
            s->last_packet_ms = now_ms;
            s->text_lines = 0;
            if (!s->display) {
                s->display = true;
                ev = DM_SENSE_DISPLAY;
            }
        }
        s->bytes++;
        int d = bad_delta(s, b);
        s->bad = (uint32_t)((int32_t)s->bad + d);
        if (b == '\n') {
            if (s->line_len >= 4 && s->line_bad == 0) {
                s->text_lines++;
            }
            s->line_len = s->line_bad = 0;
        } else {
            s->line_len++;
            s->line_bad = (uint32_t)((int32_t)s->line_bad + d);
        }
    }
    if (s->display && after(now_ms, s->last_packet_ms + DM_SENSE_QUIET_MS) &&
        s->text_lines >= DM_SENSE_TEXT_LINES) {
        s->display = false;
        if (ev == DM_SENSE_NONE) {
            ev = DM_SENSE_TEXT;
        }
    }
    if (!after(now_ms, s->t0_ms + DM_SENSE_WINDOW_MS)) {
        return ev;
    }
    bool garbage = s->bytes >= DM_SENSE_MIN_BYTES && s->packets == 0 &&
                   (uint64_t)s->bad * 100u >= (uint64_t)s->bytes * DM_SENSE_GARBAGE_PCT;
    s->started = false; /* the next window starts with the next bytes */
    if (garbage && after(now_ms, s->holdoff_until_ms) && ev == DM_SENSE_NONE) {
        s->holdoff_until_ms = now_ms + DM_SENSE_RETRY_MS;
        ev = DM_SENSE_GARBAGE;
    }
    return ev;
}
