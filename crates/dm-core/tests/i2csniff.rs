//! Passive I2C decoder fed with bus events as the edge ISR sees them — the Rust twin of
//! `tests/native/test_i2csniff.cpp`.
use dm_core::i2csniff::{LINE, Lines, Sniffer};

const OUT: usize = LINE + 8;

/// The decoder plus the lines it emitted (the C test's globals `s` and `lines`).
struct Dec {
    s: Sniffer,
    lines: Vec<String>,
}

impl Dec {
    fn new() -> Self {
        Self {
            s: Sniffer::new(),
            lines: vec![],
        }
    }

    fn byte(&mut self, v: u8, ack: bool) {
        for i in (0..8).rev() {
            self.s.bit((v >> i) & 1 != 0);
        }
        self.s.bit(!ack);
    }

    // The SCL rise that precedes a STOP / repeated START samples a stray bit; the decoder drops it.
    fn stop(&mut self) {
        self.s.bit(false);
        let mut out = [0u8; OUT];
        if let Some(l) = self.s.stop_line(&mut out) {
            self.lines.push(l.to_string());
        }
    }

    fn rstart(&mut self) {
        self.s.bit(true);
        self.start();
    }

    fn start(&mut self) {
        let mut out = [0u8; OUT];
        if let Some(l) = self.s.start_line(&mut out) {
            self.lines.push(l.to_string());
        }
    }
}

// Sampled bus: build SCL/SDA waveforms at q samples per quarter period, pack 4 per byte.
struct Wave {
    smp: Vec<u8>, // bit1 SDA, bit0 SCL
    q: usize,     // samples per quarter period (4 MS/s, 100 kHz: 10)
    scl: bool,
    sda: bool,
}

impl Wave {
    fn new() -> Self {
        Self {
            smp: vec![],
            q: 5,
            scl: true,
            sda: true,
        }
    }
    fn hold(&mut self, n: usize) {
        for _ in 0..n {
            self.smp.push(u8::from(self.sda) << 1 | u8::from(self.scl));
        }
    }
    fn start(&mut self) {
        self.sda = false;
        self.hold(self.q);
        self.scl = false;
        self.hold(self.q);
    }
    fn bit(&mut self, v: bool) {
        self.sda = v;
        self.hold(self.q);
        self.scl = true;
        self.hold(2 * self.q);
        self.scl = false;
        self.hold(self.q);
    }
    fn byte(&mut self, v: u8, ack: bool) {
        for i in (0..8).rev() {
            self.bit((v >> i) & 1 != 0);
        }
        self.bit(!ack);
    }
    fn stop(&mut self) {
        self.sda = false;
        self.hold(self.q);
        self.scl = true;
        self.hold(self.q);
        self.sda = true;
        self.hold(4 * self.q);
    }
    fn rstart(&mut self) {
        self.sda = true;
        self.hold(self.q);
        self.scl = true;
        self.hold(self.q);
        self.sda = false;
        self.hold(self.q);
        self.scl = false;
        self.hold(self.q);
    }
    fn pack(&self) -> Vec<u8> {
        self.smp
            .chunks(4)
            .map(|c| {
                let mut b = 0u8;
                for k in 0..4 {
                    b = b << 2 | c.get(k).copied().unwrap_or(3);
                }
                b
            })
            .collect()
    }
}

fn join(v: &[String]) -> String {
    v.iter().fold(String::new(), |acc, l| acc + l + ";")
}

#[test]
fn sampled() {
    let mut w = Wave::new();
    w.hold(40);
    for a in 0x40u8..0x43 {
        // a scan: probes back to back
        w.start();
        w.byte(a << 1, a == 0x41);
        w.stop();
    }
    w.start(); // register read with a repeated START
    w.byte(0x76 << 1, true);
    w.byte(0xD0, true);
    w.rstart();
    w.byte(0x76 << 1 | 1, true);
    w.byte(0x60, false);
    w.stop();
    w.hold(400);
    let bytes = w.pack();
    // fed in odd chunk sizes (DMA buffers end anywhere)
    for chunk in [1usize, 7, 64, 4096] {
        let mut z = Sniffer::new();
        let mut got: Vec<String> = vec![];
        for c in bytes.chunks(chunk) {
            z.feed(c, |l| got.push(l.to_string()));
        }
        assert_eq!(
            join(&got),
            "0x40 W NACK;0x41 W;0x42 W NACK;0x76 W D0 | R 60;",
            "chunk {chunk}"
        );
    }
    // a capture gap in the middle of the register read: that transaction is dropped, the rest kept
    let mut z = Sniffer::new();
    let mut got: Vec<String> = vec![];
    let cut = bytes.len() * 3 / 4; // inside the last transaction
    z.feed(&bytes[..cut], |l| got.push(l.to_string()));
    assert!(z.gap(), "a transaction was in flight");
    z.feed(&bytes[cut + 3..], |l| got.push(l.to_string()));
    assert_eq!(
        join(&got),
        "0x40 W NACK;0x41 W;0x42 W NACK;",
        "dropped, not garbage"
    );
}

