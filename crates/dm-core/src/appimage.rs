//! Verification of an ESP-IDF app image — what `esp_ota_end()` / `esp_image_verify()` check in the C
//! firmware, which the Rust OTA path (esp-bootloader-esp-idf only writes and switches `otadata`)
//! must do itself before it lets the bootloader boot a new image.
//!
//! The image: a 24-byte header (magic `0xE9`, segment count, …, chip ID, `hash_appended`), the
//! segments (8-byte header `load_addr, data_len` + data), padding up to the byte before a 16-byte
//! boundary, a checksum byte (XOR of all segment data, seeded `0xEF`), then — with `hash_appended`
//! — the SHA-256 of everything before it. The first segment starts with the app descriptor
//! (`esp_app_desc_t`: magic `0xABCD5432`, version at +16, project name at +48).
//!
//! [`Verifier`] is fed the image incrementally (the OTA reads the written slot back in chunks) and
//! hashes through a caller-supplied [`Sha256`], so the firmware can use the S3's SHA accelerator.

/// Image header magic.
pub const MAGIC: u8 = 0xE9;
/// `esp_chip_id_t` of the ESP32-S3.
pub const CHIP_ID_ESP32S3: u16 = 9;
/// `esp_app_desc_t` magic word, at the start of the first segment's data.
pub const APP_DESC_MAGIC: u32 = 0xABCD_5432;
/// Image header (incl. the extended header).
pub const HEADER_SIZE: usize = 24;
/// The bootloader refuses more segments (`ESP_IMAGE_MAX_SEGMENTS`).
pub const MAX_SEGMENTS: u8 = 16;
const SEG_HEADER_SIZE: usize = 8;
const CHECKSUM_SEED: u8 = 0xEF;
const HASH_SIZE: usize = 32;
/// The app descriptor fields read: version at +16, project name at +48, 32 bytes each.
const DESC_END: usize = 80;

/// SHA-256, supplied by the caller (hardware on the S3, a software crate in the tests).
pub trait Sha256 {
    /// Hashes more data.
    fn update(&mut self, data: &[u8]);
    /// The digest of everything hashed.
    fn finalize(&mut self) -> [u8; 32];
}

/// Why an image is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No `0xE9` header.
    Magic,
    /// Built for another chip.
    Chip(u16),
    /// No or too many segments.
    Segments(u8),
    /// The first segment does not start with an app descriptor.
    AppDesc,
    /// Without an appended SHA-256 (the C firmware's images always have one).
    NoHash,
    /// The checksum byte does not match the segment data.
    Checksum,
    /// The appended SHA-256 does not match.
    Hash,
    /// Data ended before the image did.
    Truncated,
}

/// What a verified image says about itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Image {
    /// Length of the whole image incl. checksum and hash.
    pub len: u32,
    /// `esp_app_desc_t.version`, NUL-padded.
    pub version: [u8; 32],
    /// `esp_app_desc_t.project_name`, NUL-padded.
    pub project_name: [u8; 32],
    /// Minimum chip revision (`major * 100 + minor`).
    pub min_chip_rev_full: u16,
    /// Maximum chip revision (`major * 100 + minor`).
    pub max_chip_rev_full: u16,
}

impl Image {
    /// The project name up to its first NUL.
    #[must_use]
    pub fn project(&self) -> &[u8] {
        until_nul(&self.project_name)
    }

    /// The version up to its first NUL.
    #[must_use]
    pub fn version_str(&self) -> &[u8] {
        until_nul(&self.version)
    }
}

fn until_nul(b: &[u8]) -> &[u8] {
    b.iter().position(|&c| c == 0).map_or(b, |n| &b[..n])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Header,
    SegHeader,
    SegData {
        left: u32,
    },
    /// After the last segment: the padding length depends on the position, set in `feed`.
    PadStart,
    Pad {
        left: u32,
    },
    Checksum,
    Hash,
    Done,
    Failed(Error),
}

/// Incremental image verifier: [`feed`](Self::feed) the image from its start until
/// [`is_done`](Self::is_done), then [`finish`](Self::finish).
#[derive(Clone, Debug)]
pub struct Verifier {
    stage: Stage,
    pos: u32,
    buf: [u8; HASH_SIZE],
    buf_n: usize,
    segments: u8,
    seg_idx: u8,
    /// Bytes of segment 0's data seen so far (for the app descriptor).
    desc_n: usize,
    desc: [u8; DESC_END],
    hash_appended: bool,
    checksum: u8,
    min_rev: u16,
    max_rev: u16,
    digest: [u8; HASH_SIZE],
}

impl Default for Verifier {
    fn default() -> Self {
        Self::new()
    }
}

