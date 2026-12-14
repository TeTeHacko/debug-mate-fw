/*
 * Boot area update through the running firmware (the bootloader at 0x0, the partition table at 0x8000):
 * staging, the checks and the commit with the plans of dm_core/dm_bootarea.h, on the raw flash chip.
 * ota.c drives it from its task; docs/design/bootloader-ota.md has the reasoning (section 6).
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dm_bootarea.h"
#include "dm_ota.h"
#include "esp_err.h"

/* The staging area of a target: erased by bootarea_stage_begin, then filled with bootarea_stage_write. */
esp_err_t bootarea_stage_begin(dm_ota_target_t t);
esp_err_t bootarea_stage_write(dm_ota_target_t t, uint32_t at, const void *data, uint32_t len);

/* Verifies the staged copy (read back from flash), compares it with what is installed and commits it.
 * DM_OTA_OK = committed and verified (the caller reboots); DM_OTA_E_SAME = nothing to do; else the error,
 * `*detail` = the dm_ba_err_t cause or the esp_err_t. `cut_code` is the cut_at test hook (0 = none).
 * Runs the whole commit under one go: the caller holds the OTA watchdog and the health restart off. */
dm_ota_err_t bootarea_commit(dm_ota_target_t t, uint32_t size, int cut_code, uint32_t *detail);

/* DM_REQ_OTA wValue 5: the boot area as the Mate sees it (DM_BA_INFO_SIZE bytes). */
size_t bootarea_info(uint8_t out[DM_BA_INFO_SIZE]);

/* 1 after a commit that did not verify, until the next successful one. */
bool bootarea_dirty(void);
