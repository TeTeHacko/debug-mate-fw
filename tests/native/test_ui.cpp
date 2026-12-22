// Host tests: LED frame (vs. stock updateBaudLED), button, encoder, UI navigation.
#include <cstring>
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

// A wheel fed pin state by pin state (what the edge interrupts see), starting in the detent (A/B = 3).
struct Wheel {
    dm_encoder_t e;
    int steps = 0;
    Wheel() { dm_encoder_init(&e); }
    void to(std::initializer_list<unsigned> states)
    {
        for (unsigned ab : states) steps += dm_encoder_feed(&e, ab);
    }
    void cw() { to({2, 0, 1, 3}); }  // the counter's positive direction
    void ccw() { to({1, 0, 2, 3}); }
};

static void test_encoder_map()
{
    CHECK(dm_encoder_map(1, true, false) == -1, "wiring inversion alone (the current direction)");
    CHECK(dm_encoder_map(1, true, true) == 1, "the stored setting flips it");
    CHECK(dm_encoder_map(-2, true, true) == -2, "both ways");
    CHECK(dm_encoder_map(3, false, false) == 3 && dm_encoder_map(3, false, true) == -3, "no wiring inversion");
    CHECK(dm_encoder_map(0, true, true) == 0, "no step, no sign");
}

static void test_encoder()
{
    {
        Wheel w; // clean detents, both directions
        w.cw(), w.cw(), w.cw();
        CHECK(w.steps == 3, "clean cw: %d", w.steps);
        w.ccw(), w.ccw();
        CHECK(w.steps == 1, "clean ccw: %d", w.steps);
    }
    {
        Wheel w; // bounce around the detent state: nothing
        w.to({2, 3, 2, 3, 1, 3, 1, 3});
        CHECK(w.steps == 0 && w.e.state == 0, "bounce: %d", w.steps);
    }
    {
        Wheel w; // bounce inside a cycle (contacts chatter on an edge) still ends in one step
        w.to({2, 3, 2, 0, 2, 0, 1, 0, 1, 3});
        CHECK(w.steps == 1, "chatter inside a cycle: %d", w.steps);
    }
    {
        Wheel w; // a detent not turned all the way (falls back): no step, and nothing is left behind
        w.to({2, 0, 2, 3});
        CHECK(w.steps == 0 && w.e.state == 0, "half detent falls back: %d", w.steps);
        w.to({2, 0, 1, 0, 2, 3});
        CHECK(w.steps == 0, "three quarters and back: %d", w.steps);
        w.cw();
        CHECK(w.steps == 1, "the next one is exact: %d", w.steps);
    }
    {
        Wheel w; // a skipped (illegal) transition drops that detent only, the wheel resyncs at the next detent
        w.to({2, 1, 3}); // 2 -> 1 is two edges at once
        CHECK(w.steps == 0, "skipped state: %d", w.steps);
        w.cw();
        CHECK(w.steps == 1, "resynced: %d", w.steps);
    }
    {
        Wheel w; // direction reversal inside a cycle: back to the detent = nothing; a full detent back = a step
        w.to({2, 0, 2, 3});
        w.ccw();
        CHECK(w.steps == -1, "reversal then a detent back: %d", w.steps);
    }
    {
        Wheel w; // the jumpy wheel: slow turns pause 200 ms mid-detent; time does not exist for the decoder
        for (int i = 0; i < 5; i++) w.ccw();
        CHECK(w.steps == -5, "5 slow detents: %d", w.steps);
    }
    {
        // a recorded slow counter-clockwise run of the unit (2026-12-17): the pin states, in order
        const unsigned rec[] = {1, 0, 2, 3, 1, 0, 2, 3, 1, 0, 2, 3, 1, 0, 2, 3};
        Wheel w;
        for (unsigned ab : rec) w.steps += dm_encoder_feed(&w.e, ab);
        CHECK(w.steps == -4, "recorded slow run: %d", w.steps);
        // and its start with the wheel hesitating at 0: repeated identical states are no edges
        Wheel v;
        v.to({1, 1, 0, 0, 0, 2, 2, 3, 3});
        CHECK(v.steps == -1, "repeated states: %d", v.steps);
    }
    {
        Wheel w; // 20 slow + 20 fast in each direction: one step per detent, exactly
        for (int i = 0; i < 20; i++) w.cw();
        CHECK(w.steps == 20, "20 slow cw: %d", w.steps);
        for (int i = 0; i < 20; i++) w.ccw();
        CHECK(w.steps == 0, "20 fast ccw: %d", w.steps);
        for (int i = 0; i < 20; i++) w.to({2, 0, 1, 3});
        CHECK(w.steps == 20, "20 fast cw, back to back: %d", w.steps);
    }
}

static std::string rows_of(const dm_ui_t &ui)
{
    static const char *names[] = {"port", "mode", "baud", "time", "type", "role", "device", "view", "fit", "pullups"};
    dm_port_row_t r[DM_PORT_ROWS_MAX];
    int n = dm_ui_port_rows(&ui, r);
    std::string s;
    for (int i = 0; i < n; i++) s += std::string(i ? "," : "") + names[r[i]];
    return s;
}

// Settings helpers: the index of a row in the whole list, and "edit a row to a value": the row is selected, a
// click enters it, the wheel walks to the value, a click confirms. Returns the confirming click's action.
static int set_index(const dm_ui_t &ui, dm_port_row_t row)
{
    dm_port_row_t r[DM_SET_ROWS_MAX];
    int n = dm_ui_set_rows(&ui, r);
    for (int i = 0; i < n; i++) {
        if (r[i] == row) {
            return i;
        }
    }
    return -1;
}

static dm_ui_act_t set_row(dm_ui_t *ui, dm_port_row_t row, int value)
{
    ui->set_edit = false;
    ui->port_sel = set_index(*ui, row);
    dm_ui_handle(ui, DM_EV_CLICK);
    for (int guard = 0; guard < 40 && ui->set_val != value; guard++) {
        int before = ui->set_val;
        dm_ui_handle(ui, ui->set_val < value ? DM_EV_CW : DM_EV_CCW);
        if (ui->set_val == before) {
            break; // the value is not reachable (not allowed here)
        }
    }
    return dm_ui_handle(ui, DM_EV_CLICK);
}

