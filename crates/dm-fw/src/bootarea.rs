//! Boot area update through the running firmware (the bootloader at 0x0, the partition table at
//! 0x8000) — the Rust counterpart of `main/bootarea.c`: staging, the checks and the commit with
//! the plans of `dm_core::bootarea`, on the raw flash chip (`esp-storage` does not guard the
//! boot area). `ota` drives it from its task; `docs/design/bootloader-ota.md` has the reasoning.
//!
//! The commit runs inside one [`crate::flash::with`] (core 1 parked, the samplers held): the cache
//! is off during every operation, so nothing but internal RAM may be touched by them — the staged
//! copy is read back from flash in pieces into a DRAM buffer, never taken from PSRAM. The checks
//! before it work on the PSRAM copies.

use core::cell::Cell;
use core::sync::atomic::{AtomicBool, Ordering};

use dm_core::bootarea::{
    self as ba, BlRef, Cause, FlashOps, INFO_DIRTY, INFO_SIZE, Info, MAX_PARTS, Plan, Range, Table,
};
use dm_core::hash::sha256;
use dm_core::ota::{Error, Target};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use esp_storage::FlashStorage;

use crate::psram;

/// A commit did not verify and none succeeded since (flag 1 of the boot info).
static DIRTY: AtomicBool = AtomicBool::new(false);
/// A commit is running: the health check must not restart the chip in the middle of it.
static COMMITTING: AtomicBool = AtomicBool::new(false);
/// The boot info of the last [`refresh_info`] (the control request answers from it: flash is
/// reachable only from a task that can wait for it).
static INFO: Mutex<CriticalSectionRawMutex, Cell<Info>> = Mutex::new(Cell::new(Info {
    generation: 0,
    flags: 0,
    idf_ver: [0; 32],
    bl_sha256: [0; 32],
    bl_length: 0,
    table_md5: [0; 16],
}));

/// True while a commit runs.
pub fn committing() -> bool {
    COMMITTING.load(Ordering::Acquire)
}

/// The OTA task: a commit starts / ends.
pub fn set_committing(on: bool) {
    COMMITTING.store(on, Ordering::Release);
}

/// The boot info (`OTA` IN, wValue 5).
pub fn info_bytes() -> [u8; INFO_SIZE] {
    let mut i = INFO.lock(Cell::get);
    i.flags = if DIRTY.load(Ordering::Acquire) {
        INFO_DIRTY
    } else {
        0
    };
    i.pack()
}

/// The staging area of a target: its flash address and capacity.
#[must_use]
pub fn stage(t: Target) -> (u32, u32) {
    match t {
        Target::Table => (ba::STAGE_TABLE, ba::CAP_TABLE),
        _ => (ba::STAGE_BL, ba::CAP_BOOTLOADER),
    }
}

/// The big buffers of the checks, in PSRAM (carved once at boot).
pub struct Bufs {
    stage: &'static mut [u8],
    cur: &'static mut [u8],
    raw: &'static mut [u8],
    tabs: &'static mut [Table],
    plan: &'static mut [Plan],
}

impl Bufs {
    /// Carves the buffers; `None` without PSRAM space.
    pub fn take() -> Option<Self> {
        Some(Self {
            stage: psram::take(ba::BL_MAX as usize, 0xFF_u8)?,
            cur: psram::take(ba::BL_MAX as usize, 0xFF_u8)?,
            raw: psram::take(ba::TABLE_SIZE as usize, 0xFF_u8)?,
            tabs: psram::take(2, Table::default())?,
            plan: psram::take(1, Plan::default())?,
        })
    }
}

/// A 4 KB RAM buffer for flash reads and writes (the OTA task's chunk buffer).
pub type Tmp = [u8; 4096];

/// Reads `dst.len()` bytes at `addr` through the internal RAM buffer `tmp`.
fn read_into(flash: &mut FlashStorage<'static>, addr: u32, dst: &mut [u8], tmp: &mut Tmp) -> bool {
    let mut at = addr;
    for c in dst.chunks_mut(tmp.len()) {
        let t = &mut tmp[..c.len()];
        if flash.read(at, t).is_err() {
            return false;
        }
        c.copy_from_slice(t);
        at += c.len() as u32;
    }
    true
}

/// What a new bootloader must match: the installed one's flash mode, this chip's revision.
fn bl_ref(flash: &mut FlashStorage<'static>, tmp: &mut Tmp) -> Option<BlRef> {
    let mut h = [0u8; 24];
    if !read_into(flash, 0, &mut h, tmp) || h[0] != 0xE9 {
        return None;
    }
    Some(BlRef {
        spi_mode: h[2],
        spi_speed_size: h[3],
        chip_rev: esp_hal::efuse::chip_revision().combined(),
    })
}

