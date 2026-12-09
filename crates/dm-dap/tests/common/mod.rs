//! A bit-level simulated SWD target (a minimal ARM DP with a MEM-AP) wired to [`SwdIo`].
//!
//! The target sees only the pins: it samples SWDIO on every SWCLK rising edge (while the host
//! drives it), and what the host reads on SWDIO while SWCLK is low is the slot the target is
//! driving. Requests are decoded from the bit stream, with parity checks both ways.

#![allow(dead_code, clippy::struct_excessive_bools)]

use dm_dap::{AbortFlag, SwdIo};
use std::collections::VecDeque;

pub const DPIDR: u32 = 0x2BA0_1477;
pub const AP_IDR: u32 = 0x2477_0011;
pub const RAM_BASE: u32 = 0x2000_0000;
pub const RAM_WORDS: usize = 256;

/// One bit time on SWDIO after the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    /// Nobody drives it (turnaround, dummy data of a WAIT): the line floats high.
    Float,
    /// The target drives this level.
    Drive(bool),
    /// The host drives it, the target samples it (write data).
    Sample,
}

/// What the target does once all slots of a request have passed.
#[derive(Clone, Copy, Debug)]
struct Pending {
    ap: bool,
    addr: u32,
    write: bool,
}

/// One decoded request, for assertions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Req {
    pub ap: bool,
    pub read: bool,
    pub addr: u32,
    pub ack: u32,
    /// Write data (after its parity check), or read data.
    pub data: Option<u32>,
}

pub struct Sim {
    // Pins.
    swclk: bool,
    swdio_latch: bool,
    swdio_oe: bool,
    pub nreset_low: bool,
    pub port_on: bool,
    pub nreset_events: Vec<bool>,
    // Line protocol.
    pub active: bool,
    ones: u32,
    last16: u32,
    req_bits: u32,
    req_n: u32,
    slots: VecDeque<Slot>,
    wbits: u64,
    wn: u32,
    pending: Option<Pending>,
    pub line_resets: u32,
    pub bad_requests: u32,
    pub parity_errors: u32,
    // DP / AP state.
    pub ctrl_req: u32,
    pub select: u32,
    pub sticky_err: bool,
    rdbuff: u32,
    pub csw: u32,
    pub tar: u32,
    pub ram: Vec<u32>,
    /// The TAR auto-increment wraps inside its 1 KB block (what `ADIv5` allows and the nRF52 does).
    pub tar_wrap: bool,
    pub aborts: Vec<u32>,
    // Configuration of the target's behavior.
    pub turnaround: u32,
    pub data_phase: bool,
    pub wait_next: u32,
    pub always_wait: bool,
    pub fault: bool,
    pub corrupt_read_parity: bool,
    pub abort_flag: Option<&'static AbortFlag>,
    pub abort_after_waits: Option<u32>,
    pub reset_target_result: bool,
    /// SWDIO reads high whatever is driven (a shorted line).
    pub swdio_stuck_high: bool,
    pub ts: u32,
    // Statistics.
    pub requests: Vec<Req>,
    pub waits: u32,
    pub edges: u64,
    pub delay_calls: Vec<u32>,
    pub leds: Vec<(&'static str, bool)>,
}

impl Sim {
    /// A powered-off target in JTAG mode (needs the JTAG-to-SWD switch).
    pub fn new() -> Self {
        Self {
            swclk: true,
            swdio_latch: true,
            swdio_oe: false,
            nreset_low: false,
            port_on: false,
            nreset_events: Vec::new(),
            active: false,
            ones: 0,
            last16: 0,
            req_bits: 0,
            req_n: 0,
            slots: VecDeque::new(),
            wbits: 0,
            wn: 0,
            pending: None,
            line_resets: 0,
            bad_requests: 0,
            parity_errors: 0,
            ctrl_req: 0,
            select: 0,
            sticky_err: false,
            rdbuff: 0,
            csw: 0x2300_0002,
            tar: 0,
            ram: vec![0; RAM_WORDS],
            tar_wrap: false,
            aborts: Vec::new(),
            turnaround: 1,
            data_phase: false,
            wait_next: 0,
            always_wait: false,
            fault: false,
            corrupt_read_parity: false,
            abort_flag: None,
            abort_after_waits: None,
            reset_target_result: false,
            swdio_stuck_high: false,
            ts: 0,
            requests: Vec::new(),
            waits: 0,
            edges: 0,
            delay_calls: Vec::new(),
            leds: Vec::new(),
        }
    }

    /// A target already switched to SWD.
    pub fn in_swd() -> Self {
        let mut s = Self::new();
        s.active = true;
        s
    }

    pub fn powered(&self) -> bool {
        self.ctrl_req & (1 << 28) != 0
    }

