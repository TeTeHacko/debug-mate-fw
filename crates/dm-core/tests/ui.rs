//! UI navigation — the Rust twin of the UI cases of `tests/native/test_ui.cpp` (its LED and input
//! cases live in `tests/leds.rs` and `tests/input.rs`).
#![allow(clippy::many_single_char_names, clippy::too_many_lines)] // mirrors the long C test functions
use dm_core::i2cemu::EmuKind;
use dm_core::leds::BAUD_COUNT;
use dm_core::ui::{
    Act, BOARD_VIEW_PINS, CHART_TIMEBASES, Ev, I2cRole, IoType, LA_ZOOMS, MenuItem,
    POWER_VIEW_GRAPH, Page, PortMode, PortRow, PortView, Ui, port_allowed, port_enter,
    port_normalize,
};

fn rows_of(ui: &Ui) -> String {
    let (rows, n) = ui.port_rows();
    rows[..n]
        .iter()
        .map(|r| match r {
            PortRow::Port => "port",
            PortRow::Mode => "mode",
            PortRow::Baud => "baud",
            PortRow::Time => "time",
            PortRow::IoType => "type",
            PortRow::I2cRole => "role",
            PortRow::I2cEmu => "device",
            PortRow::View => "view",
            PortRow::DispFit => "fit",
        })
        .collect::<Vec<_>>()
        .join(",")
}

