//! INA228 power monitor at 0x43 on I2C1 (SDA=GPIO4, SCL=GPIO3, 1 MHz) — port of `main/ina228.c`.
//!
//! The C bypasses the ESP-IDF I²C driver in its hot path (it drives I2C1's command list and polls:
//! ~71 µs per 3-byte read against ~182 µs through the driver). The Rust sampler drives the same
//! command list from I2C1's interrupt (`ina_irq`); this driver sets the bus up.

use dm_core::current::Range;
use dm_core::ina228::{current_lsb, shunt_cal};
use embassy_time::{Duration, block_for};
use esp_hal::i2c::master::{Config, ConfigError, Error as BusError, I2c};
use esp_hal::peripherals::{GPIO3, GPIO4, I2C1};
use esp_hal::time::Rate;
use esp_hal::{Blocking, DriverMode};

/// 7-bit I²C address.
pub(crate) const ADDR: u8 = 0x43;
/// `CONFIG` register (reset bit 15).
const REG_CONFIG: u8 = 0x00;
/// `ADC_CONFIG` register.
const REG_ADC_CONFIG: u8 = 0x01;
/// VSHUNT register (24 bit).
pub const REG_VSHUNT: u8 = 0x04;
/// VBUS register (24 bit).
pub const REG_VBUS: u8 = 0x05;
/// `DIAG_ALRT` register.
pub const REG_DIAG_ALRT: u8 = 0x0B;
/// `MANUFACTURER_ID` register (reads `0x5449`, "TI").
const REG_MFG_UID: u8 = 0x3E;
/// `DEVICE_ID` register (device in bits 15:4, revision in 3:0).
const REG_DVC_UID: u8 = 0x3F;
/// `DIAG_ALRT` bit 14: ALERT pin on conversion ready.
const DIAG_ALRT_CNVR: u16 = 1 << 14;
/// `ADC_CONFIG` for the fast sampler (continuous VSHUNT only, shortest conversion).
pub const ADC_CONFIG_FAST: u16 = 0xB080;

/// Stock shunts by range (`DisplayContext::updateShuntOfINA()`): (ohm, max current in A).
fn shunt_of(range: Range) -> (f32, f32) {
    match range {
        Range::Mid => (1.023_875, 0.1394),
        Range::High => (0.107_548_2, 1.5),
        // (0,1) is undefined in stock; its compensation clamps to 0 anyway.
        Range::Low | Range::Invalid => (9.936_29, 0.0070),
    }
}

/// The `SHUNT_CAL` value and the current LSB of a range.
#[must_use]
pub fn range_cal(range: Range) -> (u16, f32) {
    let (ohm, max_a) = shunt_of(range);
    (shunt_cal(ohm, max_a, false), current_lsb(max_a))
}

/// Why an INA228 operation failed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Error {
    /// The I²C peripheral could not be configured.
    Config(ConfigError),
    /// The bus transfer failed (no ACK, timeout, …).
    Bus(BusError),
    /// Something answers at 0x43 but it is not an INA228.
    NotFound {
        /// `MANUFACTURER_ID` read back.
        mfg: u16,
        /// `DEVICE_ID` read back.
        dev: u16,
    },
    /// A raw read asked for 0 or more than 3 bytes.
    InvalidLength,
}

impl From<BusError> for Error {
    fn from(e: BusError) -> Self {
        Self::Bus(e)
    }
}

/// The INA228 on its own I2C1 bus: set-up and the rare transfers, blocking. The sampler's
/// per-sample reads run in I2C1's interrupt instead (`ina_irq`), on the bus set up here.
pub struct Ina228<'d, Dm: DriverMode = Blocking> {
    i2c: I2c<'d, Dm>,
}

impl<'d> Ina228<'d, Blocking> {
    /// Sets up I2C1 at 1 MHz. Does not touch the chip: call [`Self::init`] next.
    ///
    /// # Errors
    ///
    /// [`Error::Config`] when the peripheral rejects the configuration.
    pub fn new(i2c1: I2C1<'d>, sda: GPIO4<'d>, scl: GPIO3<'d>) -> Result<Self, Error> {
        let config = Config::default().with_frequency(Rate::from_mhz(1));
        let i2c = I2c::new(i2c1, config)
            .map_err(Error::Config)?
            .with_sda(sda)
            .with_scl(scl);
        Ok(Self { i2c })
    }
}

impl<Dm: DriverMode> Ina228<'_, Dm> {
    /// Identifies the chip, resets it and programs `DIAG_ALRT` and `ADC_CONFIG`; returns the
    /// silicon revision. Can be called again on the same struct to recover after bus errors.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] on a failed transfer, [`Error::NotFound`] when the IDs do not match.
    pub fn init(&mut self, adc_config: u16, cnvr_alert: bool) -> Result<u8, Error> {
        let mfg = self.read16(REG_MFG_UID)?;
        let dev = self.read16(REG_DVC_UID)?;
        if mfg != 0x5449 || dev >> 4 != 0x228 {
            return Err(Error::NotFound { mfg, dev });
        }
        self.write16(REG_CONFIG, 0x8000)?;
        block_for(Duration::from_millis(2));
        self.write16(REG_DIAG_ALRT, if cnvr_alert { DIAG_ALRT_CNVR } else { 0 })?;
        self.write16(REG_ADC_CONFIG, adc_config)?;
        Ok((dev & 0xF) as u8)
    }

    /// Writes a 16-bit register (big-endian on the wire).
    fn write16(&mut self, reg: u8, v: u16) -> Result<(), Error> {
        let [hi, lo] = v.to_be_bytes();
        self.i2c.write(ADDR, &[reg, hi, lo])?;
        Ok(())
    }

    /// Reads a 16-bit register.
    ///
    /// # Errors
    ///
    /// [`Error::Bus`] on a failed transfer.
    pub fn read16(&mut self, reg: u8) -> Result<u16, Error> {
        let mut b = [0u8; 2];
        self.i2c.write_read(ADDR, &[reg], &mut b)?;
        Ok(u16::from_be_bytes(b))
    }

    /// Reads 1..=3 raw bytes of a register (the remote `ina read` request).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidLength`] for other lengths, [`Error::Bus`] on a failed transfer.
    pub fn read_raw(&mut self, reg: u8, buf: &mut [u8]) -> Result<(), Error> {
        if buf.is_empty() || buf.len() > 3 {
            return Err(Error::InvalidLength);
        }
        self.i2c.write_read(ADDR, &[reg], buf)?;
        Ok(())
    }
}
