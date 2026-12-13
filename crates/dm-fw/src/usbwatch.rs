//! USB stall watch: self-repair for a hang seen on HW (2026-12-08) where the device stayed
//! enumerated but no control request was answered any more (not even the CDC's 1200 Bd touch),
//! the executor still running (the watchdog fed). It happened a few seconds after a boot with the
//! host busy (OTA, `OpenOCD`, port changes); a replug cured it.
//!
//! All OUT endpoints share one RX FIFO, which the OTG core's DMA empties into the endpoints'
//! buffers (buffer DMA mode, vendor/embassy-usb-synopsys-otg) while an endpoint is armed. A
//! SETUP is always taken into the FIFO but reaches memory only while EP0 OUT is armed: one that
//! the driver never lets through holds RXFLVL raised. If RXFLVL stays raised for [`STALL_MS`], or
//! the control pipe stops taking SETUPs, the OTG registers are recorded in RTC memory (kept over a
//! software reset, `DIAG` returns them; GRXSTSR names the endpoint of the packet at the head) and
//! the Mate restarts — the host sees a replug, as a person would do.

use core::sync::atomic::{AtomicU32, Ordering};

use embassy_time::{Duration, Instant, Timer};

/// RXFLVL raised this long: the USB is not being serviced (a 64 KB flash erase with interrupts off
/// takes well under a second).
const STALL_MS: u64 = 2000;
const POLL_MS: u64 = 100;
/// The control pipe this long in one stage of a transfer: the host left it (see [`task`]).
const MID_MS: u64 = 3000;
/// The OTG core's registers (ESP32-S3 `USB0`).
const OTG: usize = 0x6008_0000;
/// Offsets recorded: GINTSTS, GINTMSK, GRXSTSR, GAHBCFG, DCTL, DSTS, DIEPCTL0, DIEPINT0,
/// DOEPCTL0, DOEPINT0, DOEPTSIZ0, DAINTMSK.
const REGS: [usize; 12] = [
    0x014, 0x018, 0x01C, 0x008, 0x804, 0x808, 0x900, 0x908, 0xB00, 0xB08, 0xB10, 0x81C,
];
const MAGIC: u32 = 0x5553_4257; // "USBW"
const GINTSTS_RXFLVL: u32 = 1 << 4;

/// Vendor requests handled (`usb::note_request`).
pub static REQUESTS: AtomicU32 = AtomicU32::new(0);

/// SETUP packets kept (the driver's `SETUP_LOG`), two words each.
const SETUPS: usize = embassy_usb_synopsys_otg::SETUP_LOG_LEN;
/// Words of a record.
pub const RECORD_WORDS: usize = 4 + REGS.len() + 2 * SETUPS;

/// [magic, requests, SETUPs received << 16 | taken, stalls | wait << 8 | bus events << 16, the
/// registers…, the last SETUPs oldest first (bmRequestType, bRequest, wValue | wIndex, wLength)]
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut RECORD: [u32; RECORD_WORDS] = [0; RECORD_WORDS];

fn reg(off: usize) -> u32 {
    // SAFETY: a read of an OTG core register (no read side effects for these: GRXSTSR is the
    // non-popping status read).
    unsafe { ((OTG + off) as *const u32).read_volatile() }
}

/// The last stall's record (zeros if none since power-on), for `DIAG`.
pub fn record() -> [u32; RECORD_WORDS] {
    // SAFETY: written only by `task` right before a reset; plain u32 reads.
    let r = unsafe { core::ptr::addr_of!(RECORD).read_volatile() };
    if r[0] == MAGIC { r } else { [0; RECORD_WORDS] }
}

/// Polls the OTG interrupt status; on a stall, records and restarts.
#[embassy_executor::task]
pub async fn task() -> ! {
    let mut since: Option<Instant> = None;
    let mut taken_seen = u32::MAX;
    let mut phase_seen = u32::MAX;
    loop {
        Timer::after(Duration::from_millis(POLL_MS)).await;
        // a SETUP the control pipe has not taken (stuck in another wait), or a packet nobody
        // drains from the FIFO. "Received" counts SETUP packets, and a host may repeat one within
        // a transfer (a lost ACK; the core's STUPCNT allows three): the pipe takes it once, the
        // two counts stay one apart for good. So a SETUP is pending only while the pipe takes none
        // — with requests still served, a difference alone reset the Mate in the middle of OTAs
        // (3 times in 20, found on HW: usbmon showed EP0 answering until the reset).
        //
        // Or the pipe in the middle of a transfer (data out / in, status, accept) with nothing
        // moving: a host that gave a control IN transfer up halfway (its process killed during
        // `dmctl screenshot`) left the OTG core deaf — no SETUP reached the FIFO any more, not even
        // after a bus reset ("device not accepting address"), with TinyUSB (the C firmware) just
        // the same. A transfer takes milliseconds; [`MID_MS`] of one is a host that left.
        let c = &embassy_usb_synopsys_otg::CONTROL_DEBUG;
        let taken = c[1].load(Ordering::Relaxed);
        let phase = c[2].load(Ordering::Relaxed);
        let moving = taken != taken_seen || phase != phase_seen;
        taken_seen = taken;
        phase_seen = phase;
        let pending = !moving && c[0].load(Ordering::Relaxed) != taken;
        let mid = !moving && (2..=5).contains(&phase);
        if !pending && !mid && reg(0x014) & GINTSTS_RXFLVL == 0 {
            since = None;
            continue;
        }
        let t = *since.get_or_insert_with(Instant::now);
        let limit = if mid { MID_MS } else { STALL_MS };
        if t.elapsed() < Duration::from_millis(limit) {
            continue;
        }
        let mut r = [0u32; RECORD_WORDS];
        let prev = record();
        r[0] = MAGIC;
        let c = &embassy_usb_synopsys_otg::CONTROL_DEBUG;
        // requests, SETUPs received / taken (16 bits each), the pipe's wait, bus events
        r[1] = REQUESTS.load(Ordering::Relaxed);
        r[2] =
            (c[0].load(Ordering::Relaxed) & 0xFFFF) << 16 | (c[1].load(Ordering::Relaxed) & 0xFFFF);
        r[3] = (prev[3] + 1) & 0xFF
            | c[2].load(Ordering::Relaxed) << 8
            | c[3].load(Ordering::Relaxed) << 16;
        for (o, &off) in r[4..].iter_mut().zip(REGS.iter()) {
            *o = reg(off);
        }
        // the last SETUPs, oldest first: the one the pipe was in, and what came after
        let log = &embassy_usb_synopsys_otg::SETUP_LOG;
        let n = embassy_usb_synopsys_otg::SETUP_LOG_N.load(Ordering::Relaxed) as usize;
        for i in 0..SETUPS {
            let k = (n + i) % SETUPS;
            r[4 + REGS.len() + 2 * i] = log[2 * k].load(Ordering::Relaxed);
            r[4 + REGS.len() + 2 * i + 1] = log[2 * k + 1].load(Ordering::Relaxed);
        }
        // SAFETY: the only writer; a software reset follows.
        unsafe { core::ptr::addr_of_mut!(RECORD).write_volatile(r) };
        crate::usb::restart();
    }
}
