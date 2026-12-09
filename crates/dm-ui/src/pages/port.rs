//! The Port page (`build_uart`, the `DM_PAGE_PORT` case of `render_page`, `update_uart_monitor`,
//! `show_monitor_lines`, `update_logic`, `update_display_view`): the settings rows, or the live
//! view of the mode: the UART monitor (main / log), the I²C / IO live text, the logic analyzer
//! and the board-as-display picture.

use super::dispview::{FrameSource, draw_frame};
use super::util::{BORDER_W, BOX_RADIUS, draw_box, wrap_count, wrap_rows};
use crate::draw::{
    Anchor, COL_ACCENT, COL_BG, COL_DIM, COL_FG, COL_GRID, COL_UART, COL_WARN, SCREEN, draw_label,
    draw_label_in, place, vline,
};
use crate::fb::{Canvas, Rect};
use crate::fonts::{Font, MONTSERRAT_14, MONTSERRAT_20, MONTSERRAT_28};
use crate::model::{LA_W, MONITOR_LINES, Model};
use crate::text::{Align, draw_text};
use core::fmt::Write;
use dm_core::i2cemu::EMU_NAME;
use dm_core::target::FixedStr;
use dm_core::ui::{I2cRole, IoType, Page, PortMode, PortRow, PortView, Ui};

/// Height of the monitor's box (`MONITOR_H`).
pub const MONITOR_H: i32 = 132;
/// Left edge and top of the monitor and the live text (`lv_obj_set_pos(…, 28, 50)`).
const LIVE_X: i32 = 28;
const LIVE_Y: i32 = 50;
/// Width of the monitor and the live text.
const LIVE_W: i32 = 240;
/// Height of the logic view's trace area (`LA_H`).
pub const LA_H: i32 = 104;
/// Left edge of the traces, right of the pin names (`LA_X`).
pub const LA_X: i32 = 34;
/// Top edge of the traces (`LA_Y`).
pub const LA_Y: i32 = 46;
/// Samples per window at 4 MS/s, by zoom (`k_la_span`).
pub const LA_SPAN: [u32; 4] = [400, 4000, 20000, 80000];
/// Names of the windows (`k_la_span_name`).
pub const LA_SPAN_NAME: [&str; 4] = ["100 µs", "1 ms", "5 ms", "20 ms"];
// Rows of the two lanes: pin 1 high / low, pin 2 high / low (`LA_HI1`, `LA_LO1`, …).
const LANES: [(u8, u8, i32, i32); 2] = [(1, 2, 8, 40), (4, 8, 58, 90)];

/// The port's live view is the scrollback (`port_shows_log`): the UART log and the I²C
/// sniffer / device log.
#[must_use]
pub fn shows_log(ui: &Ui) -> bool {
    if ui.port_view == PortView::Logic {
        return false;
    }
    (ui.port_mode == PortMode::Uart && ui.port_view == PortView::Main)
        || ui.port_view == PortView::Log
}

/// The display view is on screen (`display_view`): on the Port page only — `dmctl view` /
/// another page leaves the port's view set, and without the page check the display view kept the
/// UART's bytes and drew its picture over the page asked for (found on HW).
#[must_use]
pub fn display_view(ui: &Ui) -> bool {
    ui.page == Page::Port
        && ui.port_live
        && ui.port_view == PortView::Display
        && ui.port_mode == PortMode::Uart
}

/// The capture window of the logic view (`update_logic`): for a capture of `samples` samples
/// with the trigger at sample `trig`, and the time base `zoom`, returns `(first, span,
/// trigger_x)`: the first sample shown, the samples shown, and the column of the trigger
/// (a fifth of the window in), if inside the `LA_W` columns. Feed `first` / `span` to
/// [`dm_core::la::columns`] with `LA_W` output columns.
#[must_use]
pub fn la_window(samples: usize, trig: usize, zoom: i32) -> (usize, usize, Option<i32>) {
    let n = samples as i64;
    let span = i64::from(LA_SPAN[zoom.clamp(0, 3) as usize]).min(n).max(1);
    let a = trig as i64 - span / 5;
    let a = if a < 0 { 0 } else { a.min(n - span).max(0) };
    let tx = (trig as i64 - a) * LA_W as i64 / span;
    let tx = (0..LA_W as i64).contains(&tx).then_some(tx as i32);
    (a as usize, span as usize, tx)
}

