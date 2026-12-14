//! Crash record: the Rust firmware has no ELF core dump; a panic writes a
//! compact record into RTC memory before it resets. At boot, before core 1 starts, the record
//! moves to the `coredump` partition. `dmctl coredump` reads it through the same EP0 requests
//! as from the C firmware (`COREDUMP`, `COREDUMP_READ`).
//!
//! Record (little endian): magic `"DMRC"`, `u16` reason length, `u32` uptime ms, version `[u8; 32]`,
//! reason `[u8; 96]` = `"panicked at file:line: message [core N sp X]"` (truncated), `u32` count +
//! `[u32; 16]` return addresses found on the stack (`bt`: `dmctl coredump --elf` names them). The
//! panic location is the useful part in Rust; the addresses matter where it says little (an
//! exception: a stack overflow). `pc` / `elf_sha` stay empty in the summary.

use core::cell::RefCell;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, Ordering};

use dm_core::coredump::{Coredump, State};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use esp_bootloader_esp_idf::partitions::{
    self, DataPartitionSubType, PartitionType, read_partition_table,
};
use esp_storage::FlashStorage;

const MAGIC: [u8; 4] = *b"DMRC";
const VERSION_LEN: usize = 32;
const REASON_LEN: usize = 96;
const BT_AT: usize = 4 + 2 + 4 + VERSION_LEN + REASON_LEN;
const BT_MAX: usize = dm_core::coredump::BT_MAX;
/// Bytes of a record.
pub const RECORD_LEN: usize = BT_AT + 4 + 4 * BT_MAX;
const RTC_WORDS: usize = RECORD_LEN.div_ceil(4);
static PANICKING: AtomicBool = AtomicBool::new(false);

#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut PENDING: [u32; RTC_WORDS] = [0; RTC_WORDS];

unsafe extern "C" {
    /// The core 0 main stack's lowest address.
    static _stack_end_cpu0: u32;
    /// Its top.
    static _stack_start_cpu0: u32;
}

/// Return addresses on the current stack, from `max(sp, the stack's bottom)` up: words that are a
/// windowed `a0` (the call size in the top two bits) pointing into the code. A scan, not an unwind:
/// a stale or stored code pointer shows up too. After an overflow the panic itself runs below the
/// bottom; the frames that overflowed start there.
fn stack_scan(out: &mut [u32; BT_MAX]) -> usize {
    let sp = xtensa_lx::get_stack_pointer() as usize;
    let (lo, hi) = (
        (&raw const _stack_end_cpu0) as usize,
        (&raw const _stack_start_cpu0) as usize,
    );
    // core 1 (or a stack elsewhere): 4 KB up from sp, within RAM
    let (from, to) = if (lo - 8192..hi).contains(&sp) {
        (sp.max(lo), hi)
    } else {
        (sp, (sp + 4096).min(0x3FCF_0000))
    };
    let mut n = 0;
    let mut a = (from + 3) & !3;
    while a + 4 <= to && n < BT_MAX {
        // SAFETY: an aligned read of internal RAM (a stack) that exists.
        let w = unsafe { (a as *const u32).read_volatile() };
        let pc = (w & 0x3FFF_FFFF) | 0x4000_0000;
        let code =
            (0x4200_0000..0x4280_0000).contains(&pc) || (0x4037_0000..0x403E_0000).contains(&pc);
        if w >> 30 != 0 && code && (n == 0 || out[n - 1] != pc - 3) {
            out[n] = pc - 3; // the call instruction, not the one after it
            n += 1;
        }
        a += 4;
    }
    n
}

/// The record found at boot, or the partition state.
static STORED: Mutex<CriticalSectionRawMutex, RefCell<(Coredump, [u8; RECORD_LEN])>> =
    Mutex::new(RefCell::new((
        Coredump {
            state: State::NoPartition,
            size: 0,
            task: [0; 16],
            pc: 0,
            bt: [0; dm_core::coredump::BT_MAX],
            depth: 0,
            corrupted: false,
            exc_cause: 0,
            exc_vaddr: 0,
            reason: [0; 96],
            elf_sha: [0; 17],
        },
        [0; RECORD_LEN],
    )));

