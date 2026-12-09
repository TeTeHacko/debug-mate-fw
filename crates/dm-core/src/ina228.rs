//! INA228 register scaling exactly like `Adafruit_INA228` (the version in the stock repo) — port of
//! `dm_ina228.c`.
//!
//! Stock computes in `f32` with some intermediate results in `f64` (C literals `16.0`, `1000.0`, …);
//! the same widening and narrowing is kept here so the outputs match bit for bit. Inputs are raw
//! 24-bit register values as they arrive over I²C (MSB first).

fn sign_extend24(raw24: u32) -> i32 {
    ((raw24 << 8) as i32) >> 8
}

/// Current LSB: `max_current / 2^19`.
#[must_use]
pub fn current_lsb(max_current_a: f32) -> f32 {
    max_current_a / (1u32 << 19) as f32
}

/// `SHUNT_CAL` register value (0x02) — Adafruit `_updateShuntCalRegister()` incl. its
/// float → `uint32_t` truncation.
#[must_use]
pub fn shunt_cal(shunt_ohm: f32, max_current_a: f32, adc_range_40mv: bool) -> u16 {
    let scale: f32 = if adc_range_40mv { 4.0 } else { 1.0 };
    let cal = (13107.2
        * 1_000_000.0
        * f64::from(shunt_ohm)
        * f64::from(current_lsb(max_current_a))
        * f64::from(scale)) as f32;
    cal as u32 as u16
}

/// VSHUNT (0x04) → mV (Adafruit `readShuntVoltage()`).
#[must_use]
pub fn shunt_mv(raw24: u32, adc_range_40mv: bool) -> f32 {
    let scale: f32 = if adc_range_40mv { 78.125 } else { 312.5 };
    let v = sign_extend24(raw24) as f32;
    (f64::from(v) / 16.0 * f64::from(scale) / 1_000_000.0) as f32
}

/// VBUS (0x05) → µV (Adafruit `readBusVoltage()`; the doc comment there wrongly says V).
#[must_use]
pub fn bus_uv(raw24: u32) -> f32 {
    (f64::from(((raw24 & 0xFF_FFFF) >> 4) as f32) * 195.3125) as f32
}

/// CURRENT register value the chip would produce for a VSHUNT reading:
/// `trunc(VSHUNT * 4096 / SHUNT_CAL)` on the 20-bit values, returned as a raw 24-bit register
/// (bits 23:4). Verified on HW against the real CURRENT register (identical or within 1 LSB), so
/// the fast sampler reads only VSHUNT and never rewrites `SHUNT_CAL` on range changes.
#[must_use]
pub fn current_raw_from_vshunt(vshunt_raw24: u32, shunt_cal: u16) -> u32 {
    if shunt_cal == 0 {
        return 0;
    }
    let v20 = i64::from(sign_extend24(vshunt_raw24)) / 16; // exact: the low nibble is always 0
    let c20 = (v20 * 4096 / i64::from(shunt_cal)).clamp(-0x8_0000, 0x7_FFFF); // truncates toward zero
    ((c20 as u32) << 4) & 0xFF_FFFF
}

/// CURRENT (0x07) → mA (Adafruit `readCurrent()`).
#[must_use]
pub fn current_ma(raw24: u32, current_lsb: f32) -> f32 {
    let i = sign_extend24(raw24) as f32;
    (f64::from(i) / 16.0 * f64::from(current_lsb) * 1000.0) as f32
}
