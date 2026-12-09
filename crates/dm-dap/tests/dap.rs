//! `dm-dap` against a bit-level simulated SWD target (`common::Sim`).
//!
//! Expected response bytes are derived by hand from `components/cmsis_dap/vendor/Source/DAP.c`
//! (the comments name the function and the line of reasoning), not from this crate's output.

mod common;

use common::{AP_IDR, DPIDR, RAM_BASE, Sim};
use dm_dap::{AbortFlag, Config, Dap, Info, PACKET_COUNT, PACKET_SIZE};

fn info() -> Info<'static> {
    Info {
        vendor: "Seeed Studio",
        product: "XIAO Debug Mate",
        serial: "A1B2C3D4E5F6",
        product_fw_version: "v0.1.0",
        ..Info::default()
    }
}

fn leaked_flag() -> &'static AbortFlag {
    Box::leak(Box::new(AbortFlag::new()))
}

fn dap() -> Dap<'static> {
    Dap::new(info(), Config::default(), leaked_flag())
}

/// Runs one packet; returns the response bytes after checking the sizes.
fn run(dap: &mut Dap<'_>, sim: &mut Sim, request: &[u8]) -> Vec<u8> {
    let mut resp = [0u8; PACKET_SIZE];
    let (consumed, produced) = dap.execute(sim, request, &mut resp);
    assert_eq!(consumed, request.len(), "consumed bytes of {request:02x?}");
    resp[..produced].to_vec()
}

/// Connect, JTAG-to-SWD, read DPIDR, power up the debug domain.
fn bring_up(dap: &mut Dap<'_>, sim: &mut Sim) {
    assert_eq!(run(dap, sim, &[0x02, 1]), [0x02, 1]);
    // Line reset, 0xE79E, line reset, idle.
    let mut seq = vec![0x12, 136];
    seq.extend([0xFF; 7]);
    seq.extend([0x9E, 0xE7]);
    seq.extend([0xFF; 7]);
    seq.push(0x00);
    assert_eq!(run(dap, sim, &seq), [0x12, 0]);
    assert_eq!(
        run(dap, sim, &[0x05, 0, 1, 0x02]),
        [0x05, 1, 1, 0x77, 0x14, 0xA0, 0x2B]
    );
    // CTRL/STAT = CDBGPWRUPREQ | CSYSPWRUPREQ, read back, the ack bits answer.
    let r = run(dap, sim, &[0x05, 0, 2, 0x04, 0, 0, 0, 0x50, 0x06]);
    assert_eq!(r, [0x05, 2, 1, 0, 0, 0, 0xF0]);
}

/// Writes CSW (32-bit, `increment` on/off) and TAR through the AP.
fn set_ap(dap: &mut Dap<'_>, sim: &mut Sim, increment: bool, tar: u32) {
    let csw: u32 = if increment { 0x2300_0012 } else { 0x2300_0002 };
    let mut req = vec![0x05, 0, 2, 0x01];
    req.extend(csw.to_le_bytes());
    req.push(0x05);
    req.extend(tar.to_le_bytes());
    assert_eq!(run(dap, sim, &req), [0x05, 2, 1]);
}

// ---------------------------------------------------------------- DAP_Info

#[test]
fn info_strings() {
    let (mut d, mut s) = (dap(), Sim::in_swd());
    // DAP_Info: response [0x00, length incl. NUL, bytes, 0]; DAP.c DAP_ProcessCommand returns
    // (2 << 16) + 2 + num.
    let mut vendor = vec![0x00, 13];
    vendor.extend(b"Seeed Studio\0");
    assert_eq!(run(&mut d, &mut s, &[0x00, 0x01]), vendor);
    let mut product = vec![0x00, 16];
    product.extend(b"XIAO Debug Mate\0");
    assert_eq!(run(&mut d, &mut s, &[0x00, 0x02]), product);
    let mut serial = vec![0x00, 13];
    serial.extend(b"A1B2C3D4E5F6\0");
    assert_eq!(run(&mut d, &mut s, &[0x00, 0x03]), serial);
    // DAP_ID_DAP_FW_VER: the "2.1.2" of DAP.h, length = sizeof(DAP_FW_Ver) = 6.
    assert_eq!(
        run(&mut d, &mut s, &[0x00, 0x04]),
        [0x00, 6, b'2', b'.', b'1', b'.', b'2', 0]
    );
    let mut fw = vec![0x00, 7];
    fw.extend(b"v0.1.0\0");
    assert_eq!(run(&mut d, &mut s, &[0x00, 0x09]), fw);
    // Target strings are empty (the DAP_config.h getters return 0): length 0, no bytes.
    for id in [5u8, 6, 7, 8] {
        assert_eq!(run(&mut d, &mut s, &[0x00, id]), [0x00, 0]);
    }
}

