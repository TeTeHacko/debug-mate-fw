//! Identifying the board in the XIAO socket — port of `dm_target.c` (pure logic):
//!
//! - [`core_name`]: Cortex-M core from the SCB CPUID register read over SWD.
//! - [`nrf52_name`]: nRF52 part / package / memories from its FICR.
//! - [`nrf52_app`]: where the running application starts (Nordic MBR + `SoftDevice` or not).
//! - [`Verscan`]: streaming search of firmware version strings in flash read in chunks (a match
//!   may straddle chunk boundaries).
//! - [`uart_line`]: what a target says about itself on the UART at boot (ESP ROM banner, ESP-IDF
//!   bootloader, firmware banners).
//!
//! The C code works on NUL-terminated `char` buffers of a fixed size; here [`FixedStr`] plays that
//! role (capacity `N` = the C buffer size minus the NUL, silent truncation, content cut at the
//! first NUL byte like a C string).

use core::fmt::{self, Write};

/// A fixed-capacity byte string with C `snprintf` semantics: at most `N` bytes, silently
/// truncated, and — as a C string — ending at the first NUL byte.
///
/// Holds raw bytes (a target's UART output need not be UTF-8); [`FixedStr::as_str`] returns the
/// valid UTF-8 prefix.
#[derive(Clone, Copy, Debug)]
pub struct FixedStr<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> Default for FixedStr<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> FixedStr<N> {
    /// An empty string.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    /// `bytes` up to the first NUL, truncated to `N` bytes.
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let mut s = Self::new();
        s.push_bytes(bytes);
        s
    }

    /// Appends `bytes` (up to the first NUL), truncated to the capacity.
    pub fn push_bytes(&mut self, bytes: &[u8]) {
        let cstr = bytes
            .iter()
            .position(|&b| b == 0)
            .map_or(bytes, |z| &bytes[..z]);
        let n = cstr.len().min(N - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&cstr[..n]);
        self.len += n;
    }

    /// The content.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// The content as text: its valid UTF-8 prefix (all of it for the ASCII strings these
    /// functions produce).
    #[must_use]
    pub fn as_str(&self) -> &str {
        match core::str::from_utf8(self.as_bytes()) {
            Ok(s) => s,
            Err(e) => core::str::from_utf8(&self.buf[..e.valid_up_to()]).unwrap_or(""),
        }
    }

    /// Length in bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// No content (`s[0] == 0` in C).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl<const N: usize> Write for FixedStr<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.push_bytes(s.as_bytes());
        Ok(())
    }
}

