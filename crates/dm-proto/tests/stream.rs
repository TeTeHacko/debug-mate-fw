//! Sample stream framing — port of `tests/native/test_stream.cpp`.
use dm_proto::stream::{
    F_VBUS, FRAME_SIZE, HDR_SIZE, Header, MAX_SAMPLES, Packer, SAMPLE_SIZE, Sample, unpack,
};

fn sample(t: u64, i: f32, v: f32, range: u8, flags: u8) -> Sample {
    Sample {
        t_us: t,
        current_a: i,
        voltage_v: v,
        range,
        flags,
    }
}
fn s(t: u64, i: f32) -> Sample {
    sample(t, i, 3.3, 1, 0)
}

/// Feed samples, collect all emitted frames (decoded), then flush.
fn run(input: &[Sample]) -> (Vec<Vec<Sample>>, Vec<Header>) {
    let mut p = Packer::new(7);
    let mut frames = Vec::new();
    let mut hdrs = Vec::new();
    let mut out = [0u8; FRAME_SIZE];
    let mut take = |out: &[u8; FRAME_SIZE]| {
        let mut ss = [Sample::default(); MAX_SAMPLES];
        let h = unpack(out, &mut ss).expect("unpack");
        frames.push(ss[..usize::from(h.count)].to_vec());
        hdrs.push(h);
    };
    for x in input {
        if p.add(x, &mut out) {
            take(&out);
        }
    }
    if p.flush(&mut out) {
        take(&out);
    }
    (frames, hdrs)
}

#[test]
fn layout() {
    assert_eq!(MAX_SAMPLES, 41, "41 samples per frame");
    assert_eq!(
        HDR_SIZE + MAX_SAMPLES * SAMPLE_SIZE,
        FRAME_SIZE,
        "exact fit"
    );

    let mut p = Packer::new(3);
    let mut out = [0u8; FRAME_SIZE];
    let x = sample(0x0102030405060708, 1.5, 5.0, 2, F_VBUS);
    assert!(!p.add(&x, &mut out), "single sample pending");
    assert!(p.flush(&mut out), "flush");
    let hdr: [u8; 20] = [
        0x44, 0x4D, 1, 1, 3, 0, 0, 0, 0, 0, 0, 0, 8, 7, 6, 5, 4, 3, 2, 1,
    ];
    assert_eq!(out[..20], hdr, "header bytes (struct <HBBBxxxIQ)");
    assert!(
        out[20] == 0 && out[21] == 0 && out[22] == 2 && out[23] == F_VBUS,
        "sample dt/range/flags"
    );
    assert_eq!(
        f32::from_le_bytes(out[24..28].try_into().unwrap()),
        1.5,
        "current LE f32"
    );
    assert_eq!(
        f32::from_le_bytes(out[28..32].try_into().unwrap()),
        5.0,
        "voltage LE f32"
    );
    assert!(out[32..].iter().all(|&b| b == 0), "padding zeroed");
    assert!(!p.flush(&mut out), "nothing pending after flush");
}

#[test]
fn roundtrip_and_seq() {
    // 1000 samples at 5 kS/s (200 us, with jitter) -> 24 full frames + 16 in the flush.
    let mut input = Vec::new();
    let mut t = 123456789u64;
    for k in 0..1000u32 {
        t += 190 + u64::from(k * 7 % 23);
        input.push(sample(
            t,
            k as f32 * 1e-6,
            3.3 + k as f32 * 1e-4,
            (k % 3) as u8,
            (k % 4) as u8,
        ));
    }
    let (frames, h) = run(&input);
    assert_eq!(frames.len(), 25, "frames");
    let mut idx = 0;
    let mut same = true;
    for (fi, f) in frames.iter().enumerate() {
        assert_eq!(h[fi].seq as usize, fi, "seq at {fi}");
        assert_eq!(h[fi].session, 7, "session");
        let want = if fi < 24 { 41 } else { 1000 - 24 * 41 };
        assert_eq!(usize::from(h[fi].count), want, "count");
        for x in f {
            same = same && *x == input[idx];
            idx += 1;
        }
    }
    assert!(
        idx == input.len() && same,
        "all samples identical after roundtrip ({idx})"
    );
}

#[test]
fn dt_overflow_splits() {
    // A 70 ms hole (I2C re-init) does not fit u16 dt -> new frame with its own t0.
    let input = [
        s(1000, 1.0),
        s(1200, 2.0),
        s(1200 + 70000, 3.0),
        s(1200 + 70000 + 65535, 4.0),
        s(1200 + 70000 + 65535 + 65536, 5.0),
    ];
    let (frames, h) = run(&input);
    assert_eq!(frames.len(), 3, "frames");
    assert!(
        frames[0].len() == 2 && frames[1].len() == 2 && frames[2].len() == 1,
        "split 2/2/1"
    );
    assert!(
        h[1].t0_us == 71200 && frames[1][1].t_us == 71200 + 65535,
        "65535 us still fits"
    );
    assert_eq!(
        frames[2][0].t_us,
        1200 + 70000 + 65535 + 65536,
        "t0 of third frame"
    );
    // Time going backwards (should not happen) must not produce a bogus huge dt either.
    let (f2, _) = run(&[s(5000, 1.0), s(4000, 2.0)]);
    assert!(
        f2.len() == 2 && f2[1][0].t_us == 4000,
        "backwards time splits"
    );
}

#[test]
fn session_restart_and_bad_frames() {
    let mut p = Packer::new(1);
    let mut out = [0u8; FRAME_SIZE];
    for k in 0..41u64 * 3 {
        p.add(&s(100 + 200 * k, 0.0), &mut out);
    }
    assert_eq!(p.seq(), 3, "3 frames");
    let mut p = Packer::new(2);
    p.add(&s(1, 0.0), &mut out);
    p.flush(&mut out);
    let mut ss = [Sample::default(); MAX_SAMPLES];
    let h = unpack(&out, &mut ss).unwrap();
    assert!(h.seq == 0 && h.session == 2, "new session restarts seq");

    out[0] ^= 1;
    assert!(unpack(&out, &mut ss).is_none(), "bad magic rejected");
    out[0] ^= 1;
    out[3] = 42;
    assert!(unpack(&out, &mut ss).is_none(), "count > 41 rejected");
}
