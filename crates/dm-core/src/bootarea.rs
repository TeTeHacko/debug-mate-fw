//! Update of the boot area (the 2nd-stage bootloader at flash 0x0 and the partition table at
//! 0x8000) through the running firmware: pure logic, port of `dm_bootarea.c`, tested over the
//! vectors shared with the C firmware and the Python checker (`tests/vectors/bootarea`). The
//! firmware stages what the host sends, calls the checks here on the copy read back from flash,
//! then runs a commit plan. `docs/design/bootloader-ota.md` has the reasoning; the section
//! numbers below refer to it.

use crate::hash::{md5, sha256};

/// The bootloader at 0x0 ends where the table starts.
pub const BL_MAX: u32 = 0x8000;
/// Where the partition table lives.
pub const TABLE_ADDR: u32 = 0x8000;
/// One sector; the entries live in its first 0xC00 bytes.
pub const TABLE_SIZE: u32 = 0x1000;
/// Flash sector.
pub const SECTOR: u32 = 0x1000;
/// The flash chip's size (8 MB).
pub const FLASH_SIZE: u32 = 0x80_0000;
/// Unallocated gap between `phy_init` and `ota_0` (IDF 6.1).
pub const STAGE_START: u32 = 0x1_2000;
/// Staging area of a table (one sector).
pub const STAGE_TABLE: u32 = 0x1_7000;
/// Staging area of a bootloader.
pub const STAGE_BL: u32 = 0x1_8000;
/// End of the staging area.
pub const STAGE_END: u32 = 0x2_0000;
/// The rescue hook (4.3) came with generation 2.
pub const MIN_GENERATION: u32 = 2;
/// Capacity of the bootloader staging area (an OTA of target bootloader).
pub const CAP_BOOTLOADER: u32 = 0x8000;
/// Capacity of the table staging area.
pub const CAP_TABLE: u32 = 0x1000;

const BL_HDR: u32 = 24;
const BL_CHIP_ESP32S3: u16 = 9;
const BL_IRAM: (u32, u32) = (0x403C_0000, 0x403E_0000);
const BL_DRAM: (u32, u32) = (0x3FCE_0000, 0x3FD0_0000);
const BL_DESC_MAGIC: u8 = 0x50;
const BL_DESC_SIZE: u32 = 80;
const TABLE_MAX_LEN: u32 = 0xC00;
const ENTRY: u32 = 32;
const PART_MAGIC: u16 = 0x50AA;
const MD5_MAGIC: u16 = 0xEBEB;
const PTYPE_APP: u8 = 0;
const PTYPE_DATA: u8 = 1;
const PSUB_COREDUMP: u8 = 3;

/// Why a check said no; the discriminants are the wire values (the `esp_err` detail of an error
/// status), the same as `dm_ba_err_t`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Cause {
    /// Accepted.
    Ok = 0,
    /// Empty, truncated, larger than 0x8000, or its length is not what its segments say.
    BlSize,
    /// Not 0xE9.
    BlMagic,
    /// Another chip, or a revision range that does not cover this chip.
    BlChip,
    /// SPI mode / size / frequency differ from the running bootloader's.
    BlFlashMode,
    /// A segment outside the bootloader's IRAM / DRAM, or too many.
    BlSegment,
    /// The 8-bit checksum is wrong.
    BlChecksum,
    /// No appended SHA-256.
    BlNoHash,
    /// The appended SHA-256 is wrong (the ROM would still boot it).
    BlSha,
    /// No `esp_bootloader_desc_t` at the start of the first segment.
    BlNoDesc,
    /// Generation below [`MIN_GENERATION`].
    BlGeneration,
    /// Table, rule 1: magic, end marker, first record empty, too long.
    TFormat,
    /// Rule 1: no MD5 record.
    TNoMd5,
    /// Rule 1: the MD5 record does not match.
    TMd5,
    /// Rule 1: outside the flash, or an empty partition.
    TRange,
    /// Rule 1: not 4 KB aligned (apps 64 KB).
    TAlign,
    /// Rule 1: two partitions overlap.
    TOverlap,
    /// Rule 1: an empty or duplicate label.
    TLabel,
    /// Rule 2: nvs / otadata / `phy_init` / `ota_0` / `ota_1` missing or different.
    TFixed,
    /// Rule 3: a partition overlaps the boot area or the staging area.
    TReserved,
    /// Rule 4: more than one coredump partition.
    TCoredump,
    /// Rule 4: no storage partition and the firmware needs one.
    TStorage,
    /// The table in flash is not valid (nothing to compare with).
    TCurrent,
}