    fn target_reset(&mut self) {
        self.active = false;
        self.ones = 0;
        self.last16 = 0;
        self.req_n = 0;
        self.slots.clear();
        self.pending = None;
        self.ctrl_req = 0;
        self.select = 0;
        self.sticky_err = false;
        self.rdbuff = 0;
    }

    fn host_bit(&self) -> bool {
        if self.swdio_oe {
            self.swdio_latch
        } else {
            true
        }
    }

    fn line_level(&self) -> bool {
        if self.swdio_stuck_high {
            return true;
        }
        if self.swdio_oe {
            return self.swdio_latch;
        }
        match self.slots.front() {
            Some(Slot::Drive(b)) => *b,
            _ => true,
        }
    }

    fn rising_edge(&mut self) {
        self.edges += 1;
        let bit = self.host_bit();
        let driving_host = self.swdio_oe;

        // Line reset / JTAG-to-SWD detection watches what the host drives.
        if driving_host {
            if bit {
                self.ones += 1;
                if self.ones == 50 {
                    self.line_reset();
                }
            } else {
                self.ones = 0;
            }
            self.last16 = (self.last16 >> 1) | (u32::from(bit) << 15);
            if !self.active && self.last16 == 0xE79E {
                self.active = true;
                self.req_n = 0;
            }
        }

        if !self.active {
            return;
        }
        if let Some(slot) = self.slots.pop_front() {
            if slot == Slot::Sample {
                self.wbits |= u64::from(bit) << self.wn;
                self.wn += 1;
            }
            if self.slots.is_empty() {
                self.finish();
            }
            return;
        }
        // Idle: look for a request.
        if self.req_n == 0 {
            if bit {
                self.req_bits = 1;
                self.req_n = 1;
            }
            return;
        }
        self.req_bits |= u32::from(bit) << self.req_n;
        self.req_n += 1;
        if self.req_n == 8 {
            self.req_n = 0;
            self.request(self.req_bits);
        }
    }

    fn line_reset(&mut self) {
        self.line_resets += 1;
        self.req_n = 0;
        self.slots.clear();
        self.pending = None;
        self.sticky_err = false;
    }

    /// A complete 8-bit request frame has been sampled.
    fn request(&mut self, bits: u32) {
        let ap = bits & 2 != 0;
        let read = bits & 4 != 0;
        let addr = ((bits >> 3) & 3) << 2;
        let parity = (bits >> 5) & 1;
        let ok = bits & 1 == 1
            && (bits >> 6) & 1 == 0
            && (bits >> 7) & 1 == 1
            && parity
                == ((bits >> 1) & 1) ^ ((bits >> 2) & 1) ^ ((bits >> 3) & 1) ^ ((bits >> 4) & 1);
        if !ok {
            self.bad_requests += 1; // no response at all: the host reads 111
            return;
        }
        let is_abort = !ap && !read && addr == 0;

        let ack = if !is_abort && (self.always_wait || self.wait_next > 0) {
            self.wait_next = self.wait_next.saturating_sub(1);
            self.waits += 1;
            if let (true, Some(flag)) =
                (Some(self.waits) == self.abort_after_waits, self.abort_flag)
            {
                flag.request();
            }
            2
        } else if !is_abort && (self.fault || (ap && (self.sticky_err || !self.powered()))) {
            4
        } else {
            1
        };

        let t = self.turnaround as usize;
        let mut slots: VecDeque<Slot> = VecDeque::new();
        slots.extend(std::iter::repeat_n(Slot::Float, t));
        for i in 0..3 {
            slots.push_back(Slot::Drive(ack >> i & 1 == 1));
        }
        let mut data = None;
        if ack == 1 {
            if read {
                let v = self.read_reg(ap, addr);
                data = Some(v);
                let mut parity = v.count_ones() & 1 == 1;
                if self.corrupt_read_parity {
                    parity = !parity;
                }
                for i in 0..32 {
                    slots.push_back(Slot::Drive(v >> i & 1 == 1));
                }
                slots.push_back(Slot::Drive(parity));
                slots.extend(std::iter::repeat_n(Slot::Float, t));
            } else {
                slots.extend(std::iter::repeat_n(Slot::Float, t));
                slots.extend(std::iter::repeat_n(Slot::Sample, 33));
                self.wbits = 0;
                self.wn = 0;
                self.pending = Some(Pending {
                    ap,
                    addr,
                    write: true,
                });
            }
        } else if self.data_phase {
            if read {
                slots.extend(std::iter::repeat_n(Slot::Float, 33 + t));
            } else {
                slots.extend(std::iter::repeat_n(Slot::Float, t));
                slots.extend(std::iter::repeat_n(Slot::Float, 33));
            }
        } else {
            slots.extend(std::iter::repeat_n(Slot::Float, t));
        }
        self.slots = slots;
        self.requests.push(Req {
            ap,
            read,
            addr,
            ack,
            data,
        });
    }