// The lines the other way round (the target's SDA on the Mate's SCL input): the decoder sees no
// sense, the edge count says so; the right way round it says OK.
#[test]
fn lines() {
    let mut w = Wave::new();
    w.hold(40);
    for _ in 0..6 {
        w.start();
        w.byte(0x77 << 1, true);
        w.byte(0xF7, true);
        w.rstart();
        w.byte(0x77 << 1 | 1, true);
        for v in [0x55u8, 0xAA, 0x00, 0xFF, 0x48, 0x8F] {
            w.byte(v, v != 0x8F);
        }
        w.stop();
        w.hold(40);
    }
    let bytes = w.pack();
    let swap = |b: u8| ((b & 0x55) << 1) | ((b & 0xAA) >> 1);
    let crossed: Vec<u8> = bytes.iter().map(|&b| swap(b)).collect();
    let mut z = Sniffer::new();
    assert_eq!(z.lines(), Lines::Unknown, "no traffic yet");
    z.feed(&bytes, |_| {});
    assert_eq!(
        z.lines(),
        Lines::Ok,
        "right way round ({} / {} edges)",
        z.edges[0],
        z.edges[1]
    );
    assert!(
        z.edges[0] == 0 && z.edges[1] == 0,
        "decided: counts start over"
    );
    z = Sniffer::new();
    z.feed(&crossed, |_| {});
    assert_eq!(
        z.lines(),
        Lines::Swapped,
        "crossed ({} / {} edges)",
        z.edges[0],
        z.edges[1]
    );
    // lines held low for minutes (a board driving its pins) with a capture gap after every block:
    // the gaps are no edges, and the crossed traffic that follows is still recognized
    z = Sniffer::new();
    let low = vec![0u8; 4096];
    for _ in 0..20000 {
        z.gap();
        z.feed(&low, |_| {});
    }
    assert!(
        z.edges[0] + z.edges[1] < 300,
        "gaps counted as edges: {} / {}",
        z.edges[0],
        z.edges[1]
    );
    // even with an ambiguous history (noise on both lines), new crossed traffic wins
    z.edges = [40000, 40000];
    let mut found = false;
    for _ in 0..8 {
        if found {
            break;
        }
        found = z.lines() == Lines::Swapped;
        z.gap();
        z.feed(&crossed, |_| {});
    }
    assert!(found, "swapped found after a noisy history");

    // a board booting: its ROM text as a UART on pin 1 (pin 2 idle high) — thousands of edges on
    // one line only are no clock; the crossed bus that follows still decides
    let mut smp = vec![];
    for ch in 0..400 {
        for bit in 0..10 {
            for _ in 0..35 {
                smp.push(2 | u8::from((ch * 7 + bit) % 3 != 0));
            }
        }
    }
    let uart: Vec<u8> = smp
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| c[0] << 6 | c[1] << 4 | c[2] << 2 | c[3])
        .collect();
    z = Sniffer::new();
    z.feed(&uart, |_| {});
    assert!(
        z.lines() == Lines::Unknown && z.edges[0] == 0,
        "a UART on one pin is no clock ({} edges counted)",
        z.edges[0]
    );
    z.feed(&crossed, |_| {});
    assert_eq!(z.lines(), Lines::Swapped, "then the crossed bus decides");

    // a single short transaction is not enough to tell
    z = Sniffer::new();
    z.feed(&crossed[..40], |_| {});
    assert_eq!(z.lines(), Lines::Unknown, "too few edges");
}

#[test]
fn events() {
    let mut d = Dec::new();

    // SHT4x: write FD, STOP; later a read of 6 bytes (the master NACKs the last one)
    d.start();
    d.byte(0x44 << 1, true);
    d.byte(0xFD, true);
    d.stop();
    d.start();
    d.byte(0x44 << 1 | 1, true);
    let r = [0x66u8, 0x66, 0x93, 0x80, 0x00, 0xA2];
    for (i, v) in r.iter().enumerate() {
        d.byte(*v, i < 5);
    }
    d.stop();
    assert_eq!(d.lines, ["0x44 W FD", "0x44 R 66 66 93 80 00 A2"]);

    // register read: write reg, repeated START, read
    d.lines.clear();
    d.start();
    d.byte(0x76 << 1, true);
    d.byte(0xD0, true);
    d.rstart();
    d.byte(0x76 << 1 | 1, true);
    d.byte(0x60, false);
    d.stop();
    assert_eq!(d.lines, ["0x76 W D0 | R 60"]);

    // a probe of an empty address; a refused data byte
    d.lines.clear();
    d.start();
    d.byte(0x38 << 1, false);
    d.s.bit(true); // the bus may keep clocking after a NACK: ignored
    d.stop();
    d.start();
    d.byte(0x50 << 1, true);
    d.byte(0xF4, false);
    d.stop();
    assert_eq!(d.lines, ["0x38 W NACK", "0x50 W F4!"]);

    // a STOP with nothing before it (noise, a half-seen transaction) emits nothing
    d.lines.clear();
    d.stop();
    assert!(d.lines.is_empty(), "lone STOP");

    // a long transfer is cut with " ..."
    d.start();
    d.byte(0x3C << 1, true);
    for i in 0..80u8 {
        d.byte(i, true);
    }
    d.stop();
    assert!(
        d.lines.len() == 1
            && d.lines[0].len() < OUT
            && d.lines[0].ends_with(" ...")
            && d.lines[0].starts_with("0x3C W 00 01"),
        "'{:?}'",
        d.lines
    );

    // Edge-tolerant (interrupt sampling): a START not seen, a STOP merged into the next START.
    let mut d = Dec::new();
    d.s.edge_tolerant = true;
    d.byte(0x68 << 1, false); // no START seen: the clocks begin the transaction
    d.s.bit(false);
    d.start(); // STOP + START seen as one START
    d.byte(0x69 << 1, false);
    d.stop();
    d.byte(0x76 << 1, true); // register read with a repeated START: two lines
    d.byte(0xD0, true);
    d.rstart();
    d.byte(0x76 << 1 | 1, true);
    d.byte(0x60, false);
    d.stop();
    assert_eq!(
        d.lines,
        ["0x68 W NACK", "0x69 W NACK", "0x76 W D0", "0x76 R 60"]
    );
}
