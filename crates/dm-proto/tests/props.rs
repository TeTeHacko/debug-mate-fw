//! Property tests: whatever arrives from USB or a serial line (random bytes, damaged frames, any
//! cut of the reads) never panics a decoder, and the outcome never depends on where the reads end.
use dm_proto::display::{
    self, ENC_DEFLATE, ENC_RAW, FRAME, HELLO, PALETTE, PIXELS, Rx, RxEvent, Screen,
};
use dm_proto::remote::{
    self, AutobaudStatus, Command, PortInfo, Prefs, SamplerStatus, SessionStats, Status, ViewInfo,
};
use dm_proto::stream::{self, Decoder, FRAME_SIZE, Packer, Sample, Stats};
use proptest::prelude::*;

// ── the sample stream ──

/// Valid frames of one session (`n` samples starting at `k0`), as the firmware packs them.
fn frames(session: u8, seq0: u32, n: usize) -> Vec<u8> {
    let mut p = Packer::new(session);
    let mut out = Vec::new();
    let mut buf = [0u8; FRAME_SIZE];
    // the packer counts from 0: patch seq afterwards
    let mut seq = seq0;
    let mut put = |buf: &mut [u8; FRAME_SIZE], out: &mut Vec<u8>| {
        buf[8..12].copy_from_slice(&seq.to_le_bytes());
        seq = seq.wrapping_add(1);
        out.extend_from_slice(buf);
    };
    for k in 0..n {
        let s = Sample {
            t_us: 1_000_000 + 200 * k as u64,
            current_a: k as f32 * 1e-5,
            voltage_v: 3.3,
            range: (k % 3) as u8,
            flags: (k % 4) as u8,
        };
        if p.add(&s, &mut buf) {
            put(&mut buf, &mut out);
        }
    }
    if p.flush(&mut buf) {
        put(&mut buf, &mut out);
    }
    out
}

/// A stream of valid frames, some of another session, some damaged, some cut, some noise.
fn stream_bytes() -> impl Strategy<Value = Vec<u8>> {
    let valid = (0u8..3, any::<u32>(), 1usize..400).prop_map(|(s, seq, n)| frames(s, seq, n));
    let noise = prop::collection::vec(any::<u8>(), 0..700);
    let part = prop_oneof![3 => valid, 1 => noise];
    (
        prop::collection::vec(part, 1..6),
        prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..6),
        any::<prop::sample::Index>(),
    )
        .prop_map(|(parts, edits, cut)| {
            let mut v: Vec<u8> = parts.concat();
            for (i, b) in edits {
                if !v.is_empty() {
                    let at = i.index(v.len());
                    v[at] = b;
                }
            }
            if !v.is_empty() && cut.index(4) == 0 {
                let at = cut.index(v.len());
                v.truncate(at);
            }
            v
        })
}

/// Stats, the carry and the samples (time, current bits, voltage bits, range, flags).
type Decoded = (Stats, usize, Vec<(u64, u32, u32, u8, u8)>);

fn decode(data: &[u8], chunks: &[usize]) -> Decoded {
    let mut d = Decoder::new(1);
    let mut out = Vec::new();
    let (mut at, mut i) = (0, 0);
    while at < data.len() {
        let n = chunks[i % chunks.len()].min(data.len() - at);
        d.push(&data[at..at + n], |s| {
            out.push((
                s.t_us,
                s.current_a.to_bits(),
                s.voltage_v.to_bits(),
                s.range,
                s.flags,
            ));
        });
        at += n;
        i += 1;
    }
    (d.stats(), d.carry(), out)
}

