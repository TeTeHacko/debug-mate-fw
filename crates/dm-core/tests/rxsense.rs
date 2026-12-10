//! The display protocol, text and garbage sensed from the UART bytes — the Rust twin of
//! `tests/native/test_rxsense.cpp`.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
use dm_core::display::{self, WIRE_MAX_PACKET};
use dm_core::rxsense::{Event, RETRY_MS, Sense};

fn display_frame(n: u16) -> Vec<u8> {
    let mut out = vec![0u8; WIRE_MAX_PACKET];
    let mut b = Vec::new();
    let k = display::hello(320, 200, 4, 3, &mut out).unwrap();
    b.extend_from_slice(&out[..k]);
    let px: Vec<u8> = (0..256u32).map(|i| (i * 7) as u8).collect();
    let k = display::pixels(0, &px, &mut out).unwrap();
    b.extend_from_slice(&out[..k]);
    let k = display::frame(n, &mut out).unwrap();
    b.extend_from_slice(&out[..k]);
    b
}

/// What a UART set far too slow or too fast makes of a stream: mostly 0x00 / 0xFF / high bytes.
fn garbage(n: usize, mut seed: u32) -> Vec<u8> {
    (0..n)
        .map(|_| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let r = (seed >> 16) as u8;
            if r < 100 {
                0
            } else if r < 160 {
                0xFF
            } else {
                0x80 | r
            }
        })
        .collect()
}

/// A UART at `rx` baud reading bytes sent at `tx` baud (8N1, a gap of `gap` bit times between
/// bytes): what the Mate receives at a wrong rate.
fn misread(sent: &[u8], tx: f64, rx: f64, gap: usize) -> Vec<u8> {
    let mut line: Vec<u8> = Vec::new(); // the level per 1/16 of a tx bit
    let mut put = |level: u8, bits: usize| line.extend(std::iter::repeat_n(level, bits * 16));
    put(1, 20);
    for &b in sent {
        put(0, 1);
        for k in 0..8 {
            put((b >> k) & 1, 1);
        }
        put(1, 1 + gap);
    }
    put(1, 20);
    let mut out = Vec::new();
    let step = 16.0 * tx / rx;
    let mut i = 0usize;
    while i + 1 < line.len() {
        if line[i] == 1 {
            i += 1;
            continue;
        }
        let mid = i as f64 + step * 1.5;
        let mut b = 0u8;
        for k in 0..8 {
            let at = (mid + step * k as f64) as usize;
            if at < line.len() && line[at] == 1 {
                b |= 1 << k;
            }
        }
        out.push(b);
        i = (mid + step * 8.5) as usize;
    }
    out
}

#[test]
fn text_display_and_back() {
    let mut s = Sense::new();
    for t in (0..3000).step_by(100) {
        assert_eq!(
            s.feed(b"[  12.345] booting, all fine here\r\n", t),
            None,
            "text {t}"
        );
        let cz = "teplota 23 °C, vlhkost 45 % — žádná chyba ✓\r\n";
        assert_eq!(s.feed(cz.as_bytes(), t + 50), None, "UTF-8 {t}");
    }
    assert_eq!(s.feed(&display_frame(1), 3100), Some(Event::Display));
    for t in (3200..6000).step_by(100) {
        assert_eq!(s.feed(&display_frame(t as u16), t), None, "frames {t}");
    }
    assert!(s.display);
    assert_eq!(
        s.feed(b"rst:0x1 (POWERON),boot:0x8\r\nload:0x3fce\r\n", 6500),
        None,
        "too soon after the frames"
    );
    assert_eq!(
        s.feed(b"I (31) boot: ESP-IDF v5.4\r\n", 9100),
        Some(Event::Text)
    );
    assert!(!s.display);
    assert_eq!(s.feed(&display_frame(9), 9500), Some(Event::Display));
}

