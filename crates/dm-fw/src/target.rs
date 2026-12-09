//! Identifying the board in the XIAO socket — the Rust counterpart of `main/target.c`.
//!
//! * **SWD probe** (read-only; the target is never written, its core is not halted): the DP
//!   IDCODE, the Cortex-M core, on an nRF52 the FICR and a scan of flash for the bootloader and
//!   firmware versions ([`dm_core::targetprobe::identify`]). Afterwards the debug power-up request
//!   is cleared (`Session::close`), because an nRF52 left powered draws about 1 mA more.
//! * **Pin state** of an nRF52840 XIAO ([`dm_core::nrfpins`]), read the same way on request.
//! * **UART**: the scrollback's new lines are fed to [`dm_core::target::uart_line`] (ESP ROM
//!   banner, ESP-IDF bootloader, `FW-ID:` lines).
//! * **Presence** from the measured current: a jump above 100 µA (a board was inserted) schedules a
//!   probe after it has booted, a drop below 20 µA forgets what was known. Also probed once after
//!   boot and on request (`TARGET` wValue 1).
//!
//! # The exclusive job
//!
//! SWD belongs to the DAP task on core 1 (`dap.rs`). The state machine below runs on core 0
//! ([`task`]) and only *requests* jobs through the atomic [`JOBS`]; the DAP task calls [`run_jobs`]
//! when the host has been idle for a second and no debugger is connected, so a probe is never
//! interleaved with `OpenOCD`. The result goes into [`STATE`], which EP0 reads. A probe that
//! cannot start within 20 s is withdrawn (state `busy`) and retried 5 s later; one the host
//! interrupts keeps what was known and is retried too.
//!
//! **Read-only, no nRESET**: like `target.c`, the probe only reads over SWD (it writes the debug
//! port's own registers and the MEM-AP's CSW / TAR, never target memory) and never pulls nRESET.

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use dm_core::nrfpins::{self, Pin};
use dm_core::target::uart_line;
use dm_core::targetprobe::{self, Info, Memory, Probe, State, identify};
use dm_dap::{Config, Session, SwdIo};
use embassy_executor::Spawner;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer};

use crate::{bridge, power};

/// Above this current a board is in the socket.
const PRESENT_A: f64 = 100e-6;
/// Below this it is gone (an empty socket reads about 0.5 µA).
const ABSENT_A: f64 = 20e-6;
/// Consecutive 250 ms ticks beyond a threshold.
const DEBOUNCE_TICKS: u32 = 4;
/// Let an inserted board boot before probing it.
const BOOT_SETTLE: Duration = Duration::from_millis(1500);
/// The first probe after the firmware's own boot.
const FIRST_PROBE: Duration = Duration::from_secs(3);
/// A probe the host keeps from running this long is withdrawn.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// Retry after `busy`.
const RETRY: Duration = Duration::from_secs(5);
/// SWCLK of the probe.
const SWD_HZ: u32 = 2_000_000;
/// Probe job bit of [`JOBS`].
const JOB_PROBE: u8 = 1;
/// Pin-read job bit of [`JOBS`].
const JOB_PINS: u8 = 2;
/// The task's tick.
const TICK: Duration = Duration::from_millis(250);

/// What the EP0 side reads, and the state machine writes.
struct Shared {
    info: Info,
    /// The last pin read and when.
    pins: Option<([Pin; nrfpins::PINS], Instant)>,
}

static STATE: Mutex<CriticalSectionRawMutex, RefCell<Shared>> = Mutex::new(RefCell::new(Shared {
    info: Info::new(),
    pins: None,
}));
/// Jobs waiting for the DAP task (`JOB_*` bits); cleared by whoever takes them.
static JOBS: AtomicU8 = AtomicU8::new(0);
/// Wakes the DAP task when a job is requested.
pub static JOB_WAKE: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// `TARGET` wValue 1: probe now.
static PROBE_REQ: AtomicBool = AtomicBool::new(false);
/// `PINS` wValue 1: read the pins.
static PINS_REQ: AtomicBool = AtomicBool::new(false);

/// Probe now (`TARGET` wValue 1); picked up by [`task`] within a tick.
pub fn request_probe() {
    PROBE_REQ.store(true, Ordering::Relaxed);
}