impl Cause {
    /// The name the shared vectors use.
    #[must_use]
    pub fn name(self) -> &'static str {
        const N: [&str; 23] = [
            "OK",
            "BL_SIZE",
            "BL_MAGIC",
            "BL_CHIP",
            "BL_FLASHMODE",
            "BL_SEGMENT",
            "BL_CHECKSUM",
            "BL_NOHASH",
            "BL_SHA",
            "BL_NODESC",
            "BL_GENERATION",
            "T_FORMAT",
            "T_NOMD5",
            "T_MD5",
            "T_RANGE",
            "T_ALIGN",
            "T_OVERLAP",
            "T_LABEL",
            "T_FIXED",
            "T_RESERVED",
            "T_COREDUMP",
            "T_STORAGE",
            "T_CURRENT",
        ];
        N[self as usize]
    }

    /// 5.1: the rule (1–4) a table cause belongs to; 0 for no cause or a bootloader cause.
    #[must_use]
    pub fn rule(self) -> u8 {
        match self {
            Cause::TFormat
            | Cause::TNoMd5
            | Cause::TMd5
            | Cause::TRange
            | Cause::TAlign
            | Cause::TOverlap
            | Cause::TLabel => 1,
            Cause::TFixed => 2,
            Cause::TReserved => 3,
            Cause::TCoredump | Cause::TStorage => 4,
            _ => 0,
        }
    }
}

fn rd32(p: &[u8]) -> u32 {
    u32::from_le_bytes([p[0], p[1], p[2], p[3]])
}

fn rd16(p: &[u8]) -> u16 {
    u16::from_le_bytes([p[0], p[1]])
}

// ── bootloader image ──

/// What the running bootloader and chip say a new image must match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlRef {
    /// Header byte 2.
    pub spi_mode: u8,
    /// Header byte 3.
    pub spi_speed_size: u8,
    /// This chip's revision, major * 100 + minor.
    pub chip_rev: u16,
}

/// What a checked bootloader image says about itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct BlInfo {
    /// The image's own length, the appended hash included.
    pub length: u32,
    /// `esp_bootloader_desc_t.version`.
    pub generation: u32,
    /// The IDF version string, NUL-padded.
    pub idf_ver: [u8; 32],
    /// SHA-256 of the whole image.
    pub sha256: [u8; 32],
}

/// The length of the image that starts at `img` (header + segments + checksum + the appended
/// hash), from its structure only; `None` when it does not hold together within the slice.
#[must_use]
pub fn bl_measure(img: &[u8]) -> Option<u32> {
    let avail = img.len() as u32;
    if avail < BL_HDR || img[0] != 0xE9 || img[1] == 0 || img[1] > 16 {
        return None;
    }
    let mut off = BL_HDR;
    for _ in 0..img[1] {
        if off + 8 > avail {
            return None;
        }
        let len = rd32(&img[off as usize + 4..]);
        if len > BL_MAX || off + 8 + len > avail {
            return None;
        }
        off += 8 + len;
    }
    let mut end = (off + 16) & !15; // the checksum is the last byte of a 16-byte block
    if img[23] == 1 {
        end += 32;
    }
    (end <= avail && end <= BL_MAX).then_some(end)
}

fn in_range(addr: u32, len: u32, (lo, hi): (u32, u32)) -> bool {
    addr >= lo && addr <= hi && len <= hi - addr
}

