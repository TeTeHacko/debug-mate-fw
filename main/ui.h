#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "dm_ui.h"

/* Starts the UI task (LVGL pages + LED indication). Call after display_init() and leds_init(). */
void ui_start(QueueHandle_t events);

/* Remote requests (from the TinyUSB task) — the UI task picks them up on the next tick. */
void ui_request_pattern(int radius, int inset); /* radius 0 = hide */
void ui_request_corner(int radius);
int ui_get_corner_radius(void);
/* Show Power view 0..DM_POWER_VIEWS-1 (graph time base tb, < 0 = keep); view ≥ DM_POWER_VIEWS = menu. */
#define UI_VIEW_SPLASH 0xFE /* ui_request_view(): show the boot splash until the next navigation */
#define UI_VIEW_BOARD 0xFD  /* ui_request_view(): the board summary page */
#define UI_VIEW_PINS 0xFC   /* ui_request_view(): the board page, pins view */
#define UI_VIEW_DISPLAY 0xFB /* ui_request_view(): the port's display view (UART: the board's picture) */
#define UI_VIEW_PORT 0xFA    /* ui_request_view(): the port's live view; arg = dm_port_view_t (-1: as it is) */
#define UI_VIEW_PREFS 0xF8   /* ui_request_view(): the Settings page on its first row */
#define UI_VIEW_SETTINGS 0xF9 /* ui_request_view(): the Settings page; arg = the selected one of the port's rows, after the common ones (-1: the first) */
void ui_request_view(int view, int tb);

/* Screenshot over USB: request (async, UI task), poll ready, read RGB565 little-endian bytes. */
void ui_request_screenshot(void);
bool ui_screenshot_ready(void);
size_t ui_screenshot_read(uint32_t off, uint8_t *out, size_t n);

/* Before a restart (ROM bootloader, a firmware update): write a settings change now instead of
 * after the usual 2 s of stability. */
void ui_settings_flush(void);

/* Remote input: the same events as the wheel / button (dmctl press). */
bool ui_inject(dm_ev_t ev);

/* GET_VIEW: the active page/subview state applied by the UI task (dm_remote.h), atomically published. */
void ui_get_view(uint8_t out[DM_VIEW_SIZE]);
