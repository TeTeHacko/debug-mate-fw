//! Persistent user settings: validation / defaults and the deferred-save logic — port of
//! `dm_settings.c`. Storage itself lives in the firmware (Rust: a `sequential-storage` record on
//! the `storage` partition); the calibration EEPROM 0x50 is never used for settings. The record
//! is [`Settings::to_bytes`] / [`Settings::from_bytes`]: a format version byte, then the fields.
//!
//! Deferred save: a change is written only after it has been stable for
//! [`SAVE_DELAY_MS`], so spinning the encoder through baud rates or power views does not wear
//! the flash.

use crate::ui::{I2C_ROLES, I2cRole, IoType, PORT_MODES, POWER_VIEWS, PortMode, port_normalize};

/// A change must be stable this long before it is saved (`DM_SETTINGS_SAVE_DELAY_MS`).
pub const SAVE_DELAY_MS: u32 = 2000;
/// Lowest accepted baud rate (`DM_SETTINGS_BAUD_MIN`).
pub const BAUD_MIN: u32 = 300;
/// Highest accepted baud rate (`DM_SETTINGS_BAUD_MAX`).
pub const BAUD_MAX: u32 = 5_000_000;
/// Lowest backlight, % — never fully dark (the display would look dead) (`DM_BACKLIGHT_MIN`).
pub const BACKLIGHT_MIN: u8 = 5;
/// Highest backlight, % (`DM_BACKLIGHT_MAX`).
pub const BACKLIGHT_MAX: u8 = 100;

/// The persisted settings (`dm_settings_t`). The enum-like fields stay raw numbers (what NVS
/// holds, possibly garbage) until [`Settings::sanitize`] has checked them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// UART target: true = Grove (default), false = XIAO.
    pub grove: bool,
    /// Bridge baud rate (preset or set by the host).
    pub baud: u32,
    /// Last Power page view.
    pub power_view: u8,
    /// Display backlight, % ([`BACKLIGHT_MIN`]..=[`BACKLIGHT_MAX`]).
    pub backlight: u8,
    /// `PortMode` index — only its passive form is kept (see [`Settings::sanitize`]).
    pub port_mode: u8,
    /// `I2cRole` index: master / sniff; an emulated device comes back as sniff.
    pub i2c_role: u8,
    /// XIAO port, I²C / IO: the internal pull-ups on D6 / D7.
    pub pullups: bool,
    /// The display's calibrated corner radius, px (C: NVS key `corner_r`).
    pub corner_r: u8,
}

impl Default for Settings {
    /// Port of `dm_settings_defaults()`: Grove (a target XIAO often uses D6/D7 for I²C), 9600 Bd
    /// (stock), view 0, backlight 100 %.
    fn default() -> Self {
        Self {
            grove: true,
            baud: 9600,
            power_view: 0,
            backlight: BACKLIGHT_MAX,
            port_mode: PortMode::Uart as u8,
            i2c_role: I2cRole::Master as u8,
            pullups: false,
            corner_r: CORNER_R_DEFAULT,
        }
    }
}

/// Format version of the stored record (the first byte of [`Settings::to_bytes`]).
pub const FORMAT_VERSION: u8 = 1;
/// Size of the stored record, bytes.
pub const RECORD_SIZE: usize = 12;
/// A record from before `corner_r` (read with the default radius).
const RECORD_SIZE_V1_SHORT: usize = 11;
/// The display's corner radius without a calibration (`DISP_CORNER_R`).
pub const CORNER_R_DEFAULT: u8 = 80;
/// Largest corner radius the calibration offers (`CORNER_MAX`).
pub const CORNER_R_MAX: u8 = 120;

impl Settings {
    /// The C firmware's settings from its NVS partition (`main/settings.c`: namespace `dm`, `i32`
    /// keys; `corner_r` from `main/ui.c`), a missing key at its default; `None` when none of them
    /// is there (nothing to take over). Not sanitized yet ([`Settings::sanitize`]).
    #[must_use]
    pub fn from_c_nvs(nvs: &[u8]) -> Option<Self> {
        const KEYS: [&str; 8] = [
            "grove", "baud", "pview", "bl", "pmode", "i2crole", "pullup", "corner_r",
        ];
        let get = |k: &str| crate::nvs::get_i32(nvs, "dm", k);
        if KEYS.iter().all(|k| get(k).is_none()) {
            return None;
        }
        let d = Self::default();
        let byte = |k: &str, def: u8| get(k).map_or(def, |v| u8::try_from(v).unwrap_or(u8::MAX));
        Some(Self {
            grove: get("grove").map_or(d.grove, |v| v != 0),
            baud: get("baud").map_or(d.baud, |v| v as u32),
            power_view: byte("pview", d.power_view),
            backlight: byte("bl", d.backlight),
            port_mode: byte("pmode", d.port_mode),
            i2c_role: byte("i2crole", d.i2c_role),
            pullups: get("pullup").map_or(d.pullups, |v| v != 0),
            corner_r: byte("corner_r", d.corner_r),
        })
    }

