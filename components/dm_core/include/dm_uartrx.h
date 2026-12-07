/*
 * dm_uartrx — a UART receiver over sampled pins (pure logic, host-tested): the I2C sniffer's
 * 4 MS/s capture (dm_i2csniff_feed's format: 4 samples per byte, the first in the top bits, 2 bits
 * each) decoded as 8N1 on one of the two lines. Only whole printable lines are passed on — a board
 * saying "FW-ID: …" or its ESP ROM banner on D6 at boot while the port listens as an I2C sniffer;
 * I2C traffic on the same line decodes as garbage and is dropped (framing errors, non-printable
 * bytes, too short a line).
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_UARTRX_LINE 96
#define DM_UARTRX_MIN 6 /* shorter lines are not passed on (noise that happened to decode) */

typedef struct {
    uint32_t spb_q8;   /* samples per bit × 256 */
    uint8_t shift;     /* the line's bit within a sample: 0 or 1 */
    bool active;       /* inside a character */
    uint32_t t_q8;     /* samples since the start edge × 256 */
    uint32_t next_q8;  /* the next sampling point */
    int bit;           /* 0..7 data, 8 = stop */
    bool half_ok;      /* the start bit was still low in its middle (else a spike, not a start) */
    uint8_t byte;
    uint8_t prev;      /* the line's previous level */
    bool bad;          /* the current line got garbage: dropped at its end */
    uint32_t idle;     /* samples the line has been idle (high) or in a break (low): a long one starts
                        * a new line */
    char line[DM_UARTRX_LINE];
    size_t len;
} dm_uartrx_t;

/* RATE samples/s, BAUD, LINE_BIT: 0 = pin 1 / D6 (bit 0 of a sample), 1 = pin 2 / D7. */
void dm_uartrx_init(dm_uartrx_t *u, uint32_t rate, uint32_t baud, int line_bit);
void dm_uartrx_feed(dm_uartrx_t *u, const uint8_t *buf, size_t n, void (*emit)(const char *line, void *ctx),
                    void *ctx);
/* Samples were lost here (the gap between two DMA blocks is several bits long): a line being
 * received is dropped — it could miss characters; an idle line between two lines loses nothing. */
void dm_uartrx_gap(dm_uartrx_t *u);

#ifdef __cplusplus
}
#endif
