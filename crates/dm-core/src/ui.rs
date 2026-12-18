//! UI navigation state machine (no LVGL) — port of `dm_ui.c`. One grammar on every page:
//!
//! * **wheel** browses at the current level (pages, views, history, rows, values) — never leaves
//!   it; a right turn (CW) is always next / down / higher
//! * **click** acts on what is shown or goes one level deeper (enter, edit, confirm, probe)
//! * **long press** goes one level up (back / cancel)
//!
//! | page | behaviour |
//! |---|---|
//! | `Menu` | wheel: Port → Power → Board (wraps), click: enter; long press: the settings (on row 0; their long press returns to the menu) |
//! | `Port` | the bridge pins (XIAO D6/D7 or Grove) in a mode: UART, I²C or IO. Live view: UART monitor (wheel scrolls the history, CCW = older) / I²C devices / IO values (IO output: the wheel sets pin 1, CW = high, CCW = low); click: the settings, long: menu. Settings: one list, [`Ui::settings_rows`] ([`Ui::port_rows`] first: the port, its mode and the mode's properties; then the common rows: backlight, screen saver, back LEDs, rotation, corner radius, boot screen, physical wheel direction and the read-only About; the list is finite); wheel moves over the rows, click enters a row's value, the wheel changes it (CW = next / more / on). The common rows apply at once; a port row applies on the click that confirms it (a passing value never drives the pins) and a long press cancels it; baud is edited the same way (the back LEDs show its cursor). A long press on the list: back to where the settings were opened from, the live view (click) or the menu (long press in the menu); a remote view request always returns to the live view |
//! | `Power` | wheel: view 0..3 (it releases a hold), click: the view's action, long: menu. U/I/P and low power: click = HOLD, the shown values freeze (a copy; sampling, statistics and the stream go on), a second click releases; statistics: click = a measured window: it runs from entering the page (RUN), a click stops it and freezes time, average, maximum, Ah and Wh (STOP), the next click starts a new one (the statistics are reset); graph: click = time base. Entering the page starts a new window and leaving resets it — unless a stopped window is on screen, which stays until the next click (or `dmctl reset-stats`) |
//! | `Board` | wheel: summary ↔ pins (nRF52840 over SWD); click: probe again / read the pins again; long: menu |

use crate::i2cemu::EMU_KINDS;
use crate::leds::BAUD_COUNT;
use crate::remote::{
    VIEW_FLAG_PORT_LIVE, VIEW_FLAG_POWER_HOLD, VIEW_FLAG_SETTINGS_EDITING, VIEW_FLAG_STATS_STOPPED,
    VIEW_PAGE_BOARD, VIEW_PAGE_MENU, VIEW_PAGE_PORT, VIEW_PAGE_POWER, ViewInfo,
};

/// Power page views (`DM_POWER_VIEWS`).
pub const POWER_VIEWS: usize = 4;
/// The power view that is the statistics table.
pub const POWER_VIEW_STATS: usize = 2;
/// The power view that is the graph (`DM_POWER_VIEW_GRAPH`).
pub const POWER_VIEW_GRAPH: usize = 3;
/// Graph time bases (`DM_CHART_TIMEBASES`).
pub const CHART_TIMEBASES: usize = 4;
/// Board page views (`DM_BOARD_VIEWS`).
pub const BOARD_VIEWS: usize = 2;
/// The board view that shows the pins (`DM_BOARD_VIEW_PINS`).
pub const BOARD_VIEW_PINS: usize = 1;
/// Menu items (`DM_MENU_ITEMS`).
pub const MENU_ITEMS: usize = 3;
/// The common rows at the end of the settings list ([`SettingsRow`]).
pub const COMMON_ROWS: usize = 8;
/// Most rows the settings list has: the port's and the common ones.
pub const SETTINGS_ROWS_MAX: usize = COMMON_ROWS + PORT_ROWS_MAX;
/// Rows of the settings list visible at once; the list scrolls ([`scroll_top`]).
pub const SETTINGS_VISIBLE: usize = 3;
/// Step of the corner radius edit, px (the calibration's step).
pub const CORNER_STEP: u8 = 2;
pub use crate::settings::BACKLIGHT_STEP;
/// Values of the boot screen setting: menu, power, port, last page.
pub const BOOT_SCREENS: u8 = 4;
/// Port modes (`DM_PORT_MODES`).
pub const PORT_MODES: usize = 3;
/// I²C roles (`DM_I2C_ROLES`).
pub const I2C_ROLES: usize = 3;
/// IO types (`DM_IO_TYPES`).
pub const IO_TYPES: usize = 4;
/// Live views of the port page (`DM_PORT_VIEWS`).
pub const PORT_VIEWS: usize = 4;
/// The logic view's time bases (`DM_LA_ZOOMS`).
pub const LA_ZOOMS: i32 = 4;
/// Most rows the port settings have (`DM_PORT_ROWS_MAX`).
pub const PORT_ROWS_MAX: usize = 6;

/// A page (`dm_page_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // see the module table
pub enum Page {
    Menu,
    Port,
    Power,
    Board,
}

/// An input event (`dm_ev_t`): wheel right / left, click, long press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the names are the documentation
pub enum Ev {
    Cw,
    Ccw,
    Click,
    Long,
}

/// A menu item (`dm_menu_item_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // see the module table
pub enum MenuItem {
    Port,
    Power,
    Board,
}

impl MenuItem {
    fn from_index(i: usize) -> Self {
        [Self::Port, Self::Power, Self::Board][i]
    }
}

/// A common row of the settings list (applied at once, kept in the settings).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsRow {
    /// The display backlight, 5 … 100 % in steps of 5.
    Backlight,
    /// Idle time before the screen dims (never / 1 / 5 / 10 / 30 min).
    Saver,
    /// The LEDs on the back (on / off).
    BackLeds,
    /// The display's rotation (0° / 180°).
    Rotation,
    /// The radius of the display's rounded-corner mask (2 px steps); the calibration frame is
    /// shown while it is edited.
    Corner,
    /// What the Mate shows after the splash (menu / power / port / last page).
    Boot,
    /// The physical wheel detents (Normal / Inverted).
    Wheel,
    /// Read only: what runs on the Mate (version, build, serial, uptime); a click does nothing.
    About,
}

