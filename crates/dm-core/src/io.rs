//! The IO port mode's signal decoding — port of `dm_io.c`: DHT11 / DHT22 frames and the Grove
//! ultrasonic ranger's echo from captured pulses (level + duration, as an RMT receiver delivers
//! them), and the frequency from counted edges.

/// One captured pulse (`dm_pulse_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pulse {
    /// Line level, 0 / 1.
    pub level: u8,
    /// Duration in µs.
    pub us: u32,
}

/// A decoded DHT reading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DhtReading {
    /// Temperature, °C.
    pub t_c: f64,
    /// Relative humidity, %.
    pub rh: f64,
    /// `true` for a DHT11, `false` for a DHT22 / AM2302.
    pub dht11: bool,
}

fn within(v: u32, lo: u32, hi: u32) -> bool {
    (lo..=hi).contains(&v)
}

/// Port of `dm_dht_decode()`: a DHT answer after the host's start pulse: ~80 µs low + ~80 µs
/// high, then 40 bits of ~50 µs low + 26-28 µs (0) or ~70 µs (1) high. Checksum checked;
/// DHT11 vs DHT22 from the format (a DHT22's first byte is the RH × 10 high byte, ≤ 3).
/// `None` where the C returns `false`.
#[must_use]
pub fn dht_decode(p: &[Pulse]) -> Option<DhtReading> {
    let n = p.len();
    // The response: low ~80 µs, high ~80 µs. Like the C loop, running off the end leaves
    // `i == n - 1` (or 0 for n < 2) before the `+= 2`.
    let mut i = 0;
    while i + 1 < n {
        if p[i].level == 0
            && within(p[i].us, 50, 110)
            && p[i + 1].level == 1
            && within(p[i + 1].us, 50, 110)
        {
            break;
        }
        i += 1;
    }
    i += 2;
    if i + 80 > n {
        return None;
    }
    let mut b = [0u8; 5];
    for bit in 0..40 {
        let (lo, hi) = (p[i], p[i + 1]);
        if lo.level != 0 || !within(lo.us, 25, 90) || hi.level != 1 || !within(hi.us, 10, 95) {
            return None;
        }
        b[bit / 8] = (b[bit / 8] << 1) | u8::from(hi.us > 48);
        i += 2;
    }
    if b[0]
        .wrapping_add(b[1])
        .wrapping_add(b[2])
        .wrapping_add(b[3])
        != b[4]
    {
        return None;
    }
    let (dht11, rh, mut t_c);
    if b[0] > 3 {
        // DHT11: integral and decimal bytes
        dht11 = true;
        rh = f64::from(b[0]) + f64::from(b[1]) / 10.0;
        t_c = f64::from(b[2] & 0x7F) + f64::from(b[3] & 0x0F) / 10.0;
        if b[3] & 0x80 != 0 {
            t_c = -t_c;
        }
    } else {
        // DHT22 / AM2302: tenths, sign bit
        dht11 = false;
        rh = f64::from(u16::from(b[0]) << 8 | u16::from(b[1])) / 10.0;
        t_c = f64::from(u16::from(b[2] & 0x7F) << 8 | u16::from(b[3])) / 10.0;
        if b[2] & 0x80 != 0 {
            t_c = -t_c;
        }
    }
    (rh <= 100.0).then_some(DhtReading { t_c, rh, dht11 })
}

/// Port of `dm_ultrasonic_cm()`: Grove ultrasonic ranger — the echo is the first high pulse
/// after the module took the line low (≥ 100 µs, ≤ 30 ms); distance = µs / 58 (cm).
#[must_use]
pub fn ultrasonic_cm(p: &[Pulse]) -> Option<f64> {
    p.windows(2)
        .find(|w| w[1].level == 1 && w[0].level == 0 && within(w[1].us, 100, 30000))
        .map(|w| f64::from(w[1].us) / 58.0)
}

/// Rising edges counted between two reads of a hardware counter that returns to 0 at `limit`
/// (PCNT's high limit): one wrap at most, so the counter has to be read more often than it can
/// count up to `limit` (found on HW: one read per 100 ms lost the wraps of 100 kHz, 30000 counts
/// every 300 ms of it — it showed 13.9 kHz).
#[must_use]
pub fn count_delta(prev: i16, now: i16, limit: i32) -> u32 {
    let (a, b) = (i32::from(now), i32::from(prev));
    (if a >= b { a - b } else { a + limit - b }) as u32
}

/// Port of `dm_io_freq()`: rising edges counted over `window_us` → Hz (0 for an empty window).
#[must_use]
pub fn io_freq(rising: u32, window_us: u32) -> f64 {
    if window_us == 0 {
        0.0
    } else {
        f64::from(rising) * 1e6 / f64::from(window_us)
    }
}
