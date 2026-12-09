//! Verification of ESP-IDF app images (`dm_core::appimage`), with images built here.
use dm_core::appimage::{
    APP_DESC_MAGIC, CHIP_ID_ESP32S3, Error, HEADER_SIZE, Image, MAGIC, Sha256, Verifier,
};
use sha2::Digest;

struct Soft(sha2::Sha256);

impl Soft {
    fn new() -> Self {
        Self(sha2::Sha256::new())
    }
}

impl Sha256 for Soft {
    fn update(&mut self, data: &[u8]) {
        Digest::update(&mut self.0, data);
    }
    fn finalize(&mut self) -> [u8; 32] {
        self.0.clone().finalize().into()
    }
}

/// How to build (and break) an image.
struct Spec {
    segments: Vec<(u32, Vec<u8>)>,
    magic: u8,
    chip: u16,
    /// Overrides the segment count in the header.
    seg_count: Option<u8>,
    hash_appended: u8,
    bad_checksum: bool,
    bad_hash: bool,
    min_rev: u16,
    max_rev: u16,
}

/// `esp_app_desc_t` start (80 bytes) followed by `extra` filler bytes.
fn desc(project: &str, version: &str, extra: usize) -> Vec<u8> {
    let mut d = vec![0u8; 80 + extra];
    d[..4].copy_from_slice(&APP_DESC_MAGIC.to_le_bytes());
    d[16..16 + version.len()].copy_from_slice(version.as_bytes());
    d[48..48 + project.len()].copy_from_slice(project.as_bytes());
    for (i, b) in d[80..].iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(7).wrapping_add(3);
    }
    d
}

impl Spec {
    fn new(segments: Vec<(u32, Vec<u8>)>) -> Self {
        Self {
            segments,
            magic: MAGIC,
            chip: CHIP_ID_ESP32S3,
            seg_count: None,
            hash_appended: 1,
            bad_checksum: false,
            bad_hash: false,
            min_rev: 0,
            max_rev: 99,
        }
    }

    /// One segment with the app descriptor and `extra` bytes after it.
    fn simple(extra: usize) -> Self {
        Self::new(vec![(0x3c00_0020, desc("debug-mate", "v1.2.3", extra))])
    }

    /// Returns the image and the number of padding bytes before its checksum.
    fn build_pad(&self) -> (Vec<u8>, usize) {
        let mut img = vec![0u8; HEADER_SIZE];
        img[0] = self.magic;
        img[1] = self
            .seg_count
            .unwrap_or_else(|| u8::try_from(self.segments.len()).unwrap());
        img[12..14].copy_from_slice(&self.chip.to_le_bytes());
        img[15..17].copy_from_slice(&self.min_rev.to_le_bytes());
        img[17..19].copy_from_slice(&self.max_rev.to_le_bytes());
        img[23] = self.hash_appended;
        let mut sum = 0xEFu8;
        for (load, data) in &self.segments {
            img.extend_from_slice(&load.to_le_bytes());
            img.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
            img.extend_from_slice(data);
            sum = data.iter().fold(sum, |c, &b| c ^ b);
        }
        let pad = 15 - img.len() % 16;
        img.resize(img.len() + pad, 0);
        img.push(if self.bad_checksum { !sum } else { sum });
        if self.hash_appended == 1 {
            let mut h: [u8; 32] = sha2::Sha256::digest(&img).into();
            if self.bad_hash {
                h[31] ^= 1;
            }
            img.extend_from_slice(&h);
        }
        (img, pad)
    }

    fn build(&self) -> Vec<u8> {
        self.build_pad().0
    }
}

/// Feeds `data` in `chunk`-sized pieces; returns the verdict and the consumed count.
fn run(data: &[u8], chunk: usize) -> (Result<Image, Error>, u32) {
    let mut v = Verifier::new();
    let mut sha = Soft::new();
    for c in data.chunks(chunk) {
        v.feed(c, &mut sha);
    }
    (v.finish(), v.consumed())
}

fn verdict(data: &[u8]) -> Result<Image, Error> {
    run(data, data.len().max(1)).0
}

#[test]
fn valid_in_one_piece() {
    let img = Spec::new(vec![
        (0x3c00_0020, desc("debug-mate", "v1.2.3", 100)),
        (0x3fc9_0000, vec![0xAA; 33]),
        (0x4037_0000, vec![0x55; 1000]),
    ])
    .build();
    let mut v = Verifier::new();
    assert!(!v.is_done());
    v.feed(&img, &mut Soft::new());
    assert!(v.is_done());
    let i = v.finish().unwrap();
    assert_eq!(i.len as usize, img.len());
    assert_eq!(v.consumed() as usize, img.len());
}

