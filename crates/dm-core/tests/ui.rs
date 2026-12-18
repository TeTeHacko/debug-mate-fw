//! UI navigation — the Rust twin of the UI cases of `tests/native/test_ui.cpp` (its LED and input
//! cases live in `tests/leds.rs` and `tests/input.rs`).
#![allow(clippy::many_single_char_names, clippy::too_many_lines)] // mirrors the long C test functions
use dm_core::i2cemu::EmuKind;
use dm_core::leds::BAUD_COUNT;
use dm_core::ui::{
    Act, BOARD_VIEW_PINS, CHART_TIMEBASES, Ev, I2cRole, IoType, LA_ZOOMS, MenuItem,
    POWER_VIEW_GRAPH, POWER_VIEW_STATS, Page, PortMode, PortRow, PortView, Row, SETTINGS_VISIBLE,
    SettingsRow, Ui, boot_page, port_allowed, port_enter, port_keeps_device, port_normalize,
    scroll_top,
};

/// Settings: moves to port row `i` (the first rows of the list), enters its value, turns the wheel
/// `steps` times (positive CW, negative CCW; a port row applies nothing meanwhile) and confirms
/// with the click: returns what that click asks the surroundings to apply.
fn edit(ui: &mut Ui, i: usize, steps: i32) -> Act {
    ui.port_sel = i as i32;
    assert_eq!(ui.handle(Ev::Click), Act::None, "enter the value");
    assert!(ui.row_edit);
    for _ in 0..steps.abs() {
        let ev = if steps > 0 { Ev::Cw } else { Ev::Ccw };
        assert_eq!(ui.handle(ev), Act::None, "nothing applied while editing");
    }
    let act = ui.handle(Ev::Click);
    assert!(!ui.row_edit, "the click leaves the value");
    act
}

