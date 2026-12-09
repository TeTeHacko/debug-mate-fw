//! OTA order of an update over USB (two receive buffers) and its status — the Rust twin of
//! `tests/native/test_ota.cpp`.
use dm_core::ota::{BUFFERS, CHUNK, Error, Ota, STATUS_SIZE, State};

#[test]
fn full_update() {
    let mut o = Ota::new();
    assert_eq!(o.state, State::Idle);
    assert_eq!(o.expect(), 0, "nothing begun");
    let size = 3 * CHUNK + 100;
    assert!(o.begin(size, 0x38_0000), "begin");
    assert_eq!(o.state, State::Busy);
    assert!(!o.begin(size, 0x38_0000), "the task is still erasing");
    assert_eq!(o.expect(), 0, "not ready yet");
    o.ready();
    assert_eq!(o.to_write(), 0, "nothing received");
    assert!(!o.finish_ok(), "nothing written");

    // two chunks fill both buffers, the third waits for a write
    assert_eq!(o.expect(), CHUNK);
    o.received(CHUNK);
    assert_eq!(o.expect(), CHUNK);
    o.received(CHUNK);
    assert_eq!(o.expect(), 0, "both buffers full");
    assert_eq!(o.to_write(), CHUNK);
    o.wrote(CHUNK);
    assert_eq!(o.expect(), CHUNK, "a buffer is free");
    o.received(CHUNK);
    assert_eq!(o.expect(), 0);
    let n = o.to_write();
    o.wrote(n);
    assert_eq!(o.expect(), 100, "the last, short chunk");
    o.received(100);
    assert_eq!(o.expect(), 0, "all received");
    assert!(!o.finish_ok(), "not all written");
    assert_eq!(o.to_write(), CHUNK);
    o.wrote(CHUNK);
    assert_eq!(o.to_write(), 100);
    o.wrote(100);
    assert_eq!(o.to_write(), 0);
    assert!(o.finish_ok(), "written {}", o.written);
    o.finishing();
    assert!(o.state == State::Busy && !o.finish_ok());
    o.done();
    assert_eq!(o.state, State::Done);

    let s = o.status_pack();
    assert_eq!(s.len(), STATUS_SIZE);
    assert!(s[0] == State::Done as u8 && s[1] == 0 && s[2] == 0 && s[3] == 0);
    assert!(
        s[4] == size as u8 && s[5] == (size >> 8) as u8 && s[6] == 0 && s[7] == 0,
        "size"
    );
    assert!(s[8] == s[4] && s[9] == s[5], "written");
}

#[test]
fn errors() {
    assert_eq!(BUFFERS, 2);
    let mut o = Ota::new();
    assert!(o.begin(0x38_0001, 0x38_0000), "accepted, but fails");
    assert!(o.state == State::Error && o.err == Error::Size);
    assert!(o.begin(0, 0x38_0000), "empty");
    assert!(o.state == State::Error && o.err == Error::Size);

    assert!(o.begin(10, 0x38_0000), "an error is cleared by a new begin");
    assert!(o.state == State::Busy && o.err == Error::Ok);
    o.ready();
    o.received(10);
    o.fail(Error::Write, 0x105);
    assert!(o.state == State::Error && o.esp_err == 0x105);
    assert!(
        o.expect() == 0 && o.to_write() == 0,
        "nothing after an error"
    );
    let s = o.status_pack();
    assert!(
        s[0] == State::Error as u8 && s[1] == Error::Write as u8 && s[12] == 0x05 && s[13] == 0x01,
        "status"
    );

    o.abort();
    assert_eq!(o.state, State::Idle);
    assert!(o.begin(10, 0x38_0000), "begin");
    o.abort();
    assert_eq!(o.state, State::Busy, "not aborted while the task works");
}

#[test]
fn wire_values() {
    // The codes are part of the wire format read by tools/dmctl.py.
    assert_eq!(
        [
            State::Idle,
            State::Busy,
            State::Ready,
            State::Done,
            State::Error
        ]
        .map(|s| s as u8),
        [0, 1, 2, 3, 4]
    );
    assert_eq!(
        [
            Error::Ok,
            Error::Size,
            Error::Begin,
            Error::Write,
            Error::Image,
            Error::Project,
            Error::Boot,
            Error::Data
        ]
        .map(|e| e as u8),
        [0, 1, 2, 3, 4, 5, 6, 7]
    );
}
