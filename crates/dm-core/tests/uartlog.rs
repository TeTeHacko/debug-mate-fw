//! UART scrollback and auto-baud — port of `tests/native/test_uartlog.cpp`.
use dm_core::uartlog::{
    AUTOBAUD_MIN_EDGES, F_CONT, LINE_MAX, Line, Scrollback, autobaud_from_pulses, autobaud_snap,
};

fn text(l: Option<(&Line, u32)>) -> String {
    l.map_or("<null>".into(), |(l, _)| {
        String::from_utf8_lossy(l.text()).into_owned()
    })
}

#[test]
fn lines() {
    let mut slots = [Line::EMPTY; 8];
    let mut sb = Scrollback::new(&mut slots);
    assert!(sb.get(0).is_none(), "empty");
    sb.feed(b"boot\r\nhel", 100);
    sb.feed(b"lo\tw\x01rld\r\n\n", 250);
    assert_eq!(sb.count(), 3, "3 lines incl. the empty one");
    assert!(
        text(sb.get(0)).is_empty() && sb.get(0).unwrap().1 == 2,
        "empty line newest"
    );
    let (l, seq) = sb.get(1).unwrap();
    assert!(
        l.text() == b"hello w.rld" && l.t_ms == 100 && seq == 1,
        "CR dropped, tab, ctrl->'.', time of the first char"
    );
    assert!(
        text(sb.get(2)) == "boot" && sb.get(3).is_none(),
        "oldest / out of range"
    );
    // An open (partial) line is visible and keeps its start time.
    sb.feed(b"prompt> ", 400);
    sb.feed(b"x", 900);
    let (l, _) = sb.get(0).unwrap();
    assert!(
        l.text() == b"prompt> x" && l.t_ms == 400 && sb.is_open(),
        "open line"
    );
    // A new line after '\n' takes the time of its first character, not of the newline.
    sb.feed(b"\n", 1000);
    sb.feed(b"next", 1500);
    assert_eq!(sb.get(0).unwrap().0.t_ms, 1500, "start time");
}

#[test]
fn wrap_and_ring() {
    let mut slots = [Line::EMPTY; 4];
    let mut sb = Scrollback::new(&mut slots);
    let mut longl = "a".repeat(LINE_MAX + 10);
    longl.push('\n');
    sb.feed(longl.as_bytes(), 5);
    assert_eq!(sb.count(), 2, "long line split");
    let (old, _) = sb.get(1).unwrap();
    let (new, _) = sb.get(0).unwrap();
    assert!(
        usize::from(old.len) == LINE_MAX
            && new.len == 10
            && new.flags & F_CONT != 0
            && old.flags & F_CONT == 0,
        "continuation flag"
    );
    // Exactly LINE_MAX chars then newline: no empty continuation slot.
    let mut exact = "b".repeat(LINE_MAX);
    exact.push('\n');
    sb.clear();
    sb.feed(exact.as_bytes(), 1);
    assert_eq!(sb.count(), 1, "exact-length line is one slot");

    sb.clear();
    for i in 0..10 {
        sb.feed(format!("line{i}\n").as_bytes(), i);
    }
    let (l, seq) = sb.get(0).unwrap();
    assert!(
        sb.count() == 4 && l.text() == b"line9" && seq == 9,
        "ring newest"
    );
    let (l, seq) = sb.get(3).unwrap();
    assert!(
        l.text() == b"line6" && seq == 6 && sb.get(4).is_none(),
        "ring oldest kept"
    );
    let mut none: [Line; 0] = [];
    let mut z = Scrollback::new(&mut none);
    z.feed(b"x\n", 0);
    assert_eq!(z.count(), 0, "zero capacity is inert");
}