impl<const N: usize> PartialEq for FixedStr<N> {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const N: usize> Eq for FixedStr<N> {}

impl<const N: usize> PartialEq<str> for FixedStr<N> {
    fn eq(&self, other: &str) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const N: usize> PartialEq<&str> for FixedStr<N> {
    fn eq(&self, other: &&str) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const N: usize> fmt::Display for FixedStr<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Port of `dm_target_core_name()`: "Cortex-M4", "Cortex-M0+", "Cortex-M33", … from CPUID
/// (0xE000ED00); `None` if not a known ARM core.
#[must_use]
pub fn core_name(cpuid: u32) -> Option<&'static str> {
    if cpuid >> 24 != 0x41 {
        return None; // implementer: ARM
    }
    match (cpuid >> 4) & 0xFFF {
        // PARTNO
        0xC20 => Some("Cortex-M0"),
        0xC60 => Some("Cortex-M0+"),
        0xC23 => Some("Cortex-M3"),
        0xC24 => Some("Cortex-M4"),
        0xC27 => Some("Cortex-M7"),
        0xD20 => Some("Cortex-M23"),
        0xD21 => Some("Cortex-M33"),
        _ => None,
    }
}

/// Port of `dm_target_nrf52_name()`: nRF52 FICR INFO block (0x10000100…): `part`, `variant` (4
/// ASCII chars, big endian), `package`, RAM and flash in KB. Gives e.g.
/// `"nRF52840-QIAA, 1024 KB flash, 256 KB RAM"`; `None` if PART is not an nRF52 part (then the
/// chip is not an nRF52 or its FICR is not readable).
#[must_use]
pub fn nrf52_name(
    part: u32,
    variant: u32,
    package: u32,
    ram_kb: u32,
    flash_kb: u32,
) -> Option<FixedStr<63>> {
    if part >> 8 != 0x528 || !matches!(flash_kb, 192 | 256 | 512 | 1024) {
        return None;
    }
    // VARIANT holds 4 ASCII characters, e.g. 0x41414430 = "AAD0"; the package code (QI, CK, …)
    // and the first two variant characters make the ordering code: nRF52840-QIAA.
    let pkg = match package {
        0x2004 => "QI",
        0x2005 => "CK",
        0x2000 => "QF",
        _ => "",
    };
    let v = [(variant >> 24) as u8, (variant >> 16) as u8];
    let printable = v.iter().all(u8::is_ascii_uppercase);
    let mut s = FixedStr::new();
    let _ = write!(s, "nRF{part:05X}");
    if !pkg.is_empty() {
        let _ = write!(s, "-{pkg}");
        if printable {
            s.push_bytes(&v);
        }
    }
    let _ = write!(s, ", {flash_kb} KB flash, {ram_kb} KB RAM");
    Some(s)
}

/// Port of `dm_target_nrf52_app()`: where an nRF52's application starts, from `word0` (flash 0x0,
/// the initial stack pointer), `sd_magic` and `sd_size` (0x3004 / 0x3008, the `SoftDevice` info
/// structure). With the Nordic MBR at 0x0 (its fixed stack 0x20000400) and a `SoftDevice`, the
/// application starts right after the `SoftDevice` (returned). 0: no MBR — the image at 0x0 is the
/// firmware itself, and whatever lies above it (an earlier firmware a small image did not erase)
/// does not run, so it must not be reported.
#[must_use]
pub fn nrf52_app(word0: u32, sd_magic: u32, sd_size: u32) -> u32 {
    if word0 != 0x2000_0400 || sd_magic != 0x51B1_E5DB {
        return 0;
    }
    if (0x1000..0x10_0000).contains(&sd_size) {
        sd_size
    } else {
        0
    }
}

/// Longest version string kept (`DM_VERSCAN_MAX`).
pub const VERSCAN_MAX: usize = 32;
/// An FW-ID (name + version) as long as the UART path takes (`DM_VERSCAN_FWID`).
pub const VERSCAN_FWID: usize = 47;
/// Longest match: `"FW-ID: "` + 47 characters + end (`DM_VERSCAN_TAIL`).
pub const VERSCAN_TAIL: usize = 56;

/// Result of looking for a string at a position of a possibly incomplete buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Match {
    /// Not there.
    No,
    /// May continue past the end of the buffer (needs more data).
    More,
    /// Found; the payload is a length (meaning per matcher).
    Found(usize),
}

fn is_hex(c: u8) -> bool {
    c.is_ascii_digit() || (b'a'..=b'f').contains(&c)
}

/// `"v<d+>.<d+>.<d+>-tth<7 hex>[+]"` at the start of `s`: the total length.
fn match_tth(s: &[u8]) -> Match {
    let n = s.len();
    let mut i = 0;
    if i >= n {
        return Match::More;
    }
    if s[i] != b'v' {
        return Match::No;
    }
    i += 1;
    for part in 0..3 {
        let start = i;
        while i < n && s[i].is_ascii_digit() {
            i += 1;
        }
        if i == n {
            return Match::More;
        }
        if i == start || i - start > 4 {
            return Match::No;
        }
        if part < 2 {
            if s[i] != b'.' {
                return Match::No;
            }
            i += 1;
        }
    }
    for &t in b"-tth" {
        if i == n {
            return Match::More;
        }
        if s[i] != t {
            return Match::No;
        }
        i += 1;
    }
    for _ in 0..7 {
        if i == n {
            return Match::More;
        }
        if !is_hex(s[i]) {
            return Match::No;
        }
        i += 1;
    }
    if i == n {
        return Match::More;
    }
    if s[i] == b'+' {
        i += 1;
    }
    Match::Found(i)
}

fn is_ver_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'+' | b'_')
}

