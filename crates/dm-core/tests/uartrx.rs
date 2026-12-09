//! 8N1 decoded from the sniffer's 4 MS/s two-line samples — port of `tests/native/test_uartrx.cpp`.
use dm_core::uartrx::UartRx;

/// Samples of one line (the other held high), 4 per byte, first in the top bits.
struct Line {
    bit: u32,
    s: Vec<u8>,
}

impl Line {
    fn new(bit: u32) -> Self {
        Self { bit, s: Vec::new() }
    }
    fn level(&mut self, v: bool, n: f64) {
        for _ in 0..((n + 0.5) as i32) {
            self.s.push(if v { 3 } else { 3 & !(1 << self.bit) });
        }
    }
    fn text(&mut self, t: &[u8], spb: f64) {
        for &c in t {
            self.level(false, spb);
            for b in 0..8 {
                self.level((c >> b) & 1 != 0, spb);
            }
            self.level(true, spb);
        }
    }
    fn pack(&self) -> Vec<u8> {
        self.s
            .as_chunks::<4>()
            .0
            .iter()
            .map(|q| (q[0] << 6) | (q[1] << 4) | (q[2] << 2) | q[3])
            .collect()
    }
}

fn run(l: &Line, line_bit: u8, chunk: usize) -> String {
    let mut u = UartRx::new(4_000_000, 115200, line_bit);
    let mut all = String::new();
    for c in l.pack().chunks(chunk) {
        u.feed(c, |line| {
            all.push_str(line);
            all.push(';');
        });
    }
    all
}

#[test]
fn uartrx() {
    let spb = 4e6 / 115200.0;
    // an ESP32-S3 board's boot (chytra-budka): ROM banner, then its FW-ID line on D6 (bit 0)
    let mut d6 = Line::new(0);
    d6.level(true, 400.0);
    d6.text(b"ESP-ROM:esp32s3-20210327\r\n", spb);
    d6.level(true, 2000.0);
    d6.text(b"FW-ID: chytra-budka v1.42.0 rev4\r\n", spb);
    d6.level(true, 400.0);
    for chunk in [1, 13, 4096] {
        assert_eq!(
            run(&d6, 0, chunk),
            "ESP-ROM:esp32s3-20210327;FW-ID: chytra-budka v1.42.0 rev4;",
            "chunk {chunk}"
        );
    }
    assert_eq!(run(&d6, 1, 4096), "", "the other line is idle");

    // its real boot: the ROM text, D6 then held low for a while, and the FW-ID line sent right
    // after the pin rises again — the break separates the lines, the FW-ID is not lost
    let mut boot = Line::new(0);
    boot.level(true, 400.0);
    boot.text(b"entry 0x403c8924\r\n", spb);
    boot.level(true, 1000.0);
    boot.level(false, 40000.0); // 10 ms low
    boot.level(true, 3.0); // the UART driver takes the pin: idle high only a moment
    boot.text(b"FW-ID: chytra-budka v0.19.20-31-g6689060 rev3.2\r\n", spb);
    boot.level(true, 400.0);
    assert_eq!(
        run(&boot, 0, 4096),
        "entry 0x403c8924;FW-ID: chytra-budka v0.19.20-31-g6689060 rev3.2;",
        "after a break"
    );

    // a spike right before the first line (a false start) and a broken character before it
    let mut glitch = Line::new(0);
    glitch.level(true, 2000.0);
    glitch.level(false, 8.0);
    glitch.level(true, 40.0);
    glitch.text(b"\x01", spb);
    glitch.level(true, 40.0);
    glitch.text(b"ESP-ROM:esp32s3-20210327\r\n", spb);
    glitch.level(true, 400.0);
    assert_eq!(
        run(&glitch, 0, 4096),
        "ESP-ROM:esp32s3-20210327;",
        "after a glitch"
    );

    // the same on D7 (bit 1), a slightly fast sender (+2 %)
    let mut d7 = Line::new(1);
    d7.level(true, 100.0);
    d7.text(b"FW-ID: x 1\n", spb * 0.98);
    d7.level(true, 100.0);
    assert_eq!(run(&d7, 1, 4096), "FW-ID: x 1;", "D7, +2 %");

    // an I2C clock on the line (100 kHz: 20 samples low / 20 high) is garbage, then a pause,
    // then a real line still comes through
    let mut i2c = Line::new(0);
    i2c.level(true, 100.0);
    for _ in 0..300 {
        i2c.level(false, 20.0);
        i2c.level(true, 20.0);
    }
    i2c.text(b"\n", spb); // even a newline right after the garbage does not pass it on
    i2c.level(true, 1000.0);
    i2c.text(b"FW-ID: after i2c\n", spb);
    assert_eq!(run(&i2c, 0, 4096), "FW-ID: after i2c;", "garbage dropped");

    // too short / non-printable lines are not passed on
    let mut junk = Line::new(0);
    junk.level(true, 100.0);
    junk.text(b"ok\n", spb);
    junk.text(b"a\x01bcdefg\n", spb);
    assert_eq!(run(&junk, 0, 4096), "", "short and binary lines dropped");

    // a capture gap inside a line drops that line
    {
        let mut u = UartRx::new(4_000_000, 115200, 0);
        let mut got = Vec::new();
        let b = d6.pack();
        let cut = b.len() / 4;
        u.feed(&b[..cut], |l| got.push(l.to_string()));
        u.gap();
        u.feed(&b[cut + 50..], |l| got.push(l.to_string()));
        assert!(
            got.len() == 1 && got[0] == "FW-ID: chytra-budka v1.42.0 rev4",
            "{} lines",
            got.len()
        );
    }
    // a gap while the line is idle (every DMA block ends with one) loses nothing
    {
        let mut u = UartRx::new(4_000_000, 115200, 0);
        let mut got = Vec::new();
        let b = d6.pack();
        let idle_at = 50; // inside the leading 400 idle samples
        u.feed(&b[..idle_at], |l| got.push(l.to_string()));
        u.gap();
        u.feed(&b[idle_at..], |l| got.push(l.to_string()));
        assert_eq!(got.len(), 2, "idle gap");
    }
}
