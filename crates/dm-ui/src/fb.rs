//! The framebuffer: a [`Canvas`] over a `&mut [u16]` of RGB565 pixels.
//!
//! Pixels are **native-endian** `u16` values (`rgb565` below, `0xF800` = red) so that blending and
//! comparing them is plain arithmetic. The ST7789 wants the high byte first on the wire and
//! `crates/dm-fw/src/display.rs` keeps its `Frame` in that order (its own `rgb565` returns
//! `v.to_be()`); convert a finished canvas with [`to_wire_order`] (a byte swap of every pixel on a
//! little-endian MCU) right before it is flushed, or render into a scratch buffer and convert
//! while copying.

/// Width of the screen in px (landscape).
pub const WIDTH: usize = 296;
/// Height of the screen in px.
pub const HEIGHT: usize = 240;

/// A native-endian RGB565 value from 8-bit channels.
#[must_use]
pub const fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    ((r as u16 & 0xF8) << 8) | ((g as u16 & 0xFC) << 3) | (b as u16 >> 3)
}

/// Converts native-endian RGB565 pixels to the display's wire order (high byte first), in place.
/// It is its own inverse.
pub fn to_wire_order(px: &mut [u16]) {
    for p in px {
        *p = p.to_be();
    }
}

/// A rectangle in signed pixel coordinates (may lie partly or fully outside the canvas).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub w: i32,
    /// Height.
    pub h: i32,
}

impl Rect {
    /// A rectangle from its position and size.
    #[must_use]
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// The overlap of two rectangles (empty, `w` or `h` = 0, when they do not touch).
    #[must_use]
    pub fn intersect(self, o: Self) -> Self {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.w).min(o.x + o.w);
        let y1 = (self.y + self.h).min(o.y + o.h);
        Self::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }

    /// Whether the point lies inside.
    #[must_use]
    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

/// A drawing surface over a pixel buffer, with an optional clip rectangle.
#[derive(Debug)]
pub struct Canvas<'a> {
    px: &'a mut [u16],
    w: usize,
    h: usize,
    clip: Rect,
}

impl<'a> Canvas<'a> {
    /// A canvas of `w` x `h` over `px`, or `None` if the buffer has a different length.
    #[must_use]
    pub fn new(px: &'a mut [u16], w: usize, h: usize) -> Option<Self> {
        (px.len() == w * h).then(|| Self {
            px,
            w,
            h,
            clip: Rect::new(0, 0, w as i32, h as i32),
        })
    }

    /// A [`WIDTH`] x [`HEIGHT`] canvas over `px`, or `None` if the buffer has a different length.
    #[must_use]
    pub fn screen(px: &'a mut [u16]) -> Option<Self> {
        Self::new(px, WIDTH, HEIGHT)
    }

    /// Width in px.
    #[must_use]
    pub const fn width(&self) -> usize {
        self.w
    }

    /// Height in px.
    #[must_use]
    pub const fn height(&self) -> usize {
        self.h
    }

    /// The whole canvas as a rectangle.
    #[must_use]
    pub const fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.w as i32, self.h as i32)
    }

    /// The current clip rectangle, already limited to the canvas.
    #[must_use]
    pub const fn clip(&self) -> Rect {
        self.clip
    }

    /// Limits drawing to `clip` (intersected with the canvas); `None` lifts the limit.
    pub fn set_clip(&mut self, clip: Option<Rect>) {
        self.clip = clip.map_or(self.bounds(), |c| c.intersect(self.bounds()));
    }

    /// The pixels, row by row.
    #[must_use]
    pub fn pixels(&self) -> &[u16] {
        self.px
    }

    /// The pixels, mutable (e.g. for [`to_wire_order`]).
    pub fn pixels_mut(&mut self) -> &mut [u16] {
        self.px
    }

    /// The pixel at (`x`, `y`); `None` outside of the canvas (the clip does not apply).
    #[must_use]
    pub fn get(&self, x: i32, y: i32) -> Option<u16> {
        self.bounds()
            .contains(x, y)
            .then(|| self.px[y as usize * self.w + x as usize])
    }

    /// Sets a pixel if it is inside the clip rectangle.
    pub fn set(&mut self, x: i32, y: i32, color: u16) {
        if self.clip.contains(x, y) {
            self.px[y as usize * self.w + x as usize] = color;
        }
    }

    /// Blends `color` over the pixel with `alpha` 0 (nothing) ..= 15 (opaque), if inside the clip.
    pub fn blend(&mut self, x: i32, y: i32, color: u16, alpha: u8) {
        if alpha == 0 || !self.clip.contains(x, y) {
            return;
        }
        let p = &mut self.px[y as usize * self.w + x as usize];
        *p = if alpha >= 15 {
            color
        } else {
            mix(*p, color, alpha)
        };
    }

    /// Blends `color` over the pixel with an 8-bit `alpha` (0 = nothing, 255 = opaque), if inside
    /// the clip. The antialiased shapes of [`crate::draw`] use this.
    pub fn blend8(&mut self, x: i32, y: i32, color: u16, alpha: u8) {
        if alpha == 0 || !self.clip.contains(x, y) {
            return;
        }
        let p = &mut self.px[y as usize * self.w + x as usize];
        *p = mix8(*p, color, alpha);
    }

    /// Fills the whole clip rectangle.
    pub fn fill(&mut self, color: u16) {
        let c = self.clip;
        self.fill_rect(c, color);
    }

    /// Fills `r` (within the clip rectangle).
    pub fn fill_rect(&mut self, r: Rect, color: u16) {
        let r = r.intersect(self.clip);
        for y in r.y..r.y + r.h {
            let row = y as usize * self.w;
            self.px[row + r.x as usize..row + (r.x + r.w) as usize].fill(color);
        }
    }
}