#[test]
fn info_capabilities_and_limits() {
    let (mut d, mut s) = (dap(), Sim::in_swd());
    // DAP_ID_CAPABILITIES: SWD (bit 0) | atomic commands (bit 4) | timestamp (TIMESTAMP_CLOCK != 0,
    // bit 5) = 0x31; JTAG, SWO UART/Manchester, SWO stream and DAP_UART are 0 in DAP_config.h;
    // second byte (DAP_UART_USB_COM_PORT) is 0.
    assert_eq!(run(&mut d, &mut s, &[0x00, 0xF0]), [0x00, 2, 0x31, 0x00]);
    // DAP_ID_TIMESTAMP_CLOCK: CPU_CLOCK 240 MHz = 0x0E4E1C00 little endian.
    assert_eq!(
        run(&mut d, &mut s, &[0x00, 0xF1]),
        [0x00, 4, 0x00, 0x1C, 0x4E, 0x0E]
    );
    // DAP_ID_PACKET_SIZE 64, DAP_ID_PACKET_COUNT 8.
    assert_eq!(run(&mut d, &mut s, &[0x00, 0xFF]), [0x00, 2, 64, 0]);
    assert_eq!(run(&mut d, &mut s, &[0x00, 0xFE]), [0x00, 1, 8]);
    assert_eq!((PACKET_SIZE, PACKET_COUNT), (64, 8));
    // UART / SWO buffer sizes are compiled out (length 0), unknown ids too.
    for id in [0xFBu8, 0xFC, 0xFD, 0x20, 0x00] {
        assert_eq!(run(&mut d, &mut s, &[0x00, id]), [0x00, 0], "id {id:#x}");
    }
}

#[test]
fn info_without_timestamps_has_no_capability_bit() {
    let cfg = Config {
        timestamp_clock: 0,
        ..Config::default()
    };
    let mut d = Dap::new(info(), cfg, leaked_flag());
    let mut s = Sim::in_swd();
    assert_eq!(run(&mut d, &mut s, &[0x00, 0xF0]), [0x00, 2, 0x11, 0x00]);
    assert_eq!(run(&mut d, &mut s, &[0x00, 0xF1]), [0x00, 0]);
}

// ----------------------------------------------- small commands, byte-exact

#[test]
fn small_commands_byte_exact() {
    let (mut d, mut s) = (dap(), Sim::in_swd());
    // DAP_HostStatus: type 0/1 -> DAP_OK, anything else DAP_ERROR; always 2 request bytes.
    assert_eq!(run(&mut d, &mut s, &[0x01, 0, 1]), [0x01, 0]);
    assert_eq!(run(&mut d, &mut s, &[0x01, 1, 0]), [0x01, 0]);
    assert_eq!(run(&mut d, &mut s, &[0x01, 2, 1]), [0x01, 0xFF]);
    assert_eq!(s.leds, [("connected", true), ("running", false)]);
    // DAP_Connect: autodetect -> DAP_DEFAULT_PORT (SWD) = 1; JTAG is compiled out -> 0 (disabled).
    assert_eq!(run(&mut d, &mut s, &[0x02, 0]), [0x02, 1]);
    assert_eq!(run(&mut d, &mut s, &[0x02, 2]), [0x02, 0]);
    assert!(
        d.connected(),
        "an unsupported port leaves debug_port alone, as in DAP.c"
    );
    assert_eq!(run(&mut d, &mut s, &[0x02, 1]), [0x02, 1]);
    assert!(s.port_on);
    // DAP_Disconnect: DAP_OK, PORT_OFF.
    assert_eq!(run(&mut d, &mut s, &[0x03]), [0x03, 0]);
    assert!(!s.port_on && !d.connected());
    // DAP_TransferConfigure: 5 request bytes (idle, retry u16, match retry u16), DAP_OK.
    assert_eq!(run(&mut d, &mut s, &[0x04, 2, 10, 0, 0, 0]), [0x04, 0]);
    // DAP_SWD_Configure: 1 request byte, DAP_OK.
    assert_eq!(run(&mut d, &mut s, &[0x13, 0]), [0x13, 0]);
    // DAP_SWJ_Clock: 4 request bytes; 0 Hz -> DAP_ERROR.
    assert_eq!(
        run(&mut d, &mut s, &[0x11, 0x40, 0x42, 0x0F, 0x00]),
        [0x11, 0]
    );
    assert_eq!(run(&mut d, &mut s, &[0x11, 0, 0, 0, 0]), [0x11, 0xFF]);
    // DAP_Delay: 2 request bytes, DAP_OK.
    assert_eq!(run(&mut d, &mut s, &[0x09, 0x10, 0x00]), [0x09, 0]);
    // The delay is 16 us * ((240 + 2) / 3 = 80) iterations.
    assert_eq!(s.delay_calls.last(), Some(&1280));
    // DAP_ResetTarget: [DAP_OK, RESET_TARGET() = 0].
    assert_eq!(run(&mut d, &mut s, &[0x0A]), [0x0A, 0, 0]);
    s.reset_target_result = true;
    assert_eq!(run(&mut d, &mut s, &[0x0A]), [0x0A, 0, 1]);
    // Unknown commands: ID_DAP_Invalid, 1 request byte. SWO / UART are compiled out.
    for id in [0x17u8, 0x1A, 0x1F, 0x21, 0x22, 0x23, 0x7D, 0xA0, 0xFE] {
        assert_eq!(run(&mut d, &mut s, &[id]), [0xFF], "command {id:#x}");
    }
    // DAP_vendor.c: vendor commands echo their id and consume one byte.
    assert_eq!(run(&mut d, &mut s, &[0x80]), [0x80]);
    assert_eq!(run(&mut d, &mut s, &[0x9F]), [0x9F]);
}

