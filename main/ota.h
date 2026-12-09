/* Firmware update over USB — see ota.c; the protocol's order and status: dm_core/dm_ota.h. */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dm_ota.h"

void ota_start(void);

/* Called from the TinyUSB task (vendor requests); none of them blocks. */
size_t ota_status(uint8_t out[DM_OTA_STATUS_SIZE]);
/* 0..100 while an update runs (written of its size), else -1: the menu shows it. */
int ota_percent(void);
bool ota_begin(uint32_t size);
void ota_rx(const uint8_t *d, uint32_t n); /* a packet from the stream interface's bulk OUT endpoint */
bool ota_finish(void);
void ota_abort(void);
