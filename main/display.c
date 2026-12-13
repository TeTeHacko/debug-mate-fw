/*
 * ST7789 (2.01", 240×320 RAM, 296 visible rows) via esp_lcd + esp_lvgl_port.
 *
 * Orientation and init taken from stock (TFT_eSPI Setup240_ST7789 + INIT_SEQUENCE_3,
 * rotace 1 = MADCTL MX|MV, BGR, INVON). Panel registers (porch, VCOM, gamma) are sent
 * after the basic esp_lcd init, same as in stock.
 */
#include "display.h"

#include "board.h"
#include "dm_health.h"
#include "dm_settings.h"
#include "ota.h"
#include "settings.h"
#include "driver/gpio.h"
#include "driver/ledc.h"
#include "driver/spi_master.h"
#include "esp_check.h"
#include "esp_lcd_panel_io.h"
#include "esp_lcd_panel_ops.h"
#include "esp_lcd_panel_st7789.h"
#include "esp_log.h"
#include "esp_lvgl_port.h"

static const char *TAG = "display";

#define LCD_HOST SPI2_HOST
#define LCD_PCLK_HZ (40 * 1000 * 1000)
#define LCD_X_GAP 12 /* visible-area offset in landscape — verify on the panel */
#define LCD_Y_GAP 0
#define LCD_RAM_W 320 /* the controller's RAM, landscape: the glass shows DISP_HRES x DISP_VRES of it */
#define LCD_RAM_H 240
#define LCD_DRAW_LINES 40

typedef struct {
    uint8_t cmd;
    uint8_t len;
    uint8_t data[14];
} lcd_cmd_t;

/* Stock INIT_SEQUENCE_3 without SLPOUT/MADCTL/COLMOD/RAMCTRL/CASET/RASET (handled by esp_lcd). */
static const lcd_cmd_t k_panel_regs[] = {
    {0x13, 0, {0}},                         /* NORON */
    {0xB6, 2, {0x0A, 0x82}},                /* Display function control */
    {0xB2, 5, {0x0C, 0x0C, 0x00, 0x33, 0x33}}, /* PORCTRL */
    {0xB7, 1, {0x35}},                      /* GCTRL: VGH/VGL */
    {0xBB, 1, {0x28}},                      /* VCOMS */
    {0xC0, 1, {0x0C}},                      /* LCMCTRL */
    {0xC2, 2, {0x01, 0xFF}},                /* VDVVRHEN */
    {0xC3, 1, {0x10}},                      /* VRHS */
    {0xC4, 1, {0x20}},                      /* VDVSET */
    {0xC6, 1, {0x0F}},                      /* FRCTR2 */
    {0xD0, 2, {0xA4, 0xA1}},                /* PWCTRL1 */
    {0xE0, 14, {0xD0, 0x00, 0x02, 0x07, 0x0A, 0x28, 0x32, 0x44, 0x42, 0x06, 0x0E, 0x12, 0x14, 0x17}},
    {0xE1, 14, {0xD0, 0x00, 0x02, 0x07, 0x0A, 0x28, 0x31, 0x54, 0x47, 0x0E, 0x1C, 0x17, 0x1B, 0x1E}},
};

/* Backlight: LEDC 20 kHz (inaudible), 10 bit. */
#define BL_MODE LEDC_LOW_SPEED_MODE
#define BL_TIMER LEDC_TIMER_0
#define BL_CHANNEL LEDC_CHANNEL_0
#define BL_BITS LEDC_TIMER_10_BIT
#define BL_MAX_DUTY ((1u << 10) - 1)
static esp_lcd_panel_handle_t s_panel;
static unsigned s_bl_pct = DM_BACKLIGHT_MAX;
static bool s_bl_on, s_bl_ready, s_bl_dark, s_bl_dimmed;

