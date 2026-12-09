//! 16-bit frame encoding for 2× 74HC595 (36 LEDs, see `docs/HARDWARE.md` §7) — port of `dm_leds.c`.
//!
//! Frame: bits 15..8 = U2 (shifted first), bits 7..0 = U1.
//! * U1 Q1..Q7 (bits 1..7) = baud groups 0..6 (4800 … 230400)
//! * U2 Q0, Q1 (bits 8, 9) = baud groups 7, 8 (460800, 921600)
//! * U2 Q7 (bit 15) = backlight (14 LEDs through one MOSFET)
//!
//! The other bits are not connected. The mapping matches stock `DisplayContext::updateBaudLED()`.

/// Number of baud-rate LED groups (`DM_BAUD_COUNT`).
pub const BAUD_COUNT: usize = 9;
/// Frame bit of the backlight LEDs (`DM_LEDS_BACKLIGHT`).
pub const BACKLIGHT: u16 = 0x8000;

/// Baud rates the LED groups stand for (`dm_baud_rates`).
pub const BAUD_RATES: [u32; BAUD_COUNT] = [
    4800, 9600, 19200, 38400, 57600, 115_200, 230_400, 460_800, 921_600,
];

/// Port of `dm_baud_index()`: index of `baud` in [`BAUD_RATES`].
#[must_use]
pub fn baud_index(baud: u32) -> Option<usize> {
    BAUD_RATES.iter().position(|&b| b == baud)
}

/// Port of `dm_leds_group_bit()`: frame bit for LED group 0..8 (0 for an invalid index).
#[must_use]
pub fn group_bit(group: i32) -> u16 {
    if !(0..BAUD_COUNT as i32).contains(&group) {
        return 0;
    }
    if group <= 6 {
        1 << (group + 1)
    } else {
        1 << (8 + group - 7)
    }
}

/// Port of `dm_leds_baud_frame()`: stock baudrate indication, one group plus optional backlight.
/// `idx` < 0 (or out of range) lights no group.
#[must_use]
pub fn baud_frame(idx: i32, backlight: bool) -> u16 {
    group_bit(idx) | if backlight { BACKLIGHT } else { 0 }
}

/// Port of `dm_leds_bar_frame()`: lights groups 0..level-1 (level clamped to 0..9).
#[must_use]
pub fn bar_frame(level: i32, backlight: bool) -> u16 {
    let mut f = if backlight { BACKLIGHT } else { 0 };
    let mut g = 0;
    while g < level && g < BAUD_COUNT as i32 {
        f |= group_bit(g);
        g += 1;
    }
    f
}
