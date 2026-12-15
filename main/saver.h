#pragma once
#include <stdbool.h>
#include <stdint.h>

#include "dm_remote.h"

/*
 * The screen saver, the back-LED setting and the display rotation at run time (logic: dm_saver.h). Thread-safe: the input task
 * (local input), the TinyUSB task (DM_REQ_PREFS) and the UI task (tick) all use it.
 */
void saver_init(uint8_t minutes, bool back_leds, uint8_t rotation, uint8_t boot, bool wheel_invert); /* after the settings are loaded */

/* A local input (wheel / button): restarts the idle timer, undims. Returns true when the event is to be
 * swallowed (the screen was dimmed: it only woke). */
bool saver_local_input(void);
void saver_wake(void);
void saver_tick(void); /* UI task: dims when the idle time is up */

uint8_t saver_minutes(void);
void saver_set_minutes(uint8_t minutes); /* an invalid value is ignored; a change wakes */
bool saver_back_leds(void);
void saver_set_back_leds(bool on);
bool saver_dimmed(void);
uint8_t saver_boot(void);                /* dm_boot_t: what the Mate shows after a start */
void saver_set_boot(uint8_t boot);
uint8_t saver_rotation(void);             /* 0 normal, 1 = 180 degrees */
void saver_set_rotation(uint8_t rotation); /* applies it to the display at once */
bool saver_wheel_invert(void);             /* physical wheel detents inverted (default false) */
void saver_set_wheel_invert(bool invert);  /* only the physical mapping; INPUT stays literal */
bool saver_uart_ts(void);                  /* UART monitor timestamps (runtime UI option) */
void saver_set_uart_ts(bool on);
bool saver_disp_inside(void);              /* display view fit inside corners (runtime UI option) */
void saver_set_disp_inside(bool on);

/* DM_REQ_PREFS: applies wValue / wIndex, fills *out = saver minutes, back LEDs, dimmed, rotation, boot screen, wheel inverted, uart timestamps, display fit. */
void saver_prefs_request(uint16_t wValue, uint16_t wIndex, dm_prefs_t *out);
