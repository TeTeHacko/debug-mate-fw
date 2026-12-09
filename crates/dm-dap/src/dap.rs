//! Port of `DAP.c` (command processor) and `DAP_vendor.c`, SWD only.
//!
//! Original: Copyright (c) 2013-2022 ARM Limited, Apache-2.0 (see the crate docs).

use core::sync::atomic::{AtomicBool, Ordering};

use crate::io::SwdIo;
use crate::proto::{
    ACK_MISMATCH, ACK_OK, ACK_WAIT, DAP_ERROR, DAP_OK, DP_ABORT, DP_RDBUFF, ID_DAP_CONNECT,
    ID_DAP_DELAY, ID_DAP_DISCONNECT, ID_DAP_EXECUTE_COMMANDS, ID_DAP_HOST_STATUS, ID_DAP_INFO,
    ID_DAP_INVALID, ID_DAP_JTAG_CONFIGURE, ID_DAP_JTAG_IDCODE, ID_DAP_JTAG_SEQUENCE,
    ID_DAP_QUEUE_COMMANDS, ID_DAP_RESET_TARGET, ID_DAP_SWD_CONFIGURE, ID_DAP_SWD_SEQUENCE,
    ID_DAP_SWJ_CLOCK, ID_DAP_SWJ_PINS, ID_DAP_SWJ_SEQUENCE, ID_DAP_TRANSFER, ID_DAP_TRANSFER_BLOCK,
    ID_DAP_TRANSFER_CONFIGURE, ID_DAP_VENDOR0, ID_DAP_VENDOR31, ID_DAP_WRITE_ABORT,
    INFO_BOARD_NAME, INFO_BOARD_VENDOR, INFO_CAPABILITIES, INFO_DAP_FW_VER, INFO_DEVICE_NAME,
    INFO_DEVICE_VENDOR, INFO_PACKET_COUNT, INFO_PACKET_SIZE, INFO_PRODUCT, INFO_PRODUCT_FW_VER,
    INFO_SER_NUM, INFO_TIMESTAMP_CLOCK, INFO_VENDOR, PORT_AUTODETECT, PORT_DISABLED, PORT_SWD,
    SEQ_CLK, SEQ_DIN, SWJ_NRESET, SWJ_NTRST, SWJ_SWCLK_TCK, SWJ_SWDIO_TMS, SWJ_TDI, TRANSFER_APNDP,
    TRANSFER_MATCH_MASK, TRANSFER_MATCH_VALUE, TRANSFER_RNW, TRANSFER_TIMESTAMP,
};
use crate::swd::Swd;

/// `DAP_PACKET_SIZE`: the USB full-speed bulk packet.
pub const PACKET_SIZE: usize = 64;
/// `DAP_PACKET_COUNT`: how many packets the host may have in flight (`DAP_Info` 0xFE).
pub const PACKET_COUNT: usize = 8;

/// `DAP_FW_VER`: the CMSIS-DAP protocol version this implementation speaks.
const PROTOCOL_VERSION: &str = "2.1.2";

/// The compile-time constants of `DAP_config.h`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    /// `CPU_CLOCK` in Hz (the clock-delay arithmetic assumes `delay` iterations of the CPU).
    pub cpu_clock: u32,
    /// `IO_PORT_WRITE_CYCLES`: CPU cycles of one GPIO write.
    pub io_port_write_cycles: u32,
    /// `DELAY_SLOW_CYCLES`: CPU cycles of one [`SwdIo::delay`] iteration.
    pub delay_slow_cycles: u32,
    /// `DELAY_FAST_CYCLES`: fixed extra cycles per half clock in fast mode (0..=3).
    pub delay_fast_cycles: u32,
    /// `TIMESTAMP_CLOCK` in Hz (0 = no timestamps).
    pub timestamp_clock: u32,
    /// `DAP_DEFAULT_SWJ_CLOCK` in Hz.
    pub default_swj_clock: u32,
}

impl Default for Config {
    /// The XIAO Debug Mate: ESP32-S3 at 240 MHz, 8-cycle GPIO writes, 3-cycle delay loop,
    /// timestamps from the CPU cycle counter, 1 MHz default SWCLK.
    fn default() -> Self {
        Self {
            cpu_clock: 240_000_000,
            io_port_write_cycles: 8,
            delay_slow_cycles: 3,
            delay_fast_cycles: 0,
            timestamp_clock: 240_000_000,
            default_swj_clock: 1_000_000,
        }
    }
}

