//! The Mate display protocol (`docs/DISPLAY.md`) — port of `dm_display.c`, plus the test sender of
//! `tools/xiao-console/dispenc.h` as [`dispenc`].
//!
//! Packets are `0x00 COBS(type, payload, CRC-16/CCITT-FALSE LE) 0x00`: the sender's encoder
//! ([`packet`] and the convenience wrappers), the receiver's byte-wise decoder ([`Rx`]) and the
//! receiver's frame ([`Screen`], fit and scale helpers, the wheel as held keys).

// ── packet types, encodings, limits ───────────────────────────────────────────────────────────

/// `HELLO`: `w:u16 h:u16 format:u8 aspect_w:u8 aspect_h:u8`.
pub const HELLO: u8 = 0x01;
/// `PALETTE`: `first:u8 rgb[n*3]`.
pub const PALETTE: u8 = 0x02;
/// `PIXELS`: `offset:u32 encoding:u8 data`.
pub const PIXELS: u8 = 0x03;
/// `FRAME`: `n:u16`.
pub const FRAME: u8 = 0x04;
/// `KEY`: `usage:u8 state:u8` (1 down, 0 up).
pub const KEY: u8 = 0x10;

/// `PIXELS` data = the indices.
pub const ENC_RAW: u8 = 0;
/// `PIXELS` data = raw DEFLATE (RFC 1951) of the indices.
pub const ENC_DEFLATE: u8 = 1;

/// Longest decoded packet: type + payload + CRC.
pub const MAX_PACKET: usize = 8192;

/// The most bytes one packet takes on the wire: both delimiters and the COBS overhead
/// (`DM_DISP_WIRE_MAX`).
#[must_use]
pub const fn wire_max(body: usize) -> usize {
    body + body / 254 + 3
}

/// [`wire_max`] of [`MAX_PACKET`]: the size of any packet buffer.
pub const WIRE_MAX_PACKET: usize = wire_max(MAX_PACKET);

// ── CRC ───────────────────────────────────────────────────────────────────────────────────────

/// CRC-16/CCITT-FALSE table, built at compile time (C builds it lazily).
const CRC_TAB: [u16; 256] = {
    let mut tab = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u16) << 8;
        let mut b = 0;
        while b < 8 {
            c = if c & 0x8000 != 0 {
                (c << 1) ^ 0x1021
            } else {
                c << 1
            };
            b += 1;
        }
        tab[i] = c;
        i += 1;
    }
    tab
};

/// Port of `dm_disp_crc16()`: CRC-16/CCITT-FALSE; start with `0xFFFF`.
#[must_use]
pub fn crc16(data: &[u8], mut crc: u16) -> u16 {
    for &b in data {
        crc = (crc << 8) ^ CRC_TAB[usize::from((crc >> 8) as u8 ^ b)];
    }
    crc
}

// ── encoder ───────────────────────────────────────────────────────────────────────────────────

/// A streaming COBS encoder into a slice; once the slice is full it only remembers that.
struct CobsW<'a> {
    out: &'a mut [u8],
    len: usize,
    code_at: usize,
    code: u8,
    full: bool,
}

impl CobsW<'_> {
    fn raw(&mut self, b: u8) {
        if self.len >= self.out.len() {
            self.full = true;
            return;
        }
        self.out[self.len] = b;
        self.len += 1;
    }

    fn start_block(&mut self) {
        self.code_at = self.len;
        self.code = 1;
        self.raw(0); // the code byte, filled in when the block ends
    }

    fn end_block(&mut self) {
        if !self.full {
            self.out[self.code_at] = self.code;
        }
    }

    fn byte(&mut self, b: u8) {
        if b == 0 {
            self.end_block();
            self.start_block();
            return;
        }
        self.raw(b);
        self.code += 1;
        if self.code == 0xFF {
            self.end_block();
            self.start_block();
        }
    }
}