/// Matches `key` at the start of `s`; `Ok(key.len())` or the early [`Match`].
fn match_key(s: &[u8], key: &[u8]) -> Result<usize, Match> {
    for (i, &k) in key.iter().enumerate() {
        if i == s.len() {
            return Err(Match::More);
        }
        if s[i] != k {
            return Err(Match::No);
        }
    }
    Ok(key.len())
}

/// `"UF2 Bootloader <version>"` at the start of `s`: `Found(length of the version)` (it starts
/// at offset 15).
fn match_uf2(s: &[u8]) -> Match {
    let kl = match match_key(s, b"UF2 Bootloader ") {
        Ok(k) => k,
        Err(m) => return m,
    };
    let n = s.len();
    let mut i = kl;
    while i < n && is_ver_char(s[i]) {
        i += 1;
    }
    if i == n {
        return Match::More;
    }
    let len = i - kl;
    if len != 0 && s[kl].is_ascii_digit() && len <= VERSCAN_MAX - 4 {
        Match::Found(len)
    } else {
        Match::No
    }
}

/// `"FW-ID: <name> <version>"` at the start of `s`: like [`match_uf2`] (printable characters up
/// to a NUL / CR / LF), `Found(length of the text after the key)` (offset 7).
fn match_fwid(s: &[u8]) -> Match {
    let kl = match match_key(s, b"FW-ID: ") {
        Ok(k) => k,
        Err(m) => return m,
    };
    let n = s.len();
    let mut i = kl;
    while i < n && (0x20..0x7F).contains(&s[i]) {
        i += 1;
    }
    if i == n {
        return Match::More;
    }
    if s[i] != 0 && s[i] != b'\r' && s[i] != b'\n' {
        return Match::No;
    }
    let len = i - kl;
    if len != 0 && len <= VERSCAN_FWID {
        Match::Found(len)
    } else {
        Match::No
    }
}

/// Firmware version search over flash read in arbitrary chunks (`dm_verscan_t`). Recognized:
///
/// - `MeshCore` TTH builds: `"v<maj>.<min>.<patch>-tth<7 hex>"` with an optional `'+'` (dirty
///   tree), the `FIRMWARE_VERSION` stamped by `tools/build_version.py` of the fork;
/// - otherwise the presence of the string `"MeshCore"` (upstream builds carry no unique version);
/// - the Adafruit nRF52 bootloader (XIAO nRF52840): `"UF2 Bootloader <version>"` (its
///   `INFO_UF2.TXT`) → [`Verscan::bootloader`] `"UF2 0.11.0-10-g307cfeb"`;
/// - any firmware that carries `"FW-ID: <name> <version>"` (the string it also prints on its UART
///   for the Mate, ended by a NUL / CR / LF): `"xiao-console v0.3.0"`.
///
/// The first TTH version / FW-ID / bootloader found wins.
#[derive(Clone, Debug)]
pub struct Verscan {
    /// End of the previous chunk (matches across boundaries).
    tail: [u8; VERSCAN_TAIL],
    tail_len: usize,
    /// The TTH version, e.g. `"v1.18.0-tth1a2b3c4"`.
    pub version: FixedStr<VERSCAN_MAX>,
    /// The UF2 bootloader, e.g. `"UF2 0.11.0-10-g307cfeb"`.
    pub bootloader: FixedStr<VERSCAN_MAX>,
    /// The FW-ID text, e.g. `"xiao-console v0.3.0"`.
    pub fwid: FixedStr<VERSCAN_FWID>,
    /// The string `"MeshCore"` was seen.
    pub meshcore: bool,
}

impl Default for Verscan {
    fn default() -> Self {
        Self::new()
    }
}

