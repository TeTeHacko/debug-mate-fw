//! Drawing primitives of the UI's look (`main/ui.c` in LVGL terms), reusable by every page.
//!
//! * **Colors**: the `COL_*` constants are `lv_color_hex` values from `ui.c`.
//! * **Shapes**: [`rounded_rect`] (LVGL's box: fill, border drawn inside, radius, antialiased
//!   corners), [`corner_mask`], [`line_aa`] / [`polyline_aa`] (round caps, any width),
//!   [`hline`] / [`vline`] / [`dotted_hline`], [`fill_ellipse`], and the status [`Icon`]s.
//! * **Layout**: [`place`] is `lv_obj_align` (an [`Anchor`] inside a parent rectangle plus an
//!   offset), and [`draw_label`] / [`draw_rich_label`] / [`draw_label_in`] are LVGL labels: lines
//!   split at `'\n'`, the label as wide as its widest line, every line aligned inside it by
//!   [`Align`]. `draw_rich_label` takes lines of colored spans (LVGL's `#rrggbb text#` recolor).
//!
//! Coordinates are the screen's, signed, and may lie outside it (drawing is clipped). Shapes
//! blend with an 8-bit coverage ([`Canvas::blend8`]), so edges are antialiased over whatever is
//! already on the canvas.

use crate::fb::{Canvas, Rect, mix8, rgb565};
use crate::fonts::Font;
use crate::text::{Align, draw_text};

