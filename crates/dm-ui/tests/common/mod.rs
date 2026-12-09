//! Shared helpers of the host tests.
#![allow(dead_code, missing_docs, clippy::many_single_char_names)]

use dm_ui::{Canvas, HEIGHT, Rect, WIDTH};
use std::path::Path;

pub const BG: u16 = 0x0000;
pub const FG: u16 = 0xFFFF;

/// A black screen-sized pixel buffer.
pub fn buffer() -> Vec<u16> {
    vec![BG; WIDTH * HEIGHT]
}

/// The bounding box of all pixels that differ from `bg`, or `None` for a blank canvas.
pub fn ink_bbox(canvas: &Canvas, bg: u16) -> Option<Rect> {
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for y in 0..canvas.height() as i32 {
        for x in 0..canvas.width() as i32 {
            if canvas.get(x, y) != Some(bg) {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    (x0 <= x1).then(|| Rect::new(x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

/// Writes a native-endian RGB565 buffer as an 8-bit RGB PNG.
pub fn write_png(path: &Path, px: &[u16], w: usize, h: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut rgb = Vec::with_capacity(px.len() * 3);
    for &p in px {
        let (r, g, b) = ((p >> 11) & 31, (p >> 5) & 63, p & 31);
        rgb.extend([
            ((r << 3) | (r >> 2)) as u8,
            ((g << 2) | (g >> 4)) as u8,
            ((b << 3) | (b >> 2)) as u8,
        ]);
    }
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&rgb).unwrap();
}

/// The bounding box of the pixels of `canvas` inside `region` that are not black.
pub fn ink_bbox_in(canvas: &Canvas, region: Rect) -> Option<Rect> {
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for y in region.y..region.y + region.h {
        for x in region.x..region.x + region.w {
            if canvas.get(x, y).is_some_and(|p| p != BG) {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    (x0 <= x1).then(|| Rect::new(x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}
