//! The port's display view (`dispview_render` in `main/dispview.c`): the board's picture in the
//! Mate display protocol, scaled to the screen with [`dm_core::display::fit_rounded`]. The
//! frame lives in the firmware's own buffers; [`FrameSource`] lets it hand them over without a
//! copy.

use crate::draw::COL_BG;
use crate::fb::Canvas;
use dm_core::display::{Screen, fit_rounded};

/// A frame to show: a picture of `size()` pixels at a display aspect, read pixel by pixel as
/// RGB565.
pub trait FrameSource {
    /// Width and height in pixels (non-zero).
    fn size(&self) -> (u16, u16);
    /// Pixel aspect `(w, h)`; `(0, 0)` = square pixels (`Screen::aspect_w` / `aspect_h`).
    fn aspect(&self) -> (u8, u8);
    /// The pixel at (`x`, `y`), inside `size()`.
    fn pixel(&self, x: usize, y: usize) -> u16;
    /// Writes the picture to a destination of the same size, if supported.
    fn copy_native(&self, _dst: &mut [u16]) -> bool {
        false
    }
}

/// A plain RGB565 picture (row-major, `w` x `h`).
#[derive(Clone, Copy, Debug)]
pub struct Rgb565Frame<'a> {
    /// The pixels, at least `w * h`.
    pub px: &'a [u16],
    /// Width.
    pub w: u16,
    /// Height.
    pub h: u16,
    /// Pixel aspect, `(0, 0)` = square.
    pub aspect: (u8, u8),
}

impl FrameSource for Rgb565Frame<'_> {
    fn size(&self) -> (u16, u16) {
        (self.w, self.h)
    }
    fn aspect(&self) -> (u8, u8) {
        self.aspect
    }
    fn pixel(&self, x: usize, y: usize) -> u16 {
        self.px[y * usize::from(self.w) + x]
    }

    fn copy_native(&self, dst: &mut [u16]) -> bool {
        dst.copy_from_slice(&self.px[..dst.len()]);
        true
    }
}

impl<B: AsRef<[u8]> + AsMut<[u8]>> FrameSource for Screen<B> {
    fn size(&self) -> (u16, u16) {
        (self.w, self.h)
    }
    fn aspect(&self) -> (u8, u8) {
        (self.aspect_w, self.aspect_h)
    }
    fn pixel(&self, x: usize, y: usize) -> u16 {
        self.shown_pal[usize::from(self.shown()[y * usize::from(self.w) + x])]
    }

    fn copy_native(&self, dst: &mut [u16]) -> bool {
        let pal = &self.shown_pal;
        for (color, &index) in dst.iter_mut().zip(self.shown()) {
            *color = pal[usize::from(index)];
        }
        true
    }
}

/// Clears the canvas and draws `src` scaled (nearest, like `dm_disp_scale565`) to the largest
/// size that keeps its aspect and lies inside the canvas, centered. With `corner_r > 0` the
/// four corners of the picture must also lie inside the enclosure's rounded cut-out (the
/// "inside" fit; 0 = "fill"). Returns the size drawn.
pub fn draw_frame(canvas: &mut Canvas, src: &dyn FrameSource, corner_r: i32) -> (i32, i32) {
    let (w, h) = src.size();
    if w == 0 || h == 0 {
        canvas.fill(COL_BG);
        return (0, 0);
    }
    let (aw, ah) = src.aspect();
    let (cw, ch) = (canvas.width() as i32, canvas.height() as i32);
    let (ow, oh) = fit_rounded(w, h, aw, ah, cw, ch, corner_r);
    if (ow, oh) == (cw, ch)
        && (ow, oh) == (i32::from(w), i32::from(h))
        && canvas.clip() == canvas.bounds()
        && src.copy_native(canvas.pixels_mut())
    {
        return (ow, oh);
    }
    canvas.fill(COL_BG);
    let (x0, y0) = ((cw - ow) / 2, (ch - oh) / 2);
    let sx_step = (u32::from(w) << 16) / ow as u32;
    for y in 0..oh {
        let sy = (y as u32).wrapping_mul(u32::from(h)) / oh as u32;
        let mut sx = 0u32;
        for x in 0..ow {
            let sxi = ((sx >> 16) as usize).min(usize::from(w) - 1);
            canvas.set(
                x0 + x,
                y0 + y,
                src.pixel(sxi, (sy as usize).min(usize::from(h) - 1)),
            );
            sx = sx.wrapping_add(sx_step);
        }
    }
    (ow, oh)
}
