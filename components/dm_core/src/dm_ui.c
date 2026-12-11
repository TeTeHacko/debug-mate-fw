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
        .saver_min = DM_SAVER_DEFAULT_MIN,
        .back_leds = true,
        .backlight = 100,
        .corner_r = 80, /* the enclosure's cut-out (DISP_CORNER_R) */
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
            ui->set_edit = false;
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
        ui->set_edit = false;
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

const char *dm_ui_view_value_name(const dm_ui_t *ui, dm_port_view_t v)
{
    if (v == DM_VIEW_LOGIC) {
        return "logic";
    }
    if (v == DM_VIEW_DISPLAY) {
        return "display";
    }
    if (v == DM_VIEW_LOG) {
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

const char *dm_ui_view_name(const dm_ui_t *ui)
{
    return dm_ui_view_value_name(ui, ui->port_view);
}

int dm_ui_port_rows(const dm_ui_t *ui, dm_port_row_t rows[DM_PORT_ROWS_MAX])
{
    int n = 0;
    rows[n++] = DM_ROW_PORT;
    rows[n++] = DM_ROW_MODE;
    if (ui->port_mode == DM_PORT_UART) {
        rows[n++] = DM_ROW_BAUD;
        /* the display view has no log to timestamp: its row is the fit */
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

int dm_ui_set_rows(const dm_ui_t *ui, dm_port_row_t rows[DM_SET_ROWS_MAX])
{
    rows[0] = DM_ROW_BACKLIGHT;
    rows[1] = DM_ROW_SAVER;
    rows[2] = DM_ROW_BACK_LEDS;
    rows[3] = DM_ROW_ROTATION;
    rows[4] = DM_ROW_CORNER;
    rows[5] = DM_ROW_BOOT;
    return DM_SET_COMMON + dm_ui_port_rows(ui, rows + DM_SET_COMMON);
}

int dm_ui_set_top(int sel, int n)
{
    int top = sel - DM_SET_VISIBLE / 2;
    int max = n > DM_SET_VISIBLE ? n - DM_SET_VISIBLE : 0;
    return top < 0 ? 0 : top > max ? max : top;
}

static bool row_is_common(dm_port_row_t row)
{
    return row == DM_ROW_SAVER || row == DM_ROW_BACK_LEDS || row == DM_ROW_ROTATION || row == DM_ROW_BACKLIGHT ||
           row == DM_ROW_CORNER || row == DM_ROW_BOOT;
}

/* The row's values are 0..count-1; some may not be allowed now (the wheel skips them). */
int dm_ui_row_count(dm_port_row_t row)
{
    switch (row) {
    case DM_ROW_PORT:
        return 3; /* XIAO, XIAO+PU, Grove */
    case DM_ROW_MODE:
        return DM_PORT_MODES;
    case DM_ROW_BAUD:
        return DM_BAUD_COUNT;
    case DM_ROW_TIME:
    case DM_ROW_DISP_FIT:
    case DM_ROW_BACK_LEDS:
    case DM_ROW_ROTATION:
        return 2;
    case DM_ROW_IO_TYPE:
        return DM_IO_TYPES;
    case DM_ROW_I2C_ROLE:
        return DM_I2C_ROLES;
    case DM_ROW_I2C_EMU:
        return DM_EMU_KINDS;
    case DM_ROW_VIEW:
        return DM_PORT_VIEWS;
    case DM_ROW_SAVER:
        return DM_SAVER_CHOICES;
    case DM_ROW_BACKLIGHT:
        return 100 / DM_BACKLIGHT_STEP; /* 5, 10 .. 100 % */
    case DM_ROW_CORNER:
        return (DM_CORNER_MAX - DM_CORNER_MIN) / DM_CORNER_STEP + 1;
    case DM_ROW_BOOT:
        return DM_BOOT_CHOICES;
    }
    return 1;
}

static bool row_allowed(const dm_ui_t *ui, dm_port_row_t row, int v)
{
    switch (row) {
    case DM_ROW_PORT: /* XIAO+PU: a bus whose own pull-ups are too weak or missing; not for the UART */
        return v != 1 || ui->port_mode != DM_PORT_UART;
    case DM_ROW_I2C_ROLE:
        return dm_port_allowed(ui->grove, ui->port_mode, ui->io_type, (dm_i2c_role_t)v);
    case DM_ROW_VIEW:
        return dm_ui_view_allowed(ui, (dm_port_view_t)v);
    default:
        return true;
    }
}

int dm_ui_row_cur(const dm_ui_t *ui, dm_port_row_t row)
{
    switch (row) {
    case DM_ROW_PORT:
        return ui->grove ? 2 : ui->pullups ? 1 : 0;
    case DM_ROW_MODE:
        return ui->port_mode;
    case DM_ROW_BAUD:
        return ui->baud_idx;
    case DM_ROW_TIME:
        return ui->uart_ts;
    case DM_ROW_DISP_FIT:
        return ui->disp_inside;
    case DM_ROW_IO_TYPE:
        return ui->io_type;
    case DM_ROW_I2C_ROLE:
        return ui->i2c_role;
    case DM_ROW_I2C_EMU:
        return ui->i2c_emu;
    case DM_ROW_VIEW:
        return ui->port_view;
    case DM_ROW_SAVER:
        for (int i = 0; i < DM_SAVER_CHOICES; i++) {
            if (dm_saver_choices[i] == ui->saver_min) {
                return i;
            }
        }
        return 0;
    case DM_ROW_BACK_LEDS:
        return ui->back_leds;
    case DM_ROW_ROTATION:
        return ui->rotation;
    case DM_ROW_BACKLIGHT: { /* a value set remotely that is not a multiple of 5 shows as the nearest step */
        int i = (ui->backlight + DM_BACKLIGHT_STEP / 2) / DM_BACKLIGHT_STEP - 1;
        return i < 0 ? 0 : i > 100 / DM_BACKLIGHT_STEP - 1 ? 100 / DM_BACKLIGHT_STEP - 1 : i;
    }
    case DM_ROW_CORNER: {
        int i = (ui->corner_r - DM_CORNER_MIN + DM_CORNER_STEP / 2) / DM_CORNER_STEP;
        int max = (DM_CORNER_MAX - DM_CORNER_MIN) / DM_CORNER_STEP;
        return i < 0 ? 0 : i > max ? max : i;
    }
    case DM_ROW_BOOT:
        return ui->boot_screen;
    }
    return 0;
}

bool dm_ui_editing_corner(const dm_ui_t *ui)
{
    dm_port_row_t rows[DM_SET_ROWS_MAX];
    int n = dm_ui_set_rows(ui, rows);
    return ui->page == DM_PAGE_PORT && !ui->port_live && ui->set_edit && ui->port_sel >= 0 && ui->port_sel < n &&
           rows[ui->port_sel] == DM_ROW_CORNER;
}

uint8_t dm_ui_last_page(const dm_ui_t *ui)
{
    switch (ui->page) {
    case DM_PAGE_POWER:
        return DM_LAST_POWER;
    case DM_PAGE_BOARD:
        return DM_LAST_BOARD;
    case DM_PAGE_PORT:
        return DM_LAST_PORT;
    default:
        return DM_LAST_MENU;
    }
}

void dm_ui_boot(dm_ui_t *ui, uint8_t boot_screen, uint8_t last_page)
{
    uint8_t p = boot_screen == DM_BOOT_LAST ? last_page : boot_screen == DM_BOOT_POWER ? DM_LAST_POWER :
                boot_screen == DM_BOOT_PORT ? DM_LAST_PORT : DM_LAST_MENU;
    ui->port_live = true; /* the port's live view, never the Settings list */
    ui->port_sel = -1;
    ui->set_edit = false;
    switch (p) {
    case DM_LAST_POWER:
        ui->page = DM_PAGE_POWER;
        break;
    case DM_LAST_PORT:
        ui->page = DM_PAGE_PORT;
        break;
    case DM_LAST_BOARD:
        ui->page = DM_PAGE_BOARD;
        break;
    default:
        ui->page = DM_PAGE_MENU;
        break;
    }
}

bool dm_ui_editing_baud(const dm_ui_t *ui)
{
    dm_port_row_t rows[DM_SET_ROWS_MAX];
    int n = dm_ui_set_rows(ui, rows);
    return ui->page == DM_PAGE_PORT && !ui->port_live && ui->set_edit && ui->port_sel >= 0 && ui->port_sel < n &&
           rows[ui->port_sel] == DM_ROW_BAUD;
}

/* The common rows apply while the wheel turns. */
static dm_ui_act_t apply_common(dm_ui_t *ui, dm_port_row_t row, int v)
{
    switch (row) {
    case DM_ROW_SAVER:
        ui->saver_min = dm_saver_choices[v];
        break;
    case DM_ROW_BACK_LEDS:
        ui->back_leds = v != 0;
        break;
    case DM_ROW_BACKLIGHT:
        ui->backlight = (uint8_t)((v + 1) * DM_BACKLIGHT_STEP);
        break;
    case DM_ROW_CORNER:
        ui->corner_r = (uint8_t)(DM_CORNER_MIN + v * DM_CORNER_STEP);
        break;
    case DM_ROW_BOOT:
        ui->boot_screen = (uint8_t)v;
        break;
    default:
        ui->rotation = (uint8_t)v;
        break;
    }
    return DM_ACT_PREFS_CHANGED;
}

/* The port rows apply on the click: a passing value must never drive the XIAO's D6 / D7. */
static dm_ui_act_t apply_port(dm_ui_t *ui, dm_port_row_t row, int v)
{
    if (v == dm_ui_row_cur(ui, row)) {
        return DM_ACT_NONE;
    }
    switch (row) {
    case DM_ROW_PORT: {
        /* XIAO → XIAO+PU (I2C / IO: a bus whose own pull-ups are too weak or missing) → Grove (its
         * module side has 10 kΩ to 5 V already) */
        bool was = ui->grove;
        ui->grove = v == 2;
        ui->pullups = v == 1;
        if (was != ui->grove) {
            dm_port_enter(was, ui->port_mode, ui->grove, ui->port_mode, &ui->i2c_role);
            dm_port_normalize(ui->grove, &ui->port_mode, &ui->io_type, &ui->i2c_role);
        }
        if (!dm_ui_view_allowed(ui, ui->port_view)) {
            ui->port_view = DM_VIEW_MAIN;
        }
        return DM_ACT_PORT_CHANGED;
    }
    case DM_ROW_MODE: {
        /* every mode exists on both ports (in its allowed form) */
        dm_port_mode_t was = ui->port_mode;
        ui->port_mode = (dm_port_mode_t)v;
        dm_port_enter(ui->grove, was, ui->grove, ui->port_mode, &ui->i2c_role);
        dm_port_normalize(ui->grove, &ui->port_mode, &ui->io_type, &ui->i2c_role);
        if (ui->port_mode == DM_PORT_UART) {
            ui->pullups = false; /* the UART's TX drives, its RX has the driver's own pull-up */
        }
        if (!dm_ui_view_allowed(ui, ui->port_view)) {
            ui->port_view = DM_VIEW_MAIN;
        }
        return DM_ACT_PORT_CHANGED;
    }
    case DM_ROW_VIEW:
        ui->port_view = (dm_port_view_t)v;
        return DM_ACT_NONE;
    case DM_ROW_I2C_EMU:
        ui->i2c_emu = v;
        return DM_ACT_EMU_KIND;
    case DM_ROW_I2C_ROLE:
        ui->i2c_role = (dm_i2c_role_t)v;
        if (!dm_ui_view_allowed(ui, ui->port_view)) {
            ui->port_view = DM_VIEW_MAIN;
        }
        return DM_ACT_PORT_CHANGED;
    case DM_ROW_BAUD:
        ui->baud_idx = v;
        return DM_ACT_BAUD_CHANGED;
    case DM_ROW_DISP_FIT:
        ui->disp_inside = v != 0;
        return DM_ACT_NONE;
    case DM_ROW_TIME:
        ui->uart_ts = v != 0;
        return DM_ACT_NONE;
    case DM_ROW_IO_TYPE:
        ui->io_type = (dm_io_type_t)v;
        ui->io_out = true; /* an output starts released (high, as the pull-up keeps it) */
        return DM_ACT_PORT_CHANGED;
    default:
        return DM_ACT_NONE;
    }
}

/* Settings (the port page's second level): the wheel moves over the rows, a click enters the row's
 * value, where the wheel changes it (CW = next / more / on, clamped); a click confirms and leaves it, a
 * long press leaves it too. The common rows have applied at once; a port row applies on the click and a
 * long press cancels it. A long press on the rows: back to the live view. */
static dm_ui_act_t handle_port(dm_ui_t *ui, dm_ev_t ev)
{
    if (ui->port_live) {
        return handle_monitor(ui, ev);
    }
    dm_port_row_t rows[DM_SET_ROWS_MAX];
    int n = dm_ui_set_rows(ui, rows);
    if (ui->port_sel < 0 || ui->port_sel >= n) {
        ui->port_sel = 0;
    }
    dm_port_row_t row = rows[ui->port_sel];
    if (!ui->set_edit) {
        switch (ev) {
        case DM_EV_CW:
            ui->port_sel = (ui->port_sel + 1) % n;
            break;
        case DM_EV_CCW:
            ui->port_sel = (ui->port_sel + n - 1) % n;
            break;
        case DM_EV_CLICK:
            ui->set_edit = true;
            ui->set_val = dm_ui_row_cur(ui, row);
            break;
        case DM_EV_LONG: /* up: back to the live view; from the display view's settings to the menu (the
                          * display view's long press leads here, its click belongs to the board) */
            ui->port_live = true;
            ui->port_sel = -1;
            if (ui->port_view == DM_VIEW_DISPLAY && ui->port_mode == DM_PORT_UART) {
                ui->page = DM_PAGE_MENU;
            }
            break;
        }
        return DM_ACT_NONE;
    }
    if (ev == DM_EV_CLICK || ev == DM_EV_LONG) {
        ui->set_edit = false;
        if (ev == DM_EV_CLICK && !row_is_common(row)) {
            return apply_port(ui, row, ui->set_val);
        }
        return DM_ACT_NONE;
    }
    int dir = ev == DM_EV_CW ? 1 : -1;
    int v = ui->set_val;
    do {
        v += dir;
    } while (v >= 0 && v < dm_ui_row_count(row) && !row_allowed(ui, row, v));
    if (v < 0 || v >= dm_ui_row_count(row)) {
        return DM_ACT_NONE; /* clamped */
    }
    ui->set_val = v;
    return row_is_common(row) ? apply_common(ui, row, v) : DM_ACT_NONE;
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

dm_ui_act_t dm_ui_handle(dm_ui_t *ui, dm_ev_t ev)
{
    switch (ui->page) {
    case DM_PAGE_MENU:
        return handle_menu(ui, ev);
    case DM_PAGE_PORT:
        return handle_port(ui, ev);
    case DM_PAGE_POWER:
        return handle_power(ui, ev);
    case DM_PAGE_BOARD:
        return handle_board(ui, ev);
    }
    return DM_ACT_NONE;
}
