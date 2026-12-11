// Host tests: LED frame (vs. stock updateBaudLED), button, encoder, UI navigation.
#include <cstdint>
#include <initializer_list>
#include <string>

#include "check.h"
#include "dm_input.h"
#include "dm_leds.h"
#include "dm_settings.h"
#include "dm_ui.h"

// Stock DisplayContext::updateBaudLED() verbatim, except that instead of shiftOut it returns (dataB << 8) | dataA:
// shiftOut(dataB) goes first → ends up in U2 (upper byte), dataA in U1.
static uint16_t stock_baud_frame(int baudIndex, bool background)
{
    uint8_t dataA = 0B00000000, dataB = 0B10000000;
    if (!background) {
        dataB = 0B00000000;
    }
    if (baudIndex <= 6) {
        dataA |= 2 << baudIndex;
    } else {
        dataB |= 1 << (baudIndex - 7);
    }
    return (uint16_t)((dataB << 8) | dataA);
}

static void test_leds()
{
    for (int i = 0; i < DM_BAUD_GROUPS; i++) {
        for (bool bg : {false, true}) {
            CHECK(dm_leds_baud_frame(i, bg) == stock_baud_frame(i, bg), "idx=%d bg=%d: 0x%04X vs 0x%04X", i, bg,
                  dm_leds_baud_frame(i, bg), stock_baud_frame(i, bg));
        }
    }
    CHECK(dm_leds_baud_frame(-1, true) == DM_LEDS_BACKLIGHT, "no group");
    // the fast rates light the last group, "921600 and up"
    for (int i = DM_BAUD_GROUPS; i < DM_BAUD_COUNT; i++) {
        CHECK(dm_leds_baud_frame(i, false) == dm_leds_group_bit(DM_BAUD_GROUPS - 1), "idx=%d: 0x%04X", i,
              dm_leds_baud_frame(i, false));
    }
    CHECK(dm_leds_baud_frame(DM_BAUD_COUNT, false) == 0, "out of range");
    CHECK(dm_leds_bar_frame(0, false) == 0, "bar 0");
    CHECK(dm_leds_bar_frame(9, false) == 0x03FE, "bar 9 = all 9 groups: 0x%04X", dm_leds_bar_frame(9, false));
    CHECK(dm_leds_bar_frame(42, true) == (0x03FE | DM_LEDS_BACKLIGHT), "bar clamp");
    CHECK(dm_leds_bar_frame(3, false) == 0x000E, "bar 3: 0x%04X", dm_leds_bar_frame(3, false));
    CHECK(dm_baud_index(115200) == 5 && dm_baud_index(4800) == 0 && dm_baud_index(921600) == 8, "baud index");
    CHECK(dm_baud_index(12345) == -1, "unknown baud");
    CHECK(dm_baud_index(1000000) == 9 && dm_baud_index(5000000) == DM_BAUD_COUNT - 1, "fast rates");
    CHECK(dm_baud_rates[DM_BAUD_COUNT - 1] == DM_SETTINGS_BAUD_MAX, "up to what the settings keep");
}

// Simulates holding the button: returns the sequence of actions when sampling every 5 ms.
struct BtnRun {
    int shorts = 0, longs = 0;
    uint32_t t = 0;
    dm_button_t b;
    BtnRun() { dm_button_init(&b); }
    void hold(bool pressed, uint32_t ms)
    {
        for (uint32_t end = t + ms; t < end; t += 5) {
            dm_btn_action_t a = dm_button_update(&b, pressed, t);
            shorts += (a == DM_BTN_SHORT);
            longs += (a == DM_BTN_LONG);
        }
    }
};