#[test]
fn jtag_commands_answer_with_errors_but_are_sized() {
    let (mut d, mut s) = (dap(), Sim::in_swd());
    // DAP_JTAG_Configure: DAP_ERROR; request = count byte + count IR lengths.
    assert_eq!(run(&mut d, &mut s, &[0x15, 2, 4, 5]), [0x15, 0xFF]);
    // DAP_JTAG_IDCode: DAP_ERROR, 1 request byte (the index).
    assert_eq!(run(&mut d, &mut s, &[0x16, 0]), [0x16, 0xFF]);
    // DAP_JTAG_Sequence: DAP_ERROR; request = count + per sequence (info + ceil(bits / 8) bytes).
    assert_eq!(
        run(&mut d, &mut s, &[0x14, 2, 0x08, 0xAA, 0x09, 1, 2]),
        [0x14, 0xFF]
    );
}

#[test]
fn short_requests_and_empty_buffers_do_not_panic() {
    let (mut d, mut s) = (dap(), Sim::in_swd());
    let mut resp = [0u8; PACKET_SIZE];
    assert_eq!(d.execute(&mut s, &[], &mut resp), (0, 0));
    // A truncated Transfer reads its missing bytes as 0 and is cut to the packet.
    let (c, _) = d.execute(&mut s, &[0x05, 0, 3], &mut resp);
    assert!(c <= 3);
    let mut empty: [u8; 0] = [];
    let (_, p) = d.execute(&mut s, &[0x00, 0x01], &mut empty);
    assert_eq!(p, 0);
}

// ------------------------------------------------------------ clock / delay

/// `DAP_Delay` with 0 µs answers at once without a delay call: upstream `PIN_DELAY_SLOW(0)`
/// counted down from 0 (2^32 iterations, ~53 s; a bug the C firmware had).
#[test]
fn dap_delay_zero_does_not_wait() {
    let (mut d, mut s) = (dap(), Sim::in_swd());
    s.delay_calls.clear();
    assert_eq!(run(&mut d, &mut s, &[0x09, 0, 0]), vec![0x09, 0x00]);
    assert!(s.delay_calls.is_empty(), "delay calls: {:?}", s.delay_calls);
    // 10 µs: one call (the default 240 MHz: ceil(240 / 3) = 80 iterations a microsecond)
    assert_eq!(run(&mut d, &mut s, &[0x09, 10, 0]), vec![0x09, 0x00]);
    assert_eq!(s.delay_calls, vec![800]);
}

#[test]
fn swj_clock_sets_delay_iterations() {
    let (mut d, mut s) = (dap(), Sim::in_swd());
    run(&mut d, &mut s, &[0x02, 1]);
    let seq = [0x12, 1, 0x01];
    // Default 1 MHz: delay = ceil(120 MHz / 1 MHz) = 120; minus IO_PORT_WRITE_CYCLES (8) = 112;
    // ceil(112 / DELAY_SLOW_CYCLES 3) = 38 iterations.
    run(&mut d, &mut s, &seq);
    assert!(!s.delay_calls.is_empty() && s.delay_calls.iter().all(|&n| n == 38));
    // 4 MHz: 30 - 8 = 22 -> ceil(22 / 3) = 8 iterations.
    run(&mut d, &mut s, &[0x11, 0x00, 0x09, 0x3D, 0x00]);
    s.delay_calls.clear();
    run(&mut d, &mut s, &seq);
    assert!(s.delay_calls.iter().all(|&n| n == 8));
    // The threshold (CPU_CLOCK / 2) / IO_PORT_WRITE_CYCLES = 15 MHz: fast clock, delay 1 and no
    // delay calls in transfers.
    run(&mut d, &mut s, &[0x11, 0xC0, 0xE1, 0xE4, 0x00]);
    s.delay_calls.clear();
    bring_up(&mut d, &mut s);
    assert!(s.delay_calls.is_empty() || s.delay_calls.iter().all(|&n| n == 1));
    let before = s.delay_calls.len();
    assert_eq!(
        run(&mut d, &mut s, &[0x05, 0, 1, 0x02]),
        [0x05, 1, 1, 0x77, 0x14, 0xA0, 0x2B]
    );
    assert_eq!(
        s.delay_calls.len(),
        before,
        "a fast-clock transfer inserts no delays"
    );
}

// ------------------------------------------------------------ SWJ_Sequence

#[test]
fn swj_sequence_line_reset_and_jtag_to_swd() {
    let (mut d, mut s) = (dap(), Sim::new());
    run(&mut d, &mut s, &[0x02, 1]);
    // Before the switch the target does not answer: ACK reads 111 -> protocol error (7).
    assert_eq!(run(&mut d, &mut s, &[0x05, 0, 1, 0x02]), [0x05, 0, 7]);
    // 51 ones = line reset. A count of 51 bits is 7 data bytes (the last has 5 unused bits).
    let mut seq = vec![0x12, 51];
    seq.extend([0xFF; 7]);
    assert_eq!(run(&mut d, &mut s, &seq), [0x12, 0]);
    assert_eq!(s.line_resets, 1);
    assert!(!s.active);
    // JTAG-to-SWD: 0xE79E LSB first.
    assert_eq!(run(&mut d, &mut s, &[0x12, 16, 0x9E, 0xE7]), [0x12, 0]);
    assert!(s.active);
    // Line reset + idle, then DPIDR.
    let mut seq = vec![0x12, 64];
    seq.extend([0xFF; 7]);
    seq.push(0x00);
    run(&mut d, &mut s, &seq);
    assert_eq!(s.line_resets, 2);
    assert_eq!(
        run(&mut d, &mut s, &[0x05, 0, 1, 0x02]),
        [0x05, 1, 1, 0x77, 0x14, 0xA0, 0x2B]
    );
}

