/*
 * dm_ui — UI navigation state machine (no LVGL). One grammar on every page:
 *
 *   wheel       browses at the current level (pages, views, history, rows, values) — never leaves it;
 *               a right turn (CW) is always next / down / higher
 *   click       acts on what is shown or goes one level deeper (enter, edit, confirm, probe)
 *   long press  goes one level up (back / cancel)
 *
 *   MENU   wheel: Port → Power → Board → Settings (wraps), click: enter; long press: corner calibration (ui.c)
 *   PORT   the bridge pins (XIAO D6/D7 or Grove) in a mode: UART, I2C (Grove only) or IO.
 *          live view: UART monitor (wheel scrolls the history, CCW = older) / I2C devices / IO
 *          values (IO output: the wheel sets pin 1, CW = high, CCW = low); click: settings,
 *          long: MENU.
 *          settings: rows from dm_ui_port_rows() (port, mode, baud + timestamps or IO type); wheel
 *          moves over them, click changes the row (baud opens BAUD), long: back to the live view
 *   BAUD   wheel moves the cursor (CW = right turn = the higher rate), click: apply, long: cancel
 *   POWER  wheel: view 0..3, click: the view's action (graph: time base, others: reset the
 *          statistics), long: MENU; entering and leaving reset the statistics
 *   SETTINGS  wheel moves over the rows (screen saver, back LEDs), click enters the row's value, the wheel
 *          changes it (applied at once, CW = more / on), click or long press leaves the value; long press
 *          on the rows: MENU
 *   BOARD  wheel: summary ↔ pins (nRF52840 over SWD); click: probe again / read the pins again;
 *          long: MENU
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_POWER_VIEWS 4
#define DM_POWER_VIEW_GRAPH 3
#define DM_CHART_TIMEBASES 4 /* graph time bases, see ui.c */
#define DM_BOARD_VIEWS 2
#define DM_BOARD_VIEW_PINS 1
#define DM_SET_ROWS 2 /* the Settings page: screen saver, back LEDs */
typedef enum { DM_SET_SAVER, DM_SET_BACK_LEDS } dm_set_row_t;

typedef enum { DM_PAGE_MENU, DM_PAGE_PORT, DM_PAGE_BAUD, DM_PAGE_POWER, DM_PAGE_BOARD, DM_PAGE_SETTINGS } dm_page_t;
typedef enum { DM_EV_CW, DM_EV_CCW, DM_EV_CLICK, DM_EV_LONG } dm_ev_t;
typedef enum { DM_MENU_PORT = 0, DM_MENU_POWER = 1, DM_MENU_BOARD = 2, DM_MENU_SETTINGS = 3, DM_MENU_ITEMS } dm_menu_item_t;

/* What the bridge pins do. On the XIAO port (a foreign board's D6/D7) UART, passive IO levels and
 * I2C sniffing — plus, as explicit choices, the I2C master (the board in the socket as an I2C
 * slave, or a 3.3 V sensor on the header with the socket empty) and an emulated I2C device: both
 * drive D6 / D7, so entering I2C on the XIAO port always starts as the sniffer (dm_port_enter). */
typedef enum { DM_PORT_UART, DM_PORT_I2C, DM_PORT_IO, DM_PORT_MODES } dm_port_mode_t;
typedef enum {
    DM_I2C_MASTER, /* the tester (scan, identify, measure, raw transactions); XIAO: explicit */
    DM_I2C_SNIFF,  /* passive: every transaction on the bus as a log line */
    DM_I2C_DEVICE, /* an emulated sensor answering a master (+ the sniffer log) */
    DM_I2C_ROLES
} dm_i2c_role_t;
typedef enum {
    DM_IO_LEVELS,     /* both pins read: level, edges, frequency (passive) */
    DM_IO_DHT,        /* DHT11 / DHT22 on pin 1 */
    DM_IO_ULTRASONIC, /* Grove ultrasonic ranger on pin 1 */
    DM_IO_OUTPUT,     /* pin 1 driven (LED, buzzer, relay modules) */
    DM_IO_TYPES
} dm_io_type_t;
typedef enum {
    DM_ROW_PORT,
    DM_ROW_MODE,
    DM_ROW_BAUD,
    DM_ROW_TIME,
    DM_ROW_IO_TYPE,
    DM_ROW_I2C_ROLE,
    DM_ROW_I2C_EMU, /* the emulated device (dm_i2cemu) */
    DM_ROW_VIEW,    /* what the live view shows (dm_port_view_t) */
    DM_ROW_DISP_FIT, /* display view: fill the screen / fit inside the rounded corners (replaces TIME) */
} dm_port_row_t;
#define DM_PORT_ROWS_MAX 5

/* What the port's live view shows: the mode's own view (UART log, I2C devices with their values,
 * IO values), the raw I2C transactions (sniff / device), or the logic analyzer of the two pins. */
/* DM_VIEW_DISPLAY (UART only): the board's own picture in the Mate display protocol (docs/DISPLAY.md);
 * the wheel holds KP Left / KP Right down while it turns (dm_disp_wheel), a click is the board's key (Enter +
 * Ctrl: select / fire in Doom); the game is the innermost level: a long press goes out to the settings,
 * the next one to the menu */