/// The bootloader at 0x0 into `buf`; its measured length, 0 if there is no well-formed image,
/// `None` when the read failed.
fn read_installed_bl(
    flash: &mut FlashStorage<'static>,
    buf: &mut [u8],
    tmp: &mut Tmp,
) -> Option<u32> {
    if !read_into(flash, 0, buf, tmp) {
        return None;
    }
    Some(ba::bl_measure(buf).unwrap_or(0))
}

/// Reads the boot area and keeps what [`info_bytes`] answers.
pub fn refresh_info(flash: &mut FlashStorage<'static>, b: &mut Bufs, tmp: &mut Tmp) {
    let mut i = Info::default();
    if let (Some(len), Some(r)) = (read_installed_bl(flash, b.cur, tmp), bl_ref(flash, tmp))
        && len > 0
    {
        let (c, bi) = ba::bl_check(&b.cur[..len as usize], &r);
        if matches!(c, Cause::Ok | Cause::BlGeneration) {
            i.generation = bi.generation;
            i.idf_ver = bi.idf_ver;
            i.bl_sha256 = bi.sha256;
            i.bl_length = bi.length;
        }
    }
    if read_into(flash, ba::TABLE_ADDR, b.raw, tmp)
        && ba::table_parse(b.raw, &mut b.tabs[0]) == Cause::Ok
    {
        i.table_md5 = b.tabs[0].md5;
    }
    INFO.lock(|c| c.set(i));
}

/// The commit's flash: erase, write from the staged copy (read back from the staging area),
/// verify against it.
struct Io<'a, F: FnMut()> {
    flash: &'a mut FlashStorage<'static>,
    tmp: &'a mut Tmp,
    /// Where the staged copy is in flash.
    base: u32,
    /// Called before every step (the OTA watchdog).
    touch: F,
}

impl<F: FnMut()> FlashOps for Io<'_, F> {
    fn erase(&mut self, addr: u32, len: u32) -> bool {
        self.flash.erase(addr, addr + len).is_ok()
    }

    fn write(&mut self, addr: u32, src: u32, len: u32) -> bool {
        let n = len as usize;
        if n > self.tmp.len()
            || self
                .flash
                .read(self.base + src, &mut self.tmp[..n])
                .is_err()
        {
            return false;
        }
        self.flash.write_nor(addr, &self.tmp[..n]).is_ok()
    }

    fn verify(&mut self, addr: u32, src: u32, len: u32) -> bool {
        let (staged, now) = self.tmp.split_at_mut(2048);
        let mut o = 0;
        while o < len {
            let n = (len - o).min(2048) as usize;
            if self
                .flash
                .read(self.base + src + o, &mut staged[..n])
                .is_err()
                || self.flash.read(addr + o, &mut now[..n]).is_err()
                || staged[..n] != now[..n]
            {
                return false;
            }
            o += n as u32;
        }
        true
    }

    /// The `cut_at` test hook: the chip resets as a power cut resets the CPU (nothing flushed).
    fn cut(&mut self) {
        // A power cut clears the RTC domain too: the PHY goes back to the USB-Serial-JTAG (the OTG
        // core's selection would survive a plain reset and leave nothing on the bus), and no
        // download-mode request is left.
        let rtc = esp_hal::peripherals::LPWR::regs();
        rtc.usb_conf().modify(|_, w| {
            w.sw_hw_usb_phy_sel().clear_bit();
            w.sw_usb_phy_sel().clear_bit();
            w.usb_pad_enable().clear_bit()
        });
        rtc.option1().write(|w| unsafe { w.bits(0) });
        // The reset itself through the RTC watchdog, as `tools/romreset.py` does: a system reset
        // incl. the RTC domain, ~15 ms from now. ROM `software_reset` (esp-hal's, what `restart`
        // ends with) did not take effect here, the app ran on with its USB deaf (found on HW).
        rtc.wdtwprotect().write(|w| unsafe { w.bits(0x50D8_3AA1) });
        rtc.wdtconfig1().write(|w| unsafe { w.bits(2000) });
        rtc.wdtconfig0()
            .write(|w| unsafe { w.bits((1 << 31) | (5 << 28) | (1 << 8) | 2) });
        rtc.wdtwprotect().write(|w| unsafe { w.bits(0) });
        loop {
            core::hint::spin_loop();
        }
    }

    fn step(&mut self, _i: usize) {
        (self.touch)();
    }
}

