//! Reading the C firmware's settings out of its ESP-IDF NVS partition (read-only), so that the
//! Rust firmware starts with them after the C → Rust switch.
//!
//! The NVS layout (ESP-IDF `nvs_flash`, page format v1 / v2): 4 KB pages, each a 32-byte header
//! (`state`, `seq`, `version`, …), a 32-byte bitmap of its 126 entries (2 bits each: `11` empty,
//! `10` written, `00` erased) and the entries of 32 bytes: `ns`, `type`, `span`, `chunk`, CRC,
//! a 16-byte key, 8 bytes of data. A namespace is an entry in namespace 0 of type `u8` whose key
//! is its name and whose data its index; an `i32` (type `0x14`) holds its value in the data's
//! first 4 bytes, little endian. A key rewritten later lives in a page with a higher `seq` (the
//! old entry is erased; after an interrupted write both may be marked written: the later wins).

/// Bytes of a page.
pub const PAGE: usize = 4096;
const ENTRIES: usize = 126;
const ENTRY: usize = 32;
const FIRST_ENTRY: usize = 64;
/// Page states that hold entries: active, full, being freed.
const PAGE_STATES: [u32; 3] = [0xFFFF_FFFE, 0xFFFF_FFFC, 0xFFFF_FFF8];
const TYPE_U8: u8 = 0x01;
const TYPE_I32: u8 = 0x14;
const WRITTEN: u8 = 0b10;

fn le32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Whether a 16-byte key field holds `key` (NUL-terminated or filling it).
fn key_is(field: &[u8], key: &str) -> bool {
    let k = key.as_bytes();
    k.len() <= field.len() && field[..k.len()] == *k && field.get(k.len()).is_none_or(|&b| b == 0)
}

/// The pages that hold entries, in write order (by `seq`): up to 16 of them.
fn pages(nvs: &[u8]) -> ([usize; 16], usize) {
    let mut found = [(0u32, 0usize); 16];
    let mut n = 0;
    for (i, page) in nvs.chunks_exact(PAGE).enumerate() {
        let state = le32(page, 0);
        let version = page[8];
        if PAGE_STATES.contains(&state) && (version == 0xFE || version == 0xFF) && n < found.len() {
            found[n] = (le32(page, 4), i);
            n += 1;
        }
    }
    found[..n].sort_unstable_by_key(|&(seq, _)| seq);
    let mut out = [0usize; 16];
    for (o, &(_, i)) in out.iter_mut().zip(&found[..n]) {
        *o = i;
    }
    (out, n)
}

/// Calls `f(ns, type, key field, data)` for every written entry, pages in write order.
fn for_each_entry(nvs: &[u8], mut f: impl FnMut(u8, u8, &[u8], &[u8])) {
    let (order, n) = pages(nvs);
    for &p in &order[..n] {
        let page = &nvs[p * PAGE..(p + 1) * PAGE];
        let mut i = 0;
        while i < ENTRIES {
            let state = (page[32 + i / 4] >> ((i % 4) * 2)) & 0b11;
            let e = &page[FIRST_ENTRY + i * ENTRY..FIRST_ENTRY + (i + 1) * ENTRY];
            let span = usize::from(e[2]).max(1);
            if state == WRITTEN {
                f(e[0], e[1], &e[8..24], &e[24..32]);
                i += span; // a string / blob continues in the next entries
            } else {
                i += 1;
            }
        }
    }
}

/// The `i32` stored under `key` in `namespace`, or `None` (no such namespace / key, another type).
#[must_use]
pub fn get_i32(nvs: &[u8], namespace: &str, key: &str) -> Option<i32> {
    let mut ns = None;
    for_each_entry(nvs, |n, t, k, d| {
        if n == 0 && t == TYPE_U8 && key_is(k, namespace) {
            ns = Some(d[0]);
        }
    });
    let ns = ns?;
    let mut value = None;
    for_each_entry(nvs, |n, t, k, d| {
        if n == ns && t == TYPE_I32 && key_is(k, key) {
            value = Some(i32::from_le_bytes([d[0], d[1], d[2], d[3]]));
        }
    });
    value
}
