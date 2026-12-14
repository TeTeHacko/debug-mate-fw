/*
 * dm_hash — SHA-256 and MD5 (pure, host-tested), for the checks of the boot area update (dm_bootarea.h):
 * the appended SHA-256 of a bootloader image and the MD5 record of a partition table. Both are
 * integrity checks of data the host sends, not security: secure boot is off on the Mate.
 */
#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

void dm_sha256(const uint8_t *data, size_t len, uint8_t out[32]);
void dm_md5(const uint8_t *data, size_t len, uint8_t out[16]);

#ifdef __cplusplus
}
#endif