/// Runs a plan; `Err` carries the tries used.
fn run_plan(
    flash: &mut FlashStorage<'static>,
    tmp: &mut Tmp,
    base: u32,
    plan: &Plan,
    cut: u8,
    touch: impl FnMut(),
) -> Result<(), (Error, u32)> {
    DIRTY.store(true, Ordering::Release);
    let mut io = Io {
        flash,
        tmp,
        base,
        touch,
    };
    let (ok, tries) = ba::run(plan, &mut io, usize::from(cut));
    if ok {
        DIRTY.store(false, Ordering::Release);
        Ok(())
    } else {
        Err((Error::Commit, tries))
    }
}

/// Checks the staged copy of `t` (`size` bytes), compares it with what is installed and commits
/// it. `Ok` = committed and verified (the caller reboots); `Err((Error::Same, 0))` = nothing to
/// do; else the error and its detail (the [`Cause`] or the tries). `cut` is the `cut_at` test
/// hook (0 = none). `need_storage`: the table must keep a `storage` partition (the settings).
pub fn commit(
    flash: &mut FlashStorage<'static>,
    b: &mut Bufs,
    tmp: &mut Tmp,
    t: Target,
    size: u32,
    cut: u8,
    touch: impl FnMut(),
) -> Result<(), (Error, u32)> {
    let (base, _) = stage(t);
    let r = if t == Target::Table {
        commit_table(flash, b, tmp, base, cut, touch)
    } else {
        commit_bootloader(flash, b, tmp, base, size, cut, touch)
    };
    if matches!(r, Err((Error::Commit, _))) {
        refresh_info(flash, b, tmp); // what is left of the boot area
    }
    r
}

fn commit_bootloader(
    flash: &mut FlashStorage<'static>,
    b: &mut Bufs,
    tmp: &mut Tmp,
    base: u32,
    size: u32,
    cut: u8,
    touch: impl FnMut(),
) -> Result<(), (Error, u32)> {
    let n = size as usize;
    if n > b.stage.len() || !read_into(flash, base, &mut b.stage[..n], tmp) {
        return Err((Error::Write, u32::MAX));
    }
    let Some(cur_len) = read_installed_bl(flash, b.cur, tmp) else {
        return Err((Error::Write, u32::MAX));
    };
    let Some(r) = bl_ref(flash, tmp) else {
        return Err((Error::BadImage, Cause::BlMagic as u32));
    };
    let (c, info) = ba::bl_check(&b.stage[..n], &r);
    if c != Cause::Ok {
        return Err((Error::BadImage, c as u32));
    }
    if cur_len == size && sha256(&b.cur[..n]) == info.sha256 {
        return Err((Error::Same, 0));
    }
    b.plan[0] = Plan::bootloader(size);
    run_plan(flash, tmp, base, &b.plan[0], cut, touch)
}

fn commit_table(
    flash: &mut FlashStorage<'static>,
    b: &mut Bufs,
    tmp: &mut Tmp,
    base: u32,
    cut: u8,
    touch: impl FnMut(),
) -> Result<(), (Error, u32)> {
    if !read_into(flash, base, &mut b.stage[..ba::TABLE_SIZE as usize], tmp)
        || !read_into(flash, ba::TABLE_ADDR, b.raw, tmp)
    {
        return Err((Error::Write, u32::MAX));
    }
    let (cur_t, neu_t) = b.tabs.split_at_mut(1);
    let (cur_t, neu_t) = (&mut cur_t[0], &mut neu_t[0]);
    let c = ba::table_parse(&b.stage[..ba::TABLE_SIZE as usize], neu_t);
    if c != Cause::Ok {
        return Err((Error::Incompat, c as u32));
    }
    if ba::table_parse(b.raw, cur_t) != Cause::Ok {
        return Err((Error::Incompat, Cause::TCurrent as u32));
    }
    if cur_t.md5 == neu_t.md5 {
        return Err((Error::Same, 0));
    }
    // the rescue hook must be in the bootloader that runs next
    let installed = read_installed_bl(flash, b.cur, tmp).filter(|&l| l > 0);
    let (Some(len), Some(r)) = (installed, bl_ref(flash, tmp)) else {
        return Err((Error::NeedBl, Cause::BlSize as u32));
    };
    let (c, bi) = ba::bl_check(&b.cur[..len as usize], &r);
    if c != Cause::Ok || bi.generation < ba::MIN_GENERATION {
        return Err((Error::NeedBl, bi.generation));
    }
    let mut erase = [Range::default(); MAX_PARTS];
    // the settings live in `storage`: this firmware needs it
    let n = ba::table_compat(cur_t, neu_t, true, &mut erase)
        .map_err(|c| (Error::Incompat, c as u32))?;
    b.plan[0] = Plan::table(&erase[..n]);
    run_plan(flash, tmp, base, &b.plan[0], cut, touch)
}