static void test_port_modes()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    CHECK(ui.port_mode == DM_PORT_UART && ui.grove, "boot: UART on Grove");
    CHECK(rows_of(ui) == "port,mode,baud,view,time", "%s", rows_of(ui).c_str());
    dm_ui_handle(&ui, DM_EV_CLICK); // menu → port live
    dm_ui_handle(&ui, DM_EV_CLICK); // → settings
    // Grove: UART → I2C → IO → UART.
    CHECK(set_row(&ui, DM_ROW_MODE, DM_PORT_I2C) == DM_ACT_PORT_CHANGED && ui.port_mode == DM_PORT_I2C, "I2C");
    CHECK(rows_of(ui) == "port,mode,role,view" && ui.i2c_role == DM_I2C_MASTER, "%s", rows_of(ui).c_str());
    set_row(&ui, DM_ROW_MODE, DM_PORT_IO);
    CHECK(ui.port_mode == DM_PORT_IO && rows_of(ui) == "port,mode,type,view", "IO on Grove: %s", rows_of(ui).c_str());
    // IO type: levels → DHT → ultrasonic → output.
    set_row(&ui, DM_ROW_IO_TYPE, DM_IO_ULTRASONIC);
    CHECK(ui.io_type == DM_IO_ULTRASONIC, "ultrasonic");
    // Output: in the live view the wheel sets pin 1 (CW high, CCW low); click still opens the settings.
    set_row(&ui, DM_ROW_IO_TYPE, DM_IO_OUTPUT);
    CHECK(ui.io_type == DM_IO_OUTPUT && ui.io_out, "output starts high (released)");
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_IO_OUT && !ui.io_out && ui.port_live, "CCW = low");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_IO_OUT && ui.io_out, "CW = high");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(!ui.port_live && ui.port_sel == 0, "click = settings");
    set_row(&ui, DM_ROW_IO_TYPE, DM_IO_ULTRASONIC);
    CHECK(ui.io_type == DM_IO_ULTRASONIC, "back to ultrasonic: %d", ui.io_type);
    // Switching to the XIAO port: an active IO type falls back to the passive levels and the
    // type row disappears.
    CHECK(set_row(&ui, DM_ROW_PORT, 0) == DM_ACT_PORT_CHANGED && !ui.grove && ui.port_mode == DM_PORT_IO &&
              ui.io_type == DM_IO_LEVELS && rows_of(ui) == "port,mode,pullups,view",
          "XIAO: IO levels only (%s)", rows_of(ui).c_str());
    // On XIAO: IO → UART → I2C (always arriving as the sniffer: nothing driven) → IO.
    set_row(&ui, DM_ROW_MODE, DM_PORT_UART);
    CHECK(ui.port_mode == DM_PORT_UART, "IO → UART");
    set_row(&ui, DM_ROW_MODE, DM_PORT_I2C);
    CHECK(ui.port_mode == DM_PORT_I2C && ui.i2c_role == DM_I2C_SNIFF, "UART → I2C sniff on XIAO (%d)", ui.i2c_role);
    // the role row: sniff → device → master (explicit choices on XIAO) → sniff
    set_row(&ui, DM_ROW_I2C_ROLE, DM_I2C_DEVICE);
    CHECK(ui.i2c_role == DM_I2C_DEVICE && rows_of(ui) == "port,mode,pullups,role,device,view", "device: %s", rows_of(ui).c_str());
    CHECK(set_row(&ui, DM_ROW_I2C_EMU, 1) == DM_ACT_EMU_KIND && ui.i2c_emu == 1, "device kind → AHT20");
    set_row(&ui, DM_ROW_I2C_ROLE, DM_I2C_MASTER);
    CHECK(ui.i2c_role == DM_I2C_MASTER, "master on XIAO as an explicit choice (%d)", ui.i2c_role);
    // leaving I2C and coming back: the sniffer again, not the master
    set_row(&ui, DM_ROW_MODE, DM_PORT_IO);
    CHECK(ui.port_mode == DM_PORT_IO, "I2C → IO");
    set_row(&ui, DM_ROW_MODE, DM_PORT_I2C);
    CHECK(ui.port_mode == DM_PORT_I2C && ui.i2c_role == DM_I2C_SNIFF, "back in I2C on XIAO: sniff (%d)", ui.i2c_role);
    set_row(&ui, DM_ROW_MODE, DM_PORT_IO);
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
    // the device role chosen again where it runs: the slave keeps its pins (a transfer in flight was
    // cut); anything else that ends in the device role (re)starts it
    CHECK(dm_port_keeps_device(false, DM_PORT_I2C, DM_I2C_DEVICE, false, DM_PORT_I2C, DM_I2C_DEVICE),
          "XIAO device again: kept");
    CHECK(dm_port_keeps_device(true, DM_PORT_I2C, DM_I2C_DEVICE, true, DM_PORT_I2C, DM_I2C_DEVICE),
          "Grove device again: kept");
    CHECK(!dm_port_keeps_device(true, DM_PORT_I2C, DM_I2C_DEVICE, false, DM_PORT_I2C, DM_I2C_DEVICE),
          "Grove → XIAO: restarted");
    CHECK(!dm_port_keeps_device(false, DM_PORT_UART, DM_I2C_DEVICE, false, DM_PORT_I2C, DM_I2C_DEVICE),
          "from UART: started");
    CHECK(!dm_port_keeps_device(false, DM_PORT_I2C, DM_I2C_SNIFF, false, DM_PORT_I2C, DM_I2C_DEVICE),
          "sniff → device: started");
    CHECK(!dm_port_keeps_device(false, DM_PORT_I2C, DM_I2C_DEVICE, false, DM_PORT_I2C, DM_I2C_SNIFF),
          "device → sniff");
    m = DM_PORT_IO, io = DM_IO_OUTPUT;
    CHECK(dm_port_normalize(false, &m, &io, &role) && m == DM_PORT_IO && io == DM_IO_LEVELS, "output on XIAO → levels");
    CHECK(!dm_port_normalize(true, &m, &io, &role), "Grove allows everything");
    // A row index past the rows of a shorter mode is clamped.
    ui.set_edit = false;
    ui.port_sel = 20;
    ui.port_mode = DM_PORT_I2C;
    ui.grove = true;
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.port_sel == 1, "clamped then moved: %d", ui.port_sel);
}

