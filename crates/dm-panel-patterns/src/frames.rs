//! Palette-indexed framebuffer, drawing primitives and change-rectangle tracking.
//!
//! A [`Canvas`] borrows a caller-supplied buffer of [`PIXELS`] palette indices (296 x 240).
//! It keeps the previous frame in place and compares every write with the old pixel, so after
//! rendering a frame [`DirtyRects`] contains only the areas whose pixels actually changed.

use crate::strings::ENC_KEY;

/// Panel width in pixels.
pub const WIDTH: usize = 296;
/// Panel height in pixels.
pub const HEIGHT: usize = 240;
/// Number of pixels in a framebuffer.
pub const PIXELS: usize = WIDTH * HEIGHT;
/// Radius of the rounded enclosure cut-out in pixels (the default of an uncalibrated unit).
pub const CORNER_RADIUS: i32 = 64;
/// The largest corner radius the layouts are made for: tallies, labels and fields stay inside
/// a cut-out of this radius (calibrated units measure 64 to 80 pixels).
pub const SAFE_RADIUS: i32 = 80;

/// Whether (`x`, `y`) lies inside the panel's cut-out with corners of `radius`.
#[must_use]
pub const fn inside_cutout(x: i32, y: i32, radius: i32) -> bool {
    if x < 0 || y < 0 || x >= WIDTH as i32 || y >= HEIGHT as i32 {
        return false;
    }
    let dx = if x < radius {
        radius - x
    } else if x >= WIDTH as i32 - radius {
        x - (WIDTH as i32 - 1 - radius)
    } else {
        return true;
    };
    let dy = if y < radius {
        radius - y
    } else if y >= HEIGHT as i32 - radius {
        y - (HEIGHT as i32 - 1 - radius)
    } else {
        return true;
    };
    // pixel centres: (2d - 1)^2 compares the distance from the arc's centre in half pixels
    let (hx, hy) = (2 * dx - 1, 2 * dy - 1);
    hx * hx + hy * hy <= 4 * radius * radius
}

/// Number of palette entries.
pub const PALETTE_ENTRIES: usize = 10;
/// The ten-colour palette, RGB triples (`0..=255` per channel).
pub const PALETTE: [u8; PALETTE_ENTRIES * 3] = [
    0, 0, 0, // 0
    255, 255, 255, // 1
    96, 96, 96, // 2
    255, 0, 0, // 3
    0, 200, 0, // 4
    0, 64, 255, // 5
    255, 220, 0, // 6
    0, 220, 220, // 7
    220, 0, 220, // 8
    255, 140, 0, // 9
];

/// Palette index for black.
pub const BLACK: u8 = 0;
/// Palette index for white.
pub const WHITE: u8 = 1;
/// Palette index for grey.
pub const GREY: u8 = 2;
/// Palette index for red.
pub const RED: u8 = 3;
/// Palette index for green.
pub const GREEN: u8 = 4;
/// Palette index for blue.
pub const BLUE: u8 = 5;
/// Palette index for yellow.
pub const YELLOW: u8 = 6;
/// Palette index for cyan.
pub const CYAN: u8 = 7;
/// Palette index for magenta.
pub const MAGENTA: u8 = 8;
/// Palette index for orange.
pub const ORANGE: u8 = 9;

/// The RGB bytes of a palette entry; black outside the palette.
#[must_use]
pub const fn palette_rgb(index: u8) -> [u8; 3] {
    let i = index as usize;
    if i < PALETTE_ENTRIES {
        [PALETTE[i * 3], PALETTE[i * 3 + 1], PALETTE[i * 3 + 2]]
    } else {
        [0, 0, 0]
    }
}

/// A rectangle in signed pixel coordinates (may lie partly or fully outside the panel).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width; zero means empty.
    pub w: i32,
    /// Height; zero means empty.
    pub h: i32,
}

impl Rect {
    /// A rectangle from its position and size.
    #[must_use]
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// An empty rectangle.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        }
    }

    /// Whether the rectangle contains no pixels.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// The right edge (exclusive).
    #[must_use]
    pub const fn right(&self) -> i32 {
        self.x + self.w
    }

    /// The bottom edge (exclusive).
    #[must_use]
    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }

    /// The overlap of two rectangles (empty when they do not overlap).
    #[must_use]
    pub fn intersect(self, other: Self) -> Self {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        Self::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }

    /// The smallest rectangle containing both.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        Self::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Whether the rectangles overlap or touch.
    #[must_use]
    pub fn touches(self, other: Self) -> bool {
        self.x <= other.right()
            && other.x <= self.right()
            && self.y <= other.bottom()
            && other.y <= self.bottom()
    }

    /// The intersection with the panel, possibly empty.
    #[must_use]
    pub fn clipped(self) -> Self {
        self.intersect(Self::new(0, 0, WIDTH as i32, HEIGHT as i32))
    }
}