/// Strings of `DAP_Info`; an empty string means "not available" (length 0 in the response).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Info<'a> {
    /// Vendor name (`DAP_ID_VENDOR`).
    pub vendor: &'a str,
    /// Product name (`DAP_ID_PRODUCT`).
    pub product: &'a str,
    /// Serial number (`DAP_ID_SER_NUM`).
    pub serial: &'a str,
    /// Target device vendor (`DAP_ID_DEVICE_VENDOR`).
    pub device_vendor: &'a str,
    /// Target device name (`DAP_ID_DEVICE_NAME`).
    pub device_name: &'a str,
    /// Target board vendor (`DAP_ID_BOARD_VENDOR`).
    pub board_vendor: &'a str,
    /// Target board name (`DAP_ID_BOARD_NAME`).
    pub board_name: &'a str,
    /// Product firmware version (`DAP_ID_PRODUCT_FW_VER`).
    pub product_fw_version: &'a str,
}

/// The `DAP_TransferAbort` flag (`DAP_TransferAbort` in C): set from the USB receive callback while
/// the DAP task is busy in a transfer, cleared by the processor when the next `Transfer` /
/// `TransferBlock` starts.
#[derive(Debug, Default)]
pub struct AbortFlag(AtomicBool);

impl AbortFlag {
    /// A cleared flag, usable in a `static`.
    #[must_use]
    pub const fn new() -> Self {
        Self(AtomicBool::new(false))
    }
    /// Requests the running transfer to stop (what a `DAP_TransferAbort` packet does).
    pub fn request(&self) {
        self.0.store(true, Ordering::Release);
    }
    /// Clears the flag.
    pub fn clear(&self) {
        self.0.store(false, Ordering::Release);
    }
    /// Whether an abort is pending.
    #[must_use]
    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Request reader: bytes past the end read as 0 (the C code would read stale buffer content).
struct Rd<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Rd<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    fn u8(&mut self) -> u32 {
        let v = at(self.buf, self.pos);
        self.pos += 1;
        v
    }
    fn u32(&mut self) -> u32 {
        let v = le32(self.buf, self.pos);
        self.pos += 4;
        v
    }
    fn skip(&mut self, n: usize) {
        self.pos += n;
    }
}

fn at(buf: &[u8], i: usize) -> u32 {
    u32::from(buf.get(i).copied().unwrap_or(0))
}

fn le16(buf: &[u8], i: usize) -> u32 {
    at(buf, i) | at(buf, i + 1) << 8
}

fn le32(buf: &[u8], i: usize) -> u32 {
    le16(buf, i) | le16(buf, i + 2) << 16
}

/// Response writer: bytes that do not fit are dropped, the position keeps counting.
struct Wr<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl<'a> Wr<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, pos: 0 }
    }
    fn put(&mut self, b: u8) {
        if let Some(s) = self.buf.get_mut(self.pos) {
            *s = b;
        }
        self.pos += 1;
    }
    fn u32(&mut self, v: u32) {
        for b in v.to_le_bytes() {
            self.put(b);
        }
    }
    fn set(&mut self, at: usize, b: u8) {
        if let Some(s) = self.buf.get_mut(at) {
            *s = b;
        }
    }
}

/// A command's size: request bytes after the command id, response bytes after the command id.
type Size = (usize, usize);

/// The CMSIS-DAP command processor (`DAP_Data` plus `DAP_ExecuteCommand`).
#[derive(Debug)]
pub struct Dap<'a> {
    info: Info<'a>,
    config: Config,
    abort: &'a AbortFlag,
    swd: Swd,
    debug_port: u8,
    retry_count: u32,
    match_retry: u32,
    match_mask: u32,
    queue: [[u8; PACKET_SIZE]; PACKET_COUNT],
    queue_len: [u8; PACKET_COUNT],
    queue_head: usize,
    queue_count: usize,
}

