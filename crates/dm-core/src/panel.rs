//! The ST7789 panel's orientation: MADCTL and the visible window's offset in the controller's RAM
//! for the display's two rotations (0° and 180°). Pure arithmetic; the driver in dm-fw only sends
//! what this says.
//!
//! The panel RAM is 240 x 320; the 2.01" glass shows 296 x 240 of it in landscape (MV = row /
//! column exchange), starting [`X_GAP`] columns in. Rotating by 180° flips both address orders
//! (MX and MY): the visible window then starts where the unused columns at the other end were
//! ([`gap`]), so it stays exactly on the glass.

/// Visible width (landscape), pixels.
pub const WIDTH: u16 = 296;
/// Visible height (landscape), pixels.
pub const HEIGHT: u16 = 240;
/// RAM size along the visible width (the controller's long side), pixels.
pub const RAM_LONG: u16 = 320;
/// RAM size along the visible height, pixels.
pub const RAM_SHORT: u16 = 240;
/// Column offset of the visible area in the RAM at rotation 0 (`LCD_X_GAP`).
pub const X_GAP: u16 = 12;
/// Row offset at rotation 0 (`LCD_Y_GAP`).
pub const Y_GAP: u16 = 0;

const MY: u8 = 0x80;
const MX: u8 = 0x40;
const MV: u8 = 0x20;
const BGR: u8 = 0x08;

/// MADCTL for `rotation` (0 = normal, anything else = 180°): MX | MV | BGR, and for 180° both
/// address orders flipped (MX → MY).
#[must_use]
pub fn madctl(rotation: u8) -> u8 {
    let base = MV | BGR;
    if rotation == 0 { base | MX } else { base | MY }
}

/// The offset of the visible area in the RAM, `(x, y)`, for `rotation`: the free space on the
/// side the window starts from, which the rotation moves to the other end.
#[must_use]
pub fn gap(rotation: u8) -> (u16, u16) {
    if rotation == 0 {
        (X_GAP, Y_GAP)
    } else {
        (
            RAM_LONG - WIDTH - X_GAP,
            RAM_SHORT.saturating_sub(HEIGHT) - Y_GAP,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn madctl_values() {
        assert_eq!(madctl(0), 0x68, "MX | MV | BGR");
        assert_eq!(madctl(1), 0xA8, "MY | MV | BGR");
    }

    // The visible window must cover the same glass pixels either way: the RAM column a visible
    // pixel `x` lands on is `gap + x` (0°) or `RAM_LONG - 1 - (gap + x)` after the flip (the
    // address order is reversed), so with the moved gap both give the same set of columns.
    #[test]
    fn the_window_stays_on_the_glass() {
        let (gx0, gy0) = gap(0);
        let (gx1, gy1) = gap(1);
        assert_eq!((gx0, gy0), (12, 0));
        assert_eq!(gx1 + WIDTH + gx0, RAM_LONG, "the free columns swap sides");
        assert_eq!(gy1 + HEIGHT + gy0, RAM_SHORT, "and the rows");
        // the first and last visible column in RAM, as the flipped scan reaches them
        let cols = |r: u8| {
            let (g, _) = gap(r);
            (g, g + WIDTH - 1)
        };
        let (a0, b0) = cols(0);
        let (a1, b1) = cols(1);
        // mirrored around the RAM's middle: the same physical columns
        assert_eq!((a0, b0), (RAM_LONG - 1 - b1, RAM_LONG - 1 - a1));
    }
}