/// Port of `dm_disp_packet()`: one packet of type `ty` whose payload is `head` followed by `data`,
/// written to `out`. Returns its length, `None` when it does not fit `out` or the packet is longer
/// than [`MAX_PACKET`].
#[must_use]
pub fn packet(ty: u8, head: &[u8], data: &[u8], out: &mut [u8]) -> Option<usize> {
    if 1 + head.len() + data.len() + 2 > MAX_PACKET {
        return None;
    }
    let mut w = CobsW {
        out,
        len: 0,
        code_at: 0,
        code: 0,
        full: false,
    };
    w.raw(0);
    w.start_block();
    let mut crc = crc16(&[ty], 0xFFFF);
    w.byte(ty);
    crc = crc16(head, crc);
    for &b in head {
        w.byte(b);
    }
    crc = crc16(data, crc);
    for &b in data {
        w.byte(b);
    }
    w.byte(crc as u8);
    w.byte((crc >> 8) as u8);
    // a block that ended exactly at 254 bytes opened an empty one: COBS keeps it (code 1), the
    // decoder adds no zero after a 0xFF block and none at the end
    w.end_block();
    w.raw(0);
    if w.full { None } else { Some(w.len) }
}

/// Port of `dm_disp_hello()`: HELLO of an 8-bit indexed `w`×`h` mode (aspect 0:0 = square pixels).
#[must_use]
pub fn hello(w: u16, h: u16, aspect_w: u8, aspect_h: u8, out: &mut [u8]) -> Option<usize> {
    let [w0, w1] = w.to_le_bytes();
    let [h0, h1] = h.to_le_bytes();
    // format 0 = 8-bit indexed
    let p = [w0, w1, h0, h1, 0, aspect_w, aspect_h];
    packet(HELLO, &p, &[], out)
}

/// Port of `dm_disp_pixels()`: raw `PIXELS` at `offset`.
#[must_use]
pub fn pixels(offset: u32, px: &[u8], out: &mut [u8]) -> Option<usize> {
    pixels_enc(offset, ENC_RAW, px, out)
}

/// Port of `dm_disp_pixels_enc()`: `PIXELS` with an encoding; `data` is already encoded
/// ([`ENC_DEFLATE`]: the sender's deflate).
#[must_use]
pub fn pixels_enc(offset: u32, enc: u8, data: &[u8], out: &mut [u8]) -> Option<usize> {
    let [o0, o1, o2, o3] = offset.to_le_bytes();
    packet(PIXELS, &[o0, o1, o2, o3, enc], data, out)
}

/// Port of `dm_disp_frame()`: `FRAME` number `n`.
#[must_use]
pub fn frame(n: u16, out: &mut [u8]) -> Option<usize> {
    packet(FRAME, &n.to_le_bytes(), &[], out)
}

/// Port of `dm_disp_key()`: a key press or release of HID `usage`.
#[must_use]
pub fn key(usage: u8, down: bool, out: &mut [u8]) -> Option<usize> {
    packet(KEY, &[usage, u8::from(down)], &[], out)
}

// ── decoder ───────────────────────────────────────────────────────────────────────────────────

/// Port of `dm_disp_cobs_decode()`: COBS-decodes `input` into `out`. Returns the decoded length,
/// `None` if the input is malformed (or `out` too short).
#[must_use]
pub fn cobs_decode(input: &[u8], out: &mut [u8]) -> Option<usize> {
    let n = input.len();
    let (mut i, mut o) = (0, 0);
    while i < n {
        let code = usize::from(input[i]);
        if code == 0 || i + code > n {
            return None;
        }
        let k = code - 1;
        out.get_mut(o..o + k)?
            .copy_from_slice(&input[i + 1..i + code]);
        o += k;
        i += code;
        if code != 0xFF && i < n {
            *out.get_mut(o)? = 0;
            o += 1;
        }
    }
    Some(o)
}

/// [`cobs_decode`] over the first `n` bytes of `buf`, in place (the C function allows `out == in`).
/// Returns the decoded length, `None` if malformed.
#[must_use]
pub fn cobs_decode_in_place(buf: &mut [u8], n: usize) -> Option<usize> {
    let (mut i, mut o) = (0, 0);
    while i < n {
        let code = usize::from(buf[i]);
        if code == 0 || i + code > n {
            return None;
        }
        let k = code - 1;
        buf.copy_within(i + 1..i + code, o); // o <= i: a memmove
        o += k;
        i += code;
        if code != 0xFF && i < n {
            buf[o] = 0;
            o += 1;
        }
    }
    Some(o)
}

