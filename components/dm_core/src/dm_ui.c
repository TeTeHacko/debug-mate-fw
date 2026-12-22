#include "dm_ui.h"

#include "dm_i2cemu.h"
#include "dm_leds.h"
#include "dm_power.h"
#include "dm_saver.h"

#include <stdio.h>

/*
 * One grammar on every page (dm_ui.h): the wheel browses at the current level and never leaves
 * it, a click acts or goes one level deeper, a long press goes one level up.
 */

int dm_ui_clamp_corner(int radius)
{
    return radius < 0 ? 0 : radius > DM_CORNER_MAX ? DM_CORNER_MAX : radius;
}

void dm_ui_clamp_pattern(int *radius, int *inset)
{
    *inset = dm_ui_clamp_corner(*inset);
    if (*inset == DM_CORNER_MAX) {
        --*inset;
    }
    *radius = dm_ui_clamp_corner(*radius);
    int max_radius = DM_CORNER_MAX - *inset;
    if (*radius > max_radius) {
        *radius = max_radius;
    }
}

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
        .corner_r = 64, /* the enclosure's cut-out (DISP_CORNER_R) */
        .wheel_invert = false, /* the existing physical direction */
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
            ui->page = DM_PAGE_POWER; /* keeps the last view (persisted) */
            ui->power_hold = false;
            /* the statistics window = time spent on the Power page; a stopped one is kept */
            if (dm_ui_power_entry_resets(ui)) {
                return DM_ACT_POWER_RESET;
            }
        }
        break;
    case DM_EV_LONG: /* the Settings from the top (their long press returns here) */
        ui->page = DM_PAGE_PORT;
        ui->port_live = false;
        ui->port_sel = 0;
        ui->set_edit = false;
        ui->settings_from_menu = true;
        break;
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
            ui->settings_from_menu = false;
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
        ui->settings_from_menu = false;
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

bool dm_port_keeps_device(bool was_grove, dm_port_mode_t was_mode, dm_i2c_role_t was_role, bool grove,
                          dm_port_mode_t mode, dm_i2c_role_t role)
{
    return was_grove == grove && was_mode == DM_PORT_I2C && was_role == DM_I2C_DEVICE && mode == DM_PORT_I2C &&
           role == DM_I2C_DEVICE;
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
    /* What is chosen first comes first: the port, its mode, the pull-ups, the mode's properties, the view, then the
     * view's own properties (the UART log's timestamps, the display view's fit). */
    int n = 0;
    rows[n++] = DM_ROW_PORT;
    rows[n++] = DM_ROW_MODE;
    if (!ui->grove && ui->port_mode != DM_PORT_UART) {
        rows[n++] = DM_ROW_PULLUPS; /* Grove has 10 kOhm on the board, the UART's lines idle high */
    }
    if (ui->port_mode == DM_PORT_UART) {
        rows[n++] = DM_ROW_BAUD;
    } else if (ui->port_mode == DM_PORT_IO && ui->grove) {
        rows[n++] = DM_ROW_IO_TYPE; /* the XIAO port has the passive levels only */
    } else if (ui->port_mode == DM_PORT_I2C) {
        rows[n++] = DM_ROW_I2C_ROLE;
        if (ui->i2c_role == DM_I2C_DEVICE) {
            rows[n++] = DM_ROW_I2C_EMU;
        }
    }
    rows[n++] = DM_ROW_VIEW;
    if (ui->port_mode == DM_PORT_UART && ui->port_view == DM_VIEW_MAIN) {
        rows[n++] = DM_ROW_TIME; /* timestamps belong to the UART log, not to the logic or display view */
    } else if (ui->port_mode == DM_PORT_UART && ui->port_view == DM_VIEW_DISPLAY) {
        rows[n++] = DM_ROW_DISP_FIT;
    }
    return n;
}

int dm_ui_set_rows(const dm_ui_t *ui, dm_port_row_t rows[DM_SET_ROWS_MAX])
{
    int n = dm_ui_port_rows(ui, rows);
    rows[n++] = DM_ROW_BACKLIGHT;
    rows[n++] = DM_ROW_SAVER;
    rows[n++] = DM_ROW_BACK_LEDS;
    rows[n++] = DM_ROW_ROTATION;
    rows[n++] = DM_ROW_CORNER;
    rows[n++] = DM_ROW_BOOT;
    rows[n++] = DM_ROW_WHEEL; /* appended: the existing rows keep their GET_VIEW indexes */
    return n;
}

int dm_ui_set_top(int sel, int n)
{
    int top = sel - DM_SET_VISIBLE / 2;
    int max = n > DM_SET_VISIBLE ? n - DM_SET_VISIBLE : 0;
    return top < 0 ? 0 : top > max ? max : top;
}

