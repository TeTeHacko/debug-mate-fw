/*
 * dm_ui — UI navigation state machine (no LVGL). One grammar on every page:
 *
 *   wheel       browses at the current level (pages, views, history, rows, values) — never leaves it;
 *               a right turn (CW) is always next / down / higher
 *   click       acts on what is shown or goes one level deeper (enter, edit, confirm, probe)
 *   long press  goes one level up (back / cancel)
 *
 *   MENU   wheel: Port → Power → Board (wraps), click: enter; long press: Settings (on row 0; their long
 *          press returns to the menu)
 *   PORT   the bridge pins (XIAO D6/D7 or Grove) in a mode: UART, I2C (Grove only) or IO.
 *          live view: UART monitor (wheel scrolls the history, CCW = older) / I2C devices / IO
 *          values (IO output: the wheel sets pin 1, CW = high, CCW = low); click: Settings,
 *          long: MENU.
 *          SETTINGS: one finite list (the wheel stops at both ends), the port first: dm_ui_port_rows() (port, mode, pull-ups (XIAO, I2C / IO),
 *          baud / IO type / I2C role ..., view, then the view's timestamps / fit), then the common rows (backlight, screen saver, back LEDs,
 *          rotation, corner radius with the calibration frame, boot screen, physical wheel direction). The wheel moves over
 *          the rows (CW = down; the list scrolls, dm_ui_set_top), a click enters the row's value, the
 *          wheel changes it (CW = next / more / on), a click confirms and leaves it, a long press leaves
 *          it too. The common rows apply while the wheel turns; the port rows (and the baud rate) apply on
 *          the click — a passing value never drives the target's pins — and a long press cancels them.
 *          A long press on the rows: back to where they were opened from: the live view (a click
 *          there), or the menu (a long press there). A remote view request returns to the live view.
 *   POWER  wheel: view 0..3 (it releases a hold), click: the view's action, long: MENU.
 *          U/I/P and low power: click = HOLD, the shown values freeze (a copy; sampling, statistics and the
 *          stream go on), a second click releases it. Statistics: click = a measured window: it runs from
 *          entering the page (RUN), a click stops it and freezes time, average, maximum, Ah and Wh (STOP), the
 *          next click starts a new one (the statistics are reset). Graph: click = time base.
 *          Entering the page starts a new window and leaving resets it - unless a stopped window is on screen,
 *          which stays until the next click (or `dmctl reset-stats`)
 *   BOARD  wheel: summary ↔ pins (nRF52840 over SWD); click: probe again / read the pins again;
 *          long: MENU
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "dm_remote.h"

#ifdef __cplusplus
extern "C" {
#endif

#define DM_POWER_VIEWS 4
#define DM_POWER_VIEW_STATS 2
#define DM_POWER_VIEW_GRAPH 3
#define DM_CHART_TIMEBASES 4 /* graph time bases, see ui.c */
#define DM_BOARD_VIEWS 2
#define DM_BOARD_VIEW_PINS 1

/* The port page has two levels: the live view and the Settings (port_live false). */
typedef enum { DM_PAGE_MENU, DM_PAGE_PORT, DM_PAGE_POWER, DM_PAGE_BOARD } dm_page_t;
typedef enum { DM_EV_CW, DM_EV_CCW, DM_EV_CLICK, DM_EV_LONG } dm_ev_t;
typedef enum { DM_MENU_PORT = 0, DM_MENU_POWER = 1, DM_MENU_BOARD = 2, DM_MENU_ITEMS } dm_menu_item_t;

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
    DM_ROW_PULLUPS,  /* XIAO port, I2C / IO: the Mate's internal pull-ups on D6 / D7, off / on */
    /* the common rows at the top of the Settings page (they apply while the wheel turns) */
    DM_ROW_SAVER,     /* screen saver minutes (dm_saver_choices) */
    DM_ROW_BACK_LEDS, /* the LEDs on the back: off / on */
    DM_ROW_ROTATION,  /* the display: 0 / 180 degrees */
    DM_ROW_BACKLIGHT, /* 5 .. 100 % in steps of 5 */
    DM_ROW_CORNER,    /* the rounded-corner mask's radius, DM_CORNER_MIN .. DM_CORNER_MAX in steps of 2 */
    DM_ROW_BOOT,      /* the page shown after a start: menu / power / port / last */
    DM_ROW_WHEEL,     /* the physical wheel detents: Normal / Inverted */
} dm_port_row_t;
#define DM_ROW_COUNT (DM_ROW_WHEEL + 1) /* row kinds; keep DM_ROW_WHEEL last (ui.c's label table is checked against it) */
#define DM_PORT_ROWS_MAX 6 /* the longest list: XIAO, I2C device: port, mode, pull-ups, role, device, view */
#define DM_SET_COMMON 7 /* the common rows after the port's own: backlight, screen saver, back LEDs, rotation, corner radius, boot screen, wheel */
#define DM_BACKLIGHT_STEP 5
#define DM_CORNER_MIN 2
#define DM_CORNER_MAX 120
#define DM_CORNER_STEP 2
/* Zero radius disables the mask or hides the pattern. Inset leaves a positive frame area. */
int dm_ui_clamp_corner(int radius);
void dm_ui_clamp_pattern(int *radius, int *inset);

