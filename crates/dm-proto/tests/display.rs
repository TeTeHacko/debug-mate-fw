//! Display protocol: the encoder and decoder, byte-exact with `tools/dmdisplay.py` — the Rust twin
//! of `tests/native/test_display.cpp`.
use dm_proto::display::{
    self, ENC_DEFLATE, FRAME, HELLO, MAX_PACKET, PALETTE, PIXELS, Rx, RxEvent, Screen,
    WIRE_MAX_PACKET, Wheel,
};
use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};

fn fnv(p: &[u8]) -> u32 {
    p.iter().fold(0x811C9DC5u32, |h, &b| {
        (h ^ u32::from(b)).wrapping_mul(0x01000193)
    })
}

/// Stand-in for the C test's `rand()`: a deterministic LCG.
struct Rng(u32);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        self.0 >> 8
    }
}

fn wire(f: impl FnOnce(&mut [u8]) -> Option<usize>) -> Vec<u8> {
    let mut out = vec![0u8; WIRE_MAX_PACKET];
    let n = f(&mut out).expect("fits");
    out.truncate(n);
    out
}

fn pixels(off: u32, px: &[u8]) -> Vec<u8> {
    wire(|o| display::pixels(off, px, o))
}

#[derive(Debug, PartialEq)]
enum Ev {
    Packet(u8, Vec<u8>),
    Junk(Vec<u8>, bool),
}

fn feed(r: &mut Rx, input: &[u8]) -> Vec<Ev> {
    let mut out = vec![];
    for &b in input {
        match r.byte(b) {
            RxEvent::None => {}
            RxEvent::Packet { ty, payload } => out.push(Ev::Packet(ty, payload.to_vec())),
            RxEvent::Junk { payload, binary } => out.push(Ev::Junk(payload.to_vec(), binary)),
        }
    }
    out
}

#[test]
fn crc() {
    assert_eq!(display::crc16(b"123456789", 0xFFFF), 0x29B1, "check value");
}

#[test]
fn vectors() {
    // tools/dmdisplay.py: hello(320, 200, (4, 3)), frame(0x100), key(0x52, True)
    let hello = [
        0x00, 0x05, 0x01, 0x40, 0x01, 0xc8, 0x01, 0x05, 0x04, 0x03, 0x93, 0x23, 0x00,
    ];
    let frame = [0x00, 0x02, 0x04, 0x03, 0x01, 0x7d, 0x01, 0x00];
    let press = [0x00, 0x06, 0x10, 0x52, 0x01, 0x03, 0xf7, 0x00];
    assert_eq!(wire(|o| display::hello(320, 200, 4, 3, o)), hello);
    assert_eq!(wire(|o| display::frame(0x100, o)), frame);
    assert_eq!(wire(|o| display::key(0x52, true, o)), press);

    let px: Vec<u8> = (0..1000usize).map(|i| (i * 7) as u8).collect();
    let p = pixels(320 * 5, &px);
    assert!(
        p.len() == 1014 && fnv(&p) == 0xecdc381f,
        "pixels {}",
        p.len()
    );
    let ones = pixels(7, &[1; 600]); // runs across the 254-byte COBS blocks
    assert!(
        ones.len() == 613 && fnv(&ones) == 0x17cbcb2a,
        "ones {}",
        ones.len()
    );
    let ramp: Vec<u8> = (0..4).flat_map(|_| 0..=255u8).collect();
    let r = pixels(0, &ramp);
    assert!(r.len() == 1039 && fnv(&r) == 0x6858e13e, "ramp {}", r.len());
}

#[test]
fn limits() {
    let mut out = vec![0u8; WIRE_MAX_PACKET];
    let big = vec![0u8; MAX_PACKET];
    assert_eq!(display::pixels(0, &big, &mut out), None, "too long");
    let fits = MAX_PACKET - 1 - 5 - 2;
    assert!(
        display::pixels(0, &big[..fits], &mut out).is_some(),
        "the longest fits"
    );
    let mut small = [0u8; 8];
    assert_eq!(
        display::hello(1, 1, 0, 0, &mut small),
        None,
        "out too small"
    );
}

