//! UART monitor buffer, 1200 bps touch, host baud policy and activity indicator — port of
//! `tests/native/test_bridge.cpp`.
use dm_core::bridge::{ACTIVITY_HOLD_MS, Activity, HostBaud, MONITOR_SIZE, Monitor, Touch};

fn cstr(b: &[u8]) -> &str {
    let n = b.iter().position(|&c| c == 0).unwrap();
    std::str::from_utf8(&b[..n]).unwrap()
}

#[test]
fn monitor() {
    let mut m = Monitor::new();
    let mut out = [0u8; 64];
    assert!(m.tail(&mut out) == 0 && out[0] == 0, "empty");
    m.append(b"hello\r\nworld\x01\xFF");
    m.tail(&mut out);
    assert_eq!(cstr(&out), "hello\nworld..", "sanitization");
    let mut small = [0u8; 6];
    m.tail(&mut small);
    let s = cstr(&small);
    assert!(
        s == "ld.." || s == "rld..",
        "tail into a small buffer: '{s}'"
    );
    assert_eq!(s.len(), 5, "length out_len-1");

    // overflow: the last MONITOR_SIZE characters remain
    let mut m = Monitor::new();
    let mut all = std::string::String::new();
    for i in 0..3000 {
        let c = b'a' + (i % 26) as u8;
        m.append(&[c]);
        all.push(c as char);
    }
    let mut big = [0u8; MONITOR_SIZE + 16];
    let n = m.tail(&mut big);
    assert!(
        n == MONITOR_SIZE && all[all.len() - n..] == *cstr(&big),
        "wrap: {n}"
    );
    assert_eq!(m.tail(&mut []), 0, "out_len 0");
}

#[test]
fn touch() {
    let mut t = Touch::new();
    // pyserial open(1200): coding 1200, DTR 1; close: DTR 0 -> reboot
    assert!(!t.line_coding(1200), "coding alone does nothing");
    assert!(!t.line_state(true), "DTR up does nothing");
    assert!(t.line_state(false), "DTR low at 1200 -> reboot");

    let mut t = Touch::new();
    t.line_coding(115200);
    t.line_state(true);
    assert!(!t.line_state(false), "115200 close");

    // DTR already low and the host switches to 1200 (no edge) -> nothing
    let mut t = Touch::new();
    t.line_state(false);
    assert!(
        !t.line_coding(1200) && !t.line_state(false),
        "no edge, nothing"
    );

    // open terminal, user switches to 1200 Bd -> nothing until the port is closed
    let mut t = Touch::new();
    t.line_coding(9600);
    t.line_state(true);
    assert!(!t.line_coding(1200), "switching to 1200 at runtime");
    assert!(!t.line_state(true), "DTR stays");
}

#[test]
fn hostbaud() {
    let mut h = HostBaud::new();
    assert_eq!(h.line_coding(9600), None, "enumeration coding ignored");
    assert_eq!(
        h.line_state(true),
        Some(9600),
        "open applies the host coding"
    );
    assert_eq!(h.line_coding(115200), Some(115200), "change while open");
    assert_eq!(h.line_state(true), None, "DTR still high -> nothing");
    assert_eq!(h.line_state(false), None, "close");
    assert_eq!(h.line_state(true), Some(115200), "reopen");
    assert_eq!(h.line_coding(1200), None, "1200 not applied");
    h.line_state(false);
    assert_eq!(h.line_state(true), None, "reopen at 1200 not applied");
}

#[test]
fn dtr_only_preserves_baud_until_the_host_sets_line_coding() {
    let mut h = HostBaud::new();
    assert_eq!(h.line_state(true), None, "DTR-only open");
    assert_eq!(h.line_state(false), None, "close without coding");
    assert_eq!(h.line_state(true), None, "DTR-only reopen");

    // 8000 Bd is also the USB class's default. An explicit request for it is valid.
    assert_eq!(h.line_coding(8000), Some(8000));
    assert_eq!(h.line_state(false), None);
    assert_eq!(h.line_state(true), Some(8000), "reopen with known coding");

    // A USB bus reset starts a fresh control session.
    let mut h = HostBaud::default();
    assert_eq!(h.line_state(true), None, "open on a fresh USB connection");
}

#[test]
fn activity() {
    let mut a = Activity::new();
    assert!(!a.update(500, 0), "first update only latches");
    assert!(!a.update(500, 100), "idle");
    assert!(a.update(501, 200), "one byte lights it");
    assert!(a.update(501, 200 + ACTIVITY_HOLD_MS - 1), "held");
    assert!(!a.update(501, 200 + ACTIVITY_HOLD_MS), "then off");
    assert!(a.update(0, 1000), "counter reset counts as traffic");
    let mut w = Activity::new();
    w.update(0, 0xFFFF_FF00);
    let mut on = true;
    let mut t = 0xFFFF_FF00u32;
    for c in 1..10 {
        on = on && w.update(c, t);
        t = t.wrapping_add(100);
    }
    assert!(on, "steady traffic across the wrap");
    assert!(
        !w.update(9, 0xFFFF_FF00u32.wrapping_add(900 + ACTIVITY_HOLD_MS)),
        "off after the wrap"
    );
}

#[test]
fn an_unchanged_or_zero_rate_is_not_written_again() {
    use dm_core::bridge::baud_needs_write;
    assert!(baud_needs_write(115_200, 230_400));
    assert!(!baud_needs_write(230_400, 230_400));
    assert!(!baud_needs_write(230_400, 0));
}