typedef enum { DM_VIEW_MAIN, DM_VIEW_LOG, DM_VIEW_LOGIC, DM_VIEW_DISPLAY, DM_PORT_VIEWS } dm_port_view_t;
#define DM_LA_ZOOMS 4 /* the logic view's time bases (ui.c) */
extern const char *const dm_port_view_name[DM_PORT_VIEWS]; /* "main", "log", "logic", "display" — see dm_ui_view_name */

extern const char *const dm_port_mode_name[DM_PORT_MODES]; /* "UART", "I2C", "IO" */
extern const char *const dm_io_type_name[DM_IO_TYPES];     /* "levels", "DHT", "ultrasonic", "output" */
extern const char *const dm_i2c_role_name[DM_I2C_ROLES];   /* "master", "sniff", "device" */

/* Whether a mode / IO type / I2C role may run on the port (grove = Grove, else XIAO). */
bool dm_port_allowed(bool grove, dm_port_mode_t mode, dm_io_type_t io, dm_i2c_role_t role);
/* Falls back to what the port allows (XIAO: an active IO type → levels). Returns true if anything
 * changed. */
bool dm_port_normalize(bool grove, dm_port_mode_t *mode, dm_io_type_t *io, dm_i2c_role_t *role);

/* Arriving in I2C on the XIAO port (from another port or mode) starts passive: a master / device
 * role becomes sniff — they drive the target's pins only when chosen in I2C mode. Returns true if
 * the role changed. */
bool dm_port_enter(bool was_grove, dm_port_mode_t was_mode, bool grove, dm_port_mode_t mode, dm_i2c_role_t *role);

/* Actions for the surroundings (HW) that the state machine does not perform itself. */
typedef enum {
    DM_ACT_NONE = 0,
    DM_ACT_BAUD_CHANGED,   /* new value in baud_idx */
    DM_ACT_PORT_CHANGED,   /* new grove / port_mode / io_type: apply them */
    DM_ACT_POWER_RESET,    /* reset the measurement statistics */
    DM_ACT_TARGET_PROBE,   /* identify the board in the XIAO socket again */
    DM_ACT_PINS_READ,      /* read its pin state again */
    DM_ACT_IO_OUT,         /* new io_out level (IO output mode) */
    DM_ACT_EMU_KIND,       /* new i2c_emu (the emulated I2C device) */
    DM_ACT_DISP_LEFT,      /* display view: a wheel detent → Left held (dm_disp_wheel) */
    DM_ACT_DISP_RIGHT,     /* … Right held */
    DM_ACT_DISP_CLICK,     /* display view: a click → the board's action key (Enter + Ctrl) */
    DM_ACT_PREFS_CHANGED,  /* Settings: new saver_min / back_leds */
} dm_ui_act_t;

typedef struct dm_ui {
    dm_page_t page;
    dm_menu_item_t menu_sel;
    int port_sel;    /* settings: index into dm_ui_port_rows(), -1 = live view */
    bool port_live;  /* the port page shows the live view, else its settings */
    dm_port_mode_t port_mode;
    dm_io_type_t io_type;
    dm_i2c_role_t i2c_role;
    int i2c_emu; /* dm_emu_kind_t of the I2C device role */
    dm_port_view_t port_view;
    bool disp_inside; /* display view: the picture fits inside the rounded corners (else fills the screen) */
    int la_zoom; /* logic view time base 0..DM_LA_ZOOMS-1 */
    bool io_out;     /* IO output mode: pin 1 released (high) or driven low */
    int uart_scroll; /* monitor: lines back from the newest (0 = follow); the renderer clamps it */
    bool uart_ts;    /* monitor: show timestamps */
    bool grove;      /* false = XIAO, true = Grove */
    bool pullups;    /* XIAO in I2C / IO: the Mate's internal pull-ups on D6 / D7 ("XIAO+PU") */
    int baud_idx;    /* active baudrate (index into dm_baud_rates) */
    int baud_cursor; /* cursor in BAUD */
    int power_view;
    int chart_tb; /* graph time base 0..DM_CHART_TIMEBASES-1 */
    int board_view; /* 0 summary, DM_BOARD_VIEW_PINS */
    int set_row;     /* Settings: the row (dm_set_row_t) */
    bool set_edit;   /* Settings: the wheel changes the row's value */
    uint8_t saver_min; /* screen saver minutes (dm_saver_choices), mirrors the persisted setting */
    bool back_leds;    /* the back LEDs on */
} dm_ui_t;

void dm_ui_init(dm_ui_t *ui);

/* The settings rows of the port page for its current mode; returns their number. */
int dm_ui_port_rows(const dm_ui_t *ui, dm_port_row_t rows[DM_PORT_ROWS_MAX]);
/* The live view's name for the current mode ("log", "devices", "values", "logic") and whether a
 * view exists in it (the raw I2C log only for sniff / device). */
const char *dm_ui_view_name(const dm_ui_t *ui);
bool dm_ui_view_allowed(const dm_ui_t *ui, dm_port_view_t v);
dm_ui_act_t dm_ui_handle(dm_ui_t *ui, dm_ev_t ev);

#ifdef __cplusplus
}
#endif