#[test]
fn port_modes() {
    let mut ui = Ui::new();
    assert!(
        ui.port_mode == PortMode::Uart && ui.grove,
        "boot: UART on Grove"
    );
    assert_eq!(rows_of(&ui), "port,mode,baud,time,view");
    ui.handle(Ev::Click); // menu → port live
    ui.handle(Ev::Click); // → settings
    ui.handle(Ev::Cw); // mode row
    // Grove: UART → I2C → IO → UART.
    assert!(
        ui.handle(Ev::Click) == Act::PortChanged && ui.port_mode == PortMode::I2c,
        "I2C"
    );
    assert!(
        rows_of(&ui) == "port,mode,role,view" && ui.i2c_role == I2cRole::Master,
        "{}",
        rows_of(&ui)
    );
    ui.handle(Ev::Click);
    assert!(
        ui.port_mode == PortMode::Io && rows_of(&ui) == "port,mode,type,view",
        "IO: {}",
        rows_of(&ui)
    );
    // IO type cycles levels → DHT → ultrasonic → output → levels.
    ui.handle(Ev::Cw);
    assert_eq!(ui.port_sel, 2, "type row");
    ui.handle(Ev::Click);
    ui.handle(Ev::Click);
    assert_eq!(ui.io_type, IoType::Ultrasonic, "ultrasonic");
    // Output: in the live view the wheel sets pin 1 (CW high, CCW low); click still opens the settings.
    ui.handle(Ev::Click);
    assert!(
        ui.io_type == IoType::Output && ui.io_out,
        "output starts high (released)"
    );
    ui.handle(Ev::Long);
    assert!(
        ui.handle(Ev::Ccw) == Act::IoOut && !ui.io_out && ui.port_live,
        "CCW = low"
    );
    assert!(ui.handle(Ev::Cw) == Act::IoOut && ui.io_out, "CW = high");
    ui.handle(Ev::Click);
    assert!(!ui.port_live && ui.port_sel == 0, "click = settings");
    ui.handle(Ev::Cw);
    ui.handle(Ev::Cw);
    ui.handle(Ev::Click);
    ui.handle(Ev::Click);
    ui.handle(Ev::Click);
    assert_eq!(ui.io_type, IoType::Ultrasonic, "back to ultrasonic");
    // Switching to the XIAO port: an active IO type falls back to the passive levels and the
    // type row disappears.
    ui.handle(Ev::Cw); // the view row
    ui.handle(Ev::Cw);
    assert_eq!(ui.port_sel, 0, "wraps to the port row");
    assert!(
        ui.handle(Ev::Click) == Act::PortChanged
            && !ui.grove
            && ui.port_mode == PortMode::Io
            && ui.io_type == IoType::Levels
            && rows_of(&ui) == "port,mode,view",
        "XIAO: IO levels only ({})",
        rows_of(&ui)
    );
    // On XIAO: IO → UART → I2C (always arriving as the sniffer: nothing driven) → IO.
    ui.handle(Ev::Cw);
    ui.handle(Ev::Click);
    assert_eq!(ui.port_mode, PortMode::Uart, "IO → UART");
    ui.handle(Ev::Click);
    assert!(
        ui.port_mode == PortMode::I2c && ui.i2c_role == I2cRole::Sniff,
        "UART → I2C sniff on XIAO"
    );
    // the role row: sniff → device → master (explicit choices on XIAO) → sniff
    ui.handle(Ev::Cw);
    ui.handle(Ev::Click);
    assert!(
        ui.i2c_role == I2cRole::Device && rows_of(&ui) == "port,mode,role,device,view",
        "device: {}",
        rows_of(&ui)
    );
    ui.handle(Ev::Cw);
    assert!(
        ui.handle(Ev::Click) == Act::EmuKind && ui.i2c_emu == 1,
        "device kind → AHT20"
    );
    assert_eq!(EmuKind::ALL[ui.i2c_emu], EmuKind::Aht20);
    ui.handle(Ev::Ccw);
    ui.handle(Ev::Click);
    assert_eq!(
        ui.i2c_role,
        I2cRole::Master,
        "master on XIAO as an explicit choice"
    );
    // leaving I2C and coming back: the sniffer again, not the master
    ui.handle(Ev::Ccw);
    ui.handle(Ev::Click);
    assert_eq!(ui.port_mode, PortMode::Io, "I2C → IO");
    ui.handle(Ev::Click);
    ui.handle(Ev::Click);
    assert!(
        ui.port_mode == PortMode::I2c && ui.i2c_role == I2cRole::Sniff,
        "back in I2C on XIAO: sniff"
    );
    ui.handle(Ev::Click);
    assert_eq!(ui.port_mode, PortMode::Io, "I2C → IO");
    // Grove I2C master, then the port goes to XIAO (e.g. dmctl target xiao): normalize → sniff.
    let mut m = PortMode::I2c;
    let mut io = IoType::Levels;
    let mut role = I2cRole::Master;
    assert!(
        !port_normalize(false, &mut m, &mut io, &mut role) && role == I2cRole::Master,
        "the master exists on XIAO"
    );
    assert!(
        port_enter(true, PortMode::I2c, false, PortMode::I2c, &mut role) && role == I2cRole::Sniff,
        "Grove master moved to XIAO → sniff"
    );
    role = I2cRole::Device;
    assert!(
        port_enter(false, PortMode::Uart, false, PortMode::I2c, &mut role)
            && role == I2cRole::Sniff,
        "UART → I2C on XIAO → sniff"
    );
    role = I2cRole::Master;
    assert!(
        !port_enter(false, PortMode::I2c, false, PortMode::I2c, &mut role)
            && role == I2cRole::Master,
        "chosen within I2C on XIAO: kept"
    );
    assert!(
        !port_enter(false, PortMode::Uart, true, PortMode::I2c, &mut role)
            && role == I2cRole::Master,
        "Grove: kept"
    );
    m = PortMode::Io;
    io = IoType::Output;
    assert!(
        port_normalize(false, &mut m, &mut io, &mut role)
            && m == PortMode::Io
            && io == IoType::Levels,
        "output on XIAO → levels"
    );
    assert!(
        !port_normalize(true, &mut m, &mut io, &mut role),
        "Grove allows everything"
    );
    assert!(port_allowed(
        true,
        PortMode::Io,
        IoType::Output,
        I2cRole::Master
    ));
    assert!(!port_allowed(
        false,
        PortMode::Io,
        IoType::Dht,
        I2cRole::Master
    ));
    // A row index past the rows of a shorter mode is clamped.
    ui.port_sel = 5;
    ui.port_mode = PortMode::I2c;
    ui.grove = true;
    ui.handle(Ev::Cw);
    assert_eq!(ui.port_sel, 1, "clamped then moved");
}

