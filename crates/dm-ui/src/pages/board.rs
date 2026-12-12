//! The Board page (`build_board`, `update_board`, `update_pins`): the summary of the board in
//! the XIAO socket as label / value rows, or (board view 1) its pins drawn as the XIAO sits in
//! the Mate.

use super::util::{draw_box, draw_dots};
use crate::draw::{
    Anchor, COL_ACCENT, COL_BG, COL_DIM, COL_FG, COL_GRID, Readout, SCREEN, draw_label,
    draw_label_in, draw_readout, place,
};
use crate::fb::{Canvas, Rect};
use crate::fonts::{MONTSERRAT_14, MONTSERRAT_14_TABULAR, MONTSERRAT_20, MONTSERRAT_28};
use crate::model::{Model, si_cols};
use crate::text::Align;
use core::fmt::Write;
use dm_core::nrfpins::{PINS, Pin};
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

/// Number of text lines of a pin's cell: name, level, role.
const CELL_LINES: i32 = 3;
/// The pins drawing's extent, the box that turns with the rotation: left edge (the USB
/// connector), right edge, top (the top row's first line), bottom (the bottom row's last line).
const BLOCK_X0: i32 = PIN_X0 - 14;
const BLOCK_X1: i32 = PIN_X0 + 7 * PIN_W;
const BLOCK_Y0: i32 = PIN_EDGE_TOP - CELL_LINES * PIN_LINE - 2;
const BLOCK_Y1: i32 = PIN_EDGE_BOT + 2 + CELL_LINES * PIN_LINE;

/// A rectangle of the pins drawing as the display shows it: as laid out when `rotated` is false,
/// else turned 180 degrees about the drawing's own box, so the board matches the Mate standing
/// the other way round (rotation 180 degrees: the USB connector on the right, the top row of
/// pins at the bottom). Only positions turn, text is drawn upright by the caller.
#[must_use]
pub const fn arranged(r: Rect, rotated: bool) -> Rect {
    if rotated {
        Rect::new(
            BLOCK_X0 + BLOCK_X1 - r.x - r.w,
            BLOCK_Y0 + BLOCK_Y1 - r.y - r.h,
            r.w,
            r.h,
        )
    } else {
        r
    }
}

/// The text cell `line` (0 name, 1 level, 2 role) of the pin in `slot` ([`pin_slot`]), as laid
/// out for the normal orientation: the bottom row's lines go down from the edge, the top row's
/// the other way round.
#[must_use]
pub const fn cell_rect(slot: usize, line: i32) -> Rect {
    let top = slot >= 7;
    let col = if top { slot - 7 } else { slot } as i32;
    let row = if top { CELL_LINES - 1 - line } else { line };
    let y = if top {
        PIN_EDGE_TOP - CELL_LINES * PIN_LINE + row * PIN_LINE - 2
    } else {
        PIN_EDGE_BOT + 2 + row * PIN_LINE
    };
    Rect::new(PIN_X0 + col * PIN_W, y, PIN_W, PIN_LINE)
}

/// The cell of pin `Dd` in the pins view (`pin_slot`): 0..6 along the bottom edge, 7..13 along
/// the top (7..9 are the power pins 5V / GND / 3V3, D7..D10 are 13..10).
#[must_use]
pub const fn pin_slot(d: usize) -> usize {
    if d <= 6 { d } else { 20 - d }
}

/// The supply field: the value cells of the three power pins (5V, GND, 3V3: slots 7..9, the level
/// and role lines) merged into one wide field, as laid out for the normal orientation. Line 1 is
/// the supply voltage the Mate gives the board, line 2 the current through the board's ground.
#[must_use]
pub const fn supply_field() -> Rect {
    let first = cell_rect(7, 2); // the top row's outermost line, its left column
    let last = cell_rect(9, 1); // the line above the names, its right column
    Rect::new(
        first.x,
        first.y,
        last.x + last.w - first.x,
        last.y + last.h - first.y,
    )
}

/// The columns of the supply field's two lines, centred in the field: the number right-aligned,
/// the unit from a fixed edge (as the Power page's readouts, so the digits do not jump).
const SUPPLY_COLS: Readout = Readout::at(supply_field().x + 14, 50, 4);