/* dm_settings_t.boot_screen: what is shown after a start; last_page: the page the Mate was on */
typedef enum { DM_BOOT_MENU, DM_BOOT_POWER, DM_BOOT_PORT, DM_BOOT_LAST, DM_BOOT_CHOICES } dm_boot_t;
typedef enum { DM_LAST_MENU, DM_LAST_POWER, DM_LAST_PORT, DM_LAST_BOARD, DM_LAST_PAGES } dm_last_page_t;
#define DM_SET_ROWS_MAX (DM_SET_COMMON + DM_PORT_ROWS_MAX)
#define DM_SET_VISIBLE 3 /* rows that fit on the screen between the title and the hint line */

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

/* The emulated device chosen again where it already is (same port, I2C, device role — each `dmctl i2c
 * device …` sets the role before the kind): the running slave keeps its pins and goes on.
 * Reconfiguring them, or restarting it, cut a transfer in flight. `role` is the role after
 * dm_port_enter / dm_port_normalize. */
bool dm_port_keeps_device(bool was_grove, dm_port_mode_t was_mode, dm_i2c_role_t was_role, bool grove,
                          dm_port_mode_t mode, dm_i2c_role_t role);

/* Actions for the surroundings (HW) that the state machine does not perform itself. */
typedef enum {
    DM_ACT_NONE = 0,
    DM_ACT_BAUD_CHANGED,   /* new value in baud_idx */
    DM_ACT_PORT_CHANGED,   /* new grove / port_mode / io_type: apply them */
    DM_ACT_POWER_RESET,    /* start a new statistics window: reset the measurement statistics (and run them) */
    DM_ACT_POWER_STOP,     /* stop the statistics window: freeze its time, average, maximum, charge and energy */
    DM_ACT_POWER_HOLD,     /* the U/I/P / low-power hold was toggled (power_hold tells which way) */
    DM_ACT_TARGET_PROBE,   /* identify the board in the XIAO socket again */
    DM_ACT_PINS_READ,      /* read its pin state again */
    DM_ACT_IO_OUT,         /* new io_out level (IO output mode) */
    DM_ACT_EMU_KIND,       /* new i2c_emu (the emulated I2C device) */
    DM_ACT_DISP_LEFT,      /* display view: a wheel detent → Left held (dm_disp_wheel) */
    DM_ACT_DISP_RIGHT,     /* … Right held */
    DM_ACT_DISP_CLICK,     /* display view: a click → the board's action key (Enter + Ctrl) */
    DM_ACT_PREFS_CHANGED,  /* Settings: a common row changed (backlight, saver_min, back_leds, rotation, corner_r, boot_screen, wheel_invert) */
    DM_ACT_VIEW_OPTS_CHANGED, /* Settings: a port row changed the runtime UI options (uart_ts, disp_inside) */
} dm_ui_act_t;

typedef struct dm_ui {
    dm_page_t page;
    dm_menu_item_t menu_sel;
    int port_sel;    /* settings: index into dm_ui_port_rows(), -1 = live view */
    bool port_live;  /* the port page shows the live view, else its settings */
    bool settings_from_menu; /* the settings were opened by a long press in the menu: their long press returns to it
                              * (any other way in clears it: the click in the live view, a remote view request) */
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
    bool pullups;    /* XIAO in I2C / IO: the Mate's internal pull-ups on D6 / D7 (the Pull-ups row) */
    int baud_idx;    /* active baudrate (index into dm_baud_rates) */
    int power_view;
    bool power_hold;     /* Power, U/I/P and low power: the shown values are frozen (HOLD) */
    bool stats_stopped;  /* Power, statistics: the measured window is stopped (STOP), else it runs (RUN); the
                          * firmware keeps it in sync with the sampler, which also learns of a reset from the host */
    int chart_tb; /* graph time base 0..DM_CHART_TIMEBASES-1 */
    int board_view; /* 0 summary, DM_BOARD_VIEW_PINS */
    bool set_edit;   /* Settings: the wheel changes the selected row's value (port_sel indexes dm_ui_set_rows) */
    int set_val;     /* Settings: the value being edited (a port row's applies on the click) */
    uint8_t saver_min; /* screen saver minutes (dm_saver_choices), mirrors the persisted setting */
    bool back_leds;    /* the back LEDs on */
    uint8_t rotation;  /* the display: 0 = normal, 1 = 180 degrees */
    uint8_t backlight; /* % (the Settings row steps by 5) */
    uint8_t corner_r;  /* px, the corner mask's radius (and the calibration frame while its row is edited) */
    uint8_t boot_screen; /* dm_boot_t */
    bool wheel_invert; /* physical wheel detents inverted, mirrors the persisted setting (INPUT stays literal) */
} dm_ui_t;

