//! The target identification over SWD, hardware-independent — the logic of `probe_job()` in
//! `main/target.c` and the `TARGET` / `PINS` replies of `main/remote.c`.
//!
//! The firmware supplies the memory ([`Memory`], implemented over `dm_dap::Session`), this module
//! decides what to read and what it means: the Cortex-M core, the nRF52 FICR, where the running
//! application starts, the bootloader and firmware versions found by scanning flash with
//! [`Verscan`]. Everything the host sees as text is formatted here ([`text`], [`pins_text`]), byte
//! for byte as the C `snprintf`s.

use core::fmt::Write;
use core::future::Future;

use crate::nrfpins;
use crate::target::{FixedStr, UartInfo, Verscan, core_name, nrf52_app, nrf52_name};

/// Where nRF52 applications start without a `SoftDevice` (`SCAN_FROM`).
const SCAN_FROM: u32 = 0x0002_0000;
/// The end of the application scan, below the Adafruit bootloader (`SCAN_TO`).
const SCAN_TO: u32 = 0x000F_4000;
/// The Adafruit bootloader: up to the end of flash (`BL_FROM`).
const BL_FROM: u32 = SCAN_TO;
/// Bytes per scan read (15 words, one 64-byte DAP packet's worth, as the C probe).
const CHUNK_WORDS: usize = 15;

/// Read access to the target's memory, plus the two hooks the scan needs to be polite.
pub trait Memory {
    /// One 32-bit word, `None` on any error.
    fn read32(&mut self, addr: u32) -> Option<u32>;
    /// `out.len()` words from `addr`; `false` on any error.
    fn read_block(&mut self, addr: u32, out: &mut [u32]) -> bool;
    /// A debugger wants the probe (`dap_host_waiting()`): the scan stops at once.
    fn host_waiting(&mut self) -> bool;
    /// A point where other tasks may run (awaited before every scan read).
    fn pause(&mut self) -> impl Future<Output = ()>;
}

/// What one probe found (`target_info_t`'s SWD part).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Probe {
    /// The target answered on SWD.
    pub swd: bool,
    /// DP IDCODE.
    pub idcode: u32,
    /// SCB CPUID (0 if the memory is not readable).
    pub cpuid: u32,
    /// nRF52 FICR DEVICEID (0 if not an nRF52).
    pub deviceid: [u32; 2],
    /// Duration of the probe.
    pub probe_ms: u32,
    /// The host took the DAP during the flash scan (the probe is repeated later).
    pub interrupted: bool,
    /// `"nRF52840-QIAA, 1024 KB flash, 256 KB RAM"`, `"Cortex-M0+"`, …
    pub chip: FixedStr<63>,
    /// `"MeshCore v1.18.0-tth1a2b3c4"`, `"MeshCore"`, an FW-ID or empty.
    pub firmware: FixedStr<47>,
    /// `"UF2 0.11.0-10-g307cfeb"` (Adafruit nRF52 bootloader) or empty.
    pub bootloader: FixedStr<32>,
}

/// Reads the FICR words of an nRF52 (`INFO.PART` … `DEVICEID`): `None` unless all seven read.
fn ficr<M: Memory>(m: &mut M) -> Option<[u32; 7]> {
    Some([
        m.read32(0x1000_0100)?, // PART
        m.read32(0x1000_0104)?, // VARIANT
        m.read32(0x1000_0108)?, // PACKAGE
        m.read32(0x1000_010C)?, // RAM
        m.read32(0x1000_0110)?, // FLASH
        m.read32(0x1000_0060)?, // DEVICEID[0]
        m.read32(0x1000_0064)?, // DEVICEID[1]
    ])
}

/// Scans `[from, end)` in chunks into `vs` until `stop(vs)`; returns `Some(interrupted)`.
async fn scan<M: Memory>(
    m: &mut M,
    vs: &mut Verscan,
    from: u32,
    end: u32,
    done: fn(&Verscan) -> bool,
) -> bool {
    let mut words = [0u32; CHUNK_WORDS];
    let mut bytes = [0u8; CHUNK_WORDS * 4];
    let mut addr = from;
    while addr < end && !done(vs) {
        m.pause().await;
        if m.host_waiting() {
            return true;
        }
        let n = ((end - addr) as usize / 4).min(words.len());
        if n == 0 || !m.read_block(addr, &mut words[..n]) {
            break;
        }
        for (b, w) in bytes[..4 * n].chunks_exact_mut(4).zip(words) {
            b.copy_from_slice(&w.to_le_bytes());
        }
        vs.feed(&bytes[..4 * n]);
        addr = addr.saturating_add(bytes.len() as u32);
    }
    false
}

