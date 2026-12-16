//! The home menu (`build_menu`, `update_menu_uart`, `update_menu_icons`): two tiles (the port
//! and the power meter), the board bubble under them, and the PC status line at the bottom.

use crate::draw::{
    Anchor, Border, COL_ACCENT, COL_BG, COL_BORDER, COL_BOX, COL_DIM, COL_FG, COL_GRID, COL_POWER,
    COL_UART, COL_WARN, Readout, SCREEN, Span, draw_label, draw_label_in, draw_readout,
    draw_rich_label, label_size, place, rounded_rect,
};
use crate::fb::{Canvas, Rect};
use crate::fonts::{MONTSERRAT_14, MONTSERRAT_20, MONTSERRAT_20_TABULAR, MONTSERRAT_28};
use crate::model::{Model, si_cols};
use crate::text::{Align, draw_text};
use core::fmt::Write;
use dm_core::client::Icon;
use dm_core::pcbar::{PIECES, PcAct, Symbol};
use dm_core::target::FixedStr;
use dm_core::ui::{MenuItem, PortMode, Ui};

/// Border width of every box (`make_box`).
const BORDER_W: i32 = 3;
/// Padding inside a box (`make_box`).
const PAD: i32 = 8;
/// Width of the board bubble's text lines.
const LINE_W: i32 = 208;

/// The port's name on the tile and the settings: `"Grove"` or `"XIAO"` (`target_name`); the
/// pull-ups have their own settings row.
#[must_use]
pub fn target_name(ui: &Ui) -> &'static str {
    if ui.grove { "Grove" } else { "XIAO" }
}

fn box_border(selected: bool, color: u16) -> Border {
    Border {
        color: if selected { color } else { COL_BORDER },
        width: BORDER_W,
    }
}

/// `make_tile`: a 132 x 124 box with a 28 px title and a 20 px three-line info label.
fn tile(
    canvas: &mut Canvas,
    x: i32,
    title: &str,
    color: u16,
    selected: bool,
    info: impl FnOnce(&mut Canvas, Rect),
) {
    let r = Rect::new(x, 16, 132, 124);
    rounded_rect(
        canvas,
        r,
        36,
        Some(COL_BOX),
        Some(box_border(selected, color)),
    );
    let inner = inset(r, BORDER_W + PAD);
    draw_label(
        canvas,
        &MONTSERRAT_28,
        title,
        inner,
        Anchor::TopMid,
        (0, -2),
        Align::Center,
        color,
    );
    info(canvas, inner);
}

fn inset(r: Rect, by: i32) -> Rect {
    Rect::new(r.x + by, r.y + by, r.w - 2 * by, r.h - 2 * by)
}

/// A label `LINE_W` wide, `font` high, centered text, its text cut with `...` when wider
/// (`LV_LABEL_LONG_MODE_DOTS`) or scrolled by `scroll` px (`SCROLL_CIRCULAR`).
fn bubble_line(canvas: &mut Canvas, text: &str, parent: Rect, dy: i32, scroll: Option<i32>) {
    let font = &MONTSERRAT_14;
    let (x, y) = place(
        parent,
        Anchor::TopMid,
        LINE_W,
        i32::from(font.line_height),
        0,
        dy,
    );
    let saved = canvas.clip();
    canvas.set_clip(Some(
        Rect::new(x, y, LINE_W, i32::from(font.line_height)).intersect(saved),
    ));
    let w = font.text_width(text);
    if w <= LINE_W {
        draw_label_in(canvas, font, text, (x, y), LINE_W, Align::Center, COL_DIM);
    } else if let Some(s) = scroll {
        // circular: the text, a gap, the text again
        let gap = 3 * font.text_width(" ") * 2;
        let period = w + gap;
        let ofs = s.rem_euclid(period);
        draw_text(canvas, font, text, x - ofs, y, COL_DIM);
        draw_text(canvas, font, text, x - ofs + period, y, COL_DIM);
    } else {
        let mut cut: FixedStr<64> = FixedStr::new();
        let dots = font.text_width("...");
        let mut used = 0;
        for c in text.chars() {
            let cw = font.text_width(c.encode_utf8(&mut [0; 4]));
            if used + cw + dots > LINE_W {
                break;
            }
            let _ = cut.write_char(c);
            used += cw;
        }
        let _ = cut.write_str("...");
        draw_label_in(
            canvas,
            font,
            cut.as_str(),
            (x, y),
            LINE_W,
            Align::Center,
            COL_DIM,
        );
    }
    canvas.set_clip(Some(saved));
}