/// 4.2. The returned info is filled whenever the image has a readable structure (even when a
/// later check fails). The generation is checked last: [`Cause::BlGeneration`] means "a valid
/// image, but older than the minimum", which is what the image at 0x0 can be (every release
/// before the rescue hook) — only a new image must not.
#[must_use]
pub fn bl_check(img: &[u8], r: &BlRef) -> (Cause, BlInfo) {
    let mut info = BlInfo::default();
    let len = img.len() as u32;
    if !(BL_HDR..=BL_MAX).contains(&len) {
        return (Cause::BlSize, info);
    }
    if img[0] != 0xE9 {
        return (Cause::BlMagic, info);
    }
    if rd16(&img[12..]) != BL_CHIP_ESP32S3
        || r.chip_rev < rd16(&img[15..])
        || r.chip_rev > rd16(&img[17..])
    {
        return (Cause::BlChip, info);
    }
    if img[2] != r.spi_mode || img[3] != r.spi_speed_size {
        return (Cause::BlFlashMode, info);
    }
    if bl_measure(img) != Some(len) {
        return (Cause::BlSize, info);
    }
    let mut off = BL_HDR;
    let mut sum = 0xEF_u8;
    let (mut first_data, mut first_len) = (0u32, 0u32);
    let mut bad = Cause::Ok;
    if !in_range(rd32(&img[4..]), 0, BL_IRAM) {
        bad = Cause::BlSegment;
    }
    for i in 0..img[1] {
        let addr = rd32(&img[off as usize..]);
        let l = rd32(&img[off as usize + 4..]);
        if !in_range(addr, l, BL_IRAM) && !in_range(addr, l, BL_DRAM) {
            bad = Cause::BlSegment;
        }
        if i == 0 {
            first_data = off + 8;
            first_len = l;
        }
        for &b in &img[off as usize + 8..(off + 8 + l) as usize] {
            sum ^= b;
        }
        off += 8 + l;
    }
    let padded = (off + 16) & !15;
    info.length = len;
    info.sha256 = sha256(img);
    let has_desc = first_len >= BL_DESC_SIZE && img[first_data as usize] == BL_DESC_MAGIC;
    if has_desc {
        info.generation = rd32(&img[first_data as usize + 4..]);
        info.idf_ver
            .copy_from_slice(&img[first_data as usize + 8..first_data as usize + 40]);
    }
    if bad != Cause::Ok {
        return (bad, info);
    }
    if img[padded as usize - 1] != sum {
        return (Cause::BlChecksum, info);
    }
    if img[23] != 1 {
        return (Cause::BlNoHash, info);
    }
    if sha256(&img[..padded as usize]) != img[padded as usize..padded as usize + 32] {
        return (Cause::BlSha, info);
    }
    if !has_desc {
        return (Cause::BlNoDesc, info);
    }
    let c = if info.generation < MIN_GENERATION {
        Cause::BlGeneration
    } else {
        Cause::Ok
    };
    (c, info)
}

// ── partition table ──

/// Partition entries a table can hold (0xC00 / 32, less the MD5 record).
pub const MAX_PARTS: usize = 95;

/// One partition of a parsed table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Part {
    /// Partition type.
    pub ptype: u8,
    /// Partition subtype.
    pub subtype: u8,
    /// Flash offset.
    pub offset: u32,
    /// Size in bytes.
    pub size: u32,
    /// Flags (encrypted, readonly).
    pub flags: u32,
    /// Label, NUL-padded.
    pub label: [u8; 16],
}

impl Part {
    /// The label up to its first NUL.
    #[must_use]
    pub fn label(&self) -> &[u8] {
        let n = self.label.iter().position(|&c| c == 0).unwrap_or(16);
        &self.label[..n]
    }
}

/// A parsed partition table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Table {
    /// The partitions.
    pub part: [Part; MAX_PARTS],
    /// How many of them are used.
    pub n: usize,
    /// The table's MD5 record.
    pub md5: [u8; 16],
}

impl Default for Table {
    fn default() -> Self {
        Self {
            part: [Part::default(); MAX_PARTS],
            n: 0,
            md5: [0; 16],
        }
    }
}

impl Table {
    /// The used partitions.
    #[must_use]
    pub fn parts(&self) -> &[Part] {
        &self.part[..self.n]
    }

    fn find(&self, label: &[u8]) -> Option<&Part> {
        self.parts().iter().find(|p| p.label() == label)
    }
}