// The port row on XIAO in I2C / IO: XIAO → XIAO+PU (the Mate's pull-ups) → Grove → XIAO; in UART
// there is no pull-up step, and leaving I2C / IO for UART drops them.
#[test]
fn pullups() {
    let mut ui = Ui::new();
    ui.page = Page::Port;
    ui.port_live = false;
    ui.port_sel = 0;
    ui.grove = false;
    ui.port_mode = PortMode::I2c;
    ui.i2c_role = I2cRole::Sniff;
    assert!(!ui.pullups, "off by default");
    assert!(
        ui.handle(Ev::Click) == Act::PortChanged && !ui.grove && ui.pullups,
        "XIAO → XIAO+PU"
    );
    assert!(
        ui.handle(Ev::Click) == Act::PortChanged && ui.grove && !ui.pullups,
        "XIAO+PU → Grove"
    );
    assert!(
        ui.handle(Ev::Click) == Act::PortChanged && !ui.grove && !ui.pullups,
        "Grove → XIAO"
    );
    ui.handle(Ev::Click);
    assert!(ui.pullups, "XIAO+PU again");
    ui.handle(Ev::Cw); // the mode row: I2C → IO keeps them, IO → UART drops them
    ui.handle(Ev::Click);
    assert!(
        ui.port_mode == PortMode::Io && ui.pullups,
        "IO levels keeps the pull-ups"
    );
    ui.handle(Ev::Click);
    assert!(
        ui.port_mode == PortMode::Uart && !ui.pullups,
        "UART: no pull-ups"
    );
    ui.handle(Ev::Ccw); // the port row in UART: straight to Grove
    assert!(
        ui.handle(Ev::Click) == Act::PortChanged && ui.grove && !ui.pullups,
        "UART: XIAO → Grove"
    );
}

#[test]
fn port_views() {
    let mut ui = Ui::new();
    assert!(
        ui.port_view == PortView::Main && ui.view_name() == "log",
        "UART: the log"
    );
    ui.handle(Ev::Click); // live
    ui.handle(Ev::Click); // settings, port row
    ui.handle(Ev::Ccw); // the view row (last)
    ui.handle(Ev::Click);
    assert_eq!(
        ui.port_view,
        PortView::Logic,
        "UART: main → logic (no separate raw log)"
    );
    ui.handle(Ev::Click);
    assert!(
        ui.port_view == PortView::Display && ui.view_name() == "display",
        "→ display"
    );
    // the display view's fit replaces the timestamps row (the screen has room for 5 rows)
    assert_eq!(rows_of(&ui), "port,mode,baud,fit,view");
    assert!(!ui.disp_inside, "fills by default");
    ui.port_sel = 3;
    ui.handle(Ev::Click);
    assert!(ui.disp_inside, "fit: inside");
    ui.handle(Ev::Click);
    assert!(!ui.disp_inside, "fit: fill again");
    ui.port_sel = 4;
    // the display view: the wheel and the click belong to the board's game; the game is the
    // innermost level: long → the settings, their long → the menu, the menu's Port → the game again
    let sel = ui.port_sel;
    ui.handle(Ev::Long); // the display view's settings: long goes to the menu
    assert_eq!(
        ui.page,
        Page::Menu,
        "settings (view display) long → the menu"
    );
    ui.menu_sel = MenuItem::Port;
    ui.handle(Ev::Click); // Port: the live view, i.e. the game
    assert!(ui.page == Page::Port && ui.port_live, "menu → the game");
    assert!(
        ui.handle(Ev::Cw) == Act::DispRight && ui.handle(Ev::Ccw) == Act::DispLeft,
        "wheel → Right / Left"
    );
    assert!(
        ui.handle(Ev::Click) == Act::DispClick && ui.port_live,
        "click → the board's key, stays"
    );
    ui.handle(Ev::Long); // out of the game: the settings
    assert!(
        !ui.port_live && ui.page == Page::Port,
        "long → the settings"
    );
    ui.handle(Ev::Long); // the settings' long press: the menu, not back into the game
    assert!(
        ui.page == Page::Menu && ui.port_live,
        "settings long → the menu"
    );
    ui.page = Page::Port;
    ui.port_live = false;
    ui.port_sel = sel;
    ui.handle(Ev::Click);
    assert_eq!(ui.port_view, PortView::Main, "→ main");
    // I2C sniff: devices → log → logic
    ui.port_mode = PortMode::I2c;
    ui.i2c_role = I2cRole::Sniff;
    assert_eq!(ui.view_name(), "devices", "I2C: devices");
    ui.port_sel = 3; // port, mode, role, view
    ui.handle(Ev::Click);
    assert!(
        ui.port_view == PortView::Log && ui.view_name() == "log",
        "the raw transactions"
    );
    ui.handle(Ev::Click);
    assert_eq!(ui.port_view, PortView::Logic, "logic");
    assert!(
        !ui.view_allowed(PortView::Display),
        "no display view outside UART"
    );
    // the logic view: the wheel picks the time base (CW longer), clamped
    ui.handle(Ev::Long); // live
    assert!(ui.port_live, "live");
    ui.handle(Ev::Cw);
    ui.handle(Ev::Cw);
    assert_eq!(ui.la_zoom, 2, "zoom");
    for _ in 0..9 {
        ui.handle(Ev::Cw);
    }
    assert_eq!(ui.la_zoom, LA_ZOOMS - 1, "clamped high");
    for _ in 0..9 {
        ui.handle(Ev::Ccw);
    }
    assert!(
        ui.la_zoom == 0 && ui.uart_scroll == 0,
        "clamped low, no history scrolling"
    );
    // a mode without the raw log falls back to the main view
    ui.port_view = PortView::Log;
    ui.handle(Ev::Click); // settings
    ui.port_sel = 1; // mode: I2C → IO
    ui.handle(Ev::Click);
    assert!(
        ui.port_mode == PortMode::Io && ui.port_view == PortView::Main,
        "IO has no raw log: main"
    );
}