impl SettingsRow {
    /// The rows in the order they are shown.
    pub const ALL: [Self; COMMON_ROWS] = [
        Self::Backlight,
        Self::Saver,
        Self::BackLeds,
        Self::Rotation,
        Self::Corner,
        Self::Boot,
        Self::Wheel,
        Self::About,
    ];
}

/// A row of the settings list: a common one, or one of the port's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    /// Applied at once.
    Common(SettingsRow),
    /// Applied when confirmed.
    Port(PortRow),
}

/// The page code the Mate starts on: `boot_screen` 0 menu, 1 power, 2 port, 3 the saved
/// `last_page` ([`Ui::page_code`]).
#[must_use]
pub fn boot_page(boot_screen: u8, last_page: u8) -> u8 {
    match boot_screen {
        1 => 1,
        2 => 2,
        3 => last_page.min(3),
        _ => 0,
    }
}

/// The first row of the list that is shown, given the selected row `sel` and the list's length
/// `n`: the selected row stays in the middle of the [`SETTINGS_VISIBLE`] rows where it can, so
/// there is always a row to see before and after it; only the ends of the list stop the
/// scrolling (`top = clamp(sel - 1, 0, n - 3)`).
#[must_use]
pub fn scroll_top(sel: usize, n: usize) -> usize {
    sel.saturating_sub(SETTINGS_VISIBLE / 2)
        .min(n.saturating_sub(SETTINGS_VISIBLE))
}

/// What the bridge pins do (`dm_port_mode_t`). On the XIAO port (a foreign board's D6/D7) UART,
/// passive IO levels and I²C sniffing — plus, as explicit choices, the I²C master and an emulated
/// I²C device: both drive D6 / D7, so entering I²C on the XIAO port always starts as the sniffer
/// ([`port_enter`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // the names are the documentation
pub enum PortMode {
    Uart,
    I2c,
    Io,
}