fn overlap(a: u32, asz: u32, b: u32, bsz: u32) -> bool {
    a < b + bsz && b < a + asz
}

/// Rule 1 on `raw` (at most 0xC00 bytes are read). Returns the cause, the table is filled as far
/// as it was read.
#[must_use]
pub fn table_parse(raw: &[u8], t: &mut Table) -> Cause {
    *t = Table::default();
    let max = (raw.len() as u32).min(TABLE_MAX_LEN) / ENTRY;
    let (mut md5_found, mut ended, mut md5_at) = (false, false, 0u32);
    for i in 0..max {
        let e = &raw[(i * ENTRY) as usize..];
        let magic = rd16(e);
        let blank = magic == 0xFFFF && e[2] == 0xFF && e[3] == 0xFF;
        if md5_found {
            // nothing but the end marker may follow the MD5 record
            if blank {
                ended = true;
                break;
            }
            return Cause::TFormat;
        }
        if magic == PART_MAGIC {
            if t.n >= MAX_PARTS {
                return Cause::TFormat;
            }
            let mut p = Part {
                ptype: e[2],
                subtype: e[3],
                offset: rd32(&e[4..]),
                size: rd32(&e[8..]),
                flags: rd32(&e[28..]),
                label: [0; 16],
            };
            p.label.copy_from_slice(&e[12..28]);
            t.part[t.n] = p;
            t.n += 1;
        } else if magic == MD5_MAGIC {
            md5_found = true;
            md5_at = i;
            t.md5.copy_from_slice(&e[16..32]);
        } else if i != 0 && blank {
            ended = true;
            break;
        } else {
            return Cause::TFormat;
        }
    }
    if !ended {
        return Cause::TFormat;
    }
    if !md5_found {
        return Cause::TNoMd5;
    }
    if md5(&raw[..(md5_at * ENTRY) as usize]) != t.md5 {
        return Cause::TMd5;
    }
    let ps = t.parts();
    if ps
        .iter()
        .any(|p| p.size == 0 || p.offset > FLASH_SIZE || p.size > FLASH_SIZE - p.offset)
    {
        return Cause::TRange;
    }
    if ps.iter().any(|p| {
        let align = if p.ptype == PTYPE_APP {
            0x1_0000
        } else {
            0x1000
        };
        p.offset % align != 0 || p.size % 0x1000 != 0
    }) {
        return Cause::TAlign;
    }
    for (i, a) in ps.iter().enumerate() {
        if ps[i + 1..]
            .iter()
            .any(|b| overlap(a.offset, a.size, b.offset, b.size))
        {
            return Cause::TOverlap;
        }
    }
    for (i, a) in ps.iter().enumerate() {
        if a.label[0] == 0 || ps[i + 1..].iter().any(|b| a.label() == b.label()) {
            return Cause::TLabel;
        }
    }
    Cause::Ok
}

/// A flash range.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Range {
    /// Start.
    pub offset: u32,
    /// Length.
    pub size: u32,
}

fn same_geometry(a: &Part, b: &Part) -> bool {
    a.ptype == b.ptype && a.subtype == b.subtype && a.offset == b.offset && a.size == b.size
}

/// Rules 2–4 of `neu` against `cur` (both parsed). `need_storage`: the running firmware needs the
/// `storage` partition (Rust). Fills `erase` with the partitions of `neu` whose (type, subtype,
/// offset, size) is new or different — they are erased by the update (5.1) — and returns how many.
///
/// # Errors
/// The [`Cause`] of the first rule (2–4) the table breaks.
pub fn table_compat(
    cur: &Table,
    neu: &Table,
    need_storage: bool,
    erase: &mut [Range; MAX_PARTS],
) -> Result<usize, Cause> {
    for l in [&b"nvs"[..], b"otadata", b"phy_init", b"ota_0", b"ota_1"] {
        match (cur.find(l), neu.find(l)) {
            (Some(a), Some(b)) if same_geometry(a, b) && a.flags == b.flags => {}
            _ => return Err(Cause::TFixed),
        }
    }
    for p in neu.parts() {
        if overlap(p.offset, p.size, 0, 0x9000)
            || overlap(p.offset, p.size, STAGE_START, STAGE_END - STAGE_START)
        {
            return Err(Cause::TReserved);
        }
    }
    let coredumps = neu
        .parts()
        .iter()
        .filter(|p| p.ptype == PTYPE_DATA && p.subtype == PSUB_COREDUMP)
        .count();
    if coredumps > 1 {
        return Err(Cause::TCoredump);
    }
    if need_storage && neu.find(b"storage").is_none_or(|p| p.ptype != PTYPE_DATA) {
        return Err(Cause::TStorage);
    }
    let mut n = 0;
    for p in neu.parts() {
        if !cur.parts().iter().any(|c| same_geometry(p, c)) {
            erase[n] = Range {
                offset: p.offset,
                size: p.size,
            };
            n += 1;
        }
    }
    Ok(n)
}

