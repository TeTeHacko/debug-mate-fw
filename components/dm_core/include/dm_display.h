/*
 * dm_display — the Mate display protocol (docs/DISPLAY.md), pure logic, host-tested: packets
 * 0x00 COBS(type, payload, CRC-16/CCITT-FALSE LE) 0x00. The sender's encoder and the receiver's
 * decoder, shared by tools/display-sender (any board) and the Mate's planned display mode.
 *
 * SPDX-License-Identifier: Apache-2.0 OR MIT — this file and dm_display.c may be copied into
 * a sender under either licence (MIT for GPL-2.0 programs such as a Doom port).
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

enum {
    DM_DISP_HELLO = 0x01,   /* w:u16 h:u16 format:u8 aspect_w:u8 aspect_h:u8 */
    DM_DISP_PALETTE = 0x02, /* first:u8 rgb[n*3] */
    DM_DISP_PIXELS = 0x03,  /* offset:u32 encoding:u8 data */
    DM_DISP_FRAME = 0x04,   /* n:u16 */
    DM_DISP_KEY = 0x10,     /* usage:u8 state:u8 (1 down, 0 up) */
};

enum {
    DM_DISP_ENC_RAW = 0,     /* PIXELS data = the indices */
    DM_DISP_ENC_DEFLATE = 1, /* PIXELS data = raw DEFLATE (RFC 1951) of the indices */
};

#define DM_DISP_MAX_PACKET 8192u /* decoded: type + payload + CRC */
/* the most bytes one packet takes on the wire: both delimiters and the COBS overhead */
#define DM_DISP_WIRE_MAX(body) ((body) + (body) / 254u + 3u)

uint16_t dm_disp_crc16(const uint8_t *data, size_t n, uint16_t crc); /* start with 0xFFFF */

/* One packet of type `type` whose payload is head[0..head_n) followed by data[0..data_n) (either
 * may be NULL / 0), written to out. Returns its length, 0 when it does not fit cap or the packet
 * is longer than DM_DISP_MAX_PACKET. */
size_t dm_disp_packet(uint8_t type, const uint8_t *head, size_t head_n, const uint8_t *data,
                      size_t data_n, uint8_t *out, size_t cap);

/* Convenience packets; each returns its length (0 = did not fit). */
size_t dm_disp_hello(uint16_t w, uint16_t h, uint8_t aspect_w, uint8_t aspect_h, uint8_t *out,
                     size_t cap);
size_t dm_disp_pixels(uint32_t offset, const uint8_t *px, size_t n, uint8_t *out, size_t cap);
/* PIXELS with an encoding: `data` is already encoded (DM_DISP_ENC_DEFLATE: the sender's deflate) */
size_t dm_disp_pixels_enc(uint32_t offset, uint8_t enc, const uint8_t *data, size_t n, uint8_t *out, size_t cap);
size_t dm_disp_frame(uint16_t n, uint8_t *out, size_t cap);
size_t dm_disp_key(uint8_t usage, bool down, uint8_t *out, size_t cap);

/* COBS-decode in place (out may equal in). Returns the decoded length, or -1 if malformed. */
long dm_disp_cobs_decode(const uint8_t *in, size_t n, uint8_t *out);

typedef enum {
    DM_DISP_RX_NONE,   /* nothing complete yet */
    DM_DISP_RX_PACKET, /* a valid packet: type, payload, len */
    DM_DISP_RX_JUNK,   /* bytes between delimiters that are no packet (text or a damaged one):
                        * payload / len are the raw bytes; binary = not plain text */
} dm_disp_rx_event_t;

typedef struct {
    uint8_t buf[DM_DISP_WIRE_MAX(DM_DISP_MAX_PACKET)]; /* the raw run since the last 0x00 */
    uint8_t dec[DM_DISP_WIRE_MAX(DM_DISP_MAX_PACKET)]; /* it decoded (a junk run stays in buf) */
    size_t len;
    bool overflow; /* the current run outgrew buf: dropped at its end */
    uint32_t errors; /* damaged packets (binary junk) */
    /* the last event */
    uint8_t type;
    const uint8_t *payload;
    size_t payload_len;
    bool binary;
} dm_disp_rx_t;

void dm_disp_rx_init(dm_disp_rx_t *r);
/* Feed one byte; an event's payload stays valid until the next call. */
dm_disp_rx_event_t dm_disp_rx_byte(dm_disp_rx_t *r, uint8_t b);