static void test_button()
{
    {
        BtnRun r; // short click
        r.hold(false, 100);
        r.hold(true, 200);
        r.hold(false, 100);
        CHECK(r.shorts == 1 && r.longs == 0, "short: %d/%d", r.shorts, r.longs);
    }
    {
        BtnRun r; // long press: reported while held, only once, release does nothing
        r.hold(true, 1100);
        CHECK(r.longs == 1, "long while held: %d", r.longs);
        r.hold(true, 2000);
        r.hold(false, 100);
        CHECK(r.shorts == 0 && r.longs == 1, "long: %d/%d", r.shorts, r.longs);
    }
    {
        BtnRun r; // 500–1000 ms: nothing (stock "release")
        r.hold(true, 700);
        r.hold(false, 100);
        CHECK(r.shorts == 0 && r.longs == 0, "medium: %d/%d", r.shorts, r.longs);
    }
    {
        BtnRun r; // bounces shorter than the debounce are ignored
        for (int i = 0; i < 10; i++) {
            r.hold(true, 10);
            r.hold(false, 10);
        }
        r.hold(false, 100);
        CHECK(r.shorts == 0 && r.longs == 0, "bounces: %d/%d", r.shorts, r.longs);
    }
    {
        BtnRun r; // two clicks in a row
        r.hold(true, 100);
        r.hold(false, 100);
        r.hold(true, 100);
        r.hold(false, 100);
        CHECK(r.shorts == 2, "two clicks: %d", r.shorts);
    }
    {
        // millis (uint32) overflow in the middle of a press
        dm_button_t b;
        dm_button_init(&b);
        uint32_t t = 0xFFFFFF00u;
        int longs = 0;
        for (int i = 0; i < 300; i++, t += 5) {
            longs += dm_button_update(&b, true, t) == DM_BTN_LONG;
        }
        CHECK(longs == 1, "wrap: %d", longs);
    }
}

static void test_encoder()
{
    int32_t acc = 0;
    CHECK(dm_encoder_steps(&acc, 3) == 0 && acc == 3, "incomplete step");
    CHECK(dm_encoder_steps(&acc, 1) == 1 && acc == 0, "completed step");
    CHECK(dm_encoder_steps(&acc, -9) == -2 && acc == -1, "two back + remainder: acc=%d", acc);
    CHECK(dm_encoder_steps(&acc, 1) == 0 && acc == 0, "remainder cancels out");
    CHECK(dm_encoder_steps(&acc, 2) == 0 && dm_encoder_steps(&acc, -2) == 0 && acc == 0, "jitter in place");
}

static std::string rows_of(const dm_ui_t &ui)
{
    static const char *names[] = {"port", "mode", "baud", "time", "type", "role", "device", "view", "fit"};
    dm_port_row_t r[DM_PORT_ROWS_MAX];
    int n = dm_ui_port_rows(&ui, r);
    std::string s;
    for (int i = 0; i < n; i++) s += std::string(i ? "," : "") + names[r[i]];
    return s;
}