// The Pull-ups row: only on the XIAO port in I2C / IO; the port row is just XIAO / Grove; the stored value
// survives the row disappearing; a confirm applies, a long press cancels.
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
    CHECK(dm_ui_row_count(DM_ROW_PORT) == 2 && dm_ui_row_count(DM_ROW_PULLUPS) == 2, "port: XIAO / Grove; pull-ups: off / on");
    CHECK(!ui.pullups && rows_of(ui) == "port,mode,pullups,role,view", "off by default: %s", rows_of(ui).c_str());
    CHECK(set_row(&ui, DM_ROW_PULLUPS, 1) == DM_ACT_PORT_CHANGED && !ui.grove && ui.pullups, "confirm: on");
    CHECK(set_row(&ui, DM_ROW_PULLUPS, 1) == DM_ACT_NONE, "same value = no action");
    // cancel keeps the value
    ui.port_sel = set_index(ui, DM_ROW_PULLUPS);
    ui.set_edit = false;
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.set_val == 1, "editing: on");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.set_val == 0 && ui.pullups, "off picked, not applied");
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && !ui.set_edit && ui.pullups, "long cancels");
    // the IO mode (XIAO: the passive levels) has the row too
    set_row(&ui, DM_ROW_MODE, DM_PORT_IO);
    CHECK(ui.pullups && rows_of(ui) == "port,mode,pullups,view", "IO: %s", rows_of(ui).c_str());
    // UART and Grove: no row, the value is kept
    set_row(&ui, DM_ROW_MODE, DM_PORT_UART);
    CHECK(ui.pullups && rows_of(ui) == "port,mode,baud,view,time", "UART: no row, value kept: %s", rows_of(ui).c_str());
    set_row(&ui, DM_ROW_MODE, DM_PORT_I2C);
    CHECK(ui.pullups && rows_of(ui).find("pullups") != std::string::npos, "back in I2C: the row and its value");
    CHECK(set_row(&ui, DM_ROW_PORT, 1) == DM_ACT_PORT_CHANGED && ui.grove && ui.pullups &&
              rows_of(ui).find("pullups") == std::string::npos, "Grove: no row, value kept: %s", rows_of(ui).c_str());
    CHECK(set_row(&ui, DM_ROW_PORT, 0) == DM_ACT_PORT_CHANGED && !ui.grove && ui.pullups, "back on XIAO");
    // the longest list fits
    set_row(&ui, DM_ROW_I2C_ROLE, DM_I2C_DEVICE);
    dm_port_row_t r[DM_SET_ROWS_MAX];
    CHECK(dm_ui_port_rows(&ui, r) == 6 && DM_PORT_ROWS_MAX >= 6, "XIAO I2C device: 6 rows (%s)", rows_of(ui).c_str());
}

static void test_port_views()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    CHECK(ui.port_view == DM_VIEW_MAIN && std::string(dm_ui_view_name(&ui)) == "log", "UART: the log");
    dm_ui_handle(&ui, DM_EV_CLICK); // live
    dm_ui_handle(&ui, DM_EV_CLICK); // settings, port row
    set_row(&ui, DM_ROW_VIEW, DM_VIEW_LOGIC);
    CHECK(ui.port_view == DM_VIEW_LOGIC, "UART: main → logic (no separate raw log)");
    CHECK(rows_of(ui) == "port,mode,baud,view", "the logic view has no timestamps row: %s", rows_of(ui).c_str());
    set_row(&ui, DM_ROW_VIEW, DM_VIEW_DISPLAY);
    CHECK(ui.port_view == DM_VIEW_DISPLAY && std::string(dm_ui_view_name(&ui)) == "display", "→ display");
    // the view comes before its own properties: the display view's fit replaces the log's timestamps
    CHECK(rows_of(ui) == "port,mode,baud,view,fit", "%s", rows_of(ui).c_str());
    CHECK(!ui.disp_inside, "fills by default");
    CHECK(set_row(&ui, DM_ROW_DISP_FIT, 1) == DM_ACT_VIEW_OPTS_CHANGED && ui.disp_inside, "fit: inside");
    CHECK(set_row(&ui, DM_ROW_DISP_FIT, 0) == DM_ACT_VIEW_OPTS_CHANGED && !ui.disp_inside, "fit: fill again");
    ui.port_sel = set_index(ui, DM_ROW_VIEW);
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
    set_row(&ui, DM_ROW_VIEW, DM_VIEW_MAIN);
    CHECK(ui.port_view == DM_VIEW_MAIN, "→ main");
    // I2C sniff: devices → log → logic
    ui.port_mode = DM_PORT_I2C, ui.i2c_role = DM_I2C_SNIFF;
    CHECK(std::string(dm_ui_view_name(&ui)) == "devices", "I2C: devices");
    set_row(&ui, DM_ROW_VIEW, DM_VIEW_LOG);
    CHECK(ui.port_view == DM_VIEW_LOG && std::string(dm_ui_view_name(&ui)) == "log", "the raw transactions");
    set_row(&ui, DM_ROW_VIEW, DM_VIEW_LOGIC);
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
    set_row(&ui, DM_ROW_MODE, DM_PORT_IO); // I2C → IO
    CHECK(ui.port_mode == DM_PORT_IO && ui.port_view == DM_VIEW_MAIN, "IO has no raw log: main");
}

static void test_ui_board()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    // Three menu items: CW UART → POWER → BOARD → UART, CCW the other way.
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.menu_sel == DM_MENU_BOARD, "cw twice → board");
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.menu_sel == DM_MENU_PORT, "cw wraps to uart");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.menu_sel == DM_MENU_BOARD, "ccw wraps to board");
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

// Opens the Settings list from the menu: Port → click (live view) → click (Settings).
static void open_settings(dm_ui_t *ui)
{
    ui->page = DM_PAGE_MENU;
    ui->menu_sel = DM_MENU_PORT;
    dm_ui_handle(ui, DM_EV_CLICK);
    dm_ui_handle(ui, DM_EV_CLICK);
}

// Moves the wheel (not editing) until `row` is selected.
static void select_row(dm_ui_t *ui, dm_port_row_t row)
{
    for (int guard = 0; guard < 20 && ui->port_sel != set_index(*ui, row); guard++) {
        dm_ui_handle(ui, DM_EV_CW);
    }
}

