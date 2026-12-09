//! Factory calibration from the I²C EEPROM FT24C08A at 0x50–0x53 (I2C0, SDA=GPIO1, SCL=GPIO2,
//! 100 kHz) — port of `main/calib.c`.
//!
//! **HARD RULE: this EEPROM is READ-ONLY.** It holds the per-unit factory calibration, the only
//! irreversible thing on the board. This file may only use `I2c::write_read` (address byte +
//! repeated start + read = a 24Cxx random read, nothing is programmed). CI (`pr-check`) greps this
//! file for the bus's plain write and `transaction` calls. WP is also tied HIGH in hardware (R86).
//!
//! [`load`] takes the peripherals by value and drops them at its end, so nothing else in the
//! firmware can ever reach those pins again.

use dm_core::current::{CALIB_N_VALUES, Calib};
use dm_core::power::calib_valid;
use esp_hal::i2c::master::{Config, I2c};
use esp_hal::peripherals::{GPIO1, GPIO2, I2C0};
use esp_hal::time::Rate;

/// 7-bit address of the first 256-byte block (the 24C08 answers on 0x50..=0x53).
const EE_ADDR: u8 = 0x50;
/// Block size: the chip's address pointer wraps inside it, so a read must never cross one.
const EE_BLOCK: usize = 256;
/// Size of the calibration image: 57 little-endian `f64` from address 0.
const CALIB_BYTES: usize = CALIB_N_VALUES * 8;

/// Why the calibration could not be loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalibError {
    /// The EEPROM did not answer or the bus failed.
    Bus,
    /// The EEPROM answered but its content is not a usable calibration.
    Invalid,
}

/// Random-reads `dst.len()` bytes from `addr`, in pieces that stay inside one 256-byte block.
fn ee_read(
    i2c: &mut I2c<'_, esp_hal::Blocking>,
    mut addr: usize,
    mut dst: &mut [u8],
) -> Result<(), CalibError> {
    while !dst.is_empty() {
        let chunk = (EE_BLOCK - addr % EE_BLOCK).min(dst.len());
        let (head, rest) = dst.split_at_mut(chunk);
        // Like the C (and stock I2C_eeprom): block number in the device address, offset as the word address.
        let [block, word] = u16::try_from(addr)
            .map_err(|_| CalibError::Bus)?
            .to_be_bytes();
        let dev = EE_ADDR + block;
        i2c.write_read(dev, &[word], head)
            .map_err(|_| CalibError::Bus)?;
        addr += chunk;
        dst = rest;
    }
    Ok(())
}

/// Reads and validates the factory calibration; consumes the bus pins for good.
///
/// # Errors
///
/// [`CalibError::Bus`] when the EEPROM is unreadable, [`CalibError::Invalid`] when its content
/// fails [`calib_valid`] (the caller then measures without calibration).
pub fn load(i2c0: I2C0<'_>, sda: GPIO1<'_>, scl: GPIO2<'_>) -> Result<Calib, CalibError> {
    let config = Config::default().with_frequency(Rate::from_khz(100));
    let mut i2c = I2c::new(i2c0, config)
        .map_err(|_| CalibError::Bus)?
        .with_sda(sda)
        .with_scl(scl);

    let mut raw = [0u8; CALIB_BYTES];
    ee_read(&mut i2c, 0, &mut raw)?;
    drop(i2c);

    let mut calib = Calib::ZERO;
    for (v, b) in calib.value.iter_mut().zip(raw.chunks_exact(8)) {
        *v = f64::from_le_bytes(b.try_into().map_err(|_| CalibError::Invalid)?);
    }
    if calib_valid(&calib) {
        Ok(calib)
    } else {
        Err(CalibError::Invalid)
    }
}