/// Read the nRF52840 pin state (`PINS` wValue 1); picked up by [`task`] within a tick.
pub fn request_pins() {
    PINS_REQ.store(true, Ordering::Relaxed);
}

/// What is known about the board in the socket.
pub fn get() -> Info {
    STATE.lock(|s| s.borrow().info)
}

/// The last pin read (the Board page's pins view).
pub fn pins() -> Option<[Pin; nrfpins::PINS]> {
    STATE.lock(|s| s.borrow().pins.map(|(p, _)| p))
}

/// The `PINS` reply into `out` (`age_ms=…` and a line per pin); 0 bytes if the pins were never
/// read (or the board is not an nRF52840 answering on SWD).
pub fn pins_text(out: &mut [u8]) -> usize {
    let pins = STATE.lock(|s| s.borrow().pins);
    match pins {
        Some((p, at)) => {
            let age = (Instant::now() - at).as_millis() as u32;
            targetprobe::pins_text(&p, age, out)
        }
        None => 0,
    }
}

/// A job is waiting for the DAP task (cheap enough for its idle loop).
pub fn jobs_pending() -> bool {
    JOBS.load(Ordering::Relaxed) != 0
}

fn request_job(bit: u8) {
    JOBS.fetch_or(bit, Ordering::AcqRel);
    JOB_WAKE.signal(());
}

/// Takes a job; `true` if it was waiting (and now is the caller's).
fn take_job(bit: u8) -> bool {
    JOBS.fetch_and(!bit, Ordering::AcqRel) & bit != 0
}

/// [`Memory`] over an SWD session: the DAP task's polite scan.
struct Mem<'a, 'b, IO: SwdIo> {
    session: &'a mut Session<'b, IO>,
    host_waiting: &'a dyn Fn() -> bool,
}

impl<IO: SwdIo> Memory for Mem<'_, '_, IO> {
    fn read32(&mut self, addr: u32) -> Option<u32> {
        self.session.read32(addr).ok()
    }
    fn read_block(&mut self, addr: u32, out: &mut [u32]) -> bool {
        self.session.read_block(addr, out).is_ok()
    }
    fn host_waiting(&mut self) -> bool {
        (self.host_waiting)()
    }
    async fn pause(&mut self) {
        // Lets the DAP's receiver run, so that a host request shows up in `host_waiting`.
        embassy_futures::yield_now().await;
    }
}

/// The DAP task's side: runs the requested jobs on the SWD pins. Call it only when the host is
/// idle and no debugger is connected; `host_waiting` tells the scans when a request arrived.
pub async fn run_jobs<IO: SwdIo>(io: &mut IO, host_waiting: &dyn Fn() -> bool) {
    if take_job(JOB_PROBE) {
        probe_job(io, host_waiting).await;
    }
    if take_job(JOB_PINS) {
        pins_job(io);
    }
}

async fn probe_job<IO: SwdIo>(io: &mut IO, host_waiting: &dyn Fn() -> bool) {
    let t0 = Instant::now();
    let mut session = Session::new(io, &Config::default(), SWD_HZ);
    let mut r = match session.connect() {
        Ok(idcode) => {
            let mem_ok = session.open_memory().is_ok();
            let mut mem = Mem {
                session: &mut session,
                host_waiting,
            };
            identify(&mut mem, idcode, mem_ok).await
        }
        Err(_) => Probe::default(),
    };
    session.close();
    r.probe_ms = (Instant::now() - t0).as_millis() as u32;
    STATE.lock(|s| {
        let mut s = s.borrow_mut();
        let same_board = s.info.probe.deviceid == r.deviceid;
        if r.interrupted && same_board {
            // The same board, the scan cut short by the host: keep what we knew, retry.
            s.info.state = State::Busy;
        } else {
            s.info.probe = r;
            s.info.state = if r.interrupted {
                State::Busy
            } else {
                State::Done
            };
        }
    });
}