impl PortMode {
    /// `dm_port_mode_name`: `"UART"`, `"I2C"`, `"IO"`.
    pub const NAMES: [&'static str; PORT_MODES] = ["UART", "I2C", "IO"];

    /// The mode with this index, `None` past the end.
    #[must_use]
    pub fn from_index(i: usize) -> Option<Self> {
        [Self::Uart, Self::I2c, Self::Io].get(i).copied()
    }

    /// Display name.
    #[must_use]
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// The role in I²C mode (`dm_i2c_role_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum I2cRole {
    /// The tester (scan, identify, measure, raw transactions); XIAO: explicit.
    Master,
    /// Passive: every transaction on the bus as a log line.
    Sniff,
    /// An emulated sensor answering a master (+ the sniffer log).
    Device,
}

impl I2cRole {
    /// `dm_i2c_role_name`: `"master"`, `"sniff"`, `"device"`.
    pub const NAMES: [&'static str; I2C_ROLES] = ["master", "sniff", "device"];

    /// The role with this index, `None` past the end.
    #[must_use]
    pub fn from_index(i: usize) -> Option<Self> {
        [Self::Master, Self::Sniff, Self::Device].get(i).copied()
    }

    /// Display name.
    #[must_use]
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// The IO mode's type (`dm_io_type_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IoType {
    /// Both pins read: level, edges, frequency (passive).
    Levels,
    /// DHT11 / DHT22 on pin 1.
    Dht,
    /// Grove ultrasonic ranger on pin 1.
    Ultrasonic,
    /// Pin 1 driven (LED, buzzer, relay modules).
    Output,
}

impl IoType {
    /// `dm_io_type_name`: `"levels"`, `"DHT"`, `"ultrasonic"`, `"output"`.
    pub const NAMES: [&'static str; IO_TYPES] = ["levels", "DHT", "ultrasonic", "output"];

    fn from_index(i: usize) -> Self {
        [Self::Levels, Self::Dht, Self::Ultrasonic, Self::Output][i]
    }

    /// Display name.
    #[must_use]
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// A row of the port settings (`dm_port_row_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortRow {
    /// XIAO / Grove.
    Port,
    /// UART / I²C / IO.
    Mode,
    /// The Mate's internal pull-ups on D6 / D7: off / on (XIAO in I²C / IO only).
    Pullups,
    /// The baud rate (the wheel walks [`crate::leds::BAUD_RATES`]).
    Baud,
    /// UART log timestamps.
    Time,
    /// The IO type.
    IoType,
    /// The I²C role.
    I2cRole,
    /// The emulated device (`dm_i2cemu`).
    I2cEmu,
    /// What the live view shows ([`PortView`]).
    View,
    /// Display view: fill the screen / fit inside the rounded corners (replaces `Time`).
    DispFit,
}

/// What the port's live view shows (`dm_port_view_t`): the mode's own view (UART log, I²C devices
/// with their values, IO values), the raw I²C transactions, or the logic analyzer of the two pins.
/// `Display` (UART only) is the board's own picture in the Mate display protocol: the wheel holds
/// Left / Right down while it turns, a click is the board's key; the game is the innermost level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // see above
pub enum PortView {
    Main,
    Log,
    Logic,
    Display,
}

impl PortView {
    /// `dm_port_view_name`: `"main"`, `"log"`, `"logic"`, `"display"`.
    pub const NAMES: [&'static str; PORT_VIEWS] = ["main", "log", "logic", "display"];

    fn from_index(i: usize) -> Self {
        [Self::Main, Self::Log, Self::Logic, Self::Display][i]
    }

    /// Display name.
    #[must_use]
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// Actions for the surroundings (HW) that the state machine does not perform itself
/// (`dm_ui_act_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Nothing to do.
    None,
    /// New value in `baud_idx` (a confirmed edit).
    BaudChanged,
    /// New `grove` / `port_mode` / `io_type` / `i2c_role` (a confirmed edit): apply them.
    PortChanged,
    /// New `saver_min` / `back_leds` / `rotation` / `wheel_invert`: apply and persist them.
    SettingsChanged,
    /// New runtime UI options `uart_ts` / `disp_inside` (local Port rows, applied on confirm).
    ViewOptsChanged,
    /// Start a new statistics window: reset the measurement statistics (and run them).
    PowerReset,
    /// Stop the statistics window: freeze its time, average, maximum, charge and energy.
    PowerStop,
    /// The U/I/P / low-power hold was toggled ([`Ui::power_hold`] tells which way): on = keep a
    /// copy of the shown values.
    PowerHold,
    /// Identify the board in the XIAO socket again.
    TargetProbe,
    /// Read its pin state again.
    PinsRead,
    /// New `io_out` level (IO output mode).
    IoOut,
    /// New `i2c_emu` (the emulated I²C device).
    EmuKind,
    /// Display view: a wheel detent → Left held.
    DispLeft,
    /// … Right held.
    DispRight,
    /// Display view: a click → the board's action key (Enter + Ctrl).
    DispClick,
}

/// Whether a mode / IO type / I²C role may run on the port (`grove` = Grove, else XIAO). Port of
/// `dm_port_allowed()`.
#[must_use]
pub fn port_allowed(grove: bool, mode: PortMode, io: IoType, _role: I2cRole) -> bool {
    // every I²C role exists on both ports
    if grove {
        return true;
    }
    match mode {
        PortMode::Io => io == IoType::Levels,
        // UART; I²C: the master and the simulated device drive D6 / D7, explicit only
        // ([`port_enter`])
        PortMode::Uart | PortMode::I2c => true,
    }
}

/// Falls back to what the port allows (XIAO: an active IO type → levels). Returns true if
/// anything changed. Port of `dm_port_normalize()`.
pub fn port_normalize(
    grove: bool,
    mode: &mut PortMode,
    io: &mut IoType,
    role: &mut I2cRole,
) -> bool {
    let mut changed = false;
    if *mode == PortMode::Io && !port_allowed(grove, *mode, *io, *role) {
        *io = IoType::Levels;
        changed = true;
    }
    if *mode == PortMode::I2c && !port_allowed(grove, *mode, *io, *role) {
        *role = I2cRole::Sniff;
        changed = true;
    }
    if !port_allowed(grove, *mode, *io, *role) {
        *mode = PortMode::Uart;
        changed = true;
    }
    changed
}

/// Arriving in I²C on the XIAO port (from another port or mode) starts passive: a master / device
/// role becomes sniff — they drive the target's pins only when chosen in I²C mode. Returns true
/// if the role changed. Port of `dm_port_enter()`.
pub fn port_enter(
    was_grove: bool,
    was_mode: PortMode,
    grove: bool,
    mode: PortMode,
    role: &mut I2cRole,
) -> bool {
    let arrives = was_grove || was_mode != PortMode::I2c;
    if !grove && mode == PortMode::I2c && arrives && *role != I2cRole::Sniff {
        *role = I2cRole::Sniff;
        return true;
    }
    false
}

/// The emulated device chosen again where it already is (same port, I²C, device role — each
/// `dmctl i2c device …` sets the role before the kind): the running slave keeps its pins and goes
/// on. Reconfiguring them, or restarting it, cut a transfer in flight. `role` is the role after
/// [`port_enter`] / [`port_normalize`].
#[must_use]
pub fn port_keeps_device(
    was_grove: bool,
    was_mode: PortMode,
    was_role: I2cRole,
    grove: bool,
    mode: PortMode,
    role: I2cRole,
) -> bool {
    was_grove == grove
        && was_mode == PortMode::I2c
        && was_role == I2cRole::Device
        && mode == PortMode::I2c
        && role == I2cRole::Device
}

/// The next index from `cur` in the direction (`up` = higher) among those below `len` that `ok`
/// accepts; `cur` when there is none (the ends do not wrap).
fn walk(up: bool, cur: usize, len: usize, ok: impl Fn(usize) -> bool) -> usize {
    let mut i = cur;
    loop {
        i = if up {
            i + 1
        } else if i == 0 {
            return cur;
        } else {
            i - 1
        };
        if i >= len {
            return cur;
        }
        if ok(i) {
            return i;
        }
    }
}

/// The whole UI state (`dm_ui_t`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // a flat state record, as in C
pub struct Ui {
    /// The current page.
    pub page: Page,
    /// Selected menu item.
    pub menu_sel: MenuItem,
    /// Settings: index into [`Ui::settings_rows`], -1 = live view.
    pub port_sel: i32,
    /// The port page shows the live view, else the settings list.
    pub port_live: bool,
    /// Settings: opened by a long press in the menu, so their long press goes back to the menu
    /// (else to the live view). Cleared by [`Ui::open_settings`].
    pub settings_from_menu: bool,
    /// Settings: the first row shown ([`scroll_top`]).
    pub port_top: usize,
    /// Settings: the selected row's value is being changed (the wheel changes it).
    pub row_edit: bool,
    /// Settings: the port state when a port row's edit began (a long press puts it back, a click
    /// compares with it to see what to apply).
    pub edit_orig: Option<PortCfg>,
    /// UART / I²C / IO.
    pub port_mode: PortMode,
    /// The IO mode's type.
    pub io_type: IoType,
    /// The I²C mode's role.
    pub i2c_role: I2cRole,
    /// Kind of the I²C device role (`dm_emu_kind_t` index).
    pub i2c_emu: usize,
    /// What the live view shows.
    pub port_view: PortView,
    /// Display view: the picture fits inside the rounded corners (else fills the screen).
    pub disp_inside: bool,
    /// Logic view time base 0..[`LA_ZOOMS`]-1.
    pub la_zoom: i32,
    /// IO output mode: pin 1 released (high) or driven low.
    pub io_out: bool,
    /// Monitor: lines back from the newest (0 = follow); the renderer clamps it.
    pub uart_scroll: i32,
    /// Monitor: show timestamps (applied state; the draft is `uart_ts_draft`).
    pub uart_ts: bool,
    /// The `Time` row's draft while it is edited; [`Ui::uart_ts`] stays the applied state (what
    /// `GET_VIEW` and the host see).
    pub uart_ts_draft: bool,
    /// The `Fit` row's draft while it is edited; [`Ui::disp_inside`] stays the applied state.
    pub disp_inside_draft: bool,
    /// Which runtime UI options the last confirmed edit changed: bit 0 `uart_ts`, bit 1
    /// `disp_inside`; consumed by [`Ui::take_view_opts_changed`].
    pub view_opts_changed: u8,
    /// False = XIAO, true = Grove.
    pub grove: bool,
    /// XIAO in I²C / IO: the Mate's internal pull-ups on D6 / D7.
    pub pullups: bool,
    /// Active baud rate (index into [`crate::leds::BAUD_RATES`]).
    pub baud_idx: usize,
    /// Cursor in `Baud`.
    pub baud_cursor: usize,
    /// Power page view.
    pub power_view: usize,
    /// Power page, U/I/P and low power: the shown values are frozen (HOLD).
    pub power_hold: bool,
    /// Power page, statistics: the measured window is stopped (STOP), else it runs (RUN). The
    /// firmware keeps it in sync with the sampler, which also learns of a reset from the host.
    pub stats_stopped: bool,
    /// Graph time base 0..[`CHART_TIMEBASES`]-1.
    pub chart_tb: usize,
    /// 0 summary, [`BOARD_VIEW_PINS`].
    pub board_view: usize,
    /// Screen saver idle minutes ([`crate::saver::MINUTES`]; the firmware keeps it in sync).
    pub saver_min: u8,
    /// The LEDs on the back are on.
    pub back_leds: bool,
    /// The display's rotation: 0 = normal, 1 = 180°.
    pub rotation: u8,
    /// The display backlight, % (kept in sync with the persisted value).
    pub backlight: u8,
    /// The corner mask's radius, px (kept in sync with the persisted value).
    pub corner_r: u8,
    /// What the Mate shows after the splash: 0 menu, 1 power, 2 port, 3 the last page.
    pub boot_screen: u8,
    /// Physical wheel detents inverted (`false` = Normal, the current direction).
    pub wheel_invert: bool,
}

/// The port state a settings edit works on: what a port row's wheel changes before the click
/// confirms it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // a flat state record, as in C
pub struct PortCfg {
    grove: bool,
    pullups: bool,
    port_mode: PortMode,
    io_type: IoType,
    i2c_role: I2cRole,
    i2c_emu: usize,
    port_view: PortView,
    uart_ts: bool,
    disp_inside: bool,
    io_out: bool,
}

impl Default for Ui {
    fn default() -> Self {
        Self::new()
    }
}

impl Ui {
    /// The state after boot. Port of `dm_ui_init()`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            page: Page::Menu,
            menu_sel: MenuItem::Port,
            port_sel: -1,
            port_live: true,
            settings_from_menu: false,
            port_top: 0,
            row_edit: false,
            edit_orig: None,
            port_mode: PortMode::Uart,
            io_type: IoType::Levels,
            i2c_role: I2cRole::Master,
            i2c_emu: 0,
            port_view: PortView::Main,
            disp_inside: false,
            la_zoom: 0,
            io_out: true, // default Grove (stock: XIAO; a target XIAO often uses D6/D7 for I2C)
            uart_scroll: 0,
            uart_ts: false,
            uart_ts_draft: false,
            disp_inside_draft: false,
            view_opts_changed: 0,
            grove: true,
            pullups: false,
            baud_idx: 1, // 9600 like stock
            baud_cursor: 1,
            power_view: 0,
            power_hold: false,
            stats_stopped: false,
            chart_tb: 0,
            board_view: 0,
            saver_min: crate::saver::DEFAULT_MINUTES,
            back_leds: true,
            rotation: 0,
            backlight: crate::settings::BACKLIGHT_MAX,
            corner_r: crate::settings::CORNER_R_DEFAULT,
            boot_screen: 0,
            wheel_invert: false,
        }
    }

