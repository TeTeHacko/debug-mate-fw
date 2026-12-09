//! Identifying the board in the XIAO socket — the Rust twin of `tests/native/test_target.cpp`.
use std::fmt::Write as _;

use dm_core::target::{
    self, Desc, UartInfo, Verscan, core_name, nrf52_app, nrf52_name, rows, short, uart_line,
};

#[test]
fn core_and_nrf52() {
    assert_eq!(core_name(0x410F_C241), Some("Cortex-M4"), "nRF52840 CPUID");
    assert_eq!(
        core_name(0x410C_C601),
        Some("Cortex-M0+"),
        "SAMD21 / RP2040 CPUID"
    );
    assert_eq!(core_name(0x410F_D214), Some("Cortex-M33"));
    assert!(
        core_name(0).is_none() && core_name(0x420F_C241).is_none(),
        "unknown"
    );

    // The X8: PART 0x52840, VARIANT "AAD0", PACKAGE 0x2004 (QI), 256 KB RAM, 1024 KB flash.
    let s = nrf52_name(0x52840, 0x4141_4430, 0x2004, 256, 1024).expect("nRF52840");
    assert_eq!(s, "nRF52840-QIAA, 1024 KB flash, 256 KB RAM");
    let s = nrf52_name(0x52832, 0x4141_4230, 0x2000, 64, 512).unwrap();
    assert_eq!(s, "nRF52832-QFAA, 512 KB flash, 64 KB RAM");
    let s = nrf52_name(0x52840, 0xFFFF_FFFF, 0xFFFF_FFFF, 256, 1024).unwrap();
    assert_eq!(
        s, "nRF52840, 1024 KB flash, 256 KB RAM",
        "unknown package / variant"
    );
    // a known package with an unprintable variant keeps just the package
    let s = nrf52_name(0x52840, 0xFFFF_FFFF, 0x2005, 256, 1024).unwrap();
    assert_eq!(s, "nRF52840-CK, 1024 KB flash, 256 KB RAM");
    assert!(
        nrf52_name(0xFFFF_FFFF, 0, 0, 0, 0).is_none(),
        "erased / unreadable FICR"
    );
    assert!(nrf52_name(0x51822, 0, 0, 0, 0).is_none(), "not nRF52");

    // MeshCore on a XIAO nRF52840: MBR (stack 0x20000400), S140 info at 0x3000 -> the application
    // at 0x27000
    assert_eq!(
        nrf52_app(0x2000_0400, 0x51B1_E5DB, 0x27000),
        0x27000,
        "MBR + SoftDevice"
    );
    // the test console flashed over it: its own vector table at 0x0, the SoftDevice info and the
    // old MeshCore left above it — that MeshCore does not run
    assert_eq!(
        nrf52_app(0x2004_0000, 0x51B1_E5DB, 0x27000),
        0,
        "no MBR: an image at 0x0"
    );
    assert_eq!(
        nrf52_app(0x2000_0400, 0xFFFF_FFFF, 0xFFFF_FFFF),
        0,
        "MBR without a SoftDevice"
    );
    assert_eq!(
        nrf52_app(0xFFFF_FFFF, 0xFFFF_FFFF, 0xFFFF_FFFF),
        0,
        "erased"
    );
}

fn replace(buf: &mut [u8], at: usize, with: &[u8]) {
    buf[at..at + with.len()].copy_from_slice(with);
}

fn scan_chunks(flash: &[u8], chunk: usize) -> String {
    let mut v = Verscan::new();
    for c in flash.chunks(chunk) {
        v.feed(c);
    }
    v.result().to_string()
}