/// What [`Rx::byte`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RxEvent<'a> {
    /// Nothing complete yet.
    None,
    /// A valid packet.
    Packet {
        /// Packet type ([`HELLO`], …).
        ty: u8,
        /// Payload without type and CRC.
        payload: &'a [u8],
    },
    /// Bytes between delimiters that are no packet (text or a damaged one).
    Junk {
        /// The raw bytes of the run.
        payload: &'a [u8],
        /// Not plain text: a damaged packet (counted in [`Rx::errors`]).
        binary: bool,
    },
}

/// The receiver's byte-wise packet decoder (`dm_disp_rx_t`).
pub struct Rx {
    buf: [u8; WIRE_MAX_PACKET],
    dec: [u8; WIRE_MAX_PACKET],
    len: usize,
    overflow: bool,
    /// Damaged packets (binary junk).
    pub errors: u32,
}

impl Default for Rx {
    fn default() -> Self {
        Self::new()
    }
}

fn is_text(p: &[u8]) -> bool {
    let mut any = false;
    for &c in p {
        if c >= 0x80 || (c < 0x20 && c != b'\r' && c != b'\n' && c != b'\t') {
            return false;
        }
        any |= c > b' ';
    }
    any
}

impl Rx {
    /// Size of the raw run buffer: longer runs between two `0x00` are dropped as junk.
    pub const BUF_LEN: usize = WIRE_MAX_PACKET;

    /// Port of `dm_disp_rx_init()`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: [0; WIRE_MAX_PACKET],
            dec: [0; WIRE_MAX_PACKET],
            len: 0,
            overflow: false,
            errors: 0,
        }
    }

    /// Port of `dm_disp_rx_byte()`: feed one byte; an event's payload stays valid until the next
    /// call.
    pub fn byte(&mut self, b: u8) -> RxEvent<'_> {
        if b != 0 {
            if self.len < self.buf.len() {
                self.buf[self.len] = b;
                self.len += 1;
            } else {
                self.overflow = true;
            }
            return RxEvent::None;
        }
        let n = self.len;
        let overflow = self.overflow;
        self.len = 0;
        self.overflow = false;
        if n == 0 {
            return RxEvent::None;
        }
        if overflow {
            self.errors += 1;
            return RxEvent::Junk {
                payload: &self.buf[..n],
                binary: true,
            };
        }
        if let Some(m) = cobs_decode(&self.buf[..n], &mut self.dec)
            && m >= 3
        {
            let body = m - 2;
            let crc = u16::from_le_bytes([self.dec[body], self.dec[body + 1]]);
            if crc16(&self.dec[..body], 0xFFFF) == crc {
                return RxEvent::Packet {
                    ty: self.dec[0],
                    payload: &self.dec[1..body],
                };
            }
        }
        let binary = !is_text(&self.buf[..n]);
        if binary {
            self.errors += 1;
        }
        RxEvent::Junk {
            payload: &self.buf[..n],
            binary,
        }
    }
}

// ── the receiver's frame ──────────────────────────────────────────────────────────────────────

/// Inflates raw DEFLATE `input` into `out`: the length, or `None` if it fails or would not fit.
/// Supplied by the platform (the ESP32-S3 ROM's tinfl, miniz on a host).
pub type InflateFn = fn(input: &[u8], out: &mut [u8]) -> Option<usize>;

/// Port of `dm_disp_rgb565()`.
#[must_use]
pub fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    (u16::from(r >> 3) << 11) | (u16::from(g >> 2) << 5) | u16::from(b >> 3)
}