/// `bg` * (15 - alpha) + `fg` * alpha, per RGB565 channel, rounded.
fn mix(bg: u16, fg: u16, alpha: u8) -> u16 {
    let a = u32::from(alpha);
    let ch = |shift: u32, mask: u32| {
        let b = (u32::from(bg) >> shift) & mask;
        let f = (u32::from(fg) >> shift) & mask;
        ((b * (15 - a) + f * a + 7) / 15) << shift
    };
    (ch(11, 0x1F) | ch(5, 0x3F) | ch(0, 0x1F)) as u16
}

/// `bg` * (255 - alpha) + `fg` * alpha per RGB565 channel, rounded (`alpha` 0..=255). Public so
/// the shape code can mix two colors without a canvas.
#[must_use]
pub fn mix8(bg: u16, fg: u16, alpha: u8) -> u16 {
    let a = u32::from(alpha);
    let ch = |shift: u32, mask: u32| {
        let b = (u32::from(bg) >> shift) & mask;
        let f = (u32::from(fg) >> shift) & mask;
        ((b * (255 - a) + f * a + 127) / 255) << shift
    };
    (ch(11, 0x1F) | ch(5, 0x3F) | ch(0, 0x1F)) as u16
}

/// The rows of `cur` that differ from `prev` (both `width` px wide), as bands `[y0, y1)` into
/// `out`; returns how many. Bands closer than `gap` rows are merged (one transfer instead of
/// two), and when `out` is full the last band grows to cover the rest. The UI sends only these to
/// the display: LVGL (the C firmware) redraws only what changed, and resending the whole frame
/// every tick cost the Rust firmware ~8 mA (measured on HW).
pub fn changed_rows(
    prev: &[u16],
    cur: &[u16],
    width: usize,
    gap: usize,
    out: &mut [(usize, usize)],
) -> usize {
    let rows = cur.len().min(prev.len()) / width.max(1);
    let mut n: usize = 0;
    for y in 0..rows {
        let r = y * width..(y + 1) * width;
        if prev[r.clone()] == cur[r] {
            continue;
        }
        if n > 0 && (y < out[n - 1].1 + gap || n == out.len()) {
            out[n - 1].1 = y + 1;
        } else if n < out.len() {
            out[n] = (y, y + 1);
            n += 1;
        }
    }
    n
}

/// The horizontal bounds of changes in a band of whole rows.
/// A band containing no changes returns an empty range.
#[must_use]
pub fn changed_columns(prev: &[u16], cur: &[u16], width: usize) -> core::ops::Range<usize> {
    if width == 0 {
        return 0..0;
    }
    let mut left = width;
    let mut right = 0;
    for (prev, cur) in prev.chunks_exact(width).zip(cur.chunks_exact(width)) {
        if let Some(x) = prev[..left]
            .iter()
            .zip(&cur[..left])
            .position(|(a, b)| a != b)
        {
            left = x;
        }
        if let Some(x) = prev[right..]
            .iter()
            .zip(&cur[right..])
            .rposition(|(a, b)| a != b)
        {
            right += x + 1;
        }
    }
    left.min(right)..right
}
