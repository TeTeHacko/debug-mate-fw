/* A minimal I2C slave on I2C0 that answers byte by byte (see i2cslave.c). */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "esp_err.h"

#define I2CS_MAX 64 /* the longest write / read answer */

/* In the interrupt: the master wrote d[0..n) (the whole write, delivered at its STOP or at the
 * repeated START that follows it); the master starts a read: fill out, return its length (the
 * master reading past it gets 0xFF). */
typedef void (*i2cs_write_cb_t)(const uint8_t *d, size_t n, void *arg);
typedef size_t (*i2cs_read_cb_t)(uint8_t *out, size_t cap, void *arg);
/* In the interrupt: the read ended after the master took n bytes. */
typedef void (*i2cs_done_cb_t)(size_t n, void *arg);

typedef struct {
    uint32_t reads, writes, bytes_read, overruns;
} i2cs_stats_t;

esp_err_t i2cs_start(int sda, int scl, uint8_t addr, bool pullups, i2cs_write_cb_t on_write,
                     i2cs_read_cb_t on_read, i2cs_done_cb_t on_done, void *arg);
void i2cs_stop(void);
void i2cs_get_stats(i2cs_stats_t *st);