    /// The settings rows of the port page for its current mode, and their number. Port of
    /// `dm_ui_port_rows()`.
    #[must_use]
    pub fn port_rows(&self) -> ([PortRow; PORT_ROWS_MAX], usize) {
        let mut rows = [PortRow::Port; PORT_ROWS_MAX];
        let mut n = 0;
        let mut push = |r| {
            rows[n] = r;
            n += 1;
        };
        push(PortRow::Port);
        push(PortRow::Mode);
        // Grove has 10 kΩ pull-ups on the board, the UART's lines idle high by themselves
        if !self.grove && self.port_mode != PortMode::Uart {
            push(PortRow::Pullups);
        }
        match self.port_mode {
            PortMode::Uart => {
                push(PortRow::Baud);
            }
            PortMode::Io if self.grove => push(PortRow::IoType), // the XIAO port has the passive levels only
            PortMode::Io => {}
            PortMode::I2c => {
                push(PortRow::I2cRole);
                if self.i2c_role == I2cRole::Device {
                    push(PortRow::I2cEmu);
                }
            }
        }
        push(PortRow::View);
        // the view's own properties come after it: the UART log's timestamps, the display view's
        // fit; the logic view has neither
        if self.port_mode == PortMode::Uart {
            match self.port_view {
                PortView::Main => push(PortRow::Time),
                PortView::Display => push(PortRow::DispFit),
                _ => {}
            }
        }
        (rows, n)
    }

