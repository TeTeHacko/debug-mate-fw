/*
 * dm_la — a 2-channel logic analyzer capture (pure logic, host-tested). The sampler delivers
 * blocks of packed samples (4 per byte, the first in the top bits; each 2 bits: bit 1 = pin 2,
 * bit 0 = pin 1 — the sniffer's format); dm_la_feed() waits for the trigger and copies the block
 * before it (pre-trigger) and the following ones into the capture memory until it is full.
 *
 * Blocks follow each other with a short gap (the sampler's DMA transactions are not seamless):
 * a client marks a gap every `block` bytes of the capture.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum { DM_LA_IDLE, DM_LA_ARMED, DM_LA_CAPTURING, DM_LA_DONE } dm_la_state_t;
typedef enum {
    DM_LA_TRIG_NOW,   /* the next block */
    DM_LA_TRIG_EDGE,  /* any change on either pin */
    DM_LA_TRIG_START, /* I2C START: pin 2 (SDA) falls while pin 1 (SCL) is high */
    DM_LA_TRIGGERS
} dm_la_trigger_t;

typedef struct {
    uint8_t *mem;     /* capture memory (PSRAM) */
    size_t cap;       /* its size: a whole number of blocks */
    size_t block;     /* bytes per sampler block */
    size_t len;       /* captured bytes */
    size_t trig;      /* sample index of the trigger within the capture */
    dm_la_state_t state;
    dm_la_trigger_t trigger;
    uint8_t prev;     /* the last sample seen (2 bits) */
    bool fresh;       /* armed, no block seen yet: prev is stale (not fed while idle) */
    bool have_pre;    /* mem[0..block) holds the block before the current one */
} dm_la_t;

void dm_la_init(dm_la_t *la, uint8_t *mem, size_t cap, size_t block);
void dm_la_arm(dm_la_t *la, dm_la_trigger_t trigger);

/* One sampler block (n == block). Returns true when the capture just completed. */
bool dm_la_feed(dm_la_t *la, const uint8_t *b, size_t n);

/* For drawing: what each pixel column shows of samples [first, first + count) of a capture —
 * out[c]: bit 0 pin 1 seen high, bit 1 pin 1 seen low, bit 2 pin 2 high, bit 3 pin 2 low (both
 * bits of a pin = it toggled within the column). */
void dm_la_columns(const uint8_t *packed, size_t first, size_t count, int cols, uint8_t *out);

/* The first sample index in b[0..n) that fires `trigger` after the sample `prev`; -1 if none. */
long dm_la_find(dm_la_trigger_t trigger, uint8_t prev, const uint8_t *b, size_t n);

#ifdef __cplusplus
}
#endif
