#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Validate both sides of the USB packet before passing it to the unbounded CMSIS-DAP core.
 * The response buffer must have DAP_PACKET_SIZE bytes. Returns the response length. */
size_t dm_dap_packet(const uint8_t *request, size_t len, uint8_t *response);

#ifdef __cplusplus
}
#endif