/// The straightforward reading of the decoder's rules, on the whole stream at once (the C reference,
/// `tests/native/vectors_ref.h`, does the same): the decoder must agree with it however it is fed.
fn model(data: &[u8], session: u8) -> Decoded {
    let (mut st, mut out) = (Stats::default(), Vec::new());
    let (mut pos, mut resync, mut expect): (usize, bool, Option<u32>) = (0, false, None);
    while data.len() - pos >= 4 {
        let h = &data[pos..];
        let ok =
            h[0] == 0x44 && h[1] == 0x4D && h[2] == 1 && usize::from(h[3]) <= stream::MAX_SAMPLES;
        if !ok {
            if !resync {
                st.bad += 1;
            }
            resync = true;
            pos += 1;
            continue;
        }
        if h.len() < FRAME_SIZE {
            break;
        }
        resync = false;
        let f = &h[..FRAME_SIZE];
        pos += FRAME_SIZE;
        if f[4] != session {
            st.stale += 1;
            continue;
        }
        let seq = u32::from_le_bytes(f[8..12].try_into().unwrap());
        if let Some(e) = expect {
            let d = i64::from(seq.wrapping_sub(e) as i32);
            if d > 0 {
                st.lost += d as u64;
            }
        }
        expect = Some(seq.wrapping_add(1));
        st.frames += 1;
        let count = usize::from(f[3]);
        st.samples += count as u64;
        let mut t = u64::from_le_bytes(f[12..20].try_into().unwrap());
        for i in 0..count {
            let o = 20 + 12 * i;
            t += u64::from(u16::from_le_bytes([f[o], f[o + 1]]));
            let bits = |a: usize| u32::from_le_bytes(f[a..a + 4].try_into().unwrap());
            out.push((t, bits(o + 4), bits(o + 8), f[o + 2], f[o + 3]));
        }
    }
    (st, data.len() - pos, out)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn decoder_never_panics_and_ignores_the_cuts(
        data in stream_bytes(),
        chunks in prop::collection::vec(1usize..1500, 1..8),
    ) {
        let whole = decode(&data, &[data.len().max(1)]);
        let cut = decode(&data, &chunks);
        prop_assert_eq!(&whole, &cut);
        prop_assert_eq!(&whole, &model(&data, 1));
        let (st, carry, samples) = whole;
        prop_assert!(carry < FRAME_SIZE);
        prop_assert_eq!(samples.len() as u64, st.samples);
        prop_assert!(st.samples <= st.frames * stream::MAX_SAMPLES as u64);
    }

    #[test]
    fn decoder_random_bytes(data in prop::collection::vec(any::<u8>(), 0..3000), n in 1usize..600) {
        let mut d = Decoder::new(0);
        for c in data.chunks(n) {
            d.push(c, |_| {});
        }
        prop_assert!(d.carry() < FRAME_SIZE);
    }

    #[test]
    fn unpacking_a_frame_never_panics(frame in prop::collection::vec(any::<u8>(), FRAME_SIZE)) {
        let mut s = [Sample::default(); stream::MAX_SAMPLES];
        let f: &[u8; FRAME_SIZE] = frame.as_slice().try_into().unwrap();
        let _ = stream::unpack(f, &mut s);
    }
}

// ── the display ──

fn payload() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(any::<u8>(), 0..300)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn cobs_roundtrip(data in prop::collection::vec(prop_oneof![Just(0u8), Just(1), any::<u8>()], 0..1200)) {
        let mut out = vec![0u8; display::wire_max(data.len() + 4)];
        let n = display::packet(0x7F, &[], &data, &mut out).unwrap();
        let mut rx = Rx::new();
        let mut got = None;
        for &b in &out[..n] {
            if let RxEvent::Packet { ty, payload } = rx.byte(b) {
                got = Some((ty, payload.to_vec()));
            }
        }
        prop_assert_eq!(got, Some((0x7F, data)));
    }

    #[test]
    fn cobs_decode_never_panics(data in prop::collection::vec(any::<u8>(), 0..600)) {
        let mut out = vec![0u8; data.len() + 8];
        let _ = display::cobs_decode(&data, &mut out);
        let mut buf = data.clone();
        let n = buf.len();
        let _ = display::cobs_decode_in_place(&mut buf, n);
    }

    #[test]
    fn rx_and_screen_survive_any_bytes(data in prop::collection::vec(prop_oneof![4 => any::<u8>(), 1 => Just(0u8)], 0..4000)) {
        let mut rx = Rx::new();
        let mut sc = Screen::new(vec![0u8; 4096], vec![0u8; 4096]);
        for &b in &data {
            if let RxEvent::Packet { ty, payload } = rx.byte(b) {
                sc.apply(ty, payload, true);
            }
        }
    }

    #[test]
    fn screen_survives_any_packets(
        packets in prop::collection::vec(
            (prop_oneof![Just(HELLO), Just(PALETTE), Just(PIXELS), Just(FRAME), any::<u8>()], payload()),
            0..40,
        ),
        may_copy in any::<bool>(),
    ) {
        let mut sc = Screen::new(vec![0u8; 1024], vec![0u8; 1024]);
        sc.inflate = Some(|input, out| {
            // an inflater of the kind a host brings: it may fail or write little
            (!input.is_empty() && out.len() >= input.len()).then(|| {
                out[..input.len()].copy_from_slice(input);
                input.len()
            })
        });
        let mut rgba = vec![0u8; 4096];
        for (ty, p) in &packets {
            sc.apply(*ty, p, may_copy);
            sc.publish();
            if sc.have {
                let n = usize::from(sc.w) * usize::from(sc.h);
                prop_assert_eq!(sc.to_rgba8888(&mut rgba), Some(n * 4));
            }
        }
    }

    #[test]
    fn rgba_is_the_palette_expanded(
        w in 1u16..16, h in 1u16..16,
        pal in prop::collection::vec(any::<u8>(), 3 * 256),
        px in prop::collection::vec(any::<u8>(), 256),
    ) {
        let (w, h) = (w, h);
        let mut sc = Screen::new(vec![0u8; 256], vec![0u8; 256]);
        let mut apply = |ty: u8, p: &[u8]| sc.apply(ty, p, true);
        let mut hello = vec![];
        hello.extend_from_slice(&w.to_le_bytes());
        hello.extend_from_slice(&h.to_le_bytes());
        hello.extend_from_slice(&[0, 0, 0]);
        apply(HELLO, &hello);
        let mut p = vec![0u8];
        p.extend_from_slice(&pal);
        apply(PALETTE, &p);
        let n = usize::from(w) * usize::from(h);
        let mut pp = vec![0, 0, 0, 0, ENC_RAW];
        pp.extend_from_slice(&px[..n]);
        apply(PIXELS, &pp);
        apply(FRAME, &[0, 0]);
        let mut out = vec![0u8; n * 4];
        prop_assert_eq!(sc.to_rgba8888(&mut out), Some(n * 4));
        for (i, &idx) in px[..n].iter().enumerate() {
            let c = display::rgb565(pal[3 * usize::from(idx)], pal[3 * usize::from(idx) + 1], pal[3 * usize::from(idx) + 2]);
            let (r, g, b) = ((c >> 11) as u8 & 31, (c >> 5) as u8 & 63, c as u8 & 31);
            prop_assert_eq!(
                &out[4 * i..4 * i + 4],
                &[r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2, 255]
            );
        }
        // a shorter destination is refused, not written
        prop_assert_eq!(sc.to_rgba8888(&mut out[..n * 4 - 1]), None);
    }

    #[test]
    fn fit_never_panics(w in any::<u16>(), h in any::<u16>(), aw in any::<u8>(), ah in any::<u8>(), dw in -100_000i32..100_000, dh in -100_000i32..100_000, r in -100i32..3000) {
        let (ow, oh) = display::fit(w, h, aw, ah, dw, dh);
        prop_assert!(ow >= 1 && oh >= 1);
        let _ = display::fit_rounded(w, h, aw, ah, dw.clamp(1, 4000), dh.clamp(1, 4000), r);
    }

    #[test]
    fn deflate_pixels_bad_data(data in prop::collection::vec(any::<u8>(), 0..200)) {
        let mut sc = Screen::new(vec![0u8; 64], vec![0u8; 64]);
        sc.inflate = Some(|_, _| None);
        sc.apply(HELLO, &[8, 0, 8, 0, 0, 0, 0], true);
        let mut p = vec![0, 0, 0, 0, ENC_DEFLATE];
        p.extend_from_slice(&data);
        sc.apply(PIXELS, &p, true);
        prop_assert_eq!(sc.bad, 1);
    }

    #[test]
    fn key_state_releases_what_is_held(ev in prop::collection::vec((any::<u8>(), any::<bool>()), 0..60)) {
        let mut ks = display::KeyState::new();
        for &(u, d) in &ev {
            prop_assert_eq!(ks.event(u, d), display::KeyEvent { usage: u, down: d });
        }
        let mut held: Vec<u8> = (0..=255u8).filter(|&u| ks.is_held(u)).collect();
        let mut released = Vec::new();
        ks.release_all(|e| {
            assert!(!e.down);
            released.push(e.usage);
        });
        held.sort_unstable();
        prop_assert_eq!(released, held);
        prop_assert!(!ks.any_held());
    }
}