/// Draws the home menu.
#[allow(clippy::too_many_lines)] // the layout, top to bottom
pub fn draw(ui: &Ui, model: &Model, canvas: &mut Canvas) {
    canvas.fill(COL_BG);

    // The top margin above the tiles keeps the mark clear of both titles.
    draw_label(
        canvas,
        &MONTSERRAT_14,
        "r",
        SCREEN,
        Anchor::TopMid,
        (0, 0),
        Align::Center,
        COL_FG,
    );

    // The port tile: mode name, target, then baud and the RX / TX words (UART) or the mode's
    // own line (I²C / IO).
    let mode = PortMode::name(ui.port_mode);
    tile(
        canvas,
        12,
        mode,
        COL_UART,
        ui.menu_sel == MenuItem::Port,
        |canvas, inner| {
            let name = target_name(ui);
            if ui.port_mode == PortMode::Uart {
                let mut baud: FixedStr<12> = FixedStr::new();
                let _ = write!(baud, "{}", model.baud);
                let rx = if model.rx_active { COL_UART } else { COL_GRID };
                let tx = if model.tx_active {
                    COL_ACCENT
                } else {
                    COL_GRID
                };
                let l1: [Span; 1] = [(name, COL_FG)];
                let l2: [Span; 1] = [(baud.as_str(), COL_FG)];
                let l3: [Span; 3] = [("RX", rx), ("  ", COL_FG), ("TX", tx)];
                draw_rich_label(
                    canvas,
                    &MONTSERRAT_20,
                    &[&l1, &l2, &l3],
                    inner,
                    Anchor::TopMid,
                    (0, 32),
                    Align::Center,
                );
            } else {
                let l1: [Span; 1] = [(name, COL_FG)];
                let l2: [Span; 1] = [(model.port_tile.as_str(), COL_FG)];
                draw_rich_label(
                    canvas,
                    &MONTSERRAT_20,
                    &[&l1, &l2],
                    inner,
                    Anchor::TopMid,
                    (0, 32),
                    Align::Center,
                );
            }
        },
    );

    // The power tile: the displayed values, one row per quantity with the unit in its own column
    // so nothing moves as they change.
    tile(
        canvas,
        152,
        "POWER",
        COL_POWER,
        ui.menu_sel == MenuItem::Power,
        |canvas, inner| {
            if model.ina_ok {
                let cols = Readout::at(inner.x - 4, 69, 4);
                let vals = [
                    (model.disp_voltage_v, "V"),
                    (model.disp_current_a, "A"),
                    (model.disp_power_w, "W"),
                ];
                for (k, (v, unit)) in vals.into_iter().enumerate() {
                    let (num, un) = si_cols(v, unit);
                    draw_readout(
                        canvas,
                        &MONTSERRAT_20_TABULAR,
                        num.as_str(),
                        un.as_str(),
                        cols,
                        inner.y + 30 + 24 * k as i32,
                        COL_FG,
                    );
                }
            } else {
                draw_label(
                    canvas,
                    &MONTSERRAT_20,
                    "INA228\nerror",
                    inner,
                    Anchor::TopMid,
                    (0, 32),
                    Align::Center,
                    COL_FG,
                );
            }
        },
    );

    // The board bubble: chip, firmware (scrolls when wide), memories.
    let b = Rect::new(24, 148, 248, 72);
    rounded_rect(
        canvas,
        b,
        28,
        Some(COL_BOX),
        Some(box_border(ui.menu_sel == MenuItem::Board, COL_ACCENT)),
    );
    let inner = inset(b, BORDER_W + 4);
    let name = model.board_name.as_str();
    let name_col = if name == "no board" { COL_DIM } else { COL_FG };
    draw_label(
        canvas,
        &MONTSERRAT_20,
        name,
        inner,
        Anchor::TopMid,
        (0, 0),
        Align::Center,
        name_col,
    );
    bubble_line(
        canvas,
        model.board_fw.as_str(),
        inner,
        24,
        Some(model.board_fw_scroll),
    );
    bubble_line(canvas, model.board_mem.as_str(), inner, 24 + 17, None);

    draw_pcbar(model, canvas);
}