impl<'a> Dap<'a> {
    /// `DAP_Setup`: default settings (retry count 100, turnaround 1, no data phase, the default
    /// SWJ clock). The firmware configures its GPIOs (`DAP_SETUP`) itself.
    #[must_use]
    pub fn new(info: Info<'a>, config: Config, abort: &'a AbortFlag) -> Self {
        let mut dap = Self {
            info,
            config,
            abort,
            swd: Swd {
                fast: false,
                delay: 1,
                turnaround: 1,
                data_phase: false,
                idle_cycles: 0,
                timestamp: 0,
            },
            debug_port: PORT_DISABLED,
            retry_count: 100,
            match_retry: 0,
            match_mask: 0,
            queue: [[0; PACKET_SIZE]; PACKET_COUNT],
            queue_len: [0; PACKET_COUNT],
            queue_head: 0,
            queue_count: 0,
        };
        dap.set_clock_delay(config.default_swj_clock);
        dap
    }

    /// `DAP_Data.debug_port` is not [`PORT_DISABLED`]: a debugger is connected.
    #[must_use]
    pub fn connected(&self) -> bool {
        self.debug_port != PORT_DISABLED
    }

    /// `Set_Clock_Delay`: the delay iterations for an SWCLK frequency; at or above the fast-clock
    /// threshold no delay is inserted at all.
    fn set_clock_delay(&mut self, clock: u32) {
        let config = self.config;
        self.swd.set_clock(&config, clock);
    }

    /// `DAP_ExecuteCommand`: processes one request packet (a single command, or `ExecuteCommands`
    /// / `QueueCommands` with several) and writes its response. Returns the bytes consumed from
    /// `request` and the bytes produced in `response` (use a buffer of [`PACKET_SIZE`] bytes).
    ///
    /// A `QueueCommands` packet produces no response here: its commands run immediately, their
    /// `ExecuteCommands`-style response waits in the queue, and the transport sends the queued
    /// responses (see [`Dap::pop_queued`]) before the response of the next packet.
    pub fn execute(
        &mut self,
        io: &mut impl SwdIo,
        request: &[u8],
        response: &mut [u8],
    ) -> (usize, usize) {
        let Some(&id) = request.first() else {
            return (0, 0);
        };
        let (consumed, produced) = if id == ID_DAP_EXECUTE_COMMANDS {
            self.execute_commands(io, request, response)
        } else if id == ID_DAP_QUEUE_COMMANDS {
            self.queue_commands(io, request, response)
        } else {
            self.process(io, request, response)
        };
        (consumed.min(request.len()), produced.min(response.len()))
    }

    /// Takes the oldest response of a `QueueCommands` packet into `out` (cut to its size) and returns
    /// its length, or `None` when none is waiting. Call in a loop and send each one before the
    /// response of the packet just executed.
    pub fn pop_queued(&mut self, out: &mut [u8]) -> Option<usize> {
        if self.queue_count == 0 {
            return None;
        }
        let slot = self.queue_head;
        let len = usize::from(self.queue_len[slot]).min(out.len());
        out[..len].copy_from_slice(&self.queue[slot][..len]);
        self.queue_head = (slot + 1) % PACKET_COUNT;
        self.queue_count -= 1;
        Some(len)
    }

    /// How many `QueueCommands` responses wait in the queue.
    #[must_use]
    pub fn queued(&self) -> usize {
        self.queue_count
    }

    /// `ID_DAP_ExecuteCommands` of `DAP_ExecuteCommand`.
    fn execute_commands(
        &mut self,
        io: &mut impl SwdIo,
        request: &[u8],
        response: &mut [u8],
    ) -> Size {
        let cnt = request.get(1).copied().unwrap_or(0);
        let mut wr = Wr::new(response);
        wr.put(request[0]);
        wr.put(cnt);
        let mut ri = 2usize;
        let mut wi = 2usize;
        for _ in 0..cnt {
            if ri >= request.len() {
                break;
            }
            let rest = &request[ri..];
            let out = wr.buf.get_mut(wi..).unwrap_or(&mut []);
            let (c, p) = self.process(io, rest, out);
            ri += c;
            wi += p;
        }
        (ri, wi)
    }

