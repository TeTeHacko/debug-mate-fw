//! Firmware update over USB — the Rust counterpart of `main/ota.c`, same protocol (`dmctl update`).
//!
//! The host controls it with `OTA` on EP0 (begin(size), status, finish, abort) and sends the app
//! image in 4 KB chunks to the stream interface's bulk OUT `0x04`; this task receives each chunk and
//! writes it into the other app slot. The state machine and the status the host reads are
//! `dm_core::ota`.
//!
//! esp-bootloader-esp-idf only writes and switches `otadata`; the checks of `esp_ota_end()` are
//! done here: the written slot is read back through `dm_core::appimage` (header, chip, checksum,
//! SHA-256) and the project name must be ours. Then the slot becomes the boot partition in state
//! NEW — the bootloader (built with rollback) boots it once as `PENDING_VERIFY`, and the health
//! check ([`health_task`], `dm_core::health`) marks it VALID once the display, the power sampler
//! and USB have all shown they work; a crash or reset before that rolls back, and so does the
//! restart the check itself makes when they have not within 60 s.
//!
//! Flash writes stall the CPU's cache: the sampler and USB pause for an erase (a 4 KB sector at a
//! time). Receiving runs on core 1 ([`rx_task`]), writing on core 0 ([`task`]). The USB driver takes
//! one 64-byte packet per read (NAK until the next): ~13 s for a 680 KB image (C: 8 s).
//! Code that must keep running (the UART RX interrupt, phase 2) has to live in RAM.

use core::cell::RefCell;
use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use dm_core::appimage::{self, Verifier};
use dm_core::health::{self, Health, Verdict};
use dm_core::ota::{self, CHUNK, Ota, State, Target};
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Timer};
use embassy_usb::driver::EndpointOut;
use esp_bootloader_esp_idf::ota::OtaImageState;
use esp_bootloader_esp_idf::ota_updater::OtaUpdater;
use esp_bootloader_esp_idf::partitions::{self, FlashRegion};
use esp_storage::FlashStorage;

use static_cell::ConstStaticCell;

use core::fmt::Write as _;

use dm_core::target::FixedStr;

use crate::usb::EpOut;
use crate::{bootarea, bridge, flash};

/// Project name an image must carry (`esp_app_desc_t.project_name`, as the C firmware's).
pub const PROJECT: &[u8] = b"debug-mate-fw";

static STATE: Mutex<CriticalSectionRawMutex, RefCell<Ota>> = Mutex::new(RefCell::new(Ota {
    state: State::Idle,
    err: ota::Error::Ok,
    target: Target::App,
    size: 0,
    received: 0,
    written: 0,
    esp_err: 0,
    touched: 0,
}));
/// Size of the app slot, set at start (`begin` refuses larger images).
static SLOT: Mutex<CriticalSectionRawMutex, RefCell<u32>> = Mutex::new(RefCell::new(0));
static CMD: Signal<CriticalSectionRawMutex, Cmd> = Signal::new();
/// The `cut_at` test hook of the update begun (0 = none), see `bootarea`.
static CUT: AtomicU8 = AtomicU8::new(0);
/// Updates begun: the receiver drops a partial chunk of an earlier one.
static GEN: AtomicU32 = AtomicU32::new(0);
/// The received chunks waiting to be written: chunk `n` in `BUFS[n % BUFFERS]` (`dm_core::ota`
/// keeps at most `BUFFERS` unwritten).
static BUFS: Mutex<
    CriticalSectionRawMutex,
    RefCell<[[u8; CHUNK as usize]; ota::BUFFERS as usize]>,
> = Mutex::new(RefCell::new([[0; CHUNK as usize]; ota::BUFFERS as usize]));
/// A chunk was received (to the writer).
static GOT: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// The health flags of this boot (`dm_core::health`), set from the UI, the power sampler and USB.
/// Pending until `health_task` read the image's state: a host polling earlier sees "unconfirmed",
/// never a premature "confirmed".
static HEALTH: Mutex<CriticalSectionRawMutex, RefCell<Health>> =
    Mutex::new(RefCell::new(Health::new(true, 0)));

#[derive(Clone, Copy)]
enum Cmd {
    Begin,
    Finish,
}

fn now_ms() -> u32 {
    embassy_time::Instant::now().as_millis() as u32
}