static void test_ui_settings()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    CHECK(ui.saver_min == 10 && ui.back_leds && ui.rotation == 0, "defaults: saver 10 min, back LEDs on, rotation 0");
    CHECK(ui.backlight == 100 && ui.corner_r == 64 && ui.boot_screen == DM_BOOT_MENU, "defaults: 100 %%, corner 64, boot menu");
    open_settings(&ui);
    CHECK(ui.page == DM_PAGE_PORT && !ui.port_live && ui.port_sel == 0 && !ui.set_edit, "Settings on the first row (the port)");
    dm_port_row_t rows[DM_SET_ROWS_MAX];
    int n = dm_ui_set_rows(&ui, rows);
    const dm_port_row_t expect[] = {DM_ROW_PORT,   DM_ROW_MODE,      DM_ROW_BAUD,     DM_ROW_VIEW,
                                    DM_ROW_TIME,   DM_ROW_BACKLIGHT, DM_ROW_SAVER,    DM_ROW_BACK_LEDS,
                                    DM_ROW_ROTATION, DM_ROW_CORNER,  DM_ROW_BOOT,     DM_ROW_WHEEL};
    bool same = n == 12;
    for (int i = 0; same && i < n; i++) {
        same = rows[i] == expect[i];
    }
    CHECK(same, "UART on Grove: the port's rows, then the seven common ones (%d)", n);
    CHECK(rows[10] == DM_ROW_BOOT && rows[11] == DM_ROW_WHEEL, "the wheel row is appended, existing GET_VIEW indexes stay");

    // the wheel moves over the rows and stops at both ends; it never leaves the page
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.port_sel == 1, "cw → mode");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_NONE && ui.port_sel == 0 && ui.page == DM_PAGE_PORT && !ui.port_live,
          "ccw on the first row does nothing");
    for (int i = 0; i < n + 3; i++) {
        dm_ui_handle(&ui, DM_EV_CW);
    }
    CHECK(ui.port_sel == n - 1 && ui.page == DM_PAGE_PORT && !ui.port_live, "cw stops at the last row");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_NONE && ui.port_sel == n - 1, "cw on the last row does nothing");
    ui.port_sel = set_index(ui, DM_ROW_BACKLIGHT);

    // backlight: 5 .. 100 % in steps of 5, at once
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.set_edit && ui.set_val == 19, "backlight 100 %% = the last value");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_NONE && ui.backlight == 100, "clamped at 100");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_PREFS_CHANGED && ui.backlight == 95, "100 → 95");
    for (int i = 0; i < 30; i++) {
        dm_ui_handle(&ui, DM_EV_CCW);
    }
    CHECK(ui.backlight == 5, "clamped at 5 %%");
    dm_ui_handle(&ui, DM_EV_CLICK);
    ui.backlight = 37; // set remotely: shown as the nearest step
    CHECK(dm_ui_row_cur(&ui, DM_ROW_BACKLIGHT) == 6, "37 %% shows as 35 %%");
    CHECK(dm_ui_row_is_common(DM_ROW_BACKLIGHT) && !dm_ui_row_is_common(DM_ROW_BAUD), "common rows apply at once");
    ui.backlight = 100;

    // screen saver value: click enters, the wheel steps never / 1 / 5 / 10 / 30 at once and clamps
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.set_edit, "click enters the value");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_PREFS_CHANGED && ui.saver_min == 30, "10 → 30");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_NONE && ui.saver_min == 30, "clamped at 30");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_PREFS_CHANGED && ui.saver_min == 10, "30 → 10");
    for (int i = 0; i < 3; i++) {
        dm_ui_handle(&ui, DM_EV_CCW);
    }
    CHECK(ui.saver_min == 0, "→ never");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_NONE && ui.saver_min == 0, "clamped at never");
    CHECK(ui.set_edit && ui.port_sel == set_index(ui, DM_ROW_SAVER), "the wheel stayed in the value");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE && !ui.set_edit && ui.saver_min == 0, "click confirms, value kept");

    // back LEDs: CW = on, CCW = off; a long press leaves the value and keeps what was applied
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_PREFS_CHANGED && !ui.back_leds, "ccw = off");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_NONE && !ui.back_leds, "already off");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_PREFS_CHANGED && ui.back_leds, "cw = on");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && !ui.set_edit && !ui.back_leds && !ui.port_live,
          "long leaves the value only; the common rows had applied");

    // rotation: CW = 180, CCW = 0, applied at once
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_PREFS_CHANGED && ui.rotation == 1, "cw = 180");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_NONE && ui.rotation == 1, "clamped");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_PREFS_CHANGED && ui.rotation == 0, "ccw = 0");
    dm_ui_handle(&ui, DM_EV_CLICK);

    // corner radius: 2 .. 120 px in steps of 2, at once; the calibration frame belongs to the edit
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(dm_ui_set_rows(&ui, rows) > 0 && rows[ui.port_sel] == DM_ROW_CORNER && !dm_ui_editing_corner(&ui), "corner row");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(dm_ui_editing_corner(&ui) && !dm_ui_editing_baud(&ui), "editing the corner radius: the frame is shown");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_PREFS_CHANGED && ui.corner_r == 66, "64 → 66");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_PREFS_CHANGED && ui.corner_r == 64, "→ 64");
    for (int i = 0; i < 80; i++) {
        dm_ui_handle(&ui, DM_EV_CW);
    }
    CHECK(ui.corner_r == DM_CORNER_MAX, "clamped at %d", DM_CORNER_MAX);
    for (int i = 0; i < 80; i++) {
        dm_ui_handle(&ui, DM_EV_CCW);
    }
    CHECK(ui.corner_r == DM_CORNER_MIN, "clamped at %d", DM_CORNER_MIN);
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(!dm_ui_editing_corner(&ui) && ui.corner_r == DM_CORNER_MIN, "the frame goes with the edit; the value stays");
    ui.corner_r = 81; // an odd value (dmctl corner) shows as the nearest step
    CHECK(dm_ui_row_cur(&ui, DM_ROW_CORNER) == 39 || dm_ui_row_cur(&ui, DM_ROW_CORNER) == 40, "odd radius → a step");

    // boot screen: menu / power / port / last, at once
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_PREFS_CHANGED && ui.boot_screen == DM_BOOT_POWER, "menu → power");
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.boot_screen == DM_BOOT_LAST, "→ last");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_NONE && ui.boot_screen == DM_BOOT_LAST, "clamped");
    dm_ui_handle(&ui, DM_EV_CLICK);

    // physical wheel direction: Normal / Inverted, applied at once and toggled back safely
    CHECK(!ui.wheel_invert && dm_ui_row_cur(&ui, DM_ROW_WHEEL) == 0, "default: Normal");
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(rows[ui.port_sel] == DM_ROW_WHEEL, "the last row is the wheel direction");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.set_edit && ui.set_val == 0, "editing: Normal");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_PREFS_CHANGED && ui.wheel_invert, "cw = Inverted");
    CHECK(dm_ui_row_cur(&ui, DM_ROW_WHEEL) == 1 && dm_ui_row_count(DM_ROW_WHEEL) == 2, "Inverted shows");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_NONE && ui.wheel_invert, "clamped at Inverted");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_PREFS_CHANGED && !ui.wheel_invert, "ccw = Normal");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_NONE && !ui.wheel_invert, "clamped at Normal");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE && !ui.set_edit, "click confirms the direction");
    CHECK(dm_ui_row_is_common(DM_ROW_WHEEL), "the wheel row applies at once");

    // long on the rows → the live view, again → the menu; re-entering starts on the first row
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && ui.port_live && ui.page == DM_PAGE_PORT, "long → live view");
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(ui.page == DM_PAGE_MENU && ui.menu_sel == DM_MENU_PORT, "long → menu");
    // a long press in the menu opens the settings on row 0; their long press returns to the menu
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && ui.page == DM_PAGE_PORT && !ui.port_live && ui.port_sel == 0 &&
              !ui.set_edit,
          "long in the menu opens the settings on row 0");
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && ui.page == DM_PAGE_MENU && ui.port_live && !ui.settings_from_menu,
          "their long press returns to the menu");
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.port_sel == 0 && !ui.set_edit, "re-entering starts on the first row, edit off");
}

