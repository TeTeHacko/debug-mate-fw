//! OTA order of an update over USB (two receive buffers) and its status — the Rust twin of
//! `tests/native/test_ota.cpp`.
use dm_core::ota::{BUFFERS, CHUNK, Error, Ota, STATUS_SIZE, State, TIMEOUT_MS};

#[test]
fn full_update() {
    let mut o = Ota::new();
    assert_eq!(o.state, State::Idle);
    assert_eq!(o.expect(), 0, "nothing begun");
    let size = 3 * CHUNK + 100;
    assert!(o.begin(size, 0x38_0000), "begin");
    assert_eq!(o.state, State::Busy);
    assert!(o.begin(size, 0x38_0000), "a begin while busy starts over");
    assert_eq!(o.state, State::Busy);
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

    let s = o.status_pack(false);
    assert_eq!(s.len(), STATUS_SIZE);
    assert!(s[0] == State::Done as u8 && s[1] == 0 && s[3] == 0);
    assert!(
        s[4] == size as u8 && s[5] == (size >> 8) as u8 && s[6] == 0 && s[7] == 0,
        "size"
    );
    assert!(s[8] == s[4] && s[9] == s[5], "written");
    assert_eq!(s[2], 0, "confirmed");
    assert_eq!(
        o.status_pack(true)[2],
        1,
        "the running image is unconfirmed"
    );
    assert_eq!(o.status_pack(true)[3..], s[3..], "the rest is the same");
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
    let s = o.status_pack(false);
    assert!(
        s[0] == State::Error as u8 && s[1] == Error::Write as u8 && s[12] == 0x05 && s[13] == 0x01,
        "status"
    );

    o.abort();
    assert_eq!(o.state, State::Idle);
    assert!(o.begin(10, 0x38_0000), "begin");
    o.abort();
    assert_eq!(
        o.state,
        State::Idle,
        "abort works while the task is busy too"
    );
}

#[test]
fn abort_from_every_state() {
    let cap = 0x38_0000;
    // Each setup reaches a state; abort must always bring it to a clean IDLE.
    let setups: [fn(&mut Ota); 6] = [
        |_| {},                           // idle
        |o| _ = o.begin(8192, 0x38_0000), // busy (the task prepares the slot)
        |o| {
            o.begin(8192, 0x38_0000);
            o.ready();
        }, // ready, nothing received
        |o| {
            o.begin(8192, 0x38_0000);
            o.ready();
            o.received(4096);
            o.wrote(4096);
        }, // between chunks
        |o| {
            o.begin(8192, 0x38_0000);
            o.ready();
            o.received(8192);
            o.wrote(8192);
        }, // all written, before finish
        |o| {
            o.begin(4096, 0x38_0000);
            o.ready();
            o.received(4096);
            o.wrote(4096);
            o.finishing();
        }, // finishing / verifying
    ];
    for (i, f) in setups.iter().enumerate() {
        let mut o = Ota::new();
        f(&mut o);
        o.abort();
        assert_eq!(o.state, State::Idle, "setup {i}");
        assert_eq!((o.size, o.received, o.written), (0, 0, 0), "setup {i}");
        assert!(
            !o.finish_ok() && o.expect() == 0 && o.to_write() == 0,
            "setup {i}"
        );
        assert!(
            o.begin(4096, cap),
            "a new update starts after the abort, setup {i}"
        );
        assert_eq!(o.state, State::Busy);
    }
    let mut o = Ota::new();
    o.fail(Error::Write, 1);
    o.abort();
    assert_eq!((o.state, o.err), (State::Idle, Error::Ok));
    o.done();
    o.abort();
    assert_eq!(o.state, State::Idle);
}

#[test]
fn ready_after_abort_stays_idle() {
    let mut o = Ota::new();
    o.begin(4096, 0x38_0000);
    o.abort(); // while the task erases
    o.ready(); // the task finishes the erase
    assert_eq!(o.state, State::Idle);
}

#[test]
fn begin_while_busy_restarts() {
    let mut o = Ota::new();
    o.begin(8192, 0x38_0000);
    assert!(o.begin(4096, 0x38_0000), "a stale BUSY update is replaced");
    assert_eq!((o.state, o.size), (State::Busy, 4096));
    o.ready();
    o.received(4096);
    o.wrote(4096);
    o.finishing(); // stuck verifying, host gone
    assert!(o.begin(12288, 0x38_0000));
    assert_eq!(
        (o.state, o.size, o.received, o.written),
        (State::Busy, 12288, 0, 0)
    );
    assert!(
        o.begin(0x38_0001, 0x38_0000),
        "a bad size is reported, not refused"
    );
    assert_eq!(o.state, State::Error);
}

#[test]
fn watchdog_aborts_a_silent_update() {
    let mut o = Ota::new();
    o.touch(1000);
    assert!(!o.expire(1000 + TIMEOUT_MS * 2), "idle: nothing to abort");
    o.begin(4096, 0x38_0000);
    o.touch(5000);
    assert!(!o.expire(5000 + TIMEOUT_MS - 1));
    assert_eq!(o.state, State::Busy);
    assert!(o.expire(5000 + TIMEOUT_MS), "BUSY, silent for 10 s");
    assert_eq!(o.state, State::Idle);

    // all written, no FINISH: READY times out too; progress restarts the clock
    o.begin(4096, 0x38_0000);
    o.touch(20_000);
    o.ready();
    o.received(4096);
    o.touch(28_000);
    assert!(!o.expire(30_000));
    assert!(o.expire(28_000 + TIMEOUT_MS));
    assert_eq!(o.state, State::Idle);

    // the clock wraps
    o.begin(4096, 0x38_0000);
    o.touch(u32::MAX - 100);
    assert!(!o.expire(u32::MAX));
    assert!(o.expire(TIMEOUT_MS));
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

#[test]
fn replacing_an_update_discards_its_partial_chunk() {
    let mut rx = dm_core::ota::RxChunk::default();
    let mut chunk = [0; CHUNK as usize];
    assert_eq!(rx.push(1, 128, &[1; 64], &mut chunk), Ok(None));
    assert_eq!(rx.push(2, 8, &[2; 8], &mut chunk), Ok(Some(8)));
    assert_eq!(&chunk[..8], &[2; 8]);
    assert_eq!(rx.push(2, 8, &[3; 9], &mut chunk), Err(Error::Data));
}
