//! Text drawing: glyphs alpha-blended (4 bpp) over whatever the canvas already shows.
//!
//! Positions are the top-left of the text line (the line is `line_height` px tall; the baseline is
//! `base_line` px above its bottom), as in LVGL. Drawing is limited by the canvas bounds and its
//! clip rectangle ([`Canvas::set_clip`]).

use crate::fb::{Canvas, Rect};
use crate::fonts::Font;

/// Horizontal alignment of text inside a box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    /// Text starts at the box's left edge.
    Left,
    /// Text is centered (an odd leftover pixel goes to the right).
    Center,
    /// Text ends at the box's right edge.
    Right,
}

/// Draws `text` with its line's top-left corner at (`x`, `y`) in `color`. Characters the font
/// lacks show as `'?'`. Returns the width drawn in px ([`Font::text_width`]).
pub fn draw_text(canvas: &mut Canvas, font: &Font, text: &str, x: i32, y: i32, color: u16) -> i32 {
    let mut pen = x;
    let top = y + i32::from(font.line_height) - i32::from(font.base_line);
    for c in text.chars() {
        let g = font.glyph_or_fallback(c);
        let (adv, ofs) = font.advance_of(c, g);
        let gx = pen + ofs;
        let gy = top - i32::from(g.ofs_y) - i32::from(g.box_h);
        let visible =
            Rect::new(gx, gy, i32::from(g.box_w), i32::from(g.box_h)).intersect(canvas.clip());
        for py in visible.y..visible.y + visible.h {
            for px in visible.x..visible.x + visible.w {
                let a = font.alpha(g, (px - gx) as u32, (py - gy) as u32);
                canvas.blend(px, py, color, a);
            }
        }
        pen += adv;
    }
    pen - x
}

/// Draws `text` aligned horizontally inside `area`, its line's top at `area.y`. Text wider than
/// the box is cut off at the box's edges (and keeps the alignment's anchor: left edge for
/// [`Align::Left`], right edge for [`Align::Right`], the middle for [`Align::Center`]).
pub fn draw_text_aligned(
    canvas: &mut Canvas,
    font: &Font,
    text: &str,
    area: Rect,
    align: Align,
    color: u16,
) {
    let width = font.text_width(text);
    let x = match align {
        Align::Left => area.x,
        Align::Center => area.x + (area.w - width) / 2,
        Align::Right => area.x + area.w - width,
    };
    let saved = canvas.clip();
    canvas.set_clip(Some(area.intersect(saved)));
    draw_text(canvas, font, text, x, area.y, color);
    canvas.set_clip(Some(saved));
}
