//! CMSIS-DAP v2 over the DAP interface's bulk endpoints (`0x03` / `0x83`) — the Rust counterpart of
//! `main/dap.c` + the GPIO part of `components/cmsis_dap/port/DAP_config.h`; the protocol is the
//! pure-Rust `dm-dap`.
//!
//! Each USB transfer is one DAP request; the response goes back as one IN transfer (after any
//! responses `QueueCommands` held back). The pins are bit-banged through the GPIO W1TS / W1TC
//! registers (bank 1: GPIO32+), as fast as the C port: SWCLK GPIO39, SWDIO GPIO40, nRESET GPIO47
//! (open drain with pull-up, released before it becomes an output — configuring it the other way
//! round pulled the target into reset at every boot in C).
//!
//! `DAP_TransferAbort` is only seen between requests here (C handled it in the USB callback while
//! a transfer ran); `OpenOCD` does not depend on it.

use dm_dap::{AbortFlag, Config, Dap, Info, PACKET_COUNT, PACKET_SIZE, SwdIo};
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Duration, Instant, Timer};
use embassy_usb::driver::{Endpoint, EndpointIn, EndpointOut};
use esp_hal::gpio::{DriveMode, Flex, InputConfig, Level, OutputConfig, Pull};
use esp_hal::peripherals::{GPIO, GPIO39, GPIO40, GPIO47};

use crate::target;
use crate::usb::{BulkPair, EpIn, EpOut};

const SWCLK: u32 = 1 << (39 - 32);
const SWDIO: u32 = 1 << (40 - 32);
const NRESET: u32 = 1 << (47 - 32);
/// `ID_DAP_TransferAbort`.
const ID_TRANSFER_ABORT: u8 = 0x07;

static ABORT: AbortFlag = AbortFlag::new();
/// A debugger is connected (the menu's gear icon).
pub static CONNECTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Bytes of DAP requests and responses so far (wraps): the menu's SWD throughput (C `dap_bytes`).
pub static BYTES: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// The host is idle once no DAP packet came for this long (and no debugger is connected): then
/// the target identification may use SWD (`target::run_jobs`).
const IDLE: Duration = Duration::from_secs(1);
/// How often the task looks at a pending job while the host's requests keep it waiting.
const JOB_POLL: Duration = Duration::from_millis(100);

/// The SWD pins; the `Flex` drivers keep the IO MUX configuration, the bits move through registers.
pub struct Pins {
    _swclk: Flex<'static>,
    _swdio: Flex<'static>,
    _nreset: Flex<'static>,
}

impl Pins {
    /// Pins as GPIOs with their inputs on (SWDIO is read, the others read back); SWCLK / SWDIO
    /// stay inputs until `port_setup`, nRESET is a released open drain.
    pub fn new(swclk: GPIO39<'static>, swdio: GPIO40<'static>, nreset: GPIO47<'static>) -> Self {
        let regs = GPIO::regs();
        // Outputs latched high before anything drives them.
        regs.out1_w1ts()
            .write(|w| unsafe { w.bits(SWCLK | SWDIO | NRESET) });
        let mut swclk = Flex::new(swclk);
        let mut swdio = Flex::new(swdio);
        let mut nreset = Flex::new(nreset);
        for p in [&mut swclk, &mut swdio] {
            p.apply_input_config(&InputConfig::default());
            p.set_input_enable(true);
            p.apply_output_config(&OutputConfig::default());
            p.set_level(Level::High);
            p.set_output_enable(false);
        }
        nreset.apply_input_config(&InputConfig::default().with_pull(Pull::Up));
        nreset.set_input_enable(true);
        nreset.apply_output_config(
            &OutputConfig::default()
                .with_drive_mode(DriveMode::OpenDrain)
                .with_pull(Pull::Up),
        );
        nreset.set_level(Level::High);
        nreset.set_output_enable(true);
        Self {
            _swclk: swclk,
            _swdio: swdio,
            _nreset: nreset,
        }
    }
}

#[inline(always)]
fn set(bits: u32) {
    GPIO::regs().out1_w1ts().write(|w| unsafe { w.bits(bits) });
}

#[inline(always)]
fn clr(bits: u32) {
    GPIO::regs().out1_w1tc().write(|w| unsafe { w.bits(bits) });
}

#[inline(always)]
fn level(bit: u32) -> bool {
    GPIO::regs().in1().read().bits() & bit != 0
}

