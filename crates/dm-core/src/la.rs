//! A 2-channel logic analyzer capture — port of `dm_la.c` (pure logic).
//!
//! The sampler delivers blocks of packed samples (4 per byte, the first in the top bits; each 2
//! bits: bit 1 = pin 2, bit 0 = pin 1 — the sniffer's format); [`La::feed`] waits for the trigger
//! and copies the block before it (pre-trigger) and the following ones into the capture memory
//! until it is full.
//!
//! Blocks follow each other with a short gap (the sampler's DMA transactions are not seamless):
//! a client marks a gap every `block` bytes of the capture.

/// Capture state (`dm_la_state_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not armed (or armed with too little memory).
    Idle,
    /// Waiting for the trigger.
    Armed,
    /// Triggered, filling the memory.
    Capturing,
    /// Memory full.
    Done,
}

/// Trigger condition (`dm_la_trigger_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// The next block.
    Now,
    /// Any change on either pin.
    Edge,
    /// I²C START: pin 2 (SDA) falls while pin 1 (SCL) is high.
    Start,
}

/// Number of triggers (`DM_LA_TRIGGERS`).
pub const TRIGGERS: usize = 3;

/// The capture engine (`dm_la_t`). It borrows the capture memory (PSRAM on the target).
#[derive(Debug)]
pub struct La<'a> {
    mem: &'a mut [u8],
    /// Usable size of the memory: a whole number of blocks.
    pub cap: usize,
    /// Bytes per sampler block.
    pub block: usize,
    /// Captured bytes.
    pub len: usize,
    /// Sample index of the trigger within the capture.
    pub trig: usize,
    /// Capture state.
    pub state: State,
    /// Armed trigger.
    pub trigger: Trigger,
    /// The last sample seen (2 bits).
    pub prev: u8,
    /// Armed, no block seen yet: `prev` is stale (not fed while idle).
    pub fresh: bool,
    /// `mem[0..block)` holds the block before the current one.
    pub have_pre: bool,
}

/// The first sample index in `b` that fires `trigger` after the sample `prev`; `None` if none.
/// Port of `dm_la_find()`.
#[must_use]
pub fn find(trigger: Trigger, mut prev: u8, b: &[u8]) -> Option<usize> {
    if trigger == Trigger::Now {
        return Some(0);
    }
    for (i, &byte) in b.iter().enumerate() {
        if byte == (u32::from(prev) * 0x55) as u8 {
            continue; // four samples equal to the previous one: nothing happens here
        }
        for k in [6u8, 4, 2, 0] {
            let cur = (byte >> k) & 3;
            let fire = if trigger == Trigger::Edge {
                cur != prev
            } else {
                prev & 3 == 3 && cur == 1 // SCL high, SDA 1 -> 0
            };
            if fire {
                return Some(i * 4 + usize::from(6 - k) / 2);
            }
            prev = cur;
        }
    }
    None
}

fn last_sample(b: &[u8]) -> u8 {
    b.last().map_or(3, |&x| x & 3)
}

impl<'a> La<'a> {
    /// Capture engine over `mem` with sampler blocks of `block` bytes; the usable size is `mem`
    /// rounded down to whole blocks (0 for `block == 0`). Port of `dm_la_init()`.
    pub fn new(mem: &'a mut [u8], block: usize) -> Self {
        let cap = mem.len().checked_div(block).map_or(0, |n| n * block);
        Self {
            mem,
            cap,
            block,
            len: 0,
            trig: 0,
            state: State::Idle,
            trigger: Trigger::Now,
            prev: 3,
            fresh: false,
            have_pre: false,
        }
    }

    /// The whole capture memory (the capture is `mem()[..len]`).
    #[must_use]
    pub fn mem(&self) -> &[u8] {
        self.mem
    }

