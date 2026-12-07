/*
 * dm_current — current conversion for the XIAO Debug Mate (port of stock `0_Firmware/src/Tool.cpp`).
 *
 * Pure math with no I²C/GPIO: called on the ESP32-S3 and in host tests
 * (tests/native), where outputs are compared bit-exactly against the verbatim stock code.
 *
 * Stock current (FunctionPowerState.cpp):
 *     I [A] = max(0, ina228.readCurrent() [mA] / 1000 + getCompensation() [A])
 * where getCompensation() = clamp(polynomial(U_shunt) * range correction) + EEPROM coefficient.
 *
 * Difference from stock (intentional, results unchanged): stock reads MOS1/MOS2 twice
 * (in getShuntVoltage() and in getCompensation()), here one snapshot of the range
 * is passed in — if the MOSFET switches between reads, stock mixes two ranges.
 */
#pragma once

#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_CALIB_N_VALUES 57

/* Layout identical to stock `EEPROM_VALUE_T` (57× double = 456 B from address 0 of EEPROM 0x50).
 * Indices: [0..12] µA range (offset 0), [12..24] mA (offset 12), [24..36] A (offset 24),
 * [37..51] fifths of segments 6/7/8 for the A range, [52..56] fifths of segment 10 for the mA range. */
typedef struct {
    double value[DM_CALIB_N_VALUES];
} dm_calib_t;

/* HW auto-range by (MOS1, MOS2). Shunt values = stock DisplayContext::updateShuntOfINA(). */
typedef enum {
    DM_RANGE_LOW = 0,  /* (0,0): 9.936290 Ω, max 7 mA      — µA range */
    DM_RANGE_MID = 1,  /* (1,0): 1.023875 Ω, max 139.4 mA  — mA range */
    DM_RANGE_HIGH = 2, /* (1,1): 0.1075482 Ω, max 1.5 A    — A range   */
    DM_RANGE_INVALID = 3, /* (0,1): stock does not handle this (offset 0, clamp to [0,0]) */
} dm_range_t;

dm_range_t dm_range_from_mos(int mos1, int mos2);

/* Stock offset into the EEPROM table for the range (0 / 12 / 24; INVALID → 0). */
int dm_range_offset(dm_range_t range);

/* Result of calCompensationByShuntVol(): base correction [mA] and an index into dm_calib_t (-1 = none). */
typedef struct {
    double base_mA;
    int seg_idx;
} dm_comp_seg_t;

/* Port calCompensationByShuntVol(U [V], offset). */
dm_comp_seg_t dm_comp_by_shunt_voltage(double shunt_V, int offset, const dm_calib_t *calib);

/* Port of getShuntVoltage() without reading HW: U_shunt [V] clamped per range. */
double dm_clamp_shunt_voltage(double shunt_V, dm_range_t range);

/* Port of getCompensation(): shunt_mV = readShuntVoltage() (see dm_ina228_shunt_mV). Returns A.
 * Stock converts to V as float / int → float; the same here, for bit-exact parity. */
double dm_compensation_A(float shunt_mV, dm_range_t range, const dm_calib_t *calib);

/* Stock composition of one current sample: max(0.0, current_mA / 1000 + comp_A) with the same
 * float/double semantics (float / int → float, then + double). Returns A. */
double dm_stock_current_A(float current_mA, double comp_A);

/* Current conversion mode: STOCK = stock compensation (polynomials + EEPROM, clamped at 0),
 * RAW = the INA228 CURRENT value with the nominal shunt only — no compensation, no clamp
 * (a negative value shows the zero offset).
 * Default RAW: against reference resistors the stock compensation added a constant ~0.8 µA in the
 * µA range and ~1.8 µA in the mA range at no load; elsewhere both agreed within ~1 %. */
typedef enum { DM_COMP_STOCK = 0, DM_COMP_RAW = 1 } dm_comp_mode_t;
#define DM_COMP_DEFAULT DM_COMP_RAW
double dm_current_A(float current_mA, double comp_A, dm_comp_mode_t mode);

/* The HW auto-range stays in the mA range after a load above ~7.4 mA (its comparator only returns
 * on a reverse current, e.g. when a target with capacitors is pulled out), and below about 1 mA
 * the readings there are ~±20 µA noisy: true when that deserves a hint to the user. */
#define DM_RANGE_HINT_BELOW_A 1e-3
bool dm_range_stuck_hint(dm_range_t range, double current_A);

/* Stock load voltage: (bus_uV / 1000 - shunt_mV) / 1000 in float arithmetic. Returns V. */
double dm_stock_load_voltage_V(float bus_uV, float shunt_mV);

#ifdef __cplusplus
}
#endif
