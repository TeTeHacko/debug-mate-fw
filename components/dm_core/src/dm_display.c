// SPDX-License-Identifier: Apache-2.0 OR MIT
#include "dm_display.h"

#include <stdint.h>
#include <string.h>

/* CRC-16/CCITT-FALSE, a byte at a time: the receiver checks ~500 KB/s at 5 Mbaud */
static const uint16_t s_crc_tab[256] = {
    0x0000, 0x1021, 0x2042, 0x3063, 0x4084, 0x50A5, 0x60C6, 0x70E7,
    0x8108, 0x9129, 0xA14A, 0xB16B, 0xC18C, 0xD1AD, 0xE1CE, 0xF1EF,
    0x1231, 0x0210, 0x3273, 0x2252, 0x52B5, 0x4294, 0x72F7, 0x62D6,
    0x9339, 0x8318, 0xB37B, 0xA35A, 0xD3BD, 0xC39C, 0xF3FF, 0xE3DE,
    0x2462, 0x3443, 0x0420, 0x1401, 0x64E6, 0x74C7, 0x44A4, 0x5485,
    0xA56A, 0xB54B, 0x8528, 0x9509, 0xE5EE, 0xF5CF, 0xC5AC, 0xD58D,
    0x3653, 0x2672, 0x1611, 0x0630, 0x76D7, 0x66F6, 0x5695, 0x46B4,
    0xB75B, 0xA77A, 0x9719, 0x8738, 0xF7DF, 0xE7FE, 0xD79D, 0xC7BC,
    0x48C4, 0x58E5, 0x6886, 0x78A7, 0x0840, 0x1861, 0x2802, 0x3823,
    0xC9CC, 0xD9ED, 0xE98E, 0xF9AF, 0x8948, 0x9969, 0xA90A, 0xB92B,
    0x5AF5, 0x4AD4, 0x7AB7, 0x6A96, 0x1A71, 0x0A50, 0x3A33, 0x2A12,
    0xDBFD, 0xCBDC, 0xFBBF, 0xEB9E, 0x9B79, 0x8B58, 0xBB3B, 0xAB1A,
    0x6CA6, 0x7C87, 0x4CE4, 0x5CC5, 0x2C22, 0x3C03, 0x0C60, 0x1C41,
    0xEDAE, 0xFD8F, 0xCDEC, 0xDDCD, 0xAD2A, 0xBD0B, 0x8D68, 0x9D49,
    0x7E97, 0x6EB6, 0x5ED5, 0x4EF4, 0x3E13, 0x2E32, 0x1E51, 0x0E70,
    0xFF9F, 0xEFBE, 0xDFDD, 0xCFFC, 0xBF1B, 0xAF3A, 0x9F59, 0x8F78,
    0x9188, 0x81A9, 0xB1CA, 0xA1EB, 0xD10C, 0xC12D, 0xF14E, 0xE16F,
    0x1080, 0x00A1, 0x30C2, 0x20E3, 0x5004, 0x4025, 0x7046, 0x6067,
    0x83B9, 0x9398, 0xA3FB, 0xB3DA, 0xC33D, 0xD31C, 0xE37F, 0xF35E,
    0x02B1, 0x1290, 0x22F3, 0x32D2, 0x4235, 0x5214, 0x6277, 0x7256,
    0xB5EA, 0xA5CB, 0x95A8, 0x8589, 0xF56E, 0xE54F, 0xD52C, 0xC50D,
    0x34E2, 0x24C3, 0x14A0, 0x0481, 0x7466, 0x6447, 0x5424, 0x4405,
    0xA7DB, 0xB7FA, 0x8799, 0x97B8, 0xE75F, 0xF77E, 0xC71D, 0xD73C,
    0x26D3, 0x36F2, 0x0691, 0x16B0, 0x6657, 0x7676, 0x4615, 0x5634,
    0xD94C, 0xC96D, 0xF90E, 0xE92F, 0x99C8, 0x89E9, 0xB98A, 0xA9AB,
    0x5844, 0x4865, 0x7806, 0x6827, 0x18C0, 0x08E1, 0x3882, 0x28A3,
    0xCB7D, 0xDB5C, 0xEB3F, 0xFB1E, 0x8BF9, 0x9BD8, 0xABBB, 0xBB9A,
    0x4A75, 0x5A54, 0x6A37, 0x7A16, 0x0AF1, 0x1AD0, 0x2AB3, 0x3A92,
    0xFD2E, 0xED0F, 0xDD6C, 0xCD4D, 0xBDAA, 0xAD8B, 0x9DE8, 0x8DC9,
    0x7C26, 0x6C07, 0x5C64, 0x4C45, 0x3CA2, 0x2C83, 0x1CE0, 0x0CC1,
    0xEF1F, 0xFF3E, 0xCF5D, 0xDF7C, 0xAF9B, 0xBFBA, 0x8FD9, 0x9FF8,
    0x6E17, 0x7E36, 0x4E55, 0x5E74, 0x2E93, 0x3EB2, 0x0ED1, 0x1EF0,
};

