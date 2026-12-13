//! The SPI flash, shared by OTA (app slots, `otadata`) and the settings (`storage` partition).
//!
//! An async mutex: each user holds it for one operation (a 4 KB write, an erase, a settings save),
//! so a settings save can slip in between OTA chunks. An uncontended lock does not suspend: a
//! caller looping over many operations must yield between them (`embassy_futures::yield_now`).
//! The operations run with interrupts disabled (esp-storage), see `bridge` for why UART RX uses DMA.
//!
//! **Core 1** (the DAP) must not run from flash while an operation disables the cache. esp-storage
//! can park the other core, but a core parked at an arbitrary point may hold the critical-section
//! spinlock, and the flash operation then waits for it forever. So, as ESP-IDF does, core 1 is
//! asked to step aside: a task there masks its interrupts and spins in IRAM until released, and
//! only then does core 0 touch the flash (esp-storage told to ignore the other core). Found on HW:
//! with core 1 running, esp-storage refused every operation (`OtherCoreRunning`).

use core::sync::atomic::{AtomicBool, Ordering};

use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant};
use esp_storage::FlashStorage;

static FLASH: Mutex<CriticalSectionRawMutex, Option<FlashStorage<'static>>> = Mutex::new(None);
/// Core 1 runs `core1_task` and must be paused around flash operations.
static CORE1_UP: AtomicBool = AtomicBool::new(false);
/// Core 0 is starting core 1: from here until `core1_task` runs, core 1 executes from flash
/// (its executor, the first polls of its tasks) and could not be paused — an operation then
/// waits for it (found on HW: a flash read ~0.5 s after boot crashed core 1 with an exception
/// in the port sampler's setup, and the new firmware rolled back).
static CORE1_LAUNCHED: AtomicBool = AtomicBool::new(false);
/// How long an operation waits for a launched core 1 to come up, at most.
const CORE1_UP_WAIT: Duration = Duration::from_millis(1000);
/// Core 0 wants core 1 out of the way.
static PAUSE_REQ: AtomicBool = AtomicBool::new(false);
/// Core 1 is spinning in IRAM with its interrupts masked.
static PAUSED: AtomicBool = AtomicBool::new(false);
static PAUSE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Core 0, right before it starts core 1: flash operations wait for [`core1_task`] from now on.
pub fn core1_launching() {
    CORE1_LAUNCHED.store(true, Ordering::Release);
}

/// Hands the flash over (once, at boot, before core 1 starts).
pub fn init(flash: FlashStorage<'static>) {
    // SAFETY: the other core never runs from flash during an operation: `with` pauses it first.
    let flash = unsafe { flash.multicore_ignore() };
    if let Ok(mut f) = FLASH.try_lock() {
        *f = Some(flash);
    }
}

/// Runs `f` with exclusive access to the flash, core 1 paused.
pub async fn with<T>(f: impl FnOnce(&mut FlashStorage<'static>) -> T) -> T {
    let mut g = FLASH.lock().await;
    // The port sampler's DMA writes PSRAM: not while the operation has the cache off.
    let sampler = crate::sniff::hold().await;
    // and the power sampler between two samples (it runs on core 1 too)
    crate::power::hold().await;
    if CORE1_LAUNCHED.load(Ordering::Acquire) && !CORE1_UP.load(Ordering::Acquire) {
        let end = Instant::now() + CORE1_UP_WAIT;
        while !CORE1_UP.load(Ordering::Acquire) && Instant::now() < end {
            embassy_futures::yield_now().await;
        }
    }
    let core1 = CORE1_UP.load(Ordering::Acquire);
    if core1 {
        PAUSE_REQ.store(true, Ordering::Release);
        PAUSE.signal(());
        // Core 1 answers once its current DAP request (sub-millisecond) is done.
        while !PAUSED.load(Ordering::Acquire) {
            embassy_futures::yield_now().await;
        }
    }
    let r = f(g.as_mut().expect("flash::init at boot"));
    if core1 {
        PAUSE_REQ.store(false, Ordering::Release);
        while PAUSED.load(Ordering::Acquire) {
            core::hint::spin_loop();
        }
    }
    crate::power::release();
    if sampler {
        crate::sniff::release();
    }
    r
}

/// For the panic handler on core 0, without an executor: the port and power samplers stopped and
/// core 1 parked as [`with`] does (each step waits at most 50 ms). True when core 1 is parked: the
/// caller may then write the flash ignoring it; false (a panic on core 1, or no answer) leaves it
/// to esp-storage's forced park.
pub fn quiesce_for_panic() -> bool {
    crate::sniff::hold_blocking();
    crate::power::hold_blocking();
    if !CORE1_UP.load(Ordering::Acquire)
        || esp_hal::system::Cpu::current() != esp_hal::system::Cpu::ProCpu
    {
        return false;
    }
    PAUSE_REQ.store(true, Ordering::Release);
    PAUSE.signal(());
    let until = embassy_time::Instant::now() + embassy_time::Duration::from_millis(50);
    while !PAUSED.load(Ordering::Acquire) {
        if embassy_time::Instant::now() >= until {
            return false;
        }
    }
    true
}

/// Core 1's side: steps aside whenever core 0 needs the flash.
#[embassy_executor::task]
pub async fn core1_task() -> ! {
    CORE1_UP.store(true, Ordering::Release);
    loop {
        PAUSE.wait().await;
        if PAUSE_REQ.load(Ordering::Acquire) {
            park_in_ram();
        }
    }
}

/// Interrupts masked, nothing from flash, no lock held, until core 0 is done.
#[esp_hal::ram]
fn park_in_ram() {
    let mask = xtensa_lx::interrupt::disable();
    PAUSED.store(true, Ordering::Release);
    while PAUSE_REQ.load(Ordering::Acquire) {
        core::hint::spin_loop();
    }
    PAUSED.store(false, Ordering::Release);
    // SAFETY: restores exactly the mask this function found.
    unsafe { xtensa_lx::interrupt::set_mask(mask) };
}
