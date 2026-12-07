#pragma once
#include "dm_current.h"
#include "esp_err.h"

/*
 * Reads the factory calibration (57× double, 456 B) from the I²C EEPROM 0x50 — STRICTLY READ-ONLY.
 * On error or invalid data it returns an error and zeroes *out (measurement then runs
 * without EEPROM corrections, the UI shows this).
 */
esp_err_t calib_load(dm_calib_t *out);