#[test]
fn swj_sequence_count_zero_is_256_bits() {
    let (mut d, mut s) = (dap(), Sim::in_swd());
    run(&mut d, &mut s, &[0x02, 1]);
    // DAP_SWJ_Sequence: count 0 -> 256 bits = 32 bytes; request = 1 + 32.
    let mut seq = vec![0x12, 0];
    seq.extend([0xFF; 32]);
    let before = s.edges;
    assert_eq!(run(&mut d, &mut s, &seq), [0x12, 0]);
    assert_eq!(s.edges - before, 256);
}

// ----------------------------------------------------------------- Transfer

#[test]
fn transfer_reads_dpidr_and_powers_up() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    assert!(s.powered());
    // Response: [cmd, count, ack] + data. DAP_SWD_Transfer: DP read -> data stored at once.
    let r = run(&mut d, &mut s, &[0x05, 0, 1, 0x02]);
    assert_eq!(&r[3..], &DPIDR.to_le_bytes());
    // Writing SELECT and reading it back is not possible on a DP (write-only): a write is
    // followed by the RDBUFF check (check_write), which costs one more request on the wire.
    let n = s.requests.len();
    assert_eq!(
        run(&mut d, &mut s, &[0x05, 0, 1, 0x08, 0, 0, 0, 0]),
        [0x05, 1, 1]
    );
    assert_eq!(s.requests.len(), n + 2);
    assert!(!s.requests.last().unwrap().ap && s.requests.last().unwrap().addr == 0xC);
}

#[test]
fn transfer_memory_through_the_ap_single_accesses() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    set_ap(&mut d, &mut s, false, RAM_BASE + 8);
    // DRW write 0xCAFEF00D; then DRW read: AP reads are posted, so the single read returns its
    // data from the closing RDBUFF read of DAP_SWD_Transfer (post_read at the end).
    let r = run(
        &mut d,
        &mut s,
        &[0x05, 0, 2, 0x0D, 0x0D, 0xF0, 0xFE, 0xCA, 0x0F],
    );
    assert_eq!(r, [0x05, 2, 1, 0x0D, 0xF0, 0xFE, 0xCA]);
    assert_eq!(s.ram[2], 0xCAFE_F00D);
    // AP IDR (bank 0xF, address 0xC): SELECT write then AP read.
    let r = run(&mut d, &mut s, &[0x05, 0, 2, 0x08, 0xF0, 0, 0, 0, 0x0F]);
    assert_eq!(r[..3], [0x05, 2, 1]);
    assert_eq!(&r[3..], &AP_IDR.to_le_bytes());
    // Two AP reads in a row: the first one's data comes with the second request, the second one
    // from the final RDBUFF; with SELECT back at bank 0: CSW then TAR.
    run(&mut d, &mut s, &[0x05, 0, 1, 0x08, 0, 0, 0, 0]);
    let r = run(&mut d, &mut s, &[0x05, 0, 2, 0x03, 0x07]);
    let csw = u32::from_le_bytes(r[3..7].try_into().unwrap());
    let tar = u32::from_le_bytes(r[7..11].try_into().unwrap());
    assert_eq!((csw, tar), (0x2300_0002, RAM_BASE + 8));
    assert_eq!(r[..3], [0x05, 2, 1]);
}

#[test]
fn transfer_block_write_and_read_with_auto_increment() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    set_ap(&mut d, &mut s, true, RAM_BASE + 16);
    let words: Vec<u32> = (0..12).map(|i| 0x1000_0000 + i * 0x0101).collect();
    // DAP_SWD_TransferBlock: request [index, count u16, request, data...]; response
    // [count u16, ack] after the command id.
    let mut req = vec![0x06, 0, 12, 0, 0x0D];
    for w in &words {
        req.extend(w.to_le_bytes());
    }
    assert_eq!(run(&mut d, &mut s, &req), [0x06, 12, 0, 1]);
    for (i, w) in words.iter().enumerate() {
        assert_eq!(s.ram[4 + i], *w);
    }
    assert_eq!(s.tar, RAM_BASE + 16 + 48);
    // Read it back: the first AP read is posted, the last one goes through RDBUFF.
    set_ap(&mut d, &mut s, true, RAM_BASE + 16);
    let r = run(&mut d, &mut s, &[0x06, 0, 12, 0, 0x0F]);
    assert_eq!(r[..4], [0x06, 12, 0, 1]);
    let got: Vec<u32> = r[4..]
        .chunks(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
        .collect();
    assert_eq!(got, words);
    // Count 0 -> `goto end`: [0, 0, 0].
    assert_eq!(run(&mut d, &mut s, &[0x06, 0, 0, 0, 0x0F]), [0x06, 0, 0, 0]);
}

