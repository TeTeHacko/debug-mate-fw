#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dm_current.h"
#include "esp_err.h"

#define INA228_REG_VSHUNT 0x04
#define INA228_REG_VBUS 0x05
#define INA228_REG_DIAG_ALRT 0x0B

/* INA228 on I2C1 (0x43). The bus is created once; calling init again (recovery after an I²C
 * error) only re-adds the device, checks the IDs, resets the chip and writes the ADC config.
 * cnvr_alert: ALERT pin (IO6, active low) signals every finished conversion (DIAG_ALRT.CNVR). */
esp_err_t ina228_init(uint32_t i2c_hz, uint16_t adc_config, bool cnvr_alert);

/* SHUNT_CAL and current LSB that stock would use for a range (DisplayContext::updateShuntOfINA).
 * The fast sampler never writes SHUNT_CAL; it derives CURRENT from VSHUNT with these values. */
void ina228_range_cal(dm_range_t range, uint16_t *shunt_cal, float *current_lsb);

/* Raw 24-bit register (VSHUNT 0x04, VBUS 0x05, CURRENT 0x07) / 16-bit (DIAG_ALRT: reading it ends
 * the CNVR alert). After ina228_init(); polled on the controller, ~71 µs at 1 MHz. */
esp_err_t ina228_read24(uint8_t reg, uint32_t *raw);
esp_err_t ina228_read16_fast(uint8_t reg, uint16_t *v);

/* Raw read of n (1..3) bytes from a register — diagnostics (dmctl ina-read). */
esp_err_t ina228_read_raw(uint8_t reg, uint8_t *buf, size_t n);
