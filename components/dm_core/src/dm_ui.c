#include "dm_ui.h"

#include "dm_i2cemu.h"
#include "dm_leds.h"
#include "dm_saver.h"

/*
 * One grammar on every page (dm_ui.h): the wheel browses at the current level and never leaves
 * it, a click acts or goes one level deeper, a long press goes one level up.
 */

void dm_ui_init(dm_ui_t *ui)
{
    *ui = (dm_ui_t){
        .page = DM_PAGE_MENU,
        .menu_sel = DM_MENU_PORT,
        .port_sel = -1,
        .port_live = true,
        .grove = true,
        .io_out = true, /* default Grove (stock: XIAO; a target XIAO often uses D6/D7 for I2C) */
        .baud_idx = 1,      /* 9600 like stock */
        .baud_cursor = 1,
        .saver_min = DM_SAVER_DEFAULT_MIN,
        .back_leds = true,
    };
}

static dm_ui_act_t handle_menu(dm_ui_t *ui, dm_ev_t ev)
{
    switch (ev) {
    case DM_EV_CW:
        ui->menu_sel = (dm_menu_item_t)((ui->menu_sel + 1) % DM_MENU_ITEMS);
        break;
    case DM_EV_CCW:
        ui->menu_sel = (dm_menu_item_t)((ui->menu_sel + DM_MENU_ITEMS - 1) % DM_MENU_ITEMS);
        break;
    case DM_EV_CLICK:
        if (ui->menu_sel == DM_MENU_BOARD) {
            ui->page = DM_PAGE_BOARD;
        } else if (ui->menu_sel == DM_MENU_SETTINGS) {
            ui->page = DM_PAGE_SETTINGS;
            ui->set_row = 0;
            ui->set_edit = false;
        } else if (ui->menu_sel == DM_MENU_PORT) {
            ui->page = DM_PAGE_PORT; /* the live view (monitor) following the newest line */
            ui->port_live = true;
            ui->uart_scroll = 0;
            ui->port_sel = -1;
        } else {
            ui->page = DM_PAGE_POWER;  /* keeps the last view (persisted) */
            return DM_ACT_POWER_RESET; /* statistics session = time spent on the Power page */
        }
        break;
    case DM_EV_LONG:
        break; /* the caller uses it for the corner calibration (nothing above the menu) */
    }
    return DM_ACT_NONE;
}

/* Port live view: the UART monitor's history; in IO output mode the wheel sets the level. */
static dm_ui_act_t handle_monitor(dm_ui_t *ui, dm_ev_t ev)
{
    if (ui->port_view == DM_VIEW_DISPLAY) { /* the board's game: the wheel and the click are its keys */
        switch (ev) {
        case DM_EV_CW:
            return DM_ACT_DISP_RIGHT;
        case DM_EV_CCW:
            return DM_ACT_DISP_LEFT;
        case DM_EV_CLICK:
            return DM_ACT_DISP_CLICK;
        case DM_EV_LONG: /* out of the game: the settings (their long press then leads to the menu) */
            ui->port_live = false;
            ui->port_sel = 0;
            return DM_ACT_NONE;
        }
    }
    if (ui->port_view == DM_VIEW_LOGIC && (ev == DM_EV_CW || ev == DM_EV_CCW)) {
        int z = ui->la_zoom + (ev == DM_EV_CW ? 1 : -1); /* right = a longer time base */
        ui->la_zoom = z < 0 ? 0 : z >= DM_LA_ZOOMS ? DM_LA_ZOOMS - 1 : z;
        return DM_ACT_NONE;
    }
    if (ui->port_mode == DM_PORT_IO && ui->io_type == DM_IO_OUTPUT && (ev == DM_EV_CW || ev == DM_EV_CCW)) {
        ui->io_out = ev == DM_EV_CW;
        return DM_ACT_IO_OUT;
    }
    switch (ev) {
    case DM_EV_CW:
        ui->uart_scroll = ui->uart_scroll > 0 ? ui->uart_scroll - 1 : 0;
        break;
    case DM_EV_CCW:
        ui->uart_scroll++;
        break;
    case DM_EV_CLICK: /* deeper: the settings */
        ui->port_live = false;
        ui->port_sel = 0;
        break;
    case DM_EV_LONG:
        ui->page = DM_PAGE_MENU;
        ui->uart_scroll = 0;
        break;
    }
    return DM_ACT_NONE;
}

const char *const dm_port_mode_name[DM_PORT_MODES] = {"UART", "I2C", "IO"};
const char *const dm_io_type_name[DM_IO_TYPES] = {"levels", "DHT", "ultrasonic", "output"};
const char *const dm_i2c_role_name[DM_I2C_ROLES] = {"master", "sniff", "device"};

