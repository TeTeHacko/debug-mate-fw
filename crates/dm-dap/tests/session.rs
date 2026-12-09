//! `dm_dap::Session` (direct SWD from the firmware) against the simulated target.

mod common;

use common::{DPIDR, RAM_BASE, Sim};
use dm_dap::{Config, Error, Session};

/// A target with 2 KB of RAM holding `word[i] = 0xA000_0000 + i`, TAR wrapping at 1 KB.
fn sim() -> Sim {
    let mut s = Sim::new();
    s.ram = (0..512).map(|i| 0xA000_0000 + i).collect();
    s.tar_wrap = true;
    s
}

fn open(sim: &mut Sim) -> Session<'_, Sim> {
    let mut s = Session::new(sim, &Config::default(), 2_000_000);
    assert_eq!(s.connect(), Ok(DPIDR));
    s.open_memory().expect("memory opens");
    s
}

#[test]
fn connect_reads_dpidr_and_power_cycles_the_debug_domain() {
    let mut sim = sim();
    let mut s = Session::new(&mut sim, &Config::default(), 2_000_000);
    assert_eq!(s.connect(), Ok(DPIDR));
    s.open_memory().unwrap();
    s.close();
    assert!(sim.aborts.contains(&0x1E), "sticky errors cleared");
    assert_eq!(sim.ctrl_req, 0, "the debug power request is withdrawn");
    assert!(!sim.port_on, "the pins are released");
    assert!(sim.line_resets >= 2);
}

#[test]
fn read32_returns_ram_words() {
    let mut sim = sim();
    let mut s = open(&mut sim);
    assert_eq!(s.read32(RAM_BASE), Ok(0xA000_0000));
    assert_eq!(s.read32(RAM_BASE + 0x10), Ok(0xA000_0004));
    assert_eq!(s.read32(RAM_BASE + 2), Err(Error::Unaligned));
    s.close();
}

#[test]
fn read_block_crosses_the_1k_boundary() {
    let mut sim = sim();
    let mut s = open(&mut sim);
    // 6 words from 8 bytes before the boundary: 2 before, 4 after it.
    let mut out = [0u32; 6];
    s.read_block(RAM_BASE + 0x3F8, &mut out).unwrap();
    let want: Vec<u32> = (254..260).map(|i| 0xA000_0000 + i).collect();
    assert_eq!(out.to_vec(), want);
    // A long block over two boundaries, starting unaligned to the block.
    let mut big = [0u32; 300];
    s.read_block(RAM_BASE + 0x30, &mut big).unwrap();
    let want: Vec<u32> = (12..312).map(|i| 0xA000_0000 + i).collect();
    assert_eq!(big.to_vec(), want);
    s.close();
    // TAR was rewritten at each 1 KB boundary, never auto-incremented across one.
    let tar_writes: Vec<u32> = sim
        .requests
        .iter()
        .filter(|r| r.ap && !r.read && r.addr == 0x04)
        .filter_map(|r| r.data)
        .collect();
    assert!(tar_writes.contains(&(RAM_BASE + 0x400)));
}

#[test]
fn nothing_is_ever_written_to_the_target() {
    let mut sim = sim();
    let mut s = open(&mut sim);
    let mut out = [0u32; 8];
    s.read_block(RAM_BASE, &mut out).unwrap();
    s.read32(RAM_BASE + 4).unwrap();
    s.close();
    assert!(
        !sim.requests
            .iter()
            .any(|r| r.ap && !r.read && r.addr == 0x0C),
        "no DRW write"
    );
    assert!(
        sim.ram
            .iter()
            .enumerate()
            .all(|(i, w)| *w == 0xA000_0000 + i as u32)
    );
}

#[test]
fn wait_is_retried() {
    let mut sim = sim();
    sim.wait_next = 5; // the first five requests (DPIDR read, ...) answer WAIT
    let mut s = Session::new(&mut sim, &Config::default(), 2_000_000);
    assert_eq!(s.connect(), Ok(DPIDR));
    s.open_memory().unwrap();
    assert_eq!(s.read32(RAM_BASE + 4), Ok(0xA000_0001));
    s.close();
    assert_eq!(sim.waits, 5);
}

#[test]
fn endless_wait_gives_up() {
    let mut sim = sim();
    sim.always_wait = true;
    let mut s = Session::new(&mut sim, &Config::default(), 2_000_000);
    assert_eq!(s.connect(), Err(Error::Wait));
    s.close();
    assert_eq!(sim.waits, 101, "1 try + 100 retries");
}

#[test]
fn fault_is_reported_and_the_sticky_flags_cleared() {
    let mut sim = sim();
    let mut s = Session::new(&mut sim, &Config::default(), 2_000_000);
    s.connect().unwrap();
    // AP access before the power-up: the target answers FAULT.
    assert_eq!(s.select_ap0(), Err(Error::Fault));
    s.close();
    assert!(sim.aborts.iter().filter(|a| **a == 0x1E).count() >= 2);

    let mut sim = self::sim();
    sim.fault = true;
    let mut s = Session::new(&mut sim, &Config::default(), 2_000_000);
    assert_eq!(s.connect(), Err(Error::Fault));
    s.close();
}

#[test]
fn nobody_home_and_parity_errors() {
    let mut sim = sim();
    sim.swdio_stuck_high = true; // ACK 7: no target
    let mut s = Session::new(&mut sim, &Config::default(), 2_000_000);
    assert_eq!(s.connect(), Err(Error::NoTarget(7)));
    s.close();
    assert!(!sim.port_on);

    let mut sim = self::sim();
    sim.corrupt_read_parity = true;
    let mut s = Session::new(&mut sim, &Config::default(), 2_000_000);
    assert_eq!(s.connect(), Err(Error::Parity));
    s.close();
}
