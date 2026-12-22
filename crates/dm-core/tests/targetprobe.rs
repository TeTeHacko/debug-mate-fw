//! The SWD target probe against a fake memory, and the `TARGET` / `PINS` reply text.
use std::collections::HashMap;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use dm_core::nrfpins;
use dm_core::target::FixedStr;
use dm_core::targetprobe::{Info, Memory, Probe, State, identify, pins_text, text};

fn block_on<F: Future>(f: F) -> F::Output {
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    let mut f = pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

/// A flat memory: words by address, flash bytes by address; `block_calls` records every block read.
#[derive(Default)]
struct Fake {
    words: HashMap<u32, u32>,
    flash: HashMap<u32, u8>,
    block_calls: Vec<(u32, usize)>,
    /// `host_waiting` turns true after this many scan reads.
    interrupt_after: Option<usize>,
    pauses: usize,
}

impl Fake {
    /// An nRF52840 XIAO: FICR, the MBR + a `SoftDevice` of 0x27000 bytes, UF2 bootloader text.
    fn nrf52840() -> Self {
        let mut f = Self::default();
        for (a, v) in [
            (0xE000_ED00, 0x410F_C241),
            (0x1000_0100, 0x52840),
            (0x1000_0104, 0x4141_4430),
            (0x1000_0108, 0x2004),
            (0x1000_010C, 256),
            (0x1000_0110, 1024),
            (0x1000_0060, 0x1122_3344),
            (0x1000_0064, 0x5566_7788),
            (0x0, 0x2000_0400),
            (0x3004, 0x51B1_E5DB),
            (0x3008, 0x27000),
        ] {
            f.words.insert(a, v);
        }
        f
    }

    fn put(&mut self, addr: u32, bytes: &[u8]) {
        for (i, b) in bytes.iter().enumerate() {
            self.flash.insert(addr + i as u32, *b);
        }
    }
}

impl Memory for Fake {
    fn read32(&mut self, addr: u32) -> Option<u32> {
        self.words.get(&addr).copied()
    }
    fn read_block(&mut self, addr: u32, out: &mut [u32]) -> bool {
        self.block_calls.push((addr, out.len()));
        for (i, w) in out.iter_mut().enumerate() {
            let a = addr + 4 * i as u32;
            *w = u32::from_le_bytes(std::array::from_fn(|k| {
                self.flash.get(&(a + k as u32)).copied().unwrap_or(0xFF)
            }));
        }
        true
    }
    fn host_waiting(&mut self) -> bool {
        self.interrupt_after
            .is_some_and(|n| self.block_calls.len() >= n)
    }
    async fn pause(&mut self) {
        self.pauses += 1;
    }
}

#[test]
fn nrf52840_with_meshcore_and_uf2_bootloader() {
    let mut m = Fake::nrf52840();
    // Where the real UF2 bootloader keeps its version, not aligned to the scan's chunks.
    m.put(0xFBFEC, b"UF2 Bootloader 0.11.0-10-g307cfeb\0");
    m.put(0x28000 + 0x1234, b"MeshCore v1.19.0-tth1a2b3c4\0");
    let p = block_on(identify(&mut m, 0x2BA0_1477, true));
    assert!(p.swd && !p.interrupted);
    assert_eq!(p.idcode, 0x2BA0_1477);
    assert_eq!(p.cpuid, 0x410F_C241);
    assert_eq!(p.deviceid, [0x1122_3344, 0x5566_7788]);
    assert_eq!(p.chip, "nRF52840-QIAA, 1024 KB flash, 256 KB RAM");
    assert_eq!(p.bootloader, "UF2 0.11.0-10-g307cfeb");
    assert_eq!(p.firmware, "MeshCore v1.19.0-tth1a2b3c4");
    // The bootloader scan starts at 0xF4000; the app scan at the SoftDevice's end.
    assert_eq!(m.block_calls[0], (0xF4000, 15));
    assert!(m.block_calls.iter().any(|c| c.0 == 0x27000));
    assert!(m.pauses >= m.block_calls.len());
    assert!(
        m.block_calls.iter().all(|c| c.0 >= 0x27000),
        "nothing below the app"
    );
}

#[test]
fn fw_id_stops_the_scan_early() {
    let mut m = Fake::nrf52840();
    m.put(0x27100, b"FW-ID: xiao-console v0.3.0\0");
    let p = block_on(identify(&mut m, 1, true));
    assert_eq!(p.firmware, "xiao-console v0.3.0");
    assert!(
        m.block_calls
            .iter()
            .all(|c| c.0 < 0x27200 || c.0 >= 0xF4000),
        "stopped at the first hit"
    );
}

#[test]
fn no_mbr_means_own_image() {
    let mut m = Fake::nrf52840();
    m.words.insert(0x0, 0x2004_0000);
    m.put(0x30000, b"FW-ID: ghost v1\0");
    let p = block_on(identify(&mut m, 1, true));
    assert_eq!(p.firmware, "own image at 0x0 (no MBR)");
    assert!(m.block_calls.iter().all(|c| c.0 >= 0xF4000), "no app scan");
}

#[test]
fn host_interrupts_the_scan() {
    let mut m = Fake::nrf52840();
    m.interrupt_after = Some(3);
    let p = block_on(identify(&mut m, 1, true));
    assert!(p.interrupted);
    assert_eq!(m.block_calls.len(), 3);
    assert!(p.firmware.is_empty());
}

#[test]
fn other_chips() {
    // A Cortex-M0+ without a FICR.
    let mut m = Fake::default();
    m.words.insert(0xE000_ED00, 0x410C_C601);
    let p = block_on(identify(&mut m, 0x0BC1_2477, true));
    assert_eq!(p.chip, "Cortex-M0+");
    assert_eq!(p.deviceid, [0, 0]);
    assert!(m.block_calls.is_empty());
    // An unknown core.
    let mut m = Fake::default();
    m.words.insert(0xE000_ED00, 0x1234_5678);
    assert_eq!(block_on(identify(&mut m, 1, true)).chip, "unknown Cortex-M");
    // Read-protected: no memory.
    let mut m = Fake::nrf52840();
    let p = block_on(identify(&mut m, 0x2BA0_1477, false));
    assert_eq!(p.chip, "SWD target (memory not readable, protected?)");
    assert_eq!(p.cpuid, 0);
    assert!(p.swd);
}

#[test]
fn target_text_is_the_c_snprintf() {
    let info = Info {
        state: State::Done,
        present: true,
        probe: Probe {
            swd: true,
            idcode: 0x2BA0_1477,
            cpuid: 0x410F_C241,
            deviceid: [0x1122_3344, 0x5566_7788],
            probe_ms: 812,
            chip: FixedStr::from_bytes(b"nRF52840-QIAA, 1024 KB flash, 256 KB RAM"),
            firmware: FixedStr::from_bytes(b"MeshCore"),
            bootloader: FixedStr::from_bytes(b"UF2 0.11.0"),
            ..Probe::default()
        },
        ..Info::new()
    };
    let mut out = [0u8; 512];
    let n = text(&info, &mut out);
    assert_eq!(
        std::str::from_utf8(&out[..n]).unwrap(),
        "state=done\npresent=1\nswd=1\nidcode=2ba01477\ncpuid=410fc241\n\
         deviceid=5566778811223344\nchip=nRF52840-QIAA, 1024 KB flash, 256 KB RAM\n\
         firmware=MeshCore\nbootloader=UF2 0.11.0\nuart_chip=\nuart_firmware=\n\
         uart_bootloader=\nprobe_ms=812\n"
    );
    // Idle, nothing known.
    let n = text(&Info::new(), &mut out);
    assert!(
        std::str::from_utf8(&out[..n])
            .unwrap()
            .starts_with("state=idle\npresent=0\nswd=0\nidcode=00000000\ncpuid=00000000\ndeviceid=0000000000000000\nchip=\n")
    );
    // A short caller buffer cuts it.
    assert_eq!(text(&info, &mut out[..20]), 20);
}

#[test]
fn pins_text_has_the_age_line() {
    let pins = nrfpins::decode(&[0; nrfpins::COUNT]);
    let mut out = [0u8; 512];
    let n = pins_text(&pins, 1234, &mut out);
    let s = std::str::from_utf8(&out[..n]).unwrap();
    assert!(s.starts_with("age_ms=1234\nD0 P0.02 "), "{s}");
    let mut want = [0u8; 512];
    let head = "age_ms=1234\n".len();
    let m = nrfpins::text(&pins, &mut want[..512 - head]);
    assert_eq!(&out[head..n], &want[..m]);
    assert_eq!(n, head + m);
}

#[test]
fn invalid_flash_size_skips_the_flash_scan() {
    for size in [0, 1025, u32::MAX] {
        let mut m = Fake::nrf52840();
        m.words.insert(0x1000_0110, size);
        let p = block_on(identify(&mut m, 1, true));
        assert_eq!(p.chip, "Cortex-M4");
        assert!(m.block_calls.is_empty());
    }
}

#[test]
fn final_block_stays_inside_flash() {
    let mut m = Fake::nrf52840();
    m.words.insert(0x0, 0x2004_0000); // skip the application
    block_on(identify(&mut m, 1, true));
    let (addr, words) = m.block_calls.last().copied().unwrap();
    assert_eq!(addr + 4 * words as u32, 0x10_0000);
    assert!(words < 15);
}