#[test]
fn transfer_block_dp_read_does_not_use_rdbuff() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    // A DP register block read repeats the same request (no posting): 3 x DPIDR.
    let r = run(&mut d, &mut s, &[0x06, 0, 3, 0, 0x02]);
    assert_eq!(r[..4], [0x06, 3, 0, 1]);
    for c in r[4..].chunks(4) {
        assert_eq!(c, DPIDR.to_le_bytes());
    }
}

#[test]
fn transfer_match_value_and_mask() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    // Write the match mask (0x20 = MATCH_MASK write), then read CTRL/STAT (0x06) with MATCH_VALUE
    // (0x10): the read is repeated until (data & mask) == value. No response data for matches.
    let ok = [
        0x05, 0, 2, 0x20, 0x00, 0x00, 0x00, 0xA0, 0x16, 0x00, 0x00, 0x00, 0xA0,
    ];
    assert_eq!(run(&mut d, &mut s, &ok), [0x05, 2, 1]);
    // A different value: mismatch flag (0x10) with the OK ack (match_retry = 0): value 0x11.
    let bad = [
        0x05, 0, 2, 0x20, 0x00, 0x00, 0x00, 0xA0, 0x16, 0x00, 0x00, 0x00, 0x20,
    ];
    assert_eq!(run(&mut d, &mut s, &bad), [0x05, 1, 0x11]);
}

#[test]
fn transfer_timestamp_is_captured_after_the_data_phase() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    s.ts = 0x1122_3344;
    // Request 0x82 = RnW | TIMESTAMP: the timestamp precedes the data in the response.
    let r = run(&mut d, &mut s, &[0x05, 0, 1, 0x82]);
    assert_eq!(
        r,
        [0x05, 1, 1, 0x44, 0x33, 0x22, 0x11, 0x77, 0x14, 0xA0, 0x2B]
    );
}

#[test]
fn transfer_idle_cycles_and_turnaround() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    let e0 = s.edges;
    run(&mut d, &mut s, &[0x05, 0, 1, 0x02]);
    // 8 request + 1 turnaround + 3 ACK + 32 data + 1 parity + 1 turnaround.
    assert_eq!(s.edges - e0, 46);
    run(&mut d, &mut s, &[0x04, 3, 100, 0, 0, 0]); // 3 idle cycles
    let e0 = s.edges;
    run(&mut d, &mut s, &[0x05, 0, 1, 0x02]);
    assert_eq!(s.edges - e0, 49);
    // Turnaround 2 (SWD_Configure bits 1:0 = 1) on both sides.
    run(&mut d, &mut s, &[0x13, 0x01]);
    s.turnaround = 2;
    let e0 = s.edges;
    assert_eq!(
        run(&mut d, &mut s, &[0x05, 0, 1, 0x02]),
        [0x05, 1, 1, 0x77, 0x14, 0xA0, 0x2B]
    );
    assert_eq!(s.edges - e0, 48 + 3);
    assert_eq!(
        run(&mut d, &mut s, &[0x05, 0, 1, 0x08, 0, 0, 0, 0]),
        [0x05, 1, 1]
    );
}

// -------------------------------------------------- WAIT / FAULT / parity

#[test]
fn wait_retries_are_honored() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    // retry_count 10: five WAITs, then OK (six requests on the wire).
    run(&mut d, &mut s, &[0x04, 0, 10, 0, 0, 0]);
    s.wait_next = 5;
    s.requests.clear();
    assert_eq!(
        run(&mut d, &mut s, &[0x05, 0, 1, 0x02]),
        [0x05, 1, 1, 0x77, 0x14, 0xA0, 0x2B]
    );
    assert_eq!(
        s.requests.iter().map(|r| r.ack).collect::<Vec<_>>(),
        [2, 2, 2, 2, 2, 1]
    );
    // retry_count 3 and a target that always answers WAIT: 1 + 3 attempts, then ACK WAIT (2)
    // is the response value, with no completed transfer.
    run(&mut d, &mut s, &[0x04, 0, 3, 0, 0, 0]);
    s.always_wait = true;
    s.requests.clear();
    assert_eq!(run(&mut d, &mut s, &[0x05, 0, 1, 0x02]), [0x05, 0, 2]);
    assert_eq!(s.requests.len(), 4);
    // retry_count 0: a single attempt.
    run(&mut d, &mut s, &[0x04, 0, 0, 0, 0, 0]);
    s.requests.clear();
    assert_eq!(run(&mut d, &mut s, &[0x05, 0, 1, 0x02]), [0x05, 0, 2]);
    assert_eq!(s.requests.len(), 1);
    // The default after DAP_Setup is 100 retries.
    let mut d2 = dap();
    let mut s2 = Sim::in_swd();
    run(&mut d2, &mut s2, &[0x02, 1]);
    s2.always_wait = true;
    run(&mut d2, &mut s2, &[0x05, 0, 1, 0x02]);
    assert_eq!(s2.requests.len(), 101);
    // Wait on a block: the failed transfer ends the block with the count so far.
    s.always_wait = false;
    set_ap(&mut d, &mut s, true, RAM_BASE);
    run(&mut d, &mut s, &[0x04, 0, 5, 0, 0, 0]);
    s.always_wait = true;
    assert_eq!(
        run(
            &mut d,
            &mut s,
            &[0x06, 0, 2, 0, 0x0D, 1, 0, 0, 0, 2, 0, 0, 0]
        ),
        [0x06, 0, 0, 2]
    );
}

