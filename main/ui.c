/*
 * UI: rendering of the dm_ui pages (MENU / UART / BAUD / POWER) in LVGL + indication on the 36 LEDs.
 * The navigation logic is in dm_core/dm_ui.c (host tests); this file only draws and binds to HW.
 *
 * Montserrat fonts have no Czech diacritics → texts on the display are English/ASCII.
 */
#include "ui.h"
#include "dispview.h"

#include <math.h>
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>

#include "board.h"
#include "display.h"
#include "dm_leds.h"
#include "dm_i2cemu.h"
#include "dm_la.h"
#include "dm_client.h"
#include "dm_pcbar.h"
#include "dm_rxsense.h"
#include "dm_ui.h"
#include "driver/gpio.h"
#include "dm_bridge.h"
#include "dm_chart.h"
#include "dm_target.h"
#include "esp_app_desc.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_lvgl_port.h"
#include "esp_timer.h"
#include "bridge.h"
#include "leds.h"
#include "port.h"
#include "power.h"
#include "settings.h"
#include "dm_saver.h"
#include "saver.h"
#include "dap_usb.h"
#include "stream.h"
#include "remote.h"
#include "ota.h"
#include "target.h"

static const char *TAG = "ui";

#define COL_BG 0x000000
#define COL_FG 0xFFFFFF
#define COL_DIM 0x808080
#define COL_ACCENT 0xACE62F /* stock highlight */
#define COL_UART 0x2FE6AC
#define COL_POWER 0x2F8EE6
#define COL_WARN 0xE6A82F
#define UI_TICK_MS 100
#define SPLASH_MS 1200 /* the trace draws itself in the first 60 %; `dmctl pattern` = calibration frame */
#define POWER_REFRESH_MS 500
#define MONITOR_H 132 /* UART monitor box height */
#define PINS_REFRESH_MS 1000 /* pin state re-read while the pins view is shown */
/* The port's logic view: a canvas of both pins (pin 1 above, pin 2 below). */
#define LA_REFRESH_MS 20 /* the logic view's redraw period */
#define LA_AUTO_MS 20     /* no edge for this long: capture anyway (a scope's AUTO) */
#define LA_HOLD_MS 1000   /* … but a triggered capture stays shown this long before AUTO replaces it */
#define LA_W 240
#define LA_H 104
#define LA_X 34 /* the pin names left of it */
#define LA_Y 46
#define LA_HI1 8   /* pin 1: high / low row */
#define LA_LO1 40
#define LA_HI2 58  /* pin 2 */
#define LA_LO2 90
/* Pins view geometry (dm_ui.h): 7 pin columns over the board's long edges. */
#define PIN_X0 DM_PINS_X0
#define PIN_W DM_PINS_W
#define PIN_EDGE_TOP DM_PINS_EDGE_TOP
#define PIN_EDGE_BOT DM_PINS_EDGE_BOT
#define GRAPH_REFRESH_MS 200
/* Graph area: one pixel column per chart column, clear of the rounded corners. */
#define GRAPH_W DM_CHART_COLS
#define GRAPH_H 110
#define GRAPH_X ((DISP_HRES - GRAPH_W) / 2)
#define GRAPH_Y 76 /* decade labels above (y 58) and below the plot, never over the data */
#define COL_GRID 0x303030
#define COL_BORDER 0x282828 /* unselected box border */
#define COL_ENVELOPE 0x1D5A92 /* dimmed min..max, the mean line is the main trace */
#define COL_MEAN 0xFFFFFF

static dm_ui_t s_ui;

/* The GET_VIEW snapshot, published by the UI task and read by the TinyUSB task: a seqlock over
 * atomic bytes so a reply never tears while the UI state changes. */
static atomic_uchar s_view_bytes[DM_VIEW_SIZE];
static atomic_uint s_view_seq;

static void publish_view(void)
{
    dm_view_state_t v;
    uint8_t b[DM_VIEW_SIZE];
    dm_ui_view_state(&s_ui, &v);
    dm_view_pack(&v, b);
    unsigned seq = atomic_load_explicit(&s_view_seq, memory_order_relaxed);
    atomic_store_explicit(&s_view_seq, seq + 1, memory_order_relaxed);
    atomic_thread_fence(memory_order_release);
    for (size_t i = 0; i < DM_VIEW_SIZE; i++) {
        atomic_store_explicit(&s_view_bytes[i], b[i], memory_order_relaxed);
    }
    atomic_thread_fence(memory_order_release);
    atomic_store_explicit(&s_view_seq, seq + 2, memory_order_release);
}

void ui_get_view(uint8_t out[DM_VIEW_SIZE])
{
    unsigned s0, s1;
    for (;;) {
        s0 = atomic_load_explicit(&s_view_seq, memory_order_acquire);
        if (s0 & 1u) {
            continue;
        }
        for (size_t i = 0; i < DM_VIEW_SIZE; i++) {
            out[i] = atomic_load_explicit(&s_view_bytes[i], memory_order_relaxed);
        }
        atomic_thread_fence(memory_order_acquire);
        s1 = atomic_load_explicit(&s_view_seq, memory_order_relaxed);
        if (s0 == s1) {
            return;
        }
    }
}

/* The built-in Montserrat fonts are ASCII only: copies with a fallback font for µ ± · °
 * (main/fonts/dm_font_extra.c, tools/gen_font_extra.py). */
extern const lv_font_t dm_font_extra_14, dm_font_extra_20, dm_font_extra_28, dm_font_extra_48;
static lv_font_t s_font14, s_font20, s_font28, s_font48;

/* Tabular digits (main/fonts/dm_font_tabular.c, tools/gen_font_tabular.py): the readouts' numbers —
 * '0'-'9' share one advance, so a value that grows a digit never shifts the row.
 * Anything that is not a digit falls back to Montserrat above. */
extern const lv_font_t dm_font_tabular_14, dm_font_tabular_20, dm_font_tabular_28, dm_font_tabular_48;
static lv_font_t s_dig14, s_dig20, s_dig28, s_dig48;

static void fonts_init(void)
{
    s_font14 = lv_font_montserrat_14;
    s_font14.fallback = &dm_font_extra_14;
    s_font20 = lv_font_montserrat_20;
    s_font20.fallback = &dm_font_extra_20;
    s_font28 = lv_font_montserrat_28;
    s_font28.fallback = &dm_font_extra_28;
    s_font48 = lv_font_montserrat_48;
    s_font48.fallback = &dm_font_extra_48;
    s_dig14 = dm_font_tabular_14;
    s_dig14.fallback = &s_font14;
    s_dig20 = dm_font_tabular_20;
    s_dig20.fallback = &s_font20;
    s_dig28 = dm_font_tabular_28;
    s_dig28.fallback = &s_font28;
    s_dig48 = dm_font_tabular_48;
    s_dig48.fallback = &s_font48;
}
static void persist_settings(void);
static int s_corner_r = DISP_CORNER_R;
static lv_obj_t *s_corner_mask, *s_pattern;
static int s_pat_r, s_pat_inset; /* active calibration pattern (s_pattern != NULL) */
static bool s_edit_pat; /* the pattern belongs to the Settings' Corner radius row: only the frame, over the page */
#define CORNER_STEP 2
#define CORNER_MAX 120
static volatile int s_req_pattern_r = -1, s_req_pattern_inset, s_req_corner_r = -1;
static volatile int s_req_view = -1, s_req_tb;
static volatile bool s_req_shot;
static uint16_t *s_shot;          /* last screenshot, RGB565, DISP_HRES × DISP_VRES (PSRAM) */
static volatile bool s_shot_ready;

void ui_request_screenshot(void)
{
    s_shot_ready = false;
    s_req_shot = true;
}

bool ui_screenshot_ready(void)
{
    return s_shot_ready;
}

size_t ui_screenshot_read(uint32_t off, uint8_t *out, size_t n)
{
    const size_t total = DISP_HRES * DISP_VRES * sizeof(uint16_t);
    if (!s_shot_ready || off >= total) {
        return 0;
    }
    n = n < total - off ? n : total - off;
    memcpy(out, (const uint8_t *)s_shot + off, n);
    return n;
}

/* Render the active screen and the top layer (corner mask, patterns) into s_shot. LVGL lock held. */
static void take_screenshot(void)
{
    if (!s_shot) {
        s_shot = heap_caps_malloc(DISP_HRES * DISP_VRES * sizeof(uint16_t), MALLOC_CAP_SPIRAM);
        if (!s_shot) {
            return;
        }
    }
    lv_draw_buf_t *scr = lv_snapshot_take(lv_screen_active(), LV_COLOR_FORMAT_RGB565);
    lv_draw_buf_t *top = lv_snapshot_take(lv_layer_top(), LV_COLOR_FORMAT_ARGB8888);
    if (scr) {
        for (int y = 0; y < DISP_VRES; y++) {
            const uint16_t *src = (const uint16_t *)(scr->data + y * scr->header.stride);
            const uint8_t *t = top ? top->data + y * top->header.stride : NULL;
            for (int x = 0; x < DISP_HRES; x++) {
                uint16_t c = src[x];
                if (t && t[4 * x + 3]) { /* blend the top layer (B, G, R, A) over the screen */
                    uint32_t a = t[4 * x + 3];
                    uint32_t r = ((c >> 11) & 0x1F) * 255 / 31, g = ((c >> 5) & 0x3F) * 255 / 63, b = (c & 0x1F) * 255 / 31;
                    r = (t[4 * x + 2] * a + r * (255 - a)) / 255;
                    g = (t[4 * x + 1] * a + g * (255 - a)) / 255;
                    b = (t[4 * x + 0] * a + b * (255 - a)) / 255;
                    c = (uint16_t)((r >> 3) << 11 | (g >> 2) << 5 | (b >> 3));
                }
                s_shot[y * DISP_HRES + x] = c;
            }
        }
        lv_draw_buf_destroy(scr);
        s_shot_ready = true;
    }
    if (top) {
        lv_draw_buf_destroy(top);
    }
}

void ui_request_view(int view, int timebase)
{
    s_req_tb = timebase;
    s_req_view = view;
}

void ui_request_pattern(int radius, int inset)
{
    s_req_pattern_inset = inset;
    s_req_pattern_r = radius;
}

void ui_request_corner(int radius)
{
    s_req_corner_r = radius;
}

int ui_get_corner_radius(void)
{
    return s_corner_r;
}

/* A readout row: the number and its unit in two fixed, right-aligned columns.
 * Numbers use tabular digits (s_dig*), so a value that grows a digit extends to the left and
 * nothing else on the screen moves. */
typedef struct {
    lv_obj_t *num, *unit;
} readout_t;

typedef struct {
    int x, w; /* left edge and width of the column (text right-aligned inside) */
} col_t;

typedef struct {
    col_t num;    /* the number: right-aligned inside its column, so its right edge never moves */
    int unit_x;   /* the unit: left-aligned from here, exactly as wide as its text */
} cols_t;

/* Coordinates are relative to the parent's content area: inside a make_box() parent the origin is
 * already 11 px in (3 px border + 8 px padding), which leaves 110 px inside a 132 px tile.
 * The unit is left-aligned on purpose: right-aligned units pushed a short "V" far away from its
 * number while "mW" sat right next to it. Each number column holds the widest value with a minus sign
 * ("-999.9", low power "1500.000"): a label that does not fit its width wraps onto a second line. */
static const cols_t k_cols_power48 = {{0, 164}, 172};   /* U / I / P: "102.4" "mA" */
static const cols_t k_cols_power28 = {{9, 148}, 165};   /* low power: four rows */
static const cols_t k_cols_graph_l = {{6, 88}, 98};     /* graph: the current */
static const cols_t k_cols_graph_r = {{160, 84}, 252};  /* graph: the voltage */
static const cols_t k_cols_tile = {{-4, 69}, 69};       /* the menu tile (110 px of content) */

#define POWER_ROWS 4
#define POWER_TAG_GAP 14 /* between the status line's text and its tag */
#define TILE_ROWS 3

static struct {
    lv_obj_t *menu, *uart, *power, *board, *settings;
    lv_obj_t *set_title, *set_hint, *set_version, *set_row[DM_SET_ROWS_MAX], *set_label[DM_SET_ROWS_MAX], *set_value[DM_SET_ROWS_MAX];
    /* menu */
    lv_obj_t *menu_icons; /* who uses the Mate from the PC (update_menu_icons) */
    lv_obj_t *menu_pcbar;  /* the PC status line: the client icon and menu_icons in a centred row */
    lv_obj_t *menu_client; /* the client's icon (dm_client.h), a 14 x 14 canvas */
    lv_obj_t *tile_uart, *tile_port_title, *tile_power, *menu_uart_info, *menu_power_info, *board_box, *menu_board, *menu_fw, *menu_mem;
    readout_t tile_power_vals[TILE_ROWS]; /* U / I / P in the POWER tile */
    /* uart */
    lv_obj_t *lbl_uart_title, *lbl_uart_info, *monitor, *port_live;
    lv_obj_t *la_cv, *la_text, *la_names[2]; /* the port's logic view */
    lv_obj_t *disp_cv, *disp_text;           /* the port's display view */
    /* baud */
    /* power */
    lv_obj_t *lbl_power_view, *lbl_power_err, *lbl_power_status, *lbl_power_tag, *lbl_stats_hint;
    readout_t pro[POWER_ROWS]; /* voltage, current, … of the current view */
    lv_obj_t *graph, *lbl_graph_top, *lbl_graph_bottom;
    lv_obj_t *lbl_stats_keys, *lbl_stats_vals; /* statistics view: aligned two-column table */
    /* board */
    lv_obj_t *board_label[DM_TARGET_ROWS], *board_value[DM_TARGET_ROWS], *lbl_board_none, *lbl_board_status;
    lv_obj_t *lbl_board_title, *pins_outline, *pins_usb, *pins_chip;
    lv_obj_t *pin_pos[14][3]; /* pins view: bottom row 0..6, top row 7..13 (left to right); name, level, role */
    readout_t pin_supply[2];  /* pins view: the field over 5V / GND / 3V3 (slots 7..9, lines 1 and 2): U and I */
} s_w;

static uint16_t *s_graph_buf; /* RGB565 GRAPH_W × GRAPH_H */
static uint16_t s_client_buf[DM_CLIENT_ICON_SIZE * DM_CLIENT_ICON_SIZE]; /* the client icon, RGB565 */
static uint16_t *s_la_buf;    /* RGB565 LA_W × LA_H (PSRAM) */
static uint16_t *s_disp_buf;  /* RGB565 DISP_HRES × DISP_VRES (PSRAM): the board's picture */