/// `OTA` OUT, wValue 1: a new update of `size` bytes. It replaces an update in progress (a host
/// that died mid-update must not block the next one), so it is always accepted.
///
/// State, generation and command change in one critical section: the task, seeing the new state,
/// always finds the command that belongs to it (a command signalled after the state change let
/// the task take the new BUSY for "nothing to do" and wedge in it).
pub fn begin(size: u32) -> bool {
    begin_target(Target::App, size, 0)
}

/// `OTA` OUT, wValue 4: a boot area update (`target` bootloader or table) of `size` bytes, with
/// the `cut_at` test hook (0 = none).
pub fn begin_target(target: Target, size: u32, cut: u8) -> bool {
    let cap = SLOT.lock(|s| *s.borrow());
    STATE.lock(|o| {
        let mut o = o.borrow_mut();
        let ok = o.begin_target(target, size, cap);
        o.touch(now_ms());
        if ok && o.state == State::Busy {
            CUT.store(cut, Ordering::SeqCst);
            GEN.fetch_add(1, Ordering::SeqCst);
            CMD.signal(Cmd::Begin);
        }
        ok
    })
}

/// True while update `g` (the value of [`GEN`] when it began) is still the BUSY one the task
/// prepares or verifies: not aborted, not replaced by a newer begin.
fn alive(g: u32) -> bool {
    STATE.lock(|o| o.borrow().state == State::Busy && GEN.load(Ordering::SeqCst) == g)
}

/// The watchdog: an update with no progress and no command for `dm_core::ota::TIMEOUT_MS` is
/// aborted. Called from the writer's wait and from the status poll.
fn watchdog() {
    STATE.lock(|o| {
        if o.borrow_mut().expire(now_ms()) {
            CMD.reset(); // a command meant for the dropped update
        }
    });
}

/// 0..=100 while an update runs (written of its size), else `None`: the menu shows it (C
/// `ota_percent`).
pub fn percent() -> Option<u32> {
    let o = STATE.lock(|o| *o.borrow());
    let running = matches!(o.state, State::Busy | State::Ready) && o.size != 0;
    running.then(|| (u64::from(o.written) * 100 / u64::from(o.size)) as u32)
}

/// `OTA` IN, wValue 2: all written — verify and activate. False = not ready for it.
pub fn finish() -> bool {
    STATE.lock(|o| {
        let mut o = o.borrow_mut();
        let ok = o.finish_ok();
        if ok {
            o.finishing();
            o.touch(now_ms());
            CMD.signal(Cmd::Finish); // with the state change, see `begin`
        }
        ok
    })
}

/// `OTA` IN, wValue 3.
///
/// IDLE from every state; the task sees its update is gone ([`alive`]) and does not activate the
/// slot.
pub fn abort() {
    STATE.lock(|o| {
        o.borrow_mut().abort();
        CMD.reset();
    });
}

/// The status the host polls (`OTA` IN).
pub fn status() -> [u8; ota::STATUS_SIZE] {
    watchdog();
    let unconfirmed = HEALTH.lock(|h| h.borrow().unconfirmed());
    STATE.lock(|o| o.borrow().status_pack(unconfirmed))
}

/// A health flag (`dm_core::health::{UI, SAMPLER, USB}`) is set; harmless on a confirmed image.
pub fn healthy(flag: u8) {
    HEALTH.lock(|h| h.borrow_mut().set(flag));
}

/// Confirms a new image once it works, restarts into the previous one when it does not (C
/// `main/ota.c`'s health check): see `dm_core::health`. Nothing to do on an image that is not
/// pending verification.
#[embassy_executor::task]
pub async fn health_task() -> ! {
    let mut pt_buf = [0u8; partitions::PARTITION_TABLE_MAX_LEN];
    let pending = flash::with(|flash| {
        OtaUpdater::new(flash, &mut pt_buf)
            .and_then(|mut u| u.current_ota_state())
            .is_ok_and(|s| s == OtaImageState::PendingVerify)
    })
    .await;
    HEALTH.lock(|h| h.borrow_mut().set_pending(pending));
    loop {
        match HEALTH.lock(|h| h.borrow_mut().poll(now_ms())) {
            Verdict::Wait => {}
            Verdict::Confirm => {
                flash::with(|flash| {
                    if let Ok(mut u) = OtaUpdater::new(flash, &mut pt_buf) {
                        let _ = u.set_current_ota_state(OtaImageState::Valid);
                    }
                })
                .await;
                bridge::log_text("(ota: the new firmware works: confirmed)");
            }
            Verdict::Restart(_) if bootarea::committing() => {
                // a boot area commit is running: a reset in the middle of it is what it survives,
                // but it must not be caused by the check; the next poll asks again
            }
            Verdict::Restart(missing) => {
                let mut line: FixedStr<96> = FixedStr::new();
                let _ = write!(
                    line,
                    "(ota: not healthy in {} s, missing {missing}: restarting into the previous firmware)",
                    health::DEADLINE_MS / 1000
                );
                bridge::log_text(line.as_str());
                Timer::after(Duration::from_millis(100)).await;
                crate::usb::restart();
            }
        }
        Timer::after(Duration::from_millis(200)).await;
    }
}

