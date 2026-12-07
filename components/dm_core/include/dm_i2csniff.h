/*
 * dm_i2csniff — passive I2C bus decoder (pure logic, host-tested; ISR-safe: no allocation, no
 * blocking). Fed with bus events:
 *   - dm_i2csniff_start(): SDA fell while SCL was high (START or repeated START),
 *   - dm_i2csniff_stop():  SDA rose while SCL was high (STOP),
 *   - dm_i2csniff_bit():   SCL rose — the SDA level at that moment.
 * A transaction (START … STOP) becomes one text line, e.g.
 *   "0x44 W FD"                       a write
 *   "0x44 W FD | R 66 66 93 80 00 A2" a write, repeated START, a read
 *   "0x38 W NACK"                      nobody at the address
 *   "0x76 W F4!"                       '!' = a written byte not acknowledged; " ..." = too long
 * A partial byte at a START / STOP (the SCL rise right before them) is dropped.
 *
 * Edge-interrupt sampling (lossy) mode, `edge_tolerant`: an interrupt can arrive after the short
 * START hold time (the START is then not seen) and one SDA interrupt can cover a STOP followed by
 * the next START. So: clocks after an idle bus begin a transaction by themselves, and a START
 * inside a transaction closes its line and opens a new one (a repeated START shows as two lines).
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_I2CSNIFF_LINE 112
#define DM_I2CSNIFF_BOTH 1000 /* samples (250 µs at 4 MS/s): both lines moving = a bus talking */

typedef struct {
    bool active;       /* inside START … STOP */
    bool addr_phase;   /* the next byte is an address */
    bool reading;      /* current segment direction */
    bool nacked;       /* the address was not acknowledged: the rest is noise */
    int bit;           /* bits of the current byte received (0..8, the 9th = ACK) */
    uint8_t byte;
    char line[DM_I2CSNIFF_LINE];
    size_t len;
    bool overflow;     /* the line got too long (" ..." appended at the end) */
    bool edge_tolerant;
    uint8_t prev;      /* samples: the previous one (bit 1 = SDA, bit 0 = SCL); 3 = idle */
    uint32_t edges[2]; /* sampled edges of bit 0 (SCL) and bit 1 (SDA), for dm_i2csniff_lines */
    bool after_gap;    /* prev is the assumed idle after a gap, not a real sample: no edge to count */
    uint32_t t;        /* samples fed (wraps) */
    uint32_t last[2];  /* the sample of each line's last edge */
} dm_i2csniff_t;

void dm_i2csniff_init(dm_i2csniff_t *s);
/* Returns true (edge_tolerant: a line closed by this START, copied into out) — else false. */
bool dm_i2csniff_start(dm_i2csniff_t *s, char *out, size_t cap);
/* Returns true when a transaction line is complete (copied into out, NUL-terminated). */
bool dm_i2csniff_stop(dm_i2csniff_t *s, char *out, size_t cap);
void dm_i2csniff_bit(dm_i2csniff_t *s, bool sda);

/* Sampled bus (SPI dual-line capture): 4 samples per byte, the first in the top bits; each
 * sample is 2 bits, bit 1 = SDA, bit 0 = SCL. Edges become the events above; every finished
 * transaction line is passed to emit(). A byte of four samples equal to the previous one (an idle
 * bus, lines held low) is skipped quickly. */
void dm_i2csniff_feed(dm_i2csniff_t *s, const uint8_t *buf, size_t n, void (*emit)(const char *line, void *ctx),
                      void *ctx);

/* Samples were lost here (between two capture buffers): a transaction in flight is dropped (a
 * cut one would decode as garbage) and decoding resumes at the next START. Returns true if one
 * was dropped. */
bool dm_i2csniff_gap(dm_i2csniff_t *s);

/* Are the two sampled lines the way round the decoder expects? SCL has two edges per bit, SDA at
 * most one (plus START / STOP), so on real traffic the clock has at least twice the edges of the
 * data line. Only edges while the other line moved too (within DM_I2CSNIFF_BOTH samples) count:
 * a UART on one of the pins (a board's boot text before its bus starts) is not a clock. From the edges dm_i2csniff_feed counted: DM_LINES_UNKNOWN until there are enough of
 * them, then DM_LINES_OK or DM_LINES_SWAPPED (bit 1 is the clock) — and the count starts over. */
typedef enum { DM_LINES_UNKNOWN, DM_LINES_OK, DM_LINES_SWAPPED } dm_lines_t;
dm_lines_t dm_i2csniff_lines(dm_i2csniff_t *s);

#ifdef __cplusplus
}
#endif