// ── the control requests ──

proptest! {
    #[test]
    fn replies_never_panic(raw in prop::collection::vec(any::<u8>(), 0..80)) {
        let _ = Status::unpack(&raw);
        let _ = SamplerStatus::unpack(&raw);
        let _ = PortInfo::unpack(&raw);
        let _ = Prefs::unpack(&raw);
        let _ = ViewInfo::unpack(&raw);
        let _ = AutobaudStatus::unpack(&raw);
        let _ = SessionStats::unpack(&raw);
        let _ = remote::stream_session(&raw);
    }

    #[test]
    fn status_roundtrip(
        target in any::<u8>(), range in any::<u8>(), flags in any::<u8>(), baud in any::<u32>(), backlight in any::<u8>(),
        f in prop::array::uniform5(any::<u32>()), u in prop::array::uniform4(any::<u32>()),
    ) {
        let s = Status {
            target, range, flags, baud,
            voltage_v: f32::from_bits(f[0]), current_a: f32::from_bits(f[1]), power_w: f32::from_bits(f[2]),
            charge_ah: f32::from_bits(f[3]), energy_wh: f32::from_bits(f[4]),
            elapsed_s: u[0], uart_rx: u[1], uart_tx: u[2], uptime_ms: u[3], backlight,
        };
        // NaNs compare unequal: the bytes are the check
        prop_assert_eq!(Status::unpack(&s.pack()).unwrap().pack(), s.pack());
    }

    #[test]
    fn commands_never_panic(baud in any::<u32>(), pct in prop::option::of(any::<u8>()), data in prop::collection::vec(any::<u8>(), 0..400)) {
        for c in [
            Command::SetBaud { baud },
            Command::Backlight { percent: pct },
            Command::UartTx { data: &data },
        ] {
            if let Ok(spec) = c.spec() {
                prop_assert_eq!(usize::from(spec.length) == spec.data.len() || spec.data.is_empty(), true);
            }
        }
    }
}