#[test]
fn chip_revisions() {
    let mut s = Spec::simple(10);
    s.min_rev = 0x0102;
    s.max_rev = 0x0304;
    let i = verdict(&s.build()).unwrap();
    assert_eq!(i.min_chip_rev_full, 0x0102);
    assert_eq!(i.max_chip_rev_full, 0x0304);
}

#[test]
fn every_chunk_size_gives_the_same_result() {
    let img = Spec::new(vec![
        (0x3c00_0020, desc("debug-mate", "v1.2.3", 37)),
        (0x3fc9_0000, vec![]),
        (0x3fc9_1000, vec![0x11; 5]),
        (0x4037_0000, (0..=255u8).cycle().take(700).collect()),
    ])
    .build();
    let want = run(&img, img.len());
    assert!(want.0.is_ok());
    for chunk in (1..=64).chain([4096]) {
        assert_eq!(run(&img, chunk), want, "chunk {chunk}");
    }
}

#[test]
fn trailing_garbage_is_ignored() {
    let img = Spec::simple(20).build();
    let mut long = img.clone();
    long.extend_from_slice(&[0xFF; 300]);
    for chunk in [1, 7, 4096] {
        let (r, consumed) = run(&long, chunk);
        assert_eq!(r.unwrap().len as usize, img.len(), "chunk {chunk}");
        assert_eq!(consumed as usize, img.len(), "chunk {chunk}");
    }
    // The same inside one feed() call.
    let mut v = Verifier::new();
    v.feed(&long, &mut Soft::new());
    assert!(v.is_done());
    assert_eq!(v.consumed() as usize, img.len());
}

#[test]
fn padding_of_zero_and_fifteen_bytes() {
    // header 24 + seg header 8 + 80 + extra: a multiple of 16 needs 15 padding bytes,
    // one short of it none.
    let (img15, pad) = Spec::simple(0).build_pad();
    assert_eq!(pad, 15);
    assert_eq!(verdict(&img15).unwrap().len as usize, img15.len());
    let (img0, pad) = Spec::simple(15).build_pad();
    assert_eq!(pad, 0);
    assert_eq!(verdict(&img0).unwrap().len as usize, img0.len());
    for pad_wanted in 0..16 {
        let (img, pad) = Spec::simple(15 + (16 - pad_wanted) % 16).build_pad();
        assert_eq!(pad, pad_wanted);
        for chunk in [1, 3, 16] {
            assert!(run(&img, chunk).0.is_ok(), "pad {pad} chunk {chunk}");
        }
        assert_eq!((img.len() - 32) % 16, 0, "checksum ends a 16-byte block");
    }
}

#[test]
fn project_and_version() {
    let i = verdict(&Spec::simple(5).build()).unwrap();
    assert_eq!(i.project(), b"debug-mate");
    assert_eq!(i.version_str(), b"v1.2.3");
    assert_eq!(&i.project_name[..11], b"debug-mate\0");
    // Fields filling all 32 bytes have no NUL.
    let long = "x".repeat(32);
    let img = Spec::new(vec![(0, desc(&long, &long, 0))]).build();
    let i = verdict(&img).unwrap();
    assert_eq!(i.project(), long.as_bytes());
    assert_eq!(i.version_str(), long.as_bytes());
    // Empty ones.
    let i = verdict(&Spec::new(vec![(0, desc("", "", 0))]).build()).unwrap();
    assert_eq!(i.project(), b"");
    assert_eq!(i.version_str(), b"");
}

#[test]
fn error_magic() {
    let mut s = Spec::simple(4);
    s.magic = 0xE8;
    assert_eq!(verdict(&s.build()), Err(Error::Magic));
}

#[test]
fn error_chip() {
    let mut s = Spec::simple(4);
    s.chip = 5;
    assert_eq!(verdict(&s.build()), Err(Error::Chip(5)));
}

#[test]
fn error_segments() {
    let mut s = Spec::simple(4);
    s.seg_count = Some(0);
    assert_eq!(verdict(&s.build()), Err(Error::Segments(0)));
    s.seg_count = Some(17);
    assert_eq!(verdict(&s.build()), Err(Error::Segments(17)));
    // 16 is the limit and fine.
    let mut segs = vec![(0, desc("p", "v", 0))];
    segs.extend((1..16).map(|i| (i * 0x1000, vec![i as u8; 3])));
    assert!(verdict(&Spec::new(segs).build()).is_ok());
}

