//! The menu's PC status line (`dm_pcbar`): a pictogram per thing the PC does with the Mate right
//! now, with a short number where it says something new. Each vendor request counts for its
//! activity for [`ACT_MS`]; the pictograms and colours are the UI's (`dm-ui`), the table in
//! `docs/USAGE.md` "Getting around".

use crate::remote::req;
use crate::target::FixedStr;
use core::fmt::Write as _;

/// What a vendor request is about (`dm_pcact_kind_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcAct {
    /// Reads the state: status, measurements, graph, port view, diagnostics.
    Poll,
    /// The Mate's own screen from the PC: screenshot, wheel / button, page, pattern.
    Screen,
    /// Reads the target's UART output (scrollback).
    Log,
    /// Sends text to the target's UART.
    Type,
    /// Changes a setting: port, mode, baud, pull-ups, backlight, statistics reset.
    Set,
    /// Works the bus: I2C transactions, the emulated device, an IO output.
    Bus,
    /// The logic analyzer: arm, read the capture.
    La,
    /// The board in the socket: probe, pin state (over SWD, by the Mate).
    Board,
    /// A firmware update.
    Ota,
    /// Reads or erases the crash record.
    Crash,
}

/// Activities, in the line's order.
pub const ACTS: [PcAct; 10] = [
    PcAct::Poll,
    PcAct::Screen,
    PcAct::Log,
    PcAct::Type,
    PcAct::Set,
    PcAct::Bus,
    PcAct::La,
    PcAct::Board,
    PcAct::Ota,
    PcAct::Crash,
];

/// How long a request's activity shows, ms (`DM_PCACT_MS`).
pub const ACT_MS: u32 = 3000;

/// The activity of a request with `w_value` (`dm_pcact_classify`); `None` for the sample stream
/// (it has its own pictogram).
#[must_use]
pub fn classify(request: u8, w_value: u16) -> Option<PcAct> {
    // the requests that both read and change: what their wValue asks for
    let sets = match request {
        req::PORT | req::PULLUP => w_value != 0xFFFF,
        req::BACKLIGHT => w_value != 0,
        req::AUTOBAUD => w_value == 1,
        req::SET_TARGET
        | req::SET_BAUD
        | req::RESET_STATS
        | req::BOOTLOADER
        | req::LOOPBACK
        | req::COMP => true,
        _ => false,
    };
    if sets {
        return Some(PcAct::Set);
    }
    Some(match request {
        req::SCREENSHOT
        | req::SCREEN_READ
        | req::INPUT
        | req::SET_VIEW
        | req::PATTERN
        | req::SET_CORNER => PcAct::Screen,
        req::GET_MONITOR | req::LOG => PcAct::Log,
        req::UART_TX => PcAct::Type,
        req::I2C | req::I2C_RESULT | req::IO_OUT | req::EMU => PcAct::Bus,
        req::LA | req::LA_READ => PcAct::La,
        // the board's and the core dump's summaries are part of every status poll (the Web UI
        // asks for them each second): only a probe, an erase, a crash test count
        req::TARGET if w_value != 1 => PcAct::Poll,
        req::COREDUMP if w_value == 0 => PcAct::Poll,
        req::TARGET | req::PINS => PcAct::Board,
        req::OTA => PcAct::Ota,
        req::COREDUMP | req::COREDUMP_READ => PcAct::Crash,
        // the client hello has its own icon: a heartbeat is no activity
        req::STREAM | req::CLIENT => return None,
        // status, version, sampler, heap, statistics, graph, port view, diagnostics, and the
        // reads of port / pull-ups / backlight / autobaud
        _ => PcAct::Poll,
    })
}

/// When each activity was last seen (`dm_pcact_t`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Activity {
    seen: [bool; ACTS.len()],
    last_ms: [u32; ACTS.len()],
}

impl Activity {
    /// Nothing seen yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            seen: [false; ACTS.len()],
            last_ms: [0; ACTS.len()],
        }
    }

    /// A request of activity `act` at `now_ms`.
    pub fn note(&mut self, act: PcAct, now_ms: u32) {
        let i = act as usize;
        self.last_ms[i] = now_ms;
        self.seen[i] = true;
    }

    /// Bit `1 << act` for each activity in the last [`ACT_MS`] (the clock may wrap).
    #[must_use]
    pub fn recent(&self, now_ms: u32) -> u32 {
        (0..ACTS.len())
            .filter(|&i| self.seen[i] && now_ms.wrapping_sub(self.last_ms[i]) < ACT_MS)
            .fold(0, |m, i| m | 1 << i)
    }
}