static const char *const k_power_views[DM_POWER_VIEWS] = {"POWER  U / I / P", "POWER  low power", "POWER  statistics",
                                                         "POWER  graph"};
static const char *const k_range_name[] = {"µA range", "mA range", "A range", "range ?"};

/* ── helpers ─────────────────────────────────────────────────────────── */

static lv_obj_t *make_screen(void)
{
    lv_obj_t *scr = lv_obj_create(NULL);
    lv_obj_set_style_bg_color(scr, lv_color_hex(COL_BG), 0);
    lv_obj_set_style_text_color(scr, lv_color_hex(COL_FG), 0);
    lv_obj_set_scrollable(scr, false);
    return scr;
}

static lv_obj_t *make_label(lv_obj_t *parent, const lv_font_t *font, uint32_t color, const char *text)
{
    lv_obj_t *l = lv_label_create(parent);
    lv_obj_set_style_text_font(l, font, 0);
    lv_obj_set_style_text_color(l, lv_color_hex(color), 0);
    lv_label_set_text(l, text);
    return l;
}

/* ── readout rows ─────────────────────────────────────────────── */

static void readout_place(readout_t *r, const lv_font_t *digit, const lv_font_t *text, int y, const cols_t *c)
{
    lv_obj_set_style_text_font(r->num, digit, 0);
    lv_obj_set_style_text_font(r->unit, text, 0);
    lv_obj_set_pos(r->num, c->num.x, y);
    lv_obj_set_width(r->num, c->num.w);
    lv_obj_set_pos(r->unit, c->unit_x, y);
    lv_obj_set_width(r->unit, LV_SIZE_CONTENT);
}

static readout_t make_readout(lv_obj_t *parent, const lv_font_t *digit, const lv_font_t *text, int y,
                              const cols_t *c)
{
    readout_t r;
    r.num = make_label(parent, digit, COL_FG, "");
    r.unit = make_label(parent, text, COL_FG, "");
    lv_obj_set_style_text_align(r.num, LV_TEXT_ALIGN_RIGHT, 0);
    lv_obj_set_style_text_align(r.unit, LV_TEXT_ALIGN_LEFT, 0);
    readout_place(&r, digit, text, y, c);
    return r;
}

static void readout_set(readout_t *r, const char *num, const char *unit)
{
    lv_obj_t *l[2] = {r->num, r->unit};
    const char *t[2] = {num, unit};
    for (int i = 0; i < 2; i++) {
        if (strcmp(lv_label_get_text(l[i]), t[i]) != 0) {
            lv_label_set_text(l[i], t[i]);
        }
    }
}

/* The value split the way the table wants it: "12.35" | "mA". */
static void readout_value(readout_t *r, double value, const char *unit)
{
    char num[24], pre[4], sym[8], u[12];
    dm_fmt_si_parts(num, sizeof num, pre, sizeof pre, sym, sizeof sym, value, unit);
    snprintf(u, sizeof u, "%s%s", pre, sym);
    readout_set(r, num, u);
}

static void readout_show(readout_t *r, bool on)
{
    lv_obj_t *l[2] = {r->num, r->unit};
    for (int i = 0; i < 2; i++) {
        lv_obj_set_hidden(l[i], !on);
    }
}

static void readout_color(readout_t *r, uint32_t color)
{
    lv_obj_t *l[2] = {r->num, r->unit};
    for (int i = 0; i < 2; i++) {
        lv_obj_set_style_text_color(l[i], lv_color_hex(color), 0);
    }
}

static lv_obj_t *make_box(lv_obj_t *parent, int x, int y, int w, int h)
{
    lv_obj_t *b = lv_obj_create(parent);
    lv_obj_set_pos(b, x, y);
    lv_obj_set_size(b, w, h);
    lv_obj_set_style_bg_color(b, lv_color_hex(0x101010), 0);
    lv_obj_set_style_radius(b, 8, 0);
    lv_obj_set_style_border_width(b, 3, 0);
    lv_obj_set_style_border_color(b, lv_color_hex(COL_BORDER), 0);
    lv_obj_set_style_pad_all(b, 8, 0);
    lv_obj_set_scrollable(b, false);
    return b;
}

/* Highlight a box: only the border colour changes (its width is always 3 px), so the content
 * never moves. */
static void set_selected(lv_obj_t *box, bool sel, uint32_t color)
{
    lv_obj_set_style_border_color(box, lv_color_hex(sel ? color : COL_BORDER), 0);
}

/* The port's live view is the scrollback (monitor): UART, and the I2C sniffer / device log. */
static bool port_shows_log(void)
{
    if (s_ui.port_view == DM_VIEW_LOGIC) {
        return false;
    }
    return (s_ui.port_mode == DM_PORT_UART && s_ui.port_view == DM_VIEW_MAIN) || s_ui.port_view == DM_VIEW_LOG;
}

static const char *target_name(void)
{
    return s_ui.grove ? "Grove" : "XIAO";
}

/* ── building the screens ──────────────────────────────────────────────────── */

/* The layout keeps content out of the rounded corners of the enclosure cut-out (DISP_CORNER_R 64 px): headings
 * and values centred, boxes inset and rounded to follow the cut-out. */
