//! Memory headroom for `HEAP` (C: the heap's free / largest / minimum, PSRAM free). This firmware
//! allocates nothing at run time — buffers are statics or carved from PSRAM once (`psram`) — so
//! the internal figure is the core 0 main stack's free room: the rest of DRAM after the statics.
//! At boot the part below the stack pointer is painted; what is still painted later was never
//! used, which gives the minimum ever (the soak test watches it).

unsafe extern "C" {
    /// The main stack's lowest address (the linker's end of DRAM statics).
    static _stack_end_cpu0: u32;
}

use core::sync::atomic::{AtomicUsize, Ordering};

const PAINT: u32 = 0xA5A5_A5A5;
/// Core 1's stack (`APP_STACK`): its lowest address, 0 before core 1 painted it.
static CORE1_LO: AtomicUsize = AtomicUsize::new(0);
/// Left untouched at the bottom: the stack-smashing guard word lives there.
const GUARD: usize = 256;
/// Left untouched below the live stack pointer at paint time.
const MARGIN: usize = 1024;

fn bottom() -> usize {
    (&raw const _stack_end_cpu0) as usize + GUARD
}

fn sp() -> usize {
    xtensa_lx::get_stack_pointer() as usize
}

/// Paints the unused main stack (call once, early in `main`).
pub fn paint() {
    let (lo, hi) = (bottom(), sp().saturating_sub(MARGIN) & !3);
    let mut p = lo;
    while p < hi {
        // SAFETY: [lo, hi) is the main stack below the live frames, unused so far.
        unsafe { (p as *mut u32).write_volatile(PAINT) };
        p += 4;
    }
}

/// Paints core 1's stack from `lo` (its lowest address) up to below the live frames: call on
/// core 1, first thing.
pub fn paint_core1(lo: usize) {
    let (lo, hi) = (lo + GUARD, sp().saturating_sub(MARGIN) & !3);
    let mut p = lo;
    while p < hi {
        // SAFETY: [lo, hi) is core 1's stack below the live frames, unused so far.
        unsafe { (p as *mut u32).write_volatile(PAINT) };
        p += 4;
    }
    CORE1_LO.store(lo, Ordering::Release);
}

/// Bytes of core 1's stack never used since it was painted (0 before).
fn core1_min() -> usize {
    let lo = CORE1_LO.load(Ordering::Acquire);
    if lo == 0 {
        return 0;
    }
    let mut p = lo;
    // SAFETY: reads of core 1's painted stack (a word still painted was never written since);
    // the walk stops at the first word that is not, long before the live frames.
    while unsafe { (p as *const u32).read_volatile() } == PAINT {
        p += 4;
    }
    p - lo
}

/// `HEAP`: internal free now, the largest block (the same: one region), the minimum ever, the
/// PSRAM still free, and core 1's stack never used (an addition: older hosts read 16 bytes).
pub fn heap() -> [u32; 5] {
    let lo = bottom();
    let now = sp().saturating_sub(lo);
    let mut p = lo;
    // SAFETY: reads of the main stack's lowest part; a painted word is one never written since.
    while p < sp() && unsafe { (p as *const u32).read_volatile() } == PAINT {
        p += 4;
    }
    let min = p - lo;
    [
        now as u32,
        now as u32,
        min as u32,
        crate::psram::free() as u32,
        core1_min() as u32,
    ]
}