/// The text under the logic view's traces (`update_logic`): the newest three whole log lines,
/// oldest first, one display row (33 characters) each — a sniffed transaction as its address and
/// meaning ("0x77 BMP280: …"), else the line's start. `line(back)` gives the scrollback line
/// `back` from the newest as `(flags, text)`; pieces of a line too long for one slot
/// ([`dm_core::uartlog::F_CONT`]) are joined back first. At most 12 slots are read.
pub fn logic_tail<'a>(
    mut line: impl FnMut(u32) -> Option<(u8, &'a [u8])>,
) -> FixedStr<{ crate::model::LA_TAIL }> {
    const W: usize = 2 * dm_core::uartlog::LINE_MAX;
    const ROW: usize = 33;
    let mut whole = [[0u8; W]; 3];
    let mut wlen = [0usize; 3];
    let mut nw = 0;
    let mut cur = [0u8; W];
    let mut cn = 0usize;
    for back in 0..12 {
        if nw == 3 {
            break;
        }
        let Some((flags, text)) = line(back) else {
            break;
        };
        let text = &text[..text.len().min(W)];
        let l = text.len();
        if cn + l > W {
            cn = W - l; // an overlong line: keep its head
        }
        cur.copy_within(0..cn, l);
        cur[..l].copy_from_slice(text);
        cn += l;
        if flags & dm_core::uartlog::F_CONT == 0 {
            whole[nw][..cn].copy_from_slice(&cur[..cn]);
            wlen[nw] = cn;
            nw += 1;
            cn = 0;
        }
    }
    let mut out = [0u8; crate::model::LA_TAIL];
    let mut on = 0;
    for k in (0..nw).rev() {
        let one = &whole[k][..wlen[k]];
        let mut row = [0u8; ROW];
        let mut rn = 0;
        let mut push = |b: &[u8]| {
            for &c in b {
                if rn < ROW {
                    row[rn] = c;
                    rn += 1;
                }
            }
        };
        match one.windows(4).position(|w| w == b"  = ") {
            Some(e) if one.starts_with(b"0x") => {
                push(&one[..one.len().min(4)]);
                push(b" ");
                push(&one[e + 4..]);
            }
            _ => push(one),
        }
        if on + rn + 1 < out.len() {
            if on > 0 {
                out[on] = b'\n';
                on += 1;
            }
            out[on..on + rn].copy_from_slice(&row[..rn]);
            on += rn;
        }
    }
    FixedStr::from_bytes(&out[..on])
}

/// Draws the Port page. `frame` is the display view's newest picture, if the board has sent one
/// (then the view shows it instead of the "no frames" text).
pub fn draw(ui: &Ui, m: &Model, canvas: &mut Canvas, frame: Option<&dyn FrameSource>) {
    canvas.fill(COL_BG);
    if display_view(ui) {
        draw_display(ui, m, canvas, frame);
        return;
    }
    let mut title: FixedStr<24> = FixedStr::new();
    let _ = write!(
        title,
        "{}{}",
        ui.port_mode.name(),
        if ui.port_live { "" } else { " settings" }
    );
    draw_label(
        canvas,
        &MONTSERRAT_28,
        title.as_str(),
        SCREEN,
        Anchor::TopMid,
        (0, 10),
        Align::Center,
        COL_UART,
    );
    let mut info: FixedStr<96> = FixedStr::new();
    if !ui.port_live {
        draw_rows(ui, m, canvas);
        let _ = info.write_str("click = change, hold = back");
    } else if ui.port_view == PortView::Logic {
        draw_logic(ui, m, canvas);
        let _ = write!(
            info,
            "{}  {}",
            LA_SPAN_NAME[ui.la_zoom.clamp(0, 3) as usize],
            if m.la.host {
                "PC capture"
            } else {
                "wheel = time"
            }
        );
    } else if !shows_log(ui) {
        draw_live_text(m, canvas);
        let _ = info.write_str("click = settings");
    } else {
        let count = m.log_count;
        let scroll = if ui.uart_scroll > 0 && ui.uart_scroll as u32 >= count {
            count.saturating_sub(1) as i32
        } else {
            ui.uart_scroll
        };
        if scroll > 0 {
            let _ = write!(info, "-{scroll} / {count} lines");
        } else if ui.port_mode == PortMode::I2c {
            let _ = write!(
                info,
                "I2C {}: {} transactions",
                ui.i2c_role.name(),
                m.i2c_transactions
            );
        } else {
            let _ = write!(
                info,
                "RX {} B  {}",
                m.rx_bytes,
                if m.pc_open { "PC open" } else { "PC closed" }
            );
        }
        draw_monitor(ui, m, canvas);
    }
    draw_label(
        canvas,
        &MONTSERRAT_14,
        info.as_str(),
        SCREEN,
        Anchor::BottomMid,
        (0, -10),
        Align::Center,
        COL_DIM,
    );
}