    /// `QueueCommands`, `DAPLink` style: the packet is run as `ExecuteCommands` (response id 0x7F) at once
    /// and its response is parked in the queue.
    fn queue_commands(&mut self, io: &mut impl SwdIo, request: &[u8], response: &mut [u8]) -> Size {
        // The response of the packet itself stays empty; its answer goes through the queue.
        if self.queue_count == PACKET_COUNT {
            if let Some(r) = response.first_mut() {
                *r = ID_DAP_INVALID;
            }
            return (request.len(), 1);
        }
        let mut copy = [0u8; PACKET_SIZE];
        let n = request.len().min(PACKET_SIZE);
        copy[..n].copy_from_slice(&request[..n]);
        copy[0] = ID_DAP_EXECUTE_COMMANDS;
        let mut out = [0u8; PACKET_SIZE];
        let (consumed, produced) = self.execute_commands(io, &copy[..n], &mut out);
        let slot = (self.queue_head + self.queue_count) % PACKET_COUNT;
        let len = produced.min(PACKET_SIZE);
        self.queue[slot][..len].copy_from_slice(&out[..len]);
        self.queue_len[slot] = len as u8;
        self.queue_count += 1;
        (consumed, 0)
    }

    /// `DAP_ProcessCommand` (+ `DAP_ProcessVendorCommand` of `DAP_vendor.c`).
    fn process(&mut self, io: &mut impl SwdIo, request: &[u8], response: &mut [u8]) -> Size {
        let Some(&cmd) = request.first() else {
            return (0, 0);
        };
        let mut wr = Wr::new(response);
        wr.put(cmd);
        if (ID_DAP_VENDOR0..=ID_DAP_VENDOR31).contains(&cmd) {
            return (1, 1); // DAP_vendor.c: the id is echoed, nothing else
        }
        let req = &request[1..];
        let out = wr.buf.get_mut(1..).unwrap_or(&mut []);
        let (rc, pc) = match cmd {
            ID_DAP_INFO => {
                let n = self.cmd_info(at(req, 0) as u8, out);
                return (2, 2 + n);
            }
            ID_DAP_HOST_STATUS => Self::cmd_host_status(io, req, out),
            ID_DAP_CONNECT => self.cmd_connect(io, req, out),
            ID_DAP_DISCONNECT => self.cmd_disconnect(io, out),
            ID_DAP_DELAY => self.cmd_delay(io, req, out),
            ID_DAP_RESET_TARGET => Self::cmd_reset_target(io, out),
            ID_DAP_SWJ_PINS => self.cmd_swj_pins(io, req, out),
            ID_DAP_SWJ_CLOCK => self.cmd_swj_clock(req, out),
            ID_DAP_SWJ_SEQUENCE => self.cmd_swj_sequence(io, req, out),
            ID_DAP_SWD_CONFIGURE => self.cmd_swd_configure(req, out),
            ID_DAP_SWD_SEQUENCE => self.cmd_swd_sequence(io, req, out),
            ID_DAP_JTAG_SEQUENCE => Self::cmd_jtag_sequence(req, out),
            ID_DAP_JTAG_CONFIGURE => {
                // DAP_JTAG == 0: the device count only sizes the request.
                put0(out, DAP_ERROR);
                (at(req, 0) as usize + 1, 1)
            }
            ID_DAP_JTAG_IDCODE => {
                put0(out, DAP_ERROR);
                (1, 1)
            }
            ID_DAP_TRANSFER_CONFIGURE => self.cmd_transfer_configure(req, out),
            ID_DAP_TRANSFER => self.cmd_transfer(io, req, out),
            ID_DAP_TRANSFER_BLOCK => self.cmd_transfer_block(io, req, out),
            ID_DAP_WRITE_ABORT => self.cmd_write_abort(io, req, out),
            _ => {
                put0(response, ID_DAP_INVALID);
                return (1, 1);
            }
        };
        (1 + rc, 1 + pc)
    }

