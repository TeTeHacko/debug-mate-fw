//! Port of `SW_DP.c`: SWJ / SWD sequences and the SWD transfer, bit-banged through [`SwdIo`].
//!
//! Original: Copyright (c) 2013-2017 ARM Limited, Apache-2.0 (see the crate docs).

use crate::dap::Config;
use crate::io::SwdIo;
use crate::proto::{
    ACK_ERROR, ACK_FAULT, ACK_OK, ACK_WAIT, SEQ_CLK, SEQ_DIN, TRANSFER_RNW, TRANSFER_TIMESTAMP,
};

/// The SWD line state of `DAP_Data` (clock delay, turnaround, data phase, idle cycles).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Swd {
    /// `DAP_Data.fast_clock`: no delay calls at all.
    pub fast: bool,
    /// `DAP_Data.clock_delay`: iterations passed to [`SwdIo::delay`].
    pub delay: u32,
    /// `swd_conf.turnaround`, 1..=4 clock cycles.
    pub turnaround: u32,
    /// `swd_conf.data_phase`: always generate the data phase after WAIT / FAULT.
    pub data_phase: bool,
    /// `transfer.idle_cycles`.
    pub idle_cycles: u32,
    /// `DAP_Data.timestamp`: captured after the data phase of a request with the timestamp bit.
    pub timestamp: u32,
}

impl Swd {
    /// `Set_Clock_Delay`: the delay iterations for an SWCLK frequency; at or above the fast-clock
    /// threshold no delay is inserted at all.
    pub fn set_clock(&mut self, c: &Config, clock: u32) {
        let max_fast = (c.cpu_clock / 2) / (c.io_port_write_cycles + c.delay_fast_cycles);
        if clock >= max_fast {
            self.fast = true;
            self.delay = 1;
        } else {
            self.fast = false;
            let mut delay = (c.cpu_clock / 2).div_ceil(clock);
            if delay > c.io_port_write_cycles {
                delay -= c.io_port_write_cycles;
                delay = delay.div_ceil(c.delay_slow_cycles);
            } else {
                delay = 1;
            }
            self.delay = delay;
        }
    }

    #[inline(always)]
    fn pause<const FAST: bool>(&self, io: &mut impl SwdIo) {
        if !FAST {
            io.delay(self.delay);
        }
    }

    /// `SW_CLOCK_CYCLE`.
    #[inline(always)]
    fn clock_cycle<const FAST: bool>(&self, io: &mut impl SwdIo) {
        io.swclk_write(false);
        self.pause::<FAST>(io);
        io.swclk_write(true);
        self.pause::<FAST>(io);
    }

    /// `SW_WRITE_BIT`: only bit 0 of `bit` matters.
    #[inline(always)]
    fn write_bit<const FAST: bool>(&self, io: &mut impl SwdIo, bit: u32) {
        io.swdio_write(bit & 1 != 0);
        io.swclk_write(false);
        self.pause::<FAST>(io);
        io.swclk_write(true);
        self.pause::<FAST>(io);
    }

    /// `SW_READ_BIT`: the pin is sampled while SWCLK is low.
    #[inline(always)]
    fn read_bit<const FAST: bool>(&self, io: &mut impl SwdIo) -> u32 {
        io.swclk_write(false);
        self.pause::<FAST>(io);
        let bit = u32::from(io.swdio_read());
        io.swclk_write(true);
        self.pause::<FAST>(io);
        bit
    }

    /// `SWJ_Sequence`: `count` bits from `data`, LSB first, on SWDIO. Bytes missing from `data` read as 0.
    pub fn swj_sequence(&self, io: &mut impl SwdIo, mut count: u32, data: &[u8]) {
        let mut val = 0u32;
        let mut n = 0u32;
        let mut i = 0usize;
        while count != 0 {
            count -= 1;
            if n == 0 {
                val = u32::from(data.get(i).copied().unwrap_or(0));
                i += 1;
                n = 8;
            }
            io.swdio_write(val & 1 != 0);
            self.clock_cycle::<false>(io);
            val >>= 1;
            n -= 1;
        }
    }

