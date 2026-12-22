/*
 * dm_ota — firmware update over USB (pure logic, host-tested): the order the host's requests are
 * accepted in and the status it polls. The firmware (main/ota.c) writes the image into the other
 * app slot with esp_ota_* in its own task; the TinyUSB task only checks requests against this.
 *
 * Host side (tools/dmctl.py update): begin(size) → wait for READY → send the image as bulk OUT
 * transfers of 4 KB to the stream interface's EP 0x04, each one only when at most one earlier chunk
 * is not written yet (two receive buffers: USB and the flash write overlap) → wait until all is
 * written → finish → DONE (the Mate reboots into the new firmware a second later). Bulk, not EP0:
 * control OUT data packets are NAKed until TinyUSB re-arms EP0 and the host retries them a frame
 * later (~1 ms per 64 B).
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_OTA_CHUNK 4096u
#define DM_OTA_STATUS_SIZE 16 /* "<BBBBIII" state, error, pending, target, size, written, esp_err_t */

/* What an update replaces. The boot area targets (dm_bootarea.h, docs/design/bootloader-ota.md) go through
 * the same chunked transfer into a staging area and then a commit; the status says which one it is. */
typedef enum {
    DM_OTA_T_APP, /* the other app slot (older firmware always reports this) */
    DM_OTA_T_BOOTLOADER,
    DM_OTA_T_TABLE,
} dm_ota_target_t;
#define DM_OTA_CAP_BOOTLOADER 0x8000u
#define DM_OTA_CAP_TABLE 0x1000u

typedef enum {
    DM_OTA_IDLE,  /* nothing in progress */
    DM_OTA_BUSY,  /* the OTA task is working (begin / a chunk / finish) */
    DM_OTA_READY, /* waits for the chunk at offset `written` (or finish when written == size) */
    DM_OTA_DONE,  /* the new image is the boot partition; the Mate reboots */
    DM_OTA_ERROR, /* see dm_ota_err_t; a new begin starts over */
} dm_ota_state_t;

typedef enum {
    DM_OTA_OK,
    DM_OTA_E_SIZE,    /* larger than the app slot (or 0) */
    DM_OTA_E_BEGIN,   /* esp_ota_begin failed */
    DM_OTA_E_WRITE,   /* esp_ota_write failed */
    DM_OTA_E_IMAGE,   /* esp_ota_end: not a valid image for this chip (checksum, SHA-256, header) */
    DM_OTA_E_PROJECT, /* a valid image of another firmware (project name) */
    DM_OTA_E_BOOT,    /* esp_ota_set_boot_partition failed */
    DM_OTA_E_DATA,    /* data arrived when the Mate was not ready for it */
    /* the boot area targets */
    DM_OTA_E_SAME,     /* equal to what is installed: nothing was written (the host counts it as success) */
    DM_OTA_E_BADIMAGE, /* not acceptable as a bootloader / table (esp_err = the dm_ba_err_t cause) */
    DM_OTA_E_INCOMPAT, /* a table the rules of 5.1 refuse (esp_err = the dm_ba_err_t cause) */
    DM_OTA_E_NEEDBL,   /* a table update, but the bootloader at 0x0 is older than generation 2 */
    DM_OTA_E_COMMIT,   /* the read-back is still wrong after the retries: the boot area is dirty, no reboot */
} dm_ota_err_t;

typedef struct {
    uint8_t state, err;
    uint8_t target; /* dm_ota_target_t */
    uint32_t size;
    uint32_t received; /* bytes in complete chunks received over USB */
    uint32_t written;  /* bytes written to flash */
    uint32_t esp_err;
    uint32_t gen;     /* bumped by every begin and abort: a task holding an older one lost its update */
    uint32_t touched; /* ms of the last progress or command, see dm_ota_touch */
    uint8_t pending;  /* the running image is not confirmed yet (dm_health): status byte 2; 0 = confirmed */
} dm_ota_t;

/* An update (BUSY or READY) with no progress and no command for this long is aborted by dm_ota_expire:
 * a host that vanished (killed mid-update) must not wedge the Mate until a restart. */
#define DM_OTA_TIMEOUT_MS 10000u

#define DM_OTA_BUFFERS 2 /* chunks received but not written yet, at most */

/* Boot-area commit and host-requested ROM reset are mutually exclusive. The caller serializes claims. */
typedef enum { DM_OTA_BOOT_IDLE, DM_OTA_BOOT_COMMIT, DM_OTA_BOOT_ROM } dm_ota_boot_t;
bool dm_ota_boot_claim(dm_ota_boot_t *gate, dm_ota_boot_t operation);

void dm_ota_init(dm_ota_t *o);

/* A new update of `size` bytes into a slot of `cap` bytes. Always accepted: an update in progress
 * (BUSY, READY, a stale one of a dead host) is dropped and this one starts over. → BUSY (or ERROR). */
bool dm_ota_begin(dm_ota_t *o, uint32_t size, uint32_t cap);
/* The same for a target: the capacity is the staging area's (DM_OTA_CAP_*), `cap` is ignored for the boot
 * area targets. */
bool dm_ota_begin_target(dm_ota_t *o, dm_ota_target_t target, uint32_t size, uint32_t cap);

/* How many bytes the next chunk to receive has: 0 = not ready for data (not READY, all received,
 * or both buffers full). Its buffer: (received / DM_OTA_CHUNK) % DM_OTA_BUFFERS. */
uint32_t dm_ota_expect(const dm_ota_t *o);
void dm_ota_received(dm_ota_t *o, uint32_t len); /* a complete chunk is in its buffer */

/* The OTA task's side. */
void dm_ota_ready(dm_ota_t *o);                 /* begin done → READY (only from BUSY: after an abort it stays IDLE) */
uint32_t dm_ota_to_write(const dm_ota_t *o);    /* bytes of the next received chunk to write (0 = none) */
void dm_ota_wrote(dm_ota_t *o, uint32_t len);   /* that chunk is in flash */
bool dm_ota_finish_ok(const dm_ota_t *o);       /* READY and the whole image written */
void dm_ota_finishing(dm_ota_t *o);             /* → BUSY while it verifies */
void dm_ota_fail(dm_ota_t *o, dm_ota_err_t err, uint32_t esp_err); /* → ERROR */
void dm_ota_done(dm_ota_t *o);                  /* → DONE */
void dm_ota_abort(dm_ota_t *o);                 /* → IDLE from every state (the task sees the new gen and drops its work) */
void dm_ota_touch(dm_ota_t *o, uint32_t now_ms);  /* progress or a command: restarts the timeout clock */
bool dm_ota_expire(dm_ota_t *o, uint32_t now_ms); /* the watchdog: aborts a BUSY / READY update silent for DM_OTA_TIMEOUT_MS */

/* "<BBBBIII": state, error, pending (1 = the running image awaits its confirmation, 0 = confirmed;
 * older firmware sends 0 here), target (older firmware: 0 = app), size, written, esp_err. */
void dm_ota_status_pack(const dm_ota_t *o, uint8_t out[DM_OTA_STATUS_SIZE]);

#ifdef __cplusplus
}
#endif
