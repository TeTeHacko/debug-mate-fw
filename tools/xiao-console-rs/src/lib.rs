#![no_std]

pub mod panel;

/// Read-ahead while sending the interactive echo. Stop at the line terminator so
/// commands that take over the UART can still read their own input.
pub struct ConsoleRx {
    bytes: [u8; 128],
    head: usize,
    tail: usize,
    line_ready: bool,
}

impl ConsoleRx {
    pub const fn new() -> Self {
        Self {
            bytes: [0; 128],
            head: 0,
            tail: 0,
            line_ready: false,
        }
    }

    pub fn poll(&mut self, receive: impl FnOnce() -> Option<u8>) {
        if self.line_ready || self.head.wrapping_sub(self.tail) == self.bytes.len() {
            return;
        }
        if let Some(byte) = receive() {
            self.bytes[self.head % self.bytes.len()] = byte;
            self.head = self.head.wrapping_add(1);
            self.line_ready = matches!(byte, b'\r' | b'\n');
        }
    }

    pub fn pop(&mut self) -> Option<u8> {
        if self.tail == self.head {
            return None;
        }
        let byte = self.bytes[self.tail % self.bytes.len()];
        self.tail = self.tail.wrapping_add(1);
        if self.tail == self.head {
            self.line_ready = false;
        }
        Some(byte)
    }
}

impl Default for ConsoleRx {
    fn default() -> Self {
        Self::new()
    }
}

/// `s` starts with the word `w` → the rest (spaces skipped), else `None` (C `word()`).
pub fn word<'a>(s: &'a [u8], w: &str) -> Option<&'a [u8]> {
    let rest = s.strip_prefix(w.as_bytes())?;
    if rest.first().is_some_and(|&c| c != b' ') {
        return None;
    }
    let n = rest.iter().take_while(|&&c| c == b' ').count();
    Some(&rest[n..])
}

/// A decimal number at the start of `s` (spaces after it skipped), C `parse_u32`.
pub fn parse_u32(s: &mut &[u8]) -> Option<u32> {
    let digits = s.iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let mut v = 0u32;
    for &c in &s[..digits] {
        v = v.wrapping_mul(10).wrapping_add(u32::from(c - b'0'));
    }
    let rest = &s[digits..];
    let n = rest.iter().take_while(|&&c| c == b' ').count();
    *s = &rest[n..];
    Some(v)
}

#[derive(Debug, PartialEq, Eq)]
pub enum PwmPin {
    D6,
    D7,
    Both,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Pwm {
    pub hz: u32,
    pub duty: u32,
    pub pin: PwmPin,
    pub secs: u32,
}

impl Pwm {
    pub fn parse(mut args: &[u8]) -> Option<Self> {
        let hz = parse_u32(&mut args)?;
        let mut pin = PwmPin::D6;
        let mut duty = None;
        let mut secs = None;
        while !args.is_empty() {
            if let Some((selected, rest)) = [
                ("d6", PwmPin::D6),
                ("d7", PwmPin::D7),
                ("both", PwmPin::Both),
            ]
            .into_iter()
            .find_map(|(name, pin)| word(args, name).map(|rest| (pin, rest)))
            {
                pin = selected;
                args = rest;
            } else {
                let value = parse_u32(&mut args)?;
                if duty.is_none() {
                    duty = Some(value);
                } else if secs.is_none() {
                    secs = Some(value);
                } else {
                    return None;
                }
            }
        }
        let (duty, secs) = (duty.unwrap_or(50), secs.unwrap_or(5));
        if (1..=1_000_000).contains(&hz) && (1..=99).contains(&duty) && (1..=3600).contains(&secs) {
            Some(Self {
                hz,
                duty,
                pin,
                secs,
            })
        } else {
            None
        }
    }

    /// TIMER2 compares in 16 MHz ticks and D7's starting level.
    pub fn timer(&self) -> ([u32; 4], bool) {
        let period = (16_000_000 + self.hz / 2) / self.hz;
        let high = ((period * self.duty + 50) / 100).clamp(1, period - 1);
        let phase = period / 4;
        let fall = (phase + high) % period;
        (
            [period, high, phase, if fall == 0 { period } else { fall }],
            phase + high >= period,
        )
    }
}

pub fn i2c_args(mut args: &[u8]) -> Option<(u32, bool)> {
    let (mut khz, mut long) = (100, false);
    while !args.is_empty() {
        if let Some(rest) = word(args, "long") {
            long = true;
            args = rest;
        } else {
            khz = parse_u32(&mut args)?;
            if khz != 100 && khz != 400 {
                return None;
            }
        }
    }
    Some((khz, long))
}

fn crc8(bytes: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &byte in bytes {
        crc ^= byte;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 0x80 == 0 { 0 } else { 7 };
        }
    }
    crc
}