bool dm_port_allowed(bool grove, dm_port_mode_t mode, dm_io_type_t io, dm_i2c_role_t role)
{
    (void)role; /* every I2C role exists on both ports */
    if (grove) {
        return true;
    }
    switch (mode) {
    case DM_PORT_UART:
        return true;
    case DM_PORT_IO:
        return io == DM_IO_LEVELS;
    case DM_PORT_I2C:
        return true; /* the master and the simulated device drive D6 / D7: explicit only (dm_port_enter) */
    default:
        return false;
    }
}

bool dm_port_normalize(bool grove, dm_port_mode_t *mode, dm_io_type_t *io, dm_i2c_role_t *role)
{
    bool changed = false;
    if (*mode == DM_PORT_IO && !dm_port_allowed(grove, *mode, *io, *role)) {
        *io = DM_IO_LEVELS;
        changed = true;
    }
    if (*mode == DM_PORT_I2C && !dm_port_allowed(grove, *mode, *io, *role)) {
        *role = DM_I2C_SNIFF;
        changed = true;
    }
    if (!dm_port_allowed(grove, *mode, *io, *role)) {
        *mode = DM_PORT_UART;
        changed = true;
    }
    return changed;
}

bool dm_port_enter(bool was_grove, dm_port_mode_t was_mode, bool grove, dm_port_mode_t mode, dm_i2c_role_t *role)
{
    bool arrives = was_grove || was_mode != DM_PORT_I2C;
    if (!grove && mode == DM_PORT_I2C && arrives && *role != DM_I2C_SNIFF) {
        *role = DM_I2C_SNIFF;
        return true;
    }
    return false;
}

const char *const dm_port_view_name[DM_PORT_VIEWS] = {"main", "log", "logic", "display"};

bool dm_ui_view_allowed(const dm_ui_t *ui, dm_port_view_t v)
{
    if (v == DM_VIEW_LOG) { /* the raw transactions: only where the main view is not already a log */
        return ui->port_mode == DM_PORT_I2C && ui->i2c_role != DM_I2C_MASTER;
    }
    if (v == DM_VIEW_DISPLAY) { /* frames come over the UART */
        return ui->port_mode == DM_PORT_UART;
    }
    return v < DM_PORT_VIEWS;
}

const char *dm_ui_view_name(const dm_ui_t *ui)
{
    if (ui->port_view == DM_VIEW_LOGIC) {
        return "logic";
    }
    if (ui->port_view == DM_VIEW_DISPLAY) {
        return "display";
    }
    if (ui->port_view == DM_VIEW_LOG) {
        return "log";
    }
    switch (ui->port_mode) {
    case DM_PORT_UART:
        return "log";
    case DM_PORT_I2C:
        return "devices";
    default:
        return "values";
    }
}

int dm_ui_port_rows(const dm_ui_t *ui, dm_port_row_t rows[DM_PORT_ROWS_MAX])
{
    int n = 0;
    rows[n++] = DM_ROW_PORT;
    rows[n++] = DM_ROW_MODE;
    if (ui->port_mode == DM_PORT_UART) {
        rows[n++] = DM_ROW_BAUD;
        /* the display view has no log to timestamp: its row is the fit (the screen has room for 5) */
        rows[n++] = ui->port_view == DM_VIEW_DISPLAY ? DM_ROW_DISP_FIT : DM_ROW_TIME;
    } else if (ui->port_mode == DM_PORT_IO && ui->grove) {
        rows[n++] = DM_ROW_IO_TYPE; /* the XIAO port has the passive levels only */
    } else if (ui->port_mode == DM_PORT_I2C) {
        rows[n++] = DM_ROW_I2C_ROLE;
        if (ui->i2c_role == DM_I2C_DEVICE) {
            rows[n++] = DM_ROW_I2C_EMU;
        }
    }
    rows[n++] = DM_ROW_VIEW;
    return n;
}