static lv_obj_t *make_tile(lv_obj_t *parent, int x, const char *title, uint32_t color, lv_obj_t **info,
                           lv_obj_t **title_out)
{
    lv_obj_t *t = make_box(parent, x, 16, 132, 124);
    lv_obj_set_style_radius(t, 36, 0);
    lv_obj_t *l = make_label(t, &s_font28, color, title);
    if (title_out) {
        *title_out = l;
    }
    lv_obj_align(l, LV_ALIGN_TOP_MID, 0, -2);
    *info = make_label(t, &s_font20, COL_FG, "");
    lv_obj_set_style_text_align(*info, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_align(*info, LV_ALIGN_TOP_MID, 0, 32);
    return t;
}

static void build_menu(void)
{
    s_w.menu = make_screen();
    s_w.tile_uart = make_tile(s_w.menu, 12, "UART", COL_UART, &s_w.menu_uart_info, &s_w.tile_port_title);
    s_w.tile_power = make_tile(s_w.menu, 152, "POWER", COL_POWER, &s_w.menu_power_info, NULL);
    /* U / I / P in the tile's own table (the same columns as the POWER screen, scaled to the box);
     * the tile's info label stays for "INA228 error" only. */
    for (int i = 0; i < TILE_ROWS; i++) {
        s_w.tile_power_vals[i] = make_readout(s_w.tile_power, &s_dig20, &s_font20, 30 + 24 * i, &k_cols_tile);
    }
    lv_obj_set_hidden(s_w.menu_power_info, true);
    lv_label_set_recolor(s_w.menu_uart_info, true);

    /* The board in the XIAO socket (target.c) in a full-width bubble under the tiles: the chip,
     * then the firmware and the memories (the firmware scrolling when wider than the bubble). Its corners stay
     * inside the rounded cut-out. */
    lv_obj_t *b = s_w.board_box = make_box(s_w.menu, 24, 148, 248, 72);
    lv_obj_set_style_radius(b, 28, 0);
    lv_obj_set_style_pad_all(b, 4, 0);
    s_w.menu_board = make_label(b, &s_font20, COL_FG, "");
    lv_obj_align(s_w.menu_board, LV_ALIGN_TOP_MID, 0, 0);
    /* PC clients under the board bubble (only the active ones are shown) */
    /* the client's icon first, then the pictograms, two spaces apart, the whole row centred */
    lv_obj_t *bar = s_w.menu_pcbar = lv_obj_create(s_w.menu);
    lv_obj_remove_style_all(bar);
    lv_obj_set_size(bar, LV_SIZE_CONTENT, LV_SIZE_CONTENT);
    lv_obj_set_flex_flow(bar, LV_FLEX_FLOW_ROW);
    lv_obj_set_flex_align(bar, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER, LV_FLEX_ALIGN_CENTER);
    lv_obj_set_style_pad_column(bar, 2 * lv_font_get_glyph_width(&s_font14, ' ', ' '), 0);
    lv_obj_align(bar, LV_ALIGN_BOTTOM_MID, 0, -2);
    s_w.menu_client = lv_canvas_create(bar);
    lv_canvas_set_buffer(s_w.menu_client, s_client_buf, DM_CLIENT_ICON_SIZE, DM_CLIENT_ICON_SIZE,
                         LV_COLOR_FORMAT_RGB565);
    lv_obj_set_hidden(s_w.menu_client, true);
    s_w.menu_icons = make_label(bar, &s_font14, COL_DIM, "");
    lv_label_set_recolor(s_w.menu_icons, true);
    lv_obj_set_hidden(s_w.menu_icons, true);
    lv_obj_t **lines[2] = {&s_w.menu_fw, &s_w.menu_mem};
    for (int i = 0; i < 2; i++) {
        lv_obj_t *l = *lines[i] = make_label(b, &s_font14, COL_DIM, "");
        lv_obj_set_width(l, 208);
        lv_obj_set_style_text_align(l, LV_TEXT_ALIGN_CENTER, 0);
        /* too wide: cut with "..." — a scrolling label redraws ~30 times a second for as long as the page is
         * shown, which cost the INA228 sampler ~6 % of its samples on core 1 (cache / bus contention) */
        lv_label_set_long_mode(l, LV_LABEL_LONG_MODE_DOTS);
        lv_obj_set_height(l, lv_font_get_line_height(&s_font14));
        lv_obj_align(l, LV_ALIGN_TOP_MID, 0, 24 + 17 * i);
    }
}

static void build_uart(void)
{
    s_w.uart = make_screen();
    lv_obj_t *t = s_w.lbl_uart_title = make_label(s_w.uart, &s_font28, COL_UART, "UART");
    lv_obj_align(t, LV_ALIGN_TOP_MID, 0, 10);

    /* Logic view: both pins drawn from the analyzer's capture (update_logic). */
    s_la_buf = heap_caps_malloc(LA_W * LA_H * sizeof(uint16_t), MALLOC_CAP_SPIRAM);
    s_w.la_cv = lv_canvas_create(s_w.uart);
    if (s_la_buf) {
        lv_canvas_set_buffer(s_w.la_cv, s_la_buf, LA_W, LA_H, LV_COLOR_FORMAT_RGB565);
        memset(s_la_buf, 0, LA_W * LA_H * sizeof(uint16_t));
    }
    lv_obj_set_pos(s_w.la_cv, LA_X, LA_Y);
    for (int k = 0; k < 2; k++) {
        s_w.la_names[k] = make_label(s_w.uart, &s_font14, COL_DIM, "");
        lv_obj_set_pos(s_w.la_names[k], 2, LA_Y + (k ? LA_HI2 : LA_HI1) + 8);
    }
    s_w.la_text = make_label(s_w.uart, &s_font14, COL_FG, "");
    lv_obj_set_pos(s_w.la_text, LA_X, LA_Y + LA_H + 4);
    lv_obj_set_size(s_w.la_text, LA_W, 3 * 16);
    lv_label_set_long_mode(s_w.la_text, LV_LABEL_LONG_MODE_CLIP); /* one row per line, no wrapping */

    /* Live view of the I2C / IO modes (port.c): text lines in the monitor's place. */
    s_w.port_live = make_label(s_w.uart, &s_font14, COL_FG, "");
    lv_obj_set_pos(s_w.port_live, 28, 50);
    lv_obj_set_width(s_w.port_live, 240);
    lv_label_set_long_mode(s_w.port_live, LV_LABEL_LONG_MODE_WRAP);

    /* Status / hint line at the bottom, like on the other pages. */
    s_w.lbl_uart_info = make_label(s_w.uart, &s_font14, COL_DIM, "");
    lv_obj_set_style_text_align(s_w.lbl_uart_info, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_align(s_w.lbl_uart_info, LV_ALIGN_BOTTOM_MID, 0, -10);

    /* Monitor (info view): the last few lines from the target in a rectangle clear of the rounded corners;
     * older text scrolls up and gets clipped. */
    lv_obj_t *mon = lv_obj_create(s_w.uart);
    lv_obj_set_pos(mon, 28, 50);
    lv_obj_set_size(mon, 240, MONITOR_H);
    lv_obj_set_style_bg_opa(mon, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(mon, 0, 0);
    lv_obj_set_style_pad_all(mon, 0, 0);
    lv_obj_set_scrollable(mon, false);
    /* A span group, not a recolor label: the timestamp is its own dimmed span and the target's
     * text is plain (a '#' in it is just a character; with recolor it was measured as a command
     * and long '#' runs overflowed instead of wrapping). */
    s_w.monitor = lv_spangroup_create(mon);
    lv_obj_set_style_text_font(s_w.monitor, &s_font14, 0);
    lv_obj_set_style_text_color(s_w.monitor, lv_color_hex(COL_FG), 0);
    lv_obj_set_width(s_w.monitor, 240);
    lv_obj_set_height(s_w.monitor, LV_SIZE_CONTENT); /* fixed width + content height = wrapping */
    lv_obj_align(s_w.monitor, LV_ALIGN_BOTTOM_LEFT, 0, 0);
    lv_obj_set_hidden(s_w.monitor, true);

    /* Display view: the whole screen is the board's picture (dispview.c); a line while there is none. */
    s_disp_buf = heap_caps_malloc(DISP_HRES * DISP_VRES * sizeof(uint16_t), MALLOC_CAP_SPIRAM);
    s_w.disp_cv = lv_canvas_create(s_w.uart);
    if (s_disp_buf) {
        memset(s_disp_buf, 0, DISP_HRES * DISP_VRES * sizeof(uint16_t));
        lv_canvas_set_buffer(s_w.disp_cv, s_disp_buf, DISP_HRES, DISP_VRES, LV_COLOR_FORMAT_RGB565);
    }
    lv_obj_set_pos(s_w.disp_cv, 0, 0);
    lv_obj_set_hidden(s_w.disp_cv, true);
    s_w.disp_text = make_label(s_w.uart, &s_font14, COL_DIM, "");
    lv_obj_set_style_text_align(s_w.disp_text, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_align(s_w.disp_text, LV_ALIGN_CENTER, 0, 0);
    lv_obj_set_hidden(s_w.disp_text, true);
}

static bool display_view(void)
{
    return s_ui.page == DM_PAGE_PORT && s_ui.port_live && s_ui.port_view == DM_VIEW_DISPLAY &&
           s_ui.port_mode == DM_PORT_UART;
}

/* The display view: the board's newest frame, or a line saying why there is none. */
static void update_display_view(void)
{
    if (!display_view()) {
        return;
    }
    if (s_disp_buf && dispview_render(s_disp_buf, DISP_HRES, DISP_VRES, s_ui.disp_inside ? s_corner_r : 0)) {
        lv_obj_invalidate(s_w.disp_cv);
    }
    bool have = dispview_have_frame();
    lv_obj_set_hidden(s_w.disp_text, have);
    if (!have) {
        char buf[96];
        dispview_status(buf, sizeof buf);
        lv_label_set_text(s_w.disp_text, buf);
    }
}

static uint32_t current_baud(void)
{
    return bridge_get_baud();
}

#define MONITOR_LINES 9 /* lines fetched for the monitor box (older ones are dropped to fit) */

static lv_style_t s_ts_style; /* dimmed timestamp span */

static void monitor_clear(void)
{
    while (lv_spangroup_get_span_count(s_w.monitor) > 0) {
        lv_spangroup_delete_span(s_w.monitor, lv_spangroup_get_child(s_w.monitor, 0));
    }
}

/* Scrollback lines ending `uart_scroll` lines before the newest into the span group, optional
 * timestamps (seconds since boot, time of the line's first character); then whole lines only:
 * the oldest are dropped until the wrapped text fits the box. LVGL lock held. */
static void show_monitor_lines(void)
{
    static bool style_ready;
    if (!style_ready) {
        lv_style_init(&s_ts_style);
        lv_style_set_text_color(&s_ts_style, lv_color_hex(COL_DIM));
        style_ready = true;
    }
    monitor_clear();
    uint8_t spans_of[MONITOR_LINES];
    int lines = 0;
    for (int k = MONITOR_LINES - 1; k >= 0; k--) {
        dm_sb_line_t l;
        if (!bridge_log_line((uint32_t)(s_ui.uart_scroll + k), &l, NULL)) {
            continue;
        }
        char buf[DM_SB_LINE_MAX + 2];
        spans_of[lines] = 1;
        if (s_ui.uart_ts) {
            lv_span_t *ts = lv_spangroup_add_span(s_w.monitor);
            lv_spangroup_set_span_text_fmt(s_w.monitor, ts, "%s%lu.%03lu ", lines ? "\n" : "",
                                           (unsigned long)(l.t_ms / 1000), (unsigned long)(l.t_ms % 1000));
            lv_spangroup_set_span_style(s_w.monitor, ts, &s_ts_style);
            spans_of[lines] = 2;
        }
        size_t n = 0;
        if (lines && !s_ui.uart_ts) {
            buf[n++] = '\n';
        }
        memcpy(buf + n, l.text, l.len);
        buf[n + l.len] = 0;
        lv_spangroup_set_span_text(s_w.monitor, lv_spangroup_add_span(s_w.monitor), buf);
        lines++;
    }
    if (!lines) {
        lv_spangroup_set_span_text(s_w.monitor, lv_spangroup_add_span(s_w.monitor), "(no data from target)");
    }
    /* The oldest line's spans are the first ones; after dropping them the new first span
     * starts with the line break that separated it: remove that too. */
    for (int first = 0; first < lines - 1 && lv_spangroup_get_expand_height(s_w.monitor, 240) > MONITOR_H; first++) {
        for (int i = 0; i < spans_of[first]; i++) {
            lv_spangroup_delete_span(s_w.monitor, lv_spangroup_get_child(s_w.monitor, 0));
        }
        lv_span_t *head = lv_spangroup_get_child(s_w.monitor, 0);
        const char *t = head ? lv_span_get_text(head) : NULL;
        if (t && t[0] == '\n') {
            char buf[DM_SB_LINE_MAX + 24];
            snprintf(buf, sizeof buf, "%s", t + 1);
            lv_spangroup_set_span_text(s_w.monitor, head, buf);
        }
    }
    lv_spangroup_refresh(s_w.monitor);
}

/* Monitor (info view): scrollback lines ending `uart_scroll` lines before the newest, optional
 * timestamps (seconds since boot, time of the line's first character). */
static void update_logic(char *info, size_t cap);

static void update_uart_monitor(void)
{
    bridge_stats_t st;
    bridge_get_stats(&st);
    char info[96];
    if (s_ui.port_live && s_ui.port_view == DM_VIEW_LOGIC) {
        update_logic(info, sizeof info);
    } else if (s_ui.port_live && !port_shows_log()) {
        char live[512];
        port_live_text(live, sizeof live);
        if (strcmp(live, lv_label_get_text(s_w.port_live)) != 0) {
            lv_label_set_text(s_w.port_live, live);
        }
        snprintf(info, sizeof info, "click = settings");
    } else if (s_ui.port_live) {
        uint32_t count = bridge_log_count();
        if (s_ui.uart_scroll > 0 && (uint32_t)s_ui.uart_scroll >= count) {
            s_ui.uart_scroll = count ? (int)count - 1 : 0; /* clamp at the oldest line */
        }
        if (s_ui.uart_scroll > 0) {
            snprintf(info, sizeof info, "-%d / %lu lines", s_ui.uart_scroll, (unsigned long)count);
        } else if (s_ui.port_mode == DM_PORT_I2C) {
            snprintf(info, sizeof info, "I2C %s: %lu transactions", dm_i2c_role_name[s_ui.i2c_role],
                     (unsigned long)port_sniff_count());
        } else {
            snprintf(info, sizeof info, "RX %lu B  %s", (unsigned long)st.rx_bytes,
                     st.usb_connected ? "PC open" : "PC closed");
        }
        show_monitor_lines();
    } else {
        info[0] = '\0'; /* the Settings list is its own screen */
    }
    lv_label_set_text(s_w.lbl_uart_info, info);
}

/* ── the logic view ── */

static const uint32_t k_la_span[DM_LA_ZOOMS] = {400, 4000, 20000, 80000}; /* samples at 4 MS/s */
static const char *const k_la_span_name[DM_LA_ZOOMS] = {"100 µs", "1 ms", "5 ms", "20 ms"};

static void la_vline(int x, int y0, int y1, uint16_t c)
{
    for (int y = y0; y <= y1; y++) {
        s_la_buf[y * LA_W + x] = c;
    }
}

/* Draw the newest capture around its trigger and arm the next one (an edge, 32 ms); the wheel's
 * time base picks the window. LVGL lock held. */
static void update_logic(char *info, size_t cap)
{
    static int64_t armed_us;
    static int shown_zoom = -1;
    static uint32_t shown_seq = UINT32_MAX;
    static bool auto_shot;  /* the armed capture is an AUTO one */
    static int64_t edge_us; /* when the last triggered capture was shown */
    port_la_status_t st;
    const uint8_t *data = port_la_data(&st);
    int64_t now = esp_timer_get_time();
    bool grove = s_ui.grove, i2c = s_ui.port_mode == DM_PORT_I2C;
    lv_label_set_text(s_w.la_names[0], i2c ? "SCL" : grove ? "1" : "D6");
    lv_label_set_text(s_w.la_names[1], i2c ? "SDA" : grove ? "2" : "D7");
    if (data && s_la_buf && (st.seq != shown_seq || shown_zoom != s_ui.la_zoom)) {
        uint32_t n = st.len * 4, span = k_la_span[s_ui.la_zoom];
        span = span > n ? n : span;
        int64_t a = (int64_t)st.trig - span / 5;
        a = a < 0 ? 0 : a + span > n ? n - span : a;
        static uint8_t col[LA_W];
        dm_la_columns(data, (size_t)a, span, LA_W, col);
        const uint16_t bg = 0, c1 = lv_color_to_u16(lv_color_hex(COL_UART)), c2 = lv_color_to_u16(lv_color_hex(COL_WARN)),
                       grid = lv_color_to_u16(lv_color_hex(0x303030));
        for (int i = 0; i < LA_W * LA_H; i++) {
            s_la_buf[i] = bg;
        }
        int tx = (int)(((int64_t)st.trig - a) * LA_W / (int64_t)span);
        if (tx >= 0 && tx < LA_W) {
            la_vline(tx, 0, LA_H - 1, grid);
        }
        int last[2] = {-1, -1}; /* each lane's level in the previous column: an edge between two columns */
        for (int x = 0; x < LA_W; x++) {
            const struct {
                uint8_t hi, lo;
                int yh, yl;
                uint16_t c;
            } lane[2] = {{1, 2, LA_HI1, LA_LO1, c1}, {4, 8, LA_HI2, LA_LO2, c2}};
            for (int k = 0; k < 2; k++) {
                bool h = col[x] & lane[k].hi, l = col[x] & lane[k].lo;
                if ((h && l) || (last[k] >= 0 && last[k] != h)) {
                    la_vline(x, lane[k].yh, lane[k].yl + 1, lane[k].c);
                }
                if (!(h && l)) {
                    int y = h ? lane[k].yh : lane[k].yl;
                    la_vline(x, y, y + 1, lane[k].c);
                }
                last[k] = (h && l) ? -1 : h;
            }
        }
        lv_obj_invalidate(s_w.la_cv);
        if (!auto_shot) {
            edge_us = now; /* a triggered picture (traffic): AUTO waits before it shows an idle bus */
        }
        shown_seq = st.seq;
        shown_zoom = s_ui.la_zoom;
    }
    /* Like a scope's AUTO trigger: wait for an edge; without one (and no triggered picture for
     * LA_HOLD_MS) capture anyway, so the view always shows the pins as they are now. */
    bool host = port_la_host_busy(); /* a PC's capture: shown, not replaced */
    if (host || port_sampler_state() == PORT_SAMPLER_FAILED) {
        /* nothing armed from here (a failed sampler is retried by the host's request, not every frame) */
    } else if (st.state == DM_LA_DONE || st.state == DM_LA_IDLE || !armed_us) {
        if (port_la_arm(DM_LA_TRIG_EDGE, 2 * 16384)) {
            armed_us = now;
            auto_shot = false;
        }
    } else if (st.state == DM_LA_ARMED && !auto_shot && now - armed_us > LA_AUTO_MS * 1000 &&
               now - edge_us > LA_HOLD_MS * 1000) {
        auto_shot = port_la_arm(DM_LA_TRIG_NOW, 16384); /* one block: no pre-trigger needed */
    }
    /* Under the traces: the tail of the log (the sniffer's transactions with their meaning, or the
     * UART text) — it scrolls steadily instead of a per-picture decoding that flickered. */
    static char tail[200];
    char t2[200] = "";
    size_t tn = 0;
    /* the newest 3 whole lines: a line too long for one scrollback slot continues in the next
     * (DM_SB_F_CONT), the pieces are joined back so the explanation after "  = " is not lost */
    char whole[3][2 * DM_SB_LINE_MAX + 1];
    int nw = 0;
    char cur[2 * DM_SB_LINE_MAX + 1];
    size_t cn = 0;
    for (uint32_t back = 0; back < 12 && nw < 3; back++) {
        dm_sb_line_t l;
        if (!bridge_log_line(back, &l, NULL)) {
            break;
        }
        if (cn + l.len > sizeof cur - 1) {
            cn = sizeof cur - 1 - l.len; /* an overlong line: keep its head, drop its newest end */
        }
        memmove(cur + l.len, cur, cn);
        memcpy(cur, l.text, l.len);
        cn += l.len;
        cur[cn] = 0;
        if (!(l.flags & DM_SB_F_CONT)) {
            memcpy(whole[nw++], cur, cn + 1);
            cn = 0;
        }
    }
    for (int k = nw - 1; k >= 0; k--) {
        const char *one = whole[k];
        /* a sniffed line: the address and what it means ("0x77 BMP280: data -> 25.6 C …") */
        const char *eq = strstr(one, "  = ");
        char shown[40];
        if (eq && one[0] == '0' && one[1] == 'x') {
            snprintf(shown, sizeof shown, "%.4s %.34s", one, eq + 4);
        } else {
            snprintf(shown, sizeof shown, "%.34s", one);
        }
        shown[33] = 0; /* one display row */
        size_t sl = strlen(shown);
        if (tn + sl + 2 < sizeof t2) {
            if (tn) {
                t2[tn++] = '\n';
            }
            memcpy(t2 + tn, shown, sl + 1);
            tn += sl;
        }
    }
    if (strcmp(t2, tail) != 0) {
        memcpy(tail, t2, sizeof tail);
        lv_label_set_text(s_w.la_text, tail);
    }
    snprintf(info, cap, "%s  %s", k_la_span_name[s_ui.la_zoom], host ? "PC capture" : "wheel = time");
}

/* Settings: one list, the common rows (screen saver, back LEDs, rotation) and then the port's own
 * (dm_ui_set_rows). Three rows fit between the title and the hint line; the list scrolls so that the selected
 * row is in the middle where it can be (dm_ui_set_top). A click enters a row's value (`< value >`, the wheel
 * changes it), a click confirms, a long press leaves it. */
#define SET_ROW_Y 56 /* the version line needs the room: three rows, it, then the hint */
#define SET_ROW_PITCH 48
#define SET_VERSION_Y (SET_ROW_Y + SET_ROW_PITCH * (DM_SET_VISIBLE - 1) + 40 + 2) /* under the last visible row */
static const char *const k_saver_text[] = {"never", "1 min", "5 min", "10 min", "30 min"};
/* Indexed by dm_port_row_t: a row added to the enum without its label fails to build (DM_ROW_COUNT check). */
static const char *const k_row_label[] = {
    [DM_ROW_PORT] = "Port",         [DM_ROW_MODE] = "Mode",           [DM_ROW_BAUD] = "Baud",
    [DM_ROW_TIME] = "Timestamps",   [DM_ROW_IO_TYPE] = "Type",        [DM_ROW_I2C_ROLE] = "Role",
    [DM_ROW_I2C_EMU] = "Device",    [DM_ROW_VIEW] = "View",           [DM_ROW_DISP_FIT] = "Fit",
    [DM_ROW_PULLUPS] = "Pull-ups",  [DM_ROW_SAVER] = "Screen saver",  [DM_ROW_BACK_LEDS] = "Back LEDs",
    [DM_ROW_ROTATION] = "Rotation", [DM_ROW_BACKLIGHT] = "Backlight", [DM_ROW_CORNER] = "Corner radius",
    [DM_ROW_BOOT] = "Boot screen", [DM_ROW_WHEEL] = "Wheel",
};
_Static_assert(sizeof k_row_label / sizeof k_row_label[0] == DM_ROW_COUNT, "a Settings row without its label");
static const char *const k_boot_text[] = {"Menu", "Power", "Port", "Last"};

static void build_settings(void)
{
    s_w.settings = make_screen();
    s_w.set_title = make_label(s_w.settings, &s_font28, COL_ACCENT, "SETTINGS");
    lv_obj_align(s_w.set_title, LV_ALIGN_TOP_MID, 0, 10);
    for (int i = 0; i < DM_SET_ROWS_MAX; i++) {
        lv_obj_t *r = s_w.set_row[i] = make_box(s_w.settings, 20, SET_ROW_Y, 256, 40);
        lv_obj_set_style_pad_ver(r, 0, 0);
        lv_obj_set_style_pad_hor(r, 6, 0);
        lv_obj_set_style_radius(r, 14, 0);
        s_w.set_label[i] = make_label(r, &s_font20, COL_DIM, "");
        lv_obj_align(s_w.set_label[i], LV_ALIGN_LEFT_MID, 0, 0);
        s_w.set_value[i] = make_label(r, &s_font20, COL_FG, "");
        lv_obj_align(s_w.set_value[i], LV_ALIGN_RIGHT_MID, 0, 0);
    }
    /* the firmware's version: small and dim, under the last visible row, above the hint (inside the visible area) */
    s_w.set_version = make_label(s_w.settings, &s_font14, COL_DIM, esp_app_get_description()->version);
    lv_obj_align(s_w.set_version, LV_ALIGN_TOP_MID, 0, SET_VERSION_Y);
    s_w.set_hint = make_label(s_w.settings, &s_font14, COL_DIM, "");
    lv_obj_set_style_text_align(s_w.set_hint, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_align(s_w.set_hint, LV_ALIGN_BOTTOM_MID, 0, -10);
}

/* The text of a row's value v (0..dm_ui_row_count-1); the baud rate and the like come from tables. */
static const char *row_value_text(const dm_ui_t *ui, dm_port_row_t row, int v, char *buf, size_t cap)
{
    switch (row) {
    case DM_ROW_PORT:
        return v ? "Grove" : "XIAO";
    case DM_ROW_MODE:
        return dm_port_mode_name[v];
    case DM_ROW_BAUD:
        snprintf(buf, cap, "%lu", (unsigned long)dm_baud_rates[v]);
        return buf;
    case DM_ROW_TIME:
    case DM_ROW_PULLUPS:
    case DM_ROW_BACK_LEDS:
        return v ? "on" : "off";
    case DM_ROW_IO_TYPE:
        return dm_io_type_name[v];
    case DM_ROW_I2C_ROLE:
        return dm_i2c_role_name[v];
    case DM_ROW_VIEW:
        return dm_ui_view_value_name(ui, (dm_port_view_t)v);
    case DM_ROW_DISP_FIT:
        return v ? "inside" : "fill";
    case DM_ROW_I2C_EMU:
        return dm_emu_name[v];
    case DM_ROW_SAVER:
        return k_saver_text[v];
    case DM_ROW_ROTATION:
        return v ? "180\xC2\xB0" : "0\xC2\xB0";
    case DM_ROW_BACKLIGHT:
        snprintf(buf, cap, "%d %%", (v + 1) * DM_BACKLIGHT_STEP);
        return buf;
    case DM_ROW_CORNER:
        snprintf(buf, cap, "%d px", DM_CORNER_MIN + v * DM_CORNER_STEP);
        return buf;
    case DM_ROW_BOOT:
        return k_boot_text[v];
    case DM_ROW_WHEEL:
        return v ? "Inverted" : "Normal";
    }
    return "";
}

static void update_settings(void)
{
    dm_port_row_t rows[DM_SET_ROWS_MAX];
    int n = dm_ui_set_rows(&s_ui, rows);
    int sel = s_ui.port_sel >= 0 && s_ui.port_sel < n ? s_ui.port_sel : 0;
    int top = dm_ui_set_top(sel, n);
    for (int i = 0; i < DM_SET_ROWS_MAX; i++) {
        bool on = i < n && i >= top && i < top + DM_SET_VISIBLE;
        lv_obj_set_hidden(s_w.set_row[i], !on);
        if (!on) {
            continue;
        }
        bool is_sel = sel == i;
        bool edit = is_sel && s_ui.set_edit;
        char num[16], v[40];
        const char *txt;
        if (edit) {
            txt = row_value_text(&s_ui, rows[i], s_ui.set_val, num, sizeof num);
        } else if (rows[i] == DM_ROW_BAUD) {
            snprintf(num, sizeof num, "%lu", (unsigned long)current_baud()); /* also a non-preset rate */
            txt = num;
        } else {
            txt = row_value_text(&s_ui, rows[i], dm_ui_row_cur(&s_ui, rows[i]), num, sizeof num);
        }
        snprintf(v, sizeof v, edit ? "< %s >" : "%s", txt);
        lv_obj_set_pos(s_w.set_row[i], 20, SET_ROW_Y + SET_ROW_PITCH * (i - top));
        lv_label_set_text(s_w.set_label[i], k_row_label[rows[i]]);
        lv_label_set_text(s_w.set_value[i], v);
        lv_obj_set_style_text_color(s_w.set_value[i], lv_color_hex(edit ? COL_ACCENT : COL_FG), 0);
        set_selected(s_w.set_row[i], is_sel, edit ? COL_ACCENT : COL_FG);
    }
    bool port_edit = s_ui.set_edit && !dm_ui_row_is_common(rows[sel]); /* a port row applies on the click */
    lv_label_set_text(s_w.set_hint, port_edit        ? "click = apply, hold = cancel"
                                    : s_ui.set_edit ? "wheel = change, click = done"
                                                    : "click = change, hold = back");
}

/* Board summary (dm_target_rows): label / value rows between the title and the status line, all
 * clear of the rounded corners; long values scroll. */
#define BOARD_ROW_Y 42
#define BOARD_ROW_H 24
/* Positions of the pins drawing: as laid out, or turned 180 degrees about its box when the display is rotated, so
 * the board matches the Mate as it stands (the USB connector on the right, the top row of pins at the bottom).
 * Only positions move, the text stays upright. */
static int s_pins_rotated = -1;
static void layout_pins(bool rotated)
{
    s_pins_rotated = rotated;
    dm_rect_t r = dm_ui_pins_arranged((dm_rect_t){PIN_X0 + 2, PIN_EDGE_TOP, PIN_W * 7 - 4, PIN_EDGE_BOT - PIN_EDGE_TOP},
                                      rotated);
    lv_obj_set_pos(s_w.pins_outline, r.x, r.y);
    r = dm_ui_pins_arranged((dm_rect_t){PIN_X0 - 14, PIN_EDGE_TOP + 16, 16, PIN_EDGE_BOT - PIN_EDGE_TOP - 32}, rotated);
    lv_obj_set_pos(s_w.pins_usb, r.x, r.y);
    for (int k = 0; k < 14; k++) {
        for (int c = 0; c < 3; c++) {
            r = dm_ui_pins_arranged(dm_ui_pins_cell(k, c), rotated);
            lv_obj_set_pos(s_w.pin_pos[k][c], r.x, r.y);
        }
    }
    /* the supply field turns with the pins, its text stays upright */
    r = dm_ui_pins_arranged(dm_ui_pins_supply(), rotated);
    for (int k = 0; k < 2; k++) {
        cols_t cols = {{r.x + DM_PINS_SUPPLY_NUM_X, DM_PINS_SUPPLY_NUM_W}, r.x + DM_PINS_SUPPLY_UNIT_X};
        readout_place(&s_w.pin_supply[k], &s_dig14, &s_font14, r.y + k * DM_PINS_LINE, &cols);
    }
}

static void set_pin_cell(int d, const dm_nrf_pin_t *p);
static void build_board(void)
{
    s_w.board = make_screen();
    s_w.lbl_board_title = make_label(s_w.board, &s_font28, COL_ACCENT, "BOARD");
    lv_obj_align(s_w.lbl_board_title, LV_ALIGN_TOP_MID, 0, 6);
    /* Pins view: the XIAO drawn as it sits in the Mate seen from the display — USB to the left,
     * D0..D6 along the bottom edge (left to right), 5V GND 3V3 D10 D9 D8 D7 along the top. Each
     * pin is a column: name next to the board edge, then the level, the role outside. */
    s_w.pins_outline = make_box(s_w.board, PIN_X0 + 2, PIN_EDGE_TOP, PIN_W * 7 - 4, PIN_EDGE_BOT - PIN_EDGE_TOP);
    lv_obj_set_style_border_color(s_w.pins_outline, lv_color_hex(COL_GRID), 0);
    lv_obj_t *usb = make_box(s_w.board, PIN_X0 - 14, PIN_EDGE_TOP + 16, 16, PIN_EDGE_BOT - PIN_EDGE_TOP - 32);
    lv_obj_set_style_radius(usb, 3, 0);
    lv_obj_set_style_border_color(usb, lv_color_hex(COL_GRID), 0);
    s_w.pins_usb = usb;
    s_w.pins_chip = make_label(s_w.pins_outline, &s_font14, COL_DIM, "XIAO nRF52840");
    lv_obj_align(s_w.pins_chip, LV_ALIGN_CENTER, 0, 0);
    for (int k = 0; k < 14; k++) {
        for (int c = 0; c < 3; c++) {
            /* bottom: name, level, role going down; top: role, level, name going down (positions: layout_pins) */
            lv_obj_t *l = s_w.pin_pos[k][c] = make_label(s_w.board, &s_font14, c == 0 ? COL_DIM : COL_FG, "");
            lv_obj_set_width(l, PIN_W);
            lv_obj_set_style_text_align(l, LV_TEXT_ALIGN_CENTER, 0);
            lv_label_set_long_mode(l, LV_LABEL_LONG_MODE_CLIP);
        }
    }
    for (int k = 0; k < 2; k++) {
        cols_t none = {{0, 0}, 0};
        s_w.pin_supply[k] = make_readout(s_w.board, &s_dig14, &s_font14, 0, &none);
    }
    layout_pins(false);
    /* the whole arrangement at once: every pin's name and "-" placeholders until the first SWD read, so the
     * read only changes values (the 5V / GND / 3V3 value cells are the supply field) */
    static const char *const power[3] = {"5V", "GND", "3V3"};
    for (int i = 0; i < 3; i++) {
        lv_label_set_text(s_w.pin_pos[7 + i][0], power[i]);
    }
    for (int d = 0; d < DM_NRF_PINS; d++) {
        set_pin_cell(d, NULL);
    }
    for (int i = 0; i < DM_TARGET_ROWS; i++) {
        int y = BOARD_ROW_Y + BOARD_ROW_H * i;
        lv_obj_t *k = s_w.board_label[i] = make_label(s_w.board, &s_font14, COL_DIM, "");
        lv_obj_set_width(k, 44);
        lv_obj_set_style_text_align(k, LV_TEXT_ALIGN_RIGHT, 0);
        lv_obj_set_pos(k, 24, y + 2);
        /* still text: a long value ends with "…" (the whole of it: dmctl board) */
        lv_obj_t *v = s_w.board_value[i] = make_label(s_w.board, i == 0 ? &s_font20 : &s_font14, COL_FG, "");
        lv_obj_set_width(v, 204);
        lv_label_set_long_mode(v, LV_LABEL_LONG_MODE_DOTS);
        lv_obj_set_height(v, lv_font_get_line_height(i == 0 ? &s_font20 : &s_font14)); /* one line, then "…" */
        lv_obj_set_pos(v, 76, i == 0 ? y - 2 : y + 2);
    }
    s_w.lbl_board_none = make_label(s_w.board, &s_font20, COL_DIM, "no board in the XIAO socket");
    lv_obj_align(s_w.lbl_board_none, LV_ALIGN_CENTER, 0, 0);
    s_w.lbl_board_status = make_label(s_w.board, &s_font14, COL_DIM, "");
    lv_obj_align(s_w.lbl_board_status, LV_ALIGN_BOTTOM_MID, 0, -10);
}

/* Pins view: one cell per XIAO pin, level coloured (H accent, L white, unknown dim). */
static int pin_slot(int d)
{
    return d <= 6 ? d : 20 - d; /* top row: D7 → 13, D8 → 12, D9 → 11, D10 → 10 */
}

/* A pin's cells: its name, level and role; a pin not read yet (NULL) has the name and "-" placeholders. */
static void set_pin_cell(int d, const dm_nrf_pin_t *p)
{
    dm_pin_cell_t c;
    dm_nrfpins_cell(d, p, &c);
    lv_obj_t **cell = s_w.pin_pos[pin_slot(d)];
    const char *txt[3] = {c.name, c.level, c.role};
    uint32_t lc = c.level_state == 1 ? COL_ACCENT : c.level_state == 0 ? COL_FG : COL_DIM;
    lv_obj_set_style_text_color(cell[1], lv_color_hex(c.known ? lc : COL_DIM), 0);
    lv_obj_set_style_text_color(cell[2], lv_color_hex(c.known ? COL_FG : COL_DIM), 0);
    for (int i = 0; i < 3; i++) {
        if (strcmp(txt[i], lv_label_get_text(cell[i])) != 0) {
            lv_label_set_text(cell[i], txt[i]);
        }
    }
}

/* The field over 5V / GND / 3V3: the supply voltage and the current through the board's ground, as the Power
 * page's U / I; refreshed at its rate (at once when the view was just opened). */
static int64_t s_supply_us; /* when the field was last refreshed; render_page() resets it on a page / view change */
static void update_supply(void)
{
    int64_t t = esp_timer_get_time();
    if (t - s_supply_us < POWER_REFRESH_MS * 1000) {
        return;
    }
    s_supply_us = t;
    power_snapshot_t p;
    power_get(&p);
    char num[2][24], unit[2][12];
    dm_ui_pins_supply_text(p.ina_ok, p.disp_voltage_V, p.disp_current_A, num, unit);
    for (int k = 0; k < 2; k++) {
        readout_set(&s_w.pin_supply[k], num[k], unit[k]);
    }
}

static void update_pins(void)
{
    dm_nrf_pin_t pins[DM_NRF_PINS];
    uint32_t age = 0;
    bool ok = target_get_pins(pins, &age);
    for (int d = 0; d < DM_NRF_PINS; d++) {
        set_pin_cell(d, ok ? &pins[d] : NULL);
    }
    update_supply();
    target_info_t t;
    target_get(&t);
    bool none = dm_target_pins_unreadable(ok, t.state == TARGET_DONE, t.swd, t.chip);
    lv_obj_set_hidden(s_w.lbl_board_none, true); /* the hint lives in the status line: nothing over the board */
    const char *st = none ? "needs an nRF52840 on SWD" : "click = read again";
    if (strcmp(st, lv_label_get_text(s_w.lbl_board_status)) != 0) {
        lv_label_set_text(s_w.lbl_board_status, st);
    }
}

/* The board page: summary rows and the probe state, or the pins. LVGL lock held. */
static void update_board(void)
{
    bool pins = s_ui.board_view == DM_BOARD_VIEW_PINS;
    lv_label_set_text(s_w.lbl_board_title, pins ? "PINS" : "BOARD");
    for (int i = 0; i < DM_TARGET_ROWS; i++) {
        lv_obj_set_hidden(s_w.board_label[i], pins);
        lv_obj_set_hidden(s_w.board_value[i], pins);
    }
    for (int k = 0; k < 14; k++) {
        for (int c = 0; c < 3; c++) {
            bool supply = k >= 7 && k <= 9 && c > 0; /* the supply field's cells: its own labels */
            lv_obj_set_hidden(s_w.pin_pos[k][c], !pins || supply);
        }
    }
    for (int k = 0; k < 2; k++) {
        readout_show(&s_w.pin_supply[k], pins);
    }
    lv_obj_set_hidden(s_w.pins_outline, !pins);
    lv_obj_set_hidden(s_w.pins_usb, !pins);
    if (pins && s_pins_rotated != (s_ui.rotation == 1)) {
        layout_pins(s_ui.rotation == 1); /* the display was turned: the arrangement turns with it */
    }
    lv_obj_set_hidden(s_w.lbl_board_title, pins); /* the drawing needs the height */
    if (pins) {
        update_pins();
        return;
    }
    lv_label_set_text(s_w.lbl_board_none, "no board in the XIAO socket");
    target_info_t t;
    target_get(&t);
    dm_target_desc_t d = {
        .chip = t.chip,
        .uart_chip = t.uart_chip,
        .firmware = t.firmware,
        .uart_firmware = t.uart_firmware,
        .bootloader = t.bootloader,
        .uart_bootloader = t.uart_bootloader,
        .present = t.present,
        .probed = t.state == TARGET_DONE,
        .swd = t.swd,
        .idcode = t.idcode,
        .cpuid = t.cpuid,
        .deviceid = {t.deviceid[0], t.deviceid[1]},
    };
    static dm_target_row_t rows[DM_TARGET_ROWS];
    int n = dm_target_rows(&d, rows);
    for (int i = 0; i < DM_TARGET_ROWS; i++) {
        const char *k = i < n ? rows[i].label : "", *v = i < n ? rows[i].value : "";
        if (strcmp(k, lv_label_get_text(s_w.board_label[i])) != 0) {
            lv_label_set_text(s_w.board_label[i], k);
        }
        if (strcmp(v, lv_label_get_text(s_w.board_value[i])) != 0) {
            lv_label_set_text(s_w.board_value[i], v);
        }
    }
    lv_obj_set_hidden(s_w.lbl_board_none, n > 0);
    char st[64];
    switch (t.state) {
    case TARGET_PROBING:
        snprintf(st, sizeof st, "probing over SWD...");
        break;
    case TARGET_BUSY:
        snprintf(st, sizeof st, "SWD in use by the host, retrying");
        break;
    case TARGET_DONE:
        snprintf(st, sizeof st, "click = probe again"); /* narrow: the bottom corners are rounded */
        break;
    default:
        snprintf(st, sizeof st, "click = probe");
        break;
    }
    if (strcmp(st, lv_label_get_text(s_w.lbl_board_status)) != 0) {
        lv_label_set_text(s_w.lbl_board_status, st);
    }
}

static void build_power(void)
{
    s_w.power = make_screen();
    s_w.lbl_power_view = make_label(s_w.power, &s_font14, COL_POWER, "");
    lv_obj_align(s_w.lbl_power_view, LV_ALIGN_TOP_MID, 0, 8);
    /* The readouts: up to four rows, placed by power_layout() when the view changes. */
    for (int i = 0; i < POWER_ROWS; i++) {
        s_w.pro[i] = make_readout(s_w.power, &s_dig48, &s_font48, 41 + 50 * i, &k_cols_power48);
    }
    s_w.lbl_power_err = make_label(s_w.power, &s_font28, COL_FG, "INA228\nerror");
    lv_obj_set_style_text_align(s_w.lbl_power_err, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_align(s_w.lbl_power_err, LV_ALIGN_CENTER, 0, 4);
    lv_obj_set_hidden(s_w.lbl_power_err, true);
    s_w.lbl_power_status = make_label(s_w.power, &s_font14, COL_DIM, "");
    lv_obj_align(s_w.lbl_power_status, LV_ALIGN_BOTTOM_MID, 0, -8);
    s_w.lbl_power_tag = make_label(s_w.power, &s_font14, COL_ACCENT, ""); /* HOLD / RUN / STOP beside the status */
    lv_obj_set_hidden(s_w.lbl_power_tag, true);
    s_w.lbl_stats_hint = make_label(s_w.power, &s_font14, COL_DIM, ""); /* what a click does to the window */
    lv_obj_align(s_w.lbl_stats_hint, LV_ALIGN_BOTTOM_MID, 0, -8 - lv_font_get_line_height(&s_font14) - 6);

    s_w.lbl_stats_keys = make_label(s_w.power, &s_font20, COL_DIM, "U\nI\nI avg\nI max\nQ\nE\ntime");
    lv_obj_set_pos(s_w.lbl_stats_keys, 52, 34);
    s_w.lbl_stats_vals = make_label(s_w.power, &s_dig20, COL_FG, "");
    lv_obj_set_width(s_w.lbl_stats_vals, 150);
    lv_obj_set_style_text_align(s_w.lbl_stats_vals, LV_TEXT_ALIGN_RIGHT, 0);
    lv_obj_set_pos(s_w.lbl_stats_vals, DISP_HRES - 52 - 150, 34);

    /* Graph view: a canvas redrawn from the decimated history + decade labels. */
    /* Internal RAM: a PSRAM canvas slowed the sampler on the other core by ~10 % (shared
     * flash/PSRAM cache bus, measured); PSRAM only as a fallback. */
    s_graph_buf = heap_caps_malloc(GRAPH_W * GRAPH_H * sizeof(uint16_t), MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT);
    if (!s_graph_buf) {
        s_graph_buf = heap_caps_malloc(GRAPH_W * GRAPH_H * sizeof(uint16_t), MALLOC_CAP_SPIRAM);
    }
    s_w.graph = lv_canvas_create(s_w.power);
    lv_canvas_set_buffer(s_w.graph, s_graph_buf, GRAPH_W, GRAPH_H, LV_COLOR_FORMAT_RGB565);
    lv_obj_set_pos(s_w.graph, GRAPH_X, GRAPH_Y);
    s_w.lbl_graph_top = make_label(s_w.power, &s_font14, COL_DIM, "");
    lv_obj_set_pos(s_w.lbl_graph_top, GRAPH_X + 2, GRAPH_Y - 18);
    s_w.lbl_graph_bottom = make_label(s_w.power, &s_font14, COL_DIM, "");
    lv_obj_set_pos(s_w.lbl_graph_bottom, GRAPH_X + 2, GRAPH_Y + GRAPH_H + 2);
}

static void graph_vline(int x, int y0, int y1, uint16_t c)
{
    for (int y = y0; y <= y1; y++) {
        s_graph_buf[y * GRAPH_W + x] = c;
    }
}

/* Redraw the graph: per column a min..max envelope and the mean; log Y axis with an auto range
 * in whole decades, a grid line per decade. Newest data at the right edge. */
static void update_graph(void)
{
    static dm_chart_col_t cols[GRAPH_W];
    if (!s_graph_buf) {
        return;
    }
    size_t n = power_chart_copy(s_ui.chart_tb, cols, GRAPH_W);
    int lo, hi;
    /* Floor 1 µA: the numbers show ≤ 1 µA as 0, the noise around zero must not fill the plot. */
    dm_chart_autoscale(cols, n, 1e-6, 2, &lo, &hi);

    const uint16_t bg = lv_color_to_u16(lv_color_hex(COL_BG));
    const uint16_t grid = lv_color_to_u16(lv_color_hex(COL_GRID));
    const uint16_t env = lv_color_to_u16(lv_color_hex(COL_ENVELOPE));
    const uint16_t mean = lv_color_to_u16(lv_color_hex(COL_MEAN));
    for (int k = 0; k < GRAPH_W * GRAPH_H; k++) {
        s_graph_buf[k] = bg;
    }
    for (int d = lo; d <= hi; d++) {
        int y = dm_chart_y(pow(10, d), lo, hi, GRAPH_H);
        for (int x = 0; x < GRAPH_W; x += 2) {
            s_graph_buf[y * GRAPH_W + x] = grid;
        }
    }
    int x0 = GRAPH_W - (int)n;
    int prev = -1; /* mean y of the previous column, -1 after a gap */
    for (size_t i = 0; i < n; i++) {
        if (isnan(cols[i].min_A)) {
            prev = -1;
            continue;
        }
        int x = x0 + (int)i;
        graph_vline(x, dm_chart_y(cols[i].max_A, lo, hi, GRAPH_H), dm_chart_y(cols[i].min_A, lo, hi, GRAPH_H), env);
        int y = dm_chart_y(cols[i].mean_A, lo, hi, GRAPH_H);
        /* connected mean line: join to the previous column's mean */
        graph_vline(x, prev < 0 ? y : (prev < y ? prev : y), prev < 0 ? y : (prev > y ? prev : y), mean);
        prev = y;
    }
    lv_obj_invalidate(s_w.graph);

    char buf[16];
    dm_chart_decade_label(hi, buf, sizeof buf);
    lv_label_set_text(s_w.lbl_graph_top, buf);
    dm_chart_decade_label(lo, buf, sizeof buf);
    lv_label_set_text(s_w.lbl_graph_bottom, buf);
}

/* The rows of the power table per view: 48 px U / I / P, 28 px low-power rows (four), or the graph's
 * two side-by-side pairs above the plot. Re-placed only when the wheel changes the view. */
static void power_layout(int view)
{
    switch (view) {
    case 1: /* low power: U, mA, µA, W */
        for (int i = 0; i < POWER_ROWS; i++) {
            readout_place(&s_w.pro[i], &s_dig28, &s_font28, 60 + 33 * i, &k_cols_power28);
        }
        break;
    case DM_POWER_VIEW_GRAPH:
        /* under the "POWER graph" title (font 14 at y 8), above the decade label at y 58 */
        readout_place(&s_w.pro[0], &s_dig20, &s_font20, 26, &k_cols_graph_l);
        readout_place(&s_w.pro[1], &s_dig20, &s_font20, 26, &k_cols_graph_r);
        for (int i = 2; i < POWER_ROWS; i++) {
            readout_show(&s_w.pro[i], false);
        }
        break;
    default: /* U / I / P, and the statistics view (which hides the rows) */
        for (int i = 0; i < POWER_ROWS; i++) {
            readout_place(&s_w.pro[i], &s_dig48, &s_font48, 41 + 50 * i, &k_cols_power48);
        }
        break;
    }
}

/* The Power page's HOLD: s_shown is what the readout shows now (live or the copy), s_hold keeps the copy. */
static dm_hold_t s_hold;
static dm_readout_t s_shown;

/* The tag beside the status line: HOLD on the frozen U/I/P and low-power views, RUN / STOP of the statistics' window. */
static const char *power_tag(void)
{
    if (s_ui.power_view == DM_POWER_VIEW_STATS) {
        return s_ui.stats_stopped ? "STOP" : "RUN";
    }
    return s_ui.power_hold && (s_ui.power_view == 0 || s_ui.power_view == 1) ? "HOLD" : NULL;
}

/* The status text and its tag side by side, the pair centred; the status alone stays at the bottom middle. */
static void power_status_show(const char *status, const char *tag)
{
    static char last[2][192];
    char now[2][192];
    snprintf(now[0], sizeof now[0], "%s", status);
    snprintf(now[1], sizeof now[1], "%s", tag ? tag : "");
    if (memcmp(last, now, sizeof last) == 0) {
        return;
    }
    memcpy(last, now, sizeof last);
    lv_label_set_text(s_w.lbl_power_status, status);
    lv_obj_set_hidden(s_w.lbl_power_tag, !tag);
    if (!tag) {
        lv_obj_align(s_w.lbl_power_status, LV_ALIGN_BOTTOM_MID, 0, -8);
        return;
    }
    lv_label_set_text(s_w.lbl_power_tag, tag);
    lv_obj_update_layout(s_w.power);
    int sw = lv_obj_get_width(s_w.lbl_power_status), tw = lv_obj_get_width(s_w.lbl_power_tag);
    int x = (DISP_HRES - (sw + POWER_TAG_GAP + tw)) / 2;
    lv_obj_align(s_w.lbl_power_status, LV_ALIGN_BOTTOM_LEFT, x, -8);
    lv_obj_align(s_w.lbl_power_tag, LV_ALIGN_BOTTOM_LEFT, x + sw + POWER_TAG_GAP, -8);
}

/* Live measurement values: the Power page (per view) and the tiles in the menu. Called every UI_TICK_MS. */
static void update_power(bool force)
{
    static int64_t last_us;
    static int s_layout_view = -1;
    int64_t t = esp_timer_get_time();
    if (s_ui.page != DM_PAGE_POWER && s_ui.page != DM_PAGE_MENU) {
        return;
    }
    if (!force && t - last_us < POWER_REFRESH_MS * 1000) {
        return; /* readability: values on the display update 2× per second like a multimeter */
    }
    last_us = t;
    power_snapshot_t p;
    power_get(&p);
    char buf[192];

    /* HOLD shows the copy taken at the click instead of the live readout (only the display is frozen) */
    dm_readout_t live = {p.current_A, p.disp_voltage_V, p.disp_current_A, p.disp_power_W};
    s_shown = dm_hold_apply(&s_hold, s_ui.page == DM_PAGE_POWER && s_ui.power_hold, &live);
    p.current_A = s_shown.current_A;
    p.disp_voltage_V = s_shown.voltage_V;
    p.disp_current_A = s_shown.disp_current_A;
    p.disp_power_W = s_shown.power_W;

    if (s_ui.page == DM_PAGE_MENU) {
        if (p.ina_ok) {
            readout_value(&s_w.tile_power_vals[0], p.disp_voltage_V, "V");
            readout_value(&s_w.tile_power_vals[1], p.disp_current_A, "A");
            readout_value(&s_w.tile_power_vals[2], p.disp_power_W, "W");
        }
        for (int i = 0; i < TILE_ROWS; i++) {
            readout_show(&s_w.tile_power_vals[i], p.ina_ok);
        }
        lv_obj_set_hidden(s_w.menu_power_info, p.ina_ok);
        return;
    }

    if (s_layout_view != (int)s_ui.power_view) {
        s_layout_view = (int)s_ui.power_view;
        power_layout(s_layout_view); /* the view's rows: font, columns and y (the wheel changes the view) */
    }
    bool graph = s_ui.power_view == DM_POWER_VIEW_GRAPH;
    bool stats = s_ui.power_view == DM_POWER_VIEW_STATS;
    lv_obj_set_hidden(s_w.graph, !graph);
    lv_obj_set_hidden(s_w.lbl_graph_top, !graph);
    lv_obj_set_hidden(s_w.lbl_graph_bottom, !graph);
    lv_obj_set_hidden(s_w.lbl_stats_keys, !stats);
    lv_obj_set_hidden(s_w.lbl_stats_hint, !stats);
    lv_obj_set_hidden(s_w.lbl_stats_vals, !stats || !p.ina_ok);

    /* One row per value; the columns never move, so a value that gains a digit only extends left. */
    int rows = 0;
    if (p.ina_ok && !stats) {
        if (graph) { /* the current and the voltage side by side above the plot */
            readout_value(&s_w.pro[0], p.disp_current_A, "A");
            readout_value(&s_w.pro[1], p.disp_voltage_V, "V");
            rows = 2;
        } else if (s_ui.power_view == 1) { /* current in both mA and µA at fixed resolution (like stock) */
            char n[24];
            readout_value(&s_w.pro[0], p.disp_voltage_V, "V");
            snprintf(n, sizeof n, "%.3f", p.disp_current_A * 1e3);
            readout_set(&s_w.pro[1], n, "mA");
            snprintf(n, sizeof n, "%.0f", p.disp_current_A * 1e6); /* the µA range is ±20 µA noisy: no decimals */
            readout_set(&s_w.pro[2], n, "µA");
            readout_value(&s_w.pro[3], p.disp_power_W, "W");
            rows = POWER_ROWS;
        } else {
            readout_value(&s_w.pro[0], p.disp_voltage_V, "V");
            readout_value(&s_w.pro[1], p.disp_current_A, "A");
            readout_value(&s_w.pro[2], p.disp_power_W, "W");
            rows = 3;
        }
    }
    for (int i = 0; i < POWER_ROWS; i++) {
        readout_show(&s_w.pro[i], i < rows);
        readout_color(&s_w.pro[i], COL_FG);
    }
    if (rows && p.current_A > 1.0) { /* over 1 A in red (a short, an overload) */
        readout_color(&s_w.pro[graph ? 0 : 1], 0xFF0000);
        if (s_ui.power_view == 1) {
            readout_color(&s_w.pro[2], 0xFF0000);
        }
    }
    lv_obj_set_hidden(s_w.lbl_power_err, p.ina_ok);
    if (stats) {
        /* Statistics: aligned table; "I avg" = charge / time, the number that matters for battery life. */
        char u[16], i_b[16], mx[16], avg[16], q[16], e[16], t[12];
        bool any = p.stats.started;
        dm_fmt_si(u, sizeof u, p.disp_voltage_V, "V");
        dm_fmt_si(i_b, sizeof i_b, p.disp_current_A, "A");
        dm_fmt_si(mx, sizeof mx, any ? p.stats.max_A : 0, "A");
        dm_fmt_si(avg, sizeof avg, dm_stats_mean_A(&p.stats), "A");
        dm_fmt_si(q, sizeof q, p.stats.charge_Ah, "Ah");
        dm_fmt_si(e, sizeof e, p.stats.energy_Wh, "Wh");
        dm_fmt_hms(t, sizeof t, dm_stats_elapsed_s(&p.stats, p.now_us));
        snprintf(buf, sizeof buf, "%s\n%s\n%s\n%s\n%s\n%s\n%s", u, i_b, avg, mx, q, e, t);
        lv_label_set_text(s_w.lbl_stats_vals, buf);
    }
    bool stuck = dm_range_stuck_hint(p.range, p.current_A);
    lv_obj_set_style_text_color(s_w.lbl_power_status, lv_color_hex(stuck ? COL_WARN : COL_DIM), 0);
    /* The HW range stays in mA after a load above ~7.4 mA; µA readings are ~±20 µA noisy there
     * until the target is unplugged (see dm_range_stuck_hint). The graph keeps its time base. */
    if (graph) {
        double secs = power_chart_bin_us(s_ui.chart_tb) * (double)GRAPH_W / 1e6;
        snprintf(buf, sizeof buf, "%s   %.4g s",
                 stuck ? "mA stuck ±20 µA" : p.range <= DM_RANGE_INVALID ? k_range_name[p.range] : "", secs);
    } else if (stuck) {
        snprintf(buf, sizeof buf, "mA range stuck · µA ±20 µA");
    } else {
        snprintf(buf, sizeof buf, "%s%s", p.range <= DM_RANGE_INVALID ? k_range_name[p.range] : "",
                 p.calib_ok ? "" : "   NO CAL!");
    }
    power_status_show(buf, power_tag());
    const char *hint = !stats                 ? ""
                       : s_ui.stats_stopped ? "click = new"
                       : p.stats.started    ? "click = stop"
                                            : "click = start";
    if (strcmp(hint, lv_label_get_text(s_w.lbl_stats_hint)) != 0) {
        lv_label_set_text(s_w.lbl_stats_hint, hint);
    }
}

/*
 * Rounded-corner mask on the top layer (above all screens): a rounded rectangle R larger
 * on each side, radius 2R and a black border of width R → the inner edge of the border is the display rectangle
 * with radius R, everything outside it (the corners) is black. One object, no per-screen code.
 */
static void build_corner_mask(void)
{
    if (s_corner_mask) {
        lv_obj_delete(s_corner_mask);
    }
    int r = s_corner_r;
    lv_obj_t *m = s_corner_mask = lv_obj_create(lv_layer_top());
    lv_obj_set_pos(m, -r, -r);
    lv_obj_set_size(m, DISP_HRES + 2 * r, DISP_VRES + 2 * r);
    lv_obj_set_style_radius(m, 2 * r, 0);
    lv_obj_set_style_bg_opa(m, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_width(m, r, 0);
    lv_obj_set_style_border_color(m, lv_color_hex(COL_BG), 0);
    lv_obj_set_style_pad_all(m, 0, 0);
    lv_obj_set_clickable(m, false);
    lv_obj_set_scrollable(m, false);
}

/*
 * Calibration pattern (dmctl pattern R [inset]): a rounded frame of radius R offset by inset,
 * with a colored marker on the arc of each corner (LH red, PH green, LD blue, PD white) and a label.
 * It sits on the top layer above the corner mask so the mask does not hide it.
 */
static void show_pattern(int r, int inset)
{
    if (s_pattern) {
        lv_obj_delete(s_pattern);
        s_pattern = NULL;
    }
    if (r <= 0) {
        return;
    }
    s_pat_r = r;
    s_pat_inset = inset;
    lv_obj_t *p = s_pattern = lv_obj_create(lv_layer_top());
    lv_obj_set_pos(p, 0, 0);
    lv_obj_set_size(p, DISP_HRES, DISP_VRES);
    lv_obj_set_style_bg_color(p, lv_color_hex(COL_BG), 0);
    lv_obj_set_style_bg_opa(p, s_edit_pat ? LV_OPA_TRANSP : LV_OPA_COVER, 0);
    lv_obj_set_style_border_width(p, 0, 0);
    lv_obj_set_style_radius(p, 0, 0);
    lv_obj_set_style_pad_all(p, 0, 0);
    lv_obj_set_scrollable(p, false);

    lv_obj_t *f = lv_obj_create(p);
    lv_obj_set_pos(f, inset, inset);
    lv_obj_set_size(f, DISP_HRES - 2 * inset, DISP_VRES - 2 * inset);
    lv_obj_set_style_bg_opa(f, LV_OPA_TRANSP, 0);
    lv_obj_set_style_border_color(f, lv_color_hex(0xFF0000), 0);
    lv_obj_set_style_border_width(f, 2, 0);
    lv_obj_set_style_radius(f, r, 0);

    static const uint32_t col[4] = {0xFF0000, 0x00FF00, 0x0000FF, 0xFFFFFF};
    int d = inset + r - (r * 707) / 1000; /* arc point on the corner diagonal */
    for (int i = 0; i < 4; i++) {
        lv_obj_t *c = lv_obj_create(p);
        lv_obj_set_size(c, 8, 8);
        lv_obj_set_style_bg_color(c, lv_color_hex(col[i]), 0);
        lv_obj_set_style_border_width(c, 0, 0);
        lv_obj_set_style_radius(c, 0, 0);
        lv_obj_set_pos(c, (i & 1) ? DISP_HRES - d - 8 : d, (i & 2) ? DISP_VRES - d - 8 : d);
    }
    if (s_edit_pat) {
        return;
    }
    char buf[48];
    snprintf(buf, sizeof buf, "R=%d inset=%d", r, inset);
    lv_obj_t *l = make_label(p, &s_font28, COL_FG, buf);
    lv_obj_center(l);
    lv_obj_t *h = make_label(p, &s_font14, COL_DIM, "wheel = radius\nclick = save, hold = cancel");
    lv_obj_set_style_text_align(h, LV_TEXT_ALIGN_CENTER, 0);
    lv_obj_align(h, LV_ALIGN_CENTER, 0, 36);
}

/* Boot splash: a current trace that draws itself (quiescent current with bursts, what the Mate
 * measures), the name, the three functions in their colours and the version (the enclosure's
 * cut-out frames it). The calibration frame is `dmctl pattern`. */
#define SPLASH_TRACE_N 49
static lv_point_precise_t s_trace[SPLASH_TRACE_N];
static lv_obj_t *s_trace_line;

static void splash_trace_anim(void *var, int32_t n)
{
    (void)var;
    lv_line_set_points(s_trace_line, s_trace, (uint32_t)(n < 2 ? 2 : n));
}

static lv_obj_t *build_splash(void)
{
    lv_obj_t *scr = make_screen();

    /* Trace: 200 px wide, a low baseline with three bursts (sharp rise, quick decay). */
    static const int8_t shape[SPLASH_TRACE_N] = {
        0, 0, 1, 0, 0, 0, 1, 0, 30, 26, 14, 6, 2, 1, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 42,
        36, 20, 9, 3, 1, 0, 0, 1, 0, 0, 1, 0, 0, 22, 18, 10, 4, 1, 0, 0, 1, 0, 0, 0,
    };
    for (int i = 0; i < SPLASH_TRACE_N; i++) {
        s_trace[i].x = (lv_value_precise_t)(i * 200 / (SPLASH_TRACE_N - 1));
        s_trace[i].y = (lv_value_precise_t)(44 - shape[i]);
    }
    s_trace_line = lv_line_create(scr);
    lv_line_set_points(s_trace_line, s_trace, 2);
    lv_obj_set_style_line_color(s_trace_line, lv_color_hex(COL_POWER), 0);
    lv_obj_set_style_line_width(s_trace_line, 3, 0);
    lv_obj_set_style_line_rounded(s_trace_line, true, 0);
    lv_obj_set_pos(s_trace_line, (DISP_HRES - 200) / 2, 34);

    lv_anim_t a;
    lv_anim_init(&a);
    lv_anim_set_var(&a, s_trace_line);
    lv_anim_set_exec_cb(&a, splash_trace_anim);
    lv_anim_set_values(&a, 2, SPLASH_TRACE_N);
    lv_anim_set_duration(&a, SPLASH_MS * 6 / 10);
    lv_anim_set_path_cb(&a, lv_anim_path_ease_out);
    lv_anim_start(&a);

    lv_obj_t *small = make_label(scr, &s_font20, COL_DIM, "TTH");
    lv_obj_align(small, LV_ALIGN_CENTER, 0, -8);
    lv_obj_t *name = make_label(scr, &s_font28, COL_FG, "Debug Mate");
    lv_obj_align(name, LV_ALIGN_CENTER, 0, 20);

    lv_obj_t *fn = make_label(scr, &s_font14, COL_FG, "");
    lv_label_set_recolor(fn, true);
    lv_label_set_text_fmt(fn, "#%06lx UART#  #%06lx POWER#  #%06lx SWD#", (unsigned long)COL_UART,
                          (unsigned long)COL_POWER, (unsigned long)COL_ACCENT);
    lv_obj_align(fn, LV_ALIGN_CENTER, 0, 52);

    lv_obj_t *ver = make_label(scr, &s_font14, 0x5A636E, esp_app_get_description()->version);
    lv_obj_align(ver, LV_ALIGN_BOTTOM_MID, 0, -24);
    return scr;
}

/* ── updates ───────────────────────────────────────────────────────── */

/* Menu UART tile: target, baud and RX / TX traffic "LEDs" (lit while bytes flow). LVGL lock held. */
static void update_menu_uart(bool force)
{
    static dm_activity_t rx, tx;
    static int shown = -1;
    bridge_stats_t st;
    bridge_get_stats(&st);
    uint32_t now = (uint32_t)(esp_timer_get_time() / 1000);
    int state = dm_activity_update(&rx, st.rx_bytes, now) | dm_activity_update(&tx, st.tx_bytes, now) << 1;
    target_info_t t;
    target_get(&t);
    char board[32];
    size_t cn = strcspn(t.chip, ","); /* the bubble has room for the package code: nRF52840-QIAA */
    if (cn) {
        snprintf(board, sizeof board, "%.*s", (int)cn, t.chip);
    } else {
        dm_target_short(t.chip, t.uart_chip, t.present, board, sizeof board);
    }
    if (!board[0]) {
        snprintf(board, sizeof board, "no board");
    } else if (strcmp(board, "board") == 0 && t.state == TARGET_DONE && !t.swd) {
        snprintf(board, sizeof board, "board, no SWD"); /* e.g. an ESP XIAO; it can say FW-ID on the UART */
    }
    if (strcmp(board, lv_label_get_text(s_w.menu_board)) != 0) {
        lv_label_set_text(s_w.menu_board, board);
        lv_obj_set_style_text_color(s_w.menu_board, lv_color_hex(strcmp(board, "no board") ? COL_FG : COL_DIM), 0);
    }
    const char *fw = t.firmware[0] ? t.firmware : t.uart_firmware;
    if (strcmp(fw, lv_label_get_text(s_w.menu_fw)) != 0) {
        lv_label_set_text(s_w.menu_fw, fw);
    }
    /* "1024 KB flash, 256 KB RAM" (the chip after its first ','); the bootloader is on the BOARD page */
    const char *m = strchr(t.chip, ',');
    char mem[64];
    snprintf(mem, sizeof mem, "%s", m ? m + 2 : "");
    if (strcmp(mem, lv_label_get_text(s_w.menu_mem)) != 0) {
        lv_label_set_text(s_w.menu_mem, mem);
    }
    if (!force && state == shown && s_ui.port_mode == DM_PORT_UART) {
        return; /* UART: only the RX / TX lights change; I2C / IO readings: every tick */
    }
    shown = state;
    char buf[96];
    if (strcmp(lv_label_get_text(s_w.tile_port_title), dm_port_mode_name[s_ui.port_mode]) != 0) {
        lv_label_set_text(s_w.tile_port_title, dm_port_mode_name[s_ui.port_mode]); /* set_text always invalidates */
    }
    if (s_ui.port_mode == DM_PORT_UART) {
        snprintf(buf, sizeof buf, "%s\n%lu\n#%06lx RX#  #%06lx TX#", target_name(), (unsigned long)current_baud(),
                 (unsigned long)((state & 1) ? COL_UART : COL_GRID),
                 (unsigned long)((state & 2) ? COL_ACCENT : COL_GRID));
    } else {
        char line[24];
        port_tile_text(line, sizeof line);
        snprintf(buf, sizeof buf, "%s\n%s", target_name(), line);
    }
    if (strcmp(buf, lv_label_get_text(s_w.menu_uart_info)) != 0) {
        lv_label_set_text(s_w.menu_uart_info, buf);
    }
}

/* Menu PC status line (dm_pcbar.h, the pictograms in docs/USAGE.md): the serial port open on the
 * PC, what its vendor requests did in the last 3 s, an update's progress, the sample stream, a
 * debugger on the SWD probe with its throughput. LVGL lock held. */
static void update_menu_icons(void)
{
    static const dm_pcbar_style_t style = {
        .usb = LV_SYMBOL_USB,
        .stream = LV_SYMBOL_UPLOAD,
        .swd = LV_SYMBOL_SETTINGS,
        .act = {
            [DM_PCACT_POLL] = LV_SYMBOL_REFRESH,
            [DM_PCACT_SCREEN] = LV_SYMBOL_EYE_OPEN,
            [DM_PCACT_LOG] = LV_SYMBOL_LIST,
            [DM_PCACT_TYPE] = LV_SYMBOL_KEYBOARD,
            [DM_PCACT_SET] = LV_SYMBOL_EDIT,
            [DM_PCACT_BUS] = LV_SYMBOL_SHUFFLE,
            [DM_PCACT_LA] = LV_SYMBOL_VIDEO,
            [DM_PCACT_BOARD] = LV_SYMBOL_DRIVE,
            [DM_PCACT_OTA] = LV_SYMBOL_DOWNLOAD,
            [DM_PCACT_CRASH] = LV_SYMBOL_WARNING,
        },
        .c_usb = COL_UART,
        .c_stream = COL_POWER,
        .c_swd = COL_ACCENT,
        .c_act = {
            [DM_PCACT_POLL] = COL_DIM,
            [DM_PCACT_SCREEN] = COL_FG,
            [DM_PCACT_LOG] = COL_UART,
            [DM_PCACT_TYPE] = COL_UART,
            [DM_PCACT_SET] = COL_FG,
            [DM_PCACT_BUS] = COL_UART,
            [DM_PCACT_LA] = COL_UART,
            [DM_PCACT_BOARD] = COL_ACCENT,
            [DM_PCACT_OTA] = COL_FG,
            [DM_PCACT_CRASH] = COL_WARN,
        },
    };
    static dm_rate_t swd_rate;
    bridge_stats_t st;
    bridge_get_stats(&st);
    uint32_t now_ms = (uint32_t)(esp_timer_get_time() / 1000);
    dm_pcbar_t s = {
        .cdc_open = st.usb_connected,
        .acts = remote_activities(),
        .ota_percent = ota_percent(),
        .stream = stream_enabled(),
        .swd = dap_host_active(),
        .swd_bps = dm_rate_step(&swd_rate, now_ms, dap_bytes()),
    };
    char buf[256];
    dm_pcbar_text(&s, &style, buf, sizeof buf);
    if (strcmp(buf, lv_label_get_text(s_w.menu_icons)) != 0) {
        lv_label_set_text(s_w.menu_icons, buf);
        lv_obj_set_hidden(s_w.menu_icons, !buf[0]); /* hidden: no gap after the client's icon */
    }
    /* who the client is (dm_client.h): its icon before the pictograms while its heartbeat is fresh */
    static dm_client_icon_t shown = DM_CLIENT_ICON_NONE;
    dm_client_icon_t icon = dm_client_icon(remote_client());
    if (icon != shown) {
        shown = icon;
        const char *const *rows = dm_client_icon_rows(icon);
        if (rows) {
            lv_color_t ink = lv_color_hex(icon == DM_CLIENT_ICON_ANDROID ? COL_ACCENT : COL_POWER);
            lv_canvas_fill_bg(s_w.menu_client, lv_color_hex(COL_BG), LV_OPA_COVER);
            for (int y = 0; y < DM_CLIENT_ICON_SIZE; y++) {
                for (int x = 0; x < DM_CLIENT_ICON_SIZE; x++) {
                    if (rows[y][x] == '#') {
                        lv_canvas_set_px(s_w.menu_client, x, y, ink, LV_OPA_COVER);
                    }
                }
            }
        }
        lv_obj_set_hidden(s_w.menu_client, !rows);
    }
}

static lv_obj_t *s_preview; /* splash shown by `dmctl view splash`, replaced by the next render() */

static void render_page(void);

/* The Corner radius row: the mask follows the value at once and the frame is shown while it is edited. */
static void sync_corner(void)
{
    if (s_corner_r != s_ui.corner_r) {
        s_corner_r = s_ui.corner_r;
        build_corner_mask();
    }
    if (dm_ui_editing_corner(&s_ui)) {
        if (!s_pattern || !s_edit_pat || s_pat_r != s_corner_r) {
            s_edit_pat = true;
            show_pattern(s_corner_r, 0);
        }
    } else if (s_edit_pat) {
        show_pattern(0, 0);
        s_edit_pat = false;
    }
}

static void render(void)
{
    render_page();
    sync_corner();
    if (s_corner_mask) { /* the display view passes the board's picture through as it is, corners too */
        lv_obj_set_hidden(s_corner_mask, display_view());
    }
    if (s_preview && lv_screen_active() != s_preview) {
        lv_obj_delete(s_preview);
        s_preview = NULL;
    }
}

static void render_page(void)
{
    switch (s_ui.page) {
    case DM_PAGE_MENU:
        set_selected(s_w.tile_uart, s_ui.menu_sel == DM_MENU_PORT, COL_UART);
        set_selected(s_w.tile_power, s_ui.menu_sel == DM_MENU_POWER, COL_POWER);
        set_selected(s_w.board_box, s_ui.menu_sel == DM_MENU_BOARD, COL_ACCENT);
        update_menu_uart(true);
        lv_screen_load(s_w.menu);
        break;
    case DM_PAGE_PORT:
    {
        bool uart = port_shows_log(); /* the UART log, the raw I2C transactions: the scrollback */
        bool logic = s_ui.port_view == DM_VIEW_LOGIC;
        bool disp = display_view();
        lv_obj_set_hidden(s_w.disp_cv, !disp);
        lv_obj_set_hidden(s_w.disp_text, !disp || dispview_have_frame());
        lv_obj_set_hidden(s_w.lbl_uart_title, disp);
        lv_obj_set_hidden(s_w.lbl_uart_info, disp);
        lv_obj_set_hidden(s_w.monitor, !(s_ui.port_live && uart && !disp));
        lv_obj_set_hidden(s_w.port_live, !(s_ui.port_live && !uart && !logic && !disp));
        lv_obj_set_hidden(s_w.la_cv, !(s_ui.port_live && logic));
        lv_obj_set_hidden(s_w.la_text, !(s_ui.port_live && logic));
        lv_obj_set_hidden(s_w.la_names[0], !(s_ui.port_live && logic));
        lv_obj_set_hidden(s_w.la_names[1], !(s_ui.port_live && logic));
        lv_label_set_text(s_w.lbl_uart_title, dm_port_mode_name[s_ui.port_mode]);
    }
        if (s_ui.port_live) {
            update_uart_monitor();
            lv_screen_load(s_w.uart);
        } else {
            update_settings();
            lv_screen_load(s_w.settings);
        }
        break;
    case DM_PAGE_POWER:
        lv_label_set_text(s_w.lbl_power_view, k_power_views[s_ui.power_view]);
        lv_obj_align(s_w.lbl_power_view, LV_ALIGN_TOP_MID, 0, 8);
        lv_screen_load(s_w.power);
        break;
    case DM_PAGE_BOARD:
        s_supply_us = 0; /* the supply field is current on the first frame */
        update_board();
        lv_screen_load(s_w.board);
        break;
    }
}

/* The back LEDs (dm_leds_frame): the set rate's group steady, the rate the board really sends blinking when it
 * differs, the line = UART activity; Power: the bar graph; BAUD: the cursor. The persisted back_leds setting
 * off = nothing lit. */
static void update_leds(void)
{
    static int bar;
    static dm_leds_activity_t act;
    uint32_t now = (uint32_t)(esp_timer_get_time() / 1000);
    bridge_stats_t st;
    bridge_get_stats(&st);
    dm_leds_activity_update(&act, st.rx_bytes + st.tx_bytes, now);

    dm_leds_scene_t sc = {
        .page = DM_LEDS_PAGE_OTHER,
        .back_leds = saver_back_leds(),
        .set_group = dm_leds_rate_group(bridge_get_baud()),
        .measured_group = dm_leds_rate_group(bridge_measured_baud()),
        .cursor_idx = s_ui.set_val,
        .active_until_ms = act.until_ms,
    };
    if (s_ui.page == DM_PAGE_POWER) {
        /* log current bar graph (1 µA … 0.5 A over the 9 LED groups) from the peak of the last
         * tick, falling back by one group per tick so short spikes stay visible. */
        int level = dm_chart_led_level(power_take_peak());
        bar = level >= bar ? level : bar - 1;
        sc.page = DM_LEDS_PAGE_POWER;
        sc.bar = bar;
    } else {
        bar = 0;
        if (dm_ui_editing_baud(&s_ui)) {
            sc.page = DM_LEDS_PAGE_BAUD;
        }
    }
    leds_write(dm_leds_frame(&sc, now));
}

static void apply_action(dm_ui_act_t act)
{
    switch (act) {
    case DM_ACT_PORT_CHANGED:
        port_set(s_ui.grove, s_ui.port_mode, s_ui.io_type, s_ui.i2c_role);
        port_set_pullups(s_ui.pullups);
        break;
    case DM_ACT_BAUD_CHANGED:
        bridge_set_baud(dm_baud_rates[s_ui.baud_idx]);
        ESP_LOGI(TAG, "baud: %lu", (unsigned long)dm_baud_rates[s_ui.baud_idx]);
        break;
    case DM_ACT_POWER_RESET:
        power_reset_stats();
        break;
    case DM_ACT_POWER_STOP:
        power_stop_stats();
        break;
    case DM_ACT_POWER_HOLD: /* engaged: a copy of what is on the screen at the click (releasing needs nothing) */
        if (s_ui.power_hold) {
            dm_hold_engage(&s_hold, &s_shown);
        }
        break;
    case DM_ACT_TARGET_PROBE:
        target_request_probe();
        break;
    case DM_ACT_PINS_READ:
        target_request_pins();
        break;
    case DM_ACT_IO_OUT:
        port_io_out(s_ui.io_out);
        break;
    case DM_ACT_EMU_KIND:
        port_emu_set(s_ui.i2c_emu, 0, 0, NULL);
        break;
    case DM_ACT_DISP_LEFT:
        dispview_wheel(0x5C); /* HID Keypad 4 (KP Left), held while the wheel turns: a board can tell
                               * the wheel from a keyboard's arrows (Doom: turn, or up in its menu) */
        break;
    case DM_ACT_DISP_RIGHT:
        dispview_wheel(0x5E); /* HID Keypad 6 (KP Right) */
        break;
    case DM_ACT_DISP_CLICK:
        dispview_click(); /* Enter + Ctrl: select in a menu, fire in Doom */
        break;
    case DM_ACT_PREFS_CHANGED:
        saver_set_minutes(s_ui.saver_min);
        saver_set_back_leds(s_ui.back_leds);
        saver_set_rotation(s_ui.rotation);
        saver_set_boot(s_ui.boot_screen);
        saver_set_wheel_invert(s_ui.wheel_invert);
        display_set_brightness(s_ui.backlight); /* the corner radius follows in render() */
        break;
    case DM_ACT_VIEW_OPTS_CHANGED:
        saver_set_uart_ts(s_ui.uart_ts);
        saver_set_disp_inside(s_ui.disp_inside);
        break;
    case DM_ACT_NONE:
        break;
    }
}

/*
 * Corner-rounding calibration with the wheel while `dmctl pattern` shows the frame: wheel ±2 px, click = save
 * to NVS and use for the mask, long press = cancel. (The Settings page's Corner radius row does it by itself.)
 * Returns true if it consumed the event.
 */
static bool handle_calibration(dm_ev_t ev)
{
    if (!s_pattern || s_edit_pat) {
        return false;
    }
    lvgl_port_lock(0);
    switch (ev) {
    case DM_EV_CW:
        show_pattern(s_pat_r + CORNER_STEP > CORNER_MAX ? CORNER_MAX : s_pat_r + CORNER_STEP, s_pat_inset);
        break;
    case DM_EV_CCW:
        show_pattern(s_pat_r - CORNER_STEP < CORNER_STEP ? CORNER_STEP : s_pat_r - CORNER_STEP, s_pat_inset);
        break;
    case DM_EV_CLICK:
        s_corner_r = s_ui.corner_r = (uint8_t)s_pat_r;
        settings_set_i32("corner_r", s_corner_r);
        build_corner_mask();
        show_pattern(0, 0);
        render();
        break;
    case DM_EV_LONG:
        show_pattern(0, 0);
        break;
    }
    lvgl_port_unlock();
    return true;
}

static void ui_task(void *arg)
{
    QueueHandle_t q = (QueueHandle_t)arg;

    lvgl_port_lock(0);
    fonts_init();
    build_corner_mask();
    lv_obj_t *splash = build_splash();
    lv_screen_load(splash);
    lvgl_port_unlock();
    display_backlight(true);
    vTaskDelay(pdMS_TO_TICKS(SPLASH_MS));

    lvgl_port_lock(0);
    build_menu();
    build_uart();
    build_power();
    build_board();
    build_settings();
    render();
    lv_obj_delete(splash); /* no longer the active screen */
    lvgl_port_unlock();

    for (;;) {
        dm_ev_t ev;
        /* a faster tick only while the logic view is drawn */
        bool fast = s_ui.page == DM_PAGE_PORT && s_ui.port_live &&
                    (s_ui.port_view == DM_VIEW_LOGIC || s_ui.port_view == DM_VIEW_DISPLAY);
        uint32_t tick = fast ? 10 : UI_TICK_MS;
        dispview_set_active(display_view()); /* decode only while it is shown */
        dispview_tick();                     /* the wheel's held key goes up when it stops (or the view closes) */
        if (xQueueReceive(q, &ev, pdMS_TO_TICKS(tick)) == pdTRUE) {
            if (!handle_calibration(ev)) {
                dm_ui_act_t act = dm_ui_handle(&s_ui, ev);
                apply_action(act);
                lvgl_port_lock(0);
                render();
                update_power(true); /* right after navigation so the page is not empty */
                lvgl_port_unlock();
            }
            publish_view();
        }
        /* The host may have changed the baud (line coding): reflect the preset in the UI and LEDs. */
        /* Remote requests from dmctl (corner calibration). */
        if (s_req_pattern_r >= 0 || s_req_corner_r >= 0) {
            lvgl_port_lock(0);
            if (s_req_corner_r >= 0) {
                s_corner_r = s_ui.corner_r = (uint8_t)s_req_corner_r;
                s_req_corner_r = -1;
                build_corner_mask();
            }
            if (s_req_pattern_r >= 0) {
                show_pattern(s_req_pattern_r, s_req_pattern_inset);
                s_req_pattern_r = -1;
            }
            lvgl_port_unlock();
        }
        if (s_req_shot) { /* dmctl screenshot */
            s_req_shot = false;
            lvgl_port_lock(0);
            take_screenshot();
            lvgl_port_unlock();
        }
        if (s_req_view >= 0) { /* dmctl view N [tb] */
            int v = s_req_view;
            s_req_view = -1;
            s_ui.power_hold = false; /* another view asked for: a hold ends with its view */
            if (v == UI_VIEW_SPLASH) { /* dmctl view splash: preview until the next navigation */
                lvgl_port_lock(0);
                if (!s_preview) {
                    s_preview = build_splash();
                    lv_screen_load(s_preview);
                }
                lvgl_port_unlock();
                continue;
            }
            if (v == UI_VIEW_DISPLAY) {
                if (s_ui.port_mode == DM_PORT_UART) {
                    s_ui.page = DM_PAGE_PORT;
                    s_ui.port_live = true;
                    s_ui.port_sel = -1;
                    s_ui.port_view = DM_VIEW_DISPLAY;
                }
            } else if (v == UI_VIEW_PORT || v == UI_VIEW_SETTINGS) { /* dmctl view port|log|logic|settings */
                int arg = s_req_tb;
                s_ui.page = DM_PAGE_PORT;
                s_ui.port_live = v == UI_VIEW_PORT;
                s_ui.settings_from_menu = false;
                s_ui.port_sel = -1;
                if (v == UI_VIEW_PORT && arg >= 0 && arg < DM_PORT_VIEWS &&
                    dm_ui_view_allowed(&s_ui, (dm_port_view_t)arg)) {
                    s_ui.port_view = (dm_port_view_t)arg;
                }
                s_ui.set_edit = false;
                if (v == UI_VIEW_SETTINGS) { /* the port's rows come first: row N of the list */
                    dm_port_row_t rows[DM_PORT_ROWS_MAX];
                    int n = dm_ui_port_rows(&s_ui, rows);
                    s_ui.port_sel = arg >= 0 && arg < n ? arg : 0;
                }
            } else if (v == UI_VIEW_PREFS) { /* dmctl view prefs: Settings on its first common row (Backlight) */
                dm_port_row_t rows[DM_PORT_ROWS_MAX];
                s_ui.page = DM_PAGE_PORT;
                s_ui.port_live = false;
                s_ui.settings_from_menu = false;
                s_ui.port_sel = dm_ui_port_rows(&s_ui, rows);
                s_ui.set_edit = false;
            } else if (v == UI_VIEW_BOARD || v == UI_VIEW_PINS) {
                s_ui.page = DM_PAGE_BOARD;
                s_ui.board_view = v == UI_VIEW_PINS ? DM_BOARD_VIEW_PINS : 0;
                if (v == UI_VIEW_PINS) {
                    target_request_pins();
                }
            } else if (v < DM_POWER_VIEWS) {
                if (s_ui.page != DM_PAGE_POWER && dm_ui_power_entry_resets(&s_ui)) {
                    apply_action(DM_ACT_POWER_RESET); /* same as entering the page by hand */
                }
                s_ui.page = DM_PAGE_POWER;
                s_ui.power_view = v;
                s_ui.chart_tb = (s_req_tb >= 0 && s_req_tb < DM_CHART_TIMEBASES) ? s_req_tb : s_ui.chart_tb;
            } else {
                s_ui.page = DM_PAGE_MENU;
            }
            lvgl_port_lock(0);
            render();
            update_power(true);
            lvgl_port_unlock();
            publish_view();
        }
        /* The board started sending display frames, or text again (dm_rxsense): the port's
         * view follows by itself, once per change; a view picked by hand afterwards stays. */
        static int auto_prev_view = -1; /* the view before an automatic switch to the display */
        int sense = bridge_sense_take();
        if (sense && s_ui.port_mode == DM_PORT_UART) {
            if (sense == DM_SENSE_DISPLAY && s_ui.port_view != DM_VIEW_DISPLAY) {
                auto_prev_view = s_ui.port_view;
                s_ui.port_view = DM_VIEW_DISPLAY;
            } else if (sense == DM_SENSE_TEXT && s_ui.port_view == DM_VIEW_DISPLAY && auto_prev_view >= 0) {
                s_ui.port_view = (dm_port_view_t)auto_prev_view;
                auto_prev_view = -1;
            }
            lvgl_port_lock(0);
            render();
            lvgl_port_unlock();
            publish_view();
        }
        s_ui.stats_stopped = power_stats_stopped(); /* the window may have been restarted from the host (dmctl reset-stats) */
        /* The target may have been changed by a remote command (dmctl). */
        static uint32_t shown_baud;
        uint32_t baud_now = current_baud();
        int host_idx = dm_baud_index(baud_now);
        bool changed = baud_now != shown_baud; /* also non-preset rates (auto-baud, host, dmctl) */
        shown_baud = baud_now;
        if (host_idx >= 0 && host_idx != s_ui.baud_idx && !dm_ui_editing_baud(&s_ui)) {
            s_ui.baud_idx = host_idx;
            changed = true;
        }
        bool grove;
        dm_port_mode_t mode;
        dm_io_type_t io;
        dm_i2c_role_t role;
        port_get(&grove, &mode, &io, &role); /* dmctl / the Web UI may have changed the port */
        bool pu = port_get_pullups(); /* false where they do not act; the stored choice survives there */
        bool pu_shown = s_ui.pullups && !grove && mode != DM_PORT_UART;
        if (pu != pu_shown) {
            s_ui.pullups = pu;
            changed = true;
        }
        if (grove != s_ui.grove || mode != s_ui.port_mode || io != s_ui.io_type || role != s_ui.i2c_role ||
            port_emu_kind() != s_ui.i2c_emu) {
            s_ui.i2c_emu = port_emu_kind();
            s_ui.grove = grove;
            s_ui.port_mode = mode;
            s_ui.io_type = io;
            s_ui.i2c_role = role;
            changed = true;
        }
        if (saver_minutes() != s_ui.saver_min || saver_back_leds() != s_ui.back_leds ||
            saver_rotation() != s_ui.rotation || saver_boot() != s_ui.boot_screen ||
            saver_wheel_invert() != s_ui.wheel_invert || saver_uart_ts() != s_ui.uart_ts ||
            saver_disp_inside() != s_ui.disp_inside ||
            display_get_brightness() != s_ui.backlight) { /* dmctl / the Web UI */
            s_ui.boot_screen = saver_boot();
            s_ui.backlight = (uint8_t)display_get_brightness();
            s_ui.saver_min = saver_minutes();
            s_ui.back_leds = saver_back_leds();
            s_ui.rotation = saver_rotation();
            s_ui.wheel_invert = saver_wheel_invert();
            s_ui.uart_ts = saver_uart_ts();
            s_ui.disp_inside = saver_disp_inside();
            changed = true;
        }
        if (changed) {
            lvgl_port_lock(0);
            render();
            lvgl_port_unlock();
        }
        saver_tick();
        static int saved_corner = -1; /* the radius is stored once its edit is over (dmctl corner too) */
        if (saved_corner < 0) {
            saved_corner = s_corner_r;
        }
        if (s_corner_r != saved_corner && !dm_ui_editing_corner(&s_ui) && !s_pattern) {
            saved_corner = s_corner_r;
            settings_set_i32("corner_r", s_corner_r);
        }
        persist_settings();
        lvgl_port_lock(0);
        update_power(false);
        static int64_t last_graph;
        if (s_ui.page == DM_PAGE_POWER && s_ui.power_view == DM_POWER_VIEW_GRAPH &&
            esp_timer_get_time() - last_graph > GRAPH_REFRESH_MS * 1000) {
            last_graph = esp_timer_get_time();
            update_graph();
        }
        if (s_ui.page == DM_PAGE_MENU) {
            update_menu_uart(false);
            update_menu_icons();
        }
        if (s_ui.page == DM_PAGE_BOARD) {
            static int64_t last_pins;
            if (s_ui.board_view == DM_BOARD_VIEW_PINS && esp_timer_get_time() - last_pins > PINS_REFRESH_MS * 1000) {
                last_pins = esp_timer_get_time();
                target_request_pins(); /* live while shown (each read powers the debug domain briefly) */
            }
            update_board();
        }
        static int64_t last_mon;
        /* the logic view as fast as captures come (~20 /s), the text views 2× per second */
        bool logic = s_ui.port_live && s_ui.port_view == DM_VIEW_LOGIC;
        if (s_ui.page == DM_PAGE_PORT &&
            esp_timer_get_time() - last_mon > (logic ? LA_REFRESH_MS : POWER_REFRESH_MS) * 1000) {
            last_mon = esp_timer_get_time();
            update_uart_monitor();
        }
        update_display_view();
        lvgl_port_unlock();
        publish_view();
        update_leds();
    }
}

static dm_settings_saver_t s_saver;

/* Current state as persisted settings: target and baud from the bridge (may be set by
 * the UI, dmctl or the host's line coding), view from the UI. */
static void current_settings(dm_settings_t *s)
{
    s->grove = bridge_get_grove();
    s->baud = bridge_get_baud();
    s->power_view = (uint8_t)s_ui.power_view;
    s->backlight = (uint8_t)display_get_brightness();
    s->port_mode = (uint8_t)s_ui.port_mode;
    s->i2c_role = (uint8_t)s_ui.i2c_role;
    s->pullups = s_ui.pullups;
    s->saver_min = saver_minutes();
    s->back_leds = saver_back_leds();
    s->rotation = saver_rotation();
    s->boot_screen = saver_boot();
    /* Only tracked while the boot screen is "last": otherwise every page change would be a flash write. */
    s->last_page = s->boot_screen == DM_BOOT_LAST ? dm_ui_last_page(&s_ui) : s_saver.saved.last_page;
    s->wheel_invert = saver_wheel_invert();
    dm_settings_sanitize(s); /* only the passive form is stored (no device role, IO = levels) */
}

static void persist_settings(void)
{
    dm_settings_t cur;
    current_settings(&cur);
    if (dm_settings_saver_update(&s_saver, &cur, (uint32_t)(esp_timer_get_time() / 1000))) {
        settings_save(&s_saver.pending);
        dm_settings_saver_saved(&s_saver);
    }
}

static QueueHandle_t s_events;

void ui_settings_flush(void)
{
    if (!s_events) {
        return; /* the UI has not loaded the settings yet */
    }
    dm_settings_t cur;
    current_settings(&cur);
    if (!dm_settings_equal(&cur, &s_saver.saved)) {
        settings_save(&cur); /* a restart follows: the deferred save would not come any more */
    }
}

bool ui_inject(dm_ev_t ev)
{
    return s_events && xQueueSend(s_events, &ev, 0) == pdTRUE;
}

void ui_start(QueueHandle_t events)
{
    s_events = events;
    dm_ui_init(&s_ui);
    publish_view();
    s_corner_r = settings_get_i32("corner_r", DISP_CORNER_R);

    dm_settings_t st;
    settings_load(&st);
    dm_settings_saver_init(&s_saver, &st);
    s_ui.grove = st.grove;
    s_ui.power_view = st.power_view;
    int idx = dm_baud_index(st.baud);
    if (idx >= 0) {
        s_ui.baud_idx = idx;
    }
    display_set_brightness(st.backlight);
    saver_init(st.saver_min, st.back_leds, st.rotation, st.boot_screen, st.wheel_invert);
    s_ui.saver_min = st.saver_min;
    s_ui.back_leds = st.back_leds;
    s_ui.rotation = st.rotation;
    s_ui.boot_screen = st.boot_screen;
    s_ui.backlight = st.backlight;
    s_ui.wheel_invert = st.wheel_invert;
    s_ui.corner_r = (uint8_t)s_corner_r;
    dm_ui_boot(&s_ui, st.boot_screen, st.last_page); /* applied once the splash is over */
    publish_view();
    bridge_start(st.baud, st.grove);
    if (st.port_mode != DM_PORT_UART) { /* the last passive port mode (dm_settings_sanitize) */
        port_set_pullups(st.pullups); /* before the mode: its pins come up with them */
        port_set(st.grove, (dm_port_mode_t)st.port_mode, DM_IO_LEVELS, (dm_i2c_role_t)st.i2c_role);
        s_ui.pullups = st.pullups;
    }
    ESP_LOGI(TAG, "settings: %s, %lu Bd, power view %u, backlight %u %%, saver %u min, back LEDs %s",
             st.grove ? "Grove" : "XIAO", (unsigned long)st.baud, st.power_view, st.backlight, st.saver_min,
             st.back_leds ? "on" : "off");
    update_leds();
    /* Core 0 with LVGL: unpinned, the UI's per-tick work (menu strings, snapshots, label updates) also ran in
     * core 1's idle gaps, next to the INA228 sampler, which has only ~35 % of that core to spare. */
    xTaskCreatePinnedToCore(ui_task, "ui", 6144, events, 3, NULL, 0);
}