    /// The last slot has passed.
    fn finish(&mut self) {
        let Some(p) = self.pending.take() else { return };
        if !p.write {
            return;
        }
        let value = (self.wbits & 0xFFFF_FFFF) as u32;
        let parity = (self.wbits >> 32) & 1 == 1;
        if parity != (value.count_ones() & 1 == 1) {
            self.parity_errors += 1;
            self.sticky_err = true;
            return;
        }
        if let Some(r) = self.requests.last_mut() {
            r.data = Some(value);
        }
        self.write_reg(p.ap, p.addr, value);
    }

    fn ap_reg(&self, addr: u32) -> u32 {
        ((self.select >> 4) & 0xF) << 4 | addr
    }

    fn tar_increment(&mut self) {
        self.tar = if self.tar_wrap {
            (self.tar & !0x3FF) | (self.tar.wrapping_add(4) & 0x3FF)
        } else {
            self.tar.wrapping_add(4)
        };
    }

    fn ram_index(&self) -> Option<usize> {
        let off = self.tar.checked_sub(RAM_BASE)?;
        (off % 4 == 0 && (off / 4) < self.ram.len() as u32).then_some((off / 4) as usize)
    }

    fn read_reg(&mut self, ap: bool, addr: u32) -> u32 {
        if !ap {
            return match addr {
                0 => DPIDR,
                4 => {
                    let mut v = self.ctrl_req;
                    if v & (1 << 28) != 0 {
                        v |= 1 << 29;
                    }
                    if v & (1 << 30) != 0 {
                        v |= 1 << 31;
                    }
                    v | u32::from(self.sticky_err) << 5
                }
                _ => self.rdbuff, // 8 = RESEND, 0xC = RDBUFF
            };
        }
        // Posted AP read: the host gets the previous result, the new one waits in RDBUFF.
        let previous = self.rdbuff;
        if (self.select >> 24) == 0 {
            self.rdbuff = match self.ap_reg(addr) {
                0x00 => self.csw,
                0x04 => self.tar,
                0x0C => {
                    let v = self.ram_index().map_or(0, |i| self.ram[i]);
                    if self.csw & 0x30 == 0x10 {
                        self.tar_increment();
                    }
                    v
                }
                0xFC => AP_IDR,
                _ => 0,
            };
        } else {
            self.rdbuff = 0;
        }
        previous
    }

    fn write_reg(&mut self, ap: bool, addr: u32, v: u32) {
        if !ap {
            match addr {
                0 => {
                    self.aborts.push(v);
                    if v & 4 != 0 {
                        self.sticky_err = false;
                    }
                }
                4 => self.ctrl_req = v & 0x5000_0000,
                8 => self.select = v,
                _ => {}
            }
            return;
        }
        if (self.select >> 24) != 0 {
            return;
        }
        match self.ap_reg(addr) {
            0x00 => self.csw = v,
            0x04 => self.tar = v,
            0x0C => {
                if let Some(i) = self.ram_index() {
                    self.ram[i] = v;
                }
                if self.csw & 0x30 == 0x10 {
                    self.tar_increment();
                }
            }
            _ => {}
        }
    }
}

impl SwdIo for Sim {
    fn port_setup(&mut self) {
        self.port_on = true;
        self.swclk = true;
        self.swdio_latch = true;
        self.swdio_oe = true;
        self.nreset_low = false;
    }
    fn port_off(&mut self) {
        self.port_on = false;
        self.swdio_oe = false;
        self.nreset_low = false;
    }
    fn swclk_write(&mut self, high: bool) {
        let rising = high && !self.swclk;
        self.swclk = high;
        if rising {
            self.rising_edge();
        }
    }
    fn swclk_read(&mut self) -> bool {
        self.swclk
    }
    fn swdio_write(&mut self, high: bool) {
        self.swdio_latch = high;
    }
    fn swdio_read(&mut self) -> bool {
        self.line_level()
    }
    fn swdio_output(&mut self, enable: bool) {
        self.swdio_oe = enable;
    }
    fn nreset_write(&mut self, high: bool) {
        self.nreset_events.push(high);
        if !high && !self.nreset_low {
            self.target_reset();
        }
        self.nreset_low = !high;
    }
    fn nreset_read(&mut self) -> bool {
        !self.nreset_low
    }
    fn delay(&mut self, iterations: u32) {
        self.delay_calls.push(iterations);
    }
    fn timestamp(&mut self) -> u32 {
        let t = self.ts;
        self.ts = self.ts.wrapping_add(1000);
        t
    }
    fn reset_target(&mut self) -> bool {
        self.reset_target_result
    }
    fn led_connected(&mut self, on: bool) {
        self.leds.push(("connected", on));
    }
    fn led_running(&mut self, on: bool) {
        self.leds.push(("running", on));
    }
}
