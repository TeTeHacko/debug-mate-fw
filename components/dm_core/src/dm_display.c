// SPDX-License-Identifier: Apache-2.0 OR MIT
#include "dm_display.h"

#include <string.h>

uint16_t dm_disp_crc16(const uint8_t *data, size_t n, uint16_t crc)
{
    for (size_t i = 0; i < n; i++) {
        crc ^= (uint16_t)(data[i] << 8);
        for (int b = 0; b < 8; b++) {
            crc = (crc & 0x8000) ? (uint16_t)((crc << 1) ^ 0x1021) : (uint16_t)(crc << 1);
        }
    }
    return crc;
}

/* A streaming COBS encoder into out[]. */
typedef struct {
    uint8_t *out;
    size_t cap, len, code_at;
    uint8_t code;
    bool full;
} cobs_w_t;

static void w_raw(cobs_w_t *w, uint8_t b)
{
    if (w->len >= w->cap) {
        w->full = true;
        return;
    }
    w->out[w->len++] = b;
}

static void w_start_block(cobs_w_t *w)
{
    w->code_at = w->len;
    w->code = 1;
    w_raw(w, 0); /* the code byte, filled in when the block ends */
}

static void w_end_block(cobs_w_t *w)
{
    if (!w->full) {
        w->out[w->code_at] = w->code;
    }
}

static void w_byte(cobs_w_t *w, uint8_t b)
{
    if (b == 0) {
        w_end_block(w);
        w_start_block(w);
        return;
    }
    w_raw(w, b);
    if (++w->code == 0xFF) {
        w_end_block(w);
        w_start_block(w);
    }
}

size_t dm_disp_packet(uint8_t type, const uint8_t *head, size_t head_n, const uint8_t *data,
                      size_t data_n, uint8_t *out, size_t cap)
{
    if (1 + head_n + data_n + 2 > DM_DISP_MAX_PACKET) {
        return 0;
    }
    cobs_w_t w = {.out = out, .cap = cap};
    w_raw(&w, 0);
    w_start_block(&w);
    uint16_t crc = dm_disp_crc16(&type, 1, 0xFFFF);
    w_byte(&w, type);
    if (head_n) {
        crc = dm_disp_crc16(head, head_n, crc);
        for (size_t i = 0; i < head_n; i++) w_byte(&w, head[i]);
    }
    if (data_n) {
        crc = dm_disp_crc16(data, data_n, crc);
        for (size_t i = 0; i < data_n; i++) w_byte(&w, data[i]);
    }
    w_byte(&w, (uint8_t)crc);
    w_byte(&w, (uint8_t)(crc >> 8));
    /* a block that ended exactly at 254 bytes opened an empty one: COBS keeps it (code 1), the
     * decoder adds no zero after a 0xFF block and none at the end */
    w_end_block(&w);
    w_raw(&w, 0);
    return w.full ? 0 : w.len;
}

static void put16(uint8_t *p, uint16_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
}

size_t dm_disp_hello(uint16_t w, uint16_t h, uint8_t aspect_w, uint8_t aspect_h, uint8_t *out,
                     size_t cap)
{
    uint8_t p[7];
    put16(p, w);
    put16(p + 2, h);
    p[4] = 0; /* 8-bit indexed */
    p[5] = aspect_w;
    p[6] = aspect_h;
    return dm_disp_packet(DM_DISP_HELLO, p, sizeof p, NULL, 0, out, cap);
}

size_t dm_disp_pixels(uint32_t offset, const uint8_t *px, size_t n, uint8_t *out, size_t cap)
{
    uint8_t p[5] = {(uint8_t)offset, (uint8_t)(offset >> 8), (uint8_t)(offset >> 16),
                    (uint8_t)(offset >> 24), 0};
    return dm_disp_packet(DM_DISP_PIXELS, p, sizeof p, px, n, out, cap);
}

size_t dm_disp_frame(uint16_t n, uint8_t *out, size_t cap)
{
    uint8_t p[2];
    put16(p, n);
    return dm_disp_packet(DM_DISP_FRAME, p, sizeof p, NULL, 0, out, cap);
}

size_t dm_disp_key(uint8_t usage, bool down, uint8_t *out, size_t cap)
{
    uint8_t p[2] = {usage, down ? 1 : 0};
    return dm_disp_packet(DM_DISP_KEY, p, sizeof p, NULL, 0, out, cap);
}

long dm_disp_cobs_decode(const uint8_t *in, size_t n, uint8_t *out)
{
    size_t i = 0, o = 0;
    while (i < n) {
        uint8_t code = in[i];
        if (code == 0 || i + code > n) {
            return -1;
        }
        size_t k = (size_t)code - 1;
        memmove(out + o, in + i + 1, k);
        o += k;
        i += code;
        if (code != 0xFF && i < n) {
            out[o++] = 0;
        }
    }
    return (long)o;
}

void dm_disp_rx_init(dm_disp_rx_t *r)
{
    memset(r, 0, sizeof *r);
}

static bool is_text(const uint8_t *p, size_t n)
{
    bool any = false;
    for (size_t i = 0; i < n; i++) {
        if (p[i] >= 0x80 || (p[i] < 0x20 && p[i] != '\r' && p[i] != '\n' && p[i] != '\t')) {
            return false;
        }
        any |= p[i] > ' ';
    }
    return any;
}

dm_disp_rx_event_t dm_disp_rx_byte(dm_disp_rx_t *r, uint8_t b)
{
    if (b != 0) {
        if (r->len < sizeof r->buf) {
            r->buf[r->len++] = b;
        } else {
            r->overflow = true;
        }
        return DM_DISP_RX_NONE;
    }
    size_t n = r->len;
    bool overflow = r->overflow;
    r->len = 0;
    r->overflow = false;
    if (n == 0) {
        return DM_DISP_RX_NONE;
    }
    if (overflow) {
        r->errors++;
        r->payload = r->buf;
        r->payload_len = n;
        r->binary = true;
        return DM_DISP_RX_JUNK;
    }
    long m = dm_disp_cobs_decode(r->buf, n, r->dec);
    if (m >= 3) {
        size_t body = (size_t)m - 2;
        uint16_t crc = (uint16_t)(r->dec[body] | r->dec[body + 1] << 8);
        if (dm_disp_crc16(r->dec, body, 0xFFFF) == crc) {
            r->type = r->dec[0];
            r->payload = r->dec + 1;
            r->payload_len = body - 1;
            return DM_DISP_RX_PACKET;
        }
    }
    r->binary = !is_text(r->buf, n);
    if (r->binary) {
        r->errors++;
    }
    r->payload = r->buf;
    r->payload_len = n;
    return DM_DISP_RX_JUNK;
}
