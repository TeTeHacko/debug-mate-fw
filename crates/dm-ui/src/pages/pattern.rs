//! The corner calibration pattern (`show_pattern`, `dmctl pattern R [inset]`, long press in the
//! menu, and while the Settings list's corner radius is edited): a red rounded frame of the given radius offset by `inset`, a marker on the arc of each
//! corner (red, green, blue, white), and the value with a hint. The frame outlines exactly the
//! visible area of the enclosure's cut-out when its radius is right. It covers the whole screen
//! and is drawn above the corner mask.

use crate::draw::{
    Anchor, Border, COL_BG, COL_DIM, COL_FG, COL_RED, SCREEN, draw_label, hex, rounded_rect,
};
use crate::fb::{Canvas, HEIGHT, Rect, WIDTH};
use crate::fonts::{MONTSERRAT_14, MONTSERRAT_28};
use crate::text::Align;
use core::fmt::Write;
use dm_core::target::FixedStr;

/// Draws the pattern for corner `radius` and frame `inset`.
pub fn draw(canvas: &mut Canvas, radius: i32, inset: i32) {
    canvas.fill(COL_BG);
    draw_frame(canvas, radius, inset);
    let mut label: FixedStr<48> = FixedStr::new();
    let _ = write!(label, "R={radius} inset={inset}");
    draw_label(
        canvas,
        &MONTSERRAT_28,
        label.as_str(),
        SCREEN,
        Anchor::Center,
        (0, 0),
        Align::Center,
        COL_FG,
    );
    draw_label(
        canvas,
        &MONTSERRAT_14,
        "wheel = radius\nclick = save, hold = cancel",
        SCREEN,
        Anchor::Center,
        (0, 36),
        Align::Center,
        COL_DIM,
    );
}

/// Only the red frame and the corner markers, over whatever the canvas holds (the Settings list
/// while its corner radius is edited).
pub fn draw_frame(canvas: &mut Canvas, radius: i32, inset: i32) {
    let (w, h) = (WIDTH as i32, HEIGHT as i32);
    rounded_rect(
        canvas,
        Rect::new(inset, inset, w - 2 * inset, h - 2 * inset),
        radius,
        None,
        Some(Border {
            color: COL_RED,
            width: 2,
        }),
    );
    let colors = [0xFF0000, 0x00FF00, 0x0000FF, 0xFFFFFF];
    let d = inset + radius - (radius * 707) / 1000; // the arc's point on the corner diagonal
    for (i, c) in colors.into_iter().enumerate() {
        let x = if i & 1 != 0 { w - d - 8 } else { d };
        let y = if i & 2 != 0 { h - d - 8 } else { d };
        canvas.fill_rect(Rect::new(x, y, 8, 8), hex(c));
    }
}
