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

// ── the host side ─────────────────────────────────────────────────────────────────────────────

/// What a [`Decoder`] has seen so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Frames of the session decoded.
    pub frames: u64,
    /// Samples in them.
    pub samples: u64,
    /// Frames lost on the device: the gaps in `seq`.
    pub lost: u64,
    /// Runs of bytes that were no frame (a damaged header: the decoder resynced).
    pub bad: u64,
    /// Frames of another session (what was in flight when streaming was restarted).
    pub stale: u64,
}

/// A frame header at the start of `b` (4 bytes decide): the magic, the version and a sample count
/// that fits. What the decoder looks for when it resyncs.
#[must_use]
pub fn header_ok(b: &[u8]) -> bool {
    b.len() >= 4
        && u16::from_le_bytes([b[0], b[1]]) == MAGIC
        && b[2] == VERSION
        && usize::from(b[3]) <= MAX_SAMPLES
}

/// Frames out of any chunking of the bulk IN data, as `dmctl stream` and the Android app read them.
///
/// * a frame is [`FRAME_SIZE`] bytes; a read may end anywhere, the rest waits ([`Decoder::carry`]);
/// * a header that is not valid ([`header_ok`]) starts a resync: bytes are skipped one by one until
///   a valid header; that run is one `bad` however many bytes it spans or how the reads cut it;
/// * a frame of another session than the one begun is `stale` and dropped;
/// * `lost` counts the frames missing before a frame (a `seq` ahead of the expected one, 32 bit
///   wrapping); a `seq` behind (the device restarted its counter) only resets the expectation;
/// * the sample times are `t0` plus the running sum of the frame's `dt`.
///
/// The outcome never depends on the chunking and no input panics: the vectors of the C reference
/// (`tests/vectors/proto`) and property tests check both.
#[derive(Clone, Debug)]
pub struct Decoder {
    session: u8,
    resync: bool,
    expect: Option<u32>,
    carry: [u8; FRAME_SIZE],
    fill: usize,
    stats: Stats,
}

impl Decoder {
    /// A decoder for the frames of `session` (what `STREAM` start answered).
    #[must_use]
    pub const fn new(session: u8) -> Self {
        Self {
            session,
            resync: false,
            expect: None,
            carry: [0; FRAME_SIZE],
            fill: 0,
            stats: Stats {
                frames: 0,
                samples: 0,
                lost: 0,
                bad: 0,
                stale: 0,
            },
        }
    }

    /// Starts over for a new streaming session: forgets the carry, the expected `seq` and the counters.
    pub fn begin(&mut self, session: u8) {
        *self = Self::new(session);
    }

    /// The session being decoded.
    #[must_use]
    pub fn session(&self) -> u8 {
        self.session
    }

    /// The counters.
    #[must_use]
    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// Bytes of an unfinished frame (or of an undecided header) waiting for the next read.
    #[must_use]
    pub fn carry(&self) -> usize {
        self.fill
    }

    /// Feeds the bytes of one read; `sink` gets every sample of every frame the data completes, in
    /// order.
    pub fn push(&mut self, mut data: &[u8], mut sink: impl FnMut(&Sample)) {
        while !data.is_empty() {
            if self.fill == 0 {
                let used = self.process(data, &mut sink);
                data = &data[used..];
                // what is left cannot be decided yet: it is shorter than a frame
                self.carry[..data.len()].copy_from_slice(data);
                self.fill = data.len();
                return;
            }
            let take = (FRAME_SIZE - self.fill).min(data.len());
            self.carry[self.fill..self.fill + take].copy_from_slice(&data[..take]);
            self.fill += take;
            data = &data[take..];
            let window = self.carry;
            let used = self.process(&window[..self.fill], &mut sink);
            self.carry.copy_within(used..self.fill, 0);
            self.fill -= used;
        }
    }

    /// Decodes as much of `win` as can be decided; returns the bytes consumed. What remains is
    /// shorter than a frame.
    fn process(&mut self, win: &[u8], sink: &mut impl FnMut(&Sample)) -> usize {
        let mut pos = 0;
        while win.len() - pos >= 4 {
            let rest = &win[pos..];
            if !header_ok(rest) {
                if !self.resync {
                    self.stats.bad += 1;
                    self.resync = true;
                }
                pos += 1;
                continue;
            }
            if rest.len() < FRAME_SIZE {
                break;
            }
            self.resync = false;
            self.frame(&rest[..FRAME_SIZE], sink);
            pos += FRAME_SIZE;
        }
        pos
    }

    fn frame(&mut self, f: &[u8], sink: &mut impl FnMut(&Sample)) {
        let le32 = |o: usize| u32::from_le_bytes([f[o], f[o + 1], f[o + 2], f[o + 3]]);
        if f[4] != self.session {
            self.stats.stale += 1;
            return;
        }
        let seq = le32(8);
        if let Some(expect) = self.expect {
            let gap = seq.wrapping_sub(expect) as i32;
            if gap > 0 {
                self.stats.lost += u64::from(gap.unsigned_abs());
            }
        }
        self.expect = Some(seq.wrapping_add(1));
        self.stats.frames += 1;
        let count = usize::from(f[3]);
        self.stats.samples += count as u64;
        let mut t = u64::from(le32(12)) | u64::from(le32(16)) << 32;
        for i in 0..count {
            let o = HDR_SIZE + i * SAMPLE_SIZE;
            t = t.wrapping_add(u64::from(u16::from_le_bytes([f[o], f[o + 1]])));
            sink(&Sample {
                t_us: t,
                current_a: f32::from_bits(le32(o + 4)),
                voltage_v: f32::from_bits(le32(o + 8)),
                range: f[o + 2],
                flags: f[o + 3],
            });
        }
    }
}