/// The receiver's frame (`dm_disp_screen_t`). Packets build the next frame in `build` / `pal`;
/// `FRAME` copies it to `shown` / `shown_pal`, which is all a renderer looks at: a `HELLO` (it
/// clears `build`) or the rows of the next frame never show half done. Buffers come from the
/// caller (PSRAM on the firmware: `Screen<&'static mut [u8]>`; a host owns them: `Screen<Box<[u8]>>`
/// or `Screen<Vec<u8>>`).
pub struct Screen<B> {
    build: B,
    shown: B,
    cap: usize,
    /// Mode width (0 = no `HELLO` yet).
    pub w: u16,
    /// Mode height.
    pub h: u16,
    /// Pixel aspect width (0:0 = square pixels).
    pub aspect_w: u8,
    /// Pixel aspect height.
    pub aspect_h: u8,
    /// Palette being built, RGB565.
    pub pal: [u16; 256],
    /// Palette of `shown`, RGB565.
    pub shown_pal: [u16; 256],
    /// `shown` holds a complete frame of this mode.
    pub have: bool,
    /// `FRAME` came while `shown` was busy: [`Screen::publish`] copies it.
    pub copy_pending: bool,
    /// Frames shown.
    pub frames: u32,
    /// Gaps in the frame counter.
    pub lost: u32,
    /// Packets that did not fit.
    pub bad: u32,
    /// The last frame number, `None` before the first.
    pub last_frame: Option<u16>,
    /// `None`: DEFLATE pixels are bad packets.
    pub inflate: Option<InflateFn>,
}

impl<B: AsRef<[u8]> + AsMut<[u8]>> Screen<B> {
    /// Port of `dm_disp_screen_init()`; the capacity in pixels is the shorter buffer.
    #[must_use]
    pub fn new(build: B, shown: B) -> Self {
        let cap = build.as_ref().len().min(shown.as_ref().len());
        let mut pal = [0u16; 256];
        for (i, p) in pal.iter_mut().enumerate() {
            *p = rgb565(i as u8, i as u8, i as u8);
        }
        Self {
            build,
            shown,
            cap,
            w: 0,
            h: 0,
            aspect_w: 0,
            aspect_h: 0,
            pal,
            shown_pal: [0; 256],
            have: false,
            copy_pending: false,
            frames: 0,
            lost: 0,
            bad: 0,
            last_frame: None,
            inflate: None,
        }
    }

    /// Port of `dm_disp_screen_publish()`: copy a pending frame to `shown` (call when `shown` is
    /// free). Returns whether it copied.
    pub fn publish(&mut self) -> bool {
        if !self.copy_pending {
            return false;
        }
        let n = usize::from(self.w) * usize::from(self.h);
        self.shown.as_mut()[..n].copy_from_slice(&self.build.as_ref()[..n]);
        self.shown_pal = self.pal;
        self.have = true;
        self.copy_pending = false;
        true
    }

    /// Port of `dm_disp_screen_apply()`: apply one packet. Returns true on `FRAME`: the frame is
    /// complete. With `may_copy` false (the renderer holds `shown`) the copy waits in
    /// `copy_pending` for [`Screen::publish`].
    pub fn apply(&mut self, ty: u8, p: &[u8], may_copy: bool) -> bool {
        let n = p.len();
        match ty {
            HELLO => {
                if n < 5 {
                    self.bad += 1;
                    return false;
                }
                let w = u16::from_le_bytes([p[0], p[1]]);
                let h = u16::from_le_bytes([p[2], p[3]]);
                if p[4] != 0 || w == 0 || h == 0 || usize::from(w) * usize::from(h) > self.cap {
                    self.bad += 1;
                    return false;
                }
                if w != self.w || h != self.h {
                    self.have = false; // `shown` is of the old size
                }
                self.w = w;
                self.h = h;
                self.aspect_w = if n >= 7 { p[5] } else { 0 };
                self.aspect_h = if n >= 7 { p[6] } else { 0 };
                self.build.as_mut()[..usize::from(w) * usize::from(h)].fill(0);
                self.copy_pending = false;
                false
            }
            PALETTE => {
                if n < 4 || !(n - 1).is_multiple_of(3) {
                    self.bad += 1;
                    return false;
                }
                let first = usize::from(p[0]);
                for i in 0..(n - 1) / 3 {
                    if first + i >= 256 {
                        break;
                    }
                    self.pal[first + i] = rgb565(p[1 + 3 * i], p[2 + 3 * i], p[3 + 3 * i]);
                }
                false
            }
            PIXELS => {
                if self.w == 0 {
                    return false; // joined mid-stream: nothing to draw into until the next HELLO
                }
                let total = usize::from(self.w) * usize::from(self.h);
                if n < 5 {
                    self.bad += 1;
                    return false;
                }
                let off = u32::from_le_bytes([p[0], p[1], p[2], p[3]]) as usize;
                if off > total {
                    self.bad += 1;
                    return false;
                }
                let len = n - 5;
                if p[4] == ENC_RAW && len <= total - off {
                    self.build.as_mut()[off..off + len].copy_from_slice(&p[5..]);
                } else if let (ENC_DEFLATE, Some(inflate)) = (p[4], self.inflate) {
                    if inflate(&p[5..], &mut self.build.as_mut()[off..total]).is_none() {
                        // a broken stream, or one that runs past the frame: what it wrote is
                        // overdrawn by the next frame
                        self.bad += 1;
                    }
                } else {
                    self.bad += 1;
                }
                false
            }
            FRAME => {
                if self.w == 0 || n < 2 {
                    return false;
                }
                let f = u16::from_le_bytes([p[0], p[1]]);
                if let Some(last) = self.last_frame {
                    self.lost += u32::from(f.wrapping_sub(last).wrapping_sub(1));
                }
                self.last_frame = Some(f);
                self.frames += 1;
                self.copy_pending = true;
                if may_copy {
                    self.publish();
                }
                true
            }
            _ => false, // a newer sender's packet, or one for the other direction
        }
    }

