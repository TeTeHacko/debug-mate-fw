//! The Board page (`build_board`, `update_board`, `update_pins`): the summary of the board in
//! the XIAO socket as label / value rows, or (board view 1) its pins drawn as the XIAO sits in
//! the Mate.

use super::util::{draw_box, draw_dots};
use crate::draw::{
    Anchor, COL_ACCENT, COL_BG, COL_DIM, COL_FG, COL_GRID, SCREEN, draw_label, draw_label_in, place,
};
use crate::fb::{Canvas, Rect};
use crate::fonts::{MONTSERRAT_14, MONTSERRAT_20, MONTSERRAT_28};
use crate::model::Model;
use crate::text::Align;
use core::fmt::Write;
use dm_core::nrfpins::PINS;
use dm_core::target::{Desc, FixedStr, ROWS, rows};
use dm_core::targetprobe::State;
use dm_core::ui::{BOARD_VIEW_PINS, Ui};

/// Y of the first summary row (`BOARD_ROW_Y`).
const ROW_Y: i32 = 42;
/// Pitch of the summary rows (`BOARD_ROW_H`).
const ROW_H: i32 = 24;
/// Left edge of the pins' columns (`PIN_X0`).
pub const PIN_X0: i32 = 32;
/// Width of a pin column (`PIN_W`).
pub const PIN_W: i32 = 34;
/// Height of a pin's text line (`PIN_LINE`).
pub const PIN_LINE: i32 = 16;
/// Top edge of the board's outline (`PIN_EDGE_TOP`).
pub const PIN_EDGE_TOP: i32 = 80;
/// Bottom edge of the board's outline (`PIN_EDGE_BOT`).
pub const PIN_EDGE_BOT: i32 = 140;

/// The cell of pin `Dd` in the pins view (`pin_slot`): 0..6 along the bottom edge, 7..13 along
/// the top (7..9 are the power pins 5V / GND / 3V3, D7..D10 are 13..10).
#[must_use]
pub const fn pin_slot(d: usize) -> usize {
    if d <= 6 { d } else { 20 - d }
}

/// Draws the Board page (the summary or the pins, by `ui.board_view`).
pub fn draw(ui: &Ui, m: &Model, canvas: &mut Canvas) {
    canvas.fill(COL_BG);
    if ui.board_view == BOARD_VIEW_PINS {
        draw_pins(m, canvas);
    } else {
        draw_summary(m, canvas);
    }
}

fn status_line(canvas: &mut Canvas, text: &str) {
    draw_label(
        canvas,
        &MONTSERRAT_14,
        text,
        SCREEN,
        Anchor::BottomMid,
        (0, -10),
        Align::Center,
        COL_DIM,
    );
}

fn title(canvas: &mut Canvas) {
    draw_label(
        canvas,
        &MONTSERRAT_28,
        "BOARD",
        SCREEN,
        Anchor::TopMid,
        (0, 6),
        Align::Center,
        COL_ACCENT,
    );
}

fn none(canvas: &mut Canvas, text: &str) {
    draw_label(
        canvas,
        &MONTSERRAT_20,
        text,
        SCREEN,
        Anchor::Center,
        (0, 0),
        Align::Center,
        COL_DIM,
    );
}

fn draw_summary(m: &Model, canvas: &mut Canvas) {
    title(canvas);
    let t = &m.target;
    let p = &t.probe;
    let desc = Desc {
        chip: p.chip.as_str(),
        uart_chip: t.uart.chip.as_str(),
        firmware: p.firmware.as_str(),
        uart_firmware: t.uart.firmware.as_str(),
        bootloader: p.bootloader.as_str(),
        uart_bootloader: t.uart.bootloader.as_str(),
        present: t.present,
        probed: t.state == State::Done,
        swd: p.swd,
        idcode: p.idcode,
        cpuid: p.cpuid,
        deviceid: p.deviceid,
    };
    let rows = rows(&desc);
    for (i, row) in rows.as_slice().iter().enumerate().take(ROWS) {
        let y = ROW_Y + ROW_H * i as i32;
        draw_label_in(
            canvas,
            &MONTSERRAT_14,
            row.label,
            (24, y + 2),
            44,
            Align::Right,
            COL_DIM,
        );
        let (font, vy) = if i == 0 {
            (&MONTSERRAT_20, y - 2)
        } else {
            (&MONTSERRAT_14, y + 2)
        };
        draw_dots(
            canvas,
            font,
            row.value.as_str(),
            (76, vy),
            204,
            Align::Left,
            COL_FG,
        );
    }
    if rows.is_empty() {
        none(canvas, "no board in the XIAO socket");
    }
    status_line(
        canvas,
        match t.state {
            State::Probing => "probing over SWD...",
            State::Busy => "SWD in use by the host, retrying",
            State::Done => "click = probe again", // narrow: the bottom corners are rounded
            State::Idle => "click = probe",
        },
    );
}