#[test]
fn fault_is_reported_and_data_phase_stays_in_sync() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    // Always generate the data phase (bit 2 of SWD_Configure): read FAULT = 33 dummy clocks.
    run(&mut d, &mut s, &[0x13, 0x04]);
    s.data_phase = true;
    s.fault = true;
    let e0 = s.edges;
    assert_eq!(run(&mut d, &mut s, &[0x05, 0, 1, 0x02]), [0x05, 0, 4]);
    // 8 + 1 + 3 + 33 + 1.
    assert_eq!(s.edges - e0, 46);
    // A write FAULT clocks 33 dummy data bits after the turnaround.
    let e0 = s.edges;
    assert_eq!(
        run(&mut d, &mut s, &[0x05, 0, 1, 0x08, 1, 2, 3, 4]),
        [0x05, 0, 4]
    );
    assert_eq!(s.edges - e0, 46);
    // After the cause is gone the line is still in sync.
    s.fault = false;
    assert_eq!(
        run(&mut d, &mut s, &[0x05, 0, 1, 0x02]),
        [0x05, 1, 1, 0x77, 0x14, 0xA0, 0x2B]
    );
    // Without a data phase the FAULT path is 8 + 1 + 3 + 1 clocks.
    run(&mut d, &mut s, &[0x13, 0x00]);
    s.data_phase = false;
    s.fault = true;
    let e0 = s.edges;
    assert_eq!(run(&mut d, &mut s, &[0x05, 0, 1, 0x02]), [0x05, 0, 4]);
    assert_eq!(s.edges - e0, 13);
    s.fault = false;
    assert_eq!(
        run(&mut d, &mut s, &[0x05, 0, 1, 0x02]),
        [0x05, 1, 1, 0x77, 0x14, 0xA0, 0x2B]
    );
}

#[test]
fn fault_while_unpowered_and_write_abort_clears_sticky() {
    let (mut d, mut s) = (dap(), Sim::new());
    run(&mut d, &mut s, &[0x02, 1]);
    let mut seq = vec![0x12, 136];
    seq.extend([0xFF; 7]);
    seq.extend([0x9E, 0xE7]);
    seq.extend([0xFF; 7]);
    seq.push(0x00);
    run(&mut d, &mut s, &seq);
    // An AP access before the power-up request: FAULT, nothing in the response but the count 0.
    assert_eq!(
        run(&mut d, &mut s, &[0x05, 0, 1, 0x01, 0, 0, 0, 0]),
        [0x05, 0, 4]
    );
    // DAP_WriteABORT: [index, data u32] (5 bytes) -> DAP_OK; STKERRCLR is bit 2.
    assert_eq!(run(&mut d, &mut s, &[0x08, 0, 0x1F, 0, 0, 0]), [0x08, 0]);
    assert_eq!(s.aborts, [0x1F]);
    // Disconnected: DAP_ERROR.
    run(&mut d, &mut s, &[0x03]);
    assert_eq!(run(&mut d, &mut s, &[0x08, 0, 0x1F, 0, 0, 0]), [0x08, 0xFF]);
}

#[test]
fn read_parity_error_is_detected() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    s.corrupt_read_parity = true;
    // SW_DP.c: the parity mismatch turns the ACK into DAP_TRANSFER_ERROR (8): no data stored.
    assert_eq!(run(&mut d, &mut s, &[0x05, 0, 1, 0x02]), [0x05, 0, 8]);
    s.corrupt_read_parity = false;
    assert_eq!(
        run(&mut d, &mut s, &[0x05, 0, 1, 0x02]),
        [0x05, 1, 1, 0x77, 0x14, 0xA0, 0x2B]
    );
}

/// Bits LSB first, packed into bytes.
fn pack(bits: &[bool]) -> Vec<u8> {
    let mut out = vec![0u8; bits.len().div_ceil(8)];
    for (i, b) in bits.iter().enumerate() {
        if *b {
            out[i / 8] |= 1 << (i % 8);
        }
    }
    out
}

/// A write of CTRL/STAT done by hand with `SWD_Sequence`, with a chosen data parity bit.
fn manual_ctrl_write(d: &mut Dap<'_>, s: &mut Sim, value: u32, parity: bool) -> Vec<u8> {
    // Request 0xA9: start 1, DP, write, A2, parity 1, stop 0, park 1 (LSB first).
    // Sequence 2 captures turnaround + 3 ACK bits (4 clocks, SWDIO input).
    // Sequence 3: turnaround clock, then 32 data bits and the parity bit (34 clocks, output).
    let mut bits = vec![false];
    bits.extend((0..32).map(|i| value >> i & 1 == 1));
    bits.push(parity);
    let data = pack(&bits);
    let mut req = vec![0x1D, 3, 8, 0xA9, 0x84, 34];
    req.extend(data);
    run(d, s, &req)
}

