//! Who answers on a sniffed I²C bus — port of `dm_i2ccensus.c` (pure logic).
//!
//! Fed with the sniffer's transaction lines (`"0x40 W 00 | R 41 27"`, `"0x38 W NACK"`); keeps the
//! addresses that acknowledged and notices when one stops: [`LOST_AFTER`] NACKs in a row of an
//! address that answered before — a sensor unplugged, unpowered or wired with SDA / SCL swapped
//! (the sniffer cannot test the wiring itself on a bus it does not drive).

/// NACKs in a row after which an address that answered before is reported lost.
pub const LOST_AFTER: u8 = 3;
/// Answers before an address counts (a glitch answers once).
pub const NEW_AFTER: u8 = 2;
/// An address that answered fewer times than this and then stops was noise (a master rebooting
/// with its pins changing hands, a half-powered device): forgotten, not reported as lost. The
/// reserved addresses 0x00-0x07 and 0x78-0x7F are never counted.
pub const REAL: u8 = 4;

/// What changed for an address (`dm_census_ev_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Nothing worth reporting.
    None,
    /// The address counts as present now.
    New,
    /// An address that answered before stopped.
    Lost,
    /// A lost address answers again.
    Back,
}

/// The census state (`dm_i2ccensus_t`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Census {
    /// Bit per address: answered at least once.
    pub seen: [u8; 16],
    /// Bit per address: answered before, now does not.
    pub lost: [u8; 16],
    /// NACKs in a row per address.
    pub misses: [u8; 128],
    /// Answers per address (saturating at 255).
    pub hits: [u8; 128],
}

impl Default for Census {
    fn default() -> Self {
        Self::new()
    }
}

fn hexval(ch: u8) -> Option<u8> {
    match ch {
        b'0'..=b'9' => Some(ch - b'0'),
        b'A'..=b'F' => Some(ch - b'A' + 10),
        b'a'..=b'f' => Some(ch - b'a' + 10),
        _ => None,
    }
}

fn bit(m: &[u8; 16], a: u8) -> bool {
    m[usize::from(a >> 3)] & (1 << (a & 7)) != 0
}

fn set(m: &mut [u8; 16], a: u8, on: bool) {
    if on {
        m[usize::from(a >> 3)] |= 1 << (a & 7);
    } else {
        m[usize::from(a >> 3)] &= !(1 << (a & 7));
    }
}

impl Census {
    /// Empty census. Port of `dm_i2ccensus_init()`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            seen: [0; 16],
            lost: [0; 16],
            misses: [0; 128],
            hits: [0; 128],
        }
    }

    /// One sniffed line. Returns what changed for its address and the address, which is `Some`
    /// whenever the line starts with `0xHH ` (even if the address is reserved), as `*addr` was
    /// set in C. Port of `dm_i2ccensus_feed()`.
    pub fn feed(&mut self, line: &str) -> (Event, Option<u8>) {
        let l = line.as_bytes();
        let at = |i: usize| l.get(i).copied().unwrap_or(0);
        let (Some(hi), Some(lo)) = (hexval(at(2)), hexval(at(3))) else {
            return (Event::None, None);
        };
        if at(0) != b'0' || at(1) != b'x' || at(4) != b' ' {
            return (Event::None, None);
        }
        let a = (hi << 4 | lo) & 0x7F;
        let some = Some(a);
        if !(0x08..=0x77).contains(&a) {
            return (Event::None, some); // reserved: only noise decodes as these
        }
        let nack = l.windows(4).any(|w| w == b"NACK") && !l.contains(&b'|');
        if !nack && l.len() >= 6 && l[l.len() - 1] == b'R' && l[l.len() - 2] == b' ' {
            return (Event::None, some); // "0x4D R": an ACKed read with no byte cannot happen
        }
        let i = usize::from(a);
        if !nack {
            self.misses[i] = 0;
            self.hits[i] = self.hits[i].saturating_add(1);
            if bit(&self.lost, a) {
                set(&mut self.lost, a, false);
                return (Event::Back, some);
            }
            if !bit(&self.seen, a) {
                if self.hits[i] < NEW_AFTER {
                    return (Event::None, some);
                }
                set(&mut self.seen, a, true);
                return (Event::New, some);
            }
            return (Event::None, some);
        }
        if !bit(&self.seen, a) || bit(&self.lost, a) {
            return (Event::None, some);
        }
        self.misses[i] = self.misses[i].wrapping_add(1);
        if self.misses[i] >= LOST_AFTER {
            if self.hits[i] < REAL {
                set(&mut self.seen, a, false); // a few answers, then silence: noise, forgotten
                self.hits[i] = 0;
                self.misses[i] = 0;
                return (Event::None, some);
            }
            set(&mut self.lost, a, true);
            return (Event::Lost, some);
        }
        (Event::None, some)
    }

    /// Answered and not lost. Port of `dm_i2ccensus_present()`.
    #[must_use]
    pub fn present(&self, addr: u8) -> bool {
        bit(&self.seen, addr & 0x7F) && !bit(&self.lost, addr & 0x7F)
    }

    /// Answered before, now silent. Port of `dm_i2ccensus_lost()`.
    #[must_use]
    pub fn is_lost(&self, addr: u8) -> bool {
        bit(&self.lost, addr & 0x7F)
    }
}
