//! `tools/xiao-console/dispenc.h` (the test console's `disp` sender) against `dm_display` — the
//! Rust twin of `tests/native/test_dispenc.cpp`: the same packets byte for byte, and the picture
//! it sends decodes into the frame the bench expects.
use dm_proto::display::{
    self, FRAME, HELLO, PALETTE, PIXELS, Rx, RxEvent, Screen, WIRE_MAX_PACKET, dispenc,
};

#[test]
fn packets() {
    let mut a = vec![0u8; WIRE_MAX_PACKET];
    let mut b = vec![0u8; dispenc::PACKET_MAX + 1100];
    // payload lengths around the 254-byte COBS block edges, with and without zeros
    for zeros in 0..3u32 {
        let mut n = 0u32;
        while n < 1100 {
            let px: Vec<u8> = (0..n)
                .map(|i| match zeros {
                    0 => 1,
                    1 => (i * 7) as u8,
                    _ => {
                        if i % 5 != 0 {
                            0
                        } else {
                            i as u8
                        }
                    }
                })
                .collect();
            let head = [0x40, 0x0B, 0, 0, 0];
            let want = display::packet(PIXELS, &head, &px, &mut a).unwrap();
            let got = dispenc::packet(PIXELS, &head, &px, &mut b);
            assert!(
                want == got && a[..got] == b[..got],
                "zeros {zeros} n {n}: {want} vs {got}"
            );
            n += if n < 520 { 1 } else { 37 };
        }
    }
    let h = [64, 0, 48, 0, 0, 4, 3];
    let want = display::hello(64, 48, 4, 3, &mut a).unwrap();
    let got = dispenc::packet(HELLO, &h, &[], &mut b);
    assert!(want == got && a[..got] == b[..got], "hello");
    let got = dispenc::hello_pkt(64, 48, 4, 3, &mut b);
    assert!(want == got && a[..got] == b[..got], "hello_pkt");
    let want = display::frame(0x100, &mut a).unwrap();
    let got = dispenc::packet(FRAME, &[0, 1], &[], &mut b);
    assert!(want == got && a[..got] == b[..got], "frame");
    let got = dispenc::frame_pkt(0x100, &mut b);
    assert!(want == got && a[..got] == b[..got], "frame_pkt");
    let pal: Vec<u8> = (0..30u32).map(|i| (i * 7 + 1) as u8).collect();
    let want = display::packet(PALETTE, &[0], &pal, &mut a).unwrap();
    let got = dispenc::palette_pkt(0, &pal, &mut b);
    assert!(want == got && a[..got] == b[..got], "palette_pkt");
    let px: Vec<u8> = (0..130u32)
        .map(|i| if i % 5 != 0 { (i + 1) as u8 } else { 0 })
        .collect();
    let want = display::pixels(130, &px, &mut a).unwrap();
    let got = dispenc::pixels_pkt(130, &px, &mut b);
    assert!(want == got && a[..got] == b[..got], "pixels_pkt");
}

#[test]
fn picture() {
    let mut scratch = [0u8; dispenc::PACKET_MAX];
    let (mut build, mut shown) = (vec![0u8; 64 * 48], vec![0u8; 64 * 48]);
    let mut s = Screen::new(&mut build[..], &mut shown[..]);
    let mut rx = Box::new(Rx::new());
    let mut wire: Vec<u8> = b"disp 3 frames\r\n".to_vec(); // text between the packets
    for n in [0xA5C1u16, 0xA5C2, 0xA5C3] {
        dispenc::frame(n, &mut scratch, |p| wire.extend_from_slice(p));
        wire.extend_from_slice(b"disp\r\n");
    }
    let (mut frames, mut last) = (0, 0u16);
    for &byte in &wire {
        if let RxEvent::Packet { ty, payload } = rx.byte(byte)
            && s.apply(ty, payload, true)
        {
            frames += 1;
            last = s.last_frame.unwrap();
        }
    }
    assert!(
        frames == 3 && s.lost == 0 && s.bad == 0 && rx.errors == 0,
        "frames {frames} lost {} bad {} errors {}",
        s.lost,
        s.bad,
        rx.errors
    );
    assert_eq!(last, 0xA5C3, "last frame");
    assert!(
        s.w == 64 && s.h == 48 && s.aspect_w == 4 && s.aspect_h == 3,
        "mode"
    );
    let mut bad = 0;
    for y in 0..48u32 {
        for x in 0..64u32 {
            bad += u32::from(s.shown()[(y * 64 + x) as usize] != dispenc::pixel(x, y, 0xA5C3));
        }
    }
    assert_eq!(bad, 0, "wrong pixels");
    // 0xA5C3 = 1010...: the first cell is a set bit
    assert!(
        s.shown()[0] == 1 && s.shown()[63] == 8 && s.shown()[40 * 64] == 9,
        "bars and counter"
    );
    assert!(
        s.pal[1] == display::rgb565(255, 0, 0) && s.shown_pal[8] == display::rgb565(255, 128, 0),
        "palette"
    );
}