impl Verifier {
    /// A verifier at the start of an image.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            stage: Stage::Header,
            pos: 0,
            buf: [0; HASH_SIZE],
            buf_n: 0,
            segments: 0,
            seg_idx: 0,
            desc_n: 0,
            desc: [0; DESC_END],
            hash_appended: false,
            checksum: CHECKSUM_SEED,
            min_rev: 0,
            max_rev: 0,
            digest: [0; HASH_SIZE],
        }
    }

    /// True once the whole image (incl. its hash) was seen, or on an error: feed no more.
    #[must_use]
    pub fn is_done(&self) -> bool {
        matches!(self.stage, Stage::Done | Stage::Failed(_))
    }

    /// Bytes consumed so far (data past the image's end is not consumed).
    #[must_use]
    pub fn consumed(&self) -> u32 {
        self.pos
    }

    /// Feeds the next bytes of the image; bytes past its end are ignored.
    pub fn feed(&mut self, mut data: &[u8], sha: &mut impl Sha256) {
        while !data.is_empty() && !self.is_done() {
            let n = self.step(data, sha);
            self.pos += n as u32;
            data = &data[n..];
            if self.stage == Stage::PadStart {
                // The checksum is the last byte of a 16-byte block.
                let left = 15 - self.pos % 16;
                self.stage = if left == 0 {
                    Stage::Checksum
                } else {
                    Stage::Pad { left }
                };
            }
        }
    }

    /// Processes a prefix of `data` within the current stage; returns its length.
    fn step(&mut self, data: &[u8], sha: &mut impl Sha256) -> usize {
        match self.stage {
            Stage::Header => {
                let n = self.collect(data, HEADER_SIZE);
                sha.update(&data[..n]);
                if self.buf_n == HEADER_SIZE {
                    self.header();
                }
                n
            }
            Stage::SegHeader => {
                let n = self.collect(data, SEG_HEADER_SIZE);
                sha.update(&data[..n]);
                if self.buf_n == SEG_HEADER_SIZE {
                    let len =
                        u32::from_le_bytes([self.buf[4], self.buf[5], self.buf[6], self.buf[7]]);
                    self.buf_n = 0;
                    self.stage = Stage::SegData { left: len };
                    self.after_segment_data();
                }
                n
            }
            Stage::SegData { left } => {
                let n = data.len().min(left as usize);
                let d = &data[..n];
                sha.update(d);
                self.checksum = d.iter().fold(self.checksum, |c, &b| c ^ b);
                if self.seg_idx == 0 && self.desc_n < DESC_END {
                    let k = n.min(DESC_END - self.desc_n);
                    self.desc[self.desc_n..self.desc_n + k].copy_from_slice(&d[..k]);
                    self.desc_n += k;
                }
                self.stage = Stage::SegData {
                    left: left - n as u32,
                };
                self.after_segment_data();
                n
            }
            Stage::Pad { left } => {
                let n = data.len().min(left as usize);
                sha.update(&data[..n]);
                self.stage = if left as usize == n {
                    Stage::Checksum
                } else {
                    Stage::Pad {
                        left: left - n as u32,
                    }
                };
                n
            }
            Stage::Checksum => {
                sha.update(&data[..1]);
                if data[0] != self.checksum {
                    self.stage = Stage::Failed(Error::Checksum);
                } else if self.hash_appended {
                    self.digest = sha.finalize();
                    self.stage = Stage::Hash;
                } else {
                    self.stage = Stage::Failed(Error::NoHash);
                }
                1
            }
            Stage::Hash => {
                let n = self.collect(data, HASH_SIZE);
                if self.buf_n == HASH_SIZE {
                    self.stage = if self.buf == self.digest {
                        Stage::Done
                    } else {
                        Stage::Failed(Error::Hash)
                    };
                }
                n
            }
            Stage::PadStart | Stage::Done | Stage::Failed(_) => 0,
        }
    }

    /// Copies into `buf` up to `want` bytes total; returns how many were taken from `data`.
    fn collect(&mut self, data: &[u8], want: usize) -> usize {
        let n = data.len().min(want - self.buf_n);
        self.buf[self.buf_n..self.buf_n + n].copy_from_slice(&data[..n]);
        self.buf_n += n;
        n
    }

    fn header(&mut self) {
        let h = self.buf;
        self.buf_n = 0;
        let chip = u16::from_le_bytes([h[12], h[13]]);
        self.segments = h[1];
        self.min_rev = u16::from_le_bytes([h[15], h[16]]);
        self.max_rev = u16::from_le_bytes([h[17], h[18]]);
        self.hash_appended = h[23] == 1;
        self.stage = if h[0] != MAGIC {
            Stage::Failed(Error::Magic)
        } else if chip != CHIP_ID_ESP32S3 {
            Stage::Failed(Error::Chip(chip))
        } else if self.segments == 0 || self.segments > MAX_SEGMENTS {
            Stage::Failed(Error::Segments(self.segments))
        } else {
            Stage::SegHeader
        };
    }

    /// After segment data (or an empty segment): next segment, or the padding before the checksum.
    fn after_segment_data(&mut self) {
        if self.stage != (Stage::SegData { left: 0 }) {
            return;
        }
        if self.seg_idx == 0 && !self.desc_ok() {
            self.stage = Stage::Failed(Error::AppDesc);
            return;
        }
        self.seg_idx += 1;
        if self.seg_idx < self.segments {
            self.stage = Stage::SegHeader;
            return;
        }
        self.stage = Stage::PadStart;
    }

    fn desc_ok(&self) -> bool {
        self.desc_n == DESC_END
            && u32::from_le_bytes([self.desc[0], self.desc[1], self.desc[2], self.desc[3]])
                == APP_DESC_MAGIC
    }

    /// The verdict: the image's own data, or why it is refused.
    ///
    /// # Errors
    /// The first check the image failed, or [`Error::Truncated`] if it was not fed completely.
    pub fn finish(&self) -> Result<Image, Error> {
        match self.stage {
            Stage::Done => {
                let mut version = [0; 32];
                let mut project_name = [0; 32];
                version.copy_from_slice(&self.desc[16..48]);
                project_name.copy_from_slice(&self.desc[48..80]);
                Ok(Image {
                    len: self.pos,
                    version,
                    project_name,
                    min_chip_rev_full: self.min_rev,
                    max_chip_rev_full: self.max_rev,
                })
            }
            Stage::Failed(e) => Err(e),
            _ => Err(Error::Truncated),
        }
    }
}