/// Only an nRF52840 (the XIAO's chip): the register map and the D-pin wiring are its own.
fn pins_job<IO: SwdIo>(io: &mut IO) {
    let nrf = STATE.lock(|s| {
        let s = s.borrow();
        s.info.probe.swd && s.info.probe.chip.as_str().starts_with("nRF52840")
    });
    if !nrf {
        return;
    }
    let mut session = Session::new(io, &Config::default(), SWD_HZ);
    let mut vals = [0u32; nrfpins::COUNT];
    let ok = session.connect().is_ok()
        && session.open_memory().is_ok()
        && nrfpins::ADDR
            .iter()
            .zip(vals.iter_mut())
            .all(|(a, v)| session.read32(*a).map(|x| *v = x).is_ok());
    session.close();
    if ok {
        let pins = nrfpins::decode(&vals);
        STATE.lock(|s| s.borrow_mut().pins = Some((pins, Instant::now())));
    }
}

/// Forgets what was identified; `present` is set under the same lock.
fn reset_identity(present: bool) {
    STATE.lock(|s| {
        let mut s = s.borrow_mut();
        s.info = Info::new();
        s.info.present = present;
        s.pins = None;
    });
}

fn state() -> State {
    STATE.lock(|s| s.borrow().info.state)
}

/// New complete UART lines since the last call → [`uart_line`].
fn scan_uart(last: &mut i64) {
    let mut b = [0u8; 10 + dm_core::uartlog::LINE_MAX];
    let seq_of = |b: &[u8]| i64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    // Every complete line since the last call, oldest first: a board's FW-ID can be followed
    // within one tick by dozens of sniffed I2C lines (it scans its bus at boot), so taking only
    // the newest few would skip it. Lines that arrive meanwhile shift `back`: seen next time.
    let mut n = 0u32;
    while n < 2000 && bridge::log_line(n + 1, &mut b).is_some() && seq_of(&b) > *last {
        n += 1;
    }
    for back in (1..=n).rev() {
        let Some(len) = bridge::log_line(back, &mut b) else {
            continue;
        };
        let seq = seq_of(&b);
        if seq <= *last {
            continue;
        }
        *last = seq;
        let text = &b[10..len];
        STATE.lock(|s| {
            let mut s = s.borrow_mut();
            let mut u = s.info.uart;
            if uart_line(text, &mut u) {
                s.info.uart = u;
            }
        });
    }
}

/// Starts the state machine on the calling (core 0) executor.
pub fn start(spawner: Spawner) {
    spawner.spawn(task().expect("spawned once"));
}

/// Presence, probe scheduling, pin requests and the UART scan, every 250 ms.
#[embassy_executor::task]
async fn task() -> ! {
    let mut probe_at = Some(Instant::now() + FIRST_PROBE);
    // When the probe job was requested; it is withdrawn if the DAP task never takes it.
    let mut requested: Option<Instant> = None;
    let (mut above, mut below) = (0u32, 0u32);
    // Sequence number of the last UART line scanned (-1 = none).
    let mut last_seq = -1i64;
    loop {
        Timer::after(TICK).await;
        let now = Instant::now();
        let p = power::get();
        let was = STATE.lock(|s| s.borrow().info.present);
        above = if p.ina_ok && p.current_a > PRESENT_A {
            above + 1
        } else {
            0
        };
        below = if p.ina_ok && p.current_a < ABSENT_A {
            below + 1
        } else {
            0
        };
        if !was && above >= DEBOUNCE_TICKS {
            reset_identity(true);
            requested = None;
            probe_at = Some(now + BOOT_SETTLE); // let it boot first
        } else if was && below >= DEBOUNCE_TICKS {
            reset_identity(false);
            requested = None;
        }
        if PROBE_REQ.swap(false, Ordering::Relaxed) {
            probe_at = Some(now);
        }
        if let Some(at) = requested {
            if state() != State::Probing {
                requested = None; // the DAP task ran it
            } else if now - at > START_TIMEOUT && take_job(JOB_PROBE) {
                // The host keeps the DAP: try again later.
                STATE.lock(|s| s.borrow_mut().info.state = State::Busy);
                requested = None;
            }
        }
        if probe_at.is_some_and(|at| now >= at) && requested.is_none() {
            probe_at = None;
            STATE.lock(|s| s.borrow_mut().info.state = State::Probing);
            requested = Some(now);
            request_job(JOB_PROBE);
        }
        if state() == State::Busy && probe_at.is_none() {
            probe_at = Some(now + RETRY);
        }
        if PINS_REQ.load(Ordering::Relaxed) && state() != State::Probing {
            PINS_REQ.store(false, Ordering::Relaxed);
            request_job(JOB_PINS);
        }
        scan_uart(&mut last_seq);
    }
}