static void bl_apply(void)
{
    if (!s_bl_ready) {
        return;
    }
    unsigned pct = s_bl_dimmed ? DM_BACKLIGHT_MIN : s_bl_pct; /* the screen saver: dim, the saved % stays */
    ledc_set_duty(BL_MODE, BL_CHANNEL, s_bl_on && !s_bl_dark ? dm_backlight_duty(pct, BL_MAX_DUTY) : 0);
    ledc_update_duty(BL_MODE, BL_CHANNEL);
}

void display_backlight(bool on)
{
    s_bl_on = on;
    bl_apply();
}

/* Rotation in the controller, not in the rendering: the frame buffer, the screenshots and the UI's
 * coordinates stay as they are. Normal = MADCTL MV|MX|BGR (0x68), 180 degrees = MV|MY|BGR (0xA8): both
 * scan directions flip and the visible window's gap moves to the other end of the RAM (dm_panel_gap). */
static void rotation_apply(bool flip)
{
    ESP_ERROR_CHECK(esp_lcd_panel_mirror(s_panel, !flip, flip));
    ESP_ERROR_CHECK(esp_lcd_panel_set_gap(s_panel, dm_panel_gap(LCD_RAM_W, DISP_HRES, LCD_X_GAP, flip),
                                          dm_panel_gap(LCD_RAM_H, DISP_VRES, LCD_Y_GAP, flip)));
}

void display_set_rotation(bool flip)
{
    if (!s_panel) {
        return;
    }
    lvgl_port_lock(0);
    rotation_apply(flip);
    lv_obj_invalidate(lv_screen_active()); /* everything is drawn again in the new orientation */
    lvgl_port_unlock();
}

void display_set_dark(bool dark)
{
    s_bl_dark = dark;
    bl_apply();
}

void display_set_dimmed(bool dimmed)
{
    s_bl_dimmed = dimmed;
    bl_apply();
}

void display_set_brightness(unsigned percent)
{
    s_bl_pct = percent < DM_BACKLIGHT_MIN ? DM_BACKLIGHT_MIN : percent > DM_BACKLIGHT_MAX ? DM_BACKLIGHT_MAX : percent;
    bl_apply();
}

unsigned display_get_brightness(void)
{
    return s_bl_pct;
}

static volatile uint32_t s_flushes, s_pixels;
static lv_display_flush_cb_t s_port_flush;

static void counting_flush(lv_display_t *disp, const lv_area_t *area, uint8_t *px_map)
{
    s_flushes++;
    s_pixels += (uint32_t)(lv_area_get_width(area) * lv_area_get_height(area));
    if (lv_display_flush_is_last(disp)) {
        ota_health(DM_HEALTH_UI); /* the first complete frame */
    }
    s_port_flush(disp, area, px_map);
}

void display_flush_counters(uint32_t *flushes, uint32_t *pixels)
{
    *flushes = s_flushes;
    *pixels = s_pixels;
}

