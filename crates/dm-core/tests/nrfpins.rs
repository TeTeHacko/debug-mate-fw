//! XIAO nRF52840 pin state from registers read over SWD — the Rust twin of
//! `tests/native/test_nrfpins.cpp`.
use dm_core::nrfpins::{self, ADDR, COUNT, PINS, Pin};

struct Regs([u32; COUNT]);

impl Regs {
    fn put(&mut self, addr: u32, v: u32) {
        let i = ADDR
            .iter()
            .position(|&a| a == addr)
            .unwrap_or_else(|| panic!("no register {addr:08x} in the list"));
        self.0[i] = v;
    }
}

fn line(p: &[Pin; PINS], d: usize) -> String {
    let mut buf = [0u8; 1024];
    let n = nrfpins::text(p, &mut buf);
    let all = std::str::from_utf8(&buf[..n]).unwrap();
    all.lines().nth(d).unwrap().to_string()
}

#[test]
fn list() {
    let mut ok = true;
    for (i, &a) in ADDR.iter().enumerate() {
        ok &= a != 0 && a.trailing_zeros() >= 2;
        ok &= !ADDR[..i].contains(&a);
    }
    assert!(COUNT == 84 && ok, "register list: {COUNT}, aligned, unique");
}

/// A `MeshCore`-like XIAO: UARTE0 on D6/D7, TWIM0 on D4/D5, SPIM2 on D8-D10 (`LoRa`), D0 a GPIO
/// output, D1 a GPIOTE interrupt input with pull-down, D2 an analog input, D3 PWM.
fn setup_meshcore() -> Regs {
    let mut r = Regs([0; COUNT]);
    let (p0, p1, off) = (0x5000_0000u32, 0x5000_0300u32, 0xFFFF_FFFFu32);
    r.put(0x4000_2500, 8); // UARTE0
    r.put(0x4000_2508, off);
    r.put(0x4000_250C, 32 + 11); // TXD P1.11
    r.put(0x4000_2510, off);
    r.put(0x4000_2514, 32 + 12); // RXD P1.12
    r.put(0x4000_3500, 6); // TWIM0
    r.put(0x4000_3508, 5); // SCL P0.05
    r.put(0x4000_350C, 4); // SDA P0.04
    r.put(0x4002_3500, 7); // SPIM2
    r.put(0x4002_3508, 32 + 13); // SCK
    r.put(0x4002_350C, 32 + 15); // MOSI
    r.put(0x4002_3510, 32 + 14); // MISO
    r.put(0x4001_C500, 1); // PWM0
    r.put(0x4001_C560, 0x8000_001D); // OUT0 disconnected (CONNECT bit): must not match
    r.put(0x4001_C564, 29); // OUT1 P0.29 = D3
    r.put(0x4000_7500, 1); // SAADC
    r.put(0x4000_7510, 5); // CH0 PSELP = AIN4 = P0.28 = D2
    r.put(0x4000_6510, 1 | (3u32 << 8)); // GPIOTE CONFIG0: event on P0.03 = D1
    // GPIO: D0 output high (input connected), D1 pull-down low, D2 analog (input disconnected),
    // D4/D5 pull-ups, high.
    r.put(p0 + 0x514, 1 << 2);
    r.put(p0 + 0x504, 1 << 2);
    r.put(p0 + 0x510, (1 << 2) | (1 << 4) | (1 << 5));
    r.put(p0 + 0x700 + 4 * 2, 1);
    r.put(p0 + 0x700 + 4 * 3, 1 << 2);
    r.put(p0 + 0x700 + 4 * 28, 2);
    r.put(p0 + 0x700 + 4 * 29, 2);
    r.put(p0 + 0x700 + 4 * 4, (3 << 2) | (6 << 8));
    r.put(p0 + 0x700 + 4 * 5, (3 << 2) | (6 << 8));
    r.put(p1 + 0x510, 1 << 12); // RX idles high
    r.put(p1 + 0x700 + 4 * 11, 2);
    r
}

#[test]
fn meshcore() {
    let r = setup_meshcore();
    let p = nrfpins::decode(&r.0);
    let want = [
        "D0 P0.02 GPIO out out - 1",
        "D1 P0.03 GPIOTE in in down 0",
        "D2 P0.28 SAADC AIN4 in - -",
        "D3 P0.29 PWM0 out1 out - -",
        "D4 P0.04 TWIM0 SDA in up 1",
        "D5 P0.05 TWIM0 SCL out up 1",
        "D6 P1.11 UARTE0 TX out - -",
        "D7 P1.12 UARTE0 RX in - 1",
        "D8 P1.13 SPIM2 SCK out - 0",
        "D9 P1.14 SPIM2 MISO in - 0",
        "D10 P1.15 SPIM2 MOSI out - 0",
    ];
    for (d, w) in want.iter().enumerate() {
        assert_eq!(line(&p, d), *w, "D{d}");
        assert_eq!(p[d].to_string(), *w, "Display D{d}");
    }
}

#[test]
fn disabled_peripherals() {
    // Peripherals off: the pins fall back to their GPIO configuration.
    let mut r = setup_meshcore();
    r.put(0x4001_C500, 0); // PWM0 off -> D3 reset state: input disconnected
    r.put(0x4000_3500, 0); // TWIM0 off -> D4 / D5 plain inputs with pull-ups
    r.put(0x4000_7500, 0); // SAADC off
    let p = nrfpins::decode(&r.0);
    assert_eq!(line(&p, 3), "D3 P0.29 GPIO off in - -");
    assert_eq!(line(&p, 4), "D4 P0.04 GPIO in in up 1");
    assert_eq!(line(&p, 2), "D2 P0.28 GPIO off in - -");

    // The same instance as SPIM: PSEL0 means SCK.
    r.put(0x4000_3500, 7);
    let p = nrfpins::decode(&r.0);
    assert_eq!(line(&p, 5), "D5 P0.05 SPIM0 SCK out up 1");
    // Legacy UART (ENABLE 4).
    r.put(0x4000_2500, 4);
    let p = nrfpins::decode(&r.0);
    assert!(p[6].func == "UART" && p[6].func_inst == Some(b'0') && p[6].role == "TX");
    assert_eq!(line(&p, 6), "D6 P1.11 UART0 TX out - -");
}

#[test]
fn text_truncation() {
    let r = setup_meshcore();
    let p = nrfpins::decode(&r.0);
    let mut small = [0xAAu8; 20];
    let n = nrfpins::text(&p, &mut small);
    assert!(n < small.len() && small[n] == 0, "truncated safely: {n}");
    assert_eq!(n, 19);
    assert_eq!(&small[..n], &b"D0 P0.02 GPIO out o\0"[..n]);
    assert_eq!(nrfpins::text(&p, &mut []), 0);
}