    /// The buffer the next frame is built in (the whole buffer, not only `w`×`h`).
    #[must_use]
    pub fn build(&self) -> &[u8] {
        self.build.as_ref()
    }

    /// The last complete frame's buffer (the whole buffer; the picture is its first `w`×`h` indices).
    #[must_use]
    pub fn shown(&self) -> &[u8] {
        self.shown.as_ref()
    }

    /// The last complete frame as `w`×`h` RGBA, 4 bytes per pixel in the order R, G, B, A (opaque):
    /// what Android's `Bitmap.copyPixelsFromBuffer` takes for `ARGB_8888`. The palette is the
    /// RGB565 one the screen keeps, expanded by replicating the high bits (so 0xF800 is 255, 0, 0).
    /// Returns the bytes written, or `None` when no frame was shown yet or `dst` is shorter than
    /// `w * h * 4`.
    pub fn to_rgba8888(&self, dst: &mut [u8]) -> Option<usize> {
        let n = usize::from(self.w) * usize::from(self.h);
        if !self.have || dst.len() < n * 4 {
            return None;
        }
        let mut lut = [[0u8; 4]; 256];
        for (l, &c) in lut.iter_mut().zip(self.shown_pal.iter()) {
            let (r, g, b) = ((c >> 11) as u8 & 31, (c >> 5) as u8 & 63, c as u8 & 31);
            *l = [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2, 255];
        }
        for (d, &i) in dst
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&self.shown.as_ref()[..n])
        {
            *d = lut[usize::from(i)];
        }
        Some(n * 4)
    }

    /// Port of `dm_disp_scale565()`: `shown` scaled (nearest) to `out_w`×`out_h` in RGB565, written
    /// at `dst` (row stride `dst_stride` pixels).
    pub fn scale565(&self, dst: &mut [u16], dst_stride: usize, out_w: usize, out_h: usize) {
        if !self.have || out_w == 0 || out_h == 0 {
            return;
        }
        let w = usize::from(self.w);
        let sx_step = (u32::from(self.w) << 16) / out_w as u32;
        for y in 0..out_h {
            let src_y = (y as u32).wrapping_mul(u32::from(self.h)) / out_h as u32;
            let row = &self.shown.as_ref()[src_y as usize * w..][..w];
            let d = &mut dst[y * dst_stride..][..out_w];
            let mut sx = 0u32;
            for px in d.iter_mut() {
                *px = self.shown_pal[usize::from(row[(sx >> 16) as usize])];
                sx = sx.wrapping_add(sx_step);
            }
        }
    }
}

fn aspect(w: u16, h: u16, aspect_w: u8, aspect_h: u8) -> (u32, u32) {
    // a zero width would divide by zero (undefined in C): treated as 1
    if aspect_w != 0 && aspect_h != 0 {
        (u32::from(aspect_w), u32::from(aspect_h))
    } else {
        (u32::from(w).max(1), u32::from(h))
    }
}