/* ── The receiver's frame (the Mate's display view) ──────────────────────────────────────── */

/* Inflates raw DEFLATE `in` into `out` (at most `cap` bytes): the length, or SIZE_MAX if it fails
 * or would not fit. Supplied by the platform (the ESP32-S3 ROM's tinfl, zlib on a host). */
typedef size_t (*dm_disp_inflate_fn)(const uint8_t *in, size_t n, uint8_t *out, size_t cap);

/* Packets build the next frame in `build` / `pal`; FRAME copies it to `shown` / `shown_pal`, which
 * is all a renderer looks at: a HELLO (it clears `build`) or the rows of the next frame never show
 * half done. Buffers come from the caller (PSRAM), `cap` pixels each. */
typedef struct {
    uint8_t *build, *shown;
    size_t cap;
    uint16_t w, h;               /* the mode (0 = no HELLO yet) */
    uint8_t aspect_w, aspect_h;  /* 0:0 = square pixels */
    uint16_t pal[256];           /* RGB565 */
    uint16_t shown_pal[256];
    bool have;                   /* `shown` holds a complete frame of this mode */
    bool copy_pending;           /* FRAME came while `shown` was busy: dm_disp_screen_publish() */
    uint32_t frames, lost, bad;  /* frames shown, gaps in their counter, packets that did not fit */
    int32_t last_frame;          /* -1 = none yet */
    dm_disp_inflate_fn inflate;  /* NULL: DEFLATE pixels are bad packets */
} dm_disp_screen_t;

void dm_disp_screen_init(dm_disp_screen_t *s, uint8_t *build, uint8_t *shown, size_t cap);
/* Apply one packet. Returns true on FRAME: the frame is complete. With `may_copy` false (the
 * renderer holds `shown`) the copy waits in copy_pending for dm_disp_screen_publish(). */
bool dm_disp_screen_apply(dm_disp_screen_t *s, uint8_t type, const uint8_t *p, size_t n, bool may_copy);
/* Copy a pending frame to `shown` (call when `shown` is free). Returns whether it copied. */
bool dm_disp_screen_publish(dm_disp_screen_t *s);

uint16_t dm_disp_rgb565(uint8_t r, uint8_t g, uint8_t b);
/* The largest out_w × out_h within dst_w × dst_h at the display aspect (aspect_w:aspect_h, or the
 * frame's own when 0:0). */
void dm_disp_fit(uint16_t w, uint16_t h, uint8_t aspect_w, uint8_t aspect_h, int dst_w, int dst_h,
                 int *out_w, int *out_h);
/* Like dm_disp_fit, but the four corners of the centred rectangle must lie inside the rounded
 * rectangle dst_w x dst_h with corner radius `radius` (the enclosure's cut-out). radius 0 = dm_disp_fit. */
void dm_disp_fit_rounded(uint16_t w, uint16_t h, uint8_t aspect_w, uint8_t aspect_h, int dst_w, int dst_h,
                         int radius, int *out_w, int *out_h);
/* `shown` scaled (nearest) to out_w × out_h in RGB565, written at dst (row stride dst_stride pixels). */
void dm_disp_scale565(const dm_disp_screen_t *s, uint16_t *dst, int dst_stride, int out_w, int out_h);

/* ── The Mate's wheel as held keys ─────────────────────────────────────────────────────── */

/* Turning the wheel holds a key (Left / Right) down while detents keep coming and releases it
 * DM_DISP_WHEEL_HOLD_MS after the last one; the other direction releases it at once. A game turns
 * smoothly instead of one tic per detent. Events come out as {usage, down} pairs. */
#define DM_DISP_WHEEL_HOLD_MS 150u

typedef struct {
    uint8_t held;         /* the usage held down, 0 = none */
    uint32_t release_ms;  /* when it goes up without another detent */
} dm_disp_wheel_t;

/* A detent of `usage`: up to 2 events (release the other key, press this one — again while it is
 * held, like a key's auto-repeat: a menu moves one item per detent). */
int dm_disp_wheel_turn(dm_disp_wheel_t *w, uint8_t usage, uint32_t now_ms, uint8_t ev[2][2]);
/* Time passes: the release when the hold ran out (0 or 1 event). `force` releases now. */
int dm_disp_wheel_tick(dm_disp_wheel_t *w, uint32_t now_ms, bool force, uint8_t ev[1][2]);

#ifdef __cplusplus
}
#endif