/// A `fmt::Write` into a fixed buffer that drops what does not fit.
struct Trunc<'a> {
    buf: &'a mut [u8],
    n: usize,
}

impl core::fmt::Write for Trunc<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let k = s.len().min(self.buf.len() - self.n);
        self.buf[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]);
        self.n += k;
        Ok(())
    }
}

/// The coredump partition's region, read from the partition table.
fn with_region<T>(
    flash: &mut FlashStorage<'_>,
    f: impl FnOnce(&mut partitions::FlashRegion<'_, '_>) -> Result<T, partitions::Error>,
) -> Option<T> {
    let mut pt_buf = [0u8; partitions::PARTITION_TABLE_MAX_LEN];
    let pt = read_partition_table(flash, &mut pt_buf).ok()?;
    let part = pt
        .find_partition(PartitionType::Data(DataPartitionSubType::Coredump))
        .ok()??;
    f(&mut part.as_flash_region(flash)).ok()
}

/// Saves the first panic before resetting. Writing SPI flash from the handler can leave a
/// second core fetching code with the cache disabled, and its own panic can obscure the first.
pub fn record_panic(info: &core::panic::PanicInfo<'_>, version: &str) {
    if PANICKING.swap(true, Ordering::AcqRel) {
        // A second panic must not overwrite the first record or reset halfway through it.
        loop {
            core::hint::spin_loop();
        }
    }
    crate::usb::detach();
    let mut rec = [0u8; RECORD_LEN];
    rec[..4].copy_from_slice(&MAGIC);
    let up = embassy_time::Instant::now().as_millis() as u32;
    rec[6..10].copy_from_slice(&up.to_le_bytes());
    let v = version.as_bytes();
    let k = v.len().min(VERSION_LEN);
    rec[10..10 + k].copy_from_slice(&v[..k]);
    let mut w = Trunc {
        buf: &mut rec[10 + VERSION_LEN..BT_AT],
        n: 0,
    };
    // "panicked at file:line: message [core N sp X]", the file without the registry / container
    // prefix; the core and the stack pointer (last: a long message cuts them, not the location)
    // tell which stack a stack-guard hit was on
    match info.location() {
        Some(l) => {
            let _ = write!(
                w,
                "panicked at {}:{}: {}",
                dm_core::coredump::short_panic_file(l.file()),
                l.line(),
                info.message()
            );
        }
        None => {
            let _ = write!(w, "{info}");
        }
    }
    let _ = write!(
        w,
        " [core {} sp {:x}]",
        esp_hal::system::Cpu::current() as u8,
        xtensa_lx::get_stack_pointer() as usize
    );
    let len = w.n as u16;
    // One line: the summary is "key=value" lines ("panicked at f:l:c:\nmessage" otherwise splits).
    for b in &mut rec[10 + VERSION_LEN..10 + VERSION_LEN + usize::from(len)] {
        if *b == b'\n' {
            *b = b' ';
        }
    }
    rec[4..6].copy_from_slice(&len.to_le_bytes());
    let mut bt = [0u32; BT_MAX];
    let depth = stack_scan(&mut bt);
    rec[BT_AT..BT_AT + 4].copy_from_slice(&(depth as u32).to_le_bytes());
    for (k, a) in bt.iter().enumerate() {
        rec[BT_AT + 4 + 4 * k..BT_AT + 8 + 4 * k].copy_from_slice(&a.to_le_bytes());
    }
    let rtc = (&raw mut PENDING).cast::<u32>();
    // SAFETY: this core won PANICKING and boot initialization has finished. Commit the magic
    // last so that a reset before then cannot turn a partial record into a valid one.
    unsafe {
        rtc.write_volatile(0);
        for (i, chunk) in rec.chunks(4).enumerate().skip(1) {
            let mut word = [0; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            rtc.add(i).write_volatile(u32::from_le_bytes(word));
        }
        rtc.write_volatile(u32::from_le_bytes(MAGIC));
    }
}

/// Saves any record retained across the reset and loads the stored record. Core 1 and the flash
/// users start after this.
pub fn load(flash: &mut FlashStorage<'static>) {
    let mut rec = [0u8; RECORD_LEN];
    let rtc = (&raw mut PENDING).cast::<u32>();
    // SAFETY: boot initialization runs on one core, before the runtime tasks start.
    let pending = unsafe { rtc.read_volatile() } == u32::from_le_bytes(MAGIC);
    if pending {
        for (i, chunk) in rec.chunks_mut(4).enumerate() {
            let word = unsafe { rtc.add(i).read_volatile() }.to_le_bytes();
            chunk.copy_from_slice(&word[..chunk.len()]);
        }
    }
    let mut c = STORED.lock(|s| s.borrow().0);
    let storage = with_region(flash, |r| {
        if pending {
            let _ = r.erase(0, 4096).and_then(|()| r.write(0, &rec));
            Ok(())
        } else {
            r.read(0, &mut rec)
        }
    });
    // SAFETY: same boot-only access as above. Consume the pending record so an erase stays erased.
    unsafe { rtc.write_volatile(0) };
    c.state = match storage {
        None => State::NoPartition,
        Some(()) if rec[..4] != MAGIC => State::None,
        Some(()) => {
            let len = usize::from(u16::from_le_bytes([rec[4], rec[5]])).min(REASON_LEN - 1);
            let reason = &rec[10 + VERSION_LEN..10 + VERSION_LEN + len];
            c.reason[..len].copy_from_slice(reason);
            c.task[..4].copy_from_slice(b"rust");
            let word = |k: usize| u32::from_le_bytes(rec[k..k + 4].try_into().unwrap_or([0; 4]));
            let depth = word(BT_AT);
            // a record from before the addresses: 0xFF (erased) or nothing there
            if depth as usize <= BT_MAX {
                c.depth = depth;
                for (k, b) in c.bt.iter_mut().enumerate() {
                    *b = word(BT_AT + 4 + 4 * k);
                }
            }
            c.size = RECORD_LEN as u32;
            State::Ok
        }
    };
    STORED.lock(|s| *s.borrow_mut() = (c, rec));
}

/// `COREDUMP` summary text.
pub fn summary(out: &mut [u8]) -> usize {
    STORED.lock(|s| dm_core::coredump::text(&s.borrow().0, out))
}

/// `COREDUMP_READ`: bytes of the record from `offset`.
pub fn read(offset: usize, out: &mut [u8]) -> usize {
    STORED.lock(|s| {
        let s = s.borrow();
        if s.0.state != State::Ok || offset >= RECORD_LEN {
            return 0;
        }
        let n = out.len().min(RECORD_LEN - offset);
        out[..n].copy_from_slice(&s.1[offset..offset + n]);
        n
    })
}

static ERASE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// `COREDUMP` wValue 1: forget the stored record (the summary says so at once, the flash follows).
pub fn request_erase() {
    STORED.lock(|s| {
        let mut s = s.borrow_mut();
        if s.0.state != State::NoPartition {
            s.0.state = State::None;
        }
    });
    ERASE.signal(());
}

/// Erases the record when asked (EP0 cannot wait for the flash).
#[embassy_executor::task]
pub async fn task() -> ! {
    loop {
        ERASE.wait().await;
        let _ = crate::flash::with(|f| with_region(f, |r| r.erase(0, 4096))).await;
    }
}

static CRASH_TEST: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// `COREDUMP` wValue 2 / wIndex 0xC0DE: ask for a deliberate crash (`dmctl coredump --crash-test`).
pub fn request_crash_test() {
    CRASH_TEST.signal(());
}

/// Panics 200 ms after the request, from a task as C does: the answer gets out first, because a disconnect in
/// the middle of a control transfer wedges the transaction translator of a USB 2.0 hub.
#[embassy_executor::task]
pub async fn crash_test_task() -> ! {
    CRASH_TEST.wait().await;
    embassy_time::Timer::after(embassy_time::Duration::from_millis(200)).await;
    panic!("crash test (dmctl coredump --crash-test)"); // the text as C's
}