/// Maximum number of separate rectangles kept before the tracker falls back to the whole panel.
pub const MAX_DIRTY_RECTS: usize = 64;

/// The areas of the panel that changed while drawing.
///
/// Rectangles that overlap or touch are merged as they are added. If more than
/// [`MAX_DIRTY_RECTS`] separate areas appear, the tracker reports the whole panel.
#[derive(Clone, Copy, Debug)]
pub struct DirtyRects {
    rects: [Rect; MAX_DIRTY_RECTS],
    len: usize,
    full: bool,
}

impl DirtyRects {
    /// An empty set.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            rects: [Rect::empty(); MAX_DIRTY_RECTS],
            len: 0,
            full: false,
        }
    }

    /// Whether no pixel changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of rectangles in [`Self::rects`].
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the tracker fell back to the whole panel.
    #[must_use]
    pub fn covers_whole_panel(&self) -> bool {
        self.full
    }

    /// The rectangles, in no particular order.
    #[must_use]
    pub fn rects(&self) -> &[Rect] {
        &self.rects[..self.len]
    }

    /// The rectangles, in no particular order.
    pub fn iter(&self) -> impl Iterator<Item = &Rect> {
        self.rects().iter()
    }

    /// Empties the set.
    pub fn clear(&mut self) {
        self.len = 0;
        self.full = false;
    }

    /// The areas where two frames differ.
    #[must_use]
    pub fn diff(prev: &[u8], next: &[u8]) -> Self {
        let mut dirty = Self::new();
        if prev.len() != PIXELS || next.len() != PIXELS {
            return dirty;
        }
        for y in 0..HEIGHT {
            let row = y * WIDTH;
            let mut x = 0;
            while x < WIDTH {
                if prev[row + x] == next[row + x] {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < WIDTH && prev[row + x] != next[row + x] {
                    x += 1;
                }
                dirty.add(Rect::new(start as i32, y as i32, (x - start) as i32, 1));
            }
        }
        dirty
    }

    /// Adds an area, merging it with any rectangle it overlaps or touches.
    pub fn add(&mut self, rect: Rect) {
        let mut cur = rect.clipped();
        if cur.is_empty() || self.full {
            return;
        }
        let mut i = 0;
        while i < self.len {
            if self.rects[i].touches(cur) {
                cur = self.rects[i].union(cur);
                self.len -= 1;
                self.rects[i] = self.rects[self.len];
                i = 0;
            } else {
                i += 1;
            }
        }
        if self.len == MAX_DIRTY_RECTS {
            self.rects[0] = Rect::new(0, 0, WIDTH as i32, HEIGHT as i32);
            self.len = 1;
            self.full = true;
            return;
        }
        self.rects[self.len] = cur;
        self.len += 1;
    }
}

impl Default for DirtyRects {
    fn default() -> Self {
        Self::new()
    }
}

/// A drawing surface over a caller-supplied palette-indexed framebuffer.
///
/// The canvas also borrows the previously shown frame. [`Canvas::finish`] compares the finished
/// framebuffer with it and returns the changed rectangles, so hosts only have to transmit the
/// areas whose pixels actually differ.
pub struct Canvas<'a> {
    px: &'a mut [u8],
    prev: &'a [u8],
}

impl<'a> Canvas<'a> {
    /// A canvas over `px` compared with the previously shown `prev`.
    ///
    /// Returns `None` when either buffer is not [`PIXELS`] bytes long.
    #[must_use]
    pub fn new(px: &'a mut [u8], prev: &'a [u8]) -> Option<Self> {
        (px.len() == PIXELS && prev.len() == PIXELS).then_some(Self { px, prev })
    }

