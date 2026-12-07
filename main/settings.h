#pragma once
#include <stdint.h>

/* Persistent settings in NVS (internal flash). The calibration EEPROM 0x50 is NEVER used for this.
 * Holds the UART target, baud rate, power view, backlight and the display corner radius. */
void settings_init(void);
#include "dm_settings.h"

int32_t settings_get_i32(const char *key, int32_t def);
void settings_set_i32(const char *key, int32_t value);

/* User settings: missing/invalid values fall back to dm_settings_defaults(). */
void settings_load(dm_settings_t *out);
void settings_save(const dm_settings_t *s);