bool dm_ui_row_is_common(dm_port_row_t row)
{
    return row == DM_ROW_SAVER || row == DM_ROW_BACK_LEDS || row == DM_ROW_ROTATION || row == DM_ROW_BACKLIGHT ||
           row == DM_ROW_CORNER || row == DM_ROW_BOOT || row == DM_ROW_WHEEL;
}

/* The row's values are 0..count-1; some may not be allowed now (the wheel skips them). */
int dm_ui_row_count(dm_port_row_t row)
{
    switch (row) {
    case DM_ROW_PORT:
        return 2; /* XIAO, Grove */
    case DM_ROW_MODE:
        return DM_PORT_MODES;
    case DM_ROW_BAUD:
        return DM_BAUD_COUNT;
    case DM_ROW_TIME:
    case DM_ROW_DISP_FIT:
    case DM_ROW_BACK_LEDS:
    case DM_ROW_ROTATION:
    case DM_ROW_PULLUPS:
    case DM_ROW_WHEEL:
        return 2; /* Normal / Inverted */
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
        return ui->grove;
    case DM_ROW_PULLUPS:
        return ui->pullups;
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
    case DM_ROW_WHEEL:
        return ui->wheel_invert;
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
    ui->power_hold = false;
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

void dm_ui_view_state(const dm_ui_t *ui, dm_view_state_t *v)
{
    *v = (dm_view_state_t){0};
    v->uart_ts = ui->uart_ts ? 1 : 0;
    v->disp_inside = ui->disp_inside ? 1 : 0;
    v->power_view = (uint8_t)ui->power_view;
    switch (ui->page) {
    case DM_PAGE_MENU:
        v->page = DM_VIEW_PAGE_MENU;
        v->subview = (uint8_t)ui->menu_sel;
        break;
    case DM_PAGE_PORT:
        v->page = DM_VIEW_PAGE_PORT;
        if (ui->port_live) {
            v->flags |= DM_VIEW_FLAG_PORT_LIVE;
            v->subview = (uint8_t)ui->port_view;
            v->param = ui->port_view == DM_VIEW_LOGIC ? (uint8_t)ui->la_zoom : 0;
        } else {
            dm_port_row_t rows[DM_SET_ROWS_MAX];
            int n = dm_ui_set_rows(ui, rows);
            int sel = ui->port_sel >= 0 && ui->port_sel < n ? ui->port_sel : 0;
            v->subview = (uint8_t)sel;
            if (ui->set_edit) {
                v->flags |= DM_VIEW_FLAG_SETTINGS_EDITING;
            }
        }
        break;
    case DM_PAGE_POWER:
        v->page = DM_VIEW_PAGE_POWER;
        v->subview = (uint8_t)ui->power_view;
        v->param = (uint8_t)ui->chart_tb;
        if (ui->power_hold) {
            v->flags |= DM_VIEW_FLAG_POWER_HOLD;
        }
        if (ui->stats_stopped) {
            v->flags |= DM_VIEW_FLAG_STATS_STOPPED;
        }
        break;
    case DM_PAGE_BOARD:
        v->page = DM_VIEW_PAGE_BOARD;
        v->subview = (uint8_t)ui->board_view;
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
    case DM_ROW_WHEEL:
        ui->wheel_invert = v != 0;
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
        bool was = ui->grove;
        ui->grove = v == 1;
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
        if (!dm_ui_view_allowed(ui, ui->port_view)) {
            ui->port_view = DM_VIEW_MAIN;
        }
        return DM_ACT_PORT_CHANGED;
    }
    case DM_ROW_PULLUPS: /* a bus whose own pull-ups are too weak or missing */
        ui->pullups = v != 0;
        return DM_ACT_PORT_CHANGED;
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
        return DM_ACT_VIEW_OPTS_CHANGED;
    case DM_ROW_TIME:
        ui->uart_ts = v != 0;
        return DM_ACT_VIEW_OPTS_CHANGED;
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
 * long press cancels it. A long press on the rows: back to where they were opened from (the live view, or the menu). */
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
            if (ui->port_sel < n - 1) { /* a finite list: nothing past the last row */
                ui->port_sel++;
            }
            break;
        case DM_EV_CCW:
            if (ui->port_sel > 0) { /* … nor before the first */
                ui->port_sel--;
            }
            break;
        case DM_EV_CLICK:
            ui->set_edit = true;
            ui->set_val = dm_ui_row_cur(ui, row);
            break;
        case DM_EV_LONG: /* up: back to where the Settings were opened from: the live view (a click), or the
                          * menu (a long press there); from the display view's settings also to the menu (the
                          * display view's long press leads here, its click belongs to the board) */
            ui->port_live = true;
            ui->port_sel = -1;
            if (ui->settings_from_menu || (ui->port_view == DM_VIEW_DISPLAY && ui->port_mode == DM_PORT_UART)) {
                ui->settings_from_menu = false;
                ui->page = DM_PAGE_MENU;
            }
            break;
        }
        return DM_ACT_NONE;
    }
    if (ev == DM_EV_CLICK || ev == DM_EV_LONG) {
        ui->set_edit = false;
        if (ev == DM_EV_CLICK && !dm_ui_row_is_common(row)) {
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
    return dm_ui_row_is_common(row) ? apply_common(ui, row, v) : DM_ACT_NONE;
}

static dm_ui_act_t handle_power(dm_ui_t *ui, dm_ev_t ev)
{
    switch (ev) {
    case DM_EV_CW:
    case DM_EV_CCW:
        ui->power_view = (ui->power_view + (ev == DM_EV_CW ? 1 : DM_POWER_VIEWS - 1)) % DM_POWER_VIEWS;
        ui->power_hold = false; /* a hold belongs to the view it froze */
        return DM_ACT_NONE;
    case DM_EV_CLICK: /* the view's action */
        if (ui->power_view == DM_POWER_VIEW_GRAPH) {
            ui->chart_tb = (ui->chart_tb + 1) % DM_CHART_TIMEBASES;
            return DM_ACT_NONE;
        }
        if (ui->power_view == DM_POWER_VIEW_STATS) { /* the measured window: running -> stopped -> a new one */
            ui->stats_stopped = !ui->stats_stopped;
            return ui->stats_stopped ? DM_ACT_POWER_STOP : DM_ACT_POWER_RESET;
        }
        ui->power_hold = !ui->power_hold;
        return DM_ACT_POWER_HOLD;
    case DM_EV_LONG:
        ui->page = DM_PAGE_MENU;
        ui->power_hold = false;
        return ui->stats_stopped ? DM_ACT_NONE : DM_ACT_POWER_RESET; /* a stopped window stays for the next visit */
    }
    return DM_ACT_NONE;
}

bool dm_ui_power_entry_resets(const dm_ui_t *ui)
{
    return !ui->stats_stopped;
}

dm_rect_t dm_ui_pins_cell(int slot, int line)
{
    bool top = slot >= 7;
    int col = top ? slot - 7 : slot;
    int row = top ? DM_PINS_CELL_LINES - 1 - line : line;
    int y = top ? DM_PINS_EDGE_TOP - DM_PINS_CELL_LINES * DM_PINS_LINE + row * DM_PINS_LINE - 2
                : DM_PINS_EDGE_BOT + 2 + row * DM_PINS_LINE;
    return (dm_rect_t){DM_PINS_X0 + col * DM_PINS_W, y, DM_PINS_W, DM_PINS_LINE};
}

dm_rect_t dm_ui_pins_supply(void)
{
    dm_rect_t first = dm_ui_pins_cell(7, 2); /* the top row's outermost line, its left column */
    dm_rect_t last = dm_ui_pins_cell(9, 1);  /* the line above the names, its right column */
    return (dm_rect_t){first.x, first.y, last.x + last.w - first.x, last.y + last.h - first.y};
}

void dm_ui_pins_supply_text(bool ina_ok, double voltage_v, double current_a, char num[2][24], char unit[2][12])
{
    const double v[2] = {voltage_v, current_a};
    const char *const base[2] = {"V", "A"};
    for (int i = 0; i < 2; i++) {
        if (!ina_ok) {
            snprintf(num[i], 24, "-");
            unit[i][0] = '\0';
            continue;
        }
        char pre[4], sym[8];
        dm_fmt_si_parts(num[i], 24, pre, sizeof pre, sym, sizeof sym, v[i], base[i]);
        snprintf(unit[i], 12, "%s%s", pre, sym);
    }
}

dm_rect_t dm_ui_pins_arranged(dm_rect_t r, bool rotated)
{
    if (!rotated) {
        return r;
    }
    /* the drawing's box: the USB connector on the left to the last column, the top row's first line to the
     * bottom row's last */
    const int x0 = DM_PINS_X0 - 14, x1 = DM_PINS_X0 + 7 * DM_PINS_W;
    const int y0 = DM_PINS_EDGE_TOP - DM_PINS_CELL_LINES * DM_PINS_LINE - 2;
    const int y1 = DM_PINS_EDGE_BOT + 2 + DM_PINS_CELL_LINES * DM_PINS_LINE;
    return (dm_rect_t){x0 + x1 - r.x - r.w, y0 + y1 - r.y - r.h, r.w, r.h};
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