#[test]
fn ui_board() {
    let mut ui = Ui::new();
    // Three menu items: CW UART → POWER → BOARD → UART, CCW the other way.
    ui.handle(Ev::Cw);
    ui.handle(Ev::Cw);
    assert_eq!(ui.menu_sel, MenuItem::Board, "cw twice → board");
    ui.handle(Ev::Cw);
    assert_eq!(ui.menu_sel, MenuItem::Port, "cw wraps to uart");
    ui.handle(Ev::Ccw);
    assert_eq!(ui.menu_sel, MenuItem::Board, "ccw wraps to board");
    assert!(
        ui.handle(Ev::Click) == Act::None && ui.page == Page::Board,
        "enter board"
    );
    assert!(
        ui.handle(Ev::Click) == Act::TargetProbe && ui.page == Page::Board,
        "click = probe again"
    );
    assert!(
        ui.handle(Ev::Cw) == Act::PinsRead
            && ui.page == Page::Board
            && ui.board_view == BOARD_VIEW_PINS,
        "wheel: pins view, read at once"
    );
    assert!(
        ui.handle(Ev::Click) == Act::PinsRead,
        "click in pins = read again"
    );
    assert!(
        ui.handle(Ev::Cw) == Act::None && ui.board_view == 0,
        "wheel wraps to the summary"
    );
    assert!(
        ui.handle(Ev::Ccw) == Act::PinsRead && ui.board_view == BOARD_VIEW_PINS,
        "ccw too"
    );
    ui.handle(Ev::Ccw);
    assert_eq!(ui.page, Page::Board, "wheel never leaves the page");
    assert!(
        ui.handle(Ev::Long) == Act::None && ui.page == Page::Menu && ui.menu_sel == MenuItem::Board,
        "long = back, board stays selected"
    );
}