    /// `DAP_Info`: writes the info data after `[len]` (so at `out[1..]`) and the length at `out[0]`.
    fn cmd_info(&self, id: u8, out: &mut [u8]) -> usize {
        let mut wr = Wr::new(out);
        wr.put(0);
        let c = &self.config;
        let i = &self.info;
        let n = match id {
            INFO_VENDOR => put_str(&mut wr, i.vendor),
            INFO_PRODUCT => put_str(&mut wr, i.product),
            INFO_SER_NUM => put_str(&mut wr, i.serial),
            INFO_DAP_FW_VER => put_str(&mut wr, PROTOCOL_VERSION),
            INFO_DEVICE_VENDOR => put_str(&mut wr, i.device_vendor),
            INFO_DEVICE_NAME => put_str(&mut wr, i.device_name),
            INFO_BOARD_VENDOR => put_str(&mut wr, i.board_vendor),
            INFO_BOARD_NAME => put_str(&mut wr, i.board_name),
            INFO_PRODUCT_FW_VER => put_str(&mut wr, i.product_fw_version),
            INFO_CAPABILITIES => {
                // SWD (bit 0), atomic commands (bit 4), timestamp (bit 5 when it has a clock).
                let caps = 1u8 | 1 << 4 | if c.timestamp_clock != 0 { 1 << 5 } else { 0 };
                wr.put(caps);
                wr.put(0);
                2
            }
            INFO_TIMESTAMP_CLOCK if c.timestamp_clock != 0 => {
                wr.u32(c.timestamp_clock);
                4
            }
            INFO_PACKET_SIZE => {
                wr.put(PACKET_SIZE as u8);
                wr.put((PACKET_SIZE >> 8) as u8);
                2
            }
            INFO_PACKET_COUNT => {
                wr.put(PACKET_COUNT as u8);
                1
            }
            // UART / SWO buffer sizes and unknown ids: length 0 (no UART, no SWO).
            _ => 0,
        };
        wr.set(0, n as u8);
        n
    }

    /// `DAP_HostStatus`.
    fn cmd_host_status(io: &mut impl SwdIo, req: &[u8], out: &mut [u8]) -> Size {
        let on = at(req, 1) & 1 != 0;
        match at(req, 0) {
            0 => io.led_connected(on),
            1 => io.led_running(on),
            _ => {
                put0(out, DAP_ERROR);
                return (2, 1);
            }
        }
        put0(out, DAP_OK);
        (2, 1)
    }

    /// `DAP_Connect`.
    fn cmd_connect(&mut self, io: &mut impl SwdIo, req: &[u8], out: &mut [u8]) -> Size {
        let mut port = at(req, 0) as u8;
        if port == PORT_AUTODETECT {
            port = PORT_SWD; // DAP_DEFAULT_PORT
        }
        if port == PORT_SWD {
            self.debug_port = PORT_SWD;
            io.port_setup();
        } else {
            // Like DAP.c, an unsupported port leaves `debug_port` alone and answers "disabled".
            port = PORT_DISABLED;
        }
        put0(out, port);
        (1, 1)
    }

    /// `DAP_Disconnect`.
    fn cmd_disconnect(&mut self, io: &mut impl SwdIo, out: &mut [u8]) -> Size {
        self.debug_port = PORT_DISABLED;
        io.port_off();
        put0(out, DAP_OK);
        (0, 1)
    }

    /// `DAP_Delay`: microseconds.
    fn cmd_delay(&self, io: &mut impl SwdIo, req: &[u8], out: &mut [u8]) -> Size {
        let c = &self.config;
        let per_us = (c.cpu_clock / 1_000_000).div_ceil(c.delay_slow_cycles);
        let iterations = le16(req, 0) * per_us;
        if iterations != 0 {
            io.delay(iterations);
        }
        put0(out, DAP_OK);
        (2, 1)
    }

    /// `DAP_ResetTarget`: `[status, execute]`, execute = `RESET_TARGET()`.
    fn cmd_reset_target(io: &mut impl SwdIo, out: &mut [u8]) -> Size {
        let executed = io.reset_target();
        let mut wr = Wr::new(out);
        wr.put(DAP_OK);
        wr.put(u8::from(executed));
        (0, 2)
    }

    /// `DAP_SWJ_Pins`: SWCLK, SWDIO and nRESET (TDI / TDO / nTRST do not exist: written nowhere, read 0).
    fn cmd_swj_pins(&self, io: &mut impl SwdIo, req: &[u8], out: &mut [u8]) -> Size {
        let value = at(req, 0);
        let select = at(req, 1);
        let mut wait = le32(req, 2);
        let sel = |bit: u32| select & (1 << bit) != 0;
        let val = |bit: u32| (value >> bit) & 1 != 0;

        if sel(SWJ_SWCLK_TCK) {
            io.swclk_write(val(SWJ_SWCLK_TCK));
        }
        if sel(SWJ_SWDIO_TMS) {
            io.swdio_write(val(SWJ_SWDIO_TMS));
        }
        if sel(SWJ_NRESET) {
            io.nreset_write(val(SWJ_NRESET));
        }

        if wait != 0 {
            let clk = self.config.timestamp_clock;
            if clk != 0 {
                wait = wait.min(3_000_000);
                if clk >= 1_000_000 {
                    wait = wait.wrapping_mul(clk / 1_000_000);
                } else {
                    wait /= 1_000_000 / clk;
                }
            } else {
                wait = 1;
            }
            let start = io.timestamp();
            loop {
                let matched = (!sel(SWJ_SWCLK_TCK) || val(SWJ_SWCLK_TCK) == io.swclk_read())
                    && (!sel(SWJ_SWDIO_TMS) || val(SWJ_SWDIO_TMS) == io.swdio_read())
                    && (!sel(SWJ_TDI) || !val(SWJ_TDI))
                    && (!sel(SWJ_NTRST) || !val(SWJ_NTRST))
                    && (!sel(SWJ_NRESET) || val(SWJ_NRESET) == io.nreset_read());
                if matched || io.timestamp().wrapping_sub(start) >= wait {
                    break;
                }
            }
        }

        let pins = u8::from(io.swclk_read()) << SWJ_SWCLK_TCK
            | u8::from(io.swdio_read()) << SWJ_SWDIO_TMS
            | u8::from(io.nreset_read()) << SWJ_NRESET;
        put0(out, pins);
        (6, 1)
    }