    /// The stored record: version, grove, baud (u32 LE), power view, backlight, port mode, I²C
    /// role, pull-ups, corner radius.
    #[must_use]
    pub fn to_bytes(&self) -> [u8; RECORD_SIZE] {
        let b = self.baud.to_le_bytes();
        [
            FORMAT_VERSION,
            u8::from(self.grove),
            b[0],
            b[1],
            b[2],
            b[3],
            self.power_view,
            self.backlight,
            self.port_mode,
            self.i2c_role,
            u8::from(self.pullups),
            self.corner_r,
        ]
    }

    /// Reads a record; `None` for a wrong version or a short record (longer = a newer writer's
    /// extra fields, ignored). Values are not range-checked: call [`Settings::sanitize`].
    #[must_use]
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let corner_r = b.get(RECORD_SIZE - 1).copied().unwrap_or(CORNER_R_DEFAULT);
        let b = b.get(..RECORD_SIZE_V1_SHORT)?;
        if b[0] != FORMAT_VERSION {
            return None;
        }
        Some(Self {
            grove: b[1] != 0,
            baud: u32::from_le_bytes([b[2], b[3], b[4], b[5]]),
            power_view: b[6],
            backlight: b[7],
            port_mode: b[8],
            i2c_role: b[9],
            pullups: b[10] != 0,
            corner_r,
        })
    }

    /// Replaces out-of-range fields with defaults and keeps the port mode passive: nothing that
    /// drives a bus by itself comes back after a reset (the I²C device role → sniff; IO is
    /// always restored as "levels", its type is not stored; the port's own rules apply: XIAO has
    /// no I²C master). Returns true if anything was changed. Port of `dm_settings_sanitize()`.
    pub fn sanitize(&mut self) -> bool {
        let d = Self::default();
        let mut fixed = false;
        if !(BAUD_MIN..=BAUD_MAX).contains(&self.baud) {
            self.baud = d.baud;
            fixed = true;
        }
        if usize::from(self.power_view) >= POWER_VIEWS {
            self.power_view = d.power_view;
            fixed = true;
        }
        if !(BACKLIGHT_MIN..=BACKLIGHT_MAX).contains(&self.backlight) {
            self.backlight = d.backlight;
            fixed = true;
        }
        if self.corner_r == 0 || self.corner_r > CORNER_R_MAX {
            self.corner_r = d.corner_r;
            fixed = true;
        }
        if usize::from(self.port_mode) >= PORT_MODES || usize::from(self.i2c_role) >= I2C_ROLES {
            self.port_mode = PortMode::Uart as u8;
            self.i2c_role = I2cRole::Master as u8;
            fixed = true;
        }
        if self.i2c_role == I2cRole::Device as u8
            || (self.i2c_role == I2cRole::Master as u8 && !self.grove)
        {
            self.i2c_role = I2cRole::Sniff as u8; // what drives the XIAO port is never restored at boot
            fixed = true;
        }
        // both indices are in range here
        let mut m = PortMode::from_index(usize::from(self.port_mode)).unwrap_or(PortMode::Uart);
        let mut io = IoType::Levels;
        let mut r = I2cRole::from_index(usize::from(self.i2c_role)).unwrap_or(I2cRole::Master);
        if port_normalize(self.grove, &mut m, &mut io, &mut r) {
            self.port_mode = m as u8;
            self.i2c_role = r as u8;
            fixed = true;
        }
        if self.pullups && (self.grove || self.port_mode == PortMode::Uart as u8) {
            self.pullups = false; // only the XIAO port in I2C / IO has them
            fixed = true;
        }
        fixed
    }
}

/// The deferred-save state (`dm_settings_saver_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Saver {
    /// What is in NVS.
    pub saved: Settings,
    /// Latest observed state.
    pub pending: Settings,
    /// `pending` differs from `saved`.
    pub dirty: bool,
    /// When `pending` last changed.
    pub changed_ms: u32,
}

impl Saver {
    /// Starts from what was loaded. Port of `dm_settings_saver_init()`.
    #[must_use]
    pub fn new(loaded: &Settings) -> Self {
        Self {
            saved: *loaded,
            pending: *loaded,
            dirty: false,
            changed_ms: 0,
        }
    }

    /// Feed the current state periodically. Returns true when `pending` should be written now
    /// (the caller then stores it and calls [`Saver::saved`]). Port of
    /// `dm_settings_saver_update()`.
    pub fn update(&mut self, current: &Settings, now_ms: u32) -> bool {
        if *current != self.pending {
            self.pending = *current;
            self.changed_ms = now_ms;
            self.dirty = *current != self.saved;
            return false;
        }
        self.dirty && now_ms.wrapping_sub(self.changed_ms) >= SAVE_DELAY_MS
    }

    /// `pending` was written. Port of `dm_settings_saver_saved()`.
    pub fn saved(&mut self) {
        self.saved = self.pending;
        self.dirty = false;
    }
}

/// Backlight PWM duty for `percent` with perceptual (≈ gamma 2) scaling, clamped to
/// [`BACKLIGHT_MIN`]..=[`BACKLIGHT_MAX`]; never 0 so the minimum stays visible. Port of
/// `dm_backlight_duty()`.
#[must_use]
pub fn backlight_duty(percent: u32, max_duty: u32) -> u32 {
    let p = u64::from(percent.clamp(u32::from(BACKLIGHT_MIN), u32::from(BACKLIGHT_MAX)));
    let d = (u64::from(max_duty) * p * p + 5000) / 10000;
    if d == 0 { 1 } else { d as u32 }
}