    /// `SWD_Sequence`: one sequence (`info` = clock count + direction). Output bytes come from
    /// `tx`, captured input goes to `rx` (bytes that do not fit are dropped).
    pub fn swd_sequence(&self, io: &mut impl SwdIo, info: u32, tx: &[u8], rx: &mut [u8]) {
        let mut n = info & SEQ_CLK;
        if n == 0 {
            n = 64;
        }
        let mut idx = 0usize;
        if info & SEQ_DIN != 0 {
            while n != 0 {
                let mut val = 0u32;
                let mut k = 8u32;
                while k != 0 && n != 0 {
                    let bit = self.read_bit::<false>(io);
                    val >>= 1;
                    val |= bit << 7;
                    k -= 1;
                    n -= 1;
                }
                val >>= k;
                if let Some(b) = rx.get_mut(idx) {
                    *b = val as u8;
                }
                idx += 1;
            }
        } else {
            while n != 0 {
                let mut val = u32::from(tx.get(idx).copied().unwrap_or(0));
                idx += 1;
                let mut k = 8u32;
                while k != 0 && n != 0 {
                    self.write_bit::<false>(io, val);
                    val >>= 1;
                    k -= 1;
                    n -= 1;
                }
            }
        }
    }

    /// `SWD_Transfer`: one SWD request. `request` = `APnDP | RnW<<1 | A[3:2]` (+ flags above bit 3).
    /// Returns the ACK (1 OK, 2 WAIT, 4 FAULT, 7 no target) or [`ACK_ERROR`] on a read parity error.
    /// A read stores the data in `data`, a write sends it.
    pub fn transfer(&mut self, io: &mut impl SwdIo, request: u32, data: &mut u32) -> u32 {
        if self.fast {
            self.transfer_speed::<true>(io, request, data)
        } else {
            self.transfer_speed::<false>(io, request, data)
        }
    }

    fn transfer_speed<const FAST: bool>(
        &mut self,
        io: &mut impl SwdIo,
        request: u32,
        data: &mut u32,
    ) -> u32 {
        // Packet request.
        let mut parity = 0u32;
        self.write_bit::<FAST>(io, 1); // start
        for k in 0..4 {
            let bit = (request >> k) & 1; // APnDP, RnW, A2, A3
            self.write_bit::<FAST>(io, bit);
            parity += bit;
        }
        self.write_bit::<FAST>(io, parity);
        self.write_bit::<FAST>(io, 0); // stop
        self.write_bit::<FAST>(io, 1); // park

        // Turnaround.
        io.swdio_output(false);
        for _ in 0..self.turnaround {
            self.clock_cycle::<FAST>(io);
        }

        // Acknowledge response.
        let mut ack = self.read_bit::<FAST>(io);
        ack |= self.read_bit::<FAST>(io) << 1;
        ack |= self.read_bit::<FAST>(io) << 2;

        if ack == ACK_OK {
            if request & TRANSFER_RNW != 0 {
                let mut val = 0u32;
                parity = 0;
                for _ in 0..32 {
                    let bit = self.read_bit::<FAST>(io);
                    parity += bit;
                    val >>= 1;
                    val |= bit << 31;
                }
                let bit = self.read_bit::<FAST>(io); // parity
                if (parity ^ bit) & 1 != 0 {
                    ack = ACK_ERROR;
                }
                *data = val;
                for _ in 0..self.turnaround {
                    self.clock_cycle::<FAST>(io);
                }
                io.swdio_output(true);
            } else {
                for _ in 0..self.turnaround {
                    self.clock_cycle::<FAST>(io);
                }
                io.swdio_output(true);
                let mut val = *data;
                parity = 0;
                for _ in 0..32 {
                    self.write_bit::<FAST>(io, val);
                    parity ^= val; // only the LSB counts
                    val >>= 1;
                }
                self.write_bit::<FAST>(io, parity);
            }
            if request & TRANSFER_TIMESTAMP != 0 {
                self.timestamp = io.timestamp();
            }
            let mut n = self.idle_cycles;
            if n != 0 {
                io.swdio_write(false);
                while n != 0 {
                    self.clock_cycle::<FAST>(io);
                    n -= 1;
                }
            }
            io.swdio_write(true);
            return ack;
        }

        if ack == ACK_WAIT || ack == ACK_FAULT {
            if self.data_phase && request & TRANSFER_RNW != 0 {
                for _ in 0..33 {
                    self.clock_cycle::<FAST>(io); // dummy read RDATA + parity
                }
            }
            for _ in 0..self.turnaround {
                self.clock_cycle::<FAST>(io);
            }
            io.swdio_output(true);
            if self.data_phase && request & TRANSFER_RNW == 0 {
                io.swdio_write(false);
                for _ in 0..33 {
                    self.clock_cycle::<FAST>(io); // dummy write WDATA + parity
                }
            }
            io.swdio_write(true);
            return ack;
        }

        // Protocol error: back off the data phase.
        for _ in 0..self.turnaround + 33 {
            self.clock_cycle::<FAST>(io);
        }
        io.swdio_output(true);
        io.swdio_write(true);
        ack
    }
}
