//! The Power page (`build_power`, `update_power`, `update_graph`): four views, chosen by
//! [`Ui::power_view`], under a blue title and above a status line with the HW range.
//!
//! | view | content |
//! |---|---|
//! | 0 | U / I / P in 48 px; click = HOLD (`HOLD` in the status line) |
//! | 1 | low power: U, I in mA and µA at fixed resolution, P in 28 px; click = HOLD |
//! | 2 | statistics: a two-column table in 20 px, the measured window `RUN` / `STOP` in the status line and a hint above it |
//! | 3 | graph: `I   U` in 28 px over a log-axis plot of the current history; click = time base |
//!
//! HOLD freezes what the model's readout shows, which the firmware keeps (the page only shows the
//! tag, [`dm_core::power::Hold`] keeps the copy).

use crate::draw::{
    Anchor, COL_ACCENT, COL_BG, COL_DIM, COL_ENVELOPE, COL_FG, COL_GRID, COL_MEAN, COL_POWER,
    COL_RED, COL_WARN, Readout, SCREEN, dotted_hline, draw_label, draw_label_in, draw_readout,
    label_size, vline,
};
use crate::fb::{Canvas, Rect, WIDTH};
use crate::fonts::{
    MONTSERRAT_14, MONTSERRAT_20, MONTSERRAT_20_TABULAR, MONTSERRAT_28, MONTSERRAT_28_TABULAR,
    MONTSERRAT_48_TABULAR,
};
use crate::model::{Model, g4, si, si_cols};
use crate::text::Align;
use core::fmt::Write;
use dm_core::chart::{self, COLS, Col};
use dm_core::current::{Range, range_stuck_hint};
use dm_core::power::fmt_hms;
use dm_core::target::FixedStr;
use dm_core::ui::{POWER_VIEW_GRAPH, POWER_VIEW_STATS, Ui};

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

// The readout columns: the number right-aligned in its column, its unit left-aligned
// from a fixed edge, so neither moves when the value changes (the C layout's `k_cols_*`).
/// U / I / P in 48 px: `"-999.9"` and `"mW"`.
const COLS_48: Readout = Readout::at(0, 164, 8);
/// The low-power view in 28 px: up to `"1500.000"`.
const COLS_28: Readout = Readout::at(9, 148, 8);
/// The graph's current, in 20 px.
const COLS_GRAPH_I: Readout = Readout::at(6, 88, 4);
/// The graph's voltage, in 20 px.
const COLS_GRAPH_U: Readout = Readout::at(160, 84, 8);
/// The keys of the statistics table.
const STATS_KEYS: &str = "U\nI\nI avg\nI max\nQ\nE\ntime";

/// Gap between the status line's text and its tag (`HOLD`, `RUN`, `STOP`).
const TAG_GAP: i32 = 14;

/// The status line's tag: `HOLD` on the frozen U/I/P and low-power views, `RUN` / `STOP` of the
/// statistics' window.
#[must_use]
pub fn status_tag(ui: &Ui) -> Option<&'static str> {
    match ui.power_view {
        POWER_VIEW_STATS => Some(if ui.stats_stopped { "STOP" } else { "RUN" }),
        0 | 1 if ui.power_hold => Some("HOLD"),
        _ => None,
    }
}

/// The hint above the status line on the statistics view: what a click does to the window.
#[must_use]
pub fn stats_hint(ui: &Ui, m: &Model) -> &'static str {
    if ui.stats_stopped {
        "click = new"
    } else if m.stats.started {
        "click = stop"
    } else {
        "click = start"
    }
}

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

    if view == 2 {
        draw_label(
            canvas,
            &MONTSERRAT_20,
            STATS_KEYS,
            SCREEN,
            Anchor::TopLeft,
            (52, 34),
            Align::Left,
            COL_DIM,
        );
    }
    if m.ina_ok {
        match view {
            3 => graph_readouts(m, canvas),
            0 => uip_readouts(m, canvas),
            1 => low_power_readouts(m, canvas),
            _ => stats_values(m, canvas),
        }
    } else {
        draw_label(
            canvas,
            &MONTSERRAT_28,
            "INA228\nerror",
            SCREEN,
            Anchor::Center,
            (0, 4),
            Align::Center,
            COL_FG,
        );
    }

    if graph {
        draw_graph(m, ui.chart_tb.min(m.chart_cols.len() - 1), canvas);
    }
    if view == POWER_VIEW_STATS {
        draw_label(
            canvas,
            &MONTSERRAT_14,
            stats_hint(ui, m),
            SCREEN,
            Anchor::BottomMid,
            (0, -8 - i32::from(MONTSERRAT_14.line_height) - 6),
            Align::Center,
            COL_DIM,
        );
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
    let color = if stuck { COL_WARN } else { COL_DIM };
    let Some(tag) = status_tag(ui) else {
        draw_label(
            canvas,
            &MONTSERRAT_14,
            status.as_str(),
            SCREEN,
            Anchor::BottomMid,
            (0, -8),
            Align::Center,
            color,
        );
        return;
    };
    // the status and its tag side by side, the pair centred
    let (sw, h) = label_size(&MONTSERRAT_14, status.as_str());
    let (tw, _) = label_size(&MONTSERRAT_14, tag);
    let x = (WIDTH as i32 - (sw + TAG_GAP + tw)) / 2;
    let y = SCREEN.h - 8 - h;
    draw_label_in(
        canvas,
        &MONTSERRAT_14,
        status.as_str(),
        (x, y),
        sw,
        Align::Left,
        color,
    );
    draw_label_in(
        canvas,
        &MONTSERRAT_14,
        tag,
        (x + sw + TAG_GAP, y),
        tw,
        Align::Left,
        COL_ACCENT,
    );
}