// ── commit plans (5.3, 6.3) ──

/// What one step of a commit does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum OpKind {
    /// Erase `[addr, addr + len)`: whole sectors.
    #[default]
    Erase,
    /// Program `flash[addr…]` with `staged[src…]`, `len` bytes.
    Write,
    /// `flash[addr…]` must equal `staged[src…]`, `len` bytes.
    Verify,
}

/// One step of a commit plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Op {
    /// What to do.
    pub kind: OpKind,
    /// Flash address.
    pub addr: u32,
    /// Offset in the staged copy.
    pub src: u32,
    /// Length.
    pub len: u32,
}

/// Steps a plan can hold.
pub const MAX_OPS: usize = 112;
/// Tries of a commit (the first included).
pub const TRIES: u32 = 3;

/// A commit plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The steps.
    pub op: [Op; MAX_OPS],
    /// How many of them are used.
    pub n: usize,
    /// A failed verify starts over at this step (the first erase of the boot area itself).
    pub restart: usize,
    /// The `cut_at` test hook (6.2): 1..3 → the number of steps completed when the chip is reset:
    /// `[0]` after the first erase, `[1]` in the middle, `[2]` right before the last write
    /// (header / first entry).
    pub cut: [usize; 3],
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            op: [Op::default(); MAX_OPS],
            n: 0,
            restart: 0,
            cut: [0; 3],
        }
    }
}

impl Plan {
    /// The used steps.
    #[must_use]
    pub fn ops(&self) -> &[Op] {
        &self.op[..self.n]
    }

    fn add(&mut self, kind: OpKind, addr: u32, src: u32, len: u32) {
        self.op[self.n] = Op {
            kind,
            addr,
            src,
            len,
        };
        self.n += 1;
    }

    /// Bootloader of `len` bytes: erase sector 0, erase + write sectors 1…n−1, write bytes
    /// 0x100…, the header (0x00–0xFF) last, verify. `src` = `addr`.
    #[must_use]
    pub fn bootloader(len: u32) -> Self {
        let mut p = Self::default();
        let sectors = len.div_ceil(SECTOR);
        p.add(OpKind::Erase, 0, 0, SECTOR); // from here the ROM rejects 0x0
        for k in 1..sectors {
            let at = k * SECTOR;
            let l = (len - at).min(SECTOR);
            p.add(OpKind::Erase, at, at, SECTOR);
            p.add(OpKind::Write, at, at, l);
        }
        let first = len.min(SECTOR);
        if first > 0x100 {
            p.add(OpKind::Write, 0x100, 0x100, first - 0x100);
        }
        p.cut[2] = p.n;
        p.add(OpKind::Write, 0, 0, first.min(0x100)); // the header page: last
        p.add(OpKind::Verify, 0, 0, len);
        p.restart = 0;
        p.cut[0] = 1;
        p.cut[1] = (1 + sectors.saturating_sub(1) as usize).min(p.cut[2]);
        p
    }

