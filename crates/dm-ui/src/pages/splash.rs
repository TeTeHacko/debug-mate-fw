//! The boot splash (`build_splash`): a current trace that draws itself (a quiet baseline with
//! three bursts), the name, the three functions in their colors and the version.

use crate::draw::{
    Anchor, COL_ACCENT, COL_BG, COL_DIM, COL_FG, COL_POWER, COL_UART, COL_VERSION, SCREEN, Span,
    draw_label, draw_rich_label, polyline_aa,
};
use crate::fb::{Canvas, WIDTH};
use crate::fonts::{MONTSERRAT_14, MONTSERRAT_20, MONTSERRAT_28};
use crate::text::Align;

/// Points of the trace (`SPLASH_TRACE_N`).
pub const TRACE_POINTS: usize = 49;

/// Height of each point above the baseline, px (`shape`).
const SHAPE: [i8; TRACE_POINTS] = [
    0, 0, 1, 0, 0, 0, 1, 0, 30, 26, 14, 6, 2, 1, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 42, 36, 20, 9, 3, 1,
    0, 0, 1, 0, 0, 1, 0, 0, 22, 18, 10, 4, 1, 0, 0, 1, 0, 0, 0,
];

/// Width of the trace in px.
const TRACE_W: i32 = 200;

/// The trace's point `i` in screen coordinates.
#[must_use]
pub fn trace_point(i: usize) -> (f32, f32) {
    let x = (WIDTH as i32 - TRACE_W) / 2 + (i as i32 * TRACE_W / (TRACE_POINTS as i32 - 1));
    (x as f32, (34 + 44 - i32::from(SHAPE[i])) as f32)
}

/// Draws the splash with the first `points` points of the trace (the animation runs from 2 to
/// [`TRACE_POINTS`] in the first 60 % of 1.2 s) and `version` at the bottom.
pub fn draw(canvas: &mut Canvas, version: &str, points: usize) {
    canvas.fill(COL_BG);
    let n = points.clamp(2, TRACE_POINTS);
    let mut pts = [(0.0, 0.0); TRACE_POINTS];
    for (i, p) in pts.iter_mut().enumerate().take(n) {
        *p = trace_point(i);
    }
    polyline_aa(canvas, &pts[..n], 3.0, COL_POWER);

    draw_label(
        canvas,
        &MONTSERRAT_20,
        "TTH",
        SCREEN,
        Anchor::Center,
        (0, -8),
        Align::Center,
        COL_DIM,
    );
    draw_label(
        canvas,
        &MONTSERRAT_28,
        "Debug Mate",
        SCREEN,
        Anchor::Center,
        (0, 20),
        Align::Center,
        COL_FG,
    );
    let line: [Span; 5] = [
        ("UART", COL_UART),
        ("  ", COL_FG),
        ("POWER", COL_POWER),
        ("  ", COL_FG),
        ("SWD", COL_ACCENT),
    ];
    draw_rich_label(
        canvas,
        &MONTSERRAT_14,
        &[&line],
        SCREEN,
        Anchor::Center,
        (0, 52),
        Align::Center,
    );
    draw_label(
        canvas,
        &MONTSERRAT_14,
        version,
        SCREEN,
        Anchor::BottomMid,
        (0, -24),
        Align::Center,
        COL_VERSION,
    );
}