/// The label of a settings row (`label[]` in `render_page`).
fn row_label(row: PortRow) -> &'static str {
    match row {
        PortRow::Port => "Port",
        PortRow::Mode => "Mode",
        PortRow::Baud => "Baud",
        PortRow::Time => "Timestamps",
        PortRow::IoType => "Type",
        PortRow::I2cRole => "Role",
        PortRow::I2cEmu => "Device",
        PortRow::View => "View",
        PortRow::DispFit => "Fit",
    }
}

fn draw_rows(ui: &Ui, m: &Model, canvas: &mut Canvas) {
    let (rows, n) = ui.port_rows();
    for (i, &row) in rows.iter().take(n).enumerate() {
        let r = Rect::new(30, 42 + 34 * i as i32, 236, 32);
        let sel = ui.port_sel == i as i32;
        draw_box(canvas, r, BOX_RADIUS, sel.then_some(COL_ACCENT));
        // padding: 8 px at the sides, none above and below (the 28 px value overflows)
        let inner = Rect::new(
            r.x + BORDER_W + 8,
            r.y + BORDER_W,
            r.w - 2 * (BORDER_W + 8),
            r.h - 2 * BORDER_W,
        );
        let mut buf: FixedStr<24> = FixedStr::new();
        let value: &str = match row {
            PortRow::Port => super::menu::target_name(ui),
            PortRow::Mode => ui.port_mode.name(),
            PortRow::Baud => {
                let _ = write!(buf, "{}", m.baud);
                buf.as_str()
            }
            PortRow::Time => {
                if ui.uart_ts {
                    "on"
                } else {
                    "off"
                }
            }
            PortRow::IoType => IoType::NAMES[ui.io_type as usize],
            PortRow::I2cRole => I2cRole::NAMES[ui.i2c_role as usize],
            PortRow::View => ui.view_name(),
            PortRow::DispFit => {
                if ui.disp_inside {
                    "inside"
                } else {
                    "fill"
                }
            }
            PortRow::I2cEmu => EMU_NAME[ui.i2c_emu.min(EMU_NAME.len() - 1)],
        };
        draw_label(
            canvas,
            &MONTSERRAT_20,
            row_label(row),
            inner,
            Anchor::LeftMid,
            (0, 0),
            Align::Left,
            COL_DIM,
        );
        draw_label(
            canvas,
            &MONTSERRAT_28,
            value,
            inner,
            Anchor::RightMid,
            (0, 0),
            Align::Right,
            COL_FG,
        );
    }
}

/// The I²C / IO live text: wrapped at 240 px from (28, 50).
fn draw_live_text(m: &Model, canvas: &mut Canvas) {
    let font = &MONTSERRAT_14;
    let text = m.port_live.as_str();
    let mut y = LIVE_Y;
    wrap_rows(font, text, LIVE_W, |a, b| {
        draw_text(canvas, font, &text[a..b], LIVE_X, y, COL_FG);
        y += i32::from(font.line_height);
    });
}

/// One scrollback line as the monitor shows it: the dimmed timestamp (`"12.345 "`) and the text.
struct MonLine {
    text: FixedStr<128>,
    /// Bytes of `text` that are the timestamp.
    ts: usize,
}

fn mon_line(ui: &Ui, m: &Model, k: usize) -> MonLine {
    let l = &m.mon_lines[k];
    let mut text: FixedStr<128> = FixedStr::new();
    let mut ts = 0;
    if ui.uart_ts {
        let _ = write!(text, "{}.{:03} ", l.t_ms / 1000, l.t_ms % 1000);
        ts = text.len();
    }
    text.push_bytes(FixedStr::<96>::from_bytes(l.text()).as_str().as_bytes());
    MonLine { text, ts }
}

