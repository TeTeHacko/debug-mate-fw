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

/// How long the line stays lit after a byte moved in either direction.
pub const ACTIVITY_MS: u32 = 60;
/// Half a period of the blinking measured-rate group (250 ms on, 250 ms off).
pub const BLINK_MS: u32 = 250;

/// The LED group of a measured rate: its own for a standard rate, else the nearest of the nine
/// by ratio; 921600 and up = the last. 0 = unknown → `None`.
#[must_use]
pub fn group_of_baud(baud: u32) -> Option<i32> {
    if baud == 0 {
        return None;
    }
    if baud >= BAUD_RATES[BAUD_GROUPS - 1] {
        return Some(BAUD_GROUPS as i32 - 1);
    }
    // nearest by ratio (max / min), compared without division
    let off = |r: u32| {
        let (hi, lo) = if r > baud { (r, baud) } else { (baud, r) };
        u64::from(hi) * 1_000_000 / u64::from(lo)
    };
    (0..BAUD_GROUPS)
        .min_by_key(|&g| off(BAUD_RATES[g]))
        .map(|g| g as i32)
}

/// The "line" (the 14 LEDs behind one MOSFET) as a UART activity light: lit for
/// [`ACTIVITY_MS`] after the byte counters last moved.
#[derive(Clone, Copy, Debug, Default)]
pub struct Traffic {
    last: u32,
    until_ms: u32,
    init: bool,
    lit: bool,
}

impl Traffic {
    /// Idle.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last: 0,
            until_ms: 0,
            init: false,
            lit: false,
        }
    }

    /// Feed the sum of the RX and TX byte counters; returns whether the line is lit now. The first
    /// call only latches the counter. Wrap-safe in the counter and the clock.
    pub fn update(&mut self, counter: u32, now_ms: u32) -> bool {
        if !self.init {
            self.init = true;
            self.last = counter;
        } else if counter != self.last {
            self.last = counter;
            self.until_ms = now_ms.wrapping_add(ACTIVITY_MS);
            self.lit = true;
        }
        if self.lit && (self.until_ms.wrapping_sub(now_ms) as i32) <= 0 {
            self.lit = false;
        }
        self.lit
    }
}

/// What the back LEDs show outside the Power and BAUD pages and on them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The Power page's bar graph: groups 0..level-1, the line lit.
    Power(i32),
    /// The BAUD page: the cursor's group and the line blink together at 1 Hz (the call's clock).
    Baud(i32),
    /// Everything else: the set rate steady, the measured one blinking when it differs, the line
    /// as UART activity.
    Other,
}

/// One frame of the back LEDs (the 74HC595 pair), a pure function of what is shown, so the host
/// tests cover it.
///
/// * `set_idx` — the set bridge rate's index in [`BAUD_RATES`] (< 0: unknown);
/// * `measured_group` — the group of the rate the board really sends, `None` when not known;
/// * `active` — the line's UART activity light ([`Traffic::update`]);
/// * `enabled` — the persisted "back LEDs" setting: off = frame 0 on every page.
#[must_use]
pub fn back_frame(
    view: View,
    set_idx: i32,
    measured_group: Option<i32>,
    active: bool,
    now_ms: u32,
    enabled: bool,
) -> u16 {
    if !enabled {
        return 0;
    }
    match view {
        View::Power(level) => bar_frame(level, true),
        View::Baud(cursor) => baud_frame(cursor, (now_ms / BLINK_MS).is_multiple_of(2)),
        View::Other => {
            let set = baud_frame(set_idx, false);
            let set_group = if set_idx >= BAUD_COUNT as i32 {
                -1
            } else {
                set_idx.min(BAUD_GROUPS as i32 - 1)
            };
            let mut f = set;
            if let Some(g) = measured_group
                && g != set_group
                && (now_ms / BLINK_MS).is_multiple_of(2)
            {
                f |= group_bit(g);
            }
            if active {
                f |= BACKLIGHT;
            }
            f
        }
    }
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