/// Port of `dm_disp_fit()`: the largest `out_w`×`out_h` within `dst_w`×`dst_h` at the display
/// aspect (`aspect_w`:`aspect_h`, or the frame's own when 0:0).
#[must_use]
pub fn fit(w: u16, h: u16, aspect_w: u8, aspect_h: u8, dst_w: i32, dst_h: i32) -> (i32, i32) {
    let (aw, ah) = aspect(w, h, aspect_w, aspect_h);
    let mut ow = dst_w;
    let mut oh = (dst_w as u32).wrapping_mul(ah).wrapping_div(aw) as i32;
    if oh > dst_h {
        oh = dst_h;
        ow = (dst_h as u32).wrapping_mul(aw).wrapping_div(ah.max(1)) as i32;
    }
    (ow.max(1), oh.max(1))
}

/// Port of `dm_disp_fit_rounded()`: like [`fit`], but the four corners of the centred rectangle
/// must lie inside the rounded rectangle `dst_w`×`dst_h` with corner `radius` (the enclosure's
/// cut-out). Radius 0 = [`fit`].
#[must_use]
pub fn fit_rounded(
    w: u16,
    h: u16,
    aspect_w: u8,
    aspect_h: u8,
    dst_w: i32,
    dst_h: i32,
    radius: i32,
) -> (i32, i32) {
    let (out_w, out_h) = fit(w, h, aspect_w, aspect_h, dst_w, dst_h);
    if radius <= 0 {
        return (out_w, out_h);
    }
    let radius = radius.min(dst_w / 2).min(dst_h / 2);
    // shrink (keeping the aspect: the width drives, the height follows) until the corner fits
    let (aw, ah) = aspect(w, h, aspect_w, aspect_h);
    for ow in (1..=out_w).rev() {
        let oh = ((ow as u32).wrapping_mul(ah) / aw) as i32;
        let oh = oh.max(1);
        if oh > out_h {
            continue; // never taller than the plain fit
        }
        let x0 = (dst_w - ow) / 2;
        let y0 = (dst_h - oh) / 2;
        let dx = radius - x0;
        let dy = radius - y0;
        if dx <= 0
            || dy <= 0
            || dx.wrapping_mul(dx).wrapping_add(dy.wrapping_mul(dy)) <= radius.wrapping_mul(radius)
        {
            return (ow, oh);
        }
    }
    (1, 1)
}

// ── the Mate's wheel as held keys ─────────────────────────────────────────────────────────────

/// How long a turned wheel keeps its key down after the last detent (`DM_DISP_WHEEL_HOLD_MS`).
pub const WHEEL_HOLD_MS: u32 = 150;

/// A key event the wheel produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyEvent {
    /// HID usage.
    pub usage: u8,
    /// True = press, false = release.
    pub down: bool,
}

/// The wheel as held keys (`dm_disp_wheel_t`): turning it holds a key (Left / Right) down while
/// detents keep coming and releases it [`WHEEL_HOLD_MS`] after the last one; the other direction
/// releases it at once. A game turns smoothly instead of one tic per detent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Wheel {
    /// The usage held down, 0 = none.
    pub held: u8,
    /// When it goes up without another detent.
    pub release_ms: u32,
}

impl Wheel {
    /// Port of `dm_disp_wheel_turn()`: a detent of `usage`. Returns up to 2 events (release the
    /// other key, press this one — again while it is held, like a key's auto-repeat: a menu moves
    /// one item per detent) and their count.
    pub fn turn(&mut self, usage: u8, now_ms: u32) -> ([KeyEvent; 2], usize) {
        let mut ev = [KeyEvent::default(); 2];
        let mut n = 0;
        if self.held != 0 && self.held != usage {
            ev[n] = KeyEvent {
                usage: self.held,
                down: false,
            };
            n += 1;
            self.held = 0;
        }
        ev[n] = KeyEvent { usage, down: true };
        n += 1;
        self.held = usage;
        self.release_ms = now_ms.wrapping_add(WHEEL_HOLD_MS);
        (ev, n)
    }