pub fn rx_line(line: &[u8], n: u32) -> Option<u32> {
    let (body, checksum) = line.split_at_checked(line.len().checked_sub(3)?)?;
    let checksum = checksum.strip_prefix(b" ")?;
    let hex = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    if (hex(checksum[0])? << 4 | hex(checksum[1])?) != crc8(body) {
        return None;
    }
    let body = body
        .strip_prefix(b"rx ")?
        .strip_suffix(b"0123456789abcdefghijklmnopqrstuvwxyz")?;
    let slash = body.iter().position(|&b| b == b'/')?;
    let (mut index, count) = body.split_at(slash);
    if !index.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let i = parse_u32(&mut index)?;
    let mut count = count[1..].strip_suffix(b" ")?;
    if parse_u32(&mut count)? == n && count.is_empty() {
        Some(i)
    } else {
        None
    }
}

pub const RX_ENTRIES: usize = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RxEntry {
    pub read_us: u32,
    pub arrive_us: u32,
    pub byte: u8,
    pub error: u8,
    pub pad: [u8; 2],
}

#[repr(C)]
pub struct RxStat {
    pub magic: u32,
    pub version: u32,
    pub total: u32,
    pub errors: [u32; 4],
    pub mhz: u32,
    pub ring: [RxEntry; RX_ENTRIES],
}

impl RxStat {
    pub const EMPTY: Self = Self {
        magic: 0x5258_5354,
        version: 1,
        total: 0,
        errors: [0; 4],
        mhz: 1,
        ring: [RxEntry {
            read_us: 0,
            arrive_us: 0,
            byte: 0,
            error: 0,
            pad: [0; 2],
        }; RX_ENTRIES],
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{offset_of, size_of};

    #[test]
    fn echo_read_ahead_stops_before_command_input() {
        let mut rx = ConsoleRx::new();
        let mut input = b"echo abc\x08d\rNEXT".iter().copied();
        for _ in 0..15 {
            rx.poll(|| input.next());
        }
        for &byte in b"echo abc\x08d\r" {
            assert_eq!(rx.pop(), Some(byte));
        }
        assert_eq!(rx.pop(), None);
        assert_eq!(input.next(), Some(b'N'));
        rx.poll(|| input.next());
        assert_eq!(rx.pop(), Some(b'E'));
    }

    #[test]
    fn echo_read_ahead_leaves_a_byte_pending_when_full() {
        let mut rx = ConsoleRx::new();
        let mut input = (32..127).cycle();
        for _ in 0..128 {
            rx.poll(|| input.next());
        }
        rx.poll(|| panic!("read past queue capacity"));
        assert_eq!(rx.pop(), Some(32));
        rx.poll(|| input.next());
        for byte in (32..127).cycle().skip(1).take(128) {
            assert_eq!(rx.pop(), Some(byte));
        }
        assert_eq!(rx.pop(), None);
    }

    #[test]
    fn rxstat_matches_the_swd_reader() {
        assert_eq!(size_of::<RxStat>(), (8 + 3 * 64) * 4);
        assert_eq!(offset_of!(RxStat, errors), 12);
        assert_eq!(offset_of!(RxStat, mhz), 28);
        assert_eq!(offset_of!(RxStat, ring), 32);
        assert_eq!(size_of::<RxEntry>(), 12);
        assert_eq!(offset_of!(RxEntry, arrive_us), 4);
        assert_eq!(offset_of!(RxEntry, byte), 8);
        assert_eq!(offset_of!(RxEntry, error), 9);
        assert_eq!(RxStat::EMPTY.magic, 0x5258_5354);
    }

    #[test]
    fn pwm_arguments_and_compare_values() {
        assert_eq!(
            Pwm::parse(b"123").unwrap().timer(),
            ([130081, 65041, 32520, 97561], false)
        );
        assert_eq!(
            Pwm::parse(b"1000000 both 99 1").unwrap().timer(),
            ([16, 15, 4, 3], true)
        );
        assert_eq!(
            Pwm::parse(b"1000 75 d7").unwrap().timer(),
            ([16000, 12000, 4000, 16000], true)
        );
        assert_eq!(
            Pwm::parse(b"1000000 1").unwrap().timer(),
            ([16, 1, 4, 5], false)
        );
        for args in [
            b"0".as_slice(),
            b"1 0",
            b"1 1 0",
            b"1 1 3601",
            b"1000001",
            b"1 2 3 4",
        ] {
            assert_eq!(Pwm::parse(args), None);
        }
    }

    #[test]
    fn i2c_options() {
        assert_eq!(i2c_args(b""), Some((100, false)));
        assert_eq!(i2c_args(b"long 400"), Some((400, true)));
        assert_eq!(i2c_args(b"400 100"), Some((100, false)));
        assert_eq!(i2c_args(b"401 long"), None);
    }

    #[test]
    fn rxtest_crc_and_line() {
        assert_eq!(crc8(b"123456789"), 0xf4);
        let mut line = *b"rx 2/12 0123456789abcdefghijklmnopqrstuvwxyz 00";
        let length = line.len();
        let crc = crc8(&line[..length - 3]);
        let hex = b"0123456789abcdef";
        line[length - 2] = hex[usize::from(crc >> 4)];
        line[length - 1] = hex[usize::from(crc & 15)];
        assert_eq!(rx_line(&line, 12), Some(2));
        assert_eq!(rx_line(&line, 13), None);
        line[8] ^= 1;
        assert_eq!(rx_line(&line, 12), None);
    }
}