#[test]
fn verscan() {
    let mut blob = vec![0xFFu8; 4000];
    replace(&mut blob, 100, b"MeshCore\0");
    replace(&mut blob, 1000, b"v1.16."); // upstream fallback literal: not a TTH version
    replace(&mut blob, 2500, b"v1.18.0-tth1a2b3c4\0");
    // Every chunk size, so the string straddles every possible boundary.
    for chunk in [1, 2, 3, 7, 13, 60, 64, 255, 256, 1000, 4096] {
        assert_eq!(
            scan_chunks(&blob, chunk),
            "MeshCore v1.18.0-tth1a2b3c4",
            "chunk {chunk}"
        );
    }

    // The Adafruit nRF52 bootloader's INFO_UF2.TXT (as in a XIAO nRF52840's flash at 0xFBDB8).
    let mut bl = vec![0xFFu8; 3000];
    replace(
        &mut bl,
        1990,
        b"UF2 Bootloader 0.11.0-10-g307cfeb\r\nModel: Seeed XIAO nRF52840\r\n",
    );
    for chunk in [1, 2, 5, 13, 60, 64, 4096] {
        let mut v = Verscan::new();
        for c in bl.chunks(chunk) {
            v.feed(c);
        }
        assert_eq!(v.bootloader, "UF2 0.11.0-10-g307cfeb", "chunk {chunk}");
    }
    let mut nv = Verscan::new();
    nv.feed(b"UF2 Bootloader \r\nUF2 Bootloader x.y ");
    assert!(
        nv.bootloader.is_empty(),
        "a version must start with a digit"
    );

    let mut dirty = blob.clone();
    replace(&mut dirty, 2500, b"v1.18.0-tth1a2b3c4+\0");
    assert_eq!(
        scan_chunks(&dirty, 60),
        "MeshCore v1.18.0-tth1a2b3c4+",
        "dirty build"
    );

    let mut up = vec![b'x'; 500];
    replace(&mut up, 10, b"MeshCore");
    assert_eq!(
        scan_chunks(&up, 60),
        "MeshCore",
        "upstream MeshCore without a unique version"
    );
    assert!(scan_chunks(&[0u8; 500], 60).is_empty(), "nothing");

    let bad = [&[b' '; 100][..], b"v1.18.0-tth1a2b3", &[b' '; 50]].concat();
    assert!(
        scan_chunks(&bad, 60).is_empty(),
        "6 hex digits are not a version"
    );
    let pre = [&[b' '; 100][..], b"2v1.18.0-tth1a2b3c4 ", &[b' '; 50]].concat();
    assert!(
        scan_chunks(&pre, 60).is_empty(),
        "must not start inside a number"
    );

    // A firmware's FW-ID (tools/xiao-console: in .rodata, NUL-terminated; CR LF in a banner too)
    let mut fw = vec![0xFFu8; 3000];
    let id = b"FW-ID: xiao-console v0.2.0-6-g6cf8d15-dirty\0"; // 37 characters
    replace(&mut fw, 1789, id);
    for chunk in [1, 2, 3, 7, 13, 60, 64, 4096] {
        assert_eq!(
            scan_chunks(&fw, chunk),
            "xiao-console v0.2.0-6-g6cf8d15-dirty",
            "chunk {chunk}"
        );
    }
    let mut both = blob.clone();
    replace(
        &mut both,
        3000,
        &[&b"FW-ID: budka 2.1.0\r\n"[..], &[0u8; 8]].concat(),
    );
    assert_eq!(
        scan_chunks(&both, 60),
        "budka 2.1.0",
        "an FW-ID wins over a MeshCore version"
    );
    // C: std::string(50, ' ') + "FW-ID: \0" + std::string(50, ' ') (the literal ends at its NUL)
    let empty = [&[b' '; 50][..], b"FW-ID: ", &[b' '; 50]].concat();
    assert!(scan_chunks(&empty, 60).is_empty(), "empty FW-ID");
    let binary = [&[b' '; 50][..], b"FW-ID: abc\x01def", &[b' '; 50]].concat();
    assert!(
        scan_chunks(&binary, 60).is_empty(),
        "binary right after: not a string"
    );
}