/* Port settings: rows by mode (dm_ui_port_rows). */
static dm_ui_act_t handle_port(dm_ui_t *ui, dm_ev_t ev)
{
    if (ui->port_live) {
        return handle_monitor(ui, ev);
    }
    dm_port_row_t rows[DM_PORT_ROWS_MAX];
    int n = dm_ui_port_rows(ui, rows);
    if (ui->port_sel < 0 || ui->port_sel >= n) {
        ui->port_sel = 0;
    }
    switch (ev) {
    case DM_EV_CW:
        ui->port_sel = (ui->port_sel + 1) % n;
        return DM_ACT_NONE;
    case DM_EV_CCW:
        ui->port_sel = (ui->port_sel + n - 1) % n;
        return DM_ACT_NONE;
    case DM_EV_CLICK:
        switch (rows[ui->port_sel]) {
        case DM_ROW_PORT:
            /* XIAO → XIAO+PU (I2C / IO: a bus whose own pull-ups are too weak or missing) → Grove
             * (its module side has 10 kΩ to 5 V already) */
            if (!ui->grove && !ui->pullups && ui->port_mode != DM_PORT_UART) {
                ui->pullups = true;
                return DM_ACT_PORT_CHANGED;
            }
            ui->pullups = false;
            ui->grove = !ui->grove;
            dm_port_enter(!ui->grove, ui->port_mode, ui->grove, ui->port_mode, &ui->i2c_role);
            dm_port_normalize(ui->grove, &ui->port_mode, &ui->io_type, &ui->i2c_role);
            return DM_ACT_PORT_CHANGED;
        case DM_ROW_MODE:
            /* every mode exists on both ports (in its allowed form) */
            {
                dm_port_mode_t was = ui->port_mode;
                ui->port_mode = (dm_port_mode_t)((ui->port_mode + 1) % DM_PORT_MODES);
                dm_port_enter(ui->grove, was, ui->grove, ui->port_mode, &ui->i2c_role);
            }
            dm_port_normalize(ui->grove, &ui->port_mode, &ui->io_type, &ui->i2c_role);
            if (ui->port_mode == DM_PORT_UART) {
                ui->pullups = false; /* the UART's TX drives, its RX has the driver's own pull-up */
            }
            if (!dm_ui_view_allowed(ui, ui->port_view)) {
                ui->port_view = DM_VIEW_MAIN;
            }
            return DM_ACT_PORT_CHANGED;
        case DM_ROW_VIEW:
            do {
                ui->port_view = (dm_port_view_t)((ui->port_view + 1) % DM_PORT_VIEWS);
            } while (!dm_ui_view_allowed(ui, ui->port_view));
            return DM_ACT_NONE;
        case DM_ROW_I2C_EMU:
            ui->i2c_emu = (ui->i2c_emu + 1) % DM_EMU_KINDS;
            return DM_ACT_EMU_KIND;
        case DM_ROW_I2C_ROLE:
            do {
                ui->i2c_role = (dm_i2c_role_t)((ui->i2c_role + 1) % DM_I2C_ROLES);
            } while (!dm_port_allowed(ui->grove, ui->port_mode, ui->io_type, ui->i2c_role));
            if (!dm_ui_view_allowed(ui, ui->port_view)) {
                ui->port_view = DM_VIEW_MAIN;
            }
            return DM_ACT_PORT_CHANGED;
        case DM_ROW_BAUD:
            ui->page = DM_PAGE_BAUD;
            ui->baud_cursor = ui->baud_idx;
            return DM_ACT_NONE;
        case DM_ROW_DISP_FIT:
            ui->disp_inside = !ui->disp_inside;
            return DM_ACT_NONE;
        case DM_ROW_TIME:
            ui->uart_ts = !ui->uart_ts;
            return DM_ACT_NONE;
        case DM_ROW_IO_TYPE:
            ui->io_type = (dm_io_type_t)((ui->io_type + 1) % DM_IO_TYPES);
            ui->io_out = true; /* an output starts released (high, as the pull-up keeps it) */
            return DM_ACT_PORT_CHANGED;
        }
        return DM_ACT_NONE;
    case DM_EV_LONG: /* up: back to the live view; from the display view's settings to the menu (the
                      * display view's long press leads here, its click belongs to the board) */
        ui->port_live = true;
        ui->port_sel = -1;
        if (ui->port_view == DM_VIEW_DISPLAY && ui->port_mode == DM_PORT_UART) {
            ui->page = DM_PAGE_MENU;
        }
        return DM_ACT_NONE;
    }
    return DM_ACT_NONE;
}

static dm_ui_act_t handle_baud(dm_ui_t *ui, dm_ev_t ev)
{
    switch (ev) {
    case DM_EV_CW: /* right = next = the higher rate below */
        if (ui->baud_cursor < DM_BAUD_COUNT - 1) {
            ui->baud_cursor++;
        }
        return DM_ACT_NONE;
    case DM_EV_CCW:
        if (ui->baud_cursor > 0) {
            ui->baud_cursor--;
        }
        return DM_ACT_NONE;
    case DM_EV_CLICK:
        ui->page = DM_PAGE_PORT;
        if (ui->baud_cursor != ui->baud_idx) {
            ui->baud_idx = ui->baud_cursor;
            return DM_ACT_BAUD_CHANGED;
        }
        return DM_ACT_NONE;
    case DM_EV_LONG:
        ui->page = DM_PAGE_PORT;
        ui->baud_cursor = ui->baud_idx;
        return DM_ACT_NONE;
    }
    return DM_ACT_NONE;
}