impl Verscan {
    /// Port of `dm_verscan_init()`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            tail: [0; VERSCAN_TAIL],
            tail_len: 0,
            version: FixedStr::new(),
            bootloader: FixedStr::new(),
            fwid: FixedStr::new(),
            meshcore: false,
        }
    }

    /// Scans a buffer (the previous tail + new data); port of the static `scan()`.
    fn scan(&mut self, s: &[u8]) {
        let n = s.len();
        for i in 0..n {
            if self.bootloader.is_empty()
                && s[i] == b'U'
                && let Match::Found(bl) = match_uf2(&s[i..])
            {
                self.bootloader = FixedStr::new();
                self.bootloader.push_bytes(b"UF2 ");
                self.bootloader.push_bytes(&s[i + 15..i + 15 + bl]);
            }
            if self.fwid.is_empty()
                && s[i] == b'F'
                && let Match::Found(len) = match_fwid(&s[i..])
            {
                self.fwid = FixedStr::from_bytes(&s[i + 7..i + 7 + len]);
            }
            if !self.meshcore && s[i..].starts_with(b"MeshCore") {
                self.meshcore = true;
            }
            if self.version.is_empty()
                && s[i] == b'v'
                && (i == 0 || !s[i - 1].is_ascii_digit())
                && let Match::Found(m) = match_tth(&s[i..])
                && m <= VERSCAN_MAX
            {
                self.version = FixedStr::from_bytes(&s[i..i + m]);
            }
        }
    }

    /// Port of `dm_verscan_feed()`: the next chunk of flash, any length.
    pub fn feed(&mut self, mut data: &[u8]) {
        // Scan tail + data together, so a string split between two chunks is still found; the part
        // of the tail that was already fully scanned cannot produce a new match start except near
        // its end, which is why only the last VERSCAN_TAIL - 1 bytes are kept.
        let mut buf = [0u8; VERSCAN_TAIL + 256];
        while !data.is_empty() {
            let take = data.len().min(256);
            buf[..self.tail_len].copy_from_slice(&self.tail[..self.tail_len]);
            buf[self.tail_len..self.tail_len + take].copy_from_slice(&data[..take]);
            let len = self.tail_len + take;
            self.scan(&buf[..len]);
            let keep = len.min(VERSCAN_TAIL - 1);
            self.tail[..keep].copy_from_slice(&buf[len - keep..len]);
            self.tail_len = keep;
            data = &data[take..];
        }
    }

    /// Port of `dm_verscan_found()`: a version or an FW-ID was found.
    #[must_use]
    pub fn found(&self) -> bool {
        !self.version.is_empty() || !self.fwid.is_empty()
    }

    /// Port of `dm_verscan_result()`: the firmware's FW-ID, `"MeshCore v1.18.0-tth1a2b3c4"`,
    /// `"MeshCore"` or `""` (nothing recognized).
    #[must_use]
    pub fn result(&self) -> FixedStr<VERSCAN_FWID> {
        let mut out = FixedStr::new();
        if !self.fwid.is_empty() {
            out = self.fwid;
        } else if !self.version.is_empty() {
            out.push_bytes(b"MeshCore ");
            out.push_bytes(self.version.as_bytes());
        } else if self.meshcore {
            out.push_bytes(b"MeshCore");
        }
        out
    }
}

/// Port of `dm_target_short()`: short board name for small spaces: the SWD chip up to its first
/// `','` (nRF without the package: `"nRF52840"`), else the chip the UART reported (`"ESP32-S3"`),
/// else `"board"` when something draws current, else `""`. `N` is the room (the C `cap - 1`).
#[must_use]
pub fn short<const N: usize>(swd_chip: &str, uart_chip: &str, present: bool) -> FixedStr<N> {
    let mut out = FixedStr::new();
    if !swd_chip.is_empty() {
        // up to the first ',' — and for nRF parts without the package code ("-QIAA")
        let b = swd_chip.as_bytes();
        let stops: &[u8] = if b.starts_with(b"nRF") { b",-" } else { b"," };
        let n = b.iter().position(|c| stops.contains(c)).unwrap_or(b.len());
        out.push_bytes(&b[..n]);
    } else if !uart_chip.is_empty() {
        out.push_bytes(uart_chip.as_bytes());
    } else if present {
        out.push_bytes(b"board");
    }
    out
}

