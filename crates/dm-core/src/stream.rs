//! Framing of the raw sample stream sent to the PC over the second vendor bulk IN endpoint —
//! port of `dm_stream.c`. Byte-exact: `tools/dmctl.py stream` parses these frames.
//!
//! Every frame is exactly [`FRAME_SIZE`] bytes, so the host can read any multiple of it and never
//! resynchronize. Little endian:
//!
//! * header (20 B, Python `"<HBBBxxxIQ"`): `u16` magic `0x4D44` ("DM"), `u8` version, `u8` count
//!   (samples in this frame), `u8` session (changes each time streaming is enabled), 3 B
//!   reserved, `u32` seq (frame number within the session, from 0; a gap = frames lost on the
//!   device), `u64` `t0_us` (device time of the first sample, `esp_timer` µs since boot)
//! * `count` × sample (12 B, `"<HBBff"`): `u16` `dt_us` (from the previous sample; 0 for the
//!   first), `u8` range, `u8` flags (`F_*`), `f32` `current_A`, `f32` `voltage_V`
//! * zero padding up to [`FRAME_SIZE`].
//!
//! A sample more than 65535 µs after the previous one (I²C trouble) starts a new frame.

/// Frame magic (`DM_STREAM_MAGIC`), "DM" little endian on the wire.
pub const MAGIC: u16 = 0x4D44;
/// Frame format version (`DM_STREAM_VERSION`).
pub const VERSION: u8 = 1;
/// Size of every frame in bytes (`DM_STREAM_FRAME_SIZE`).
pub const FRAME_SIZE: usize = 512;
/// Size of the frame header (`DM_STREAM_HDR_SIZE`).
pub const HDR_SIZE: usize = 20;
/// Size of one sample record (`DM_STREAM_SAMPLE_SIZE`).
pub const SAMPLE_SIZE: usize = 12;
/// Samples per full frame (`DM_STREAM_MAX_SAMPLES`): 41.
pub const MAX_SAMPLES: usize = (FRAME_SIZE - HDR_SIZE) / SAMPLE_SIZE;

/// Sample flag: current replaced after a range switch (`DM_STREAM_F_BLANKED`).
pub const F_BLANKED: u8 = 1 << 0;
/// Sample flag: voltage was measured with this sample, otherwise held (`DM_STREAM_F_VBUS`).
pub const F_VBUS: u8 = 1 << 1;

/// One measurement sample (`dm_stream_sample_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    /// Device time (µs).
    pub t_us: u64,
    /// Current (A).
    pub current_a: f32,
    /// Voltage (V).
    pub voltage_v: f32,
    /// Measurement range (`dm_range_t`).
    pub range: u8,
    /// `F_*` flags.
    pub flags: u8,
}

/// Decoded frame header (`dm_stream_header_t`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Header {
    /// Format version.
    pub version: u8,
    /// Samples in the frame.
    pub count: u8,
    /// Streaming session.
    pub session: u8,
    /// Frame number within the session.
    pub seq: u32,
    /// Device time of the first sample (µs).
    pub t0_us: u64,
}

/// Collects samples into frames (`dm_stream_packer_t`).
#[derive(Clone, Debug)]
pub struct Packer {
    frame: [u8; FRAME_SIZE],
    count: u8,
    session: u8,
    seq: u32,
    last_t: u64,
}

impl Packer {
    /// Port of `dm_stream_begin()`: a new session, seq from 0, nothing pending.
    #[must_use]
    pub const fn new(session: u8) -> Self {
        Self {
            frame: [0; FRAME_SIZE],
            count: 0,
            session,
            seq: 0,
            last_t: 0,
        }
    }

    /// Sequence number the next emitted frame gets.
    #[must_use]
    pub fn seq(&self) -> u32 {
        self.seq
    }

