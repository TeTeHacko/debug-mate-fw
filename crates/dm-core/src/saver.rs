//! The screen saver: after some idle minutes the backlight dims, the first local input only
//! wakes it. Pure logic; the firmware applies the dimmed state to the backlight and feeds the
//! clock and the input events.
//!
//! What restarts the idle timer: a **local** input (wheel, click, long press) and a remote
//! wake (`PREFS` wIndex 1). Other remote requests (polling, screenshots, `dmctl press`) do not —
//! a Web UI refreshing the state would keep the Mate lit forever. DARK (`crate::dark`) is
//! independent: its backlight-off wins over whatever the saver says.
//!
//! Also here: the `PREFS` request's argument parsing ([`prefs`]).

/// The idle times the setting accepts, minutes (0 = never).
pub const MINUTES: [u8; 5] = [0, 1, 5, 10, 30];
/// The default idle time, minutes.
pub const DEFAULT_MINUTES: u8 = 10;
/// A `PREFS` value byte meaning "keep what is set".
pub const KEEP: u8 = 0xFF;
/// `PREFS` wValue that only queries.
pub const QUERY: u16 = 0xFFFF;

/// `minutes` is one of [`MINUTES`].
#[must_use]
pub const fn valid(minutes: u8) -> bool {
    let mut i = 0;
    while i < MINUTES.len() {
        if MINUTES[i] == minutes {
            return true;
        }
        i += 1;
    }
    false
}

/// The next / previous allowed idle time (the wheel in the settings page): `up` = longer; stays
/// at the ends. A value that is not allowed counts as the default.
#[must_use]
pub fn step(minutes: u8, up: bool) -> u8 {
    let at = |m: u8| MINUTES.iter().position(|&x| x == m);
    let i = at(minutes).or_else(|| at(DEFAULT_MINUTES)).unwrap_or(0);
    let j = if up {
        (i + 1).min(MINUTES.len() - 1)
    } else {
        i.saturating_sub(1)
    };
    MINUTES[j]
}

/// The `PREFS` request's wIndex bits 12..14 applied to the current boot screen (0 menu, 1 power,
/// 2 port, 3 last): 0 keeps it, 1..4 choose menu / power / port / last, 5..7 are ignored (kept).
#[must_use]
pub fn prefs_boot(w_index: u16, boot: u8) -> u8 {
    match (w_index >> 12) & 7 {
        v @ 1..=4 => v as u8 - 1,
        _ => boot,
    }
}

/// The `PREFS` request's wValue applied to the current settings: low byte = idle minutes, high
/// byte = back LEDs (0 / 1); [`KEEP`] or anything invalid keeps the current value, so
/// [`QUERY`] (0xFFFF) changes nothing. Returns the settings now wanted.
#[must_use]
pub fn prefs(w_value: u16, saver_min: u8, back_leds: bool) -> (u8, bool) {
    let [lo, hi] = w_value.to_le_bytes();
    let saver = if valid(lo) { lo } else { saver_min };
    let back = match hi {
        0 => false,
        1 => true,
        _ => back_leds,
    };
    (saver, back)
}

/// The `PREFS` request's wIndex bits 1..2 applied to the current physical wheel inversion:
/// 0 keeps it, 1 = normal, 2 = inverted; 3 is invalid and keeps it too. Applied only to the
/// physical detents in the encoder path; remote `INPUT` events stay literal.
#[must_use]
pub fn prefs_wheel_invert(w_index: u16, wheel_invert: bool) -> bool {
    match (w_index >> 1) & 3 {
        1 => false,
        2 => true,
        _ => wheel_invert,
    }
}

/// The `PREFS` request's wIndex bits 4..5 applied to the current UART timestamps option:
/// 0 keeps it, 1 = off, 2 = on; 3 is invalid and keeps it too. Runtime only, not saved.
#[must_use]
pub fn prefs_uart_ts(w_index: u16, uart_ts: bool) -> bool {
    match (w_index >> 4) & 3 {
        1 => false,
        2 => true,
        _ => uart_ts,
    }
}

/// The `PREFS` request's wIndex bits 6..7 applied to the current display fit option:
/// 0 keeps it, 1 = fill, 2 = inside the rounded corners; 3 is invalid and keeps it too.
/// Runtime only, not saved.
#[must_use]
pub fn prefs_disp_inside(w_index: u16, disp_inside: bool) -> bool {
    match (w_index >> 6) & 3 {
        1 => false,
        2 => true,
        _ => disp_inside,
    }
}

/// The `PREFS` request's wIndex bits 8..9 applied to the current rotation: 0 keeps it, 1 = 0°,
/// 2 = 180°; anything else keeps it too. Returns the rotation now wanted (0 / 1). Bit 0 of wIndex
/// (wake) is read by the caller.
#[must_use]
pub fn prefs_rotation(w_index: u16, rotation: u8) -> u8 {
    match (w_index >> 8) & 3 {
        1 => 0,
        2 => 1,
        _ => rotation,
    }
}

/// The idle timer and the dimmed flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenSaver {
    minutes: u8,
    last_ms: u64,
    dimmed: bool,
}

impl ScreenSaver {
    /// A saver of `minutes` (an invalid value = the default), idle since `now_ms`.
    #[must_use]
    pub const fn new(minutes: u8, now_ms: u64) -> Self {
        Self {
            minutes: if valid(minutes) {
                minutes
            } else {
                DEFAULT_MINUTES
            },
            last_ms: now_ms,
            dimmed: false,
        }
    }

    /// The idle minutes in effect (0 = never).
    #[must_use]
    pub const fn minutes(&self) -> u8 {
        self.minutes
    }

    /// The screen is dimmed now.
    #[must_use]
    pub const fn dimmed(&self) -> bool {
        self.dimmed
    }

    /// Restarts the idle timer and undims (a remote wake, or any change that should look awake).
    pub fn wake(&mut self, now_ms: u64) {
        self.last_ms = now_ms;
        self.dimmed = false;
    }

    /// A local input event. Returns true when it only woke a dimmed screen and must not act.
    pub fn local_input(&mut self, now_ms: u64) -> bool {
        let swallow = self.dimmed;
        self.wake(now_ms);
        swallow
    }

    /// Changes the idle time (an invalid one is ignored); a change restarts the timer and wakes.
    pub fn set_minutes(&mut self, minutes: u8, now_ms: u64) {
        if valid(minutes) && minutes != self.minutes {
            self.minutes = minutes;
            self.wake(now_ms);
        }
    }

    /// Feed the clock periodically; returns whether the screen is dimmed.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        if !self.dimmed
            && self.minutes != 0
            && now_ms.wrapping_sub(self.last_ms) >= u64::from(self.minutes) * 60_000
        {
            self.dimmed = true;
        }
        self.dimmed
    }
}
