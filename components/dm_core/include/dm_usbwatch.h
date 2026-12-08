/*
 * USB stall watch: self-repair for an OTG core gone deaf.
 *
 * A host that gives a control IN transfer up halfway (its process killed while `dmctl screenshot`
 * reads the picture) leaves the ESP32-S3's OTG core with EP0 IN still enabled and no SETUP ever
 * reaching the FIFO again, not even after a bus reset ("device not accepting address"): the Mate is
 * deaf until a replug, and a device that answers nothing at enumeration can jam the host's xHCI.
 * Seen with TinyUSB and with the Rust port's stack alike.
 *
 * Fed with the OTG registers every few hundred ms, the watch reports the stall: EP0 IN enabled with
 * its transfer size unchanged while SOFs keep coming (a host is there and polling), for
 * DM_USBWATCH_MS. A control transfer takes milliseconds; seconds of one are a host that left. A
 * suspended bus (no SOFs) never counts. The firmware then restarts, and the host enumerates the Mate
 * again — what a person would do with a replug.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_USBWATCH_MS 3000u

typedef struct {
    uint32_t diepctl0;  /* DIEPCTL0: bit 31 EPENA = EP0 IN transfer in progress */
    uint32_t dieptsiz0; /* DIEPTSIZ0: what is left of it (packets, bytes) */
    uint32_t dsts;      /* DSTS: bits 8..21 SOFFN = the frame number of the last SOF */
} dm_usbwatch_regs_t;

typedef struct {
    bool armed;          /* a stuck-looking state seen, since since_ms */
    uint32_t since_ms;
    dm_usbwatch_regs_t last;
} dm_usbwatch_t;

void dm_usbwatch_init(dm_usbwatch_t *w);

/* One sample at now_ms (monotonic): true = stalled for DM_USBWATCH_MS, restart. */
bool dm_usbwatch_step(dm_usbwatch_t *w, const dm_usbwatch_regs_t *r, uint32_t now_ms);

#ifdef __cplusplus
}
#endif
