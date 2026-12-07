/*
 * dm_swi2c — bit-banged I2C master (pure logic over pin callbacks, host-tested against a simulated
 * device). Used on the Grove port: the ESP32-S3's two I2C controllers belong to the calibration
 * EEPROM and the INA228, and bit-banging lets the tester see which line is stuck.
 *
 * Pins are open drain: set(high) releases the line (the pull-ups raise it), set(low) drives 0.
 * The slave may stretch the clock (SCL held low) up to DM_SWI2C_STRETCH_MAX half periods.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_SWI2C_STRETCH_MAX 2000 /* half periods (~10 ms at 100 kHz) */

typedef struct {
    void (*scl)(void *ctx, bool high);
    void (*sda)(void *ctx, bool high);
    bool (*get_scl)(void *ctx);
    bool (*get_sda)(void *ctx);
    void (*half)(void *ctx); /* wait half a clock period */
    void *ctx;
} dm_swi2c_t;

typedef enum {
    DM_I2C_OK = 0,
    DM_I2C_NACK_ADDR,  /* nobody answered the address */
    DM_I2C_NACK_DATA,  /* a written byte was not acknowledged */
    DM_I2C_BUS_STUCK,  /* SDA or SCL low while idle, also after the recovery clocks */
    DM_I2C_STRETCH,    /* SCL held low longer than DM_SWI2C_STRETCH_MAX */
} dm_i2c_status_t;

extern const char *const dm_i2c_status_name[]; /* "ok", "no ACK", "data NACK", "bus stuck", "clock stretch timeout" */

/* Idle check; if SDA is held low, up to 9 clocks + STOP to free it (a slave stuck mid-byte).
 * *sda_low / *scl_low report what was found before the recovery (may be NULL). */
dm_i2c_status_t dm_swi2c_recover(const dm_swi2c_t *b, bool *sda_low, bool *scl_low);

/* START, address + write of w[0..wn), then (repeated START) read of r[0..rn), STOP. wn = rn = 0
 * is an address probe (write direction). rn > 0 with wn = 0 reads directly. */
dm_i2c_status_t dm_swi2c_xfer(const dm_swi2c_t *b, uint8_t addr, const uint8_t *w, size_t wn, uint8_t *r, size_t rn);

#ifdef __cplusplus
}
#endif