    /// `DAP_SWJ_Clock`.
    fn cmd_swj_clock(&mut self, req: &[u8], out: &mut [u8]) -> Size {
        let clock = le32(req, 0);
        if clock == 0 {
            put0(out, DAP_ERROR);
        } else {
            self.set_clock_delay(clock);
            put0(out, DAP_OK);
        }
        (4, 1)
    }

    /// `DAP_SWJ_Sequence`.
    fn cmd_swj_sequence(&self, io: &mut impl SwdIo, req: &[u8], out: &mut [u8]) -> Size {
        let mut count = at(req, 0);
        if count == 0 {
            count = 256;
        }
        self.swd
            .swj_sequence(io, count, req.get(1..).unwrap_or(&[]));
        put0(out, DAP_OK);
        (((count + 7) >> 3) as usize + 1, 1)
    }

    /// `DAP_SWD_Configure`.
    fn cmd_swd_configure(&mut self, req: &[u8], out: &mut [u8]) -> Size {
        let value = at(req, 0);
        self.swd.turnaround = (value & 3) + 1;
        self.swd.data_phase = value & 4 != 0;
        put0(out, DAP_OK);
        (1, 1)
    }

    /// `DAP_SWD_Sequence`.
    fn cmd_swd_sequence(&self, io: &mut impl SwdIo, req: &[u8], out: &mut [u8]) -> Size {
        put0(out, DAP_OK);
        let mut request_count = 1usize;
        let mut response_count = 1usize;
        let mut sequences = at(req, 0);
        while sequences != 0 {
            sequences -= 1;
            let info = at(req, request_count);
            request_count += 1;
            let mut count = info & SEQ_CLK;
            if count == 0 {
                count = 64;
            }
            let count = (count as usize).div_ceil(8);
            io.swdio_output(info & SEQ_DIN == 0);
            let tx = req.get(request_count..).unwrap_or(&[]);
            let rx = out.get_mut(response_count..).unwrap_or(&mut []);
            self.swd.swd_sequence(io, info, tx, rx);
            if sequences == 0 {
                io.swdio_output(true);
            }
            if info & SEQ_DIN != 0 {
                response_count += count;
            } else {
                request_count += count;
            }
        }
        (request_count, response_count)
    }

    /// `DAP_JTAG_Sequence` without JTAG: an error, but the request is still sized.
    fn cmd_jtag_sequence(req: &[u8], out: &mut [u8]) -> Size {
        put0(out, DAP_ERROR);
        let mut request_count = 1usize;
        let mut sequences = at(req, 0);
        while sequences != 0 {
            sequences -= 1;
            let info = at(req, request_count);
            let mut count = info & 0x3F;
            if count == 0 {
                count = 64;
            }
            request_count += (count as usize).div_ceil(8) + 1;
        }
        (request_count, 1)
    }

    /// `DAP_TransferConfigure`.
    fn cmd_transfer_configure(&mut self, req: &[u8], out: &mut [u8]) -> Size {
        self.swd.idle_cycles = at(req, 0);
        self.retry_count = le16(req, 1);
        self.match_retry = le16(req, 3);
        put0(out, DAP_OK);
        (5, 1)
    }