    /// Port of `dm_disp_wheel_tick()`: time passes; the release when the hold ran out. `force`
    /// releases now.
    pub fn tick(&mut self, now_ms: u32, force: bool) -> Option<KeyEvent> {
        if self.held == 0 || (!force && (now_ms.wrapping_sub(self.release_ms) as i32) < 0) {
            return None;
        }
        let e = KeyEvent {
            usage: self.held,
            down: false,
        };
        self.held = 0;
        Some(e)
    }
}

/// The keys a receiver has told the sender are down (`KEY` packets), so that none stays held when the
/// view goes away: the Android app and `dmctl display` release everything on detach.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyState {
    held: [u32; 8],
}

impl KeyState {
    /// Nothing held.
    #[must_use]
    pub const fn new() -> Self {
        Self { held: [0; 8] }
    }

    /// Records a press or a release and returns the event to send (a press of a held key is sent
    /// again, like a key's auto-repeat).
    pub fn event(&mut self, usage: u8, down: bool) -> KeyEvent {
        let (word, bit) = (usize::from(usage >> 5), 1u32 << (usage & 31));
        if down {
            self.held[word] |= bit;
        } else {
            self.held[word] &= !bit;
        }
        KeyEvent { usage, down }
    }

    /// Whether `usage` is held.
    #[must_use]
    pub fn is_held(&self, usage: u8) -> bool {
        self.held[usize::from(usage >> 5)] & (1 << (usage & 31)) != 0
    }

    /// Whether any key is held.
    #[must_use]
    pub fn any_held(&self) -> bool {
        self.held.iter().any(|&w| w != 0)
    }

    /// Releases every held key (lowest usage first), calling `f` with each release.
    pub fn release_all(&mut self, mut f: impl FnMut(KeyEvent)) {
        for usage in 0..=u8::MAX {
            if self.is_held(usage) {
                f(self.event(usage, false));
            }
        }
    }
}

// ── the test console's sender ─────────────────────────────────────────────────────────────────

/// Port of `tools/xiao-console/dispenc.h`: the sender side of the protocol for the test console,
/// libc-free, and its test picture. The picture is 64×48 (aspect 4:3): 8 vertical colour bars
/// (rows 0..39, indices 1..8) over a counter row (rows 40..47): 16 cells of 4 px showing the frame
/// number in binary, MSB first (on = 9 white, off = 10 grey).
pub mod dispenc {
    use super::{ENC_RAW, FRAME, HELLO, PALETTE as PALETTE_TYPE, PIXELS};

    /// Picture width.
    pub const W: u32 = 64;
    /// Picture height.
    pub const H: u32 = 48;
    /// Pixels per `PIXELS` packet.
    pub const CHUNK: u32 = 512;
    /// Rows of colour bars.
    pub const BARS_H: u32 = 40;
    /// Scratch size [`frame`] needs for any packet.
    pub const PACKET_MAX: usize = (CHUNK + 5 + 3 + (CHUNK + 8) / 254 + 4) as usize;

    /// Index 0 black, 1..8 the bars (red green blue yellow cyan magenta white orange), 9 white,
    /// 10 grey.
    pub const PALETTE: [u8; 11 * 3] = [
        0, 0, 0, // 0 black
        255, 0, 0, // 1 red
        0, 255, 0, // 2 green
        0, 0, 255, // 3 blue
        255, 255, 0, // 4 yellow
        0, 255, 255, // 5 cyan
        255, 0, 255, // 6 magenta
        255, 255, 255, // 7 white
        255, 128, 0, // 8 orange
        255, 255, 255, // 9 counter bit set
        64, 64, 64, // 10 counter bit clear
    ];

    fn crc(crc: u16, b: u8) -> u16 {
        let mut crc = crc ^ (u16::from(b) << 8);
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
        crc
    }