fn fail(err: ota::Error) {
    STATE.lock(|o| o.borrow_mut().fail(err, 0));
}

/// A failure of update `g` — unless it was aborted or replaced meanwhile (an abort stays IDLE).
fn fail_gen(g: u32, err: ota::Error) {
    STATE.lock(|o| {
        let mut o = o.borrow_mut();
        if matches!(o.state, State::Busy | State::Ready) && GEN.load(Ordering::SeqCst) == g {
            o.fail(err, 0);
        }
    });
}

/// A failure of update `g` with the detail the host reads as `esp_err` (a boot area cause).
fn fail_gen_detail(g: u32, err: ota::Error, detail: u32) {
    STATE.lock(|o| {
        let mut o = o.borrow_mut();
        if matches!(o.state, State::Busy | State::Ready) && GEN.load(Ordering::SeqCst) == g {
            o.fail(err, detail);
        }
    });
}

/// SHA-256 for the image check on the chip's SHA accelerator (as C's `esp_ota_end`; the software
/// sha2 took ~0.3 s of a 740 KB update's check).
struct Sha<'a>(
    esp_hal::sha::ShaDigest<'static, esp_hal::sha::Sha256, &'a mut esp_hal::sha::Sha<'static>>,
);

impl appimage::Sha256 for Sha<'_> {
    fn update(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            if let Ok(rest) = self.0.update(data) {
                data = rest;
            }
        }
    }
    fn finalize(&mut self) -> [u8; 32] {
        let mut out = [0u8; 32];
        while self.0.finish(&mut out).is_err() {}
        out
    }
}

/// The slot an update goes to (the other app partition), found once per update: each chunk's
/// write used to read the partition table and `otadata` again (`OtaUpdater::new`).
fn next_slot(
    flash: &mut FlashStorage<'static>,
    pt_buf: &mut [u8; partitions::PARTITION_TABLE_MAX_LEN],
) -> Result<partitions::PartitionEntry, partitions::Error> {
    let sub = OtaUpdater::new(flash, pt_buf)?.next_partition()?.1;
    partitions::read_partition_table(flash, pt_buf)?
        .find_partition(partitions::PartitionType::App(sub))?
        .ok_or(partitions::Error::Invalid)
}

/// Reads the written slot back and checks it as `esp_ota_end()` + the project name check do.
/// `buf`: the chunk buffer, free by then (4 KB reads: each read is a flash operation of its own).
fn verify(
    region: &mut FlashRegion<'_, '_>,
    size: u32,
    buf: &mut [u8],
    hw: &mut esp_hal::sha::Sha<'static>,
) -> Result<appimage::Image, ota::Error> {
    let mut v = Verifier::new();
    let mut sha = Sha(hw.start::<esp_hal::sha::Sha256>());
    let mut at = 0;
    while at < size && !v.is_done() {
        let n = (size - at).min(buf.len() as u32) as usize;
        region
            .read(at, &mut buf[..n])
            .map_err(|_| ota::Error::Image)?;
        v.feed(&buf[..n], &mut sha);
        at += n as u32;
    }
    let img = v.finish().map_err(|_| ota::Error::Image)?;
    if img.project() != PROJECT {
        return Err(ota::Error::Project);
    }
    Ok(img)
}

/// Bytes erased per flash lock: one 64 KB block (the slots are block aligned; the image's last
/// part goes by 4 KB sectors inside `erase`).
const ERASE_STEP: usize = 65536;

