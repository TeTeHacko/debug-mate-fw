//! The Power page (`build_power`, `update_power`, `update_graph`): four views, chosen by
//! [`Ui::power_view`], under a blue title and above a status line with the HW range.
//!
//! | view | content |
//! |---|---|
//! | 0 | U / I / P in 48 px |
//! | 1 | low power: U, I in mA and µA at fixed resolution, P in 28 px |
//! | 2 | statistics: a two-column table in 20 px |
//! | 3 | graph: `I   U` in 28 px over a log-axis plot of the current history |

use crate::draw::{
    Anchor, COL_BG, COL_DIM, COL_ENVELOPE, COL_FG, COL_GRID, COL_MEAN, COL_POWER, COL_RED,
    COL_WARN, SCREEN, dotted_hline, draw_label, draw_label_in, vline,
};
use crate::fb::{Canvas, Rect, WIDTH};
use crate::fonts::{Font, MONTSERRAT_14, MONTSERRAT_20, MONTSERRAT_28, MONTSERRAT_48};
use crate::model::{Model, g4, si};
use crate::text::Align;
use core::fmt::Write;
use dm_core::chart::{self, COLS, Col};
use dm_core::current::{Range, range_stuck_hint};
use dm_core::power::fmt_hms;
use dm_core::target::FixedStr;
use dm_core::ui::{POWER_VIEW_GRAPH, Ui};

/// Titles of the four views (`k_power_views`).
pub const VIEW_TITLES: [&str; 4] = [
    "POWER  U / I / P",
    "POWER  low power",
    "POWER  statistics",
    "POWER  graph",
];

/// Width of the plot: one pixel column per chart column (`GRAPH_W`).
pub const GRAPH_W: i32 = COLS as i32;
/// Height of the plot (`GRAPH_H`).
pub const GRAPH_H: i32 = 110;
/// Left edge of the plot, clear of the rounded corners (`GRAPH_X`).
pub const GRAPH_X: i32 = (WIDTH as i32 - GRAPH_W) / 2;
/// Top edge of the plot: decade labels sit above and below, never over the data (`GRAPH_Y`).
pub const GRAPH_Y: i32 = 76;

/// The name of a HW range on the status line (`k_range_name`).
#[must_use]
pub fn range_name(range: Range) -> &'static str {
    match range {
        Range::Low => "µA range",
        Range::Mid => "mA range",
        Range::High => "A range",
        Range::Invalid => "range ?",
    }
}

/// Draws the Power page.
#[allow(clippy::too_many_lines)] // one function per `update_power` branch table, as in C
pub fn draw(ui: &Ui, m: &Model, canvas: &mut Canvas) {
    canvas.fill(COL_BG);
    let view = ui.power_view.min(VIEW_TITLES.len() - 1);
    let graph = view == POWER_VIEW_GRAPH;

    draw_label(
        canvas,
        &MONTSERRAT_14,
        VIEW_TITLES[view],
        SCREEN,
        Anchor::TopMid,
        (0, 8),
        Align::Center,
        COL_POWER,
    );

    let u = si(m.disp_voltage_v, "V");
    let i = si(m.disp_current_a, "A");
    let w = si(m.disp_power_w, "W");
    let mut font: &Font = &MONTSERRAT_48;
    let mut text: FixedStr<192> = FixedStr::new();
    match view {
        3 => {
            font = &MONTSERRAT_28;
            let _ = write!(text, "{i}   {u}");
        }
        0 => {
            let _ = write!(text, "{u}\n{i}\n{w}");
        }
        1 => {
            font = &MONTSERRAT_28;
            let _ = write!(
                text,
                "{u}\n{:.3} mA\n{:.1} µA\n{w}",
                m.disp_current_a * 1e3,
                m.disp_current_a * 1e6
            );
        }
        _ => {
            // statistics: "I avg" = charge / time, the number that matters for battery life
            let s = &m.stats;
            let max = si(if s.started { s.max_a } else { 0.0 }, "A");
            let avg = si(s.mean_a(), "A");
            let q = si(s.charge_ah, "Ah");
            let e = si(s.energy_wh, "Wh");
            let mut hms = [0u8; 12];
            let n = fmt_hms(&mut hms, s.elapsed_s(m.now_us));
            let t = FixedStr::<12>::from_bytes(&hms[..n]);
            if m.ina_ok {
                let _ = write!(text, "{u}\n{i}\n{avg}\n{max}\n{q}\n{e}\n{t}");
                draw_label(
                    canvas,
                    &MONTSERRAT_20,
                    "U\nI\nI avg\nI max\nQ\nE\ntime",
                    SCREEN,
                    Anchor::TopLeft,
                    (52, 34),
                    Align::Left,
                    COL_DIM,
                );
                draw_label_in(
                    canvas,
                    &MONTSERRAT_20,
                    text.as_str(),
                    (WIDTH as i32 - 52 - 150, 34),
                    150,
                    Align::Right,
                    COL_FG,
                );
                text = FixedStr::new();
            } else {
                draw_label(
                    canvas,
                    &MONTSERRAT_20,
                    "U\nI\nI avg\nI max\nQ\nE\ntime",
                    SCREEN,
                    Anchor::TopLeft,
                    (52, 34),
                    Align::Left,
                    COL_DIM,
                );
            }
        }
    }
    if !m.ina_ok {
        text = FixedStr::from_bytes(b"INA228\nerror");
    }
    if !text.is_empty() {
        let color = if m.current_a > 1.0 { COL_RED } else { COL_FG };
        let (anchor, dy) = if graph {
            (Anchor::TopMid, 24)
        } else {
            (Anchor::Center, 4)
        };
        draw_label(
            canvas,
            font,
            text.as_str(),
            SCREEN,
            anchor,
            (0, dy),
            Align::Center,
            color,
        );
    }

    if graph {
        draw_graph(m, ui.chart_tb.min(m.chart_cols.len() - 1), canvas);
    }

    // status line: the HW range (a hint when it is stuck in mA), and for the graph its time span
    let stuck = range_stuck_hint(m.range, m.current_a);
    let mut status: FixedStr<64> = FixedStr::new();
    if graph {
        let secs = f64::from(m.chart_bin_us[ui.chart_tb.min(m.chart_bin_us.len() - 1)])
            * f64::from(GRAPH_W)
            / 1e6;
        let rng = if stuck {
            "mA stuck ±20 µA"
        } else {
            range_name(m.range)
        };
        let _ = write!(status, "{rng}   {} s", g4(secs));
    } else if stuck {
        let _ = write!(status, "mA range stuck · µA ±20 µA");
    } else {
        let _ = write!(
            status,
            "{}{}",
            range_name(m.range),
            if m.calib_ok { "" } else { "   NO CAL!" }
        );
    }
    draw_label(
        canvas,
        &MONTSERRAT_14,
        status.as_str(),
        SCREEN,
        Anchor::BottomMid,
        (0, -8),
        Align::Center,
        if stuck { COL_WARN } else { COL_DIM },
    );
}