    /// One SWD transfer, repeated on WAIT (`while (WAIT && retry-- && !abort)`).
    fn xfer(&mut self, io: &mut impl SwdIo, request: u32, data: &mut u32) -> u32 {
        let mut retry = self.retry_count;
        loop {
            let r = self.swd.transfer(io, request, data);
            if r != ACK_WAIT || retry == 0 || self.abort.is_set() {
                return r;
            }
            retry -= 1;
        }
    }

    /// `DAP_Dummy_Transfer` (no port connected) skips the requests; `DAP_SWD_Transfer` runs them.
    fn cmd_transfer(&mut self, io: &mut impl SwdIo, req: &[u8], out: &mut [u8]) -> Size {
        let mut rq = Rd::new(req);
        let mut wr = Wr::new(out);
        rq.skip(1); // DAP index
        let mut request_count = rq.u8();

        if self.debug_port != PORT_SWD {
            while request_count != 0 {
                request_count -= 1;
                skip_request(&mut rq);
            }
            wr.put(0);
            wr.put(0);
            return (rq.pos, 2);
        }

        wr.put(0);
        wr.put(0);
        self.abort.clear();
        let mut response_count = 0u32;
        let mut response_value = 0u32;
        let mut post_read = false;
        let mut check_write = false;
        let mut data = 0u32;
        let mut sink = 0u32;

        while request_count != 0 {
            request_count -= 1;
            let request_value = rq.u8();
            if request_value & TRANSFER_RNW != 0 {
                if post_read {
                    // Read previous AP data (and post the next AP read).
                    if request_value & (TRANSFER_APNDP | TRANSFER_MATCH_VALUE) == TRANSFER_APNDP {
                        response_value = self.xfer(io, request_value, &mut data);
                    } else {
                        response_value = self.xfer(io, DP_RDBUFF | TRANSFER_RNW, &mut data);
                        post_read = false;
                    }
                    if response_value != ACK_OK {
                        break;
                    }
                    wr.u32(data);
                    if post_read && request_value & TRANSFER_TIMESTAMP != 0 {
                        wr.u32(self.swd.timestamp);
                    }
                }
                if request_value & TRANSFER_MATCH_VALUE != 0 {
                    let match_value = rq.u32();
                    let mut match_retry = self.match_retry;
                    if request_value & TRANSFER_APNDP != 0 {
                        // Post the AP read.
                        response_value = self.xfer(io, request_value, &mut sink);
                        if response_value != ACK_OK {
                            break;
                        }
                    }
                    loop {
                        response_value = self.xfer(io, request_value, &mut data);
                        if response_value != ACK_OK {
                            break;
                        }
                        if data & self.match_mask == match_value
                            || match_retry == 0
                            || self.abort.is_set()
                        {
                            break;
                        }
                        match_retry -= 1;
                    }
                    if data & self.match_mask != match_value {
                        response_value |= ACK_MISMATCH;
                    }
                    if response_value != ACK_OK {
                        break;
                    }
                } else if request_value & TRANSFER_APNDP != 0 {
                    if !post_read {
                        // Post the AP read.
                        response_value = self.xfer(io, request_value, &mut sink);
                        if response_value != ACK_OK {
                            break;
                        }
                        if request_value & TRANSFER_TIMESTAMP != 0 {
                            wr.u32(self.swd.timestamp);
                        }
                        post_read = true;
                    }
                } else {
                    // Read a DP register.
                    response_value = self.xfer(io, request_value, &mut data);
                    if response_value != ACK_OK {
                        break;
                    }
                    if request_value & TRANSFER_TIMESTAMP != 0 {
                        wr.u32(self.swd.timestamp);
                    }
                    wr.u32(data);
                }
                check_write = false;
            } else {
                if post_read {
                    response_value = self.xfer(io, DP_RDBUFF | TRANSFER_RNW, &mut data);
                    if response_value != ACK_OK {
                        break;
                    }
                    wr.u32(data);
                    post_read = false;
                }
                data = rq.u32();
                if request_value & TRANSFER_MATCH_MASK != 0 {
                    self.match_mask = data;
                    response_value = ACK_OK;
                } else {
                    response_value = self.xfer(io, request_value, &mut data);
                    if response_value != ACK_OK {
                        break;
                    }
                    if request_value & TRANSFER_TIMESTAMP != 0 {
                        wr.u32(self.swd.timestamp);
                    }
                    check_write = true;
                }
            }
            response_count += 1;
            if self.abort.is_set() {
                break;
            }
        }

        // Process canceled requests.
        while request_count != 0 {
            request_count -= 1;
            skip_request(&mut rq);
        }

        if response_value == ACK_OK {
            if post_read {
                response_value = self.xfer(io, DP_RDBUFF | TRANSFER_RNW, &mut data);
                if response_value == ACK_OK {
                    wr.u32(data);
                }
            } else if check_write {
                response_value = self.xfer(io, DP_RDBUFF | TRANSFER_RNW, &mut sink);
            }
        }

        wr.set(0, response_count as u8);
        wr.set(1, response_value as u8);
        (rq.pos, wr.pos)
    }