    /// The rows of the settings list: the port's for its current mode (the port, then its
    /// properties), then the Mate's common ones, and their number.
    #[must_use]
    pub fn settings_rows(&self) -> ([Row; SETTINGS_ROWS_MAX], usize) {
        let mut rows = [Row::Common(SettingsRow::Saver); SETTINGS_ROWS_MAX];
        let (port, n) = self.port_rows();
        for (r, p) in rows.iter_mut().zip(&port[..n]) {
            *r = Row::Port(*p);
        }
        for (r, c) in rows[n..].iter_mut().zip(SettingsRow::ALL) {
            *r = Row::Common(c);
        }
        (rows, n + COMMON_ROWS)
    }

    /// The index of the first common row (Backlight) in the settings list: the port rows come
    /// before it.
    #[must_use]
    pub fn common_start(&self) -> usize {
        self.port_rows().1
    }

    /// The selected row of the settings list, `None` on the live view.
    #[must_use]
    pub fn selected_row(&self) -> Option<Row> {
        if self.page != Page::Port || self.port_live {
            return None;
        }
        let (rows, n) = self.settings_rows();
        let i = usize::try_from(self.port_sel).ok()?;
        (i < n).then(|| rows[i])
    }

    /// A port row's value is being edited: the port's state in this structure is a draft until the
    /// click, so the firmware must not overwrite it from the hardware meanwhile.
    #[must_use]
    pub fn editing_port(&self) -> bool {
        self.row_edit && matches!(self.selected_row(), Some(Row::Port(_)))
    }

    /// The settings list's read-only About row is selected (its details are shown).
    #[must_use]
    pub fn about_selected(&self) -> bool {
        self.selected_row() == Some(Row::Common(SettingsRow::About))
    }

    /// The UART timestamps value as its settings row shows it: the draft while the `Time` row
    /// is edited, else the applied state ([`Ui::uart_ts`]).
    #[must_use]
    pub fn uart_ts_shown(&self) -> bool {
        if self.row_edit && self.selected_row() == Some(Row::Port(PortRow::Time)) {
            self.uart_ts_draft
        } else {
            self.uart_ts
        }
    }

    /// The display fit value as its settings row shows it: the draft while the `Fit` row is
    /// edited, else the applied state ([`Ui::disp_inside`]).
    #[must_use]
    pub fn disp_inside_shown(&self) -> bool {
        if self.row_edit && self.selected_row() == Some(Row::Port(PortRow::DispFit)) {
            self.disp_inside_draft
        } else {
            self.disp_inside
        }
    }

    /// The runtime UI options changed by the last confirmed edit: `(uart_ts, disp_inside)`.
    /// Clears the record; the firmware applies only the changed option(s), so a concurrent host
    /// `PREFS` write to the other one is not overwritten.
    pub fn take_view_opts_changed(&mut self) -> (bool, bool) {
        let bits = core::mem::replace(&mut self.view_opts_changed, 0);
        (bits & 1 != 0, bits & 2 != 0)
    }

    /// The corner radius row's value is being edited: the firmware shows the calibration frame.
    #[must_use]
    pub fn corner_editing(&self) -> bool {
        self.row_edit && self.selected_row() == Some(Row::Common(SettingsRow::Corner))
    }

    /// The baud rate is being edited (`baud_cursor` is the draft; the back LEDs show it).
    #[must_use]
    pub fn baud_editing(&self) -> bool {
        self.row_edit && self.selected_row() == Some(Row::Port(PortRow::Baud))
    }

    /// The page as the "last page" setting keeps it: 0 menu, 1 power, 2 port (the settings list
    /// counts as the port), 3 board.
    #[must_use]
    pub fn page_code(&self) -> u8 {
        match self.page {
            Page::Menu => 0,
            Page::Power => 1,
            Page::Port => 2,
            Page::Board => 3,
        }
    }

    /// Goes to the page `code` ([`Ui::page_code`]; anything else = the menu) as the boot screen
    /// shows it: the port on its live view. Returns true for the power page (entering it starts a
    /// statistics window, as from the menu — unless a stopped one is on screen).
    pub fn show_page(&mut self, code: u8) -> bool {
        self.port_live = true;
        self.port_sel = -1;
        self.row_edit = false;
        self.page = match code {
            1 => Page::Power,
            2 => Page::Port,
            3 => Page::Board,
            _ => Page::Menu,
        };
        self.power_hold = false;
        self.page == Page::Power && !self.stats_stopped
    }

    /// Whether entering the Power page starts a new statistics window: it does not while a
    /// stopped window is kept for the eye. The firmware asks when a remote request opens the page.
    #[must_use]
    pub fn power_entry_resets(&self) -> bool {
        !self.stats_stopped
    }

    /// Opens the settings list on row `sel` (clamped), not editing.
    pub fn open_settings(&mut self, sel: usize) {
        let (_, n) = self.settings_rows();
        self.page = Page::Port;
        self.port_live = false;
        self.row_edit = false;
        self.edit_orig = None;
        self.settings_from_menu = false;
        self.baud_cursor = self.baud_idx;
        self.port_sel = sel.min(n - 1) as i32;
        self.port_top = scroll_top(self.port_sel as usize, n);
    }

    /// Whether the live view `v` exists in the current mode (the raw I²C log only for sniff /
    /// device, the display view only in UART). Port of `dm_ui_view_allowed()`.
    #[must_use]
    pub fn view_allowed(&self, v: PortView) -> bool {
        match v {
            // the raw transactions: only where the main view is not already a log
            PortView::Log => self.port_mode == PortMode::I2c && self.i2c_role != I2cRole::Master,
            // frames come over the UART
            PortView::Display => self.port_mode == PortMode::Uart,
            _ => true,
        }
    }

