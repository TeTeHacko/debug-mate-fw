//! 16-bit frame encoding for 2× 74HC595 (36 LEDs, see `docs/HARDWARE.md` §7) — port of `dm_leds.c`.
//!
//! Frame: bits 15..8 = U2 (shifted first), bits 7..0 = U1.
//! * U1 Q1..Q7 (bits 1..7) = baud groups 0..6 (4800 … 230400)
//! * U2 Q0, Q1 (bits 8, 9) = baud groups 7, 8 (460800, 921600)
//! * U2 Q7 (bit 15) = backlight (14 LEDs through one MOSFET)
//!
//! The other bits are not connected. The mapping matches stock `DisplayContext::updateBaudLED()`.
//! The rates above 921600 (the display protocol, fast consoles) have no LED of their own
//! and light the last group ("921600 and up").

/// Number of baud-rate LED groups (`DM_BAUD_GROUPS`).
pub const BAUD_GROUPS: usize = 9;
/// Number of rates the BAUD page offers (`DM_BAUD_COUNT`), up to the UART's 5 Mbaud.
pub const BAUD_COUNT: usize = 15;
/// Frame bit of the backlight LEDs (`DM_LEDS_BACKLIGHT`).
pub const BACKLIGHT: u16 = 0x8000;

/// Baud rates of the BAUD page (`dm_baud_rates`): the first [`BAUD_GROUPS`] have an LED group each.
pub const BAUD_RATES: [u32; BAUD_COUNT] = [
    4800, 9600, 19200, 38400, 57600, 115_200, 230_400, 460_800, 921_600, 1_000_000, 1_500_000,
    2_000_000, 3_000_000, 4_000_000, 5_000_000,
];

/// Port of `dm_baud_index()`: index of `baud` in [`BAUD_RATES`].
#[must_use]
pub fn baud_index(baud: u32) -> Option<usize> {
    BAUD_RATES.iter().position(|&b| b == baud)
}

/// Port of `dm_leds_group_bit()`: frame bit for LED group 0..8 (0 for an invalid index).
#[must_use]
pub fn group_bit(group: i32) -> u16 {
    if !(0..BAUD_GROUPS as i32).contains(&group) {
        return 0;
    }
    if group <= 6 {
        1 << (group + 1)
    } else {
        1 << (8 + group - 7)
    }
}

/// Port of `dm_leds_baud_frame()`: stock baudrate indication, one group plus optional backlight.
/// `idx` < 0 (or out of range) lights no group; a rate above 921600 lights the last one.
#[must_use]
pub fn baud_frame(idx: i32, backlight: bool) -> u16 {
    let group = if idx >= BAUD_COUNT as i32 {
        -1
    } else {
        idx.min(BAUD_GROUPS as i32 - 1)
    };
    group_bit(group) | if backlight { BACKLIGHT } else { 0 }
}

/// Port of `dm_leds_bar_frame()`: lights groups 0..level-1 (level clamped to 0..9).
#[must_use]
pub fn bar_frame(level: i32, backlight: bool) -> u16 {
    let mut f = if backlight { BACKLIGHT } else { 0 };
    let mut g = 0;
    while g < level && g < BAUD_GROUPS as i32 {
        f |= group_bit(g);
        g += 1;
    }
    f
}