lv_display_t *display_init(void)
{
    const ledc_timer_config_t bl_timer = {
        .speed_mode = BL_MODE,
        .duty_resolution = BL_BITS,
        .timer_num = BL_TIMER,
        .freq_hz = 20000,
        .clk_cfg = LEDC_AUTO_CLK,
    };
    ESP_ERROR_CHECK(ledc_timer_config(&bl_timer));
    const ledc_channel_config_t bl_ch = {
        .gpio_num = PIN_LCD_BL,
        .speed_mode = BL_MODE,
        .channel = BL_CHANNEL,
        .timer_sel = BL_TIMER,
        .duty = 0, /* dark until the first frame is drawn */
    };
    ESP_ERROR_CHECK(ledc_channel_config(&bl_ch));
    s_bl_ready = true;

    spi_bus_config_t bus = {
        .sclk_io_num = PIN_LCD_SCLK,
        .mosi_io_num = PIN_LCD_MOSI,
        .miso_io_num = -1,
        .quadwp_io_num = -1,
        .quadhd_io_num = -1,
        .max_transfer_sz = DISP_HRES * LCD_DRAW_LINES * sizeof(uint16_t),
    };
    ESP_ERROR_CHECK(spi_bus_initialize(LCD_HOST, &bus, SPI_DMA_CH_AUTO));

    esp_lcd_panel_io_handle_t io;
    esp_lcd_panel_io_spi_config_t io_cfg = {
        .dc_gpio_num = PIN_LCD_DC,
        .cs_gpio_num = PIN_LCD_CS,
        .pclk_hz = LCD_PCLK_HZ,
        .lcd_cmd_bits = 8,
        .lcd_param_bits = 8,
        .spi_mode = 0,
        .trans_queue_depth = 10,
    };
    ESP_ERROR_CHECK(esp_lcd_new_panel_io_spi((esp_lcd_spi_bus_handle_t)LCD_HOST, &io_cfg, &io));

    esp_lcd_panel_handle_t panel;
    esp_lcd_panel_dev_config_t panel_cfg = {
        .reset_gpio_num = PIN_LCD_RST,
        .rgb_ele_order = LCD_RGB_ELEMENT_ORDER_BGR,
        .bits_per_pixel = 16,
    };
    ESP_ERROR_CHECK(esp_lcd_new_panel_st7789(io, &panel_cfg, &panel));
    ESP_ERROR_CHECK(esp_lcd_panel_reset(panel));
    ESP_ERROR_CHECK(esp_lcd_panel_init(panel));
    for (size_t i = 0; i < sizeof(k_panel_regs) / sizeof(k_panel_regs[0]); i++) {
        const lcd_cmd_t *c = &k_panel_regs[i];
        ESP_ERROR_CHECK(esp_lcd_panel_io_tx_param(io, c->cmd, c->len ? c->data : NULL, c->len));
    }
    ESP_ERROR_CHECK(esp_lcd_panel_invert_color(panel, true));
    ESP_ERROR_CHECK(esp_lcd_panel_swap_xy(panel, true));
    s_panel = panel;
    rotation_apply(settings_get_i32("rot", 0) == 1); /* the stored orientation, before the first frame (splash) */
    ESP_ERROR_CHECK(esp_lcd_panel_disp_on_off(panel, true));

    lvgl_port_cfg_t port_cfg = ESP_LVGL_PORT_INIT_CONFIG();
    port_cfg.task_affinity = 0; /* core 0 below DAP; core 1 = TinyUSB + sampler (see usb.c) */
    ESP_ERROR_CHECK(lvgl_port_init(&port_cfg));

    const lvgl_port_display_cfg_t disp_cfg = {
        .io_handle = io,
        .panel_handle = panel,
        .buffer_size = DISP_HRES * LCD_DRAW_LINES,
        .double_buffer = true,
        .hres = DISP_HRES,
        .vres = DISP_VRES,
        .rotation = {.swap_xy = true, .mirror_x = true, .mirror_y = false},
        .color_format = LV_COLOR_FORMAT_RGB565,
        .flags = {.buff_dma = true, .swap_bytes = true},
    };
    lv_display_t *disp = lvgl_port_add_disp(&disp_cfg);
    ESP_RETURN_ON_FALSE(disp, NULL, TAG, "lvgl_port_add_disp failed");
    /* lvgl_port_add_disp() has just set the panel's swap / mirror from disp_cfg.rotation, which undid the
     * stored orientation: this is the last place the rotation is applied at start-up. */
    rotation_apply(settings_get_i32("rot", 0) == 1);
    s_port_flush = lv_display_get_flush_cb(disp); /* esp_lvgl_port's: wrapped to count */
    lv_display_set_flush_cb(disp, counting_flush);
    ESP_LOGI(TAG, "ST7789 %dx%d, gap x=%d y=%d", DISP_HRES, DISP_VRES, LCD_X_GAP, LCD_Y_GAP);
    return disp;
}
