#pragma once
#include "lvgl.h"

/* Visible panel area in landscape (stock: 296 columns from x=12 out of 320). */
#define DISP_HRES 296
#define DISP_VRES 240
/* Corner rounding of the stock enclosure cut-out: corners are masked black and the UI keeps content out of them.
 * 80 px measured by encoder-wheel calibration on the author's unit (2026-12-05); a value from NVS
 * (calibration by long press in the menu) takes precedence. */
#define DISP_CORNER_R 80

/* ST7789 via esp_lcd + esp_lvgl_port. Returns the LVGL display; call LVGL only under lvgl_port_lock(). */
lv_display_t *display_init(void);
/* Backlight PWM (LEDC): on = the brightness set by display_set_brightness(), off = dark. */
void display_backlight(bool on);
void display_set_dark(bool dark); /* DM_REQ_DARK: PWM duty 0 while set, the display keeps running */
/* Turns the picture 180 degrees in the controller (MADCTL + the window's gap); redraws at once. */
void display_set_rotation(bool flip);
void display_set_dimmed(bool dimmed); /* the screen saver: the backlight at DM_BACKLIGHT_MIN, the saved % stays; DARK wins */
void display_set_brightness(unsigned percent); /* DM_BACKLIGHT_MIN..MAX %, perceptual scale */
unsigned display_get_brightness(void);
/* Cumulative LVGL flush calls and flushed pixels since boot (for `dmctl status`). */
void display_flush_counters(uint32_t *flushes, uint32_t *pixels);