    /// The current pixels.
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        self.px
    }

    /// Consumes the canvas and returns the areas that differ from the previous frame.
    #[must_use]
    pub fn finish(self) -> DirtyRects {
        DirtyRects::diff(self.prev, self.px)
    }

    /// The pixel at (`x`, `y`); black outside the panel.
    #[must_use]
    pub fn pixel_at(&self, x: i32, y: i32) -> u8 {
        if x < 0 || y < 0 || x >= WIDTH as i32 || y >= HEIGHT as i32 {
            return BLACK;
        }
        self.px[y as usize * WIDTH + x as usize]
    }

    /// Fills a rectangle, clipping it to the panel.
    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u8) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(WIDTH as i32);
        let y1 = (y + h).min(HEIGHT as i32);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for yy in y0..y1 {
            let row = yy as usize * WIDTH;
            self.px[row + x0 as usize..row + x1 as usize].fill(color);
        }
    }

    /// Fills the whole panel.
    pub fn clear(&mut self, color: u8) {
        self.fill_rect(0, 0, WIDTH as i32, HEIGHT as i32, color);
    }

    /// Sets one pixel.
    pub fn pixel(&mut self, x: i32, y: i32, color: u8) {
        if x < 0 || y < 0 || x >= WIDTH as i32 || y >= HEIGHT as i32 {
            return;
        }
        let at = y as usize * WIDTH + x as usize;
        self.px[at] = color;
    }

    /// Draws a rectangle outline inside the given bounds.
    pub fn rect_outline(&mut self, x: i32, y: i32, w: i32, h: i32, color: u8) {
        if w <= 0 || h <= 0 {
            return;
        }
        self.fill_rect(x, y, w, 1, color);
        self.fill_rect(x, y + h - 1, w, 1, color);
        self.fill_rect(x, y, 1, h, color);
        self.fill_rect(x + w - 1, y, 1, h, color);
    }

    /// Draws a line with Bresenham's algorithm.
    pub fn line(&mut self, mut x0: i32, mut y0: i32, x1: i32, y1: i32, color: u8) {
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            self.pixel(x0, y0, color);
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    /// Draws a filled run for each set bit of one glyph row, at `scale`.
    fn draw_glyph(&mut self, x: i32, y: i32, scale: i32, color: u8, gl: [u8; 5]) {
        for r in 0..7i32 {
            let mut mask = 0u8;
            for (c, &col) in gl.iter().enumerate() {
                if col & (1 << r) != 0 {
                    mask |= 1 << c;
                }
            }
            let mut c = 0i32;
            while c < 5 {
                if mask & (1 << c) == 0 {
                    c += 1;
                    continue;
                }
                let start = c;
                while c < 5 && mask & (1 << c) != 0 {
                    c += 1;
                }
                self.fill_rect(
                    x + start * scale,
                    y + r * scale,
                    (c - start) * scale,
                    scale,
                    color,
                );
            }
        }
    }

    /// Width in pixels of `text` drawn at `scale`.
    #[must_use]
    pub fn text_width(text: &[u8], scale: i32) -> i32 {
        let n = text.len() as i32;
        if n == 0 {
            0
        } else {
            n * 5 * scale + (n - 1) * scale
        }
    }

    /// Draws uppercase ASCII text (`' '..='Z'`) with the built-in 5x7 font.
    pub fn draw_text(&mut self, mut x: i32, y: i32, scale: i32, color: u8, text: &[u8]) {
        for &ch in text {
            let idx = if (b' '..=b'Z').contains(&ch) {
                usize::from(ch - b' ')
            } else {
                0
            };
            self.draw_glyph(x, y, scale, color, FONT[idx]);
            x += 6 * scale;
        }
    }

    /// Draws an XOR-encoded uppercase string.
    pub(crate) fn draw_encoded(
        &mut self,
        mut x: i32,
        y: i32,
        scale: i32,
        color: u8,
        encoded: &[u8],
    ) {
        for &b in encoded {
            let ch = b ^ ENC_KEY;
            let idx = if (b' '..=b'Z').contains(&ch) {
                usize::from(ch - b' ')
            } else {
                0
            };
            self.draw_glyph(x, y, scale, color, FONT[idx]);
            x += 6 * scale;
        }
    }

    /// Draws an XOR-encoded string horizontally centred on the panel.
    pub(crate) fn draw_encoded_center(&mut self, y: i32, scale: i32, color: u8, encoded: &[u8]) {
        let x = (WIDTH as i32 - Self::text_width(encoded, scale)) / 2;
        self.draw_encoded(x, y, scale, color, encoded);
    }

    /// Formats an unsigned decimal value into `buf` starting at `len`.
    pub(crate) fn append_u32(buf: &mut [u8], mut len: usize, mut v: u32) -> usize {
        let mut tmp = [0u8; 10];
        let mut n = 0;
        loop {
            tmp[n] = b'0' + (v % 10) as u8;
            n += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        while n > 0 {
            n -= 1;
            buf[len] = tmp[n];
            len += 1;
        }
        len
    }

    /// Draws an unsigned decimal value.
    pub(crate) fn draw_uint(&mut self, x: i32, y: i32, scale: i32, color: u8, v: u32) {
        let mut buf = [0u8; 12];
        let len = Self::append_u32(&mut buf, 0, v);
        self.draw_text(x, y, scale, color, &buf[..len]);
    }

    /// Draws an unsigned decimal value centred on `cx`.
    pub(crate) fn draw_uint_center(&mut self, cx: i32, y: i32, scale: i32, color: u8, v: u32) {
        let mut buf = [0u8; 12];
        let len = Self::append_u32(&mut buf, 0, v);
        let x = cx - Self::text_width(&buf[..len], scale) / 2;
        self.draw_text(x, y, scale, color, &buf[..len]);
    }

    /// Draws an XOR-encoded label followed by an unsigned decimal value, centred on the panel.
    pub(crate) fn draw_encoded_u32_center(
        &mut self,
        y: i32,
        scale: i32,
        color: u8,
        encoded_label: &[u8],
        value: u32,
    ) {
        let mut buf = [0u8; 32];
        let l = encoded_label.len().min(buf.len());
        for (out, &b) in buf.iter_mut().zip(&encoded_label[..l]) {
            *out = b ^ ENC_KEY;
        }
        let len = Self::append_u32(&mut buf, l, value);
        let x = (WIDTH as i32 - Self::text_width(&buf[..len], scale)) / 2;
        self.draw_text(x, y, scale, color, &buf[..len]);
    }

    /// Draws an XOR-encoded label followed by decimal digits at (`x`, `y`), returning the
    /// right edge.
    pub(crate) fn draw_encoded_u32(
        &mut self,
        (x, y): (i32, i32),
        scale: i32,
        color: u8,
        encoded_label: &[u8],
        value: u32,
    ) -> i32 {
        let mut buf = [0u8; 32];
        let l = encoded_label.len().min(buf.len());
        for (out, &b) in buf.iter_mut().zip(&encoded_label[..l]) {
            *out = b ^ ENC_KEY;
        }
        let len = Self::append_u32(&mut buf, l, value);
        self.draw_text(x, y, scale, color, &buf[..len]);
        x + Self::text_width(&buf[..len], scale)
    }

    /// Draws an XOR-encoded label followed by decimal digits, right-aligned at `right`.
    pub(crate) fn draw_encoded_u32_right(
        &mut self,
        right: i32,
        y: i32,
        scale: i32,
        color: u8,
        encoded_label: &[u8],
        value: u32,
    ) {
        let mut buf = [0u8; 32];
        let l = encoded_label.len().min(buf.len());
        for (out, &b) in buf.iter_mut().zip(&encoded_label[..l]) {
            *out = b ^ ENC_KEY;
        }
        let len = Self::append_u32(&mut buf, l, value);
        let x = right - Self::text_width(&buf[..len], scale);
        self.draw_text(x, y, scale, color, &buf[..len]);
    }

    /// Blacks out the rounded corners of the enclosure cut-out.
    pub fn mask_rounded(&mut self, radius: i32) {
        if radius <= 0 {
            return;
        }
        let mut x = radius;
        let r2 = radius * radius;
        for y in 0..radius {
            let dy = radius - y;
            while x > 0 {
                let dx = radius - (x - 1);
                if dx * dx + dy * dy > r2 {
                    break;
                }
                x -= 1;
            }
            let yb = HEIGHT as i32 - 1 - y;
            self.fill_rect(0, y, x, 1, BLACK);
            self.fill_rect(WIDTH as i32 - x, y, x, 1, BLACK);
            self.fill_rect(0, yb, x, 1, BLACK);
            self.fill_rect(WIDTH as i32 - x, yb, x, 1, BLACK);
        }
    }
}

/* 5x7 font, columns top-to-bottom bit 0..6, ASCII 32..90 (' ' .. 'Z'). */
const FONT: [[u8; 5]; 59] = [
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x5f, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x08, 0x08, 0x08, 0x08, 0x08],
    [0x00, 0x00, 0x60, 0x60, 0x00],
    [0x40, 0x30, 0x08, 0x06, 0x01],
    [0x3e, 0x51, 0x49, 0x45, 0x3e],
    [0x00, 0x42, 0x7f, 0x40, 0x00],
    [0x42, 0x61, 0x51, 0x49, 0x46],
    [0x41, 0x49, 0x49, 0x49, 0x36],
    [0x18, 0x14, 0x12, 0x7f, 0x10],
    [0x27, 0x45, 0x45, 0x45, 0x39],
    [0x3e, 0x49, 0x49, 0x49, 0x30],
    [0x01, 0x71, 0x09, 0x05, 0x03],
    [0x36, 0x49, 0x49, 0x49, 0x36],
    [0x06, 0x49, 0x49, 0x49, 0x3e],
    [0x00, 0x00, 0x36, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x02, 0x01, 0x51, 0x09, 0x06],
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x7e, 0x09, 0x09, 0x09, 0x7e],
    [0x7f, 0x49, 0x49, 0x49, 0x36],
    [0x3e, 0x41, 0x41, 0x41, 0x22],
    [0x7f, 0x41, 0x41, 0x41, 0x3e],
    [0x7f, 0x49, 0x49, 0x49, 0x41],
    [0x7f, 0x09, 0x09, 0x09, 0x01],
    [0x3e, 0x41, 0x49, 0x49, 0x3a],
    [0x7f, 0x08, 0x08, 0x08, 0x7f],
    [0x41, 0x41, 0x7f, 0x41, 0x41],
    [0x20, 0x40, 0x41, 0x3f, 0x01],
    [0x7f, 0x08, 0x14, 0x22, 0x41],
    [0x7f, 0x40, 0x40, 0x40, 0x40],
    [0x7f, 0x02, 0x0c, 0x02, 0x7f],
    [0x7f, 0x02, 0x0c, 0x10, 0x7f],
    [0x3e, 0x41, 0x41, 0x41, 0x3e],
    [0x7f, 0x09, 0x09, 0x09, 0x06],
    [0x3e, 0x41, 0x51, 0x21, 0x5e],
    [0x7f, 0x09, 0x19, 0x29, 0x46],
    [0x26, 0x49, 0x49, 0x49, 0x32],
    [0x01, 0x01, 0x7f, 0x01, 0x01],
    [0x3f, 0x40, 0x40, 0x40, 0x3f],
    [0x1f, 0x20, 0x40, 0x20, 0x1f],
    [0x7f, 0x20, 0x18, 0x20, 0x7f],
    [0x63, 0x14, 0x08, 0x14, 0x63],
    [0x03, 0x04, 0x78, 0x04, 0x03],
    [0x61, 0x51, 0x49, 0x45, 0x43],
];