/// The monitor: the newest whole lines that fit the 132 px box, wrapped at 240 px, the last one
/// at the bottom; the oldest are dropped until it fits (`show_monitor_lines`).
fn draw_monitor(ui: &Ui, m: &Model, canvas: &mut Canvas) {
    let font: &Font = &MONTSERRAT_14;
    let lh = i32::from(font.line_height);
    let n = m.mon_len.min(MONITOR_LINES);
    let saved = canvas.clip();
    canvas.set_clip(Some(
        Rect::new(LIVE_X, LIVE_Y, LIVE_W, MONITOR_H).intersect(saved),
    ));
    if n == 0 {
        // the spangroup is bottom aligned, so is this one line
        let y = LIVE_Y + MONITOR_H - lh;
        draw_text(canvas, font, "(no data from target)", LIVE_X, y, COL_FG);
        canvas.set_clip(Some(saved));
        return;
    }
    let lines: [MonLine; MONITOR_LINES] = core::array::from_fn(|k| {
        if k < n {
            mon_line(ui, m, k)
        } else {
            MonLine {
                text: FixedStr::new(),
                ts: 0,
            }
        }
    });
    let rows: [i32; MONITOR_LINES] = core::array::from_fn(|k| {
        if k < n {
            wrap_count(font, lines[k].text.as_str(), LIVE_W).max(1)
        } else {
            0
        }
    });
    // drop the oldest whole lines until the rest fits (the newest always stays)
    let mut first = 0;
    while first + 1 < n && rows[first..n].iter().sum::<i32>() * lh > MONITOR_H {
        first += 1;
    }
    let mut y = LIVE_Y + MONITOR_H - rows[first..n].iter().sum::<i32>() * lh;
    for l in &lines[first..n] {
        let text = l.text.as_str();
        let mut any = false;
        wrap_rows(font, text, LIVE_W, |a, b| {
            any = true;
            let mut pen = LIVE_X;
            if a < l.ts {
                let e = b.min(l.ts);
                pen += draw_text(canvas, font, &text[a..e], pen, y, COL_DIM);
            }
            if b > l.ts {
                draw_text(canvas, font, &text[a.max(l.ts)..b], pen, y, COL_FG);
            }
            y += lh;
        });
        if !any {
            y += lh;
        }
    }
    canvas.set_clip(Some(saved));
}

fn draw_logic(ui: &Ui, m: &Model, canvas: &mut Canvas) {
    let i2c = ui.port_mode == PortMode::I2c;
    let names: [&str; 2] = if i2c {
        ["SCL", "SDA"]
    } else if ui.grove {
        ["1", "2"]
    } else {
        ["D6", "D7"]
    };
    for (k, name) in names.into_iter().enumerate() {
        draw_label_in(
            canvas,
            &MONTSERRAT_14,
            name,
            (2, LA_Y + LANES[k].2 + 8),
            LA_X - 2,
            Align::Left,
            COL_DIM,
        );
    }
    // the traces: an opaque black canvas of its own
    let area = Rect::new(LA_X, LA_Y, LA_W as i32, LA_H);
    canvas.fill_rect(area, COL_BG);
    if m.la.have {
        if let Some(tx) = m.la.trig_x.filter(|&t| (0..LA_W as i32).contains(&t)) {
            vline(canvas, LA_X + tx, LA_Y, LA_H, COL_GRID);
        }
        let colors = [COL_UART, COL_WARN];
        let mut last = [-1i32; 2]; // each lane's level in the previous column
        for (x, &col) in m.la.cols.iter().enumerate() {
            let px = LA_X + x as i32;
            for (k, &(hi, lo, yh, yl)) in LANES.iter().enumerate() {
                let (h, l) = (col & hi != 0, col & lo != 0);
                if (h && l) || (last[k] >= 0 && last[k] != i32::from(h)) {
                    vline(canvas, px, LA_Y + yh, yl - yh + 2, colors[k]);
                }
                if !(h && l) {
                    let y = if h { yh } else { yl };
                    vline(canvas, px, LA_Y + y, 2, colors[k]);
                }
                last[k] = if h && l { -1 } else { i32::from(h) };
            }
        }
    }
    // the tail of the log: one row per line, clipped
    let saved = canvas.clip();
    let clip = Rect::new(LA_X, LA_Y + LA_H + 4, LA_W as i32, 3 * 16);
    canvas.set_clip(Some(clip.intersect(saved)));
    draw_label_in(
        canvas,
        &MONTSERRAT_14,
        m.la.tail.as_str(),
        (clip.x, clip.y),
        clip.w,
        Align::Left,
        COL_FG,
    );
    canvas.set_clip(Some(saved));
}

fn draw_display(ui: &Ui, m: &Model, canvas: &mut Canvas, frame: Option<&dyn FrameSource>) {
    if let Some(f) = frame {
        draw_frame(canvas, f, if ui.disp_inside { m.corner_r } else { 0 });
        return;
    }
    let mut text: FixedStr<96> = FixedStr::new();
    let _ = write!(
        text,
        "no frames at {} Bd\n(the board's rate: dmctl baud N)",
        m.baud
    );
    let (w, h) = crate::draw::label_size(&MONTSERRAT_14, text.as_str());
    let pos = place(SCREEN, Anchor::Center, w, h, 0, 0);
    draw_label_in(
        canvas,
        &MONTSERRAT_14,
        text.as_str(),
        pos,
        w,
        Align::Center,
        COL_DIM,
    );
}
