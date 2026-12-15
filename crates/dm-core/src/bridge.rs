//! Pure UART bridge logic and switching to the bootloader — port of `dm_bridge.c`.
//!
//! * [`Monitor`]: ring buffer of the last bytes from the target for display output
//!   (non-printable characters → `.`, CR dropped, LF kept).
//! * [`Touch`]: the "1200 bps touch" like Arduino (falling edge of DTR at 1200 Bd → ROM download).
//! * [`HostBaud`]: which line coding of the host reaches the UART.
//! * [`Activity`]: the RX/TX traffic indicator.

/// Size of the monitor ring buffer (`DM_MONITOR_SIZE`).
pub const MONITOR_SIZE: usize = 1024;
/// Baud rate that arms the bootloader touch (`DM_TOUCH_BAUD`).
pub const TOUCH_BAUD: u32 = 1200;
/// How long the traffic indicator stays lit after the last change (`DM_ACTIVITY_HOLD_MS`).
pub const ACTIVITY_HOLD_MS: u32 = 300;

/// Ring buffer of the last bytes from the target (port of `dm_monitor_t`).
#[derive(Clone, Debug)]
pub struct Monitor {
    buf: [u8; MONITOR_SIZE],
    head: usize,
    len: usize,
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Monitor {
    /// Empty monitor (`dm_monitor_init()`).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: [0; MONITOR_SIZE],
            head: 0,
            len: 0,
        }
    }

    /// Port of `dm_monitor_append()`: CR is dropped, other non-printables (except LF) become `.`.
    pub fn append(&mut self, data: &[u8]) {
        for &b in data {
            if b == b'\r' {
                continue;
            }
            let c = if b != b'\n' && !(0x20..=0x7E).contains(&b) {
                b'.'
            } else {
                b
            };
            self.buf[self.head] = c;
            self.head = (self.head + 1) % MONITOR_SIZE;
            if self.len < MONITOR_SIZE {
                self.len += 1;
            }
        }
    }

    /// Port of `dm_monitor_tail()`: copies the last `out.len() - 1` characters (at most) and a
    /// terminating NUL like a C string. Returns the length without the NUL (0 for an empty `out`).
    pub fn tail(&self, out: &mut [u8]) -> usize {
        if out.is_empty() {
            return 0;
        }
        let n = self.len.min(out.len() - 1);
        let start = (self.head + MONITOR_SIZE - n) % MONITOR_SIZE;
        for (i, o) in out.iter_mut().take(n).enumerate() {
            *o = self.buf[(start + i) % MONITOR_SIZE];
        }
        out[n] = 0;
        n
    }
}

/// "1200 bps touch" state (port of `dm_touch_t`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Touch {
    baud: u32,
    dtr: bool,
}

impl Touch {
    /// Fresh state (`dm_touch_init()`).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            baud: 0,
            dtr: false,
        }
    }

    /// Port of `dm_touch_line_coding()`. Merely switching to 1200 Bd triggers nothing (a terminal
    /// talking to the target at 1200 Bd must not reset the Mate), so this is always `false`.
    pub fn line_coding(&mut self, baud: u32) -> bool {
        self.baud = baud;
        false
    }

    /// Port of `dm_touch_line_state()`: `true` = reboot into the ROM bootloader (falling edge of
    /// DTR at 1200 Bd).
    pub fn line_state(&mut self, dtr: bool) -> bool {
        let falling = self.dtr && !dtr;
        self.dtr = dtr;
        falling && self.baud == TOUCH_BAUD
    }
}

/// Host baud policy (port of `dm_hostbaud_t`): the host's line coding applies only while the port
/// is open (DTR = 1). Linux `cdc_acm` sends 9600 8N1 at enumeration, before anybody opens the port,
/// and that must not override the UI/persisted baud. 1200 Bd is the bootloader touch, never applied.
#[derive(Clone, Copy, Debug, Default)]
pub struct HostBaud {
    coding: u32,
    dtr: bool,
}

fn applicable(baud: u32) -> Option<u32> {
    (baud != 0 && baud != TOUCH_BAUD).then_some(baud)
}

impl HostBaud {
    /// Fresh state (`dm_hostbaud_init()`).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            coding: 0,
            dtr: false,
        }
    }

    /// Record an explicit CDC `SET_LINE_CODING` request. Returns the baud to apply now,
    /// or `None` to leave the UART unchanged (C returns 0).
    pub fn line_coding(&mut self, baud: u32) -> Option<u32> {
        self.coding = baud;
        if self.dtr { applicable(baud) } else { None }
    }

    /// Port of `dm_hostbaud_line_state()`: on the rising edge of DTR the host's last coding is
    /// applied (the kernel does not resend an unchanged coding).
    pub fn line_state(&mut self, dtr: bool) -> Option<u32> {
        let rising = dtr && !self.dtr;
        self.dtr = dtr;
        if rising {
            applicable(self.coding)
        } else {
            None
        }
    }
}

/// Whether a requested bridge rate needs the UART's divider rewritten: 0 is "no rate", and the
/// rate already set must not be written again - the register sync restarts the clock divider, and
/// a TX character in flight (the bytes after an auto-baud) went out garbled.
#[must_use]
pub fn baud_needs_write(current: u32, requested: u32) -> bool {
    requested != 0 && requested != current
}

/// Traffic indicator (port of `dm_activity_t`): lit while a byte counter keeps moving and for
/// [`ACTIVITY_HOLD_MS`] after its last change. The first update only latches the counter.
#[derive(Clone, Copy, Debug, Default)]
pub struct Activity {
    last: u32,
    until_ms: u32,
    init: bool,
    lit: bool,
}

impl Activity {
    /// Fresh state (zero-initialised in C).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last: 0,
            until_ms: 0,
            init: false,
            lit: false,
        }
    }

    /// Port of `dm_activity_update()`; returns whether the indicator is lit. Time comparison is
    /// wrap-safe (signed difference).
    pub fn update(&mut self, counter: u32, now_ms: u32) -> bool {
        if !self.init {
            self.init = true;
            self.last = counter;
            self.lit = false;
            return false;
        }
        if counter != self.last {
            self.last = counter;
            self.until_ms = now_ms.wrapping_add(ACTIVITY_HOLD_MS);
            self.lit = true;
        } else if self.lit && (now_ms.wrapping_sub(self.until_ms) as i32) >= 0 {
            self.lit = false;
        }
        self.lit
    }
}