#[test]
fn roundtrip() {
    let mut rng = Rng(1);
    let mut r = Box::new(Rx::new());
    for t in 0..300u32 {
        let n = (rng.next() % 3000) as usize;
        let mut px: Vec<u8> = (0..n)
            .map(|_| {
                let zero = rng.next().is_multiple_of(4);
                let v = rng.next() as u8;
                if zero { 0 } else { v }
            })
            .collect();
        if t % 7 == 0 {
            px.fill(0xAB);
        }
        let p = pixels(t, &px);
        let ev = feed(&mut r, &p);
        assert_eq!(ev.len(), 1, "t={t}");
        let Ev::Packet(ty, data) = &ev[0] else {
            panic!("t={t}: {:?}", ev[0])
        };
        assert_eq!(*ty, PIXELS, "t={t}");
        assert!(
            data.len() == px.len() + 5 && data[5..] == px[..],
            "payload t={t}"
        );
    }
    assert_eq!(r.errors, 0, "no errors");
}

#[test]
fn text_and_damage() {
    let mut r = Box::new(Rx::new());
    let fr = wire(|o| display::frame(5, o));
    let log = b"I (42) sender: hello\r\n";
    let mut input = log.to_vec();
    input.extend_from_slice(&fr);
    let mut bad = fr.clone();
    bad[3] ^= 0x40;
    input.extend_from_slice(&bad);
    input.extend_from_slice(&fr);
    let ev = feed(&mut r, &input);
    assert_eq!(ev.len(), 4, "{ev:?}");
    assert_eq!(ev[0], Ev::Junk(log.to_vec(), false), "text");
    assert_eq!(ev[1], Ev::Packet(FRAME, vec![5, 0]), "frame");
    assert!(matches!(ev[2], Ev::Junk(_, true)), "damaged");
    assert!(matches!(ev[3], Ev::Packet(..)), "resync");
    assert_eq!(r.errors, 1);

    // a run longer than the buffer: dropped at its end, the next packet decodes
    let mut runaway = vec![0x55u8; Rx::BUF_LEN + 101];
    *runaway.last_mut().unwrap() = 0;
    runaway.extend_from_slice(&fr);
    let ev = feed(&mut r, &runaway);
    assert!(
        ev.len() == 2 && matches!(ev[0], Ev::Junk(..)) && matches!(ev[1], Ev::Packet(..)),
        "overflow"
    );
    assert_eq!(r.errors, 2);
}

#[test]
fn cobs_malformed() {
    let mut out = [0u8; 16];
    assert_eq!(
        display::cobs_decode(&[0x05, b'a', b'b'], &mut out),
        None,
        "truncated"
    );
    assert_eq!(
        display::cobs_decode(&[0x02, b'a', 0x00], &mut out),
        None,
        "a zero inside"
    );
    // the in-place variant agrees
    let mut buf = [0x03, b'a', b'b', 0x02, b'c'];
    assert_eq!(display::cobs_decode_in_place(&mut buf, 5), Some(4));
    assert_eq!(&buf[..4], b"ab\0c");
    let mut buf = [0x05, b'a', b'b'];
    assert_eq!(display::cobs_decode_in_place(&mut buf, 3), None);
}

fn apply_packet(sc: &mut Screen<&mut [u8]>, wire: &[u8], may_copy: bool) {
    let mut r = Box::new(Rx::new());
    for &b in wire {
        if let RxEvent::Packet { ty, payload } = r.byte(b) {
            sc.apply(ty, payload, may_copy);
        }
    }
}

fn apply(sc: &mut Screen<&mut [u8]>, f: impl FnOnce(&mut [u8]) -> Option<usize>) {
    let w = wire(f);
    apply_packet(sc, &w, true);
}