/// The other app slot's size, read at boot before the flash is shared (C reads it in its begin,
/// synchronously): `begin` compares an update's size with it. It used to be set by [`task`] after
/// its first flash operation — an update begun before that (right after a boot, the host busy
/// with other control requests) saw 0 and was refused as too large (found on HW, 3 in 40 OTAs).
pub fn load(flash: &mut FlashStorage<'static>) -> Option<bootarea::Bufs> {
    let mut pt_buf = [0u8; partitions::PARTITION_TABLE_MAX_LEN];
    let slot = OtaUpdater::new(flash, &mut pt_buf)
        .and_then(|mut u| u.next_partition().map(|(r, _)| r.partition_size() as u32))
        .unwrap_or(0);
    SLOT.lock(|s| *s.borrow_mut() = slot);
    // The boot info (bootloader generation, table MD5) is answered from what is read here: a
    // control request cannot wait for the flash.
    let mut bufs = bootarea::Bufs::take();
    if let Some(b) = bufs.as_mut() {
        let mut tmp = [0u8; 4096];
        bootarea::refresh_info(flash, b, &mut tmp);
    }
    bufs
}

/// Erases the staging area of a boot area target (16 KB per flash lock, as the app slot goes by
/// blocks); stops early when the update is aborted or replaced (the caller checks).
async fn erase_stage(t: Target, g: u32) -> Result<(), ()> {
    let (base, cap) = bootarea::stage(t);
    for at in (0..cap).step_by(0x4000) {
        if !alive(g) {
            break;
        }
        STATE.lock(|o| o.borrow_mut().touch(now_ms()));
        let to = (at + 0x4000).min(cap);
        flash::with(|flash| flash.erase(base + at, base + to))
            .await
            .map_err(|_| ())?;
        yield_now().await;
    }
    Ok(())
}

/// Erases what update `g`'s image needs, one block per flash lock; stops early when the update
/// is aborted or replaced (the caller checks).
async fn erase(
    slot: partitions::PartitionEntry,
    size: u32,
    g: u32,
) -> Result<(), partitions::Error> {
    let end = size.div_ceil(4096) * 4096;
    for at in (0..end).step_by(ERASE_STEP) {
        if !alive(g) {
            break;
        }
        STATE.lock(|o| o.borrow_mut().touch(now_ms()));
        let to = (at + ERASE_STEP as u32).min(end);
        flash::with(|flash| slot.as_flash_region(flash).erase(at, to)).await?;
        // An uncontended lock never suspends: without this the executor runs the whole erase
        // (11 s for 1 MB) without USB, the UART drain or the watchdog feed (found on HW).
        yield_now().await;
    }
    Ok(())
}

/// A boot area update's finish: the staged copy is checked, compared and committed in one flash
/// lock (`bootarea::commit`). A success restarts the chip; every other end leaves the state it
/// set (an error with its cause, or an abort).
async fn finish_boot_area(
    target: Target,
    size: u32,
    g: u32,
    ba: &mut Option<bootarea::Bufs>,
    chunk: &mut [u8; CHUNK as usize],
) {
    if !alive(g) {
        return; // aborted while the last chunks were written: leave the boot area alone
    }
    let Some(b) = ba.as_mut() else {
        fail_gen(g, ota::Error::Begin);
        return;
    };
    let cut = CUT.load(Ordering::SeqCst);
    bootarea::set_committing(true);
    let r = flash::with(|flash| {
        bootarea::commit(flash, b, chunk, target, size, cut, || {
            STATE.lock(|o| o.borrow_mut().touch(now_ms()));
        })
    })
    .await;
    bootarea::set_committing(false);
    if let Err((e, detail)) = r {
        fail_gen_detail(g, e, detail);
        return;
    }
    STATE.lock(|o| o.borrow_mut().done());
    Timer::after(Duration::from_secs(1)).await; // the host reads DONE first
    crate::usb::restart();
}

