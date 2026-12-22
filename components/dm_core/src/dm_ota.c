#include "dm_ota.h"

#include <string.h>

bool dm_ota_boot_claim(dm_ota_boot_t *gate, dm_ota_boot_t operation)
{
    if (*gate != DM_OTA_BOOT_IDLE) {
        return false;
    }
    *gate = operation;
    return true;
}

void dm_ota_init(dm_ota_t *o)
{
    memset(o, 0, sizeof *o);
}

/* Clean slate, but the generation moves on and the clock stays. */
static void restart(dm_ota_t *o)
{
    uint32_t gen = o->gen + 1, touched = o->touched;
    uint8_t pending = o->pending; /* about the running image, not the update */
    dm_ota_init(o);
    o->gen = gen;
    o->touched = touched;
    o->pending = pending;
}

bool dm_ota_begin(dm_ota_t *o, uint32_t size, uint32_t cap)
{
    return dm_ota_begin_target(o, DM_OTA_T_APP, size, cap);
}

bool dm_ota_begin_target(dm_ota_t *o, dm_ota_target_t target, uint32_t size, uint32_t cap)
{
    restart(o);
    o->target = (uint8_t)target;
    if (target == DM_OTA_T_BOOTLOADER) {
        cap = DM_OTA_CAP_BOOTLOADER;
    } else if (target == DM_OTA_T_TABLE) {
        cap = DM_OTA_CAP_TABLE;
    }
    o->size = size;
    if (size == 0 || size > cap) {
        dm_ota_fail(o, DM_OTA_E_SIZE, 0);
        return true; /* accepted, the status says why it failed */
    }
    o->state = DM_OTA_BUSY;
    return true;
}

uint32_t dm_ota_expect(const dm_ota_t *o)
{
    if (o->state != DM_OTA_READY || o->received >= o->size ||
        o->received - o->written >= DM_OTA_BUFFERS * DM_OTA_CHUNK) {
        return 0;
    }
    uint32_t left = o->size - o->received;
    return left < DM_OTA_CHUNK ? left : DM_OTA_CHUNK;
}

void dm_ota_received(dm_ota_t *o, uint32_t len)
{
    o->received += len;
}

void dm_ota_ready(dm_ota_t *o)
{
    if (o->state == DM_OTA_BUSY) {
        o->state = DM_OTA_READY;
    }
}

uint32_t dm_ota_to_write(const dm_ota_t *o)
{
    if (o->state != DM_OTA_READY || o->written >= o->received) {
        return 0;
    }
    uint32_t left = o->received - o->written;
    return left < DM_OTA_CHUNK ? left : DM_OTA_CHUNK;
}

void dm_ota_wrote(dm_ota_t *o, uint32_t len)
{
    o->written += len;
}

bool dm_ota_finish_ok(const dm_ota_t *o)
{
    return o->state == DM_OTA_READY && o->written == o->size;
}

void dm_ota_finishing(dm_ota_t *o)
{
    o->state = DM_OTA_BUSY;
}

void dm_ota_fail(dm_ota_t *o, dm_ota_err_t err, uint32_t esp_err)
{
    o->state = DM_OTA_ERROR;
    o->err = (uint8_t)err;
    o->esp_err = esp_err;
}

void dm_ota_done(dm_ota_t *o)
{
    o->state = DM_OTA_DONE;
}

void dm_ota_abort(dm_ota_t *o)
{
    restart(o);
}

void dm_ota_touch(dm_ota_t *o, uint32_t now_ms)
{
    o->touched = now_ms;
}

bool dm_ota_expire(dm_ota_t *o, uint32_t now_ms)
{
    bool t = (o->state == DM_OTA_BUSY || o->state == DM_OTA_READY) && now_ms - o->touched >= DM_OTA_TIMEOUT_MS;
    if (t) {
        dm_ota_abort(o);
    }
    return t;
}

static uint8_t *put_u32(uint8_t *p, uint32_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
    p[2] = (uint8_t)(v >> 16);
    p[3] = (uint8_t)(v >> 24);
    return p + 4;
}

void dm_ota_status_pack(const dm_ota_t *o, uint8_t out[DM_OTA_STATUS_SIZE])
{
    out[0] = o->state;
    out[1] = o->err;
    out[2] = o->pending ? 1 : 0;
    out[3] = o->target;
    uint8_t *p = put_u32(out + 4, o->size);
    p = put_u32(p, o->written);
    put_u32(p, o->esp_err);
}