/// Input of [`rows`] (`dm_target_desc_t`); empty strings mean "unknown".
#[derive(Clone, Copy, Debug, Default)]
pub struct Desc<'a> {
    /// SWD chip, as from [`nrf52_name`] (or a core name).
    pub chip: &'a str,
    /// Chip the UART reported.
    pub uart_chip: &'a str,
    /// Firmware found over SWD.
    pub firmware: &'a str,
    /// Firmware the UART reported.
    pub uart_firmware: &'a str,
    /// Bootloader found over SWD.
    pub bootloader: &'a str,
    /// Bootloader the UART reported.
    pub uart_bootloader: &'a str,
    /// Draws current.
    pub present: bool,
    /// An SWD probe finished since the board appeared.
    pub probed: bool,
    /// It answered on SWD.
    pub swd: bool,
    /// SWD IDCODE.
    pub idcode: u32,
    /// Cortex-M CPUID.
    pub cpuid: u32,
    /// FICR DEVICEID words.
    pub deviceid: [u32; 2],
}

/// Most rows [`rows`] gives (`DM_TARGET_ROWS`).
pub const ROWS: usize = 7;

/// One label / value row (`dm_target_row_t`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Row {
    /// "chip", "core", "MEM", "FW", "BL", "SWD", "ID".
    pub label: &'static str,
    /// The value (the C `char value[48]`).
    pub value: FixedStr<47>,
}

/// The rows of the board summary page: [`Rows::as_slice`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Rows {
    rows: [Row; ROWS],
    len: usize,
}

impl Rows {
    /// The filled rows.
    #[must_use]
    pub fn as_slice(&self) -> &[Row] {
        &self.rows[..self.len]
    }

    /// Number of rows; 0 when no board.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// No rows (no board).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn push(&mut self, label: &'static str, fill: impl FnOnce(&mut FixedStr<47>)) {
        let mut value = FixedStr::new();
        fill(&mut value);
        self.rows[self.len] = Row { label, value };
        self.len += 1;
    }
}

fn first<'a>(a: &'a str, b: &'a str) -> &'a str {
    if !a.is_empty() {
        a
    } else if !b.is_empty() {
        b
    } else {
        ""
    }
}

/// Port of `dm_target_rows()`: the board summary page: what is known about the board as label /
/// value rows (only rows with a value). chip / firmware / bootloader from SWD win over what the
/// UART said. Empty when nothing is known and nothing draws current (no board).
#[must_use]
pub fn rows(d: &Desc<'_>) -> Rows {
    let mut r = Rows::default();
    let chip = d.chip.as_bytes();
    let cn = chip.iter().position(|&c| c == b',').unwrap_or(chip.len());
    if cn > 0 {
        r.push("chip", |v| v.push_bytes(&chip[..cn]));
    } else if !d.uart_chip.is_empty() {
        r.push("chip", |v| v.push_bytes(d.uart_chip.as_bytes()));
    } else if d.present {
        r.push("chip", |v| v.push_bytes(b"unknown"));
    } else {
        return r;
    }
    if d.cpuid != 0
        && let Some(core) = core_name(d.cpuid)
    {
        r.push("core", |v| v.push_bytes(core.as_bytes()));
    }
    if chip.get(cn) == Some(&b',') {
        let m = &chip[cn + 1..];
        let m = if m.first() == Some(&b' ') { &m[1..] } else { m };
        r.push("MEM", |v| v.push_bytes(m));
    }
    let fw = first(d.firmware, d.uart_firmware);
    if !fw.is_empty() {
        r.push("FW", |v| v.push_bytes(fw.as_bytes()));
    }
    let bl = first(d.bootloader, d.uart_bootloader);
    if !bl.is_empty() {
        r.push("BL", |v| v.push_bytes(bl.as_bytes()));
    }
    if d.swd {
        r.push("SWD", |v| {
            let _ = write!(v, "{:08X}", d.idcode);
        });
    } else if d.probed && d.present {
        r.push("SWD", |v| v.push_bytes(b"no answer"));
    }
    if d.deviceid[0] != 0 || d.deviceid[1] != 0 {
        r.push("ID", |v| {
            let _ = write!(v, "{:08X}{:08X}", d.deviceid[1], d.deviceid[0]);
        });
    }
    r
}