static void test_ui_boot()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    CHECK(dm_ui_last_page(&ui) == DM_LAST_MENU, "menu");
    ui.page = DM_PAGE_POWER;
    CHECK(dm_ui_last_page(&ui) == DM_LAST_POWER, "power");
    ui.page = DM_PAGE_BOARD;
    CHECK(dm_ui_last_page(&ui) == DM_LAST_BOARD, "board");
    ui.page = DM_PAGE_PORT;
    ui.port_live = false;
    CHECK(dm_ui_last_page(&ui) == DM_LAST_PORT, "the Settings page counts as the port");
    ui.port_live = true;
    CHECK(dm_ui_last_page(&ui) == DM_LAST_PORT, "the port");

    struct {
        uint8_t boot, last;
        dm_page_t page;
    } cases[] = {{DM_BOOT_MENU, DM_LAST_BOARD, DM_PAGE_MENU}, {DM_BOOT_POWER, 0, DM_PAGE_POWER},
                 {DM_BOOT_PORT, 0, DM_PAGE_PORT},             {DM_BOOT_LAST, DM_LAST_MENU, DM_PAGE_MENU},
                 {DM_BOOT_LAST, DM_LAST_POWER, DM_PAGE_POWER}, {DM_BOOT_LAST, DM_LAST_PORT, DM_PAGE_PORT},
                 {DM_BOOT_LAST, DM_LAST_BOARD, DM_PAGE_BOARD}};
    for (auto &c : cases) {
        dm_ui_t u;
        dm_ui_init(&u);
        dm_ui_boot(&u, c.boot, c.last);
        CHECK(u.page == c.page && u.port_live && !u.set_edit, "boot %u / last %u → page %d", c.boot, c.last, (int)u.page);
    }
}

static void test_ui_scroll()
{
    // the visible window: the selection in the middle where it can be, never past the ends
    CHECK(dm_ui_set_top(0, 12) == 0 && dm_ui_set_top(1, 12) == 0, "top rows: no scroll");
    CHECK(dm_ui_set_top(2, 12) == 1 && dm_ui_set_top(6, 12) == 5 && dm_ui_set_top(9, 12) == 8 && dm_ui_set_top(11, 12) == 9,
          "the long list: the middle, then pinned to the end");
    CHECK(dm_ui_set_top(0, 8) == 0 && dm_ui_set_top(1, 8) == 0, "8 rows: no scroll at the top");
    CHECK(dm_ui_set_top(2, 8) == 1 && dm_ui_set_top(3, 8) == 2 && dm_ui_set_top(5, 8) == 4, "the selection in the middle");
    CHECK(dm_ui_set_top(6, 8) == 5 && dm_ui_set_top(7, 8) == 5, "never past the last row");
    CHECK(dm_ui_set_top(0, 2) == 0 && dm_ui_set_top(1, 3) == 0, "a short list does not scroll");
    for (int n = 1; n <= DM_SET_ROWS_MAX; n++) {
        for (int sel = 0; sel < n; sel++) {
            int top = dm_ui_set_top(sel, n);
            CHECK(sel >= top && sel < top + DM_SET_VISIBLE && top >= 0, "the selected row is visible (%d of %d)", sel, n);
        }
    }
}

static void test_ui_port_rows_apply_on_confirm()
{
    dm_ui_t ui;
    dm_ui_init(&ui); // Grove, UART, 9600
    open_settings(&ui);
    select_row(&ui, DM_ROW_PORT);
    CHECK(ui.port_sel == 0, "on the port row");
    // browsing a value changes nothing until the click
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.set_edit && ui.set_val == 1, "editing: Grove");
    CHECK(dm_ui_handle(&ui, DM_EV_CCW) == DM_ACT_NONE && ui.set_val == 0 && ui.grove, "a passing value is not applied");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_PORT_CHANGED && !ui.grove && !ui.pullups, "click applies: XIAO");
    // cancel: the old value stays
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.set_val == 1 && !ui.grove, "Grove picked, not applied");
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && !ui.set_edit && !ui.grove && !ui.port_live, "long cancels");
    // the same value confirmed = no action
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE, "same value = no action");

    // mode: UART → I2C on a click only; 
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.port_sel == 1, "mode row");
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.set_val == DM_PORT_I2C && ui.port_mode == DM_PORT_UART, "I2C picked, still UART");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_PORT_CHANGED && ui.port_mode == DM_PORT_I2C, "click enters I2C");
    open_settings(&ui);
    select_row(&ui, DM_ROW_PORT);
    dm_ui_handle(&ui, DM_EV_CLICK); // the port row, now I2C on XIAO
    CHECK(ui.set_val == 0, "XIAO");
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_NONE && ui.set_val == 1 && dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_NONE &&
              ui.set_val == 1, "the port row has two values");
}