static void test_port_modes()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    CHECK(ui.port_mode == DM_PORT_UART && ui.grove, "boot: UART on Grove");
    CHECK(rows_of(ui) == "port,mode,baud,time,view", "%s", rows_of(ui).c_str());
    dm_ui_handle(&ui, DM_EV_CLICK); // menu → port live
    dm_ui_handle(&ui, DM_EV_CLICK); // → settings
    dm_ui_handle(&ui, DM_EV_CW);    // mode row
    // Grove: UART → I2C → IO → UART.
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_PORT_CHANGED && ui.port_mode == DM_PORT_I2C, "I2C");
    CHECK(rows_of(ui) == "port,mode,role,view" && ui.i2c_role == DM_I2C_MASTER, "%s", rows_of(ui).c_str());
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_mode == DM_PORT_IO && rows_of(ui) == "port,mode,type,view", "IO: %s", rows_of(ui).c_str());
    // IO type cycles levels → DHT → ultrasonic → output → levels.
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.port_sel == 2, "type row");
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.io_type == DM_IO_ULTRASONIC, "ultrasonic");
    // Output: in the live view the wheel sets pin 1 (CW high, CCW low); click still opens the settings.
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.io_type == DM_IO_OUTPUT && ui.io_out, "output starts high (released)");
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_IO_OUT && !ui.io_out && ui.port_live, "CCW = low");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_IO_OUT && ui.io_out, "CW = high");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(!ui.port_live && ui.port_sel == 0, "click = settings");
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.io_type == DM_IO_ULTRASONIC, "back to ultrasonic: %d", ui.io_type);
    // Switching to the XIAO port: an active IO type falls back to the passive levels and the
    // type row disappears.
    dm_ui_handle(&ui, DM_EV_CW); // the view row
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.port_sel == 0, "wraps to the port row");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_PORT_CHANGED && !ui.grove && ui.port_mode == DM_PORT_IO &&
              ui.io_type == DM_IO_LEVELS && rows_of(ui) == "port,mode,view",
          "XIAO: IO levels only (%s)", rows_of(ui).c_str());
    // On XIAO: IO → UART → I2C (always arriving as the sniffer: nothing driven) → IO.
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_mode == DM_PORT_UART, "IO → UART");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_mode == DM_PORT_I2C && ui.i2c_role == DM_I2C_SNIFF, "UART → I2C sniff on XIAO (%d)", ui.i2c_role);
    // the role row: sniff → device → master (explicit choices on XIAO) → sniff
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.i2c_role == DM_I2C_DEVICE && rows_of(ui) == "port,mode,role,device,view", "device: %s", rows_of(ui).c_str());
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_EMU_KIND && ui.i2c_emu == 1, "device kind → AHT20");
    dm_ui_handle(&ui, DM_EV_CCW);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.i2c_role == DM_I2C_MASTER, "master on XIAO as an explicit choice (%d)", ui.i2c_role);
    // leaving I2C and coming back: the sniffer again, not the master
    dm_ui_handle(&ui, DM_EV_CCW);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_mode == DM_PORT_IO, "I2C → IO");
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_mode == DM_PORT_I2C && ui.i2c_role == DM_I2C_SNIFF, "back in I2C on XIAO: sniff (%d)", ui.i2c_role);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_mode == DM_PORT_IO, "I2C → IO");
    // Grove I2C master, then the port goes to XIAO (e.g. dmctl target xiao): normalize → sniff.
    dm_port_mode_t m = DM_PORT_I2C;
    dm_io_type_t io = DM_IO_LEVELS;
    dm_i2c_role_t role = DM_I2C_MASTER;
    CHECK(!dm_port_normalize(false, &m, &io, &role) && role == DM_I2C_MASTER, "the master exists on XIAO");
    CHECK(dm_port_enter(true, DM_PORT_I2C, false, DM_PORT_I2C, &role) && role == DM_I2C_SNIFF,
          "Grove master moved to XIAO → sniff");
    role = DM_I2C_DEVICE;
    CHECK(dm_port_enter(false, DM_PORT_UART, false, DM_PORT_I2C, &role) && role == DM_I2C_SNIFF,
          "UART → I2C on XIAO → sniff");
    role = DM_I2C_MASTER;
    CHECK(!dm_port_enter(false, DM_PORT_I2C, false, DM_PORT_I2C, &role) && role == DM_I2C_MASTER,
          "chosen within I2C on XIAO: kept");
    CHECK(!dm_port_enter(false, DM_PORT_UART, true, DM_PORT_I2C, &role) && role == DM_I2C_MASTER, "Grove: kept");
    m = DM_PORT_IO, io = DM_IO_OUTPUT;
    CHECK(dm_port_normalize(false, &m, &io, &role) && m == DM_PORT_IO && io == DM_IO_LEVELS, "output on XIAO → levels");
    CHECK(!dm_port_normalize(true, &m, &io, &role), "Grove allows everything");
    // A row index past the rows of a shorter mode is clamped.
    ui.port_sel = 5;
    ui.port_mode = DM_PORT_I2C;
    ui.grove = true;
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.port_sel == 1, "clamped then moved: %d", ui.port_sel);
}