/// Port of `probe_job()` after the SWD connection: `idcode` is the DP IDCODE of the target that
/// answered, `mem_ok` whether its memory is readable (debug domain up, AP selected). Read-only.
/// `probe_ms` is left 0 for the caller to fill in.
pub async fn identify<M: Memory>(m: &mut M, idcode: u32, mem_ok: bool) -> Probe {
    let mut r = Probe {
        swd: true,
        idcode,
        ..Probe::default()
    };
    let cpuid = if mem_ok { m.read32(0xE000_ED00) } else { None };
    let Some(cpuid) = cpuid else {
        r.chip = FixedStr::from_bytes(b"SWD target (memory not readable, protected?)");
        return r;
    };
    r.cpuid = cpuid;
    let core = core_name(cpuid);
    let name = ficr(m)
        .and_then(|f| nrf52_name(f[0], f[1], f[2], f[3], f[4]).map(|n| (n, f[4], [f[5], f[6]])));
    let Some((name, flash_kb, deviceid)) = name else {
        r.chip = FixedStr::from_bytes(core.unwrap_or("unknown Cortex-M").as_bytes());
        return r;
    };
    r.chip = name;
    r.deviceid = deviceid;
    let flash_bytes = flash_kb * 1024;

    // The bootloader first (its region is small), then the firmware in the application flash;
    // each scan stops at the first version found or when the host wants the DAP.
    let mut vs = Verscan::new();
    let mut interrupted = scan(m, &mut vs, BL_FROM, flash_bytes, |v| {
        !v.bootloader.is_empty()
    })
    .await;
    r.bootloader = vs.bootloader;

    let mut vs = Verscan::new();
    // Only the application the MBR starts: without the MBR the image at 0x0 runs and an older
    // firmware it did not erase may still lie above it (not running).
    let from = match (m.read32(0x0), m.read32(0x3004), m.read32(0x3008)) {
        (Some(w0), Some(magic), Some(sd)) => nrf52_app(w0, magic, sd),
        _ => SCAN_FROM,
    };
    let end = if from == 0 {
        0
    } else {
        SCAN_TO.min(flash_bytes)
    };
    if !interrupted {
        interrupted = scan(m, &mut vs, from, end, Verscan::found).await;
    }
    r.firmware = vs.result();
    if from == 0 {
        r.firmware = FixedStr::from_bytes(b"own image at 0x0 (no MBR)");
    }
    r.interrupted = interrupted && !vs.found();
    r
}

/// `target_state_t`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum State {
    /// Nothing probed yet.
    #[default]
    Idle = 0,
    /// A probe is requested or running.
    Probing = 1,
    /// The last probe finished.
    Done = 2,
    /// The host was using the DAP: the probe is retried later.
    Busy = 3,
}

impl State {
    /// The word the `TARGET` reply uses.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Probing => "probing",
            Self::Done => "done",
            Self::Busy => "busy",
        }
    }
}

/// The board in the XIAO socket (`target_info_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Info {
    /// Probe state.
    pub state: State,
    /// The board draws current (> 100 µA).
    pub present: bool,
    /// The SWD part of the last probe.
    pub probe: Probe,
    /// What the UART said (ROM banner, bootloader, FW-ID).
    pub uart: UartInfo,
}

impl Info {
    /// Nothing known (`memset(&s_info, 0, …)`), usable in a `static`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: State::Idle,
            present: false,
            probe: Probe {
                swd: false,
                idcode: 0,
                cpuid: 0,
                deviceid: [0; 2],
                probe_ms: 0,
                interrupted: false,
                chip: FixedStr::new(),
                firmware: FixedStr::new(),
                bootloader: FixedStr::new(),
            },
            uart: UartInfo {
                chip: FixedStr::new(),
                firmware: FixedStr::new(),
                bootloader: FixedStr::new(),
            },
        }
    }
}

/// The reply buffer of `remote.c` (`s_buf[512]`): `snprintf` keeps 511 bytes.
const REPLY: usize = 511;

/// The `TARGET` reply: `key=value` lines, as `remote.c`'s `DM_REQ_TARGET` `snprintf`, cut to
/// `out` (and to 511 bytes). Returns the length.
pub fn text(t: &Info, out: &mut [u8]) -> usize {
    let mut s = FixedStr::<REPLY>::new();
    let p = &t.probe;
    let _ = write!(
        s,
        "state={}\npresent={}\nswd={}\nidcode={:08x}\ncpuid={:08x}\ndeviceid={:08x}{:08x}\n\
         chip={}\nfirmware={}\nbootloader={}\nuart_chip={}\nuart_firmware={}\n\
         uart_bootloader={}\nprobe_ms={}\n",
        t.state.name(),
        u8::from(t.present),
        u8::from(p.swd),
        p.idcode,
        p.cpuid,
        p.deviceid[1],
        p.deviceid[0],
        p.chip,
        p.firmware,
        p.bootloader,
        t.uart.chip,
        t.uart.firmware,
        t.uart.bootloader,
        p.probe_ms,
    );
    let n = s.len().min(out.len());
    out[..n].copy_from_slice(&s.as_bytes()[..n]);
    n
}

/// The `PINS` reply: `age_ms=<n>\n` and one line per pin ([`nrfpins::text`]), cut to `out` /
/// 511 bytes. Returns the length.
pub fn pins_text(pins: &[nrfpins::Pin; nrfpins::PINS], age_ms: u32, out: &mut [u8]) -> usize {
    let mut buf = [0u8; REPLY + 1];
    let mut head = FixedStr::<24>::new();
    let _ = writeln!(head, "age_ms={age_ms}");
    let n = head.len();
    buf[..n].copy_from_slice(head.as_bytes());
    let n = n + nrfpins::text(pins, &mut buf[n..]);
    let n = n.min(out.len());
    out[..n].copy_from_slice(&buf[..n]);
    n
}
