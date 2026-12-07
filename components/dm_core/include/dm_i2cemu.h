/*
 * dm_i2cemu — devices the Mate can pretend to be on an I2C bus (pure logic, host-tested). The
 * firmware's I2C slave passes what the master wrote to dm_i2cemu_rx() and sends what
 * dm_i2cemu_tx() returns when the master reads.
 *
 *  DS3231 RTC (0x68): registers 0x00-0x12; the time registers follow the Mate's clock plus an
 *    offset that the master (or dmctl, from the PC's clock) sets; OSF (status bit 7, "the
 *    oscillator stopped": RTClib's lostPower()) stays set until a time is set.
 *  AHT20 / DHT20 (0x38): AC 33 00 starts a measurement, a read returns status + 20-bit RH + 20-bit
 *    T + CRC-8 of the values set with dm_i2cemu_set_env(); 71 / BE / BA are accepted.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum { DM_EMU_DS3231, DM_EMU_AHT20, DM_EMU_KINDS } dm_emu_kind_t;

extern const char *const dm_emu_name[DM_EMU_KINDS]; /* "DS3231", "AHT20" */
extern const uint8_t dm_emu_addr[DM_EMU_KINDS];     /* 0x68, 0x38 */

typedef struct {
    dm_emu_kind_t kind;
    uint8_t ptr;          /* DS3231 register pointer */
    uint8_t reg[0x13];    /* DS3231: control / status / aging / temperature (time is computed) */
    int64_t offset_s;     /* DS3231: RTC time = now_s + offset_s */
    bool time_set;
    bool ptr_written;     /* DS3231: the last write set the pointer (a register read follows) */
    uint8_t last_cmd;     /* AHT20 */
    double t_c, rh;       /* AHT20 values */
    uint32_t reads, writes;
} dm_i2cemu_t;

void dm_i2cemu_init(dm_i2cemu_t *e, dm_emu_kind_t kind);

/* The master wrote d[0..n) (DS3231: d[0] = register pointer, then data). now_s = a monotonic
 * clock in seconds (the Mate's). */
void dm_i2cemu_rx(dm_i2cemu_t *e, const uint8_t *d, size_t n, uint64_t now_s);

/* The master reads: up to cap bytes into out; returns their number. */
size_t dm_i2cemu_tx(dm_i2cemu_t *e, uint8_t *out, size_t cap, uint64_t now_s);

/* How many bytes to queue for this read. The ESP32-S3 slave preloads the byte after the last one
 * a master read and that byte would start the next answer, so the answer must be exactly as
 * long as the read: DS3231 as RTClib reads it (pointer 0x00 → 7 now(), 0x0F → 1 lostPower(),
 * 0x11 → 2 temperature, a read without a pointer (a probe) → 1); AHT20: 7 after a measurement
 * command, else 1 (status). */
size_t dm_i2cemu_tx_len(const dm_i2cemu_t *e);

/* DS3231: set the time (Unix seconds, UTC) as of now_s; clears OSF. */
void dm_i2cemu_set_time(dm_i2cemu_t *e, uint32_t unix_s, uint64_t now_s);
uint32_t dm_i2cemu_time(const dm_i2cemu_t *e, uint64_t now_s);

/* AHT20: what it measures. */
void dm_i2cemu_set_env(dm_i2cemu_t *e, double t_c, double rh);

/* Unix seconds ↔ calendar (UTC; years 2000-2099 for the DS3231's century bit). */
typedef struct {
    int year, month, day, hour, min, sec, wday; /* wday 0 = Sunday */
} dm_civil_t;
void dm_civil_from_unix(uint32_t t, dm_civil_t *c);
uint32_t dm_unix_from_civil(const dm_civil_t *c);

#ifdef __cplusplus
}
#endif
