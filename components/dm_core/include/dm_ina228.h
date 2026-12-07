/*
 * dm_ina228 — INA228 register scaling exactly like Adafruit_INA228 (the version in the stock repo).
 *
 * Stock computes in float with partial intermediate results in double (literals 16.0, 1000.0, …);
 * for bit-exact parity with stock the same semantics are preserved here.
 * Inputs are raw 24-bit register values as they arrive over I²C (MSB first).
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Current LSB: max_current / 2^19 (float). */
float dm_ina228_current_lsb(float max_current_A);

/* SHUNT_CAL register value (0x02) — Adafruit _updateShuntCalRegister() incl. float→uint truncation. */
uint16_t dm_ina228_shunt_cal(float shunt_ohm, float max_current_A, bool adc_range_40mV);

/* VSHUNT (0x04) → mV (Adafruit readShuntVoltage()). */
float dm_ina228_shunt_mV(uint32_t raw24, bool adc_range_40mV);

/* VBUS (0x05) → µV (Adafruit readBusVoltage(); the doc comment there wrongly says V). */
float dm_ina228_bus_uV(uint32_t raw24);

/* CURRENT register value the chip would produce for a VSHUNT reading: trunc(VSHUNT * 4096 / SHUNT_CAL)
 * on the 20-bit values, returned as a raw 24-bit register (bits 23:4). Verified on HW: identical
 * or within 1 LSB of the real CURRENT register (AVG > 1 averages products, not values).
 * Lets the fast sampler read only VSHUNT and never rewrite SHUNT_CAL on range changes. */
uint32_t dm_ina228_current_raw_from_vshunt(uint32_t vshunt_raw24, uint16_t shunt_cal);

/* CURRENT (0x07) → mA (Adafruit readCurrent()). */
float dm_ina228_current_mA(uint32_t raw24, float current_lsb);

#ifdef __cplusplus
}
#endif
