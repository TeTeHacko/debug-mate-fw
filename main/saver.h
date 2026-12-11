#pragma once
#include <stdbool.h>
#include <stdint.h>

/*
 * The screen saver and the back-LED setting at run time (logic: dm_saver.h). Thread-safe: the input task
 * (local input), the TinyUSB task (DM_REQ_PREFS) and the UI task (tick) all use it.
 */
void saver_init(uint8_t minutes, bool back_leds); /* after the settings are loaded */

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

/* DM_REQ_PREFS: applies wValue / wIndex, fills out[3] = saver minutes, back LEDs, dimmed. */
void saver_prefs_request(uint16_t wValue, uint16_t wIndex, uint8_t out[3]);