    /// The live view's name for the current mode (`"log"`, `"devices"`, `"values"`, `"logic"`,
    /// `"display"`). Port of `dm_ui_view_name()`.
    #[must_use]
    pub fn view_name(&self) -> &'static str {
        match self.port_view {
            PortView::Logic => "logic",
            PortView::Display => "display",
            PortView::Log => "log",
            PortView::Main => match self.port_mode {
                PortMode::Uart => "log",
                PortMode::I2c => "devices",
                PortMode::Io => "values",
            },
        }
    }

    /// The applied UI state for `GET_VIEW` (the same fields as the C `dm_ui_view_state()`):
    /// page, page-specific subview / param and flags.
    #[must_use]
    pub fn view_info(&self) -> ViewInfo {
        let mut v = ViewInfo::new();
        v.uart_timestamps = Some(self.uart_ts);
        v.disp_inside = Some(self.disp_inside);
        v.power_view = Some(self.power_view as u8);
        match self.page {
            Page::Menu => {
                v.page = VIEW_PAGE_MENU;
                v.subview = self.menu_sel as u8;
            }
            Page::Port => {
                v.page = VIEW_PAGE_PORT;
                if self.port_live {
                    v.flags |= VIEW_FLAG_PORT_LIVE;
                    v.subview = self.port_view as u8;
                    v.param = if self.port_view == PortView::Logic {
                        self.la_zoom as u8
                    } else {
                        0
                    };
                } else {
                    let (_, n) = self.settings_rows();
                    let sel = usize::try_from(self.port_sel)
                        .ok()
                        .filter(|&i| i < n)
                        .unwrap_or(0);
                    v.subview = sel as u8;
                    if self.row_edit {
                        v.flags |= VIEW_FLAG_SETTINGS_EDITING;
                    }
                }
            }
            Page::Power => {
                v.page = VIEW_PAGE_POWER;
                v.subview = self.power_view as u8;
                v.param = self.chart_tb as u8;
                if self.power_hold {
                    v.flags |= VIEW_FLAG_POWER_HOLD;
                }
                if self.stats_stopped {
                    v.flags |= VIEW_FLAG_STATS_STOPPED;
                }
            }
            Page::Board => {
                v.page = VIEW_PAGE_BOARD;
                v.subview = self.board_view as u8;
            }
        }
        v
    }

    /// Handles one event; returns what the surroundings have to do. Port of `dm_ui_handle()`.
    pub fn handle(&mut self, ev: Ev) -> Act {
        match self.page {
            Page::Menu => self.handle_menu(ev),
            Page::Port => self.handle_port(ev),
            Page::Power => self.handle_power(ev),
            Page::Board => self.handle_board(ev),
        }
    }

    fn handle_menu(&mut self, ev: Ev) -> Act {
        match ev {
            Ev::Cw => {
                self.menu_sel = MenuItem::from_index((self.menu_sel as usize + 1) % MENU_ITEMS);
            }
            Ev::Ccw => {
                self.menu_sel =
                    MenuItem::from_index((self.menu_sel as usize + MENU_ITEMS - 1) % MENU_ITEMS);
            }
            Ev::Click => match self.menu_sel {
                MenuItem::Board => self.page = Page::Board,
                MenuItem::Port => {
                    self.page = Page::Port; // the live view (monitor) following the newest line
                    self.port_live = true;
                    self.uart_scroll = 0;
                    self.port_sel = -1;
                }
                MenuItem::Power => {
                    self.page = Page::Power; // keeps the last view (persisted)
                    self.power_hold = false;
                    // the statistics window = time spent on the Power page; a stopped one is kept
                    if self.power_entry_resets() {
                        return Act::PowerReset;
                    }
                }
            },
            Ev::Long => {
                // the settings from the top (the corner radius row starts the calibration)
                self.open_settings(0);
                self.settings_from_menu = true;
            }
        }
        Act::None
    }

    /// Port live view: the UART monitor's history; in IO output mode the wheel sets the level.
    fn handle_monitor(&mut self, ev: Ev) -> Act {
        if self.port_view == PortView::Display {
            // the board's game: the wheel and the click are its keys
            return match ev {
                Ev::Cw => Act::DispRight,
                Ev::Ccw => Act::DispLeft,
                Ev::Click => Act::DispClick,
                Ev::Long => {
                    // out of the board's picture: straight to the menu (Port brings it back;
                    // the menu's long press reaches the settings)
                    self.page = Page::Menu;
                    Act::None
                }
            };
        }
        if self.port_view == PortView::Logic && matches!(ev, Ev::Cw | Ev::Ccw) {
            // right = a longer time base
            let z = self.la_zoom + if ev == Ev::Cw { 1 } else { -1 };
            self.la_zoom = z.clamp(0, LA_ZOOMS - 1);
            return Act::None;
        }
        if self.port_mode == PortMode::Io
            && self.io_type == IoType::Output
            && matches!(ev, Ev::Cw | Ev::Ccw)
        {
            self.io_out = ev == Ev::Cw;
            return Act::IoOut;
        }
        match ev {
            Ev::Cw => {
                self.uart_scroll = if self.uart_scroll > 0 {
                    self.uart_scroll - 1
                } else {
                    0
                }
            }
            Ev::Ccw => self.uart_scroll = self.uart_scroll.saturating_add(1),
            Ev::Click => {
                // deeper: the settings
                self.open_settings(0);
            }
            Ev::Long => {
                self.page = Page::Menu;
                self.uart_scroll = 0;
            }
        }
        Act::None
    }