// The port row on XIAO in I2C / IO: XIAO → XIAO+PU (the Mate's pull-ups) → Grove → XIAO; in UART
// there is no pull-up step, and leaving I2C / IO for UART drops them.
static void test_pullups()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    ui.page = DM_PAGE_PORT;
    ui.port_live = false;
    ui.port_sel = 0;
    ui.grove = false;
    ui.port_mode = DM_PORT_I2C;
    ui.i2c_role = DM_I2C_SNIFF;
    CHECK(!ui.pullups, "off by default");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_PORT_CHANGED && !ui.grove && ui.pullups, "XIAO → XIAO+PU");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_PORT_CHANGED && ui.grove && !ui.pullups, "XIAO+PU → Grove");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_PORT_CHANGED && !ui.grove && !ui.pullups, "Grove → XIAO");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.pullups, "XIAO+PU again");
    dm_ui_handle(&ui, DM_EV_CW); // the mode row: I2C → IO keeps them, IO → UART drops them
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_mode == DM_PORT_IO && ui.pullups, "IO levels keeps the pull-ups");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_mode == DM_PORT_UART && !ui.pullups, "UART: no pull-ups");
    dm_ui_handle(&ui, DM_EV_CCW); // the port row in UART: straight to Grove
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_PORT_CHANGED && ui.grove && !ui.pullups, "UART: XIAO → Grove");
}

static void test_port_views()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    CHECK(ui.port_view == DM_VIEW_MAIN && std::string(dm_ui_view_name(&ui)) == "log", "UART: the log");
    dm_ui_handle(&ui, DM_EV_CLICK); // live
    dm_ui_handle(&ui, DM_EV_CLICK); // settings, port row
    dm_ui_handle(&ui, DM_EV_CCW);   // the view row (last)
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_view == DM_VIEW_LOGIC, "UART: main → logic (no separate raw log)");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_view == DM_VIEW_DISPLAY && std::string(dm_ui_view_name(&ui)) == "display", "→ display");
    // the display view's fit replaces the timestamps row (the screen has room for 5 rows)
    CHECK(rows_of(ui) == "port,mode,baud,fit,view", "%s", rows_of(ui).c_str());
    CHECK(!ui.disp_inside, "fills by default");
    ui.port_sel = 3;
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.disp_inside, "fit: inside");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(!ui.disp_inside, "fit: fill again");
    ui.port_sel = 4;
    // the display view: the wheel and the click belong to the board's game; the game is the innermost
    // level: long → the settings, their long → the menu, the menu's Port → the game again
    int sel = ui.port_sel;
    dm_ui_handle(&ui, DM_EV_LONG); // the display view's settings: long goes to the menu
    CHECK(ui.page == DM_PAGE_MENU, "settings (view display) long → the menu");
    ui.menu_sel = DM_MENU_PORT;
    dm_ui_handle(&ui, DM_EV_CLICK); // Port: the live view, i.e. the game
    CHECK(ui.page == DM_PAGE_PORT && ui.port_live, "menu → the game");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_DISP_RIGHT && dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_DISP_LEFT,
          "wheel → Right / Left");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_DISP_CLICK && ui.port_live, "click → the board's key, stays");
    dm_ui_handle(&ui, DM_EV_LONG); // out of the game: the settings
    CHECK(!ui.port_live && ui.page == DM_PAGE_PORT, "long → the settings");
    dm_ui_handle(&ui, DM_EV_LONG); // the settings' long press: the menu, not back into the game
    CHECK(ui.page == DM_PAGE_MENU && ui.port_live, "settings long → the menu");
    ui.page = DM_PAGE_PORT;
    ui.port_live = false;
    ui.port_sel = sel;
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_view == DM_VIEW_MAIN, "→ main");
    // I2C sniff: devices → log → logic
    ui.port_mode = DM_PORT_I2C, ui.i2c_role = DM_I2C_SNIFF;
    CHECK(std::string(dm_ui_view_name(&ui)) == "devices", "I2C: devices");
    ui.port_sel = 3; // port, mode, role, view
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_view == DM_VIEW_LOG && std::string(dm_ui_view_name(&ui)) == "log", "the raw transactions");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_view == DM_VIEW_LOGIC, "logic");
    CHECK(!dm_ui_view_allowed(&ui, DM_VIEW_DISPLAY), "no display view outside UART");
    // the logic view: the wheel picks the time base (CW longer), clamped
    dm_ui_handle(&ui, DM_EV_LONG); // live
    CHECK(ui.port_live, "live");
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.la_zoom == 2, "zoom %d", ui.la_zoom);
    for (int i = 0; i < 9; i++) dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.la_zoom == DM_LA_ZOOMS - 1, "clamped high");
    for (int i = 0; i < 9; i++) dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.la_zoom == 0 && ui.uart_scroll == 0, "clamped low, no history scrolling");
    // a mode without the raw log falls back to the main view
    ui.port_view = DM_VIEW_LOG;
    dm_ui_handle(&ui, DM_EV_CLICK); // settings
    ui.port_sel = 1;                // mode: I2C → IO
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_mode == DM_PORT_IO && ui.port_view == DM_VIEW_MAIN, "IO has no raw log: main");
}

