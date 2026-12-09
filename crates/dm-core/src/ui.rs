//! UI navigation state machine (no LVGL) — port of `dm_ui.c`. One grammar on every page:
//!
//! * **wheel** browses at the current level (pages, views, history, rows, values) — never leaves
//!   it; a right turn (CW) is always next / down / higher
//! * **click** acts on what is shown or goes one level deeper (enter, edit, confirm, probe)
//! * **long press** goes one level up (back / cancel)
//!
//! | page | behaviour |
//! |---|---|
//! | `Menu` | wheel: Port → Power → Board (wraps), click: enter; long press: corner calibration (by the caller) |
//! | `Port` | the bridge pins (XIAO D6/D7 or Grove) in a mode: UART, I²C or IO. Live view: UART monitor (wheel scrolls the history, CCW = older) / I²C devices / IO values (IO output: the wheel sets pin 1, CW = high, CCW = low); click: settings, long: menu. Settings: rows from [`Ui::port_rows`]; wheel moves over them, click changes the row (baud opens `Baud`), long: back to the live view |
//! | `Baud` | wheel moves the cursor (CW = the higher rate), click: apply, long: cancel |
//! | `Power` | wheel: view 0..3, click: the view's action (graph: time base, others: reset the statistics), long: menu; entering and leaving reset the statistics |
//! | `Board` | wheel: summary ↔ pins (nRF52840 over SWD); click: probe again / read the pins again; long: menu |

use crate::i2cemu::EMU_KINDS;
use crate::leds::BAUD_COUNT;

/// Power page views (`DM_POWER_VIEWS`).
pub const POWER_VIEWS: usize = 4;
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
pub const PORT_ROWS_MAX: usize = 5;

/// A page (`dm_page_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)] // see the module table
pub enum Page {
    Menu,
    Port,
    Baud,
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
    /// XIAO / XIAO+PU / Grove.
    Port,
    /// UART / I²C / IO.
    Mode,
    /// The baud rate (opens `Baud`).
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
    /// New value in `baud_idx`.
    BaudChanged,
    /// New `grove` / `port_mode` / `io_type`: apply them.
    PortChanged,
    /// Reset the measurement statistics.
    PowerReset,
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

/// The whole UI state (`dm_ui_t`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // a flat state record, as in C
pub struct Ui {
    /// The current page.
    pub page: Page,
    /// Selected menu item.
    pub menu_sel: MenuItem,
    /// Settings: index into [`Ui::port_rows`], -1 = live view.
    pub port_sel: i32,
    /// The port page shows the live view, else its settings.
    pub port_live: bool,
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
    /// Monitor: show timestamps.
    pub uart_ts: bool,
    /// False = XIAO, true = Grove.
    pub grove: bool,
    /// XIAO in I²C / IO: the Mate's internal pull-ups on D6 / D7 ("XIAO+PU").
    pub pullups: bool,
    /// Active baud rate (index into [`crate::leds::BAUD_RATES`]).
    pub baud_idx: usize,
    /// Cursor in `Baud`.
    pub baud_cursor: usize,
    /// Power page view.
    pub power_view: usize,
    /// Graph time base 0..[`CHART_TIMEBASES`]-1.
    pub chart_tb: usize,
    /// 0 summary, [`BOARD_VIEW_PINS`].
    pub board_view: usize,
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
            grove: true,
            pullups: false,
            baud_idx: 1, // 9600 like stock
            baud_cursor: 1,
            power_view: 0,
            chart_tb: 0,
            board_view: 0,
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
        match self.port_mode {
            PortMode::Uart => {
                push(PortRow::Baud);
                // the display view has no log to timestamp: its row is the fit (the screen has
                // room for 5)
                push(if self.port_view == PortView::Display {
                    PortRow::DispFit
                } else {
                    PortRow::Time
                });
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
        (rows, n)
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

    /// Handles one event; returns what the surroundings have to do. Port of `dm_ui_handle()`.
    pub fn handle(&mut self, ev: Ev) -> Act {
        match self.page {
            Page::Menu => self.handle_menu(ev),
            Page::Port => self.handle_port(ev),
            Page::Baud => self.handle_baud(ev),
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
                    return Act::PowerReset; // statistics session = time spent on the Power page
                }
            },
            Ev::Long => {} // the caller uses it for the corner calibration (nothing above the menu)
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
                    // out of the game: the settings (their long press then leads to the menu)
                    self.port_live = false;
                    self.port_sel = 0;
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
                self.port_live = false;
                self.port_sel = 0;
            }
            Ev::Long => {
                self.page = Page::Menu;
                self.uart_scroll = 0;
            }
        }
        Act::None
    }