    /// Table (staged as one 0x1000 sector, 0xFF-padded): erase the changed partitions, erase
    /// 0x8000, write bytes 0x20…, the first entry (0x00–0x1F) last, verify. `src` = `addr` −
    /// 0x8000. A retry starts at the erase of 0x8000.
    #[must_use]
    pub fn table(erase: &[Range]) -> Self {
        let mut p = Self::default();
        for r in erase {
            p.add(OpKind::Erase, r.offset, 0, r.size);
        }
        p.restart = p.n;
        p.cut[0] = p.n;
        p.add(OpKind::Erase, TABLE_ADDR, 0, TABLE_SIZE); // from here the rescue hook takes over
        p.cut[1] = p.n;
        p.add(OpKind::Write, TABLE_ADDR + ENTRY, ENTRY, TABLE_SIZE - ENTRY);
        p.cut[2] = p.n;
        p.add(OpKind::Write, TABLE_ADDR, 0, ENTRY); // the first entry: last
        p.add(OpKind::Verify, TABLE_ADDR, 0, TABLE_SIZE);
        p
    }
}

/// The flash, as [`run`] sees it. Each step returns false on an I/O error (it counts as a failed
/// try).
pub trait FlashOps {
    /// Erases `[addr, addr + len)`.
    fn erase(&mut self, addr: u32, len: u32) -> bool;
    /// Programs `len` bytes at `addr` with the staged copy from `src`.
    fn write(&mut self, addr: u32, src: u32, len: u32) -> bool;
    /// Reads `len` bytes at `addr` back and compares them with the staged copy from `src`.
    fn verify(&mut self, addr: u32, src: u32, len: u32) -> bool;
    /// The test hook: resets the chip; [`run`] goes on if it returns (host tests).
    fn cut(&mut self) {}
    /// Progress: called before every step with its index (the firmware keeps the OTA watchdog quiet).
    fn step(&mut self, _i: usize) {}
}

/// Runs the plan: steps in order; a failed step or verify restarts at `p.restart`, [`TRIES`]
/// times in all. `cut_code` 1..3 (0 = none) resets through [`FlashOps::cut`] in the first try.
/// Returns (committed and verified, tries used).
pub fn run(p: &Plan, io: &mut impl FlashOps, mut cut_code: usize) -> (bool, u32) {
    let (mut start, mut tries) = (0, 0u32);
    loop {
        let mut ok = true;
        let mut i = start;
        while i < p.n && ok {
            if (1..=3).contains(&cut_code) && tries == 0 && i == p.cut[cut_code - 1] {
                cut_code = 0;
                io.cut();
            }
            io.step(i);
            let o = &p.op[i];
            ok = match o.kind {
                OpKind::Erase => io.erase(o.addr, o.len),
                OpKind::Write => io.write(o.addr, o.src, o.len),
                OpKind::Verify => io.verify(o.addr, o.src, o.len),
            };
            i += 1;
        }
        tries += 1;
        if ok {
            return (true, tries);
        }
        if tries >= TRIES {
            return (false, tries);
        }
        start = p.restart;
    }
}

// ── info (IN wValue 5) ──

/// Size of the packed boot info (`"<IB3x32s32sI16s"`).
pub const INFO_SIZE: usize = 92;
/// [`Info::flags`]: a commit did not verify and nothing has been committed since.
pub const INFO_DIRTY: u8 = 1;

/// The boot area as the Mate sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Info {
    /// Bootloader generation (0 = unknown).
    pub generation: u32,
    /// [`INFO_DIRTY`].
    pub flags: u8,
    /// IDF version of the bootloader.
    pub idf_ver: [u8; 32],
    /// SHA-256 of the bootloader image.
    pub bl_sha256: [u8; 32],
    /// 0 = no valid image at 0x0.
    pub bl_length: u32,
    /// All zero = the table at 0x8000 is not valid.
    pub table_md5: [u8; 16],
}

impl Info {
    /// Port of `dm_ba_info_pack()`.
    #[must_use]
    pub fn pack(&self) -> [u8; INFO_SIZE] {
        let mut o = [0u8; INFO_SIZE];
        o[0..4].copy_from_slice(&self.generation.to_le_bytes());
        o[4] = self.flags;
        o[8..40].copy_from_slice(&self.idf_ver);
        o[40..72].copy_from_slice(&self.bl_sha256);
        o[72..76].copy_from_slice(&self.bl_length.to_le_bytes());
        o[76..92].copy_from_slice(&self.table_md5);
        o
    }
}