static void test_ui_board()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    // Four menu items: CW UART → POWER → BOARD → SETTINGS → UART, CCW the other way.
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.menu_sel == DM_MENU_BOARD, "cw twice → board");
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.menu_sel == DM_MENU_SETTINGS, "cw → settings");
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.menu_sel == DM_MENU_PORT, "cw wraps to uart");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.menu_sel == DM_MENU_SETTINGS, "ccw wraps to settings");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.menu_sel == DM_MENU_BOARD, "ccw → board");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE && ui.page == DM_PAGE_BOARD, "enter board");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_TARGET_PROBE && ui.page == DM_PAGE_BOARD, "click = probe again");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_PINS_READ && ui.page == DM_PAGE_BOARD &&
              ui.board_view == DM_BOARD_VIEW_PINS,
          "wheel: pins view, read at once");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_PINS_READ, "click in pins = read again");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_NONE && ui.board_view == 0, "wheel wraps to the summary");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_PINS_READ && ui.board_view == DM_BOARD_VIEW_PINS, "ccw too");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.page == DM_PAGE_BOARD, "wheel never leaves the page");
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && ui.page == DM_PAGE_MENU && ui.menu_sel == DM_MENU_BOARD,
          "long = back, board stays selected");
}

static void test_ui_settings()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    CHECK(ui.saver_min == 10 && ui.back_leds, "defaults: saver 10 min, back LEDs on");
    ui.menu_sel = DM_MENU_SETTINGS;
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE && ui.page == DM_PAGE_SETTINGS && ui.set_row == DM_SET_SAVER &&
              !ui.set_edit,
          "enter the page on the first row");
    // the wheel browses the rows and wraps, never leaves the page
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.set_row == DM_SET_BACK_LEDS, "cw → back LEDs");
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.set_row == DM_SET_SAVER && ui.page == DM_PAGE_SETTINGS, "wraps");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.set_row == DM_SET_BACK_LEDS, "ccw wraps back");
    dm_ui_handle(&ui, DM_EV_CCW);

    // screen saver value: click enters, the wheel steps through never / 1 / 5 / 10 / 30 and clamps
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.set_edit, "click enters the value");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_PREFS_CHANGED && ui.saver_min == 30, "10 → 30");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_NONE && ui.saver_min == 30, "clamped at 30");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_PREFS_CHANGED && ui.saver_min == 10, "30 → 10");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.saver_min == 5, "→ 5");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.saver_min == 1, "→ 1");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.saver_min == 0, "→ never");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_NONE && ui.saver_min == 0, "clamped at never");
    CHECK(ui.page == DM_PAGE_SETTINGS && ui.set_edit && ui.set_row == DM_SET_SAVER, "the wheel stayed in the value");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE && !ui.set_edit, "click leaves the value");

    // back LEDs: CW = on, CCW = off; a long press leaves the value, the next one the page
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_PREFS_CHANGED && !ui.back_leds, "ccw = off");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_NONE && !ui.back_leds, "already off");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_PREFS_CHANGED && ui.back_leds, "cw = on");
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(ui.page == DM_PAGE_SETTINGS && !ui.set_edit, "long leaves the value only");
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && ui.page == DM_PAGE_MENU && ui.menu_sel == DM_MENU_SETTINGS,
          "long on the rows → the menu, Settings stays selected");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.set_row == DM_SET_SAVER && !ui.set_edit, "re-entering starts on the first row, edit off");
}