#[test]
fn uart_lines() {
    let mut t = UartInfo::default();
    let rom = b"ESP-ROM:esp32s3-20210327";
    assert!(uart_line(rom, &mut t) && t.chip == "ESP32-S3", "{}", t.chip);
    assert!(!uart_line(rom, &mut t), "same again -> no change");
    let c3 = b"ESP-ROM:esp32c3-api1-20210207";
    assert!(uart_line(c3, &mut t) && t.chip == "ESP32-C3", "{}", t.chip);
    let boot = b"I (27) boot: ESP-IDF v6.1.1 2nd stage bootloader";
    assert!(uart_line(boot, &mut t) && t.bootloader == "ESP-IDF v6.1.1" && t.firmware.is_empty());
    let app = b"I (310) app_init: App version: 2026.11.3-abc";
    assert!(
        uart_line(app, &mut t) && t.firmware == "app 2026.11.3-abc",
        "{}",
        t.firmware
    );
    let id = b"FW-ID: garden-node v2026.12.06-1a2b3c4 rev4\r";
    assert!(
        uart_line(id, &mut t) && t.firmware == "garden-node v2026.12.06-1a2b3c4 rev4",
        "{}",
        t.firmware
    );
    assert!(!uart_line(id, &mut t), "same again");
    assert_eq!(
        t.bootloader, "ESP-IDF v6.1.1",
        "the app does not overwrite the bootloader"
    );
    assert!(!uart_line(b"FW-ID: ", &mut t), "empty id ignored");
    let mut u = UartInfo::default();
    assert!(
        !uart_line(b"some other line with ESP and boot words", &mut u)
            && u.chip.is_empty()
            && u.firmware.is_empty(),
        "noise"
    );
}

#[test]
fn short_names() {
    let s = short::<23>("nRF52840-QIAA, 1024 KB flash, 256 KB RAM", "", true);
    assert_eq!(s, "nRF52840");
    assert_eq!(short::<23>("Cortex-M0+", "", true), "Cortex-M0+");
    assert_eq!(short::<23>("", "ESP32-S3", true), "ESP32-S3");
    assert_eq!(short::<23>("", "", true), "board");
    assert!(short::<23>("", "", false).is_empty(), "nothing");
    assert_eq!(short::<5>("nRF52840, x", "", true), "nRF52", "truncated");
}

fn rows_text(d: &Desc<'_>) -> String {
    let r = rows(d);
    assert_eq!(r.len(), r.as_slice().len());
    assert!(r.len() <= target::ROWS);
    let mut all = String::new();
    for row in r.as_slice() {
        write!(all, "{}={};", row.label, row.value).unwrap();
    }
    all
}

#[test]
fn rows_pages() {
    assert!(rows_text(&Desc::default()).is_empty(), "no board");
    assert!(rows(&Desc::default()).is_empty());

    let x8 = Desc {
        chip: "nRF52840-QIAA, 1024 KB flash, 256 KB RAM",
        firmware: "MeshCore v1.19.0-tth1bdf4ef",
        bootloader: "UF2 0.11.0-10-g307cfeb",
        uart_firmware: "ignored: SWD wins",
        present: true,
        probed: true,
        swd: true,
        idcode: 0x2BA0_1477,
        cpuid: 0x410F_C241,
        deviceid: [0x89ab_cdef, 0x0123_4567],
        ..Desc::default()
    };
    assert_eq!(
        rows_text(&x8),
        "chip=nRF52840-QIAA;core=Cortex-M4;MEM=1024 KB flash, 256 KB RAM;\
         FW=MeshCore v1.19.0-tth1bdf4ef;BL=UF2 0.11.0-10-g307cfeb;SWD=2BA01477;\
         ID=0123456789ABCDEF;"
    );

    let esp = Desc {
        uart_chip: "ESP32-S3",
        uart_firmware: "app 2026.11.3-abc",
        uart_bootloader: "ESP-IDF v6.1.1",
        present: true,
        probed: true,
        ..Desc::default()
    };
    assert_eq!(
        rows_text(&esp),
        "chip=ESP32-S3;FW=app 2026.11.3-abc;BL=ESP-IDF v6.1.1;SWD=no answer;"
    );

    let bare = Desc {
        present: true,
        ..Desc::default()
    };
    assert_eq!(rows_text(&bare), "chip=unknown;", "present, not probed yet");
}