    fn emit(&mut self, out: &mut [u8; FRAME_SIZE]) {
        let f = &mut self.frame;
        f[0..2].copy_from_slice(&MAGIC.to_le_bytes());
        f[2] = VERSION;
        f[3] = self.count;
        f[4] = self.session;
        f[5..8].fill(0);
        f[8..12].copy_from_slice(&self.seq.to_le_bytes());
        self.seq = self.seq.wrapping_add(1);
        // t0 was stored at bytes 12..20 when the first sample was added
        let used = HDR_SIZE + usize::from(self.count) * SAMPLE_SIZE;
        f[used..].fill(0);
        out.copy_from_slice(f);
        self.count = 0;
    }

    fn append(&mut self, s: &Sample) {
        let dt = if self.count == 0 {
            self.frame[12..20].copy_from_slice(&s.t_us.to_le_bytes());
            0
        } else {
            s.t_us.wrapping_sub(self.last_t) as u16
        };
        let o = HDR_SIZE + usize::from(self.count) * SAMPLE_SIZE;
        let q = &mut self.frame[o..o + SAMPLE_SIZE];
        q[0..2].copy_from_slice(&dt.to_le_bytes());
        q[2] = s.range;
        q[3] = s.flags;
        q[4..8].copy_from_slice(&s.current_a.to_bits().to_le_bytes());
        q[8..12].copy_from_slice(&s.voltage_v.to_bits().to_le_bytes());
        self.count += 1;
        self.last_t = s.t_us;
    }

    /// Port of `dm_stream_add()`: adds one sample. Returns `true` when a finished frame was
    /// copied to `out` (at most one per call): either the frame just became full, or this sample
    /// could not join the pending frame (dt overflow) and the pending frame was emitted while
    /// this sample starts the next one.
    pub fn add(&mut self, s: &Sample, out: &mut [u8; FRAME_SIZE]) -> bool {
        let mut emitted = false;
        if self.count > 0 && (s.t_us < self.last_t || s.t_us - self.last_t > 0xFFFF) {
            self.emit(out);
            emitted = true;
        }
        self.append(s);
        if !emitted && usize::from(self.count) == MAX_SAMPLES {
            self.emit(out);
            emitted = true;
        }
        // Overflow emit + full in one call cannot happen: the new frame holds one sample.
        emitted
    }

    /// Port of `dm_stream_flush()`: emits the pending (partial) frame, if any.
    pub fn flush(&mut self, out: &mut [u8; FRAME_SIZE]) -> bool {
        if self.count == 0 {
            return false;
        }
        self.emit(out);
        true
    }
}

/// Port of `dm_stream_unpack()` (reference decoder for tests; `tools/dmctl.py stream` does the
/// same): parses a frame. Absolute sample times are reconstructed from `t0` and dt; the first
/// `header.count` entries of `samples` are filled. `None` on a bad magic / version / count.
#[must_use]
pub fn unpack(frame: &[u8; FRAME_SIZE], samples: &mut [Sample; MAX_SAMPLES]) -> Option<Header> {
    let le16 = |o: usize| u16::from_le_bytes([frame[o], frame[o + 1]]);
    let le32 = |o: usize| u32::from_le_bytes([frame[o], frame[o + 1], frame[o + 2], frame[o + 3]]);
    if le16(0) != MAGIC || frame[2] != VERSION || usize::from(frame[3]) > MAX_SAMPLES {
        return None;
    }
    let h = Header {
        version: frame[2],
        count: frame[3],
        session: frame[4],
        seq: le32(8),
        t0_us: u64::from(le32(12)) | u64::from(le32(16)) << 32,
    };
    let mut t = h.t0_us;
    for (i, s) in samples.iter_mut().take(usize::from(h.count)).enumerate() {
        let o = HDR_SIZE + i * SAMPLE_SIZE;
        t = t.wrapping_add(u64::from(le16(o)));
        *s = Sample {
            t_us: t,
            current_a: f32::from_bits(le32(o + 4)),
            voltage_v: f32::from_bits(le32(o + 8)),
            range: frame[o + 2],
            flags: frame[o + 3],
        };
    }
    Some(h)
}