static void test_ui_nav()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    CHECK(ui.page == DM_PAGE_MENU && ui.menu_sel == DM_MENU_PORT && ui.baud_idx == 1 && ui.grove, "init (Grove)");

    // MENU → POWER → back with a reset
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.menu_sel == DM_MENU_POWER, "menu cw");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_POWER_RESET, "entering power resets the statistics");
    CHECK(ui.page == DM_PAGE_POWER && ui.power_view == 0, "power");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.power_view == DM_POWER_VIEW_GRAPH, "power ccw wrap to the graph: %d", ui.power_view);
    // Graph view: click cycles the time base and stays on the page, long press goes back.
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE && ui.page == DM_PAGE_POWER && ui.chart_tb == 1, "tb 1");
    for (int k = 0; k < DM_CHART_TIMEBASES - 1; k++) dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.chart_tb == 0 && ui.page == DM_PAGE_POWER, "time base wraps: %d", ui.chart_tb);
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.power_view == 0, "power cw wrap");
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_POWER_RESET && ui.page == DM_PAGE_MENU, "power back");
    // The view survives leaving and re-entering the page (persisted).
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_LONG);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.page == DM_PAGE_POWER && ui.power_view == 1, "view kept on re-entry: %d", ui.power_view);
    dm_ui_handle(&ui, DM_EV_LONG);

    // POWER: click in a non-graph view = a new statistics session, the page stays.
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.page == DM_PAGE_POWER && ui.power_view == 1, "back on power");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_POWER_RESET && ui.page == DM_PAGE_POWER, "click = reset, stays");
    dm_ui_handle(&ui, DM_EV_LONG);

    // MENU → UART opens the live view (monitor) following the newest line.
    dm_ui_handle(&ui, DM_EV_CCW);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.page == DM_PAGE_PORT && ui.port_live && ui.uart_scroll == 0 && ui.port_sel == -1,
          "uart live view");
    // Live view: wheel scrolls (CCW older), never below 0.
    dm_ui_handle(&ui, DM_EV_CCW);
    dm_ui_handle(&ui, DM_EV_CCW);
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.uart_scroll == 1 && ui.port_live, "scroll %d", ui.uart_scroll);
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.uart_scroll == 0, "clamped at newest");
    // Click = deeper: settings with the port row selected; UART has 4 rows (port, mode, baud, timestamps).
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE && !ui.port_live && ui.port_sel == 0,
          "click opens the settings");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.port_sel == 4, "ccw wraps to the view row");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.port_sel == 3, "then timestamps");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE && ui.uart_ts && !ui.port_live, "click = timestamps on");
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.port_sel == 0, "cw wraps to the port row");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_PORT_CHANGED && !ui.grove, "switch to XIAO");
    // Long = up: back to the live view, again to the menu.
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(ui.page == DM_PAGE_PORT && ui.port_live && ui.port_sel == -1, "long: settings → live");
    dm_ui_handle(&ui, DM_EV_CCW);
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(ui.page == DM_PAGE_MENU && ui.uart_scroll == 0, "long: live → menu");
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_CLICK);

    // BAUD: cursor, clamping, cancel and confirm
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.port_sel == 2, "sel baud");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.page == DM_PAGE_BAUD && ui.baud_cursor == 1, "baud page");
    dm_ui_handle(&ui, DM_EV_CCW);
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.baud_cursor == 0, "clamp at the lowest (CCW = lower)");
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && ui.baud_idx == 1 && ui.page == DM_PAGE_PORT, "cancel");
    dm_ui_handle(&ui, DM_EV_CLICK);
    for (int i = 0; i < 20; i++) {
        dm_ui_handle(&ui, DM_EV_CW);
    }
    CHECK(ui.baud_cursor == DM_BAUD_COUNT - 1, "clamp at the highest (CW = right = higher)");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_BAUD_CHANGED && ui.baud_idx == DM_BAUD_COUNT - 1, "confirm");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE, "same baud = no action");

    CHECK(ui.page == DM_PAGE_PORT && !ui.port_live && ui.port_sel == 2, "back in the settings");
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && ui.page == DM_PAGE_MENU, "uart back");
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && ui.page == DM_PAGE_MENU, "long in menu does nothing");
}

int main()
{
    test_pullups();
    test_leds();
    test_button();
    test_encoder();
    test_ui_nav();
    test_ui_board();
    test_ui_settings();
    test_port_modes();
    test_port_views();
    return check_summary();
}