/// Synthesize the RX line of 8N1 text at `baud` as RMT would see it: run lengths in ticks of
/// `res_hz`, the idle gap between lines as one long pulse, optional +-1 tick jitter and glitches.
fn uart_pulses(text: &[u8], baud: f64, res_hz: u32, jitter: bool, glitch: bool) -> Vec<u32> {
    let mut bits = Vec::new();
    for &c in text {
        bits.push(0);
        for b in 0..8 {
            bits.push((c >> b) & 1);
        }
        bits.push(1);
    }
    let mut out = Vec::new();
    let bit_ticks = f64::from(res_hz) / baud;
    let (mut t, mut last_edge) = (0.0f64, 0.0f64);
    let mut rnd: u32 = 12345;
    for i in 1..=bits.len() {
        t += bit_ticks;
        if i == bits.len() || bits[i] != bits[i - 1] {
            let mut d = t - last_edge;
            if jitter {
                rnd = rnd.wrapping_mul(1103515245).wrapping_add(12345);
                d += f64::from(((rnd >> 16) % 3) as i32 - 1);
            }
            out.push((d + 0.5) as u32);
            last_edge = t;
        }
        if glitch && i % 97 == 0 {
            out.push(2);
        }
    }
    out.push(res_hz / 1000); // idle gap (1 ms)
    out
}

#[test]
fn autobaud() {
    let res = 40_000_000u32; // RMT RX at 40 MHz
    let line = b"baud 115200 line 17 The quick brown fox jumps over the lazy dog\r\n";
    let rates = [
        1200u32, 2400, 9600, 19200, 57600, 115200, 230400, 460800, 921600, 1000000, 2000000,
        3000000, 4000000, 5000000,
    ];
    for r in rates {
        for mode in 0..3 {
            let p = uart_pulses(line, f64::from(r), res, mode >= 1, mode == 2);
            let a =
                autobaud_from_pulses(&p, res).unwrap_or_else(|| panic!("{r} mode {mode}: none"));
            let est = a.baud;
            assert_eq!(
                autobaud_snap(est),
                Some(r),
                "{r} mode {mode} -> {est} (unit {}/16)",
                a.unit_x16
            );
            assert!(
                est > r * 99 / 100 && est < r * 101 / 100,
                "{r} mode {mode} accurate within 1 %: {est}"
            );
        }
    }
    // nRF52 "921600" really runs at ~941 kBd: still snaps to 921600.
    let nrf = uart_pulses(line, 941176.0, res, true, false);
    let est = autobaud_from_pulses(&nrf, res).map_or(0, |a| a.baud);
    assert_eq!(autobaud_snap(est), Some(921600), "nRF 921600");
    // Text without any single-bit pulse: every pulse is 5 bits, 1920 is indistinguishable from 9600.
    let zeros = uart_pulses(&[0xF0; 22], 9600.0, res, false, false);
    let e = autobaud_from_pulses(&zeros, res).map_or(0, |a| a.baud);
    assert!(
        e == 0 || autobaud_snap(e) == Some(1920) || autobaud_snap(e).is_none(),
        "ambiguous data: {e}"
    );
    let few = vec![347u32; AUTOBAUD_MIN_EDGES - 1];
    assert!(autobaud_from_pulses(&few, res).is_none(), "too few pulses");
    assert!(autobaud_from_pulses(&[], res).is_none(), "none");
    let idle = vec![res; 100]; // only long gaps (> 10 bits of anything plausible)
    assert!(
        autobaud_from_pulses(&idle, res).is_none_or(|a| autobaud_snap(a.baud).is_none()),
        "idle only -> no rate"
    );

    assert_eq!(autobaud_snap(115200 * 105 / 100), Some(115200), "+5 %");
    assert_eq!(autobaud_snap(100000), None, "between rates -> 0");
    assert!(
        autobaud_snap(0).is_none() && autobaud_snap(10_000_000).is_none(),
        "out of range"
    );
}

#[test]
fn target_scan_reads_the_newest_line_as_soon_as_it_closes() {
    let mut slots = [Line::EMPTY; 3];
    let mut sb = Scrollback::new(&mut slots);
    sb.feed(b"FW-ID: test", 0);
    assert!(sb.next_complete(-1, 2000).is_none());
    sb.feed(b" v1\n", 1);
    let (line, seq) = sb.next_complete(-1, 2000).unwrap();
    assert_eq!((line.text(), seq), (&b"FW-ID: test v1"[..], 0));
    sb.feed(b"one\ntwo\nthree\npartial", 2);
    assert_eq!(sb.next_complete(0, 2000).unwrap().1, 2);
    assert_eq!(sb.next_complete(0, 1).unwrap().1, 3);
    assert!(sb.next_complete(3, 2000).is_none());
}
