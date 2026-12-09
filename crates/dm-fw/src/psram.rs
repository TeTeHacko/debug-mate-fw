//! The 8 MB octal PSRAM of the ESP32-S3R8, handed out once at boot as `'static` slices (a bump
//! allocator without free: the large buffers — UART scrollback, later the framebuffer and the
//! logic analyzer's ring — live as long as the firmware).

use core::mem::{align_of, size_of};
use core::sync::atomic::{AtomicUsize, Ordering};

use esp_hal::peripherals::PSRAM;
use esp_hal::psram::{Psram, PsramConfig, PsramMode, SpiRamFreq};

static END: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicUsize = AtomicUsize::new(0);

/// Initialises and maps the PSRAM (octal SPI at 80 MHz as C's `CONFIG_SPIRAM_SPEED_80M`, size
/// detected). Without it, [`take`] returns `None`. (esp-hal's default is 40 MHz: the port sampler
/// reading its ring then took a quarter of core 1 — found on HW.)
pub fn init(peri: PSRAM<'static>) {
    let psram = Psram::new(
        peri,
        PsramConfig {
            mode: PsramMode::OctalSpi,
            ram_frequency: SpiRamFreq::Freq80m,
            ..PsramConfig::default()
        },
    );
    // Stays mapped after the driver (it only holds the peripheral) is dropped.
    let (ptr, len) = psram.raw_parts();
    NEXT.store(ptr as usize, Ordering::Relaxed);
    END.store(ptr as usize + len, Ordering::Relaxed);
}

/// `n` values of `T`, each set to `init`, carved from PSRAM for the rest of the run; `None` when it
/// does not fit (or there is no PSRAM).
pub fn take<T: Copy>(n: usize, init: T) -> Option<&'static mut [T]> {
    let bytes = n.checked_mul(size_of::<T>())?;
    let mut at = 0;
    NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
        at = next.next_multiple_of(align_of::<T>());
        let end = at.checked_add(bytes)?;
        (end <= END.load(Ordering::Relaxed) && next != 0).then_some(end)
    })
    .ok()?;
    let p = at as *mut T;
    // SAFETY: [at, at + bytes) is mapped PSRAM, aligned for T, handed out exactly once (NEXT only
    // grows), and every element is written before the slice is formed.
    unsafe {
        for i in 0..n {
            p.add(i).write(init);
        }
        Some(core::slice::from_raw_parts_mut(p, n))
    }
}

/// PSRAM not handed out yet, bytes.
pub fn free() -> usize {
    END.load(Ordering::Relaxed)
        .saturating_sub(NEXT.load(Ordering::Relaxed))
}