    /// `DAP_TransferBlock` (`DAP_SWD_TransferBlock`; without a port: an empty answer).
    fn cmd_transfer_block(&mut self, io: &mut impl SwdIo, req: &[u8], out: &mut [u8]) -> Size {
        let count = le16(req, 1);
        let request_byte = at(req, 3);
        let mut wr = Wr::new(out);
        wr.put(0);
        wr.put(0);
        wr.put(0);

        let mut response_count = 0u32;
        let mut response_value = 0u32;
        if self.debug_port == PORT_SWD {
            self.abort.clear();
            let mut data = 0u32;
            let mut sink = 0u32;
            'end: {
                if count == 0 {
                    break 'end;
                }
                let mut request_value = request_byte;
                if request_value & TRANSFER_RNW != 0 {
                    if request_value & TRANSFER_APNDP != 0 {
                        // Post the AP read.
                        response_value = self.xfer(io, request_value, &mut sink);
                        if response_value != ACK_OK {
                            break 'end;
                        }
                    }
                    let mut left = count;
                    while left != 0 {
                        left -= 1;
                        if left == 0 && request_value & TRANSFER_APNDP != 0 {
                            // The last AP read comes from RDBUFF.
                            request_value = DP_RDBUFF | TRANSFER_RNW;
                        }
                        response_value = self.xfer(io, request_value, &mut data);
                        if response_value != ACK_OK {
                            break 'end;
                        }
                        wr.u32(data);
                        response_count += 1;
                    }
                } else {
                    let mut off = 4usize;
                    for _ in 0..count {
                        data = le32(req, off);
                        off += 4;
                        response_value = self.xfer(io, request_value, &mut data);
                        if response_value != ACK_OK {
                            break 'end;
                        }
                        response_count += 1;
                    }
                    // Check the last write.
                    response_value = self.xfer(io, DP_RDBUFF | TRANSFER_RNW, &mut sink);
                }
            }
        }
        wr.set(0, response_count as u8);
        wr.set(1, (response_count >> 8) as u8);
        wr.set(2, response_value as u8);

        let consumed = if request_byte & TRANSFER_RNW != 0 {
            4
        } else {
            4 + count as usize * 4
        };
        (consumed, wr.pos)
    }

    /// `DAP_WriteAbort`: writes the DP ABORT register.
    fn cmd_write_abort(&mut self, io: &mut impl SwdIo, req: &[u8], out: &mut [u8]) -> Size {
        if self.debug_port == PORT_SWD {
            let mut data = le32(req, 1);
            self.swd.transfer(io, DP_ABORT, &mut data);
            put0(out, DAP_OK);
        } else {
            put0(out, DAP_ERROR);
        }
        (5, 1)
    }
}

/// `*response = value`.
fn put0(out: &mut [u8], value: u8) {
    if let Some(b) = out.first_mut() {
        *b = value;
    }
}

/// A NUL-terminated string as the `DAP_GetXxxString` functions return it (length includes the NUL);
/// an empty string is length 0. Cut so the whole `Info` response fits one packet.
fn put_str(wr: &mut Wr<'_>, s: &str) -> usize {
    if s.is_empty() {
        return 0;
    }
    let bytes = &s.as_bytes()[..s.len().min(PACKET_SIZE - 4)];
    for &b in bytes {
        wr.put(b);
    }
    wr.put(0);
    bytes.len() + 1
}

/// Skips one canceled / dummy transfer request.
fn skip_request(rq: &mut Rd<'_>) {
    let value = rq.u8();
    if value & TRANSFER_RNW != 0 {
        if value & TRANSFER_MATCH_VALUE != 0 {
            rq.skip(4);
        }
    } else {
        rq.skip(4);
    }
}