#[test]
fn screen() {
    let (mut build, mut shown) = ([0u8; 16], [0u8; 16]);
    let mut s = Screen::new(&mut build[..], &mut shown[..]);
    apply(&mut s, |o| display::pixels(0, &[1, 1], o));
    apply(&mut s, |o| display::frame(1, o));
    assert!(
        !s.have && s.frames == 0,
        "no mode yet: ignored, not errors (bad {})",
        s.bad
    );

    apply(&mut s, |o| display::hello(4, 4, 0, 0, o));
    let pal = [0, 0, 0, 0, 255, 0, 0]; // 0 black, 1 red
    apply(&mut s, |o| display::packet(PALETTE, &pal, &[], o));
    let row = [1, 1, 1, 1, 0, 0, 0, 0];
    apply(&mut s, |o| display::pixels(0, &row, o));
    assert!(!s.have, "nothing shown before FRAME");
    apply(&mut s, |o| display::frame(7, o));
    assert!(
        s.have && s.frames == 1 && s.shown()[0] == 1 && s.shown()[4] == 0,
        "frame shown"
    );
    assert_eq!(s.shown_pal[1], 0xF800, "red in RGB565");

    // a HELLO clears what is being built, not what is shown
    apply(&mut s, |o| display::hello(4, 4, 0, 0, o));
    assert!(
        s.have && s.shown()[0] == 1 && s.build()[0] == 0,
        "the shown frame stays"
    );

    // the renderer holds `shown`: the copy waits
    let w = wire(|o| display::frame(9, o));
    apply_packet(&mut s, &w, false);
    assert!(s.copy_pending && s.shown()[0] == 1, "pending");
    assert_eq!(s.lost, 1, "frame 8 lost");
    assert!(
        s.publish() && s.shown()[0] == 0 && !s.copy_pending,
        "published"
    );

    // out of bounds, a mode larger than the buffers
    let bad0 = s.bad;
    apply(&mut s, |o| display::pixels(14, &row, o));
    apply(&mut s, |o| display::hello(8, 8, 0, 0, o));
    assert!(s.bad == bad0 + 2 && s.w == 4, "rejected ({})", s.bad - bad0);
}

#[test]
fn fit_and_scale() {
    assert_eq!(
        display::fit(320, 200, 4, 3, 296, 240),
        (296, 222),
        "4:3 in 296x240"
    );
    assert_eq!(display::fit(160, 100, 0, 0, 296, 240), (296, 185), "16:10");
    assert_eq!(display::fit(100, 200, 0, 0, 296, 240), (120, 240), "tall");

    // rounded: the corners must lie inside the cut-out
    assert_eq!(
        display::fit_rounded(320, 200, 4, 3, 296, 240, 0),
        (296, 222),
        "radius 0 = plain fit"
    );
    let (w, h) = display::fit_rounded(320, 200, 4, 3, 296, 240, 80);
    assert!(
        w < 296 && h < 222 && w * 3 / 4 >= h - 1 && w * 3 / 4 <= h + 1,
        "radius 80 keeps 4:3: {w}x{h}"
    );
    {
        let (x0, y0) = ((296 - w) / 2, (240 - h) / 2);
        let (dx, dy) = (80 - x0, 80 - y0);
        assert!(
            dx <= 0 || dy <= 0 || dx * dx + dy * dy <= 80 * 80,
            "corner inside ({w}x{h})"
        );
        let (w2, h2) = (w + 1, (w + 1) * 3 / 4);
        let (x1, y1) = ((296 - w2) / 2, (240 - h2) / 2);
        let (ex, ey) = (80 - x1, 80 - y1);
        assert!(
            ex > 0 && ey > 0 && ex * ex + ey * ey > 80 * 80,
            "it is the largest"
        );
    }
    // tall: corners are clear of the arc
    assert_eq!(
        display::fit_rounded(100, 200, 0, 0, 296, 240, 80),
        (120, 240),
        "tall unaffected"
    );
    // radius clamped to half the screen
    let (w, h) = display::fit_rounded(100, 200, 0, 0, 296, 240, 400);
    assert!(
        (1..=296).contains(&w) && (1..=240).contains(&h),
        "huge radius: {w}x{h}"
    );
    let (w, h) = display::fit_rounded(1, 1, 0, 0, 4, 4, 2);
    assert!(
        (1..=4).contains(&w) && (1..=4).contains(&h),
        "tiny: {w}x{h}"
    );

    let (mut build, mut shown) = ([0u8; 4], [0u8; 4]);
    let mut s = Screen::new(&mut build[..], &mut shown[..]);
    s.apply(HELLO, &[2, 0, 2, 0, 0, 0, 0], true);
    s.apply(PIXELS, &[0, 0, 0, 0, 0, 10, 20, 30, 40], true);
    s.apply(FRAME, &[0, 0], true);
    let mut out = [0xAAAAu16; 4 * 4 + 4];
    s.scale565(&mut out, 5, 4, 4); // 2×2 → 4×4 into a 5-wide buffer
    let sp = s.shown_pal;
    assert!(
        out[0] == sp[10] && out[1] == sp[10] && out[2] == sp[20],
        "row 0"
    );
    assert!(
        out[5 * 2] == sp[30] && out[5 * 3 + 3] == sp[40],
        "rows 2, 3"
    );
    assert_eq!(out[4], 0xAAAA, "the stride's gap untouched");
}