impl SwdIo for Pins {
    #[inline(always)]
    fn port_setup(&mut self) {
        set(SWCLK | SWDIO | NRESET);
        GPIO::regs()
            .enable1_w1ts()
            .write(|w| unsafe { w.bits(SWCLK | SWDIO) });
    }
    #[inline(always)]
    fn port_off(&mut self) {
        GPIO::regs()
            .enable1_w1tc()
            .write(|w| unsafe { w.bits(SWCLK | SWDIO) });
        set(NRESET);
    }
    #[inline(always)]
    fn swclk_write(&mut self, high: bool) {
        if high { set(SWCLK) } else { clr(SWCLK) }
    }
    #[inline(always)]
    fn swclk_read(&mut self) -> bool {
        level(SWCLK)
    }
    #[inline(always)]
    fn swdio_write(&mut self, high: bool) {
        if high { set(SWDIO) } else { clr(SWDIO) }
    }
    #[inline(always)]
    fn swdio_read(&mut self) -> bool {
        level(SWDIO)
    }
    #[inline(always)]
    fn swdio_output(&mut self, enable: bool) {
        let regs = GPIO::regs();
        if enable {
            regs.enable1_w1ts().write(|w| unsafe { w.bits(SWDIO) });
        } else {
            regs.enable1_w1tc().write(|w| unsafe { w.bits(SWDIO) });
        }
    }
    #[inline(always)]
    fn nreset_write(&mut self, high: bool) {
        if high { set(NRESET) } else { clr(NRESET) }
    }
    #[inline(always)]
    fn nreset_read(&mut self) -> bool {
        level(NRESET)
    }
    #[inline(always)]
    fn delay(&mut self, iterations: u32) {
        for _ in 0..iterations {
            core::hint::spin_loop();
        }
    }
    #[inline(always)]
    fn timestamp(&mut self) -> u32 {
        xtensa_lx::timer::get_cycle_count()
    }
}

/// Requests waiting for the processor: `OpenOCD` keeps up to `PACKET_COUNT` in flight, and receiving
/// the next one while the previous response is still on the wire is what makes SWD fast.
static REQUESTS: Channel<CriticalSectionRawMutex, ([u8; PACKET_SIZE], usize), PACKET_COUNT> =
    Channel::new();

/// Starts the DAP: a receiver and a processor task on the given (core 1) executor.
pub fn start(
    spawner: Spawner,
    pins: Pins,
    ep: BulkPair,
    serial: &'static str,
    version: &'static str,
) {
    spawner.spawn(rx_task(ep.out).expect("spawned once"));
    spawner.spawn(task(pins, ep.inp, serial, version).expect("spawned once"));
}

/// Receives requests; `DAP_TransferAbort` acts at once instead of queueing behind the transfer.
#[embassy_executor::task]
async fn rx_task(mut ep: EpOut) -> ! {
    loop {
        let mut req = [0u8; PACKET_SIZE];
        let Ok(n) = ep.read(&mut req).await else {
            ep.wait_enabled().await; // not configured / bus reset
            continue;
        };
        if n == 0 {
            continue;
        }
        if req[0] == ID_TRANSFER_ABORT {
            ABORT.request();
            continue;
        }
        REQUESTS.send((req, n)).await;
    }
}

/// Executes requests and sends the responses.
#[embassy_executor::task]
async fn task(mut pins: Pins, mut ep: EpIn, serial: &'static str, version: &'static str) -> ! {
    let info = Info {
        vendor: "",
        product: "XIAO Debug Mate CMSIS-DAP",
        serial,
        product_fw_version: version,
        ..Info::default()
    };
    let mut dap = Dap::new(info, Config::default(), &ABORT);
    let mut resp = [0u8; PACKET_SIZE];
    let mut last_packet = Instant::now();
    loop {
        // While a job (the target identification) waits, a timer wakes the task to look at the
        // idle condition; otherwise only a request or a new job does, so that the hot path of a
        // busy host carries no timer.
        let next = if target::jobs_pending() {
            match select(REQUESTS.receive(), Timer::after(JOB_POLL)).await {
                Either::First(r) => Some(r),
                Either::Second(()) => None,
            }
        } else {
            match select(REQUESTS.receive(), target::JOB_WAKE.wait()).await {
                Either::First(r) => Some(r),
                Either::Second(()) => None,
            }
        };
        let Some((req, n)) = next else {
            if target::jobs_pending() && !dap.connected() && last_packet.elapsed() >= IDLE {
                // Exclusive: no packet is processed until the job is done or a request shows up
                // (the scans check `REQUESTS` between reads and give the line back at once).
                target::run_jobs(&mut pins, &|| !REQUESTS.is_empty()).await;
            }
            continue;
        };
        last_packet = Instant::now();
        let (_, len) = dap.execute(&mut pins, &req[..n], &mut resp);
        CONNECTED.store(dap.connected(), core::sync::atomic::Ordering::Relaxed);
        let mut queued = [0u8; PACKET_SIZE];
        let mut bytes = n + len;
        while let Some(q) = dap.pop_queued(&mut queued) {
            bytes += q;
            let _ = ep.write(&queued[..q]).await;
        }
        BYTES.fetch_add(bytes as u32, core::sync::atomic::Ordering::Relaxed);
        if len > 0 {
            let _ = ep.write(&resp[..len]).await;
        }
    }
}