/// The U / I / P view: three 48 px rows, the current in red once it is above 1 A.
fn uip_readouts(m: &Model, canvas: &mut Canvas) {
    let over = m.current_a > 1.0;
    let vals = [
        (m.disp_voltage_v, "V"),
        (m.disp_current_a, "A"),
        (m.disp_power_w, "W"),
    ];
    for (k, (v, unit)) in vals.into_iter().enumerate() {
        let (num, un) = si_cols(v, unit);
        let color = if k == 1 && over { COL_RED } else { COL_FG };
        draw_readout(
            canvas,
            &MONTSERRAT_48_TABULAR,
            num.as_str(),
            un.as_str(),
            COLS_48,
            41 + 50 * k as i32,
            color,
        );
    }
}

/// The low-power view: U, the current in mA and µA, then P, in 28 px rows. The mA and µA rows show
/// the displayed value at a fixed resolution (the µA range is ±20 µA noisy, so whole µA).
fn low_power_readouts(m: &Model, canvas: &mut Canvas) {
    let color = if m.current_a > 1.0 { COL_RED } else { COL_FG };
    let mut ma: FixedStr<16> = FixedStr::new();
    let mut ua: FixedStr<16> = FixedStr::new();
    let _ = write!(ma, "{:.3}", m.disp_current_a * 1e3);
    let _ = write!(ua, "{:.0}", m.disp_current_a * 1e6);
    let rows = [si_cols(m.disp_voltage_v, "V"), si_cols(m.disp_power_w, "W")];
    let (un, uu) = &rows[0];
    draw_readout(
        canvas,
        &MONTSERRAT_28_TABULAR,
        un.as_str(),
        uu.as_str(),
        COLS_28,
        60,
        COL_FG,
    );
    draw_readout(
        canvas,
        &MONTSERRAT_28_TABULAR,
        ma.as_str(),
        "mA",
        COLS_28,
        93,
        color,
    );
    draw_readout(
        canvas,
        &MONTSERRAT_28_TABULAR,
        ua.as_str(),
        "µA",
        COLS_28,
        126,
        color,
    );
    let (wn, wu) = &rows[1];
    draw_readout(
        canvas,
        &MONTSERRAT_28_TABULAR,
        wn.as_str(),
        wu.as_str(),
        COLS_28,
        159,
        COL_FG,
    );
}

/// The graph's header: the current and the voltage, 20 px, above the plot.
fn graph_readouts(m: &Model, canvas: &mut Canvas) {
    let (ni, ui) = si_cols(m.disp_current_a, "A");
    let (nu, uu) = si_cols(m.disp_voltage_v, "V");
    let color = if m.current_a > 1.0 { COL_RED } else { COL_FG };
    draw_readout(
        canvas,
        &MONTSERRAT_20_TABULAR,
        ni.as_str(),
        ui.as_str(),
        COLS_GRAPH_I,
        26,
        color,
    );
    draw_readout(
        canvas,
        &MONTSERRAT_20_TABULAR,
        nu.as_str(),
        uu.as_str(),
        COLS_GRAPH_U,
        26,
        COL_FG,
    );
}

/// The statistics table's values: one right-aligned column, so every unit ends at the same edge
/// (only a different prefix, `µAh` against `mA`, starts a little further left).
fn stats_values(m: &Model, canvas: &mut Canvas) {
    // "I avg" = charge / time, the number that matters for battery life
    let s = &m.stats;
    let max = si(if s.started { s.max_a } else { 0.0 }, "A");
    let avg = si(s.mean_a(), "A");
    let q = si(s.charge_ah, "Ah");
    let e = si(s.energy_wh, "Wh");
    let mut hms = [0u8; 12];
    let n = fmt_hms(&mut hms, s.elapsed_s(m.now_us));
    let t = FixedStr::<12>::from_bytes(&hms[..n]);
    let mut text: FixedStr<192> = FixedStr::new();
    let _ = write!(
        text,
        "{}\n{}\n{avg}\n{max}\n{q}\n{e}\n{t}",
        si(m.disp_voltage_v, "V"),
        si(m.disp_current_a, "A")
    );
    draw_label_in(
        canvas,
        &MONTSERRAT_20_TABULAR,
        text.as_str(),
        (WIDTH as i32 - 52 - 150, 34),
        150,
        Align::Right,
        COL_FG,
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