/// Raw DEFLATE (no zlib header) into `out`; fails when it is broken, cut or would not fit.
fn inflate(input: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut d = DecompressorOxide::new();
    let (status, _, written) = decompress(
        &mut d,
        input,
        out,
        0,
        inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
    );
    (status == TINFLStatus::Done).then_some(written)
}

#[test]
fn deflate() {
    let (mut build, mut shown) = ([0u8; 64], [0u8; 64]);
    let mut s = Screen::new(&mut build[..], &mut shown[..]);
    s.apply(HELLO, &[8, 0, 8, 0, 0, 0, 0], true);
    let px: Vec<u8> = (0..16usize).map(|i| (i / 4 + 1) as u8).collect();
    let z = compress_to_vec(&px, 1);

    // no inflate supplied: a bad packet
    let w = wire(|o| display::pixels_enc(8, ENC_DEFLATE, &z, o));
    apply_packet(&mut s, &w, true);
    assert!(s.bad == 1 && s.build()[8] == 0, "no inflate: bad");

    s.inflate = Some(inflate);
    apply_packet(&mut s, &w, true);
    assert!(
        s.bad == 1 && s.build()[8..24] == px[..],
        "rows 1-2 inflated"
    );

    // a stream that would run past the frame's end
    let w = wire(|o| display::pixels_enc(56, ENC_DEFLATE, &z, o));
    apply_packet(&mut s, &w, true);
    assert_eq!(s.bad, 2, "past the end: bad");

    // corrupt / cut streams
    let w = wire(|o| display::pixels_enc(0, ENC_DEFLATE, &z[..z.len() / 2], o));
    apply_packet(&mut s, &w, true);
    assert_eq!(s.bad, 3, "cut: bad");
    let w = wire(|o| display::pixels_enc(0, ENC_DEFLATE, &[0xFF; 4], o));
    apply_packet(&mut s, &w, true);
    assert_eq!(s.bad, 4, "junk: bad");
    let w = wire(|o| display::pixels_enc(0, 7, &px, o));
    apply_packet(&mut s, &w, true);
    assert_eq!(s.bad, 5, "unknown encoding: bad");
}

#[test]
fn wheel() {
    let mut w = Wheel::default();
    let ev = |usage, down| display::KeyEvent { usage, down };
    let (e, n) = w.turn(0x4F, 1000);
    assert!(n == 1 && e[0] == ev(0x4F, true), "Right down");
    let (e, n) = w.turn(0x4F, 1100);
    assert!(
        n == 1 && e[0] == ev(0x4F, true),
        "another detent: a repeated press"
    );
    assert_eq!(
        w.tick(1249, false),
        None,
        "held 150 ms after the last detent"
    );
    assert_eq!(w.tick(1250, false), Some(ev(0x4F, false)), "then up");
    assert_eq!(w.tick(2000, false), None, "once");
    w.turn(0x4F, 3000);
    let (e, n) = w.turn(0x50, 3010);
    assert!(
        n == 2 && e[0] == ev(0x4F, false) && e[1] == ev(0x50, true),
        "the other way"
    );
    assert_eq!(w.tick(3011, true), Some(ev(0x50, false)), "force: up now");
    // the clock wraps
    w.turn(0x4F, 0xFFFF_FFF0);
    assert_eq!(w.tick(0x10, false), None, "across the wrap: still held");
    assert!(w.tick(0x90, false).is_some(), "then up");
}