static void test_ui_baud_inline()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    open_settings(&ui);
    select_row(&ui, DM_ROW_BAUD);
    CHECK(ui.port_sel == 2 && !dm_ui_editing_baud(&ui), "on the baud row, not editing");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(dm_ui_editing_baud(&ui) && ui.set_val == 1, "editing the baud rate (the LEDs show the cursor)");
    dm_ui_handle(&ui, DM_EV_CCW);
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.set_val == 0 && ui.baud_idx == 1, "clamp at the lowest (CCW = lower), not applied");
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && ui.baud_idx == 1 && !dm_ui_editing_baud(&ui), "cancel");
    dm_ui_handle(&ui, DM_EV_CLICK);
    for (int i = 0; i < 20; i++) {
        dm_ui_handle(&ui, DM_EV_CW);
    }
    CHECK(ui.set_val == DM_BAUD_COUNT - 1, "clamp at the highest (CW = higher)");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_BAUD_CHANGED && ui.baud_idx == DM_BAUD_COUNT - 1, "confirm");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE, "same baud = no action");
}

// Enters the Power page from the menu (the menu starts on Port).
static dm_ui_act_t enter_power(dm_ui_t *ui)
{
    ui->page = DM_PAGE_MENU;
    ui->menu_sel = DM_MENU_POWER;
    return dm_ui_handle(ui, DM_EV_CLICK);
}

static void test_power_hold()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    CHECK(enter_power(&ui) == DM_ACT_POWER_RESET, "entering resets");
    for (int view = 0; view <= 1; view++) {
        ui.power_view = view;
        ui.power_hold = false;
        CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_POWER_HOLD && ui.power_hold, "view %d: freeze", view);
        CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_POWER_HOLD && !ui.power_hold, "view %d: release", view);
        CHECK(!ui.stats_stopped, "the click leaves the statistics alone");
    }
    // a hold ends with the view
    ui.power_view = 0;
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.power_hold, "held");
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(!ui.power_hold, "wheel: another view");
    ui.power_view = 1;
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(!ui.power_hold, "wheel the other way");
    // ... and with the page
    ui.power_view = 0;
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(!ui.power_hold && ui.page == DM_PAGE_MENU, "long press leaves");
    ui.power_hold = true;
    enter_power(&ui);
    CHECK(!ui.power_hold, "entering never starts frozen");
    ui.power_hold = true;
    dm_ui_boot(&ui, DM_BOOT_POWER, 0);
    CHECK(!ui.power_hold, "nor does the boot screen");
}

static void test_power_window()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    enter_power(&ui);
    ui.power_view = DM_POWER_VIEW_STATS;
    CHECK(!ui.stats_stopped, "the window runs from entering the page");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_POWER_STOP && ui.stats_stopped, "RUN -> STOP");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_POWER_RESET && !ui.stats_stopped, "STOP -> a new window");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_POWER_STOP, "stop again");
    // a stopped window stays on screen: other views, leaving and coming back
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.stats_stopped, "another view");
    dm_ui_handle(&ui, DM_EV_CLICK); // the graph: the time base
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_handle(&ui, DM_EV_CW);
    CHECK(ui.power_view == 1, "view 1");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_POWER_HOLD && ui.stats_stopped, "no window action here");
    ui.power_view = DM_POWER_VIEW_STATS;
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE, "leaving keeps it");
    CHECK(enter_power(&ui) == DM_ACT_NONE && ui.stats_stopped && ui.page == DM_PAGE_POWER, "entering keeps it");
    CHECK(!dm_ui_power_entry_resets(&ui), "a remote view change keeps it too");
    // the next click starts a new one; then leaving and entering reset as before
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_POWER_RESET, "new window");
    CHECK(!ui.stats_stopped && dm_ui_power_entry_resets(&ui), "running again");
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_POWER_RESET, "leaving resets");
    CHECK(enter_power(&ui) == DM_ACT_POWER_RESET, "entering resets");
    // the graph's click is unchanged
    ui.power_view = DM_POWER_VIEW_GRAPH;
    ui.chart_tb = 0;
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE && ui.chart_tb == 1 && !ui.power_hold && !ui.stats_stopped,
          "graph: time base");
}

