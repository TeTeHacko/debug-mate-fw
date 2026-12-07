/*
 * INA228 scaling taken from Adafruit_INA228.cpp (BSD license, in the stock repo
 * 1_Libraries/Adafruit_INA228_Library). Expressions are rewritten while preserving
 * the types of intermediate results (float vs. double) so the output matches bit for bit.
 */
#include "dm_ina228.h"

static int32_t sign_extend24(uint32_t raw24)
{
    int32_t v = (int32_t)(raw24 & 0xFFFFFFu);
    if (v & 0x800000) {
        v |= (int32_t)0xFF000000;
    }
    return v;
}

float dm_ina228_current_lsb(float max_current_A)
{
    return max_current_A / (float)(1UL << 19);
}

uint16_t dm_ina228_shunt_cal(float shunt_ohm, float max_current_A, bool adc_range_40mV)
{
    float scale = adc_range_40mV ? 4 : 1;
    float shunt_cal = (float)(13107.2 * 1000000.0 * shunt_ohm * dm_ina228_current_lsb(max_current_A) * scale);
    /* Adafruit_I2CRegister::write(uint32_t) — implicit float → uint32_t truncation. */
    return (uint16_t)(uint32_t)shunt_cal;
}

float dm_ina228_shunt_mV(uint32_t raw24, bool adc_range_40mV)
{
    float scale = adc_range_40mV ? 78.125f : 312.5f;
    int32_t v = sign_extend24(raw24);
    return (float)((float)v / 16.0 * scale / 1000000.0);
}

float dm_ina228_bus_uV(uint32_t raw24)
{
    return (float)((float)((raw24 & 0xFFFFFFu) >> 4) * 195.3125);
}

uint32_t dm_ina228_current_raw_from_vshunt(uint32_t vshunt_raw24, uint16_t shunt_cal)
{
    if (shunt_cal == 0) {
        return 0;
    }
    int64_t v20 = sign_extend24(vshunt_raw24) / 16; /* exact: the low nibble is always 0 */
    int64_t c20 = (v20 * 4096) / shunt_cal;          /* C division truncates toward zero */
    if (c20 > 0x7FFFF) {
        c20 = 0x7FFFF;
    } else if (c20 < -0x80000) {
        c20 = -0x80000;
    }
    return ((uint32_t)c20 << 4) & 0xFFFFFFu;
}

float dm_ina228_current_mA(uint32_t raw24, float current_lsb)
{
    int32_t i = sign_extend24(raw24);
    return (float)((float)i / 16.0 * current_lsb * 1000.0);
}