void dm_ui_init(dm_ui_t *ui);

/* The settings rows of the port page for its current mode; returns their number. */
int dm_ui_port_rows(const dm_ui_t *ui, dm_port_row_t rows[DM_PORT_ROWS_MAX]);
/* The Settings page's rows: dm_ui_port_rows(), then the seven common ones; returns their number. */
int dm_ui_set_rows(const dm_ui_t *ui, dm_port_row_t rows[DM_SET_ROWS_MAX]);
/* The first row shown when `sel` of `n` is selected and DM_SET_VISIBLE rows fit: the selection in the
 * middle where it can be, the list never scrolled past its ends. */
int dm_ui_set_top(int sel, int n);
/* A row's values 0..count-1 and the one in effect now (the value being edited is ui->set_val). */
int dm_ui_row_count(dm_port_row_t row);
int dm_ui_row_cur(const dm_ui_t *ui, dm_port_row_t row);
/* The Corner radius row's value being edited: the calibration frame is shown over the page. */
bool dm_ui_editing_corner(const dm_ui_t *ui);
/* The page to persist as dm_settings_t.last_page (the Settings page counts as the port), and the start-up
 * page: boot_screen (dm_boot_t) / last_page (dm_last_page_t) → ui->page, the port's live view. */
uint8_t dm_ui_last_page(const dm_ui_t *ui);
void dm_ui_boot(dm_ui_t *ui, uint8_t boot_screen, uint8_t last_page);
/* Settings with the baud row's value being edited (the back LEDs show the cursor then). */
bool dm_ui_editing_baud(const dm_ui_t *ui);
/* The live view's name for the current mode ("log", "devices", "values", "logic") and whether a
 * view exists in it (the raw I2C log only for sniff / device). */
const char *dm_ui_view_name(const dm_ui_t *ui);
/* … and the name of view v in the current mode (the Settings row's values). */
const char *dm_ui_view_value_name(const dm_ui_t *ui, dm_port_view_t v);
bool dm_ui_view_allowed(const dm_ui_t *ui, dm_port_view_t v);
dm_ui_act_t dm_ui_handle(dm_ui_t *ui, dm_ev_t ev);
/* Whether entering the Power page starts a new statistics window: it does not while a stopped one is kept for
 * the eye. The firmware asks when a remote request opens the page. */
bool dm_ui_power_entry_resets(const dm_ui_t *ui);

/* Whether a Settings row applies while the wheel turns (the common rows), else on the click that confirms it
 * (the port's own rows: a passing value never drives the pins). */
bool dm_ui_row_is_common(dm_port_row_t row);

/* The applied UI state for GET_VIEW (dm_remote.h): page, page-specific subview / param and flags. */
void dm_ui_view_state(const dm_ui_t *ui, dm_view_state_t *v);

/* The Board pins view's arrangement. A rectangle, and the drawing's box that turns with the display's rotation:
 * with the display turned 180 degrees the XIAO is drawn as the Mate stands (USB connector on the right, the top
 * row of pins at the bottom); only positions turn, text stays upright. dm_ui_pins_arranged is an involution. */
typedef struct {
    int x, y, w, h;
} dm_rect_t;
#define DM_PINS_X0 32
#define DM_PINS_W 34
#define DM_PINS_LINE 16
#define DM_PINS_EDGE_TOP 80
#define DM_PINS_EDGE_BOT 140
#define DM_PINS_CELL_LINES 3 /* name, level, role */
/* The text cell `line` (0 name, 1 level, 2 role) of the pin in `slot` (0..6 the bottom row, 7..13 the top row),
 * as laid out for the normal orientation. */
dm_rect_t dm_ui_pins_cell(int slot, int line);
/* The supply field: the value cells of the three power pins (5V, GND, 3V3: slots 7..9, their level and role
 * lines) merged into one wide field, as laid out for the normal orientation. Line 1 is the supply voltage the Mate
 * gives the board, line 2 the current through the board's ground, each as the Power page's readout: the number
 * right-aligned in the column [x + DM_PINS_SUPPLY_NUM_X, + DM_PINS_SUPPLY_NUM_W), the unit from x + DM_PINS_SUPPLY_UNIT_X.
 * The field turns with the pins (dm_ui_pins_arranged), its text stays upright. */
#define DM_PINS_SUPPLY_NUM_X 14
#define DM_PINS_SUPPLY_NUM_W 50
#define DM_PINS_SUPPLY_UNIT_X 68
dm_rect_t dm_ui_pins_supply(void);
/* Its two lines' texts, formatted as the Power page's U / I (4 digits, SI prefix); "-" and "" without an INA228 reading. */
void dm_ui_pins_supply_text(bool ina_ok, double voltage_v, double current_a, char num[2][24], char unit[2][12]);

/* `r` as the display shows it: unchanged when !rotated, else turned 180 degrees about the drawing's box. */
dm_rect_t dm_ui_pins_arranged(dm_rect_t r, bool rotated);

#ifdef __cplusplus
}
#endif