    /// Port settings: rows by mode ([`Ui::port_rows`]).
    fn handle_port(&mut self, ev: Ev) -> Act {
        if self.port_live {
            return self.handle_monitor(ev);
        }
        let (rows, n) = self.port_rows();
        let n = n as i32;
        if self.port_sel < 0 || self.port_sel >= n {
            self.port_sel = 0;
        }
        match ev {
            Ev::Cw => {
                self.port_sel = (self.port_sel + 1) % n;
                Act::None
            }
            Ev::Ccw => {
                self.port_sel = (self.port_sel + n - 1) % n;
                Act::None
            }
            Ev::Click => self.click_row(rows[self.port_sel as usize]),
            Ev::Long => {
                // up: back to the live view; from the display view's settings to the menu (the
                // display view's long press leads here, its click belongs to the board)
                self.port_live = true;
                self.port_sel = -1;
                if self.port_view == PortView::Display && self.port_mode == PortMode::Uart {
                    self.page = Page::Menu;
                }
                Act::None
            }
        }
    }

    fn click_row(&mut self, row: PortRow) -> Act {
        match row {
            PortRow::Port => {
                // XIAO → XIAO+PU (I2C / IO: a bus whose own pull-ups are too weak or missing) →
                // Grove (its module side has 10 kΩ to 5 V already)
                if !self.grove && !self.pullups && self.port_mode != PortMode::Uart {
                    self.pullups = true;
                    return Act::PortChanged;
                }
                self.pullups = false;
                self.grove = !self.grove;
                port_enter(
                    !self.grove,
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
                Act::PortChanged
            }
            PortRow::Mode => {
                // every mode exists on both ports (in its allowed form)
                let was = self.port_mode;
                self.port_mode =
                    PortMode::from_index((was as usize + 1) % PORT_MODES).unwrap_or(PortMode::Uart);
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
                if self.port_mode == PortMode::Uart {
                    self.pullups = false; // the UART's TX drives, its RX has the driver's own pull-up
                }
                if !self.view_allowed(self.port_view) {
                    self.port_view = PortView::Main;
                }
                Act::PortChanged
            }
            PortRow::View => {
                loop {
                    self.port_view =
                        PortView::from_index((self.port_view as usize + 1) % PORT_VIEWS);
                    if self.view_allowed(self.port_view) {
                        break;
                    }
                }
                Act::None
            }
            PortRow::I2cEmu => {
                self.i2c_emu = (self.i2c_emu + 1) % EMU_KINDS;
                Act::EmuKind
            }
            PortRow::I2cRole => {
                loop {
                    self.i2c_role = I2cRole::from_index((self.i2c_role as usize + 1) % I2C_ROLES)
                        .unwrap_or(I2cRole::Master);
                    if port_allowed(self.grove, self.port_mode, self.io_type, self.i2c_role) {
                        break;
                    }
                }
                if !self.view_allowed(self.port_view) {
                    self.port_view = PortView::Main;
                }
                Act::PortChanged
            }
            PortRow::Baud => {
                self.page = Page::Baud;
                self.baud_cursor = self.baud_idx;
                Act::None
            }
            PortRow::DispFit => {
                self.disp_inside = !self.disp_inside;
                Act::None
            }
            PortRow::Time => {
                self.uart_ts = !self.uart_ts;
                Act::None
            }
            PortRow::IoType => {
                self.io_type = IoType::from_index((self.io_type as usize + 1) % IO_TYPES);
                self.io_out = true; // an output starts released (high, as the pull-up keeps it)
                Act::PortChanged
            }
        }
    }

    fn handle_baud(&mut self, ev: Ev) -> Act {
        match ev {
            // right = next = the higher rate below
            Ev::Cw => {
                if self.baud_cursor < BAUD_COUNT - 1 {
                    self.baud_cursor += 1;
                }
            }
            Ev::Ccw => self.baud_cursor = self.baud_cursor.saturating_sub(1),
            Ev::Click => {
                self.page = Page::Port;
                if self.baud_cursor != self.baud_idx {
                    self.baud_idx = self.baud_cursor;
                    return Act::BaudChanged;
                }
            }
            Ev::Long => {
                self.page = Page::Port;
                self.baud_cursor = self.baud_idx;
            }
        }
        Act::None
    }

    fn handle_power(&mut self, ev: Ev) -> Act {
        match ev {
            Ev::Cw => {
                self.power_view = (self.power_view + 1) % POWER_VIEWS;
                Act::None
            }
            Ev::Ccw => {
                self.power_view = (self.power_view + POWER_VIEWS - 1) % POWER_VIEWS;
                Act::None
            }
            Ev::Click => {
                // the view's action
                if self.power_view == POWER_VIEW_GRAPH {
                    self.chart_tb = (self.chart_tb + 1) % CHART_TIMEBASES;
                    return Act::None;
                }
                Act::PowerReset // a new statistics session
            }
            Ev::Long => {
                self.page = Page::Menu;
                Act::PowerReset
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