#[test]
fn write_parity_error_is_detected_by_the_target() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    // SWD_Sequence response: [cmd, DAP_OK, captured byte]: bits (LSB first) turnaround = 1 (floats
    // high), ACK OK = 1,0,0 -> 0b0011.
    let good = 0x5000_0000u32;
    let parity_ok = good.count_ones() & 1 == 1;
    s.ctrl_req = 0;
    let r = manual_ctrl_write(&mut d, &mut s, good, !parity_ok);
    assert_eq!(r, [0x1D, 0, 0x03]);
    assert_eq!(s.parity_errors, 1);
    assert_eq!(s.ctrl_req, 0, "the write with a bad parity is dropped");
    assert!(s.sticky_err, "and flags STICKYERR");
    // The target is still in sync: a correct write passes (after STKERRCLR).
    run(&mut d, &mut s, &[0x08, 0, 0x04, 0, 0, 0]);
    let r = manual_ctrl_write(&mut d, &mut s, good, parity_ok);
    assert_eq!(r, [0x1D, 0, 0x03]);
    assert_eq!(s.parity_errors, 1);
    assert_eq!(s.ctrl_req, good);
}

#[test]
fn normal_writes_never_trip_the_parity_check() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    set_ap(&mut d, &mut s, true, RAM_BASE);
    // (The garbage frames the line-reset ones look like are not counted: baseline first.)
    let bad = s.bad_requests;
    let mut req = vec![0x06, 0, 12, 0, 0x0D];
    for i in 0..12u32 {
        req.extend((i.wrapping_mul(0x9E37_79B9) ^ 0xA5A5_5A5A).to_le_bytes());
    }
    run(&mut d, &mut s, &req);
    assert_eq!(s.parity_errors, 0);
    assert_eq!(s.bad_requests, bad);
}

// ------------------------------------------------------------ TransferAbort

#[test]
fn transfer_abort_stops_a_block_transfer() {
    let flag = leaked_flag();
    let mut d = Dap::new(info(), Config::default(), flag);
    let mut s = Sim::new();
    s.abort_flag = Some(flag);
    bring_up(&mut d, &mut s);
    // An endless WAIT with the maximum retry count, as a stuck target would give: the abort
    // (what the USB callback does on a DAP_TransferAbort packet) is the only way out.
    run(&mut d, &mut s, &[0x04, 0, 0xFF, 0xFF, 0, 0]);
    s.always_wait = true;
    s.waits = 0;
    s.abort_after_waits = Some(7);
    s.requests.clear();
    let r = run(&mut d, &mut s, &[0x06, 0, 4, 0, 0x02]);
    assert_eq!(r, [0x06, 0, 0, 2]);
    assert_eq!(s.requests.len(), 7);
    assert!(flag.is_set());
    // The next transfer clears the flag first and works again.
    s.always_wait = false;
    assert_eq!(
        run(&mut d, &mut s, &[0x05, 0, 1, 0x02]),
        [0x05, 1, 1, 0x77, 0x14, 0xA0, 0x2B]
    );
    assert!(!flag.is_set());
}

#[test]
fn transfer_abort_cancels_the_rest_of_a_transfer_command() {
    let flag = leaked_flag();
    let mut d = Dap::new(info(), Config::default(), flag);
    let mut s = Sim::new();
    s.abort_flag = Some(flag);
    bring_up(&mut d, &mut s);
    run(&mut d, &mut s, &[0x04, 0, 0xFF, 0xFF, 0, 0]);
    s.always_wait = true;
    s.waits = 0;
    s.abort_after_waits = Some(3);
    // Three requests, the first one waits forever: all are consumed ("canceled requests"), the
    // writes' data included, and the response is [count 0, WAIT].
    let req = [0x05, 0, 3, 0x02, 0x08, 1, 2, 3, 4, 0x02];
    assert_eq!(run(&mut d, &mut s, &req), [0x05, 0, 2]);
}

// ----------------------------------------------------------- ExecuteCommands

#[test]
fn execute_commands_runs_several_commands_in_one_packet() {
    let (mut d, mut s) = (dap(), Sim::new());
    // DAP_ExecuteCommand: [0x7F, count] then each command's response back to back
    // (num starts at (2 << 16) | 2 and adds every command's sizes).
    let req = [
        0x7F, 4, // 4 commands
        0x00, 0xFF, // Info packet size
        0x11, 0x40, 0x42, 0x0F, 0x00, // SWJ_Clock 1 MHz
        0x02, 0x01, // Connect SWD
        0x21, // unknown -> ID_DAP_Invalid
    ];
    let r = run(&mut d, &mut s, &req);
    assert_eq!(r, [0x7F, 4, 0x00, 2, 64, 0, 0x11, 0, 0x02, 1, 0xFF]);
    assert!(s.port_on);
    // A whole connect + DPIDR read in one go.
    let req = [0x7F, 2, 0x02, 0x01, 0x05, 0x00, 0x01, 0x02];
    let mut sim = Sim::in_swd();
    let r = run(&mut d, &mut sim, &req);
    assert_eq!(r, [0x7F, 2, 0x02, 1, 0x05, 1, 1, 0x77, 0x14, 0xA0, 0x2B]);
}

