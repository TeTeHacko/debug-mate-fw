//! `EMU` OUT data and the rest of the remote protocol that needs the firmware's own types; the
//! wire protocol itself (request numbers, status layouts, control requests) is `dm_proto::remote`.

pub use dm_proto::remote::*;

/// `EMU` OUT data (22 bytes, `"<BBI4f"`): the emulated device's kind, its address (0 = keep /
/// the default), the DS3231's time (Unix s, 0 = keep) and its values (NaN = keep).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmuRequest {
    /// [`crate::i2cemu::EmuKind`] as its index.
    pub kind: crate::i2cemu::EmuKind,
    /// I²C address, 0 = keep / the kind's default.
    pub addr: u8,
    /// DS3231 time, 0 = keep.
    pub unix_s: u32,
    /// The values in the kind's order.
    pub values: [f32; crate::i2cemu::EMU_VALUES],
}

/// Size of the `EMU` data.
pub const EMU_SIZE: usize = 22;

/// Parses `EMU` data (C `remote.c`'s `DM_REQ_EMU`); `None` for a wrong length or kind.
#[must_use]
pub fn emu(data: &[u8]) -> Option<EmuRequest> {
    if data.len() != EMU_SIZE || usize::from(data[0]) >= crate::i2cemu::EMU_KINDS {
        return None;
    }
    let mut values = [0f32; crate::i2cemu::EMU_VALUES];
    for (i, v) in values.iter_mut().enumerate() {
        let o = 6 + 4 * i;
        *v = f32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);
    }
    Some(EmuRequest {
        kind: crate::i2cemu::EmuKind::from_raw(i32::from(data[0])),
        addr: data[1],
        unix_s: u32::from_le_bytes([data[2], data[3], data[4], data[5]]),
        values,
    })
}
