//! "Dark mode" flags: the LEDs and / or the display backlight switched off from the PC
//! (`DM_REQ_DARK`), so a camera pointed at the board sees only the target or the screen.
//!
//! Not persisted (a restart starts lit). Any local input clears both flags, so a person at the
//! bench never finds a dark Mate they cannot explain; the remote `INPUT` request does not count.
//! Setting a backlight % clears the backlight flag. This type only holds the flags; the LED
//! output and the backlight PWM are applied by the firmware.

/// `wValue` that only queries.
pub const QUERY: u16 = 0xFFFF;
/// Bit 0: all 16 shift-register outputs write 0.
pub const LEDS_OFF: u8 = 1;
/// Bit 1: backlight PWM duty 0 (the display keeps running).
pub const BACKLIGHT_OFF: u8 = 2;

/// The two flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dark(u8);

impl Dark {
    /// Everything lit.
    #[must_use]
    pub const fn new() -> Self {
        Self(0)
    }

    /// The `DARK` request: [`QUERY`] changes nothing, otherwise both flags are set from the
    /// bits of `w_value` (0 = all back on). Returns the flags now in effect (the reply byte).
    pub fn request(&mut self, w_value: u16) -> u8 {
        if w_value != QUERY {
            self.0 = (w_value as u8) & (LEDS_OFF | BACKLIGHT_OFF);
        }
        self.0
    }

    /// A local input event (wheel, click, long press): everything back on.
    pub fn local_input(&mut self) {
        self.0 = 0;
    }

    /// A backlight % was set: the backlight comes back, the LED flag stays.
    pub fn backlight_set(&mut self) {
        self.0 &= !BACKLIGHT_OFF;
    }

    /// The flags as the reply byte.
    #[must_use]
    pub const fn flags(self) -> u8 {
        self.0
    }

    /// LEDs are to be dark.
    #[must_use]
    pub const fn leds_off(self) -> bool {
        self.0 & LEDS_OFF != 0
    }

    /// The backlight is to be dark.
    #[must_use]
    pub const fn backlight_off(self) -> bool {
        self.0 & BACKLIGHT_OFF != 0
    }
}
