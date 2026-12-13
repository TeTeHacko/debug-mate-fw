//! The health check of a freshly updated firmware: the new image is confirmed (the rollback
//! cancelled) only once it has shown that it works, and restarted into the previous image when
//! it has not within [`DEADLINE_MS`].
//!
//! Three things count: the display got its first complete frame ([`UI`]), the power sampler's loop
//! ran [`SAMPLER_LOOPS`] times ([`SAMPLER`]) and a USB host configured the device ([`USB`]). What
//! the hardware around the Mate does is deliberately not part of it — a missing or faulty INA228,
//! no calibration, no target: the previous image cannot fix those, and a rollback would only
//! ping-pong between the two. Only an image that is pending verification is checked; a valid one
//! never acts.

/// The display's first complete frame was flushed.
pub const UI: u8 = 1;
/// The power sampler's loop ran [`SAMPLER_LOOPS`] times (with or without a working INA228).
pub const SAMPLER: u8 = 2;
/// A USB host configured the device.
pub const USB: u8 = 4;
/// All the flags.
pub const ALL: u8 = UI | SAMPLER | USB;
/// Iterations of the sampler's loop that set [`SAMPLER`].
pub const SAMPLER_LOOPS: u32 = 100;
/// The time after boot in which all flags must be set.
pub const DEADLINE_MS: u32 = 60_000;

/// What the caller has to do now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing (yet, or not pending, or already decided).
    Wait,
    /// All flags in time: confirm the image (once).
    Confirm,
    /// The deadline passed: restart into the previous image (once). The flags still missing.
    Restart(Missing),
}

/// The flags that were not set, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Missing(pub u8);

impl core::fmt::Display for Missing {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let mut first = true;
        for (bit, name) in [(UI, "UI"), (SAMPLER, "SAMPLER"), (USB, "USB")] {
            if self.0 & bit != 0 {
                write!(f, "{}{name}", if first { "" } else { " " })?;
                first = false;
            }
        }
        Ok(())
    }
}

/// The flags and the deadline of one boot.
#[derive(Clone, Copy, Debug)]
pub struct Health {
    pending: bool,
    flags: u8,
    boot_ms: u32,
    decided: bool,
    confirmed: bool,
}

impl Health {
    /// `pending`: the running image awaits confirmation; `boot_ms`: the clock at boot.
    #[must_use]
    pub const fn new(pending: bool, boot_ms: u32) -> Self {
        Self {
            pending,
            flags: 0,
            boot_ms,
            decided: false,
            confirmed: false,
        }
    }

    /// The running image's state became known (read from `otadata` after boot); the flags set
    /// meanwhile stay.
    pub fn set_pending(&mut self, pending: bool) {
        self.pending = pending;
    }

    /// Sets a flag (setting one twice is harmless).
    pub fn set(&mut self, flag: u8) {
        self.flags |= flag & ALL;
    }

    /// The image is pending and was not confirmed (what the host reads as "unconfirmed") — also
    /// after a [`Verdict::Restart`]: until the restart it is still the unconfirmed new image.
    #[must_use]
    pub fn unconfirmed(&self) -> bool {
        self.pending && !self.confirmed
    }

    /// The decision at `now_ms`: [`Verdict::Confirm`] or [`Verdict::Restart`] once, then
    /// [`Verdict::Wait`] for good. A clock that wrapped is handled (a difference).
    pub fn poll(&mut self, now_ms: u32) -> Verdict {
        if !self.pending || self.decided {
            return Verdict::Wait;
        }
        if self.flags == ALL {
            self.decided = true;
            self.confirmed = true;
            return Verdict::Confirm;
        }
        if now_ms.wrapping_sub(self.boot_ms) >= DEADLINE_MS {
            self.decided = true;
            return Verdict::Restart(Missing(ALL & !self.flags));
        }
        Verdict::Wait
    }
}
