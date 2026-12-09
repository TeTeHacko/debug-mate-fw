//! A stand-in for pages that are not ported yet: only their title, centered in their color.

use crate::draw::{Anchor, COL_BG, SCREEN, draw_label};
use crate::fb::Canvas;
use crate::fonts::MONTSERRAT_28;
use crate::text::Align;

/// Clears the screen and writes `title` in `color` in the middle of it.
pub fn draw(canvas: &mut Canvas, title: &str, color: u16) {
    canvas.fill(COL_BG);
    draw_label(
        canvas,
        &MONTSERRAT_28,
        title,
        SCREEN,
        Anchor::Center,
        (0, 0),
        Align::Center,
        color,
    );
}
