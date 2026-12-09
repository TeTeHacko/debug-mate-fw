//! Logic analyzer capture: triggers, pre-trigger block, completion — the Rust twin of
//! `tests/native/test_la.cpp`.
use dm_core::la::{La, State, Trigger, columns, find};

const B: usize = 8;

// Armed while both lines sit low (a bus without pull-ups) after the last capture ended with them
// high: the edge trigger waits for a real edge instead of firing on the first sample.
#[test]
fn stale_prev() {
    let mut mem = [0u8; 8 * 16];
    let mut la = La::new(&mut mem, 16);
    let low = [0u8; 16];
    let mut edge = [0u8; 16];
    edge[5] = 0x3F; // SCL and SDA rise at sample 21
    la.arm(Trigger::Edge);
    la.feed(&low);
    assert_eq!(la.state, State::Armed, "no edge in a block of low lines");
    la.feed(&low);
    la.feed(&edge);
    assert!(
        la.state == State::Capturing && la.trig == 16 * 4 + 21,
        "the real edge: trig {}",
        la.trig
    );
}

#[test]
fn find_and_capture() {
    // find: samples packed 4 per byte, first in the top bits
    let idle = [0xFF, 0xFF];
    assert_eq!(find(Trigger::Edge, 3, &idle), None, "idle: no edge");
    let e = [0xFF, 0xF7]; // sample 6 = 01: SDA low, SCL high
    assert_eq!(find(Trigger::Edge, 3, &e), Some(6), "edge at sample 6");
    assert_eq!(
        find(Trigger::Start, 3, &e),
        Some(6),
        "that is an I2C START too"
    );
    let sclfirst = [0xE0]; // 11 10 00 00: SCL falls first, then SDA: not a START
    assert!(
        find(Trigger::Edge, 3, &sclfirst) == Some(1)
            && find(Trigger::Start, 3, &sclfirst).is_none(),
        "SCL first is an edge but no START"
    );
    assert_eq!(find(Trigger::Now, 3, &idle), Some(0), "now");

    // capture with a pre-trigger block: blocks of 8 bytes, 4 blocks of memory
    let mut mem = vec![0xAAu8; 4 * B + 3]; // a size that is not a whole number of blocks
    let mut la = La::new(&mut mem, B);
    assert_eq!(la.cap, 4 * B, "whole blocks");
    la.arm(Trigger::Edge);
    let q = [0xFFu8; B];
    assert!(
        !la.feed(&q) && la.state == State::Armed,
        "idle block: armed"
    );
    let mut pre = [0xFFu8; B];
    pre[0] = 0xFE; // a change at sample 3 of this block -> the trigger
    assert!(!la.feed(&pre) && la.state == State::Capturing, "triggered");
    assert!(
        la.trig == B * 4 + 3 && la.len == 2 * B,
        "pre-trigger block kept, trigger at {}",
        la.trig
    );
    assert!(
        la.mem()[B] == 0xFE && la.mem()[0] == 0xFF,
        "the block before, then the triggering one"
    );
    let x = [0x55u8; B];
    assert!(!la.feed(&x), "third block");
    assert!(
        la.feed(&x) && la.state == State::Done && la.len == 4 * B,
        "full: done"
    );
    assert_eq!(la.mem()[4 * B], 0xAA, "nothing written past the capture");
    assert!(!la.feed(&x) && la.len == 4 * B, "done stays done");

    // trigger now: no pre-trigger, starts at sample 0 of the next block
    la.arm(Trigger::Now);
    la.feed(&q);
    assert!(
        la.state == State::Capturing && la.trig == 0 && la.len == B,
        "now"
    );

    // the trigger in the very first block (no pre-trigger block yet)
    la.arm(Trigger::Edge);
    la.prev = 3;
    la.feed(&pre);
    assert!(
        la.state == State::Capturing && la.trig == 3 && la.len == B,
        "first block triggers: {}",
        la.trig
    );

    // one block of memory: "now" captures it, a trigger (which keeps a block before) refuses
    let mut m1 = [0u8; B];
    let mut small = La::new(&mut m1, B);
    small.arm(Trigger::Edge);
    assert_eq!(small.state, State::Idle, "a trigger needs two blocks");
    small.arm(Trigger::Now);
    assert!(
        small.state == State::Armed && small.feed(&q) && small.len == B,
        "now: one block, done"
    );

    // columns for drawing: 16 samples, pin 1 toggles in the second half, pin 2 stays high
    let pk = [0xFF, 0xFF, 0xEE, 0xEE]; // samples 8..15: 11 10 11 10 ...
    let mut col = [0u8; 4];
    columns(&pk, 0, 16, &mut col);
    assert!(
        col[0] == (1 | 4) && col[1] == (1 | 4) && col[2] == (1 | 2 | 4) && col[3] == (1 | 2 | 4),
        "columns: {col:x?}"
    );
    columns(&pk, 8, 2, &mut col); // fewer samples than columns: each column at least one sample
    assert!(
        col[0] == (1 | 4) && col[3] == (2 | 4),
        "zoomed in: {col:x?}"
    );
}

#[test]
fn pack_four_samples_per_byte_first_on_top() {
    // the camera's other data bits (D2..D7, constant 0 on the Mate) are masked off anyway
    let input = [3, 0, 1, 2, 0xFE, 0xFD, 0xFF, 0xFC];
    let mut out = [0u8; 2];
    dm_core::la::pack(&input, &mut out);
    assert_eq!(out, [0b11_00_01_10, 0b10_01_11_00]);
}

#[test]
fn pack_words_equals_pack() {
    let input: Vec<u8> = (0..4096u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    let words: Vec<u32> = input
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let (mut a, mut b) = (vec![0u8; 1024], vec![0u8; 1024]);
    dm_core::la::pack(&input, &mut a);
    dm_core::la::pack_words(&words, &mut b);
    assert_eq!(a, b);
}