#[cfg(test)]
mod tests {
    use super::*;

    fn rects_cover(dirty: &DirtyRects, prev: &[u8], next: &[u8]) -> bool {
        for (i, (&a, &b)) in prev.iter().zip(next).enumerate() {
            if a == b {
                continue;
            }
            let x = (i % WIDTH) as i32;
            let y = (i / WIDTH) as i32;
            let inside = dirty
                .rects()
                .iter()
                .any(|r| x >= r.x && x < r.right() && y >= r.y && y < r.bottom());
            if !inside {
                return false;
            }
        }
        true
    }

    #[test]
    fn rect_geometry() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 10, 10);
        assert_eq!(a.intersect(b), Rect::new(5, 5, 5, 5));
        assert_eq!(a.union(b), Rect::new(0, 0, 15, 15));
        assert!(a.touches(Rect::new(10, 0, 5, 10)));
        assert!(!a.touches(Rect::new(11, 0, 5, 10)));
        assert!(Rect::new(-5, -5, 2, 2).clipped().is_empty());
        assert_eq!(Rect::new(-5, -5, 10, 10).clipped(), Rect::new(0, 0, 5, 5));
        assert!(Rect::empty().is_empty());
    }

    #[test]
    fn diff_reports_only_changed_areas() {
        let mut prev = [0u8; PIXELS];
        let mut next = [0u8; PIXELS];
        let d = DirtyRects::diff(&prev, &next);
        assert!(d.is_empty());
        assert_eq!(d.rects(), []);

        next[10 * WIDTH + 20] = 3;
        next[10 * WIDTH + 21] = 4;
        let d = DirtyRects::diff(&prev, &next);
        assert_eq!(d.rects(), &[Rect::new(20, 10, 2, 1)]);
        assert!(rects_cover(&d, &prev, &next));

        prev[10 * WIDTH + 20] = 3;
        prev[10 * WIDTH + 21] = 4;
        let d = DirtyRects::diff(&prev, &next);
        assert!(d.is_empty());
    }

    #[test]
    fn disjoint_changes_stay_separate_and_touching_merge() {
        let prev = [0u8; PIXELS];
        let mut next = [0u8; PIXELS];
        next[10 * WIDTH + 20] = 1;
        next[100 * WIDTH + 200] = 1;
        let d = DirtyRects::diff(&prev, &next);
        assert_eq!(d.len(), 2);
        assert!(rects_cover(&d, &prev, &next));

        let mut next = [0u8; PIXELS];
        next[10 * WIDTH + 20] = 1;
        next[10 * WIDTH + 21] = 1;
        next[10 * WIDTH + 22] = 1;
        let d = DirtyRects::diff(&prev, &next);
        assert_eq!(d.rects(), &[Rect::new(20, 10, 3, 1)]);
    }

    #[test]
    fn overflow_falls_back_to_whole_panel() {
        let mut prev = [0u8; PIXELS];
        let mut next = [0u8; PIXELS];
        for i in 0..(MAX_DIRTY_RECTS + 10) {
            let x = (i % 13) * 22 + 1;
            let y = (i / 13) * 30 + 1;
            if x < WIDTH && y < HEIGHT {
                next[y * WIDTH + x] = 1;
            }
        }
        let d = DirtyRects::diff(&prev, &next);
        assert_eq!(d.len(), 1);
        assert!(d.covers_whole_panel());
        assert_eq!(d.rects()[0], Rect::new(0, 0, WIDTH as i32, HEIGHT as i32));
        assert!(rects_cover(&d, &prev, &next));
        prev[0] = 0;
        assert!(rects_cover(&d, &prev, &next));
    }

    #[test]
    fn canvas_draws_clipped_and_compares_with_previous_frame() {
        let mut fb = [0u8; PIXELS];
        let mut prim = fb;
        let prev = [0u8; PIXELS];
        let d = {
            let mut c = Canvas::new(&mut prim, &prev).unwrap();
            c.fill_rect(-5, -5, 10, 10, WHITE);
            c.pixel(WIDTH as i32, 0, RED);
            c.rect_outline(100, 100, 20, 10, YELLOW);
            c.line(50, 50, 60, 60, CYAN);
            c.draw_text(30, 30, 2, WHITE, b"AB1");
            c.mask_rounded(CORNER_RADIUS);
            c.finish()
        };
        assert_eq!(prim[50 * WIDTH + 50], CYAN);
        assert_eq!(prim[60 * WIDTH + 60], CYAN);
        assert_eq!(prim[0], BLACK);
        assert_eq!(prim[100 * WIDTH + 100], YELLOW);
        assert!(rects_cover(&d, &prev, &prim));

        let mut c = Canvas::new(&mut fb, &prev).unwrap();
        assert_eq!(c.pixels()[0], 0);
        c.fill_rect(0, 0, 0, 0, WHITE);
        assert_eq!(c.pixel_at(-1, 0), BLACK);
        assert_eq!(c.pixel_at(0, 0), BLACK);
        let d = c.finish();
        assert!(d.is_empty());
    }

    #[test]
    fn canvas_rejects_wrong_buffer_lengths() {
        let mut short = [0u8; 10];
        let ok = [0u8; PIXELS];
        assert!(Canvas::new(&mut short, &ok).is_none());
        let mut full = [0u8; PIXELS];
        assert!(Canvas::new(&mut full, &ok[..10]).is_none());
    }

    #[test]
    fn text_width_matches_glyph_advance() {
        assert_eq!(Canvas::text_width(b"", 3), 0);
        assert_eq!(Canvas::text_width(b"A", 2), 10);
        assert_eq!(Canvas::text_width(b"AB", 2), 22);
    }

    #[test]
    fn palette_entries() {
        assert_eq!(palette_rgb(0), [0, 0, 0]);
        assert_eq!(palette_rgb(1), [255, 255, 255]);
        assert_eq!(palette_rgb(9), [255, 140, 0]);
        assert_eq!(palette_rgb(200), [0, 0, 0]);
        assert_eq!(PALETTE.len(), PALETTE_ENTRIES * 3);
    }
}
