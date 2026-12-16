//! The menu's PC status line — port of `tests/native/test_pcbar.cpp`.
#![allow(missing_docs)]

use dm_core::pcbar::{ACTS, Activity, PcAct, PcBar, Rate, Symbol, classify};
use dm_core::remote::req;

#[test]
fn what_each_request_is_about() {
    use PcAct::*;
    let cases: &[(u8, u16, Option<PcAct>)] = &[
        (req::GET_STATUS, 0, Some(Poll)),
        (req::GET_VERSION, 0, Some(Poll)),
        (req::CHART, 3, Some(Poll)),
        (req::PORT_LIVE, 0, Some(Poll)),
        (req::DIAG, 0, Some(Poll)),
        (req::HEAP, 0, Some(Poll)),
        (req::SCREENSHOT, 1, Some(Screen)),
        (req::SCREEN_READ, 0, Some(Screen)),
        (req::INPUT, 2, Some(Screen)),
        (req::SET_VIEW, 3, Some(Screen)),
        (req::LOG, 0, Some(Log)),
        (req::GET_MONITOR, 0, Some(Log)),
        (req::UART_TX, 0, Some(Type)),
        (req::SET_BAUD, 0xC200, Some(Set)),
        (req::SET_TARGET, 1, Some(Set)),
        (req::RESET_STATS, 0, Some(Set)),
        (req::PORT, 0xFFFF, Some(Poll)),
        (req::PORT, 1, Some(Set)),
        (req::PULLUP, 0xFFFF, Some(Poll)),
        (req::PULLUP, 1, Some(Set)),
        (req::BACKLIGHT, 0, Some(Poll)),
        (req::BACKLIGHT, 80, Some(Set)),
        (req::AUTOBAUD, 0, Some(Poll)),
        (req::AUTOBAUD, 1, Some(Set)),
        (req::I2C, 0, Some(Bus)),
        (req::I2C_RESULT, 0, Some(Bus)),
        (req::EMU, 0, Some(Bus)),
        (req::IO_OUT, 1, Some(Bus)),
        (req::LA, 1, Some(La)),
        (req::LA_READ, 0, Some(La)),
        (req::TARGET, 1, Some(Board)),
        (req::PINS, 0, Some(Board)),
        (req::OTA, 0, Some(Ota)),
        // the summaries every status poll reads (the Web UI lit them for good)
        (req::TARGET, 0, Some(Poll)),
        (req::COREDUMP, 0, Some(Poll)),
        (req::COREDUMP, 1, Some(Crash)),
        (req::COREDUMP, 2, Some(Crash)),
        (req::COREDUMP_READ, 0, Some(Crash)),
        (req::STREAM, 1, None),
        (req::CLIENT, 1, None), // the client hello: its own icon, no activity
        (0xEE, 0, Some(Poll)),
    ];
    for &(r, w, want) in cases {
        assert_eq!(classify(r, w), want, "request {r:#04x} w {w}");
    }
}

#[test]
fn shown_for_three_seconds() {
    let mut a = Activity::new();
    assert_eq!(a.recent(0), 0, "nothing seen (at t 0 too)");
    a.note(PcAct::Log, 1000);
    a.note(PcAct::Screen, 2500);
    let both = 1 << PcAct::Log as u32 | 1 << PcAct::Screen as u32;
    assert_eq!(a.recent(3999), both);
    assert_eq!(
        a.recent(4000),
        1 << PcAct::Screen as u32,
        "the log gone after 3 s"
    );
    assert_eq!(a.recent(5500), 0, "all gone");
    a.note(PcAct::Poll, 0xFFFF_FF00);
    assert_eq!(
        a.recent(0x0000_0100),
        1 << PcAct::Poll as u32,
        "the clock wrapping"
    );
}

#[test]
fn throughput() {
    let mut r = Rate::new();
    assert_eq!(r.step(1000, 0), 0, "first sample");
    assert_eq!(r.step(1500, 70_000), 0, "half a window: nothing yet");
    assert_eq!(r.step(2000, 140_000), 140_000, "140 kB in 1 s");
    assert_eq!(
        r.step(2600, 150_000),
        140_000,
        "kept until the next window ends"
    );
    assert_eq!(r.step(3250, 150_000), 8000, "10 kB in 1.25 s");
    assert_eq!(r.step(4300, 150_000), 0, "idle");
    let mut r = Rate::new();
    r.step(0xFFFF_FF00, 0xFFFF_0000);
    assert_eq!(
        r.step(0x0000_0300, 0x0001_0000),
        131_072 * 1000 / 1024,
        "wrap"
    );
}

fn line(s: &PcBar) -> String {
    let (p, n) = s.pieces();
    p[..n]
        .iter()
        .map(|p| {
            let sym = match p.symbol {
                Symbol::Usb => "U".to_owned(),
                Symbol::Stream => "S".to_owned(),
                Symbol::Swd => "G".to_owned(),
                Symbol::Act(a) => format!("{a:?}").to_lowercase(),
            };
            if p.number.as_str().is_empty() {
                sym
            } else {
                format!("{sym} {}", p.number.as_str())
            }
        })
        .collect::<Vec<_>>()
        .join("  ")
}

#[test]
fn the_line() {
    let mut s = PcBar::default();
    assert_eq!(line(&s), "", "nothing");
    s.cdc_open = true;
    s.stream = true;
    s.swd = true;
    s.acts = 1 << PcAct::Poll as u32 | 1 << PcAct::Log as u32 | 1 << PcAct::Bus as u32;
    assert_eq!(line(&s), "U  poll  log  bus  S  G", "fixed order");
    s.swd_bps = 1023;
    assert!(
        line(&s).ends_with("  G"),
        "below 1 KiB/s no number: {}",
        line(&s)
    );
    s.swd_bps = 140 * 1024 + 500;
    assert!(
        line(&s).ends_with("G 140 KiB/s"),
        "throughput: {}",
        line(&s)
    );
    // an update shows its progress, also between its requests
    s.ota_percent = Some(47);
    assert!(line(&s).contains("  ota 47 %  "), "update: {}", line(&s));
    s.ota_percent = Some(130);
    assert!(line(&s).contains("ota 100 %"), "clamped: {}", line(&s));
    s.ota_percent = None;
    s.acts = 1 << PcAct::Ota as u32; // its last status reads, done: no number
    assert!(
        line(&s).contains("  ota  "),
        "update requests: {}",
        line(&s)
    );
    // every activity at once fits
    s.acts = (1 << ACTS.len()) - 1;
    s.ota_percent = Some(5);
    assert_eq!(s.pieces().1, ACTS.len() + 3);
}