/// What a UART line tells about the target (`dm_target_uart_t`). Fields are filled only when the
/// line carries them. Recognized: the ESP ROM banner `"ESP-ROM:esp32s3-…"`, the ESP-IDF 2nd stage
/// bootloader `"boot: ESP-IDF v…"` (→ bootloader), `"App version: …"`, and `"FW-ID: <name>
/// <version>"` — a line any firmware can print at boot on the XIAO UART (D6 = TX) to be
/// identified by the Mate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UartInfo {
    /// `"ESP32-S3"`, `"ESP32-C3"`, … from the ESP ROM banner.
    pub chip: FixedStr<23>,
    /// `"app 2026.11.3-abc"`, an FW-ID, …
    pub firmware: FixedStr<47>,
    /// `"ESP-IDF v6.1.1"` from the 2nd stage bootloader.
    pub bootloader: FixedStr<31>,
}

/// Copies the token after `key` (up to a space / CR / LF / end) of `line`, at most 31 bytes, as a
/// C string. `None` if the key is absent or the token is empty.
fn token_after(line: &[u8], key: &[u8]) -> Option<FixedStr<31>> {
    let kl = key.len();
    let at = line.windows(kl).position(|w| w == key)?;
    let s = at + kl;
    let e = line[s..]
        .iter()
        .position(|&c| matches!(c, b' ' | b'\r' | b'\n'))
        .map_or(line.len(), |p| s + p);
    if e == s {
        return None;
    }
    Some(FixedStr::from_bytes(&line[s..e]))
}

/// Port of `dm_target_uart_line()`: feeds one UART line; `true` if it changed `out`.
pub fn uart_line(line: &[u8], out: &mut UartInfo) -> bool {
    // ESP ROM: "ESP-ROM:esp32s3-20210327" → "ESP32-S3"
    if let Some(tok) = token_after(line, b"ESP-ROM:") {
        let t = tok.as_bytes();
        let t = t.iter().position(|&c| c == b'-').map_or(t, |d| &t[..d]);
        let mut chip = FixedStr::<23>::from_bytes(b"ESP32");
        if t.starts_with(b"esp32") && t.len() > 5 {
            let suffix = &t[5..];
            chip = FixedStr::new();
            chip.push_bytes(b"ESP32-");
            chip.push_bytes(&[suffix[0].to_ascii_uppercase()]);
            chip.push_bytes(&suffix[1..suffix.len().min(9)]);
        }
        if out.chip != chip {
            out.chip = chip;
            return true;
        }
        return false;
    }
    // ESP-IDF bootloader: "I (27) boot: ESP-IDF v6.1.1 2nd stage bootloader"
    if let Some(tok) = token_after(line, b"boot: ESP-IDF ") {
        let mut bl = FixedStr::<31>::from_bytes(b"ESP-IDF ");
        bl.push_bytes(&tok.as_bytes()[..tok.len().min(23)]);
        if out.bootloader != bl {
            out.bootloader = bl;
            return true;
        }
        return false;
    }
    // A firmware announcing itself for the Mate: "FW-ID: <name> <version>" (rest of the line).
    if let Some(i) = line.windows(7).position(|w| w == b"FW-ID: ") {
        let s = i + 7;
        let mut e = line.len();
        while e > s && matches!(line[e - 1], b'\r' | b' ') {
            e -= 1;
        }
        let n = (e - s).min(47);
        let fw = FixedStr::<47>::from_bytes(&line[s..s + n]);
        if n != 0 && out.firmware != fw {
            out.firmware = fw;
            return true;
        }
        return false;
    }
    // ESP-IDF's "App version: <v>" (when the console is on this UART).
    if let Some(tok) = token_after(line, b"App version: ") {
        let mut fw = FixedStr::<47>::from_bytes(b"app ");
        fw.push_bytes(tok.as_bytes());
        if out.firmware != fw {
            out.firmware = fw;
            return true;
        }
    }
    false
}
