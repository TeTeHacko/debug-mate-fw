//! Bit-banged I²C master — port of `dm_swi2c.c` (pure logic over pin callbacks, tested against a
//! simulated device).
//!
//! Used on the Grove port: the ESP32-S3's two I²C controllers belong to the calibration EEPROM and
//! the INA228, and bit-banging lets the tester see which line is stuck.
//!
//! Pins are open drain: `set(true)` releases the line (the pull-ups raise it), `set(false)` drives
//! 0. The slave may stretch the clock (SCL held low) up to [`STRETCH_MAX`] half periods.

/// Half periods (~10 ms at 100 kHz) SCL may be held low by a slave before [`I2cStatus::Stretch`].
pub const STRETCH_MAX: u32 = 2000;

/// The pin callbacks of `dm_swi2c_t`. `&mut self` everywhere: reading a pin may advance a
/// simulation or a timer.
pub trait Pins {
    /// Drive (`false`) or release (`true`) SCL.
    fn set_scl(&mut self, high: bool);
    /// Drive (`false`) or release (`true`) SDA.
    fn set_sda(&mut self, high: bool);
    /// Level of SCL as seen on the pin.
    fn get_scl(&mut self) -> bool;
    /// Level of SDA as seen on the pin.
    fn get_sda(&mut self) -> bool;
    /// Wait half a clock period.
    fn half(&mut self);
}

/// Result of a transfer (`dm_i2c_status_t`; the discriminants equal the C values).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum I2cStatus {
    /// `DM_I2C_OK`.
    Ok = 0,
    /// `DM_I2C_NACK_ADDR`: nobody answered the address.
    NackAddr = 1,
    /// `DM_I2C_NACK_DATA`: a written byte was not acknowledged.
    NackData = 2,
    /// `DM_I2C_BUS_STUCK`: SDA or SCL low while idle, also after the recovery clocks.
    BusStuck = 3,
    /// `DM_I2C_STRETCH`: SCL held low longer than [`STRETCH_MAX`].
    Stretch = 4,
}

impl I2cStatus {
    /// Port of `dm_i2c_status_name[]`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::NackAddr => "no ACK",
            Self::NackData => "data NACK",
            Self::BusStuck => "bus stuck",
            Self::Stretch => "clock stretch timeout",
        }
    }
}

/// What [`recover`] found and its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recovery {
    /// [`I2cStatus::Ok`] or [`I2cStatus::BusStuck`].
    pub status: I2cStatus,
    /// SDA was held low before the recovery.
    pub sda_low: bool,
    /// SCL was held low before the recovery.
    pub scl_low: bool,
}

/// Release SCL and wait until it is really high (clock stretching).
fn scl_up<P: Pins>(b: &mut P) -> bool {
    b.set_scl(true);
    for _ in 0..STRETCH_MAX {
        if b.get_scl() {
            return true;
        }
        b.half();
    }
    false
}

fn start<P: Pins>(b: &mut P) -> bool {
    // From idle or after a byte (repeated START): SDA high, SCL high, then SDA falls.
    b.set_sda(true);
    b.half();
    if !scl_up(b) {
        return false;
    }
    b.half();
    b.set_sda(false);
    b.half();
    b.set_scl(false);
    b.half();
    true
}

fn stop<P: Pins>(b: &mut P) {
    b.set_sda(false);
    b.half();
    scl_up(b);
    b.half();
    b.set_sda(true);
    b.half();
}

/// One bit out (SCL low on entry and exit); `false` = clock stretch timeout.
fn bit_out<P: Pins>(b: &mut P, v: bool) -> bool {
    b.set_sda(v);
    b.half();
    if !scl_up(b) {
        return false;
    }
    b.half();
    b.set_scl(false);
    true
}

fn bit_in<P: Pins>(b: &mut P) -> Option<bool> {
    b.set_sda(true);
    b.half();
    if !scl_up(b) {
        return None;
    }
    let v = b.get_sda();
    b.half();
    b.set_scl(false);
    Some(v)
}

/// A byte out; `Some(ack)` = the slave pulled SDA low in the 9th clock; `None` = stretch timeout.
fn byte_out<P: Pins>(b: &mut P, v: u8) -> Option<bool> {
    for i in (0..8).rev() {
        if !bit_out(b, (v >> i) & 1 != 0) {
            return None;
        }
    }
    bit_in(b).map(|nack| !nack)
}

fn byte_in<P: Pins>(b: &mut P, ack: bool) -> Option<u8> {
    let mut x = 0u8;
    for _ in 0..8 {
        x = x << 1 | u8::from(bit_in(b)?);
    }
    bit_out(b, !ack).then_some(x)
}

/// Idle check; if SDA is held low, up to 9 clocks + STOP to free it (a slave stuck mid-byte).
/// Port of `dm_swi2c_recover()`; the returned [`Recovery`] carries what was found before.
pub fn recover<P: Pins>(b: &mut P) -> Recovery {
    b.set_scl(true);
    b.set_sda(true);
    b.half();
    let sda_low = !b.get_sda();
    let scl_low = !b.get_scl();
    let mut r = Recovery {
        status: I2cStatus::BusStuck,
        sda_low,
        scl_low,
    };
    if scl_low {
        return r; // nothing a master can do about a held clock
    }
    if sda_low {
        let mut i = 0;
        while i < 9 && !b.get_sda() {
            b.set_scl(false);
            b.half();
            b.set_scl(true);
            b.half();
            i += 1;
        }
        stop(b);
    }
    if b.get_sda() && b.get_scl() {
        r.status = I2cStatus::Ok;
    }
    r
}

/// START, address + write of `w`, then (repeated START) read into `r`, STOP. Empty `w` and `r`
/// is an address probe (write direction); `r` non-empty with `w` empty reads directly.
/// Port of `dm_swi2c_xfer()`.
pub fn xfer<P: Pins>(b: &mut P, addr: u8, w: &[u8], r: &mut [u8]) -> I2cStatus {
    if !b.get_scl() || !b.get_sda() {
        return I2cStatus::BusStuck;
    }
    let st = xfer_inner(b, addr, w, r);
    stop(b);
    st
}

#[allow(clippy::many_single_char_names)] // b = bus, w / r = write / read data, as in C
fn xfer_inner<P: Pins>(b: &mut P, addr: u8, w: &[u8], r: &mut [u8]) -> I2cStatus {
    if !w.is_empty() || r.is_empty() {
        if !start(b) {
            return I2cStatus::Stretch;
        }
        match byte_out(b, addr << 1) {
            None => return I2cStatus::Stretch,
            Some(false) => return I2cStatus::NackAddr,
            Some(true) => {}
        }
        for &v in w {
            match byte_out(b, v) {
                None => return I2cStatus::Stretch,
                Some(false) => return I2cStatus::NackData,
                Some(true) => {}
            }
        }
    }
    if !r.is_empty() {
        if !start(b) {
            return I2cStatus::Stretch;
        }
        match byte_out(b, addr << 1 | 1) {
            None => return I2cStatus::Stretch,
            Some(false) => return I2cStatus::NackAddr,
            Some(true) => {}
        }
        let n = r.len();
        for (i, slot) in r.iter_mut().enumerate() {
            match byte_in(b, i + 1 < n) {
                Some(v) => *slot = v,
                None => return I2cStatus::Stretch,
            }
        }
    }
    I2cStatus::Ok
}