/// The color of a `0xRRGGBB` value (`lv_color_hex`).
#[must_use]
pub const fn hex(rgb: u32) -> u16 {
    rgb565((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// Screen background (`COL_BG`).
pub const COL_BG: u16 = hex(0x000000);
/// Main text (`COL_FG`).
pub const COL_FG: u16 = hex(0xFFFFFF);
/// Dimmed text (`COL_DIM`).
pub const COL_DIM: u16 = hex(0x808080);
/// Stock highlight, the baud / SWD color (`COL_ACCENT`).
pub const COL_ACCENT: u16 = hex(0xACE62F);
/// UART / port color (`COL_UART`).
pub const COL_UART: u16 = hex(0x2FE6AC);
/// Power color (`COL_POWER`).
pub const COL_POWER: u16 = hex(0x2F8EE6);
/// Warning text (`COL_WARN`).
pub const COL_WARN: u16 = hex(0xE6A82F);
/// Chart grid and the unlit RX / TX words (`COL_GRID`).
pub const COL_GRID: u16 = hex(0x303030);
/// Border of an unselected box (`COL_BORDER`).
pub const COL_BORDER: u16 = hex(0x282828);
/// Dimmed min..max envelope of the chart (`COL_ENVELOPE`).
pub const COL_ENVELOPE: u16 = hex(0x1D5A92);
/// The chart's mean line (`COL_MEAN`).
pub const COL_MEAN: u16 = hex(0xFFFFFF);
/// Fill of a box (`make_box`: `0x101010`).
pub const COL_BOX: u16 = hex(0x101010);
/// The splash screen's version text.
pub const COL_VERSION: u16 = hex(0x5A636E);
/// Over-range current text on the Power page and the calibration frame.
pub const COL_RED: u16 = hex(0xFF0000);

// ── shapes ─────────────────────────────────────────────────────────────────────────────────

/// Coverage 0..=255 of pixel (`px`, `py`) by the rounded rectangle `r` with corner `radius`
/// (clamped to half the shorter side). A signed-distance edge, one pixel wide.
fn coverage(px: i32, py: i32, r: Rect, radius: i32) -> u8 {
    if r.w <= 0 || r.h <= 0 {
        return 0;
    }
    let rad = radius.clamp(0, r.w.min(r.h) / 2) as f32;
    // pixel center relative to the rectangle's center, folded into one quadrant
    let x = (px as f32 + 0.5 - (r.x as f32 + r.w as f32 / 2.0)).abs();
    let y = (py as f32 + 0.5 - (r.y as f32 + r.h as f32 / 2.0)).abs();
    let qx = x - (r.w as f32 / 2.0 - rad);
    let qy = y - (r.h as f32 / 2.0 - rad);
    // the rounded-box distance: Euclidean in a corner zone, else the distance to the straight edge
    let d = if qx > 0.0 && qy > 0.0 {
        libm::sqrtf(qx * qx + qy * qy)
    } else {
        qx.max(qy)
    } - rad;
    let c = (0.5 - d).clamp(0.0, 1.0);
    (c * 255.0 + 0.5) as u8
}

/// A border of a [`rounded_rect`]: drawn inside the rectangle, `width` px thick.
#[derive(Clone, Copy, Debug)]
pub struct Border {
    /// Border color.
    pub color: u16,
    /// Thickness in px.
    pub width: i32,
}

/// LVGL's box: `r` filled with `fill` (if any) and a `border` drawn inside it, corners rounded
/// with `radius` (the border's inner edge has `radius - width`) and antialiased. Without a fill
/// only the ring is drawn (the inside stays as it is).
pub fn rounded_rect(
    canvas: &mut Canvas,
    r: Rect,
    radius: i32,
    fill: Option<u16>,
    border: Option<Border>,
) {
    let vis = r.intersect(canvas.clip());
    let bw = border.map_or(0, |b| b.width);
    let inner_rect = Rect::new(r.x + bw, r.y + bw, r.w - 2 * bw, r.h - 2 * bw);
    let inner_r = (radius - bw).max(0);
    // Per row, where each outline's coverage is surely 255 (`full`) and where it may be above 0
    // (`any`): only the pixels in between need `coverage` (a square root and divisions each —
    // per pixel, one menu tile took 33 ms of a 100 ms UI tick on the ESP32-S3, found on HW).
    // The rest is the fill, the border's solid part or nothing: the same pixels as computing it.
    // `outer_full`: the outer coverage is 255 here; `inner`: the inner one when the spans tell it
    // (0 outside its `any`, 255 inside its `full`), `None` to compute it
    let edge = |canvas: &mut Canvas, x: i32, y: i32, outer_full: bool, inner: Option<u8>| {
        let outer = if outer_full {
            255
        } else {
            coverage(x, y, r, radius)
        };
        if outer == 0 {
            return;
        }
        let inn = if border.is_some() {
            inner.unwrap_or_else(|| coverage(x, y, inner_rect, inner_r))
        } else {
            255
        };
        match (fill, border) {
            (Some(f), Some(b)) => {
                // inside = the fill where the inner shape is, the border elsewhere
                canvas.blend8(x, y, mix8(b.color, f, inn), outer);
            }
            (Some(f), None) => canvas.blend8(x, y, f, outer),
            (None, Some(b)) => {
                let a = u32::from(outer) * u32::from(255 - inn) / 255;
                canvas.blend8(x, y, b.color, a as u8);
            }
            (None, None) => {}
        }
    };
    let inside = |x: i32, (lo, hi): (i32, i32)| x >= lo && x < hi;
    for y in vis.y..vis.y + vis.h {
        let o_any = span(r, radius, y, false);
        let o_full = span(r, radius, y, true);
        let (i_any, i_full) = if border.is_some() {
            (
                span(inner_rect, inner_r, y, false),
                span(inner_rect, inner_r, y, true),
            )
        } else {
            ((0, 0), (i32::MIN, i32::MAX)) // no inner outline: inside everywhere
        };
        let (x0, x1) = (vis.x.max(o_any.0), (vis.x + vis.w).min(o_any.1));
        if x1 <= x0 {
            continue;
        }
        // the row cut where any span starts or ends: each piece is one kind of pixel
        let mut cuts = [
            x0, x1, o_full.0, o_full.1, i_any.0, i_any.1, i_full.0, i_full.1,
        ];
        cuts.sort_unstable();
        let mut a = x0;
        for &c in cuts.iter().chain(core::iter::once(&x1)) {
            let b = c.clamp(a, x1);
            if b <= a {
                continue;
            }
            // the kind of pixel throughout [a, b)
            if inside(a, o_full) && inside(a, i_full) {
                if let Some(f) = fill {
                    canvas.fill_rect(Rect::new(a, y, b - a, 1), f);
                }
            } else if inside(a, o_full) && !inside(a, i_any) {
                if let Some(bd) = border {
                    canvas.fill_rect(Rect::new(a, y, b - a, 1), bd.color);
                }
            } else {
                let of = inside(a, o_full);
                let inner = if inside(a, i_full) {
                    Some(255)
                } else if !inside(a, i_any) {
                    Some(0)
                } else {
                    None
                };
                for x in a..b {
                    edge(canvas, x, y, of, inner);
                }
            }
            a = b;
        }
    }
}

/// The columns `[lo, hi)` of row `y` where [`coverage`] of `r` with `radius` is surely 255
/// (`full`) or may be above 0 (else): `SLACK` px on the safe side of each exact bound, against
/// the rounding of `f32` (`tests/draw_fast.rs` checks the pixels against the per-pixel formula).
fn span(r: Rect, radius: i32, y: i32, full: bool) -> (i32, i32) {
    if r.w <= 0 || r.h <= 0 {
        return (0, 0);
    }
    let rad = radius.clamp(0, r.w.min(r.h) / 2) as f32;
    let qy = (y as f32 + 0.5 - (r.y as f32 + r.h as f32 / 2.0)).abs() - (r.h as f32 / 2.0 - rad);
    // the bound on qx (the folded distance past the straight part), as `coverage` measures it
    let b = if full {
        if qy > rad - 0.5 - SLACK {
            return (0, 0);
        }
        if qy > 0.0 {
            libm::sqrtf((rad - 0.5) * (rad - 0.5) - qy * qy) - SLACK
        } else {
            rad - 0.5 - SLACK
        }
    } else if qy > 0.0 {
        let o = (rad + 0.5) * (rad + 0.5) - qy * qy;
        if o <= 0.0 {
            return (0, 0);
        }
        libm::sqrtf(o) + SLACK
    } else {
        rad + 0.5 + SLACK
    };
    let half = b + r.w as f32 / 2.0 - rad;
    if half < 0.0 {
        return (0, 0);
    }
    let cx = r.x as f32 + r.w as f32 / 2.0;
    // pixel centers x + 0.5 within [cx - half, cx + half]
    let lo = libm::ceilf(cx - half - 0.5) as i32;
    let hi = libm::floorf(cx + half - 0.5) as i32 + 1;
    (lo, hi)
}

/// Safety margin of [`span`]'s bounds in px.
const SLACK: f32 = 0.02;

/// The enclosure's rounded corners: everything outside the screen rectangle with corner
/// `radius` becomes `COL_BG`. Port of `build_corner_mask` (LVGL drew a border ring on the top
/// layer; same result, antialiased edge).
pub fn corner_mask(canvas: &mut Canvas, radius: i32) {
    let b = canvas.bounds();
    let r = radius.clamp(0, b.w.min(b.h) / 2);
    for (cx, cy) in [(0, 0), (b.w - r, 0), (0, b.h - r), (b.w - r, b.h - r)] {
        for y in cy..cy + r {
            // as `rounded_rect`: beyond the screen outline's `any` span all background, within
            // its `full` span untouched, `coverage` only in between
            let any = span(b, r, y, false);
            let full = span(b, r, y, true);
            let (x0, x1) = (cx, cx + r);
            let mut cuts = [any.0, any.1, full.0, full.1];
            cuts.sort_unstable();
            let mut a = x0;
            for &c in cuts.iter().chain(core::iter::once(&x1)) {
                let e = c.clamp(a, x1);
                if e <= a {
                    continue;
                }
                if a < any.0 || a >= any.1 {
                    canvas.fill_rect(Rect::new(a, y, e - a, 1), COL_BG);
                } else if !(a >= full.0 && a < full.1) {
                    for x in a..e {
                        let c = coverage(x, y, b, r);
                        if c < 255 {
                            canvas.blend8(x, y, COL_BG, 255 - c);
                        }
                    }
                }
                a = e;
            }
        }
    }
}

/// A horizontal line of `w` px from (`x`, `y`), 1 px thick.
pub fn hline(canvas: &mut Canvas, x: i32, y: i32, w: i32, color: u16) {
    canvas.fill_rect(Rect::new(x, y, w, 1), color);
}

/// A vertical line of `h` px from (`x`, `y`), 1 px thick.
pub fn vline(canvas: &mut Canvas, x: i32, y: i32, h: i32, color: u16) {
    canvas.fill_rect(Rect::new(x, y, 1, h), color);
}

/// A dotted horizontal line: every second pixel of `w` starting at `x` (the chart grid).
pub fn dotted_hline(canvas: &mut Canvas, x: i32, y: i32, w: i32, color: u16) {
    for i in (0..w).step_by(2) {
        canvas.set(x + i, y, color);
    }
}

/// An antialiased line segment of thickness `width` with round caps (LVGL's rounded line),
/// from (`x0`, `y0`) to (`x1`, `y1`); coordinates in px, a pixel's center is at `+0.5`.
pub fn line_aa(canvas: &mut Canvas, p0: (f32, f32), p1: (f32, f32), width: f32, color: u16) {
    let half = width / 2.0;
    let x0 = libm::floorf(p0.0.min(p1.0) - half - 1.0) as i32;
    let x1 = libm::ceilf(p0.0.max(p1.0) + half + 1.0) as i32;
    let y0 = libm::floorf(p0.1.min(p1.1) - half - 1.0) as i32;
    let y1 = libm::ceilf(p0.1.max(p1.1) + half + 1.0) as i32;
    let vis = Rect::new(x0, y0, x1 - x0, y1 - y0).intersect(canvas.clip());
    let (dx, dy) = (p1.0 - p0.0, p1.1 - p0.1);
    let len2 = dx * dx + dy * dy;
    for y in vis.y..vis.y + vis.h {
        for x in vis.x..vis.x + vis.w {
            let (px, py) = (x as f32 + 0.5 - p0.0, y as f32 + 0.5 - p0.1);
            let t = if len2 > 0.0 {
                ((px * dx + py * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (ex, ey) = (px - t * dx, py - t * dy);
            let d = libm::sqrtf(ex * ex + ey * ey) - half;
            let c = (0.5 - d).clamp(0.0, 1.0);
            canvas.blend8(x, y, color, (c * 255.0 + 0.5) as u8);
        }
    }
}

/// [`line_aa`] through consecutive points (round joins). Edge pixels where two segments overlap
/// get a little more coverage than a true union would give.
pub fn polyline_aa(canvas: &mut Canvas, pts: &[(f32, f32)], width: f32, color: u16) {
    for w in pts.windows(2) {
        line_aa(canvas, w[0], w[1], width, color);
    }
}

/// A filled antialiased ellipse centered at (`cx`, `cy`) with radii `rx`, `ry`.
pub fn fill_ellipse(canvas: &mut Canvas, cx: f32, cy: f32, rx: f32, ry: f32, color: u16) {
    let vis = Rect::new(
        libm::floorf(cx - rx - 1.0) as i32,
        libm::floorf(cy - ry - 1.0) as i32,
        libm::ceilf(2.0 * rx + 2.0) as i32,
        libm::ceilf(2.0 * ry + 2.0) as i32,
    )
    .intersect(canvas.clip());
    for y in vis.y..vis.y + vis.h {
        for x in vis.x..vis.x + vis.w {
            let (nx, ny) = ((x as f32 + 0.5 - cx) / rx, (y as f32 + 0.5 - cy) / ry);
            // distance from the unit circle, scaled back to px by the smaller radius
            let d = (libm::sqrtf(nx * nx + ny * ny) - 1.0) * rx.min(ry);
            let c = (0.5 - d).clamp(0.0, 1.0);
            canvas.blend8(x, y, color, (c * 255.0 + 0.5) as u8);
        }
    }
}

// ── layout and labels ───────────────────────────────────────────────────────────────────────

/// Where an object sits inside its parent (`lv_align_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)] // the names are LVGL's
pub enum Anchor {
    TopLeft,
    TopMid,
    TopRight,
    LeftMid,
    Center,
    RightMid,
    BottomLeft,
    BottomMid,
    BottomRight,
}

/// Port of `lv_obj_align`: the top-left corner of a `w` x `h` object aligned by `anchor` inside
/// `parent`, then moved by (`dx`, `dy`). Centering uses LVGL's `parent / 2 - size / 2`.
#[must_use]
pub fn place(parent: Rect, anchor: Anchor, w: i32, h: i32, dx: i32, dy: i32) -> (i32, i32) {
    use Anchor::{
        BottomLeft, BottomMid, BottomRight, Center, LeftMid, RightMid, TopLeft, TopMid, TopRight,
    };
    let mid_x = parent.w / 2 - w / 2;
    let mid_y = parent.h / 2 - h / 2;
    let (x, y) = match anchor {
        TopLeft => (0, 0),
        TopMid => (mid_x, 0),
        TopRight => (parent.w - w, 0),
        LeftMid => (0, mid_y),
        Center => (mid_x, mid_y),
        RightMid => (parent.w - w, mid_y),
        BottomLeft => (0, parent.h - h),
        BottomMid => (mid_x, parent.h - h),
        BottomRight => (parent.w - w, parent.h - h),
    };
    (parent.x + x + dx, parent.y + y + dy)
}

/// The whole screen as the parent of screen-level objects.
pub const SCREEN: Rect = Rect::new(0, 0, crate::fb::WIDTH as i32, crate::fb::HEIGHT as i32);

/// Width and height of a plain multi-line label (widest line x lines of the font's height).
#[must_use]
pub fn label_size(font: &Font, text: &str) -> (i32, i32) {
    let mut w = 0;
    let mut n = 0;
    for line in text.split('\n') {
        w = w.max(font.text_width(line));
        n += 1;
    }
    (w, n * i32::from(font.line_height))
}

fn aligned_x(x: i32, box_w: i32, line_w: i32, align: Align) -> i32 {
    match align {
        Align::Left => x,
        Align::Center => x + (box_w - line_w) / 2,
        Align::Right => x + box_w - line_w,
    }
}

/// A label of the given width with its top-left corner at (`x`, `y`): lines split at `'\n'`,
/// each aligned inside `width`. Returns nothing; use [`label_size`] for the extent.
pub fn draw_label_in(
    canvas: &mut Canvas,
    font: &Font,
    text: &str,
    (x, y): (i32, i32),
    width: i32,
    align: Align,
    color: u16,
) {
    for (i, line) in text.split('\n').enumerate() {
        let lw = font.text_width(line);
        draw_text(
            canvas,
            font,
            line,
            aligned_x(x, width, lw, align),
            y + i as i32 * i32::from(font.line_height),
            color,
        );
    }
}

/// Columns of a [`draw_readout`] row: where the number ends and where the unit starts.
///
/// A number is right-aligned in its column, so it grows to the left and its right edge stays put;
/// the unit is left-aligned from a fixed edge, so it never moves as the value changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Readout {
    /// Right edge of the number's column.
    pub num_right: i32,
    /// Width of the number's column; a wider number is cut off on its left.
    pub num_w: i32,
    /// Left edge of the unit.
    pub unit_x: i32,
}

impl Readout {
    /// The columns of a row whose number column starts at `x` and is `num_w` wide, with the unit
    /// `gap` px to the right of it.
    #[must_use]
    pub const fn at(x: i32, num_w: i32, gap: i32) -> Self {
        Self {
            num_right: x + num_w,
            num_w,
            unit_x: x + num_w + gap,
        }
    }
}

/// Draws a two-column readout (a number and its unit) with the line's top at `y`.
///
/// The number is right-aligned in its column and clipped to it; the unit (may be empty) starts at
/// [`Readout::unit_x`], so neither moves when the value changes.
pub fn draw_readout(
    canvas: &mut Canvas,
    font: &Font,
    num: &str,
    unit: &str,
    c: Readout,
    y: i32,
    color: u16,
) {
    let saved = canvas.clip();
    let left = c.num_right - c.num_w;
    canvas.set_clip(Some(
        Rect::new(left, y, c.num_w, i32::from(font.line_height)).intersect(saved),
    ));
    draw_label_in(canvas, font, num, (left, y), c.num_w, Align::Right, color);
    canvas.set_clip(Some(saved));
    if !unit.is_empty() {
        draw_label_in(canvas, font, unit, (c.unit_x, y), 0, Align::Left, color);
    }
}

/// An auto-sized label (as wide as its widest line) placed with [`place`] inside `parent`;
/// `align` aligns the lines inside the label. Equivalent to `make_label` + `lv_obj_align`.
#[allow(clippy::too_many_arguments)]
pub fn draw_label(
    canvas: &mut Canvas,
    font: &Font,
    text: &str,
    parent: Rect,
    anchor: Anchor,
    (dx, dy): (i32, i32),
    align: Align,
    color: u16,
) {
    let (w, h) = label_size(font, text);
    let pos = place(parent, anchor, w, h, dx, dy);
    draw_label_in(canvas, font, text, pos, w, align, color);
}

/// A colored piece of a line (`#rrggbb text#` in LVGL's recolor syntax).
pub type Span<'a> = (&'a str, u16);

/// Width of a line of spans.
#[must_use]
pub fn spans_width(font: &Font, spans: &[Span]) -> i32 {
    spans.iter().map(|s| font.text_width(s.0)).sum()
}

/// Like [`draw_label`] for text with colored spans: `lines` are lines of [`Span`]s.
#[allow(clippy::too_many_arguments)]
pub fn draw_rich_label(
    canvas: &mut Canvas,
    font: &Font,
    lines: &[&[Span]],
    parent: Rect,
    anchor: Anchor,
    (dx, dy): (i32, i32),
    align: Align,
) {
    let w = lines
        .iter()
        .map(|l| spans_width(font, l))
        .max()
        .unwrap_or(0);
    let h = lines.len() as i32 * i32::from(font.line_height);
    let (x, y) = place(parent, anchor, w, h, dx, dy);
    for (i, line) in lines.iter().enumerate() {
        let mut pen = aligned_x(x, w, spans_width(font, line), align);
        let ly = y + i as i32 * i32::from(font.line_height);
        for &(t, c) in *line {
            pen += draw_text(canvas, font, t, pen, ly, c);
        }
    }
}