    struct Cobs<'a> {
        out: &'a mut [u8],
        len: usize,
        code_at: usize,
        code: u8,
    }

    impl Cobs<'_> {
        fn block(&mut self) {
            self.code_at = self.len;
            self.code = 1;
            self.out[self.len] = 0; // the code byte, filled in when the block ends
            self.len += 1;
        }

        fn byte(&mut self, b: u8) {
            if b == 0 {
                self.out[self.code_at] = self.code;
                self.block();
                return;
            }
            self.out[self.len] = b;
            self.len += 1;
            self.code += 1;
            if self.code == 0xFF {
                self.out[self.code_at] = self.code;
                self.block();
            }
        }
    }

    /// Port of `dispenc_packet()`: `0x00 COBS(type head data crc16le) 0x00` into `out`; returns
    /// the length. Unlike [`super::packet`] there are no bounds checks: `out` must be big enough
    /// ([`PACKET_MAX`] for a [`CHUNK`] of pixels), else this panics.
    pub fn packet(ty: u8, head: &[u8], data: &[u8], out: &mut [u8]) -> usize {
        out[0] = 0;
        let mut w = Cobs {
            out,
            len: 1,
            code_at: 0,
            code: 0,
        };
        w.block();
        let mut c = crc(0xFFFF, ty);
        w.byte(ty);
        for &b in head.iter().chain(data) {
            c = crc(c, b);
            w.byte(b);
        }
        w.byte(c as u8);
        w.byte((c >> 8) as u8);
        w.out[w.code_at] = w.code;
        w.out[w.len] = 0;
        w.len + 1
    }

    /// Port of `dispenc_hello_pkt()`: a HELLO packet (`w`, `h`, format 0, aspect `aspect_w`:
    /// `aspect_h`), returning the wire length.
    pub fn hello_pkt(w: u16, h: u16, aspect_w: u8, aspect_h: u8, out: &mut [u8]) -> usize {
        let head = [
            w as u8,
            (w >> 8) as u8,
            h as u8,
            (h >> 8) as u8,
            0,
            aspect_w,
            aspect_h,
        ];
        packet(HELLO, &head, &[], out)
    }

    /// Port of `dispenc_palette_pkt()`: a PALETTE packet from index `first` with `rgb` bytes.
    pub fn palette_pkt(first: u8, rgb: &[u8], out: &mut [u8]) -> usize {
        packet(PALETTE_TYPE, &[first], rgb, out)
    }

    /// Port of `dispenc_pixels_pkt()`: a raw PIXELS packet at pixel `offset`.
    pub fn pixels_pkt(offset: u32, px: &[u8], out: &mut [u8]) -> usize {
        let o = offset.to_le_bytes();
        let head = [o[0], o[1], o[2], o[3], ENC_RAW];
        packet(PIXELS, &head, px, out)
    }

    /// Port of `dispenc_frame_pkt()`: a FRAME packet numbered `n`.
    pub fn frame_pkt(n: u16, out: &mut [u8]) -> usize {
        packet(FRAME, &n.to_le_bytes(), &[], out)
    }

    /// Port of `dispenc_pixel()`: the picture's pixel (palette index) at (`x`, `y`) of frame `n`.
    #[must_use]
    pub fn pixel(x: u32, y: u32, n: u16) -> u8 {
        if y < BARS_H {
            return (1 + x / 8) as u8;
        }
        if (n >> (15 - x / 4)) & 1 != 0 { 9 } else { 10 }
    }

    /// Port of `dispenc_frame()`: one whole frame `n` — HELLO, PALETTE, the pixels in [`CHUNK`]
    /// pieces, FRAME. Every packet goes through `put`; `buf` is [`PACKET_MAX`] bytes of scratch.
    pub fn frame(n: u16, buf: &mut [u8], mut put: impl FnMut(&[u8])) {
        let hello = [W as u8, (W >> 8) as u8, H as u8, (H >> 8) as u8, 0, 4, 3];
        let len = packet(0x01, &hello, &[], buf);
        put(&buf[..len]);
        let len = packet(0x02, &[0], &PALETTE, buf);
        put(&buf[..len]);
        let mut off = 0;
        while off < W * H {
            let head = off.to_le_bytes();
            let head = [head[0], head[1], head[2], head[3], 0];
            let mut px = [0u8; CHUNK as usize];
            for (i, p) in px.iter_mut().enumerate() {
                let o = off + i as u32;
                *p = pixel(o % W, o / W, n);
            }
            let len = packet(0x03, &head, &px, buf);
            put(&buf[..len]);
            off += CHUNK;
        }
        let len = packet(0x04, &n.to_le_bytes(), &[], buf);
        put(&buf[..len]);
    }
}