/// The plot: per column a min..max envelope and the mean line joined to the previous column's
/// mean, a dotted grid line per decade on the log axis, the decade labels above and below.
/// Newest data at the right edge (`update_graph`).
fn draw_graph(m: &Model, tb: usize, canvas: &mut Canvas) {
    let n = m.chart_len[tb].min(COLS);
    let cols: &[Col] = &m.chart_cols[tb][..n];
    // Floor 1 µA: the numbers show ≤ 1 µA as 0, the noise around zero must not fill the plot.
    let (lo, hi) = chart::autoscale(cols, 1e-6, 2);

    let saved = canvas.clip();
    canvas.set_clip(Some(
        Rect::new(GRAPH_X, GRAPH_Y, GRAPH_W, GRAPH_H).intersect(saved),
    ));
    for d in lo..=hi {
        let y = chart::y(libm::pow(10.0, f64::from(d)), lo, hi, GRAPH_H);
        dotted_hline(canvas, GRAPH_X, GRAPH_Y + y, GRAPH_W, COL_GRID);
    }
    let x0 = GRAPH_X + GRAPH_W - n as i32;
    let mut prev: Option<i32> = None; // mean y of the previous column, None after a gap
    for (k, c) in cols.iter().enumerate() {
        if c.min_a.is_nan() {
            prev = None;
            continue;
        }
        let x = x0 + k as i32;
        let top = chart::y(f64::from(c.max_a), lo, hi, GRAPH_H);
        let bot = chart::y(f64::from(c.min_a), lo, hi, GRAPH_H);
        vline(canvas, x, GRAPH_Y + top, bot - top + 1, COL_ENVELOPE);
        let y = chart::y(f64::from(c.mean_a), lo, hi, GRAPH_H);
        let (from, to) = prev.map_or((y, y), |p| (p.min(y), p.max(y)));
        vline(canvas, x, GRAPH_Y + from, to - from + 1, COL_MEAN);
        prev = Some(y);
    }
    canvas.set_clip(Some(saved));

    let mut buf = [0u8; 16];
    let k = chart::decade_label(hi, &mut buf);
    let top = FixedStr::<16>::from_bytes(&buf[..k]);
    draw_label_in(
        canvas,
        &MONTSERRAT_14,
        top.as_str(),
        (GRAPH_X + 2, GRAPH_Y - 18),
        0,
        Align::Left,
        COL_DIM,
    );
    let k = chart::decade_label(lo, &mut buf);
    let bottom = FixedStr::<16>::from_bytes(&buf[..k]);
    draw_label_in(
        canvas,
        &MONTSERRAT_14,
        bottom.as_str(),
        (GRAPH_X + 2, GRAPH_Y + GRAPH_H + 2),
        0,
        Align::Left,
        COL_DIM,
    );
}