#[test]
fn queue_commands_answer_in_order_before_the_next_response() {
    let (mut d, mut s) = (dap(), Sim::in_swd());
    let mut resp = [0u8; PACKET_SIZE];
    // QueueCommands: executed at once, answered through the queue as ExecuteCommands (0x7F).
    assert_eq!(d.execute(&mut s, &[0x7E, 1, 0x00, 0xFF], &mut resp), (4, 0));
    assert_eq!(d.execute(&mut s, &[0x7E, 1, 0x00, 0xFE], &mut resp), (4, 0));
    assert_eq!(d.queued(), 2);
    let mut out = [0u8; PACKET_SIZE];
    let n = d.pop_queued(&mut out).unwrap();
    assert_eq!(&out[..n], [0x7F, 1, 0x00, 2, 64, 0]);
    let n = d.pop_queued(&mut out).unwrap();
    assert_eq!(&out[..n], [0x7F, 1, 0x00, 1, 8]);
    assert!(d.pop_queued(&mut out).is_none());
    // A full queue refuses the next packet.
    for _ in 0..PACKET_COUNT {
        d.execute(&mut s, &[0x7E, 1, 0x00, 0xFF], &mut resp);
    }
    assert_eq!(d.queued(), PACKET_COUNT);
    assert_eq!(d.execute(&mut s, &[0x7E, 1, 0x00, 0xFF], &mut resp), (4, 1));
    assert_eq!(resp[0], 0xFF);
}

// -------------------------------------------------------------- SWJ_Pins

#[test]
fn reset_target_through_nreset() {
    let (mut d, mut s) = (dap(), Sim::new());
    bring_up(&mut d, &mut s);
    assert!(s.powered());
    // DAP_SWJ_Pins [value, select, wait u32 us]: drive nRESET (bit 7) low and wait up to 1 ms for
    // the pin to read low. Result: SWCLK 1 (bit 0), SWDIO 1 (bit 1), nRESET 0 -> 0x03.
    assert_eq!(
        run(&mut d, &mut s, &[0x10, 0x00, 0x80, 0xE8, 0x03, 0, 0]),
        [0x10, 0x03]
    );
    assert!(s.nreset_low);
    // The target is reset: it left SWD mode and forgot the power-up request.
    assert!(!s.active && !s.powered());
    // Release: nRESET reads high again -> 0x83.
    assert_eq!(
        run(&mut d, &mut s, &[0x10, 0x80, 0x80, 0xE8, 0x03, 0, 0]),
        [0x10, 0x83]
    );
    assert_eq!(s.nreset_events, [false, true]);
    // The target needs a new switch sequence: until then nothing answers.
    assert_eq!(run(&mut d, &mut s, &[0x05, 0, 1, 0x02]), [0x05, 0, 7]);
}

#[test]
fn swj_pins_wait_times_out_and_masks_single_bits() {
    let (mut d, mut s) = (dap(), Sim::new());
    run(&mut d, &mut s, &[0x02, 1]);
    // Drive SWDIO low (select bit 1) while the line is shorted high and wait up to 1000 us for
    // it to read low: it never does, the wait ends after 1000 us (240 MHz timestamp clock =
    // 240000 ticks, the simulated counter moves 1000 per call). Result: SWCLK 1, SWDIO 1, nRESET 1.
    s.swdio_stuck_high = true;
    let before = s.ts;
    assert_eq!(
        run(&mut d, &mut s, &[0x10, 0x80, 0x02, 0xE8, 0x03, 0, 0]),
        [0x10, 0x83]
    );
    assert!(s.ts.wrapping_sub(before) >= 240_000);
    // The wait compares single bits: value 0x82 (SWDIO and nRESET high) waiting on SWDIO alone
    // matches at once. (DAP.c compares `(value >> 1) ^ pin`, which would see nRESET's bit and
    // time out.)
    let before = s.ts;
    assert_eq!(
        run(&mut d, &mut s, &[0x10, 0x82, 0x02, 0xE8, 0x03, 0, 0]),
        [0x10, 0x83]
    );
    assert!(s.ts.wrapping_sub(before) < 10_000);
    // Pins: SWCLK low via SWJ_Pins, reads back 0 in bit 0.
    assert_eq!(
        run(&mut d, &mut s, &[0x10, 0x00, 0x01, 0, 0, 0, 0]),
        [0x10, 0x82]
    );
}

// ---------------------------------------------------- SWD_Sequence, Delay

#[test]
fn swd_sequence_captures_and_drives() {
    let (mut d, mut s) = (dap(), Sim::in_swd());
    run(&mut d, &mut s, &[0x02, 1]);
    // [0x1D, count, (info, data)...]: one 16-clock output sequence (2 bytes) and one capture of
    // 10 clocks. DAP_SWD_Sequence: request = 1 + (1 + 2) + 1, response = 1 (status) + 2 (capture).
    let req = [0x1D, 2, 16, 0xFF, 0xFF, 0x8A];
    let mut resp = [0u8; PACKET_SIZE];
    let (c, p) = d.execute(&mut s, &req, &mut resp);
    assert_eq!((c, p), (req.len(), 4));
    assert_eq!(&resp[..2], [0x1D, 0]);
    // The idle line floats high: ten captured ones, the upper bits of the second byte zero.
    assert_eq!(&resp[2..4], [0xFF, 0x03]);
    // Info 0 clocks = 64 clocks = 8 bytes.
    let mut req = vec![0x1D, 1, 0];
    req.extend([0u8; 8]);
    let before = s.edges;
    assert_eq!(run(&mut d, &mut s, &req), [0x1D, 0]);
    assert_eq!(s.edges - before, 64);
}