/// The PC status line (`update_menu_icons`, `dm_pcbar`): the client's icon (`dm_client`, 14 x 14)
/// while its hello is fresh, then a pictogram (an LVGL symbol of Montserrat 14) per thing the PC
/// does, with its number where it has one, two spaces apart, centered at the bottom of the screen;
/// nothing when the PC does nothing.
fn draw_pcbar(model: &Model, canvas: &mut Canvas) {
    let (pieces, n) = model.pc.pieces();
    if n == 0 && model.client.is_none() {
        return;
    }
    let font = &MONTSERRAT_14;
    let mut texts: [FixedStr<24>; PIECES] = Default::default();
    for (t, p) in texts.iter_mut().zip(&pieces[..n]) {
        let _ = t.write_str(symbol(p.symbol));
        if !p.number.as_str().is_empty() {
            let _ = write!(t, " {}", p.number.as_str());
        }
    }
    let gap = font.text_width("  ");
    let icon_w = if model.client.is_some() {
        ICON as i32
    } else {
        0
    };
    // the pieces and the icon, `gap` between each two of them (as the C row's column padding)
    let items = n as i32 + i32::from(model.client.is_some());
    let total = texts[..n]
        .iter()
        .map(|t| font.text_width(t.as_str()))
        .sum::<i32>()
        + icon_w
        + gap * (items - 1);
    // the row is as high as its tallest item, the icon centred on the text line (C's flex row)
    let line_h = if n == 0 {
        ICON as i32
    } else {
        label_size(font, "").1
    };
    let (mut x, y) = place(SCREEN, Anchor::BottomMid, total, line_h, 0, -2);
    if let Some(icon) = model.client {
        draw_client(canvas, icon, x, y + (line_h - ICON as i32) / 2);
        x += icon_w + gap;
    }
    for (t, p) in texts[..n].iter().zip(&pieces[..n]) {
        x += draw_text(canvas, font, t.as_str(), x, y, color(p.symbol)) + gap;
    }
}

const ICON: usize = dm_core::client::ICON_SIZE;

/// The client's one-bit icon at (x, y): Android green (the accent), the PC blue.
fn draw_client(canvas: &mut Canvas, icon: Icon, x: i32, y: i32) {
    let ink = match icon {
        Icon::Android => COL_ACCENT,
        Icon::Pc => COL_POWER,
    };
    for (dy, row) in icon.rows().iter().enumerate() {
        for (dx, c) in row.bytes().enumerate() {
            if c == b'#' {
                canvas.fill_rect(Rect::new(x + dx as i32, y + dy as i32, 1, 1), ink);
            }
        }
    }
}

/// The pictogram of a piece (`dm_pcbar_style_t`'s symbols).
fn symbol(s: Symbol) -> &'static str {
    match s {
        Symbol::Usb => "\u{F287}",    // LV_SYMBOL_USB
        Symbol::Stream => "\u{F093}", // LV_SYMBOL_UPLOAD
        Symbol::Swd => "\u{F013}",    // LV_SYMBOL_SETTINGS
        Symbol::Act(a) => match a {
            PcAct::Poll => "\u{F021}",   // LV_SYMBOL_REFRESH
            PcAct::Screen => "\u{F06E}", // LV_SYMBOL_EYE_OPEN
            PcAct::Log => "\u{F00B}",    // LV_SYMBOL_LIST
            PcAct::Type => "\u{F11C}",   // LV_SYMBOL_KEYBOARD
            PcAct::Set => "\u{F304}",    // LV_SYMBOL_EDIT
            PcAct::Bus => "\u{F074}",    // LV_SYMBOL_SHUFFLE
            PcAct::La => "\u{F008}",     // LV_SYMBOL_VIDEO
            PcAct::Board => "\u{F01C}",  // LV_SYMBOL_DRIVE
            PcAct::Ota => "\u{F019}",    // LV_SYMBOL_DOWNLOAD
            PcAct::Crash => "\u{F071}",  // LV_SYMBOL_WARNING
        },
    }
}

/// The colour of a piece (`dm_pcbar_style_t`'s colours).
fn color(s: Symbol) -> u16 {
    match s {
        Symbol::Usb => COL_UART,
        Symbol::Stream => COL_POWER,
        Symbol::Swd => COL_ACCENT,
        Symbol::Act(a) => match a {
            PcAct::Poll => COL_DIM,
            PcAct::Screen | PcAct::Set | PcAct::Ota => COL_FG,
            PcAct::Log | PcAct::Type | PcAct::Bus | PcAct::La => COL_UART,
            PcAct::Board => COL_ACCENT,
            PcAct::Crash => COL_WARN,
        },
    }
}