uint16_t dm_disp_crc16(const uint8_t *data, size_t n, uint16_t crc)
{
    for (size_t i = 0; i < n; i++) {
        crc = (uint16_t)((crc << 8) ^ s_crc_tab[(crc >> 8) ^ data[i]]);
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

size_t dm_disp_pixels_enc(uint32_t offset, uint8_t enc, const uint8_t *data, size_t n, uint8_t *out, size_t cap)
{
    uint8_t p[5] = {(uint8_t)offset, (uint8_t)(offset >> 8), (uint8_t)(offset >> 16),
                    (uint8_t)(offset >> 24), enc};
    return dm_disp_packet(DM_DISP_PIXELS, p, sizeof p, data, n, out, cap);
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

/* ── the receiver's frame ─────────────────────────────────────────────────────────────────── */

uint16_t dm_disp_rgb565(uint8_t r, uint8_t g, uint8_t b)
{
    return (uint16_t)((r >> 3) << 11 | (g >> 2) << 5 | (b >> 3));
}

void dm_disp_screen_init(dm_disp_screen_t *s, uint8_t *build, uint8_t *shown, size_t cap)
{
    memset(s, 0, sizeof *s);
    s->build = build;
    s->shown = shown;
    s->cap = cap;
    s->last_frame = -1;
    for (int i = 0; i < 256; i++) {
        s->pal[i] = dm_disp_rgb565((uint8_t)i, (uint8_t)i, (uint8_t)i);
    }
}

bool dm_disp_screen_publish(dm_disp_screen_t *s)
{
    if (!s->copy_pending) {
        return false;
    }
    memcpy(s->shown, s->build, (size_t)s->w * s->h);
    memcpy(s->shown_pal, s->pal, sizeof s->pal);
    s->have = true;
    s->copy_pending = false;
    return true;
}

static uint32_t get32(const uint8_t *p)
{
    return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

bool dm_disp_screen_apply(dm_disp_screen_t *s, uint8_t type, const uint8_t *p, size_t n, bool may_copy)
{
    switch (type) {
    case DM_DISP_HELLO: {
        if (n < 5) {
            s->bad++;
            return false;
        }
        uint16_t w = (uint16_t)(p[0] | p[1] << 8), h = (uint16_t)(p[2] | p[3] << 8);
        if (p[4] != 0 || w == 0 || h == 0 || (size_t)w * h > s->cap) {
            s->bad++;
            return false;
        }
        if (w != s->w || h != s->h) {
            s->have = false; /* `shown` is of the old size */
        }
        s->w = w;
        s->h = h;
        s->aspect_w = n >= 7 ? p[5] : 0;
        s->aspect_h = n >= 7 ? p[6] : 0;
        memset(s->build, 0, (size_t)w * h);
        s->copy_pending = false;
        return false;
    }
    case DM_DISP_PALETTE: {
        if (n < 4 || (n - 1) % 3) {
            s->bad++;
            return false;
        }
        unsigned first = p[0];
        for (size_t i = 0; i < (n - 1) / 3 && first + i < 256; i++) {
            s->pal[first + i] = dm_disp_rgb565(p[1 + 3 * i], p[2 + 3 * i], p[3 + 3 * i]);
        }
        return false;
    }
    case DM_DISP_PIXELS: {
        if (!s->w) {
            return false; /* joined mid-stream: nothing to draw into until the next HELLO */
        }
        size_t total = (size_t)s->w * s->h;
        if (n < 5 || get32(p) > total) {
            s->bad++;
            return false;
        }
        size_t off = get32(p), len = n - 5;
        if (p[4] == DM_DISP_ENC_RAW && len <= total - off) {
            memcpy(s->build + off, p + 5, len);
        } else if (p[4] == DM_DISP_ENC_DEFLATE && s->inflate) {
            if (s->inflate(p + 5, len, s->build + off, total - off) == SIZE_MAX) {
                s->bad++; /* a broken stream, or one that runs past the frame: what it wrote is overdrawn
                           * by the next frame */
            }
        } else {
            s->bad++;
        }
        return false;
    }
    case DM_DISP_FRAME: {
        if (!s->w || n < 2) {
            return false;
        }
        int32_t f = p[0] | p[1] << 8;
        if (s->last_frame >= 0) {
            s->lost += (uint32_t)((f - s->last_frame - 1) & 0xFFFF);
        }
        s->last_frame = f;
        s->frames++;
        s->copy_pending = true;
        if (may_copy) {
            dm_disp_screen_publish(s);
        }
        return true;
    }
    default:
        return false; /* a newer sender's packet, or one for the other direction */
    }
}

void dm_disp_fit(uint16_t w, uint16_t h, uint8_t aspect_w, uint8_t aspect_h, int dst_w, int dst_h,
                 int *out_w, int *out_h)
{
    uint32_t aw = aspect_w && aspect_h ? aspect_w : w, ah = aspect_w && aspect_h ? aspect_h : h;
    int ow = dst_w, oh = (int)((uint32_t)dst_w * ah / aw);
    if (oh > dst_h) {
        oh = dst_h;
        ow = (int)((uint32_t)dst_h * aw / ah);
    }
    *out_w = ow < 1 ? 1 : ow;
    *out_h = oh < 1 ? 1 : oh;
}

void dm_disp_fit_rounded(uint16_t w, uint16_t h, uint8_t aspect_w, uint8_t aspect_h, int dst_w, int dst_h,
                         int radius, int *out_w, int *out_h)
{
    dm_disp_fit(w, h, aspect_w, aspect_h, dst_w, dst_h, out_w, out_h);
    if (radius <= 0) {
        return;
    }
    if (radius > dst_w / 2) {
        radius = dst_w / 2;
    }
    if (radius > dst_h / 2) {
        radius = dst_h / 2;
    }
    /* shrink (keeping the aspect: the width drives, the height follows) until the corner fits */
    uint32_t aw = aspect_w && aspect_h ? aspect_w : w, ah = aspect_w && aspect_h ? aspect_h : h;
    for (int ow = *out_w; ow >= 1; ow--) {
        int oh = (int)((uint32_t)ow * ah / aw);
        if (oh < 1) {
            oh = 1;
        }
        if (oh > *out_h) {
            continue; /* never taller than the plain fit */
        }
        int x0 = (dst_w - ow) / 2, y0 = (dst_h - oh) / 2;
        int dx = radius - x0, dy = radius - y0;
        if (dx <= 0 || dy <= 0 || dx * dx + dy * dy <= radius * radius) {
            *out_w = ow;
            *out_h = oh;
            return;
        }
    }
    *out_w = 1;
    *out_h = 1;
}

void dm_disp_scale565(const dm_disp_screen_t *s, uint16_t *dst, int dst_stride, int out_w, int out_h)
{
    if (!s->have || out_w <= 0 || out_h <= 0) {
        return;
    }
    uint32_t sx_step = ((uint32_t)s->w << 16) / (uint32_t)out_w;
    for (int y = 0; y < out_h; y++) {
        const uint8_t *row = s->shown + (size_t)((uint32_t)y * s->h / (uint32_t)out_h) * s->w;
        uint16_t *d = dst + (size_t)y * dst_stride;
        uint32_t sx = 0;
        for (int x = 0; x < out_w; x++, sx += sx_step) {
            d[x] = s->shown_pal[row[sx >> 16]];
        }
    }
}

/* ── the wheel as held keys ───────────────────────────────────────────────────────────────── */

int dm_disp_wheel_turn(dm_disp_wheel_t *w, uint8_t usage, uint32_t now_ms, uint8_t ev[2][2])
{
    int n = 0;
    if (w->held && w->held != usage) {
        ev[n][0] = w->held;
        ev[n][1] = 0;
        n++;
        w->held = 0;
    }
    /* every detent is a press, the first one and the ones while it is held (a key's auto-repeat):
     * a game keeps turning, a menu moves one item per detent */
    ev[n][0] = usage;
    ev[n][1] = 1;
    n++;
    w->held = usage;
    w->release_ms = now_ms + DM_DISP_WHEEL_HOLD_MS;
    return n;
}

int dm_disp_wheel_tick(dm_disp_wheel_t *w, uint32_t now_ms, bool force, uint8_t ev[1][2])
{
    if (!w->held || (!force && (int32_t)(now_ms - w->release_ms) < 0)) {
        return 0;
    }
    ev[0][0] = w->held;
    ev[0][1] = 0;
    w->held = 0;
    return 1;
}