fn draw_pins(m: &Model, canvas: &mut Canvas) {
    // the board's outline with the USB connector on its left
    let outline = Rect::new(
        PIN_X0 + 2,
        PIN_EDGE_TOP,
        PIN_W * 7 - 4,
        PIN_EDGE_BOT - PIN_EDGE_TOP,
    );
    draw_box(canvas, outline, 8, Some(COL_GRID));
    draw_box(
        canvas,
        Rect::new(
            PIN_X0 - 14,
            PIN_EDGE_TOP + 16,
            16,
            PIN_EDGE_BOT - PIN_EDGE_TOP - 32,
        ),
        3,
        Some(COL_GRID),
    );
    let (w, h) = (
        MONTSERRAT_14.text_width("XIAO nRF52840"),
        i32::from(MONTSERRAT_14.line_height),
    );
    let (cx, cy) = place(outline, Anchor::Center, w, h, 0, 0);
    draw_label_in(
        canvas,
        &MONTSERRAT_14,
        "XIAO nRF52840",
        (cx, cy),
        w,
        Align::Left,
        COL_DIM,
    );

    // cells: bottom row name / level / role going down, top row the other way round
    let cell = |canvas: &mut Canvas, slot: usize, c: i32, text: &str, color: u16| {
        let top = slot >= 7;
        let col = if top { slot - 7 } else { slot } as i32;
        let line = if top { 2 - c } else { c };
        let y = if top {
            PIN_EDGE_TOP - 3 * PIN_LINE + line * PIN_LINE - 2
        } else {
            PIN_EDGE_BOT + 2 + line * PIN_LINE
        };
        cell_text(canvas, text, PIN_X0 + col * PIN_W, y, color);
    };
    for (i, name) in ["5V", "GND", "3V3"].into_iter().enumerate() {
        cell(canvas, 7 + i, 0, name, COL_DIM);
    }
    let ok = m.pins.is_some();
    if let Some(pins) = &m.pins {
        for p in pins.iter().take(PINS) {
            let slot = pin_slot(usize::from(p.d));
            let mut name: FixedStr<4> = FixedStr::new();
            let _ = write!(name, "D{}", p.d);
            let (level, lc) = match p.level {
                Some(true) => ("H", COL_ACCENT),
                Some(false) => ("L", COL_FG),
                None => ("-", COL_DIM),
            };
            let role = if p.func.starts_with("PWM") {
                "PWM"
            } else {
                p.role
            };
            cell(canvas, slot, 0, name.as_str(), COL_DIM);
            cell(canvas, slot, 1, level, lc);
            cell(canvas, slot, 2, role, COL_FG);
        }
    }
    if !ok {
        none(canvas, "needs an nRF52840 on SWD");
    }
    status_line(
        canvas,
        if ok {
            "click = read again"
        } else {
            "click = try again"
        },
    );
}

/// A pin's cell text: centered in the column, clipped to it (`LV_LABEL_LONG_MODE_CLIP`).
fn cell_text(canvas: &mut Canvas, text: &str, x: i32, y: i32, color: u16) {
    let saved = canvas.clip();
    canvas.set_clip(Some(
        Rect::new(x, y, PIN_W, i32::from(MONTSERRAT_14.line_height)).intersect(saved),
    ));
    draw_label_in(
        canvas,
        &MONTSERRAT_14,
        text,
        (x, y),
        PIN_W,
        Align::Center,
        color,
    );
    canvas.set_clip(Some(saved));
}