    /// Start waiting for `trigger`; stays idle if the memory is too small. Port of `dm_la_arm()`.
    pub fn arm(&mut self, trigger: Trigger) {
        self.trigger = trigger;
        self.len = 0;
        self.trig = 0;
        self.have_pre = false;
        self.fresh = true;
        // a triggered capture keeps the block before the trigger: two blocks at least; "now" one
        let need = if trigger == Trigger::Now {
            self.block
        } else {
            2 * self.block
        };
        self.state = if self.block != 0 && self.cap >= need {
            State::Armed
        } else {
            State::Idle
        };
    }

    /// One sampler block (`b.len() == block`). Returns true when the capture just completed.
    /// Port of `dm_la_feed()`.
    pub fn feed(&mut self, b: &[u8]) -> bool {
        let n = b.len();
        if n != self.block || self.state == State::Idle || self.state == State::Done {
            if n != 0 {
                self.prev = last_sample(b);
            }
            return false;
        }
        if self.state == State::Armed {
            if self.fresh {
                // the lines as they are now, not as they were when the last capture ended: lines
                // sitting low (no pull-ups) must not fire an edge trigger at once
                self.prev = b[0] >> 6;
                self.fresh = false;
            }
            let Some(at) = find(self.trigger, self.prev, b) else {
                self.mem[..n].copy_from_slice(b); // the pre-trigger block for later
                self.have_pre = true;
                self.prev = last_sample(b);
                return false;
            };
            if self.have_pre && self.trigger != Trigger::Now {
                self.len = n; // mem[0..n) already holds the block before
                self.trig = n * 4 + at;
            } else {
                self.len = 0;
                self.trig = at;
            }
            self.state = State::Capturing;
        }
        self.mem[self.len..self.len + n].copy_from_slice(b);
        self.len += n;
        self.prev = last_sample(b);
        if self.len + n > self.cap {
            self.state = State::Done;
            return true;
        }
        false
    }
}

/// For drawing: what each pixel column shows of samples `[first, first + count)` of a capture.
/// `out[c]`: bit 0 pin 1 seen high, bit 1 pin 1 seen low, bit 2 pin 2 high, bit 3 pin 2 low (both
/// bits of a pin = it toggled within the column). `out.len()` is the number of columns.
/// Port of `dm_la_columns()`.
pub fn columns(packed: &[u8], first: usize, count: usize, out: &mut [u8]) {
    let cols = out.len();
    for (c, o) in out.iter_mut().enumerate() {
        let a = first + count * c / cols;
        let mut b = first + count * (c + 1) / cols;
        if b <= a {
            b = a + 1;
        }
        let mut m = 0u8;
        for i in a..b {
            let s = (packed[i / 4] >> (6 - 2 * (i % 4))) & 3;
            m |= (if s & 1 != 0 { 1 } else { 2 }) | (if s & 2 != 0 { 4 } else { 8 });
        }
        *o = m;
    }
}

/// The sampler's bytes (one per sample, bit 1 = pin 2, bit 0 = pin 1) packed 4 samples per byte,
/// the first in the top bits (C `sn_pack`). `out` takes `input.len() / 4` bytes.
pub fn pack(input: &[u8], out: &mut [u8]) {
    for (o, c) in out.iter_mut().zip(input.chunks_exact(4)) {
        *o = (c[0] & 3) << 6 | (c[1] & 3) << 4 | (c[2] & 3) << 2 | (c[3] & 3);
    }
}

/// [`pack`] over the sampler's bytes read as little-endian words (4 samples each, the first in the
/// low byte): one load per 4 samples — the sampler's buffers are in PSRAM, and byte loads made the
/// packing a quarter of a core (found on HW; C `sn_pack` loads words too). `out` takes
/// `input.len()` bytes.
pub fn pack_words(input: &[u32], out: &mut [u8]) {
    for (o, &v) in out.iter_mut().zip(input) {
        *o = ((v << 6 & 0xC0) | (v >> 4 & 0x30) | (v >> 14 & 0x0C) | (v >> 24 & 0x03)) as u8;
    }
}