fn rows_of(ui: &Ui) -> String {
    let (rows, n) = ui.port_rows();
    rows[..n]
        .iter()
        .map(|r| match r {
            PortRow::Port => "port",
            PortRow::Mode => "mode",
            PortRow::Pullups => "pullups",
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
    assert_eq!(rows_of(&ui), "port,mode,baud,view,time");
    ui.handle(Ev::Click); // menu → port live
    ui.handle(Ev::Click); // → settings
    // Grove: UART → I2C → IO → UART (the mode row: UART, I2C, IO; the ends do not wrap).
    assert!(
        edit(&mut ui, 1, 1) == Act::PortChanged && ui.port_mode == PortMode::I2c,
        "I2C"
    );
    assert!(
        rows_of(&ui) == "port,mode,role,view" && ui.i2c_role == I2cRole::Master,
        "{}",
        rows_of(&ui)
    );
    edit(&mut ui, 1, 1);
    assert!(
        ui.port_mode == PortMode::Io && rows_of(&ui) == "port,mode,type,view",
        "IO: {}",
        rows_of(&ui)
    );
    assert_eq!(edit(&mut ui, 1, 5), Act::None, "the end: nothing changed");
    // IO type walks levels → DHT → ultrasonic → output.
    assert_eq!(edit(&mut ui, 2, 2), Act::PortChanged);
    assert_eq!(ui.io_type, IoType::Ultrasonic, "ultrasonic");
    // Output: in the live view the wheel sets pin 1 (CW high, CCW low); click still opens the settings.
    edit(&mut ui, 2, 1);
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
    edit(&mut ui, 2, -1);
    assert_eq!(ui.io_type, IoType::Ultrasonic, "back to ultrasonic");
    // Switching to the XIAO port: an active IO type falls back to the passive levels and the
    // type row disappears. (Grove → XIAO with the wheel turned left.)
    assert!(
        edit(&mut ui, 0, -1) == Act::PortChanged
            && !ui.grove
            && ui.port_mode == PortMode::Io
            && ui.io_type == IoType::Levels
            && rows_of(&ui) == "port,mode,pullups,view",
        "XIAO: IO levels only ({})",
        rows_of(&ui)
    );
    // On XIAO: IO → UART → I2C (always arriving as the sniffer: nothing driven).
    edit(&mut ui, 1, -2);
    assert_eq!(ui.port_mode, PortMode::Uart, "IO → UART");
    edit(&mut ui, 1, 1);
    assert!(
        ui.port_mode == PortMode::I2c && ui.i2c_role == I2cRole::Sniff,
        "UART → I2C sniff on XIAO"
    );
    // the role row: sniff → device (explicit choices on XIAO) → master
    edit(&mut ui, 3, 1);
    assert!(
        ui.i2c_role == I2cRole::Device && rows_of(&ui) == "port,mode,pullups,role,device,view",
        "device: {}",
        rows_of(&ui)
    );
    assert!(
        edit(&mut ui, 4, 1) == Act::EmuKind && ui.i2c_emu == 1,
        "device kind → AHT20"
    );
    assert_eq!(EmuKind::ALL[ui.i2c_emu], EmuKind::Aht20);
    edit(&mut ui, 3, -2);
    assert_eq!(
        ui.i2c_role,
        I2cRole::Master,
        "master on XIAO as an explicit choice"
    );
    // leaving I2C and coming back: the sniffer again, not the master
    edit(&mut ui, 1, 1);
    assert_eq!(ui.port_mode, PortMode::Io, "I2C → IO");
    edit(&mut ui, 1, -1);
    assert!(
        ui.port_mode == PortMode::I2c && ui.i2c_role == I2cRole::Sniff,
        "back in I2C on XIAO: sniff"
    );
    edit(&mut ui, 1, 1);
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
    // the device role chosen again where it runs: the slave keeps its pins (a transfer in flight
    // was cut); anything else that ends in the device role (re)starts it
    let (i2c, dev) = (PortMode::I2c, I2cRole::Device);
    assert!(
        port_keeps_device(false, i2c, dev, false, i2c, dev),
        "XIAO device again: kept"
    );
    assert!(
        port_keeps_device(true, i2c, dev, true, i2c, dev),
        "Grove device again: kept"
    );
    assert!(
        !port_keeps_device(true, i2c, dev, false, i2c, dev),
        "Grove → XIAO: restarted"
    );
    assert!(
        !port_keeps_device(false, PortMode::Uart, dev, false, i2c, dev),
        "from UART: started"
    );
    assert!(
        !port_keeps_device(false, i2c, I2cRole::Sniff, false, i2c, dev),
        "sniff → device: started"
    );
    assert!(
        !port_keeps_device(false, i2c, dev, false, i2c, I2cRole::Sniff),
        "device → sniff"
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
    ui.port_sel = 20;
    ui.port_mode = PortMode::I2c;
    ui.grove = true;
    ui.handle(Ev::Cw);
    assert_eq!(ui.port_sel, 1, "clamped then moved");
}

// The Pull-ups row: only on the XIAO port in I2C / IO; the port row has just XIAO and Grove.
// A confirmed edit applies (PortChanged), a long press cancels; the value outlives the row.
#[test]
fn pullups() {
    let mut ui = Ui::new();
    ui.open_settings(0);
    // Grove (UART, I2C, IO): no row
    assert_eq!(rows_of(&ui), "port,mode,baud,view,time");
    ui.port_mode = PortMode::I2c;
    ui.i2c_role = I2cRole::Master;
    assert_eq!(rows_of(&ui), "port,mode,role,view", "Grove I2C");
    // the port row: XIAO and Grove only
    assert!(
        edit(&mut ui, 0, -5) == Act::PortChanged && !ui.grove && !ui.pullups,
        "Grove -> XIAO, no pull-ups"
    );
    assert_eq!(edit(&mut ui, 0, 5), Act::PortChanged, "XIAO -> Grove");
    assert!(ui.grove);
    edit(&mut ui, 0, -1);
    assert_eq!(
        rows_of(&ui),
        "port,mode,pullups,role,view",
        "XIAO I2C master"
    );
    // XIAO, IO and UART
    ui.port_mode = PortMode::Io;
    assert_eq!(rows_of(&ui), "port,mode,pullups,view", "XIAO IO");
    ui.port_mode = PortMode::Uart;
    assert_eq!(rows_of(&ui), "port,mode,baud,view,time", "XIAO UART");
    ui.port_mode = PortMode::I2c;
    ui.i2c_role = I2cRole::Device;
    let (rows, n) = ui.port_rows();
    assert_eq!(n, 6, "the longest list fits");
    assert_eq!(rows_of(&ui), "port,mode,pullups,role,device,view");
    assert!(dm_core::ui::PORT_ROWS_MAX >= n);
    ui.i2c_role = I2cRole::Sniff;
    let _ = rows;
    // edit: on confirms and applies, a long press cancels
    assert!(!ui.pullups, "off by default");
    assert!(edit(&mut ui, 2, 1) == Act::PortChanged && ui.pullups, "on");
    assert!(
        edit(&mut ui, 2, -1) == Act::PortChanged && !ui.pullups,
        "off"
    );
    ui.port_sel = 2;
    ui.handle(Ev::Click);
    ui.handle(Ev::Cw);
    assert!(ui.pullups, "the draft");
    ui.handle(Ev::Long);
    assert!(!ui.pullups && !ui.row_edit, "cancel keeps the old value");
    // the value is kept while the row is away
    edit(&mut ui, 2, 1);
    assert!(ui.pullups);
    edit(&mut ui, 1, -2);
    assert_eq!(ui.port_mode, PortMode::Uart);
    assert!(ui.pullups, "UART keeps the value");
    assert!(!rows_of(&ui).contains("pullups"));
    edit(&mut ui, 1, 1);
    assert!(ui.pullups, "I2C again: still on");
    // UART: a changed hidden value is no port change
    edit(&mut ui, 1, -2);
    assert!(
        edit(&mut ui, 0, 1) == Act::PortChanged && ui.grove && ui.pullups,
        "Grove keeps the value too"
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
    ui.handle(Ev::Click); // settings
    // the view row (after the mode's own): main → logic (UART has no separate raw log) → display
    edit(&mut ui, 3, 1);
    assert_eq!(ui.port_view, PortView::Logic, "UART: main → logic");
    assert_eq!(
        rows_of(&ui),
        "port,mode,baud,view",
        "the logic view has no timestamps row"
    );
    edit(&mut ui, 3, 1);
    assert!(
        ui.port_view == PortView::Display && ui.view_name() == "display",
        "→ display"
    );
    // the view comes before its own properties: the display view's fit replaces the log's timestamps
    assert_eq!(rows_of(&ui), "port,mode,baud,view,fit");
    assert!(!ui.disp_inside, "fills by default");
    assert_eq!(edit(&mut ui, 4, 1), Act::ViewOptsChanged);
    assert!(ui.disp_inside, "fit: inside");
    assert_eq!(edit(&mut ui, 4, -1), Act::ViewOptsChanged);
    assert!(!ui.disp_inside, "fit: fill again");
    // the display view: the wheel and the click belong to the board; a long press leaves its
    // picture for the menu, the menu's Port brings it back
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
    ui.handle(Ev::Long); // out of the picture: straight to the menu
    assert!(
        ui.page == Page::Menu && ui.port_live && ui.port_view == PortView::Display,
        "long → the menu, the view stays"
    );
    ui.handle(Ev::Click); // Port again: the picture
    assert!(
        ui.page == Page::Port && ui.port_live,
        "menu → the picture again"
    );
    ui.handle(Ev::Long);
    assert_eq!(ui.page, Page::Menu, "long → the menu");
    ui.open_settings(0);
    edit(&mut ui, 3, -2);
    assert_eq!(ui.port_view, PortView::Main, "→ main");
    // I2C sniff: devices → log → logic
    ui.port_mode = PortMode::I2c;
    ui.i2c_role = I2cRole::Sniff;
    assert_eq!(ui.view_name(), "devices", "I2C: devices");
    edit(&mut ui, 3, 1); // port, mode, role, view
    assert!(
        ui.port_view == PortView::Log && ui.view_name() == "log",
        "the raw transactions"
    );
    edit(&mut ui, 3, 1);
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
    edit(&mut ui, 1, 1); // mode: I2C → IO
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

    // POWER: click on U/I/P and low power = HOLD, the page stays.
    ui.handle(Ev::Click);
    assert!(
        ui.page == Page::Power && ui.power_view == 1,
        "back on power"
    );
    assert!(
        ui.handle(Ev::Click) == Act::PowerHold && ui.page == Page::Power && ui.power_hold,
        "click = hold, stays"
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
    // Click = deeper: the settings on the first row; the list is the UART's rows (port, mode,
    // baud, timestamps, view), then the seven common ones.
    assert!(
        ui.handle(Ev::Click) == Act::None && !ui.port_live && ui.port_sel == 0,
        "click opens the settings"
    );
    ui.handle(Ev::Ccw);
    assert_eq!(ui.port_sel, 0, "ccw on the first row does nothing");
    for _ in 0..4 {
        ui.handle(Ev::Cw);
    }
    assert_eq!(ui.port_sel, 4, "timestamps");
    assert!(
        ui.handle(Ev::Click) == Act::None && ui.row_edit,
        "click enters the value"
    );
    assert!(
        ui.handle(Ev::Cw) == Act::None && !ui.uart_ts && ui.uart_ts_shown(),
        "the wheel picks timestamps (a draft), not applied yet"
    );
    assert!(
        ui.handle(Ev::Click) == Act::ViewOptsChanged && !ui.row_edit && ui.uart_ts && !ui.port_live,
        "click confirms and tells the firmware about the runtime UI option"
    );
    for _ in 0..4 {
        ui.handle(Ev::Ccw);
    }
    assert_eq!(ui.port_sel, 0, "back on the port row");
    ui.handle(Ev::Click);
    ui.handle(Ev::Ccw);
    assert!(ui.editing_port(), "a draft until the click");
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

    // Baud, edited in the list: cursor, clamping, cancel and confirm
    for _ in 0..2 {
        ui.handle(Ev::Cw);
    }
    assert_eq!(ui.port_sel, 2, "sel baud");
    ui.handle(Ev::Click);
    assert!(ui.baud_editing() && ui.baud_cursor == 1, "editing baud");
    ui.handle(Ev::Ccw);
    ui.handle(Ev::Ccw);
    assert_eq!(ui.baud_cursor, 0, "clamp at the lowest (CCW = lower)");
    assert!(
        ui.handle(Ev::Long) == Act::None
            && ui.baud_idx == 1
            && !ui.baud_editing()
            && !ui.port_live
            && ui.baud_cursor == 1,
        "cancel: the long press only leaves the value"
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
    assert_eq!(ui.baud_idx, 1, "not applied before the click");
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
    // a long press in the menu opens the settings on the first row; their long press returns
    // to the menu (not the live view), whichever page the menu had selected
    assert!(
        ui.handle(Ev::Long) == Act::None
            && ui.page == Page::Port
            && !ui.port_live
            && ui.port_sel == 0
            && !ui.row_edit,
        "long in menu opens the settings on row 0"
    );
    assert!(
        ui.handle(Ev::Long) == Act::None && ui.page == Page::Menu && ui.port_live,
        "their long press returns to the menu"
    );
}

#[test]
fn ui_settings() {
    use dm_core::ui::SettingsRow as R;
    let mut ui = Ui::new();
    ui.saver_min = 10;
    ui.handle(Ev::Click); // menu → port live
    ui.handle(Ev::Click); // → settings, the first row
    assert_eq!(
        (ui.page, ui.port_sel, ui.row_edit, ui.port_top),
        (Page::Port, 0, false, 0)
    );
    let c = ui.common_start();
    assert_eq!(c, 5, "the UART's five rows come first");
    let order = [
        R::Backlight,
        R::Saver,
        R::BackLeds,
        R::Rotation,
        R::Corner,
        R::Boot,
        R::Wheel,
        R::About,
    ];
    assert_eq!(SettingsRow::ALL, order, "the order of the common rows");
    for (i, r) in order.into_iter().enumerate() {
        ui.port_sel = (c + i) as i32;
        assert_eq!(ui.selected_row(), Some(Row::Common(r)));
    }
    // the wheel browses the rows and stops at both ends; it changes nothing
    ui.port_sel = 0;
    ui.handle(Ev::Cw);
    assert_eq!(ui.port_sel, 1);
    ui.handle(Ev::Ccw);
    ui.handle(Ev::Ccw);
    assert_eq!(ui.port_sel, 0, "the first row: ccw does nothing");
    let (_, n) = ui.settings_rows();
    ui.port_sel = n as i32 - 1;
    ui.handle(Ev::Cw);
    assert_eq!(ui.port_sel, n as i32 - 1, "the last row: cw does nothing");
    // the last row is the read-only About: shown, never edited, a click does nothing
    assert!(ui.about_selected() && ui.selected_row() == Some(Row::Common(R::About)));
    assert_eq!(ui.handle(Ev::Click), Act::None);
    assert!(!ui.row_edit && ui.about_selected(), "About: no edit");
    assert_eq!(ui.handle(Ev::Ccw), Act::None);
    assert!(!ui.about_selected(), "the wheel leaves it");
    assert_eq!((ui.saver_min, ui.back_leds, ui.rotation), (10, true, 0));
    let enter = |ui: &mut Ui, row: usize| {
        ui.port_sel = row as i32;
        assert_eq!(ui.handle(Ev::Click), Act::None);
        assert!(ui.row_edit && !ui.editing_port());
    };
    // backlight row: 5 … 100 % in steps of 5, applied live, the ends hold
    ui.backlight = 100;
    enter(&mut ui, c);
    assert_eq!(ui.handle(Ev::Cw), Act::None, "already at 100 %");
    assert_eq!(ui.handle(Ev::Ccw), Act::SettingsChanged);
    assert_eq!(ui.backlight, 95);
    for _ in 0..30 {
        ui.handle(Ev::Ccw);
    }
    assert_eq!(ui.backlight, 5, "never fully dark");
    assert_eq!(ui.handle(Ev::Ccw), Act::None);
    assert_eq!(ui.handle(Ev::Cw), Act::SettingsChanged);
    assert_eq!(ui.backlight, 10);
    ui.backlight = 42; // a value that is not a multiple of 5 lands on one
    assert_eq!(ui.handle(Ev::Cw), Act::SettingsChanged);
    assert_eq!(ui.backlight, 45);
    assert_eq!(ui.handle(Ev::Click), Act::None);
    // saver row: the wheel steps it (applied live), CW = longer
    enter(&mut ui, c + 1);
    assert_eq!(ui.handle(Ev::Cw), Act::SettingsChanged);
    assert_eq!(ui.saver_min, 30);
    assert_eq!(ui.handle(Ev::Cw), Act::None, "stays at the end");
    for want in [10, 5, 1, 0] {
        assert_eq!(ui.handle(Ev::Ccw), Act::SettingsChanged);
        assert_eq!(ui.saver_min, want);
    }
    assert_eq!(ui.handle(Ev::Ccw), Act::None, "stays at never");
    // a click leaves the value, the wheel browses again
    assert_eq!(ui.handle(Ev::Click), Act::None);
    assert!(!ui.row_edit);
    ui.handle(Ev::Cw);
    assert_eq!(ui.port_sel, c as i32 + 2);
    // back LEDs row: CW = on, CCW = off
    ui.handle(Ev::Click);
    assert_eq!(ui.handle(Ev::Ccw), Act::SettingsChanged);
    assert!(!ui.back_leds);
    assert_eq!(ui.handle(Ev::Ccw), Act::None, "already off");
    assert_eq!(ui.handle(Ev::Cw), Act::SettingsChanged);
    assert!(ui.back_leds);
    assert_eq!(ui.handle(Ev::Click), Act::None);
    // rotation row: CW = 180°, CCW = 0°
    enter(&mut ui, c + 3);
    assert_eq!(ui.handle(Ev::Cw), Act::SettingsChanged);
    assert_eq!(ui.rotation, 1);
    assert_eq!(ui.handle(Ev::Cw), Act::None, "already 180°");
    assert_eq!(ui.handle(Ev::Ccw), Act::SettingsChanged);
    assert_eq!(ui.rotation, 0);
    assert_eq!(ui.handle(Ev::Click), Act::None);
    // corner radius row: steps of 2 px, 2 … 120, the calibration frame while it is edited
    ui.corner_r = 80;
    assert!(!ui.corner_editing());
    enter(&mut ui, c + 4);
    assert!(ui.corner_editing());
    assert_eq!(ui.handle(Ev::Cw), Act::SettingsChanged);
    assert_eq!(ui.corner_r, 82);
    assert_eq!(ui.handle(Ev::Ccw), Act::SettingsChanged);
    assert_eq!(ui.handle(Ev::Ccw), Act::SettingsChanged);
    assert_eq!(ui.corner_r, 78);
    for _ in 0..80 {
        ui.handle(Ev::Cw);
    }
    assert_eq!(ui.corner_r, 120, "the calibration's top");
    assert_eq!(ui.handle(Ev::Cw), Act::None);
    for _ in 0..80 {
        ui.handle(Ev::Ccw);
    }
    assert_eq!(ui.corner_r, 2, "and bottom");
    ui.corner_r = 81; // an odd stored value steps by 2 from where it is
    assert_eq!(ui.handle(Ev::Cw), Act::SettingsChanged);
    assert_eq!(ui.corner_r, 83);
    assert_eq!(ui.handle(Ev::Long), Act::None);
    assert!(!ui.corner_editing(), "the frame goes with the edit");
    // physical wheel row: Normal / Inverted, appended after Boot, applied live and toggled back
    assert!(!ui.wheel_invert, "default: Normal");
    assert_eq!(ui.settings_rows().0[c + 6], Row::Common(R::Wheel));
    enter(&mut ui, c + 6);
    assert_eq!(ui.handle(Ev::Cw), Act::SettingsChanged);
    assert!(ui.wheel_invert);
    assert_eq!(ui.handle(Ev::Cw), Act::None, "already Inverted");
    assert_eq!(ui.handle(Ev::Ccw), Act::SettingsChanged);
    assert!(!ui.wheel_invert);
    assert_eq!(ui.handle(Ev::Ccw), Act::None, "already Normal");
    assert_eq!(ui.handle(Ev::Click), Act::None);
    assert!(!ui.row_edit);
    // boot screen row: menu → power → port → last, the ends hold
    assert_eq!(ui.boot_screen, 0, "the menu by default");
    enter(&mut ui, c + 5);
    assert_eq!(ui.handle(Ev::Ccw), Act::None, "menu is the first");
    for want in [1, 2, 3] {
        assert_eq!(ui.handle(Ev::Cw), Act::SettingsChanged);
        assert_eq!(ui.boot_screen, want);
    }
    assert_eq!(ui.handle(Ev::Cw), Act::None, "last is the end");
    // a long press leaves the value first (the value stays: applied at once), then the rows → live
    assert_eq!(ui.handle(Ev::Long), Act::None);
    assert!(!ui.row_edit && !ui.port_live && ui.page == Page::Port);
    assert_eq!(ui.boot_screen, 3);
    assert_eq!(ui.handle(Ev::Long), Act::None);
    assert!(ui.port_live && ui.page == Page::Port, "up: the live view");
    assert_eq!(ui.handle(Ev::Long), Act::None);
    assert_eq!(ui.page, Page::Menu);
    // a long press in the menu opens the settings (the calibration is one of their rows), a
    // long press on the list goes back to the menu; from the live view (click) back to the live view
    assert_eq!(ui.handle(Ev::Long), Act::None);
    assert!(ui.page == Page::Port && !ui.port_live && ui.port_sel == 0);
    ui.row_edit = false;
    assert_eq!(ui.handle(Ev::Long), Act::None);
    assert_eq!(ui.page, Page::Menu);
    ui.handle(Ev::Click); // the port's live view
    ui.handle(Ev::Click); // its settings
    assert!(!ui.port_live && !ui.settings_from_menu);
    ui.handle(Ev::Long);
    assert!(
        ui.port_live && ui.page == Page::Port,
        "opened from the live view: back there"
    );
    // the menu's flag does not leak: a remote opening (open_settings) returns to the live view
    ui.handle(Ev::Long); // menu
    ui.handle(Ev::Long); // menu long: settings from the menu
    assert!(ui.settings_from_menu);
    ui.open_settings(1); // a remote view request
    assert!(!ui.settings_from_menu);
    ui.handle(Ev::Long);
    assert!(
        ui.page == Page::Port && ui.port_live,
        "remote: the live view"
    );
    ui.handle(Ev::Long); // menu
    assert_eq!(ui.page, Page::Menu);
    // coming back starts on the first row, not editing
    ui.handle(Ev::Click);
    ui.handle(Ev::Click);
    assert_eq!((ui.port_sel, ui.row_edit), (0, false));
}

// The port rows apply on the click, never while the wheel turns, and a long press cancels.
#[test]
fn port_rows_confirm_and_cancel() {
    let mut ui = Ui::new();
    ui.grove = false;
    ui.port_mode = PortMode::Uart;
    ui.open_settings(0);
    // cancel: the draft goes back, nothing is asked for
    ui.port_sel = 1; // mode
    ui.handle(Ev::Click);
    assert!(ui.editing_port());
    ui.handle(Ev::Cw);
    assert_eq!(ui.port_mode, PortMode::I2c, "the draft");
    assert_eq!(ui.handle(Ev::Long), Act::None);
    assert!(!ui.editing_port() && !ui.port_live);
    assert_eq!(ui.port_mode, PortMode::Uart, "cancelled: the old value");
    assert_eq!(ui.i2c_role, I2cRole::Master);
    // a draft changed and changed back is no change
    ui.handle(Ev::Click);
    ui.handle(Ev::Cw);
    ui.handle(Ev::Ccw);
    assert_eq!(ui.handle(Ev::Click), Act::None);
    // timestamps / fit / view only change what the page shows: no pins to apply
    assert_eq!(edit(&mut ui, 4, 1), Act::ViewOptsChanged);
    assert!(ui.uart_ts);
    // a common row's long press keeps what the wheel set
    ui.port_sel = ui.common_start() as i32 + 1;
    ui.handle(Ev::Click);
    ui.handle(Ev::Cw);
    ui.handle(Ev::Long);
    assert_eq!(ui.saver_min, 30);
}

// Display Fit and UART Time are runtime options the host also writes (PREFS): the wheel edits a
// draft, the applied state stays visible to GET_VIEW, a sync while editing does not clobber the
// draft, and confirming changes only the edited option (the host's write to the other survives).
#[test]
fn runtime_view_options_drafts_confirm_cancel_and_host_sync() {
    // UART / Grove: rows port, mode, baud, view, time (4); the display view replaces time with fit (4).
    let mut ui = Ui::new();
    ui.open_settings(4);
    assert_eq!(ui.selected_row(), Some(Row::Port(PortRow::Time)));
    ui.handle(Ev::Click);
    assert!(ui.editing_port());
    assert_eq!(ui.handle(Ev::Cw), Act::None);
    assert!(
        !ui.uart_ts,
        "the Time draft is not applied before the click"
    );
    assert!(ui.uart_ts_shown(), "the Time row shows the draft");
    assert_eq!(
        ui.view_info().uart_timestamps,
        Some(false),
        "GET_VIEW shows the applied state, not the draft"
    );
    // a sync while editing picks up the host's write to the other option, not over the draft
    ui.disp_inside = true;
    assert!(ui.disp_inside_shown(), "host change to Fit is applied");
    assert!(ui.uart_ts_shown(), "the Time draft survives the sync");
    assert_eq!(
        (ui.view_info().uart_timestamps, ui.view_info().disp_inside),
        (Some(false), Some(true)),
        "GET_VIEW reports the applied state of both"
    );
    // cancel: the draft is dropped, the applied state stays
    assert_eq!(ui.handle(Ev::Long), Act::None);
    assert!(!ui.row_edit && !ui.editing_port());
    assert!(!ui.uart_ts && ui.disp_inside, "cancel keeps applied state");
    assert_eq!(ui.take_view_opts_changed(), (false, false));
    // confirm: only Time is marked changed; the host's Fit write stays
    ui.handle(Ev::Click);
    ui.handle(Ev::Cw);
    ui.disp_inside = true;
    assert_eq!(ui.handle(Ev::Click), Act::ViewOptsChanged);
    assert!(
        ui.uart_ts && ui.disp_inside,
        "confirmed; the other option kept"
    );
    assert_eq!(
        ui.take_view_opts_changed(),
        (true, false),
        "only Time changed"
    );
    assert_eq!(ui.take_view_opts_changed(), (false, false), "cleared");
    // wheel off and back: no change, nothing applied
    ui.open_settings(4);
    ui.handle(Ev::Click);
    ui.handle(Ev::Ccw);
    assert!(
        ui.uart_ts && !ui.uart_ts_shown(),
        "draft off, applied still on"
    );
    ui.handle(Ev::Cw);
    assert!(ui.uart_ts_shown(), "draft back on");
    assert_eq!(ui.handle(Ev::Click), Act::None);
    assert!(ui.uart_ts, "unchanged applied state");
    assert_eq!(ui.take_view_opts_changed(), (false, false));

    // Display Fit: the same, with the host writing Time meanwhile.
    let mut ui = Ui::new();
    ui.port_view = PortView::Display;
    ui.open_settings(4);
    assert_eq!(ui.selected_row(), Some(Row::Port(PortRow::DispFit)));
    ui.handle(Ev::Click);
    ui.handle(Ev::Cw);
    assert!(
        !ui.disp_inside,
        "the Fit draft is not applied before the click"
    );
    assert!(ui.disp_inside_shown(), "the Fit row shows the draft");
    assert_eq!(ui.view_info().disp_inside, Some(false), "GET_VIEW: applied");
    // cancel: host's Time write stays, draft dropped
    ui.uart_ts = true;
    assert!(ui.disp_inside_shown(), "the Fit draft survives the sync");
    assert_eq!(ui.handle(Ev::Long), Act::None);
    assert!(!ui.disp_inside && ui.uart_ts, "cancel keeps applied state");
    assert!(!ui.disp_inside_shown(), "the row shows the applied state");
    // confirm: only Fit changed, host's Time write survives
    ui.handle(Ev::Click);
    ui.handle(Ev::Cw);
    ui.uart_ts = true;
    assert_eq!(ui.view_info().disp_inside, Some(false));
    assert_eq!(ui.handle(Ev::Click), Act::ViewOptsChanged);
    assert!(
        ui.disp_inside && ui.uart_ts,
        "confirmed; the other option kept"
    );
    assert_eq!(
        ui.take_view_opts_changed(),
        (false, true),
        "only Fit changed"
    );
}

#[test]
fn settings_scroll() {
    // the first row shown: the selected one in the middle row where it can be
    assert_eq!(scroll_top(0, 8), 0, "the start: on the first row");
    assert_eq!(scroll_top(1, 8), 0, "second row: still the top");
    assert_eq!(
        scroll_top(2, 8),
        1,
        "from the third on it stays in the middle"
    );
    assert_eq!(scroll_top(4, 8), 3);
    assert_eq!(
        scroll_top(6, 8),
        5,
        "one before the last: the last row below it"
    );
    assert_eq!(scroll_top(7, 8), 5, "the last row ends the list");
    assert_eq!(scroll_top(1, 2), 0, "a short list does not scroll");
    assert_eq!(scroll_top(0, 0), 0, "an empty one neither");
    // walking the UART's list (5 port + 8 common rows) with the wheel: the selected row stays
    // visible
    let mut ui = Ui::new();
    ui.open_settings(0);
    let (_, n) = ui.settings_rows();
    assert_eq!(n, 13);
    let mut tops = Vec::new();
    for _ in 0..n {
        let sel = ui.port_sel as usize;
        assert!(
            (ui.port_top..ui.port_top + SETTINGS_VISIBLE).contains(&sel),
            "row {sel} visible in {}",
            ui.port_top
        );
        tops.push(ui.port_top);
        ui.handle(Ev::Cw);
    }
    assert_eq!(
        tops,
        [0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 10],
        "scroll positions going down"
    );
    assert_eq!((ui.port_sel, ui.port_top), (12, 10), "the end: no wrap");
    ui.handle(Ev::Cw);
    assert_eq!((ui.port_sel, ui.port_top), (12, 10), "cw on the last row");
    for _ in 0..n {
        ui.handle(Ev::Ccw);
    }
    assert_eq!((ui.port_sel, ui.port_top), (0, 0), "ccw on the first row");
    // IO on XIAO: port, mode, pull-ups, view (4 + 8 rows)
    let mut io = Ui::new();
    io.grove = false;
    io.port_mode = PortMode::Io;
    io.open_settings(8);
    assert_eq!((io.port_sel, io.port_top), (8, 7));
    assert_eq!(io.common_start(), 4, "the port rows come first");
    // opening past the end is clamped
    io.open_settings(99);
    assert_eq!(io.port_sel, 11);
}

// What the Mate shows after the splash: the chosen page, or the page saved last.
#[test]
fn boot_screen_pages() {
    assert_eq!(
        [0, 1, 2].map(|b| boot_page(b, 3)),
        [0, 1, 2],
        "menu / power / port ignore the last page"
    );
    assert_eq!(boot_page(3, 1), 1, "last = power");
    assert_eq!(boot_page(3, 3), 3, "last = board");
    assert_eq!(boot_page(3, 9), 3, "an out-of-range last page is clamped");
    assert_eq!(boot_page(7, 2), 0, "garbage = the menu");
    let mut ui = Ui::new();
    assert!(
        ui.show_page(1) && ui.page == Page::Power,
        "power: a new session"
    );
    assert!(!ui.show_page(2) && ui.page == Page::Port && ui.port_live && ui.port_sel == -1);
    assert!(!ui.show_page(3) && ui.page == Page::Board);
    assert!(!ui.show_page(0) && ui.page == Page::Menu);
    // the page code of the page shown; the settings list counts as the port
    for (code, page) in [
        (0, Page::Menu),
        (1, Page::Power),
        (2, Page::Port),
        (3, Page::Board),
    ] {
        ui.page = page;
        assert_eq!(ui.page_code(), code);
    }
    ui.open_settings(0);
    assert_eq!(ui.page_code(), 2, "settings = port");
    assert_eq!(boot_page(3, ui.page_code()), 2);
}

/// Enters the Power page from the menu (the menu starts on Port).
fn enter_power(ui: &mut Ui) -> Act {
    ui.page = Page::Menu;
    ui.menu_sel = MenuItem::Power;
    ui.handle(Ev::Click)
}

#[test]
fn power_hold() {
    let mut ui = Ui::new();
    assert_eq!(enter_power(&mut ui), Act::PowerReset);
    for view in [0, 1] {
        ui.power_view = view;
        ui.power_hold = false;
        assert_eq!(ui.handle(Ev::Click), Act::PowerHold, "view {view}: freeze");
        assert!(ui.power_hold);
        assert_eq!(ui.handle(Ev::Click), Act::PowerHold, "view {view}: release");
        assert!(!ui.power_hold);
        assert!(!ui.stats_stopped, "the click leaves the statistics alone");
    }
    // a hold ends with the view
    ui.power_view = 0;
    ui.handle(Ev::Click);
    assert!(ui.power_hold);
    ui.handle(Ev::Cw);
    assert!(!ui.power_hold, "wheel: another view");
    ui.power_view = 1;
    ui.handle(Ev::Click);
    ui.handle(Ev::Ccw);
    assert!(!ui.power_hold, "wheel the other way");
    // … and with the page
    ui.power_view = 0;
    ui.handle(Ev::Click);
    assert!(ui.power_hold);
    ui.handle(Ev::Long);
    assert!(!ui.power_hold && ui.page == Page::Menu, "long press leaves");
    ui.power_hold = true;
    enter_power(&mut ui);
    assert!(!ui.power_hold, "entering never starts frozen");
    ui.power_hold = true;
    ui.show_page(1);
    assert!(!ui.power_hold, "nor does the boot screen");
}

#[test]
fn power_statistics_window() {
    let mut ui = Ui::new();
    enter_power(&mut ui);
    ui.power_view = POWER_VIEW_STATS;
    assert!(!ui.stats_stopped, "the window runs from entering the page");
    assert_eq!(ui.handle(Ev::Click), Act::PowerStop, "RUN -> STOP");
    assert!(ui.stats_stopped);
    assert_eq!(
        ui.handle(Ev::Click),
        Act::PowerReset,
        "STOP -> a new window"
    );
    assert!(!ui.stats_stopped);
    assert_eq!(ui.handle(Ev::Click), Act::PowerStop);
    // a stopped window stays on screen: other views, leaving and coming back
    ui.handle(Ev::Cw);
    assert!(ui.stats_stopped, "another view");
    ui.handle(Ev::Click); // the graph: the time base
    ui.handle(Ev::Cw);
    ui.handle(Ev::Cw);
    assert_eq!(ui.power_view, 1);
    assert_eq!(
        ui.handle(Ev::Click),
        Act::PowerHold,
        "no window action here"
    );
    assert!(ui.stats_stopped);
    ui.power_view = POWER_VIEW_STATS;
    assert_eq!(ui.handle(Ev::Long), Act::None, "leaving keeps it");
    assert_eq!(enter_power(&mut ui), Act::None, "entering keeps it");
    assert!(ui.stats_stopped && ui.page == Page::Power);
    assert!(!ui.power_entry_resets());
    assert!(!ui.show_page(1), "the boot screen too");
    // the next click starts a new one; then leaving and entering reset as before
    assert_eq!(ui.handle(Ev::Click), Act::PowerReset);
    assert!(!ui.stats_stopped && ui.power_entry_resets());
    assert_eq!(ui.handle(Ev::Long), Act::PowerReset);
    assert_eq!(enter_power(&mut ui), Act::PowerReset);
    assert!(ui.show_page(1));
}

#[test]
fn power_graph_click_unchanged() {
    let mut ui = Ui::new();
    enter_power(&mut ui);
    ui.power_view = POWER_VIEW_GRAPH;
    assert_eq!(ui.handle(Ev::Click), Act::None);
    assert_eq!(ui.chart_tb, 1);
    assert!(!ui.power_hold && !ui.stats_stopped);
}

#[test]
fn view_info_maps_the_applied_state() {
    use dm_core::remote::{
        VIEW_FLAG_PORT_LIVE, VIEW_FLAG_POWER_HOLD, VIEW_FLAG_SETTINGS_EDITING,
        VIEW_FLAG_STATS_STOPPED, VIEW_PAGE_BOARD, VIEW_PAGE_MENU, VIEW_PAGE_PORT, VIEW_PAGE_POWER,
    };
    let mut ui = Ui::new();
    let v = ui.view_info();
    assert_eq!(
        (v.page, v.subview, v.param, v.flags),
        (VIEW_PAGE_MENU, 0, 0, 0),
        "boot: menu on Port"
    );
    assert_eq!(
        (v.uart_timestamps, v.disp_inside, v.power_view),
        (Some(false), Some(false), Some(0)),
        "new firmware reports the runtime options and stored power view on every page"
    );
    ui.uart_ts = true;
    ui.disp_inside = true;
    ui.power_view = 2;
    let v = ui.view_info();
    assert_eq!(
        (v.uart_timestamps, v.disp_inside, v.power_view),
        (Some(true), Some(true), Some(2)),
        "outside the Power page too"
    );
    ui.uart_ts = false;
    ui.disp_inside = false;
    ui.power_view = 0;
    ui.handle(Ev::Cw);
    let v = ui.view_info();
    assert_eq!((v.page, v.subview), (VIEW_PAGE_MENU, 1), "menu wheel");
    ui.handle(Ev::Click);
    assert_eq!(ui.page, Page::Power);
    ui.power_view = POWER_VIEW_GRAPH;
    ui.chart_tb = 2;
    let v = ui.view_info();
    assert_eq!(
        (v.page, v.subview, v.param, v.flags),
        (VIEW_PAGE_POWER, 3, 2, 0),
        "power graph time base"
    );
    assert_eq!(v.power_view, Some(3));
    ui.power_hold = true;
    ui.stats_stopped = true;
    let v = ui.view_info();
    assert_eq!(v.flags, VIEW_FLAG_POWER_HOLD | VIEW_FLAG_STATS_STOPPED);
    // port live logic time base
    ui.page = Page::Port;
    ui.port_live = true;
    ui.port_view = PortView::Logic;
    ui.la_zoom = 2;
    let v = ui.view_info();
    assert_eq!(
        (v.page, v.subview, v.param, v.flags),
        (
            VIEW_PAGE_PORT,
            PortView::Logic as u8,
            2,
            VIEW_FLAG_PORT_LIVE
        ),
        "port live logic"
    );
    ui.port_view = PortView::Main;
    let v = ui.view_info();
    assert_eq!((v.subview, v.param), (PortView::Main as u8, 0));
    // port settings row + edit flag
    ui.open_settings(4);
    ui.row_edit = true;
    let v = ui.view_info();
    assert_eq!(
        (v.page, v.subview, v.flags),
        (VIEW_PAGE_PORT, 4, VIEW_FLAG_SETTINGS_EDITING),
        "settings row and edit"
    );
    // board pins
    ui.page = Page::Board;
    ui.board_view = dm_core::ui::BOARD_VIEW_PINS;
    let v = ui.view_info();
    assert_eq!(
        (v.page, v.subview, v.flags),
        (VIEW_PAGE_BOARD, 1, 0),
        "board pins"
    );
}