#[test]
fn error_app_desc() {
    let mut d = desc("p", "v", 10);
    d[0] ^= 1;
    assert_eq!(
        verdict(&Spec::new(vec![(0, d)]).build()),
        Err(Error::AppDesc)
    );
    for len in [0, 1, 79] {
        let mut d = desc("p", "v", 0);
        d.truncate(len);
        let img = Spec::new(vec![(0, d), (0x1000, vec![1; 100])]).build();
        for chunk in [1, 4096] {
            assert_eq!(run(&img, chunk).0, Err(Error::AppDesc), "len {len}");
        }
    }
}

#[test]
fn error_no_hash() {
    let mut s = Spec::simple(4);
    s.hash_appended = 0;
    let img = s.build();
    assert_eq!(verdict(&img), Err(Error::NoHash));
    // Refused at the checksum byte, which is the image's end here.
    assert_eq!(run(&img, 1).1 as usize, img.len());
}

#[test]
fn error_checksum() {
    let mut s = Spec::simple(4);
    s.bad_checksum = true;
    assert_eq!(verdict(&s.build()), Err(Error::Checksum));
    // A flipped data bit as well (the checksum byte stays).
    let mut img = Spec::simple(40).build();
    img[24 + 8 + 85] ^= 0x10;
    assert_eq!(verdict(&img), Err(Error::Checksum));
}

#[test]
fn error_hash() {
    let mut s = Spec::simple(4);
    s.bad_hash = true;
    assert_eq!(verdict(&s.build()), Err(Error::Hash));
    // A flipped header byte that does not matter to the parser: only the hash notices.
    let mut img = Spec::simple(4).build();
    img[4] ^= 0xFF;
    assert_eq!(verdict(&img), Err(Error::Hash));
    // A flipped padding byte.
    let (mut img, pad) = Spec::simple(0).build_pad();
    assert!(pad > 0);
    img[24 + 8 + 80] = 1;
    assert_eq!(verdict(&img), Err(Error::Hash));
}

#[test]
fn truncated_at_several_points() {
    let img = Spec::new(vec![
        (0x3c00_0020, desc("debug-mate", "v1", 20)),
        (0x3fc9_0000, vec![9; 50]),
    ])
    .build();
    let cuts = [
        0,
        1,
        HEADER_SIZE - 1,
        HEADER_SIZE,
        HEADER_SIZE + 4,
        HEADER_SIZE + 8,
        HEADER_SIZE + 8 + 79,
        HEADER_SIZE + 8 + 100,
        HEADER_SIZE + 8 + 100 + 8 + 49,
        img.len() - 33,
        img.len() - 32,
        img.len() - 1,
    ];
    for cut in cuts {
        for chunk in [1, 5, 4096] {
            let mut v = Verifier::new();
            let mut sha = Soft::new();
            for c in img[..cut].chunks(chunk) {
                v.feed(c, &mut sha);
            }
            assert!(!v.is_done(), "cut {cut}");
            assert_eq!(v.finish(), Err(Error::Truncated), "cut {cut} chunk {chunk}");
            assert_eq!(v.consumed() as usize, cut);
        }
    }
}

#[test]
fn empty_middle_segment() {
    let img = Spec::new(vec![
        (0x3c00_0020, desc("debug-mate", "v1", 3)),
        (0x3fc9_0000, vec![]),
        (0x4037_0000, vec![0x42; 9]),
    ])
    .build();
    for chunk in [1, 8, 4096] {
        let (r, n) = run(&img, chunk);
        assert_eq!(r.unwrap().len as usize, img.len(), "chunk {chunk}");
        assert_eq!(n as usize, img.len());
    }
}

#[test]
fn empty_last_segment() {
    let img = Spec::new(vec![
        (0x3c00_0020, desc("debug-mate", "v1", 3)),
        (0x3fc9_0000, vec![]),
    ])
    .build();
    for chunk in [1, 4096] {
        assert!(run(&img, chunk).0.is_ok(), "chunk {chunk}");
    }
}

#[test]
fn nothing_fed_is_truncated() {
    let v = Verifier::default();
    assert_eq!(v.finish(), Err(Error::Truncated));
    assert_eq!(v.consumed(), 0);
}

#[test]
fn feeding_after_an_error_is_ignored() {
    let mut s = Spec::simple(4);
    s.magic = 0;
    let img = s.build();
    let mut v = Verifier::new();
    v.feed(&img, &mut Soft::new());
    assert!(v.is_done());
    let n = v.consumed();
    v.feed(&img, &mut Soft::new());
    assert_eq!(v.consumed(), n);
    assert_eq!(v.finish(), Err(Error::Magic));
}