    /// The settings list ([`Ui::settings_rows`]): the wheel moves over the rows, a click enters a
    /// row's value, the wheel changes it, a click leaves it. The common rows apply at once; a
    /// port row applies on the click that confirms it, a long press cancels it.
    fn handle_port(&mut self, ev: Ev) -> Act {
        if self.port_live {
            return self.handle_monitor(ev);
        }
        let (rows, n) = self.settings_rows();
        if self.port_sel < 0 || self.port_sel as usize >= n {
            self.port_sel = 0;
        }
        let sel = self.port_sel as usize;
        if !self.row_edit {
            match ev {
                // a finite list: the ends do not wrap
                Ev::Cw => self.port_sel = (sel + 1).min(n - 1) as i32,
                Ev::Ccw => self.port_sel = sel.saturating_sub(1) as i32,
                // the About row is read only
                Ev::Click if rows[sel] == Row::Common(SettingsRow::About) => {}
                Ev::Click => {
                    self.row_edit = true;
                    if let Row::Port(_) = rows[sel] {
                        self.edit_orig = Some(self.port_cfg());
                        self.baud_cursor = self.baud_idx;
                        self.uart_ts_draft = self.uart_ts;
                        self.disp_inside_draft = self.disp_inside;
                    }
                }
                Ev::Long => {
                    // up: back to where they were opened from: the live view, or the menu (a
                    // long press there); from the display view's settings also to the menu (its
                    // live view has no way to the settings: the click belongs to the board)
                    self.port_live = true;
                    self.port_sel = -1;
                    if self.settings_from_menu
                        || (self.port_view == PortView::Display && self.port_mode == PortMode::Uart)
                    {
                        self.settings_from_menu = false;
                        self.page = Page::Menu;
                    }
                }
            }
            self.port_top = scroll_top(self.port_sel.max(0) as usize, n);
            return Act::None;
        }
        match (ev, rows[sel]) {
            (Ev::Cw | Ev::Ccw, Row::Common(r)) => self.step_common(r, ev == Ev::Cw),
            (Ev::Click | Ev::Long, Row::Common(_)) => {
                self.row_edit = false;
                Act::None
            }
            (Ev::Cw | Ev::Ccw, Row::Port(r)) => {
                self.step_port(r, ev == Ev::Cw);
                Act::None
            }
            (Ev::Click, Row::Port(r)) => {
                self.row_edit = false;
                let orig = self.edit_orig.take();
                self.confirm(r, orig)
            }
            (Ev::Long, Row::Port(_)) => {
                self.row_edit = false;
                if let Some(o) = self.edit_orig.take() {
                    self.restore(o);
                }
                self.baud_cursor = self.baud_idx;
                Act::None
            }
        }
    }

    fn port_cfg(&self) -> PortCfg {
        PortCfg {
            grove: self.grove,
            pullups: self.pullups,
            port_mode: self.port_mode,
            io_type: self.io_type,
            i2c_role: self.i2c_role,
            i2c_emu: self.i2c_emu,
            port_view: self.port_view,
            uart_ts: self.uart_ts,
            disp_inside: self.disp_inside,
            io_out: self.io_out,
        }
    }

    fn restore(&mut self, c: PortCfg) {
        self.grove = c.grove;
        self.pullups = c.pullups;
        self.port_mode = c.port_mode;
        self.io_type = c.io_type;
        self.i2c_role = c.i2c_role;
        self.i2c_emu = c.i2c_emu;
        self.port_view = c.port_view;
        // `uart_ts` / `disp_inside` are applied state, never edited in place (their drafts are
        // separate), so a cancel keeps whatever the host synced meanwhile.
        self.io_out = c.io_out;
    }

    /// The click that confirms a port row: what changed against `orig` is for the surroundings
    /// to apply.
    fn confirm(&mut self, row: PortRow, orig: Option<PortCfg>) -> Act {
        if row == PortRow::Baud {
            self.baud_cursor = self.baud_cursor.min(BAUD_COUNT - 1);
            if self.baud_cursor != self.baud_idx {
                self.baud_idx = self.baud_cursor;
                return Act::BaudChanged;
            }
            return Act::None;
        }
        let Some(o) = orig else { return Act::None };
        self.view_opts_changed = 0;
        // The runtime UI options apply only from their own row's draft; the applied fields may
        // have been synced from the host meanwhile and must not be read as a local change.
        let (ts_changed, fit_changed) = match row {
            PortRow::Time => {
                let changed = self.uart_ts_draft != o.uart_ts;
                if changed {
                    self.uart_ts = self.uart_ts_draft;
                }
                (changed, false)
            }
            PortRow::DispFit => {
                let changed = self.disp_inside_draft != o.disp_inside;
                if changed {
                    self.disp_inside = self.disp_inside_draft;
                }
                (false, changed)
            }
            _ => (false, false),
        };
        let now = self.port_cfg();
        // what the pins are driven by: the I²C role and the IO type only count in their modes
        let pins = |c: &PortCfg| {
            (
                c.grove,
                // the pull-ups only act on XIAO in I²C / IO
                c.pullups && !c.grove && c.port_mode != PortMode::Uart,
                c.port_mode,
                (c.port_mode == PortMode::Io).then_some(c.io_type),
                (c.port_mode == PortMode::I2c).then_some(c.i2c_role),
            )
        };
        if pins(&o) != pins(&now) {
            Act::PortChanged
        } else if o.i2c_emu != now.i2c_emu {
            Act::EmuKind
        } else if ts_changed || fit_changed {
            self.view_opts_changed = u8::from(ts_changed) | (u8::from(fit_changed) << 1);
            Act::ViewOptsChanged
        } else {
            Act::None
        }
    }

    /// A wheel step on a common row, applied at once. CW = longer / more / on / 180°.
    fn step_common(&mut self, row: SettingsRow, up: bool) -> Act {
        let before = self.common_values();
        match row {
            SettingsRow::Backlight => {
                let step = |v: u8| {
                    if up {
                        v.saturating_add(BACKLIGHT_STEP)
                    } else {
                        v.saturating_sub(BACKLIGHT_STEP)
                    }
                };
                // a value that is not a multiple (set remotely before) lands on one
                self.backlight = crate::settings::backlight_round(u16::from(step(self.backlight)));
            }
            SettingsRow::Saver => self.saver_min = crate::saver::step(self.saver_min, up),
            SettingsRow::BackLeds => self.back_leds = up,
            SettingsRow::Rotation => self.rotation = u8::from(up),
            SettingsRow::Corner => {
                let v = if up {
                    self.corner_r.saturating_add(CORNER_STEP)
                } else {
                    self.corner_r.saturating_sub(CORNER_STEP)
                };
                self.corner_r = v.clamp(CORNER_STEP, crate::settings::CORNER_R_MAX);
            }
            SettingsRow::Boot => {
                self.boot_screen = if up {
                    (self.boot_screen + 1).min(BOOT_SCREENS - 1)
                } else {
                    self.boot_screen.saturating_sub(1)
                };
            }
            SettingsRow::Wheel => self.wheel_invert = up,
            SettingsRow::About => {}
        }
        if before == self.common_values() {
            Act::None
        } else {
            Act::SettingsChanged
        }
    }

