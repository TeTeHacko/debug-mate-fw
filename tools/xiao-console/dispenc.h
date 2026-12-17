/* dispenc.h — the Mate display protocol's sender side for the xiao-console (docs/DISPLAY.md), header-only
 * and libc-free: COBS + CRC-16/CCITT-FALSE, and the test picture of the console's `disp` command.
 * tests/native/test_dispenc.cpp compiles this same file and checks it byte for byte against
 * components/dm_core/src/dm_display.c, then decodes the picture with the receiver. C and C++.
 *
 * The picture: 64×48 (aspect 4:3), 8 vertical colour bars (rows 0..39, indices 1..8) over a counter row
 * (rows 40..47): 16 cells of 4 px showing the frame number in binary, MSB first (on = 9 white, off = 10 grey).
 */
#pragma once
#include <stdint.h>

#define DISPENC_W 64u
#define DISPENC_H 48u
#define DISPENC_CHUNK 512u /* pixels per PIXELS packet */
#define DISPENC_BARS_H 40u
#define DISPENC_PACKET_MAX (DISPENC_CHUNK + 5u + 3u + (DISPENC_CHUNK + 8u) / 254u + 4u)

/* index 0 black, 1..8 the bars (red green blue yellow cyan magenta white orange), 9 white, 10 grey */
static const uint8_t k_dispenc_palette[11 * 3] = {
    0,   0,   0,   /* 0 black */
    255, 0,   0,   /* 1 red */
    0,   255, 0,   /* 2 green */
    0,   0,   255, /* 3 blue */
    255, 255, 0,   /* 4 yellow */
    0,   255, 255, /* 5 cyan */
    255, 0,   255, /* 6 magenta */
    255, 255, 255, /* 7 white */
    255, 128, 0,   /* 8 orange */
    255, 255, 255, /* 9 counter bit set */
    64,  64,  64,  /* 10 counter bit clear */
};

typedef struct {
    uint8_t *out;
    uint32_t len, code_at;
    uint8_t code;
} dispenc_w_t;

static inline void dispenc_block(dispenc_w_t *w)
{
    w->code_at = w->len;
    w->code = 1;
    w->out[w->len++] = 0; /* the code byte, filled in when the block ends */
}

static inline void dispenc_byte(dispenc_w_t *w, uint8_t b)
{
    if (b == 0) {
        w->out[w->code_at] = w->code;
        dispenc_block(w);
        return;
    }
    w->out[w->len++] = b;
    if (++w->code == 0xFF) {
        w->out[w->code_at] = w->code;
        dispenc_block(w);
    }
}

static inline uint16_t dispenc_crc(uint16_t crc, uint8_t b)
{
    crc = (uint16_t)(crc ^ (uint16_t)(b << 8));
    for (int i = 0; i < 8; i++) {
        crc = (crc & 0x8000) ? (uint16_t)((crc << 1) ^ 0x1021) : (uint16_t)(crc << 1);
    }
    return crc;
}

/* 0x00 COBS(type head data crc16le) 0x00 into out; returns the length (out needs DISPENC_PACKET_MAX). */
static inline uint32_t dispenc_packet(uint8_t type, const uint8_t *head, uint32_t hn, const uint8_t *data,
                                      uint32_t dn, uint8_t *out)
{
    dispenc_w_t w;
    w.out = out;
    w.len = 0;
    out[w.len++] = 0;
    dispenc_block(&w);
    uint16_t crc = dispenc_crc(0xFFFF, type);
    dispenc_byte(&w, type);
    for (uint32_t i = 0; i < hn; i++) {
        crc = dispenc_crc(crc, head[i]);
        dispenc_byte(&w, head[i]);
    }
    for (uint32_t i = 0; i < dn; i++) {
        crc = dispenc_crc(crc, data[i]);
        dispenc_byte(&w, data[i]);
    }
    dispenc_byte(&w, (uint8_t)crc);
    dispenc_byte(&w, (uint8_t)(crc >> 8));
    w.out[w.code_at] = w.code;
    out[w.len++] = 0;
    return w.len;
}

