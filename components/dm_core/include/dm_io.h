/*
 * dm_io — the IO port mode's signal decoding (pure logic, host-tested): DHT11 / DHT22 frames and
 * the Grove ultrasonic ranger's echo from captured pulses (level + duration, as an RMT receiver
 * delivers them), and the frequency from counted edges.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    uint8_t level; /* 0 / 1 */
    uint32_t us;   /* duration */
} dm_pulse_t;

/* A DHT answer after the host's start pulse: ~80 µs low + ~80 µs high, then 40 bits of ~50 µs low +
 * 26-28 µs (0) or ~70 µs (1) high. Checksum checked; DHT11 vs DHT22 from the format (a DHT22's
 * first byte is the RH × 10 high byte, ≤ 3). */
bool dm_dht_decode(const dm_pulse_t *p, size_t n, double *t_c, double *rh, bool *dht11);

/* Grove ultrasonic ranger: the echo is the first high pulse after the module took the line low
 * (≥ 100 µs, ≤ 30 ms); distance = µs / 58 (cm). */
bool dm_ultrasonic_cm(const dm_pulse_t *p, size_t n, double *cm);

/* Rising edges counted over window_us → Hz. */
double dm_io_freq(uint32_t rising, uint32_t window_us);

#ifdef __cplusplus
}
#endif