#[test]
fn ui_nav() {
    let mut ui = Ui::new();
    assert!(
        ui.page == Page::Menu && ui.menu_sel == MenuItem::Port && ui.baud_idx == 1 && ui.grove,
        "init (Grove)"
    );

    // MENU → POWER → back with a reset
    ui.handle(Ev::Cw);
    assert_eq!(ui.menu_sel, MenuItem::Power, "menu cw");
    assert_eq!(
        ui.handle(Ev::Click),
        Act::PowerReset,
        "entering power resets the statistics"
    );
    assert!(ui.page == Page::Power && ui.power_view == 0, "power");
    ui.handle(Ev::Ccw);
    assert_eq!(
        ui.power_view, POWER_VIEW_GRAPH,
        "power ccw wrap to the graph"
    );
    // Graph view: click cycles the time base and stays on the page, long press goes back.
    assert!(
        ui.handle(Ev::Click) == Act::None && ui.page == Page::Power && ui.chart_tb == 1,
        "tb 1"
    );
    for _ in 0..CHART_TIMEBASES - 1 {
        ui.handle(Ev::Click);
    }
    assert!(
        ui.chart_tb == 0 && ui.page == Page::Power,
        "time base wraps"
    );
    ui.handle(Ev::Cw);
    assert_eq!(ui.power_view, 0, "power cw wrap");
    assert!(
        ui.handle(Ev::Long) == Act::PowerReset && ui.page == Page::Menu,
        "power back"
    );
    // The view survives leaving and re-entering the page (persisted).
    ui.handle(Ev::Click);
    ui.handle(Ev::Cw);
    ui.handle(Ev::Long);
    ui.handle(Ev::Click);
    assert!(
        ui.page == Page::Power && ui.power_view == 1,
        "view kept on re-entry"
    );
    ui.handle(Ev::Long);

    // POWER: click in a non-graph view = a new statistics session, the page stays.
    ui.handle(Ev::Click);
    assert!(
        ui.page == Page::Power && ui.power_view == 1,
        "back on power"
    );
    assert!(
        ui.handle(Ev::Click) == Act::PowerReset && ui.page == Page::Power,
        "click = reset, stays"
    );
    ui.handle(Ev::Long);

    // MENU → UART opens the live view (monitor) following the newest line.
    ui.handle(Ev::Ccw);
    ui.handle(Ev::Click);
    assert!(
        ui.page == Page::Port && ui.port_live && ui.uart_scroll == 0 && ui.port_sel == -1,
        "uart live view"
    );
    // Live view: wheel scrolls (CCW older), never below 0.
    ui.handle(Ev::Ccw);
    ui.handle(Ev::Ccw);
    ui.handle(Ev::Cw);
    assert!(ui.uart_scroll == 1 && ui.port_live, "scroll");
    ui.handle(Ev::Cw);
    ui.handle(Ev::Cw);
    assert_eq!(ui.uart_scroll, 0, "clamped at newest");
    // Click = deeper: settings with the port row selected; UART has 4 rows (port, mode, baud, timestamps).
    assert!(
        ui.handle(Ev::Click) == Act::None && !ui.port_live && ui.port_sel == 0,
        "click opens the settings"
    );
    ui.handle(Ev::Ccw);
    assert_eq!(ui.port_sel, 4, "ccw wraps to the view row");
    ui.handle(Ev::Ccw);
    assert_eq!(ui.port_sel, 3, "then timestamps");
    assert!(
        ui.handle(Ev::Click) == Act::None && ui.uart_ts && !ui.port_live,
        "click = timestamps on"
    );
    ui.handle(Ev::Cw);
    ui.handle(Ev::Cw);
    assert_eq!(ui.port_sel, 0, "cw wraps to the port row");
    assert!(
        ui.handle(Ev::Click) == Act::PortChanged && !ui.grove,
        "switch to XIAO"
    );
    // Long = up: back to the live view, again to the menu.
    ui.handle(Ev::Long);
    assert!(
        ui.page == Page::Port && ui.port_live && ui.port_sel == -1,
        "long: settings → live"
    );
    ui.handle(Ev::Ccw);
    ui.handle(Ev::Long);
    assert!(
        ui.page == Page::Menu && ui.uart_scroll == 0,
        "long: live → menu"
    );
    ui.handle(Ev::Click);
    ui.handle(Ev::Click);

    // BAUD: cursor, clamping, cancel and confirm
    ui.handle(Ev::Cw);
    ui.handle(Ev::Cw);
    assert_eq!(ui.port_sel, 2, "sel baud");
    ui.handle(Ev::Click);
    assert!(ui.page == Page::Baud && ui.baud_cursor == 1, "baud page");
    ui.handle(Ev::Ccw);
    ui.handle(Ev::Ccw);
    assert_eq!(ui.baud_cursor, 0, "clamp at the lowest (CCW = lower)");
    assert!(
        ui.handle(Ev::Long) == Act::None && ui.baud_idx == 1 && ui.page == Page::Port,
        "cancel"
    );
    ui.handle(Ev::Click);
    for _ in 0..20 {
        ui.handle(Ev::Cw);
    }
    assert_eq!(
        ui.baud_cursor,
        BAUD_COUNT - 1,
        "clamp at the highest (CW = right = higher)"
    );
    assert!(
        ui.handle(Ev::Click) == Act::BaudChanged && ui.baud_idx == BAUD_COUNT - 1,
        "confirm"
    );
    ui.handle(Ev::Click);
    assert_eq!(ui.handle(Ev::Click), Act::None, "same baud = no action");

    assert!(
        ui.page == Page::Port && !ui.port_live && ui.port_sel == 2,
        "back in the settings"
    );
    ui.handle(Ev::Long);
    assert!(
        ui.handle(Ev::Long) == Act::None && ui.page == Page::Menu,
        "uart back"
    );
    assert!(
        ui.handle(Ev::Long) == Act::None && ui.page == Page::Menu,
        "long in menu does nothing"
    );
}