/// Throughput window, ms (`DM_RATE_WINDOW_MS`).
pub const RATE_WINDOW_MS: u32 = 1000;

/// The throughput of a running byte count over [`RATE_WINDOW_MS`] windows (`dm_rate_t`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Rate {
    started: bool,
    t0_ms: u32,
    b0: u32,
    bps: u32,
}

impl Rate {
    /// No sample yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            started: false,
            t0_ms: 0,
            b0: 0,
            bps: 0,
        }
    }

    /// Feeds the running `total` (may wrap) at `now_ms`; the bytes per second of the last full
    /// window (`dm_rate_step`).
    pub fn step(&mut self, now_ms: u32, total: u32) -> u32 {
        if !self.started {
            self.started = true;
            self.t0_ms = now_ms;
            self.b0 = total;
            return self.bps;
        }
        let dt = now_ms.wrapping_sub(self.t0_ms);
        if dt >= RATE_WINDOW_MS {
            self.bps = (u64::from(total.wrapping_sub(self.b0)) * 1000 / u64::from(dt)) as u32;
            self.t0_ms = now_ms;
            self.b0 = total;
        }
        self.bps
    }
}

/// What the line shows (`dm_pcbar_t`).
#[derive(Clone, Copy, Debug, Default)]
pub struct PcBar {
    /// The UART bridge's serial port open on the PC (DTR).
    pub cdc_open: bool,
    /// [`Activity::recent`].
    pub acts: u32,
    /// 0..=100 while an update runs (more is shown as 100), else `None`.
    pub ota_percent: Option<u32>,
    /// The raw sample stream runs.
    pub stream: bool,
    /// A debugger uses the SWD probe.
    pub swd: bool,
    /// Its throughput, bytes per second.
    pub swd_bps: u32,
}

/// A pictogram of the line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Symbol {
    /// The serial port is open.
    Usb,
    /// An activity.
    Act(PcAct),
    /// The sample stream.
    Stream,
    /// The SWD probe.
    Swd,
}

/// One piece of the line: a pictogram and its number ("" when none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    /// The pictogram.
    pub symbol: Symbol,
    /// "47 %", "140 KiB/s" or empty.
    pub number: FixedStr<12>,
}

/// Pieces of a line at most: the port, every activity, stream and SWD.
pub const PIECES: usize = 2 + ACTS.len() + 1;

impl PcBar {
    /// The line's pieces in their fixed order (`dm_pcbar_text`): serial port, the activities in
    /// [`ACTS`] order, stream, SWD; none when the PC does nothing. An update shows its progress
    /// while it runs (also between its requests), SWD its throughput from 1 KiB/s.
    #[must_use]
    pub fn pieces(&self) -> ([Piece; PIECES], usize) {
        let empty = Piece {
            symbol: Symbol::Usb,
            number: FixedStr::new(),
        };
        let mut out = [empty; PIECES];
        let mut n = 0;
        let mut push = |symbol: Symbol, number: FixedStr<12>| {
            out[n] = Piece { symbol, number };
            n += 1;
        };
        if self.cdc_open {
            push(Symbol::Usb, FixedStr::new());
        }
        for (i, &act) in ACTS.iter().enumerate() {
            let mut on = self.acts >> i & 1 != 0;
            let mut num = FixedStr::new();
            if act == PcAct::Ota
                && let Some(p) = self.ota_percent
            {
                on = true;
                let _ = write!(num, "{} %", p.min(100));
            }
            if on {
                push(Symbol::Act(act), num);
            }
        }
        if self.stream {
            push(Symbol::Stream, FixedStr::new());
        }
        if self.swd {
            let mut num = FixedStr::new();
            if self.swd_bps >= 1024 {
                let _ = write!(num, "{} KiB/s", self.swd_bps / 1024);
            }
            push(Symbol::Swd, num);
        }
        (out, n)
    }
}