#[test]
fn garbage_once_per_retry() {
    let mut s = Sense::new();
    let mut ev = None;
    let mut t = 0;
    while t <= 600 && ev.is_none() {
        ev = s.feed(&garbage(200, t), t);
        t += 50;
    }
    assert_eq!(ev, Some(Event::Garbage));
    let mut more = 0;
    for u in (t..t + RETRY_MS - 100).step_by(50) {
        more += usize::from(s.feed(&garbage(200, u), u) == Some(Event::Garbage));
    }
    assert_eq!(more, 0, "at most once per RETRY_MS");
    for u in (t + RETRY_MS..t + RETRY_MS + 1200).step_by(50) {
        more += usize::from(s.feed(&garbage(200, u), u) == Some(Event::Garbage));
    }
    assert_eq!(more, 1, "again after RETRY_MS");

    let mut s = Sense::new();
    s.holdoff(0, 60_000);
    assert!(
        (0..30_000)
            .step_by(50)
            .all(|u| s.feed(&garbage(200, u), u) != Some(Event::Garbage)),
        "holdoff"
    );
    let mut s = Sense::new();
    assert_eq!(s.feed(&garbage(20, 1), 0), None);
    assert_eq!(s.feed(&garbage(20, 2), 700), None, "too few bytes");

    let mut s = Sense::new();
    s.feed(&display_frame(1), 0);
    for u in (50..3000).step_by(50) {
        let mut b = garbage(100, u);
        b.extend(display_frame(u as u16));
        assert_ne!(
            s.feed(&b, u),
            Some(Event::Garbage),
            "packets keep it from garbage"
        );
    }

    let mut s = Sense::new();
    s.feed(&garbage(400, 3), 0);
    s.rate_changed();
    assert_eq!(
        s.feed(b"hello at the new rate, a whole line\r\n", 600),
        None
    );
}

/// The real cases: frames at 1 / 5 Mbaud read at 115200 or 921600, a console read too fast or slow.
#[test]
fn wrong_rates() {
    let cases = [
        (true, 1e6, 115_200.0),
        (true, 5e6, 115_200.0),
        (true, 5e6, 921_600.0),
        (false, 115_200.0, 1e6),
        (false, 115_200.0, 5e6),
        (false, 9600.0, 115_200.0),
    ];
    for (frames, tx, rx) in cases {
        let mut sent = Vec::new();
        for f in 0..6u16 {
            if frames {
                sent.extend(display_frame(f));
            } else {
                sent.extend_from_slice(b"I (1234) app: temperature 23.5 C, all fine\r\n");
            }
        }
        let got = misread(&sent, tx, rx, 2);
        let mut s = Sense::new();
        let ev = (0..=2000).step_by(100).find_map(|u| s.feed(&got, u));
        assert_eq!(
            ev,
            Some(Event::Garbage),
            "{tx} read at {rx}: {} bytes",
            got.len()
        );
        let right = misread(&sent, tx, tx, 2);
        let mut s = Sense::new();
        let ok = s.feed(&right, 0).or_else(|| s.feed(&right, 600));
        assert_eq!(
            ok,
            frames.then_some(Event::Display),
            "{tx} at the right rate"
        );
    }
}

/// The streaming check agrees with the full decoder on damaged packets.
#[test]
fn damaged_packets_are_no_display() {
    let mut f = display_frame(3);
    let mid = f.len() / 2;
    f[mid] ^= 0x10;
    let mut s = Sense::new();
    // only the damaged packet: HELLO and FRAME still decode, so cut them off
    let only_pixels: Vec<u8> = {
        let mut out = vec![0u8; WIRE_MAX_PACKET];
        let px: Vec<u8> = (0..256u32).map(|i| (i * 7) as u8).collect();
        let k = display::pixels(0, &px, &mut out).unwrap();
        let mut p = out[..k].to_vec();
        p[k / 2] ^= 0x10;
        p
    };
    assert_eq!(s.feed(&only_pixels, 0), None, "a damaged packet");
    assert_eq!(
        s.feed(&f, 100),
        Some(Event::Display),
        "the intact ones around it"
    );
}
