//! Who answers on a sniffed bus, and who stopped — the Rust twin of `tests/native/test_i2ccensus.cpp`.
use dm_core::i2ccensus::{Census, Event, LOST_AFTER};

#[test]
fn census() {
    let mut c = Census::new();
    let (ev, a) = c.feed("0x40 R 41");
    assert!(
        ev == Event::None && a == Some(0x40),
        "one answer is not enough"
    );
    assert_eq!(c.feed("0x40 R 41").0, Event::New, "new after the second");
    assert!(
        c.feed("0x4D R").0 == Event::None && c.feed("0x4D R").0 == Event::None,
        "an ACKed read with no data is a glitch"
    );
    assert_eq!(c.feed("0x40 W 00 | R 41 27").0, Event::None, "known");
    c.feed("0x40 R 41"); // a real device: answers again and again
    assert!(
        c.feed("0x38 R NACK").0 == Event::None && !c.present(0x38),
        "never answered: no news"
    );
    // INA226 rewired wrongly: NACKs; lost after LOST_AFTER in a row
    let mut ev = Event::None;
    for _ in 0..LOST_AFTER {
        ev = c.feed("0x40 R NACK").0;
    }
    assert!(
        ev == Event::Lost && c.is_lost(0x40) && !c.present(0x40),
        "lost"
    );
    assert_eq!(c.feed("0x40 R NACK").0, Event::None, "reported once");
    // one answer in between resets the count
    c.feed("0x77 R 00");
    c.feed("0x77 R 00");
    c.feed("0x77 R NACK");
    c.feed("0x77 R 00");
    c.feed("0x77 R NACK");
    assert_eq!(
        c.feed("0x77 R NACK").0,
        Event::None,
        "misses reset by an answer"
    );
    assert!(
        c.feed("0x40 R 41").0 == Event::Back && c.present(0x40),
        "back"
    );
    assert_eq!(
        c.feed("(i2c bus released)").0,
        Event::None,
        "other lines ignored"
    );
    // a master rebooting with its pins changing hands: noise answered at 0x46 twice and at 0x7F
    assert!(
        c.feed("0x7F R 00").0 == Event::None
            && c.feed("0x7F R 00").0 == Event::None
            && !c.present(0x7F),
        "reserved addresses are never counted"
    );
    c.feed("0x46 W");
    assert_eq!(c.feed("0x46 W").0, Event::New, "two answers: counted");
    for _ in 0..LOST_AFTER {
        ev = c.feed("0x46 W NACK").0;
    }
    assert!(
        ev == Event::None && !c.is_lost(0x46) && !c.present(0x46),
        "a few answers then silence: noise, forgotten, not lost"
    );
    c.feed("0x46 W");
    assert_eq!(
        c.feed("0x46 W").0,
        Event::New,
        "and counted again when it really answers"
    );
}