    fn common_values(&self) -> (u8, u8, bool, u8, u8, u8, bool) {
        (
            self.backlight,
            self.saver_min,
            self.back_leds,
            self.rotation,
            self.corner_r,
            self.boot_screen,
            self.wheel_invert,
        )
    }

    /// A wheel step on a port row: changes the draft in this structure (nothing is applied before
    /// the click). CW = next / more / on; the ends do not wrap.
    fn step_port(&mut self, row: PortRow, up: bool) {
        match row {
            PortRow::Port => {
                // XIAO → Grove (its module side has 10 kΩ to 5 V already); the pull-ups value is
                // kept, its row is a separate one
                let was_grove = self.grove;
                self.grove = walk(up, usize::from(self.grove), 2, |_| true) == 1;
                port_enter(
                    was_grove,
                    self.port_mode,
                    self.grove,
                    self.port_mode,
                    &mut self.i2c_role,
                );
                port_normalize(
                    self.grove,
                    &mut self.port_mode,
                    &mut self.io_type,
                    &mut self.i2c_role,
                );
            }
            PortRow::Mode => {
                // every mode exists on both ports (in its allowed form)
                let was = self.port_mode;
                let to = walk(up, was as usize, PORT_MODES, |_| true);
                self.port_mode = PortMode::from_index(to).unwrap_or(PortMode::Uart);
                port_enter(
                    self.grove,
                    was,
                    self.grove,
                    self.port_mode,
                    &mut self.i2c_role,
                );
                port_normalize(
                    self.grove,
                    &mut self.port_mode,
                    &mut self.io_type,
                    &mut self.i2c_role,
                );
                if !self.view_allowed(self.port_view) {
                    self.port_view = PortView::Main;
                }
            }
            PortRow::View => {
                let to = walk(up, self.port_view as usize, PORT_VIEWS, |i| {
                    self.view_allowed(PortView::from_index(i))
                });
                self.port_view = PortView::from_index(to);
            }
            PortRow::Pullups => self.pullups = up,
            PortRow::I2cEmu => self.i2c_emu = walk(up, self.i2c_emu, EMU_KINDS, |_| true),
            PortRow::I2cRole => {
                let (grove, mode, io) = (self.grove, self.port_mode, self.io_type);
                let to = walk(up, self.i2c_role as usize, I2C_ROLES, |i| {
                    I2cRole::from_index(i).is_some_and(|r| port_allowed(grove, mode, io, r))
                });
                self.i2c_role = I2cRole::from_index(to).unwrap_or(I2cRole::Master);
                if !self.view_allowed(self.port_view) {
                    self.port_view = PortView::Main;
                }
            }
            PortRow::Baud => self.baud_cursor = walk(up, self.baud_cursor, BAUD_COUNT, |_| true),
            PortRow::DispFit => self.disp_inside_draft = up,
            PortRow::Time => self.uart_ts_draft = up,
            PortRow::IoType => {
                let to = walk(up, self.io_type as usize, IO_TYPES, |_| true);
                if to != self.io_type as usize {
                    self.io_type = IoType::from_index(to);
                    self.io_out = true; // an output starts released (high, as the pull-up keeps it)
                }
            }
        }
    }

    fn handle_power(&mut self, ev: Ev) -> Act {
        match ev {
            Ev::Cw | Ev::Ccw => {
                let d = if ev == Ev::Cw { 1 } else { POWER_VIEWS - 1 };
                self.power_view = (self.power_view + d) % POWER_VIEWS;
                self.power_hold = false; // a hold belongs to the view it froze
                Act::None
            }
            Ev::Click => match self.power_view {
                POWER_VIEW_GRAPH => {
                    self.chart_tb = (self.chart_tb + 1) % CHART_TIMEBASES;
                    Act::None
                }
                POWER_VIEW_STATS => {
                    // the measured window: running -> stopped -> a new one, running
                    self.stats_stopped = !self.stats_stopped;
                    if self.stats_stopped {
                        Act::PowerStop
                    } else {
                        Act::PowerReset
                    }
                }
                _ => {
                    self.power_hold = !self.power_hold;
                    Act::PowerHold
                }
            },
            Ev::Long => {
                self.page = Page::Menu;
                self.power_hold = false;
                // a stopped window stays on screen for the next visit
                if self.stats_stopped {
                    Act::None
                } else {
                    Act::PowerReset
                }
            }
        }
    }

    fn handle_board(&mut self, ev: Ev) -> Act {
        let pins = |v: usize| {
            if v == BOARD_VIEW_PINS {
                Act::PinsRead
            } else {
                Act::None
            }
        };
        match ev {
            Ev::Cw => {
                self.board_view = (self.board_view + 1) % BOARD_VIEWS;
                pins(self.board_view)
            }
            Ev::Ccw => {
                self.board_view = (self.board_view + BOARD_VIEWS - 1) % BOARD_VIEWS;
                pins(self.board_view)
            }
            Ev::Click => {
                if self.board_view == BOARD_VIEW_PINS {
                    Act::PinsRead
                } else {
                    Act::TargetProbe
                }
            }
            Ev::Long => {
                self.page = Page::Menu;
                Act::None
            }
        }
    }
}