/// What a pin's cell shows: the name, the level and its colour, the role and its colour. A pin
/// not read yet (`None`) shows its name and "-" placeholders, so the arrangement is the same
/// before and after the first SWD read and only the values change.
#[must_use]
pub fn pin_cell(
    d: usize,
    pin: Option<&Pin>,
) -> (FixedStr<4>, &'static str, u16, &'static str, u16) {
    let mut name: FixedStr<4> = FixedStr::new();
    let _ = write!(name, "D{d}");
    let Some(p) = pin else {
        return (name, "-", COL_DIM, "-", COL_DIM);
    };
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
    (name, level, lc, role, COL_FG)
}

/// Whether the pins view should say there is no nRF52840 to read: only once the probe has
/// finished without finding one. Before that (not probed yet, probing, busy) the view is just
/// waiting for its first read, which must not flash a message.
#[must_use]
pub fn pins_unreadable(m: &Model) -> bool {
    m.pins.is_none()
        && m.target.state == State::Done
        && !(m.target.probe.swd && m.target.probe.chip.as_str().starts_with("nRF52840"))
}

/// Draws the Board page (the summary or the pins, by `ui.board_view`).
pub fn draw(ui: &Ui, m: &Model, canvas: &mut Canvas) {
    canvas.fill(COL_BG);
    if ui.board_view == BOARD_VIEW_PINS {
        draw_pins(m, ui.rotation == 1, canvas);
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

fn draw_pins(m: &Model, rotated: bool, canvas: &mut Canvas) {
    // the board's outline with the USB connector on its left
    let outline = arranged(
        Rect::new(
            PIN_X0 + 2,
            PIN_EDGE_TOP,
            PIN_W * 7 - 4,
            PIN_EDGE_BOT - PIN_EDGE_TOP,
        ),
        rotated,
    );
    draw_box(canvas, outline, 8, Some(COL_GRID));
    let usb = arranged(
        Rect::new(
            PIN_X0 - 14,
            PIN_EDGE_TOP + 16,
            16,
            PIN_EDGE_BOT - PIN_EDGE_TOP - 32,
        ),
        rotated,
    );
    draw_box(canvas, usb, 3, Some(COL_GRID));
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

    // cells: bottom row name / level / role going down, top row the other way round; the whole
    // arrangement turns with the rotation
    let cell = |canvas: &mut Canvas, slot: usize, c: i32, text: &str, color: u16| {
        let r = arranged(cell_rect(slot, c), rotated);
        cell_text(canvas, text, r.x, r.y, color);
    };
    for (i, name) in ["5V", "GND", "3V3"].into_iter().enumerate() {
        cell(canvas, 7 + i, 0, name, COL_DIM);
    }
    // the whole arrangement at once: every pin's name and cells, "-" until the read arrives
    for d in 0..PINS {
        let p = m
            .pins
            .as_ref()
            .and_then(|pins| pins.iter().find(|p| usize::from(p.d) == d));
        let (name, level, lc, role, rc) = pin_cell(d, p);
        let slot = pin_slot(d);
        cell(canvas, slot, 0, name.as_str(), COL_DIM);
        cell(canvas, slot, 1, level, lc);
        cell(canvas, slot, 2, role, rc);
    }
    draw_supply(m, rotated, canvas);
    status_line(
        canvas,
        if pins_unreadable(m) {
            "needs an nRF52840 on SWD"
        } else {
            "click = read again"
        },
    );
}

/// The supply field: U and I as the Power page shows them, "-" without an INA228 reading.
fn draw_supply(m: &Model, rotated: bool, canvas: &mut Canvas) {
    let field = arranged(supply_field(), rotated);
    let dx = field.x - supply_field().x;
    let cols = Readout {
        num_right: SUPPLY_COLS.num_right + dx,
        num_w: SUPPLY_COLS.num_w,
        unit_x: SUPPLY_COLS.unit_x + dx,
    };
    let lines = if m.ina_ok {
        [(m.disp_voltage_v, "V"), (m.disp_current_a, "A")].map(|(v, u)| si_cols(v, u))
    } else {
        [("-", ""), ("-", "")].map(|(n, u)| {
            (
                FixedStr::from_bytes(n.as_bytes()),
                FixedStr::from_bytes(u.as_bytes()),
            )
        })
    };
    for (k, (num, unit)) in lines.iter().enumerate() {
        draw_readout(
            canvas,
            &MONTSERRAT_14_TABULAR,
            num.as_str(),
            unit.as_str(),
            cols,
            field.y + k as i32 * PIN_LINE,
            COL_FG,
        );
    }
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
