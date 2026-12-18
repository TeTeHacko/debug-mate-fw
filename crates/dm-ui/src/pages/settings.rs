//! The Settings page: one list of rows, the common ones (backlight, screen saver, back LEDs,
//! rotation, corner radius, boot screen, physical wheel direction) and then the port's own for
//! its mode. The list scrolls by whole rows ([`dm_core::ui::scroll_top`],
//! `ui.port_top`; the selected row in the middle where it can be): [`SETTINGS_VISIBLE`] rows
//! show at once, the title, the firmware's version and the hint stay put. The
//! wheel browses the rows, a click enters the selected row's value (shown in the accent colour,
//! bracketed, while the wheel changes it). The last row, About, is read only: selected, it opens
//! over the list into what runs on the Mate (version, build, serial, hardware layer, uptime).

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
        Row::Common(SettingsRow::About) => "About",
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
fn row_value<'a>(row: Row, ui: &'a Ui, m: &'a Model, buf: &'a mut FixedStr<16>) -> &'a str {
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
        Row::Common(SettingsRow::About) => version_tag(m.version.as_str()),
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

/// The release part of a `git describe` version: `v0.6.0-rust.4-6-gd22e613-dirty` → `v0.6.0-rust.4`.
#[must_use]
pub fn version_tag(v: &str) -> &str {
    for (i, _) in v.match_indices('-') {
        let rest = &v[i + 1..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && rest[digits..].starts_with("-g") {
            return &v[..i];
        }
    }
    v.strip_suffix("-dirty").unwrap_or(v)
}

/// Line pitch of the About details.
const ABOUT_PITCH: i32 = 25;

/// The About row opened over the list: label / value lines in one box, the rows' space.
fn draw_about(m: &Model, canvas: &mut Canvas) {
    let r = Rect::new(
        20,
        ROW_Y,
        256,
        ROW_PITCH * (SETTINGS_VISIBLE as i32 - 1) + ROW_H,
    );
    draw_box(canvas, r, ROW_RADIUS, Some(COL_FG));
    let v = m.version.as_str();
    let mut build: FixedStr<24> = FixedStr::new();
    let _ = match (m.build.as_str(), v.ends_with("-dirty")) {
        ("", _) => write!(build, "-"),
        (c, false) => write!(build, "{c}"),
        (c, true) => write!(build, "{c} dirty"),
    };
    let t = m.uptime_s;
    let (d, h, mi, se) = (t / 86_400, t / 3600 % 24, t / 60 % 60, t % 60);
    let mut up: FixedStr<24> = FixedStr::new();
    let _ = if d > 0 {
        write!(up, "{d} d {h:02}:{mi:02}:{se:02}")
    } else {
        write!(up, "{h}:{mi:02}:{se:02}")
    };
    let lines = [
        ("Version", version_tag(v)),
        ("Build", build.as_str()),
        ("Serial", m.serial.as_str()),
        ("Runs on", m.hal.as_str()),
        ("Uptime", up.as_str()),
    ];
    for (k, (label, value)) in lines.into_iter().enumerate() {
        let line = Rect::new(
            r.x + BORDER_W + 10,
            r.y + 6 + ABOUT_PITCH * k as i32,
            r.w - 2 * (BORDER_W + 10),
            ABOUT_PITCH,
        );
        draw_label(
            canvas,
            &MONTSERRAT_14,
            label,
            line,
            Anchor::LeftMid,
            (0, 0),
            Align::Left,
            COL_DIM,
        );
        draw_label(
            canvas,
            &MONTSERRAT_14,
            value,
            line,
            Anchor::RightMid,
            (0, 0),
            Align::Right,
            COL_FG,
        );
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
    let about = ui.about_selected();
    if about {
        draw_about(m, canvas);
    }
    for (k, &row) in rows[top..n]
        .iter()
        .take(if about { 0 } else { SETTINGS_VISIBLE })
        .enumerate()
    {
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
        if about {
            "hold = back"
        } else if ui.editing_port() {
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
