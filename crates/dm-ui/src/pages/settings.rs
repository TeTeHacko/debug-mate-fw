//! The Settings page: one list of rows, the common ones (backlight, screen saver, back LEDs,
//! rotation, corner radius, boot screen, physical wheel direction) and then the port's own for
//! its mode. The list scrolls by whole rows ([`dm_core::ui::scroll_top`],
//! `ui.port_top`; the selected row in the middle where it can be): [`SETTINGS_VISIBLE`] rows
//! show at once, the title, the firmware's version and the hint stay put. The
//! wheel browses the rows, a click enters the selected row's value (shown in the accent colour,
//! bracketed, while the wheel changes it).

use super::util::{BORDER_W, draw_box};
use crate::draw::{Anchor, COL_ACCENT, COL_BG, COL_DIM, COL_FG, SCREEN, draw_label};
use crate::fb::{Canvas, Rect};
use crate::fonts::{MONTSERRAT_14, MONTSERRAT_20, MONTSERRAT_28};
use crate::model::Model;
use crate::text::Align;
use core::fmt::Write;
use dm_core::i2cemu::EMU_NAME;
use dm_core::leds::BAUD_RATES;
use dm_core::target::FixedStr;
use dm_core::ui::{I2cRole, IoType, PortRow, Row, SETTINGS_VISIBLE, SettingsRow, Ui, scroll_top};

/// Rounding of a row's box.
const ROW_RADIUS: i32 = 14;
/// Top of the first visible row.
pub const ROW_Y: i32 = 56;
/// Distance between the tops of two rows.
pub const ROW_PITCH: i32 = 48;
/// Height of a row.
pub const ROW_H: i32 = 40;
/// Top of the firmware version line: under the last visible row, above the hint.
pub const VERSION_Y: i32 = ROW_Y + ROW_PITCH * (SETTINGS_VISIBLE as i32 - 1) + ROW_H + 2;

/// The row's name on the left.
fn row_label(row: Row) -> &'static str {
    match row {
        Row::Common(SettingsRow::Backlight) => "Backlight",
        Row::Common(SettingsRow::Saver) => "Screen saver",
        Row::Common(SettingsRow::BackLeds) => "Back LEDs",
        Row::Common(SettingsRow::Rotation) => "Rotation",
        Row::Common(SettingsRow::Corner) => "Corner radius",
        Row::Common(SettingsRow::Boot) => "Boot screen",
        Row::Common(SettingsRow::Wheel) => "Wheel",
        Row::Port(PortRow::Port) => "Port",
        Row::Port(PortRow::Mode) => "Mode",
        Row::Port(PortRow::Pullups) => "Pull-ups",
        Row::Port(PortRow::Baud) => "Baud",
        Row::Port(PortRow::Time) => "Timestamps",
        Row::Port(PortRow::IoType) => "Type",
        Row::Port(PortRow::I2cRole) => "Role",
        Row::Port(PortRow::I2cEmu) => "Device",
        Row::Port(PortRow::View) => "View",
        Row::Port(PortRow::DispFit) => "Fit",
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// The value as the row shows it (without the edit brackets).
fn row_value<'a>(row: Row, ui: &Ui, m: &Model, buf: &'a mut FixedStr<16>) -> &'a str {
    match row {
        Row::Common(SettingsRow::Backlight) => {
            let _ = write!(buf, "{} %", ui.backlight);
            buf.as_str()
        }
        Row::Common(SettingsRow::Corner) => {
            let _ = write!(buf, "{} px", ui.corner_r);
            buf.as_str()
        }
        Row::Common(SettingsRow::Boot) => {
            ["Menu", "Power", "Port", "Last"][usize::from(ui.boot_screen.min(3))]
        }
        Row::Common(SettingsRow::Saver) => {
            if ui.saver_min == 0 {
                return "never";
            }
            let _ = write!(buf, "{} min", ui.saver_min);
            buf.as_str()
        }
        Row::Common(SettingsRow::BackLeds) => on_off(ui.back_leds),
        Row::Common(SettingsRow::Wheel) => {
            if ui.wheel_invert {
                "Inverted"
            } else {
                "Normal"
            }
        }
        Row::Common(SettingsRow::Rotation) => {
            if ui.rotation == 0 {
                "0\u{b0}"
            } else {
                "180\u{b0}"
            }
        }
        Row::Port(PortRow::Port) => super::menu::target_name(ui),
        Row::Port(PortRow::Mode) => ui.port_mode.name(),
        Row::Port(PortRow::Pullups) => on_off(ui.pullups),
        Row::Port(PortRow::Baud) => {
            // the draft while it is edited, else the rate in effect
            let rate = if ui.baud_editing() {
                BAUD_RATES[ui.baud_cursor.min(BAUD_RATES.len() - 1)]
            } else {
                m.baud
            };
            let _ = write!(buf, "{rate}");
            buf.as_str()
        }
        Row::Port(PortRow::Time) => on_off(ui.uart_ts_shown()),
        Row::Port(PortRow::IoType) => IoType::NAMES[ui.io_type as usize],
        Row::Port(PortRow::I2cRole) => I2cRole::NAMES[ui.i2c_role as usize],
        Row::Port(PortRow::View) => ui.view_name(),
        Row::Port(PortRow::DispFit) => {
            if ui.disp_inside_shown() {
                "inside"
            } else {
                "fill"
            }
        }
        Row::Port(PortRow::I2cEmu) => EMU_NAME[ui.i2c_emu.min(EMU_NAME.len() - 1)],
    }
}