/* The protocol's individual packets, for senders that draw their own framebuffer (the games).
 * Each returns the wire length; `out` needs DISPENC_PACKET_MAX for up to DISPENC_CHUNK pixels. */
static inline uint32_t dispenc_hello_pkt(uint16_t w, uint16_t h, uint8_t aspect_w, uint8_t aspect_h, uint8_t *out)
{
    uint8_t head[7] = {(uint8_t)w, (uint8_t)(w >> 8), (uint8_t)h, (uint8_t)(h >> 8), 0, aspect_w, aspect_h};
    return dispenc_packet(0x01, head, sizeof head, 0, 0, out);
}

static inline uint32_t dispenc_palette_pkt(uint8_t first, const uint8_t *rgb, uint32_t n, uint8_t *out)
{
    return dispenc_packet(0x02, &first, 1, rgb, n, out);
}

static inline uint32_t dispenc_pixels_pkt(uint32_t offset, const uint8_t *px, uint32_t n, uint8_t *out)
{
    uint8_t head[5] = {(uint8_t)offset, (uint8_t)(offset >> 8), (uint8_t)(offset >> 16),
                       (uint8_t)(offset >> 24), 0};
    return dispenc_packet(0x03, head, sizeof head, px, n, out);
}

static inline uint32_t dispenc_frame_pkt(uint16_t n, uint8_t *out)
{
    uint8_t fr[2] = {(uint8_t)n, (uint8_t)(n >> 8)};
    return dispenc_packet(0x04, fr, sizeof fr, 0, 0, out);
}

/* The picture's pixel (palette index) at (x, y) of frame n. */
static inline uint8_t dispenc_pixel(uint32_t x, uint32_t y, uint16_t n)
{
    if (y < DISPENC_BARS_H) {
        return (uint8_t)(1 + x / 8);
    }
    return (n >> (15 - x / 4)) & 1 ? 9 : 10;
}

/* One whole frame n: HELLO, PALETTE, the pixels in DISPENC_CHUNK pieces, FRAME. Every packet goes through
 * put(ctx, bytes, len). `buf` is DISPENC_PACKET_MAX bytes of scratch. */
static inline void dispenc_frame(uint16_t n, uint8_t *buf, void (*put)(void *ctx, const uint8_t *p, uint32_t len),
                                 void *ctx)
{
    uint8_t hello[7] = {(uint8_t)DISPENC_W, (uint8_t)(DISPENC_W >> 8), (uint8_t)DISPENC_H,
                        (uint8_t)(DISPENC_H >> 8), 0, 4, 3};
    put(ctx, buf, dispenc_packet(0x01, hello, sizeof hello, 0, 0, buf));
    uint8_t pal0 = 0;
    put(ctx, buf, dispenc_packet(0x02, &pal0, 1, k_dispenc_palette, sizeof k_dispenc_palette, buf));
    for (uint32_t off = 0; off < DISPENC_W * DISPENC_H; off += DISPENC_CHUNK) {
        uint8_t head[5] = {(uint8_t)off, (uint8_t)(off >> 8), (uint8_t)(off >> 16), (uint8_t)(off >> 24), 0};
        uint8_t px[DISPENC_CHUNK];
        for (uint32_t i = 0; i < DISPENC_CHUNK; i++) {
            px[i] = dispenc_pixel((off + i) % DISPENC_W, (off + i) / DISPENC_W, n);
        }
        put(ctx, buf, dispenc_packet(0x03, head, sizeof head, px, DISPENC_CHUNK, buf));
    }
    uint8_t fr[2] = {(uint8_t)n, (uint8_t)(n >> 8)};
    put(ctx, buf, dispenc_packet(0x04, fr, sizeof fr, 0, 0, buf));
}