static dm_ui_act_t handle_power(dm_ui_t *ui, dm_ev_t ev)
{
    switch (ev) {
    case DM_EV_CW:
        ui->power_view = (ui->power_view + 1) % DM_POWER_VIEWS;
        return DM_ACT_NONE;
    case DM_EV_CCW:
        ui->power_view = (ui->power_view + DM_POWER_VIEWS - 1) % DM_POWER_VIEWS;
        return DM_ACT_NONE;
    case DM_EV_CLICK: /* the view's action */
        if (ui->power_view == DM_POWER_VIEW_GRAPH) {
            ui->chart_tb = (ui->chart_tb + 1) % DM_CHART_TIMEBASES;
            return DM_ACT_NONE;
        }
        return DM_ACT_POWER_RESET; /* a new statistics session */
    case DM_EV_LONG:
        ui->page = DM_PAGE_MENU;
        return DM_ACT_POWER_RESET;
    }
    return DM_ACT_NONE;
}

static dm_ui_act_t handle_board(dm_ui_t *ui, dm_ev_t ev)
{
    switch (ev) {
    case DM_EV_CW:
        ui->board_view = (ui->board_view + 1) % DM_BOARD_VIEWS;
        return ui->board_view == DM_BOARD_VIEW_PINS ? DM_ACT_PINS_READ : DM_ACT_NONE;
    case DM_EV_CCW:
        ui->board_view = (ui->board_view + DM_BOARD_VIEWS - 1) % DM_BOARD_VIEWS;
        return ui->board_view == DM_BOARD_VIEW_PINS ? DM_ACT_PINS_READ : DM_ACT_NONE;
    case DM_EV_CLICK:
        return ui->board_view == DM_BOARD_VIEW_PINS ? DM_ACT_PINS_READ : DM_ACT_TARGET_PROBE;
    case DM_EV_LONG:
        ui->page = DM_PAGE_MENU;
        return DM_ACT_NONE;
    }
    return DM_ACT_NONE;
}

static int saver_choice(const dm_ui_t *ui)
{
    for (int i = 0; i < DM_SAVER_CHOICES; i++) {
        if (dm_saver_choices[i] == ui->saver_min) {
            return i;
        }
    }
    return 0;
}

/* Settings: the wheel browses the rows; a click enters the row's value, where the wheel changes it
 * (CW = more minutes / on, clamped); a click or a long press leaves the value. */
static dm_ui_act_t handle_settings(dm_ui_t *ui, dm_ev_t ev)
{
    if (!ui->set_edit) {
        switch (ev) {
        case DM_EV_CW:
            ui->set_row = (ui->set_row + 1) % DM_SET_ROWS;
            break;
        case DM_EV_CCW:
            ui->set_row = (ui->set_row + DM_SET_ROWS - 1) % DM_SET_ROWS;
            break;
        case DM_EV_CLICK:
            ui->set_edit = true;
            break;
        case DM_EV_LONG:
            ui->page = DM_PAGE_MENU;
            break;
        }
        return DM_ACT_NONE;
    }
    if (ev == DM_EV_CLICK || ev == DM_EV_LONG) {
        ui->set_edit = false;
        return DM_ACT_NONE;
    }
    int dir = ev == DM_EV_CW ? 1 : -1;
    if (ui->set_row == DM_SET_SAVER) {
        int i = saver_choice(ui) + dir;
        if (i < 0 || i >= DM_SAVER_CHOICES) {
            return DM_ACT_NONE;
        }
        ui->saver_min = dm_saver_choices[i];
        return DM_ACT_PREFS_CHANGED;
    }
    bool on = dir > 0;
    if (on == ui->back_leds) {
        return DM_ACT_NONE;
    }
    ui->back_leds = on;
    return DM_ACT_PREFS_CHANGED;
}

dm_ui_act_t dm_ui_handle(dm_ui_t *ui, dm_ev_t ev)
{
    switch (ui->page) {
    case DM_PAGE_MENU:
        return handle_menu(ui, ev);
    case DM_PAGE_PORT:
        return handle_port(ui, ev);
    case DM_PAGE_BAUD:
        return handle_baud(ui, ev);
    case DM_PAGE_POWER:
        return handle_power(ui, ev);
    case DM_PAGE_BOARD:
        return handle_board(ui, ev);
    case DM_PAGE_SETTINGS:
        return handle_settings(ui, ev);
    }
    return DM_ACT_NONE;
}