/// Draws the settings list (the port page's settings view).
pub fn draw(ui: &Ui, m: &Model, canvas: &mut Canvas) {
    canvas.fill(COL_BG);
    draw_label(
        canvas,
        &MONTSERRAT_28,
        "SETTINGS",
        SCREEN,
        Anchor::TopMid,
        (0, 10),
        Align::Center,
        COL_ACCENT,
    );
    let (rows, n) = ui.settings_rows();
    let sel = usize::try_from(ui.port_sel).ok();
    // the selected row is always shown, even when the state came without a scroll position
    let top = scroll_top(sel.unwrap_or(0), n);
    for (k, &row) in rows[top..n].iter().take(SETTINGS_VISIBLE).enumerate() {
        let i = top + k;
        let r = Rect::new(20, ROW_Y + ROW_PITCH * k as i32, 256, ROW_H);
        let selected = sel == Some(i);
        let edit = selected && ui.row_edit;
        // the border: white on the selected row, the accent colour while its value is edited
        draw_box(
            canvas,
            r,
            ROW_RADIUS,
            selected.then_some(if edit { COL_ACCENT } else { COL_FG }),
        );
        let inner = Rect::new(
            r.x + BORDER_W + 6,
            r.y + BORDER_W,
            r.w - 2 * (BORDER_W + 6),
            r.h - 2 * BORDER_W,
        );
        let mut buf: FixedStr<16> = FixedStr::new();
        let text = row_value(row, ui, m, &mut buf);
        // the value being edited is bracketed: `< 10 min >`
        let mut value: FixedStr<40> = FixedStr::new();
        let _ = if edit {
            write!(value, "< {text} >")
        } else {
            write!(value, "{text}")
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
            &MONTSERRAT_20,
            value.as_str(),
            inner,
            Anchor::RightMid,
            (0, 0),
            Align::Right,
            if edit { COL_ACCENT } else { COL_FG },
        );
    }
    // the firmware's version: small and dim, inside the visible area like the rest
    draw_label(
        canvas,
        &MONTSERRAT_14,
        m.version.as_str(),
        SCREEN,
        Anchor::TopMid,
        (0, VERSION_Y),
        Align::Center,
        COL_DIM,
    );
    draw_label(
        canvas,
        &MONTSERRAT_14,
        if ui.editing_port() {
            "click = apply, hold = cancel"
        } else if ui.row_edit {
            "wheel = change, click = done"
        } else {
            "click = change, hold = back"
        },
        SCREEN,
        Anchor::BottomMid,
        (0, -10),
        Align::Center,
        COL_DIM,
    );
}
