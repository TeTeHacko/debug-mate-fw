//! Helpers shared by the pages of the second batch (board, baud, port): LVGL's boxes, `...`
//! cut labels and word wrapping.

use crate::draw::{Border, COL_BORDER, COL_BOX, rounded_rect};
use crate::fb::{Canvas, Rect};
use crate::fonts::Font;
use crate::text::{Align, draw_text};
use core::fmt::Write;
use dm_core::target::FixedStr;

/// Border width of every box (`make_box`).
pub const BORDER_W: i32 = 3;
/// Corner radius of `make_box`.
pub const BOX_RADIUS: i32 = 8;

/// `make_box` + `set_selected`: a 3 px bordered box on `COL_BOX`, the border in `selected` color
/// when given, else `COL_BORDER`.
pub fn draw_box(canvas: &mut Canvas, r: Rect, radius: i32, border: Option<u16>) {
    rounded_rect(
        canvas,
        r,
        radius,
        Some(COL_BOX),
        Some(Border {
            color: border.unwrap_or(COL_BORDER),
            width: BORDER_W,
        }),
    );
}

/// A one-line label `width` wide at (`x`, `y`) whose text ends in `...` when it is wider
/// (`LV_LABEL_LONG_MODE_DOTS`); the line is aligned inside `width`.
#[allow(clippy::too_many_arguments)]
pub fn draw_dots(
    canvas: &mut Canvas,
    font: &Font,
    text: &str,
    (x, y): (i32, i32),
    width: i32,
    align: Align,
    color: u16,
) {
    let saved = canvas.clip();
    canvas.set_clip(Some(
        Rect::new(x, y, width, i32::from(font.line_height)).intersect(saved),
    ));
    let mut cut: FixedStr<96> = FixedStr::new();
    let shown = if font.text_width(text) <= width {
        text
    } else {
        let dots = font.text_width("...");
        let mut used = 0;
        for c in text.chars() {
            let cw = font.text_width(c.encode_utf8(&mut [0; 4]));
            if used + cw + dots > width {
                break;
            }
            let _ = cut.write_char(c);
            used += cw;
        }
        let _ = cut.write_str("...");
        cut.as_str()
    };
    let w = font.text_width(shown);
    let px = match align {
        Align::Left => x,
        Align::Center => x + (width - w) / 2,
        Align::Right => x + width - w,
    };
    draw_text(canvas, font, shown, px, y, color);
    canvas.set_clip(Some(saved));
}

/// LVGL's break opportunities: after a space or one of these punctuation marks.
fn is_break(c: char) -> bool {
    matches!(c, ' ' | ',' | '.' | ';' | ':' | '-' | '_' | ')' | ']' | '}')
}

/// Word wrap at `width` px as LVGL's `LV_LABEL_LONG_MODE_WRAP`: `'\n'` ends a row, a row breaks
/// after the last break character that fits, else inside the word. Calls `row(start, end)` with
/// the byte range of each row (without the `'\n'`).
pub fn wrap_rows(font: &Font, text: &str, width: i32, mut row: impl FnMut(usize, usize)) {
    let mut start = 0;
    while start < text.len() {
        let mut w = 0;
        let mut last_break = None;
        let (mut end, mut next) = (text.len(), text.len());
        for (off, c) in text[start..].char_indices() {
            let idx = start + off;
            if c == '\n' {
                end = idx;
                next = idx + 1;
                break;
            }
            let cw = font.text_width(c.encode_utf8(&mut [0; 4]));
            if w + cw > width && idx > start {
                let at = last_break.unwrap_or(idx);
                end = at;
                next = at;
                break;
            }
            w += cw;
            if is_break(c) {
                last_break = Some(idx + c.len_utf8());
            }
        }
        row(start, end);
        start = next;
    }
}

/// Number of rows [`wrap_rows`] makes of `text`.
#[must_use]
pub fn wrap_count(font: &Font, text: &str, width: i32) -> i32 {
    let mut n = 0;
    wrap_rows(font, text, width, |_, _| n += 1);
    n
}