/// Receives chunks from bulk OUT `0x04` and writes them; verifies and activates on finish.
#[embassy_executor::task]
pub async fn task(mut sha: esp_hal::sha::Sha<'static>, mut ba: Option<bootarea::Bufs>) -> ! {
    let mut pt_buf = [0u8; partitions::PARTITION_TABLE_MAX_LEN];
    let mut chunk = [0u8; CHUNK as usize];
    // A command that arrived while receiving and still has to be acted on.
    let mut next: Option<Cmd> = None;
    loop {
        // Idle: wait for begin.
        let cmd = match next.take() {
            Some(c) => c,
            None => CMD.wait().await,
        };
        if !matches!(cmd, Cmd::Begin) {
            continue;
        }
        let (size, state, g) = STATE.lock(|o| {
            (
                o.borrow().size,
                o.borrow().state,
                GEN.load(Ordering::SeqCst),
            )
        });
        if state != State::Busy {
            continue; // aborted (or refused: the status says why) before the task got here
        }
        // Erase what the image needs, rounded to sectors (as esp_ota_begin with a size): 64 KB
        // blocks where aligned, as IDF's esp_partition_erase_range (a block erase takes about
        // what 4 sector erases do, so 1 MB took 11 s sector by sector, C ~4 s), one block per
        // lock with a yield between. Interrupts are off for a block (~0.3 s): that used to lose
        // EP0 packets in the USB driver, fixed since (vendor/embassy-usb-synopsys-otg/PATCHED.md);
        // control transfers wait it out (the host's time-outs are seconds).
        let target = STATE.lock(|o| o.borrow().target);
        let dest = if target == Target::App {
            let Ok(slot) = flash::with(|flash| next_slot(flash, &mut pt_buf)).await else {
                fail_gen(g, ota::Error::Begin);
                continue;
            };
            if erase(slot, size, g).await.is_err() {
                fail_gen(g, ota::Error::Begin);
                continue;
            }
            Dest::Slot(slot)
        } else {
            if erase_stage(target, g).await.is_err() {
                fail_gen(g, ota::Error::Begin);
                continue;
            }
            Dest::Stage(bootarea::stage(target).0)
        };
        let go = STATE.lock(|o| {
            let ok = o.borrow().state == State::Busy && GEN.load(Ordering::SeqCst) == g;
            if ok {
                let mut o = o.borrow_mut();
                o.ready();
                o.touch(now_ms());
            }
            ok
        });
        if !go {
            continue; // aborted or replaced while erasing: the slot stays unactivated
        }

        match receive(dest, &mut chunk, g).await {
            Outcome::Finish => {}
            Outcome::Restart => {
                next = Some(Cmd::Begin);
                continue;
            }
            Outcome::Stop => continue, // aborted or failed: the status says which
        }
        if target != Target::App {
            finish_boot_area(target, size, g, &mut ba, &mut chunk).await;
            continue; // an error or an abort (a success restarts)
        }
        let activated = flash::with(|flash| {
            OtaUpdater::new(flash, &mut pt_buf)
                .map_err(|_| ota::Error::Boot)
                .and_then(|mut u| {
                    {
                        let (mut region, _) = u.next_partition().map_err(|_| ota::Error::Image)?;
                        verify(&mut region, size, &mut chunk[..], &mut sha)?;
                    }
                    if !alive(g) {
                        return Ok(false); // aborted while verifying: do not activate
                    }
                    u.activate_next_partition().map_err(|_| ota::Error::Boot)?;
                    u.set_current_ota_state(OtaImageState::New)
                        .map_err(|_| ota::Error::Boot)?;
                    Ok(true)
                })
        })
        .await;
        match activated {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                fail_gen(g, e);
                continue;
            }
        }
        STATE.lock(|o| o.borrow_mut().done());
        Timer::after(Duration::from_secs(1)).await; // the host reads DONE first
        crate::usb::restart();
    }
}

/// Where the chunks of an update go.
#[derive(Clone, Copy)]
enum Dest {
    /// The other app slot.
    Slot(partitions::PartitionEntry),
    /// The staging area of a boot area target (flash address).
    Stage(u32),
}

/// How the chunk phase of an update ended.
enum Outcome {
    /// `finish`: verify and activate.
    Finish,
    /// A new `begin` while receiving: start over.
    Restart,
    /// Aborted, or failed (the state says why).
    Stop,
}