static void test_pins_arrangement()
{
    // the whole drawing turns about its box: an involution, the size stays
    for (int slot = 0; slot < 14; slot++) {
        for (int line = 0; line < DM_PINS_CELL_LINES; line++) {
            dm_rect_t r = dm_ui_pins_cell(slot, line);
            dm_rect_t n = dm_ui_pins_arranged(r, false);
            CHECK(n.x == r.x && n.y == r.y && n.w == r.w && n.h == r.h, "normal: unchanged");
            dm_rect_t t = dm_ui_pins_arranged(r, true);
            CHECK(t.w == r.w && t.h == r.h, "size stays");
            dm_rect_t back = dm_ui_pins_arranged(t, true);
            CHECK(back.x == r.x && back.y == r.y, "twice = as laid out (slot %d line %d)", slot, line);
        }
    }
    // the bottom row's first pin (D0, next to the USB connector) goes to the top-right, the top row to the bottom
    dm_rect_t d0 = dm_ui_pins_cell(0, 0), d0r = dm_ui_pins_arranged(d0, true);
    dm_rect_t d6r = dm_ui_pins_arranged(dm_ui_pins_cell(6, 0), true);
    CHECK(d0r.x > d6r.x && d0r.y < d0.y, "D0 name: the USB side is on the right, the row moved up");
    dm_rect_t p5v = dm_ui_pins_cell(7, 0), p5vr = dm_ui_pins_arranged(p5v, true);
    CHECK(p5v.y < d0.y && p5vr.y > d0r.y, "top and bottom rows swap");
    // the name keeps its place relative to the board edge: bottom row names are just under the edge, turned just over
    dm_rect_t usb = {DM_PINS_X0 - 14, DM_PINS_EDGE_TOP + 16, 16, DM_PINS_EDGE_BOT - DM_PINS_EDGE_TOP - 32};
    dm_rect_t usbr = dm_ui_pins_arranged(usb, true);
    CHECK(usbr.x > DM_PINS_X0 + 6 * DM_PINS_W, "the USB connector on the right: x=%d", usbr.x);
    // no cell leaves the visible area when turned
    for (int slot = 0; slot < 14; slot++) {
        dm_rect_t t = dm_ui_pins_arranged(dm_ui_pins_cell(slot, 0), true);
        CHECK(t.x >= 0 && t.x + t.w <= 296 && t.y >= 0 && t.y + t.h <= 240, "slot %d inside the screen", slot);
    }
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

    // POWER: click on U/I/P and low power = HOLD, the page stays.
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(ui.page == DM_PAGE_POWER && ui.power_view == 1, "back on power");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_POWER_HOLD && ui.page == DM_PAGE_POWER && ui.power_hold,
          "click = hold, stays");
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
    // Click = deeper: Settings on its first row, the port (UART has port, mode, baud, the view and its timestamps,
    // then the seven common rows).
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_NONE && !ui.port_live && ui.port_sel == 0,
          "click opens the settings");
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(ui.port_sel == 0, "ccw stops at the first row");
    for (int i = 0; i < 4; i++) {
        dm_ui_handle(&ui, DM_EV_CW);
    }
    CHECK(ui.port_sel == 4, "timestamps");
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(dm_ui_handle(&ui, DM_EV_CW) == DM_ACT_NONE && !ui.uart_ts, "the value is picked, not applied yet");
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_VIEW_OPTS_CHANGED && ui.uart_ts && !ui.port_live,
          "click = timestamps on");
    for (int i = 0; i < 4; i++) {
        dm_ui_handle(&ui, DM_EV_CCW);
    }
    CHECK(ui.port_sel == 0, "back on the port row");
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_CCW);
    dm_ui_handle(&ui, DM_EV_CCW);
    CHECK(dm_ui_handle(&ui, DM_EV_CLICK) == DM_ACT_PORT_CHANGED && !ui.grove, "switch to XIAO");
    // Long = up: back to the live view, again to the menu.
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(ui.page == DM_PAGE_PORT && ui.port_live && ui.port_sel == -1, "long: settings → live");
    dm_ui_handle(&ui, DM_EV_CCW);
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(ui.page == DM_PAGE_MENU && ui.uart_scroll == 0, "long: live → menu");
    open_settings(&ui);
    CHECK(ui.page == DM_PAGE_PORT && !ui.port_live && ui.port_sel == 0, "back in the settings");
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && ui.page == DM_PAGE_MENU, "uart back");
    // the menu's long press: the settings, whichever item is selected; their long press: the menu again
    ui.menu_sel = DM_MENU_BOARD;
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && ui.page == DM_PAGE_PORT && !ui.port_live && ui.port_sel == 0 &&
              ui.settings_from_menu,
          "long in menu: settings");
    CHECK(dm_ui_handle(&ui, DM_EV_LONG) == DM_ACT_NONE && ui.page == DM_PAGE_MENU && ui.menu_sel == DM_MENU_BOARD &&
              !ui.settings_from_menu,
          "settings' long press: the menu");
    // opened by the click in the live view: back to the live view, as before
    ui.menu_sel = DM_MENU_PORT;
    dm_ui_handle(&ui, DM_EV_CLICK); // live
    dm_ui_handle(&ui, DM_EV_CLICK); // settings
    CHECK(!ui.port_live && !ui.settings_from_menu, "opened from the live view");
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(ui.page == DM_PAGE_PORT && ui.port_live, "back in the live view");
    // the flag does not leak into a later opening from the live view (a click clears it, as a remote request does)
    dm_ui_handle(&ui, DM_EV_LONG); // menu
    dm_ui_handle(&ui, DM_EV_LONG); // settings from the menu
    ui.settings_from_menu = false; // what the firmware does on a remote `view settings`
    ui.page = DM_PAGE_PORT;
    ui.port_live = true;
    ui.port_sel = -1;
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_handle(&ui, DM_EV_LONG);
    CHECK(ui.page == DM_PAGE_PORT && ui.port_live, "remote opening: the live view");
    // …and a click that opens the settings clears a stale flag by itself
    ui.settings_from_menu = true;
    dm_ui_handle(&ui, DM_EV_CLICK);
    CHECK(!ui.settings_from_menu, "click in the live view clears the flag");
}

static void test_pins_supply()
{
    dm_rect_t f = dm_ui_pins_supply();
    // three pin columns wide, the two lines above the names of the top row
    CHECK(f.x == 32 && f.y == 30 && f.w == 3 * DM_PINS_W && f.h == 2 * DM_PINS_LINE, "field %d,%d %dx%d", f.x, f.y, f.w, f.h);
    CHECK(f.y + f.h == dm_ui_pins_cell(7, 0).y, "ends where the names start");
    CHECK(f.x == dm_ui_pins_cell(7, 2).x && f.x + f.w == dm_ui_pins_cell(9, 1).x + DM_PINS_W, "spans 5V .. 3V3");
    // the number column and the unit sit inside the field
    CHECK(DM_PINS_SUPPLY_NUM_X >= 0 && DM_PINS_SUPPLY_UNIT_X >= DM_PINS_SUPPLY_NUM_X + DM_PINS_SUPPLY_NUM_W &&
              DM_PINS_SUPPLY_UNIT_X + 32 <= f.w,
          "columns inside the field");
    // turned: it moves below the board with the pins, size unchanged, twice = as laid out
    dm_rect_t t = dm_ui_pins_arranged(f, true);
    CHECK(t.w == f.w && t.h == f.h && t.y > DM_PINS_EDGE_BOT, "rotated: below the board (y=%d)", t.y);
    CHECK(t.x >= 0 && t.x + t.w <= 296, "rotated: inside the screen");
    dm_rect_t back = dm_ui_pins_arranged(t, true);
    CHECK(back.x == f.x && back.y == f.y, "involution");
    // it is exactly the union of the three pins' value cells, mirrored with them
    for (int slot = 7; slot < 10; slot++) {
        for (int line = 1; line < 3; line++) {
            dm_rect_t c = dm_ui_pins_arranged(dm_ui_pins_cell(slot, line), true);
            CHECK(c.x >= t.x && c.x + c.w <= t.x + t.w && c.y >= t.y && c.y + c.h <= t.y + t.h, "cell %d/%d inside", slot, line);
        }
    }
}

