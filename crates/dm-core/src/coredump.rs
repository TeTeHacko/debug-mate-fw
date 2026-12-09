//! The summary of a stored crash core dump as `key=value` lines for the host (`DM_REQ_COREDUMP`;
//! pure formatting) — port of `dm_coredump.c`. The firmware fills it from
//! `esp_core_dump_get_summary()` at boot; `dmctl coredump` parses it and symbolizes the backtrace
//! with the app's ELF (matched by `elf_sha`, the first characters of the ELF file's SHA-256).

/// Maximum backtrace depth (`DM_COREDUMP_BT_MAX`).
pub const BT_MAX: usize = 16;

/// State of the stored dump (`dm_coredump_state_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// A partition table without "coredump" (installed before it).
    #[default]
    NoPartition,
    /// No crash stored.
    None,
    /// A dump whose checksum does not match.
    Corrupt,
    /// A valid dump.
    Ok,
}

impl State {
    fn text(self) -> &'static str {
        match self {
            Self::NoPartition => "no-partition",
            Self::None => "none",
            Self::Corrupt => "corrupt",
            Self::Ok => "ok",
        }
    }
}

/// Crash summary (`dm_coredump_t`). Strings are NUL-terminated C-style buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Coredump {
    /// State of the dump.
    pub state: State,
    /// Bytes of the dump (`DM_REQ_COREDUMP_READ`).
    pub size: u32,
    /// Crashing task name.
    pub task: [u8; 16],
    /// Program counter.
    pub pc: u32,
    /// Backtrace.
    pub bt: [u32; BT_MAX],
    /// Number of valid backtrace entries (clamped to [`BT_MAX`] when formatting).
    pub depth: u32,
    /// The backtrace could not be followed to its end.
    pub corrupted: bool,
    /// Exception cause.
    pub exc_cause: u32,
    /// Exception virtual address.
    pub exc_vaddr: u32,
    /// The panic reason, e.g. "`abort()` was called at PC 0x42… on core 0".
    pub reason: [u8; 96],
    /// Hex prefix of the crashing app's ELF SHA-256.
    pub elf_sha: [u8; 17],
}

impl Default for Coredump {
    fn default() -> Self {
        Self {
            state: State::default(),
            size: 0,
            task: [0; 16],
            pc: 0,
            bt: [0; BT_MAX],
            depth: 0,
            corrupted: false,
            exc_cause: 0,
            exc_vaddr: 0,
            reason: [0; 96],
            elf_sha: [0; 17],
        }
    }
}

/// Bounded writer with `snprintf` semantics: always leaves room for the NUL, truncates silently.
struct Out<'a> {
    buf: &'a mut [u8],
    n: usize,
}

impl Out<'_> {
    fn put(&mut self, s: &[u8]) {
        let room = self.buf.len() - self.n - 1;
        let take = s.len().min(room);
        self.buf[self.n..self.n + take].copy_from_slice(&s[..take]);
        self.n += take;
        self.buf[self.n] = 0;
    }

    fn put_str(&mut self, s: &str) {
        self.put(s.as_bytes());
    }

    /// `%.{max}s`: at most `max` bytes, stopping at a NUL.
    fn put_cstr(&mut self, s: &[u8], max: usize) {
        let s = &s[..s.len().min(max)];
        let len = s.iter().position(|&b| b == 0).unwrap_or(s.len());
        self.put(&s[..len]);
    }

    fn put_dec(&mut self, v: u32) {
        let mut tmp = [0u8; 10];
        let mut i = tmp.len();
        let mut v = v;
        loop {
            i -= 1;
            tmp[i] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        self.put(&tmp[i..]);
    }

    /// `0x%08lx`.
    fn put_hex8(&mut self, v: u32) {
        let mut tmp = [0u8; 10];
        tmp[0] = b'0';
        tmp[1] = b'x';
        for k in 0..8 {
            tmp[2 + k] = b"0123456789abcdef"[((v >> (28 - 4 * k)) & 0xF) as usize];
        }
        self.put(&tmp);
    }
}

/// Port of `dm_coredump_text()`: `"state=ok\nsize=…\ntask=…\npc=0x…\nbt=0x… 0x…\nbt_corrupted=0\n
/// cause=…\nvaddr=0x…\nelf_sha=…\nreason=…\n"`; only `"state=…\n"` without a dump (plus `size=`
/// for a corrupt one). Writes a NUL-terminated string into `out` (truncated to fit) and returns
/// its length (≤ `out.len() - 1`; 0 for an empty buffer).
pub fn text(c: &Coredump, out: &mut [u8]) -> usize {
    if out.is_empty() {
        return 0;
    }
    out[0] = 0;
    let mut o = Out { buf: out, n: 0 };
    o.put_str("state=");
    o.put_str(c.state.text());
    o.put_str("\n");
    if c.state == State::Corrupt {
        o.put_str("size=");
        o.put_dec(c.size);
        o.put_str("\n");
    }
    if c.state != State::Ok {
        return o.n;
    }
    o.put_str("size=");
    o.put_dec(c.size);
    o.put_str("\ntask=");
    o.put_cstr(&c.task, 15);
    o.put_str("\npc=");
    o.put_hex8(c.pc);
    o.put_str("\nbt=");
    let depth = (c.depth as usize).min(BT_MAX);
    for (i, &addr) in c.bt[..depth].iter().enumerate() {
        if i > 0 {
            o.put_str(" ");
        }
        o.put_hex8(addr);
    }
    o.put_str("\nbt_corrupted=");
    o.put_str(if c.corrupted { "1" } else { "0" });
    o.put_str("\ncause=");
    o.put_dec(c.exc_cause);
    o.put_str("\nvaddr=");
    o.put_hex8(c.exc_vaddr);
    o.put_str("\nelf_sha=");
    o.put_cstr(&c.elf_sha, 16);
    o.put_str("\nreason=");
    o.put_cstr(&c.reason, 95);
    o.put_str("\n");
    o.n
}

/// A panic location's file as short as it stays clear (the crash record keeps 96 bytes): a crate
/// from the cargo registry as `crate-x.y.z/src/…` (no `…/.cargo/registry/src/<index>/` before it),
/// the workspace's own files relative to it (no build-container prefix such as `/w/`).
#[must_use]
pub fn short_panic_file(file: &str) -> &str {
    if let Some(i) = file.find("/registry/src/") {
        let rest = &file[i + "/registry/src/".len()..];
        // skip the index directory (index.crates.io-…)
        return rest.find('/').map_or(rest, |j| &rest[j + 1..]);
    }
    for prefix in ["/w/", "./"] {
        if let Some(rest) = file.strip_prefix(prefix) {
            return rest;
        }
    }
    file
}
