//! Port of `tests/native/test_coredump.cpp`: the crash summary text `dmctl coredump` parses.
use dm_core::coredump::{Coredump, State, text};

fn set(dst: &mut [u8], s: &str) {
    dst[..s.len()].copy_from_slice(s.as_bytes());
    dst[s.len()] = 0;
}

fn out_str(out: &[u8]) -> &str {
    let n = out.iter().position(|&b| b == 0).unwrap();
    std::str::from_utf8(&out[..n]).unwrap()
}

#[test]
fn summary_text() {
    let mut c = Coredump::default();
    let mut out = [0u8; 512];
    c.state = State::NoPartition;
    text(&c, &mut out);
    assert_eq!(out_str(&out), "state=no-partition\n");
    c.state = State::None;
    text(&c, &mut out);
    assert_eq!(out_str(&out), "state=none\n");
    c.state = State::Corrupt;
    c.size = 4096;
    text(&c, &mut out);
    assert_eq!(out_str(&out), "state=corrupt\nsize=4096\n");

    c.state = State::Ok;
    c.size = 52312;
    set(&mut c.task, "TinyUSB");
    c.pc = 0x4037_a1b2;
    c.bt[0] = 0x4037_a1af;
    c.bt[1] = 0x4201_3f00;
    c.bt[2] = 0x4200_dead;
    c.depth = 3;
    c.exc_cause = 0;
    c.exc_vaddr = 0;
    set(&mut c.elf_sha, "0123456789abcdef");
    set(&mut c.reason, "crash test (dmctl coredump --crash-test)");
    let n = text(&c, &mut out);
    let want = "state=ok\nsize=52312\ntask=TinyUSB\npc=0x4037a1b2\nbt=0x4037a1af 0x42013f00 0x4200dead\n\
                bt_corrupted=0\ncause=0\nvaddr=0x00000000\nelf_sha=0123456789abcdef\n\
                reason=crash test (dmctl coredump --crash-test)\n";
    assert_eq!(out_str(&out), want);
    assert_eq!(n, want.len());

    c.depth = 40; // clamped to what the summary can hold
    c.bt = [0x4000_0000; 16];
    text(&c, &mut out);
    assert!(out_str(&out).contains("bt=0x40000000 "), "bt");
    let short_n = text(&c, &mut out[..20]);
    assert_eq!(short_n, 19, "truncated");
    assert_eq!(out_str(&out[..20]).len(), 19);
    assert_eq!(text(&c, &mut []), 0);
}

#[test]
fn short_panic_file_drops_registry_and_container_prefixes() {
    use dm_core::coredump::short_panic_file;
    assert_eq!(
        short_panic_file(
            "/home/esp/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/esp-hal-1.2.3/src/soc/esp32s3/mod.rs"
        ),
        "esp-hal-1.2.3/src/soc/esp32s3/mod.rs"
    );
    assert_eq!(
        short_panic_file("/w/crates/dm-fw/src/sniff.rs"),
        "crates/dm-fw/src/sniff.rs"
    );
    assert_eq!(
        short_panic_file("vendor/x/src/lib.rs"),
        "vendor/x/src/lib.rs"
    );
}