/// Writes the chunks [`rx_task`] received, until `finish` (or a new `begin`, an abort, an error).
async fn receive(dest: Dest, chunk: &mut [u8; CHUNK as usize], g: u32) -> Outcome {
    loop {
        let (state, len) = STATE.lock(|o| {
            let o = o.borrow();
            (o.state, o.to_write())
        });
        if state != State::Ready {
            // Not READY any more: `finish` / a new `begin` made it BUSY together with its command
            // (this check used to see the BUSY first, return Stop and leave the update BUSY for
            // good with the command unread), an abort / error left none.
            return match CMD.try_take() {
                Some(Cmd::Finish) if state == State::Busy => Outcome::Finish,
                Some(Cmd::Begin) => Outcome::Restart,
                _ => Outcome::Stop,
            };
        }
        if len == 0 {
            // nothing to write yet: a chunk, a command, or a look at the state (an abort)
            let woke = select(
                GOT.wait(),
                select(CMD.wait(), Timer::after(Duration::from_millis(100))),
            );
            match woke.await {
                Either::Second(Either::First(Cmd::Finish)) => return Outcome::Finish,
                Either::Second(Either::First(Cmd::Begin)) => return Outcome::Restart,
                _ => {
                    watchdog();
                    continue;
                }
            }
        }
        // Every chunk received so far in one flash operation: core 1 (the receiver, the samplers)
        // is paused once for them, not once per chunk.
        let wrote: Result<(), ()> = flash::with(|flash| {
            loop {
                let (len, at) = STATE.lock(|o| {
                    let o = o.borrow();
                    (o.to_write(), o.written)
                });
                if len == 0 {
                    return Ok(());
                }
                let n = len as usize;
                BUFS.lock(|b| {
                    chunk[..n]
                        .copy_from_slice(&b.borrow()[((at / CHUNK) % ota::BUFFERS) as usize][..n]);
                });
                match dest {
                    Dest::Slot(slot) => slot
                        .as_flash_region(flash)
                        .write(at, &chunk[..n])
                        .map_err(|_| ())?,
                    Dest::Stage(base) => {
                        // whole words only: the staged image is word-sized anyway, a stray
                        // tail byte is padded (the checks refuse such an image later)
                        let m = n.next_multiple_of(4);
                        chunk[n..m].fill(0xFF);
                        flash.write_nor(base + at, &chunk[..m]).map_err(|_| ())?;
                    }
                }
                STATE.lock(|o| {
                    let mut o = o.borrow_mut();
                    o.wrote(len);
                    o.touch(now_ms());
                });
            }
        })
        .await;
        if wrote.is_err() {
            fail_gen(g, ota::Error::Write);
            return Outcome::Stop;
        }
        yield_now().await;
    }
}

/// Receives the image from bulk OUT `0x04` into [`BUFS`], chunk by chunk — on core 1: every 64-byte
/// packet needs this task polled, and on core 0 it waited behind UI frames (680 KB took ~15 s to
/// receive; C's whole update 8 s). The writer on core 0 ([`task`]) takes the chunks; flash
/// operations pause core 1 meanwhile (the host's packets wait, not acknowledged).
#[embassy_executor::task]
pub async fn rx_task(mut ep: EpOut) -> ! {
    // static, not on core 1's stack (an async fn builds a local array there first)
    static CHUNK_BUF: ConstStaticCell<[u8; CHUNK as usize]> =
        ConstStaticCell::new([0; CHUNK as usize]);
    let chunk = CHUNK_BUF.take();
    let mut fill = 0usize;
    let mut seen = GEN.load(Ordering::SeqCst);
    loop {
        let (state, want) = STATE.lock(|o| {
            let o = o.borrow();
            (o.state, o.expect() as usize)
        });
        if state != State::Ready || want == 0 {
            // not receiving, or both buffers full: the host's next packet waits
            Timer::after(Duration::from_millis(1)).await;
            continue;
        }
        let mut pkt = [0u8; 64];
        let Ok(n) = ep.read(&mut pkt).await else {
            continue; // bus reset: the host starts over
        };
        STATE.lock(|o| {
            let mut o = o.borrow_mut();
            if o.state == State::Ready {
                o.touch(now_ms()); // the host is still sending
            }
        });
        let g = GEN.load(Ordering::SeqCst);
        if g != seen {
            seen = g; // a new update: what was collected belongs to the old one
            fill = 0;
        }
        // re-read: a begin / abort may have come while waiting for the packet
        let (state, want, received) = STATE.lock(|o| {
            let o = o.borrow();
            (o.state, o.expect() as usize, o.received)
        });
        if state != State::Ready {
            continue;
        }
        if fill + n > want {
            fail(ota::Error::Data); // more than announced
            fill = 0;
            continue;
        }
        chunk[fill..fill + n].copy_from_slice(&pkt[..n]);
        fill += n;
        if fill < want {
            continue;
        }
        let len = want as u32;
        BUFS.lock(|b| {
            b.borrow_mut()[((received / CHUNK) % ota::BUFFERS) as usize][..fill]
                .copy_from_slice(&chunk[..fill]);
        });
        STATE.lock(|o| o.borrow_mut().received(len));
        fill = 0;
        GOT.signal(());
    }
}
