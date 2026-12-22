/* Firmware update over USB — see ota.c; the protocol's order and status: dm_core/dm_ota.h. */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dm_ota.h"

void ota_start(void);

/* The running image's health (dm_health.h): a new image is confirmed when all of them are set, or the
 * Mate restarts into the previous one after 60 s. Cheap; harmless for an image that is not pending. */
void ota_health(uint8_t flag);
void ota_health_sampler_loop(void); /* one iteration of the power sampler's loop */

/* Called from the TinyUSB task (vendor requests); none of them blocks. */
size_t ota_status(uint8_t out[DM_OTA_STATUS_SIZE]);
/* 0..100 while an update runs (written of its size), else -1: the menu shows it. */
int ota_percent(void);
bool ota_begin(uint32_t size);
/* A boot area update (dm_ota_target_t BOOTLOADER / TABLE, bootarea.h); cut_at 1..3 = the test hook (DM_REQ_OTA). */
bool ota_begin_target(dm_ota_target_t target, uint32_t size, uint32_t cut_at);
void ota_rx(const uint8_t *d, uint32_t n); /* a packet from the stream interface's bulk OUT endpoint */
bool ota_finish(void);
void ota_abort(void);

/* Reserve a ROM reset before queuing it, mutually exclusive with boot area commit. */
bool ota_claim_rom_reboot(void);