static void test_pins_supply_text()
{
    char num[2][24], unit[2][12];
    dm_ui_pins_supply_text(true, 5.020, 3.508e-3, num, unit);
    CHECK(strcmp(num[0], "5.020") == 0 && strcmp(unit[0], "V") == 0, "U: %s %s", num[0], unit[0]);
    CHECK(strcmp(num[1], "3.508") == 0 && strcmp(unit[1], "mA") == 0, "I: %s %s", num[1], unit[1]);
    dm_ui_pins_supply_text(true, 4.992, 12.5e-6, num, unit);
    CHECK(strcmp(unit[1], "\xc2\xb5" "A") == 0, "I in microamps: %s", unit[1]);
    dm_ui_pins_supply_text(true, 3.3, 1.2, num, unit);
    CHECK(strcmp(unit[1], "A") == 0, "I in amps: %s %s", num[1], unit[1]);
    dm_ui_pins_supply_text(false, 5.0, 1.0, num, unit);
    CHECK(strcmp(num[0], "-") == 0 && unit[0][0] == 0 && strcmp(num[1], "-") == 0 && unit[1][0] == 0, "no INA228 reading: dashes");
}

static void test_view_state()
{
    dm_ui_t ui;
    dm_ui_init(&ui);
    dm_view_state_t v;
    dm_ui_view_state(&ui, &v);
    CHECK(v.page == DM_VIEW_PAGE_MENU && v.subview == DM_MENU_PORT && v.param == 0 && v.flags == 0, "boot: menu");
    CHECK(!v.uart_ts && !v.disp_inside && v.power_view == 0, "extended options default off, stored power view 0");
    ui.uart_ts = true;
    ui.disp_inside = true;
    ui.power_view = DM_POWER_VIEW_STATS;
    dm_ui_view_state(&ui, &v);
    CHECK(v.uart_ts && v.disp_inside && v.power_view == DM_POWER_VIEW_STATS,
          "UART timestamps, display fit and stored power view are reported on any page");
    ui.uart_ts = false;
    ui.disp_inside = false;
    ui.power_view = 0;
    // physical navigation updates the applied state
    dm_ui_handle(&ui, DM_EV_CW);
    dm_ui_view_state(&ui, &v);
    CHECK(v.page == DM_VIEW_PAGE_MENU && v.subview == DM_MENU_POWER, "menu wheel");
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_view_state(&ui, &v);
    CHECK(v.page == DM_VIEW_PAGE_POWER && v.subview == 0 && v.param == 0 && v.flags == 0, "power U/I/P");
    for (int i = 0; i < DM_POWER_VIEW_GRAPH; i++) {
        dm_ui_handle(&ui, DM_EV_CW);
    }
    dm_ui_view_state(&ui, &v);
    CHECK(v.page == DM_VIEW_PAGE_POWER && v.subview == DM_POWER_VIEW_GRAPH && v.param == 0, "power graph");
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_view_state(&ui, &v);
    CHECK(v.param == 1, "graph time base after a click");
    ui.power_view = DM_POWER_VIEW_STATS;
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_view_state(&ui, &v);
    CHECK(v.subview == DM_POWER_VIEW_STATS && (v.flags & DM_VIEW_FLAG_STATS_STOPPED), "statistics STOP flag");
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_view_state(&ui, &v);
    CHECK(!(v.flags & DM_VIEW_FLAG_STATS_STOPPED), "statistics running");
    ui.power_view = 0;
    dm_ui_handle(&ui, DM_EV_CLICK);
    dm_ui_view_state(&ui, &v);
    CHECK(v.flags & DM_VIEW_FLAG_POWER_HOLD, "HOLD flag");
    // port live: view and logic time base
    ui.page = DM_PAGE_PORT;
    ui.port_live = true;
    ui.port_view = DM_VIEW_LOGIC;
    ui.la_zoom = 2;
    dm_ui_view_state(&ui, &v);
    CHECK(v.page == DM_VIEW_PAGE_PORT && (v.flags & DM_VIEW_FLAG_PORT_LIVE) && v.subview == DM_VIEW_LOGIC && v.param == 2,
          "port live logic time base");
    ui.port_view = DM_VIEW_MAIN;
    dm_ui_view_state(&ui, &v);
    CHECK(v.subview == DM_VIEW_MAIN && v.param == 0, "port live main: param 0");
    // port settings: selected row and edit flag
    ui.port_live = false;
    ui.port_sel = 3;
    ui.set_edit = true;
    dm_ui_view_state(&ui, &v);
    CHECK(v.page == DM_VIEW_PAGE_PORT && !(v.flags & DM_VIEW_FLAG_PORT_LIVE) && v.subview == 3 &&
              (v.flags & DM_VIEW_FLAG_SETTINGS_EDITING),
          "settings row and editing");
    // board: summary / pins
    ui.page = DM_PAGE_BOARD;
    ui.board_view = DM_BOARD_VIEW_PINS;
    dm_ui_view_state(&ui, &v);
    CHECK(v.page == DM_VIEW_PAGE_BOARD && v.subview == DM_BOARD_VIEW_PINS && v.flags == 0, "board pins");
}

static void test_corner_limits()
{
    CHECK(dm_ui_clamp_corner(-20) == 0 && dm_ui_clamp_corner(80) == 80, "negative and normal corner radii");
    CHECK(dm_ui_clamp_corner(65535) == DM_CORNER_MAX, "oversized corner");
    int radius = 65535, inset = 65535;
    dm_ui_clamp_pattern(&radius, &inset);
    CHECK(inset == DM_CORNER_MAX - 1 && radius == 1, "frame retains a positive inner area");
    radius = 0;
    inset = -1;
    dm_ui_clamp_pattern(&radius, &inset);
    CHECK(radius == 0 && inset == 0, "keep hide operation");
}

int main()
{
    test_corner_limits();
    test_pins_supply();
    test_pins_supply_text();
    test_pullups();
    test_leds();
    test_button();
    test_encoder_map();
    test_encoder();
    test_view_state();
    test_ui_nav();
    test_power_hold();
    test_power_window();
    test_pins_arrangement();
    test_ui_board();
    test_ui_settings();
    test_ui_boot();
    test_ui_scroll();
    test_ui_port_rows_apply_on_confirm();
    test_ui_baud_inline();
    test_port_modes();
    test_port_views();
    return check_summary();
}
