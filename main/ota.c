/*
 * Firmware update over USB (no radio on this board): the host (tools/dmctl.py update) controls it
 * with DM_REQ_OTA and sends the app image in 4 KB chunks to the stream interface's bulk OUT
 * endpoint; this task writes them into the other app slot with esp_ota_* — the TinyUSB task only
 * receives them and checks the order (dm_ota.h). esp_ota_end verifies the image (checksum + SHA-256), the project name must be ours,
 * then it becomes the boot partition and the Mate reboots. Settings (NVS) are untouched.
 *
 * Rollback (CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE, effective with a bootloader built with it): a new
 * image boots once as "pending verify". It is confirmed when it is healthy (dm_health.h): the display
 * flushed its first frame, the power sampler's loop ran, and a USB host mounted the device — whatever
 * the hardware around it looks like (a missing INA228 or target does not count against the image).
 * If that does not happen within 60 s, or the image crashes or resets before, the bootloader goes back
 * to the previous image (after a restart done here in the first case).
 */
#include "ota.h"

#include <string.h>

#include "esp_app_desc.h"
#include "esp_log.h"
#include "esp_ota_ops.h"
#include "esp_system.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp_timer.h"
#include "bootarea.h"
#include "dm_health.h"
#include "tusb.h"
#include "ui.h"
#include "usb.h"

static const char *TAG = "ota";

enum { CMD_BEGIN = 1, CMD_CHUNK = 2, CMD_FINISH = 4 };

static dm_ota_t s_o;
static portMUX_TYPE s_mux = portMUX_INITIALIZER_UNLOCKED;
/* Internal RAM: the TinyUSB task receives a chunk into one while the OTA task writes the other. */
static uint8_t s_buf[DM_OTA_BUFFERS][DM_OTA_CHUNK];
static uint32_t s_fill; /* bytes of the chunk being received */
static TaskHandle_t s_task;
static const esp_partition_t *s_part;
static esp_ota_handle_t s_handle;
/* A boot area update (bootarea.h) in place of the app slot: its staging area is erased and receives the chunks. */
static bool s_boot_active;
static uint32_t s_cut_at; /* the test hook of the boot area commit (DM_REQ_OTA wValue 4, wIndex 0xC0DE) */
/* The boot area commit runs for seconds (erasing a partition, the table): the inactivity timeout and the health
 * restart must not fire in the middle of it. */
static dm_ota_boot_t s_boot_gate; /* under s_mux */
/* The commands. They are set together with the update's state in one critical section (a begin / finish
 * the task has not taken yet) and carry the update's generation: an abort or a new begin in between makes
 * them stale, and the task drops them. The task notification only wakes it up. */
static bool s_begin_pending, s_finish_pending;
static uint32_t s_begin_gen, s_finish_gen;

static uint32_t now_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

/* The health flags of the running image (dm_health), set by the display, the sampler and the USB
 * poll below; all under s_mux like the update's state, whose status byte says "pending". */
static dm_health_t s_h;
static volatile bool s_sampler_done; /* lock-free fast path of ota_health_sampler_loop */

void ota_health(uint8_t flag)
{
    taskENTER_CRITICAL(&s_mux);
    dm_health_set(&s_h, flag);
    taskEXIT_CRITICAL(&s_mux);
}

void ota_health_sampler_loop(void)
{
    if (s_sampler_done) {
        return;
    }
    taskENTER_CRITICAL(&s_mux);
    dm_health_sampler_loop(&s_h);
    s_sampler_done = !(dm_health_missing(&s_h) & DM_HEALTH_SAMPLER);
    taskEXIT_CRITICAL(&s_mux);
}

static uint32_t slot_size(void)
{
    const esp_partition_t *p = esp_ota_get_next_update_partition(NULL);
    return p ? (uint32_t)p->size : 0;
}

/* The update of generation `gen` failed (unless an abort / a new begin has taken it over meanwhile). */
static void fail(uint32_t gen, dm_ota_err_t err, esp_err_t e)
{
    ESP_LOGE(TAG, "update failed: %d (%s)", (int)err, esp_err_to_name(e));
    if (s_handle) {
        esp_ota_abort(s_handle);
        s_handle = 0;
    }
    taskENTER_CRITICAL(&s_mux);
    if (s_o.gen == gen) {
        dm_ota_fail(&s_o, err, (uint32_t)e);
    }
    taskEXIT_CRITICAL(&s_mux);
}

/* Confirms the new image when it is healthy, restarts into the previous one when it is not (60 s). */
static void check_health(bool *pending)
{
    if (!*pending) {
        return;
    }
    if (tud_mounted()) {
        ota_health(DM_HEALTH_USB);
    }
    taskENTER_CRITICAL(&s_mux);
    if (s_boot_gate != DM_OTA_BOOT_IDLE) {
        taskEXIT_CRITICAL(&s_mux);
        return;
    }
    dm_health_act_t act = dm_health_step(&s_h, now_ms());
    uint8_t missing = dm_health_missing(&s_h);
    if (act == DM_HEALTH_CONFIRM) {
        s_o.pending = 0;
    }
    taskEXIT_CRITICAL(&s_mux);
    if (act == DM_HEALTH_CONFIRM) {
        esp_ota_mark_app_valid_cancel_rollback();
        *pending = false;
        ESP_LOGI(TAG, "this firmware is confirmed (display, sampler and USB are up)");
    } else if (act == DM_HEALTH_RESTART) {
        ESP_LOGE(TAG, "not healthy within %u s (missing:%s%s%s): restarting into the previous firmware",
                 (unsigned)(DM_HEALTH_DEADLINE_MS / 1000), missing & DM_HEALTH_UI ? " display" : "",
                 missing & DM_HEALTH_SAMPLER ? " sampler" : "", missing & DM_HEALTH_USB ? " usb" : "");
        usb_restart(); /* the bootloader boots the previous image: this one was never confirmed */
    }
}

/* Takes the generation of the update if it is still the live one, under the lock. */
static bool alive(uint32_t gen)
{
    taskENTER_CRITICAL(&s_mux);
    bool ok = s_o.gen == gen && (s_o.state == DM_OTA_BUSY || s_o.state == DM_OTA_READY);
    taskEXIT_CRITICAL(&s_mux);
    return ok;
}

static void ota_task(void *arg)
{
    (void)arg;
    bool pending = s_o.pending; /* set by ota_start */
    for (;;) {
        /* Wakes at least every second: the watchdog of a host that went away has to run on its own. */
        uint32_t cmd = 0;
        xTaskNotifyWait(0, UINT32_MAX, &cmd, pdMS_TO_TICKS(pending ? 200 : 1000));
        check_health(&pending);

        /* Take what is pending, drop what an abort / new begin made stale; BEGIN and FINISH are decided
         * in one critical section with the state, so a command is never missed. */
        taskENTER_CRITICAL(&s_mux);
        bool expired = s_boot_gate != DM_OTA_BOOT_COMMIT && dm_ota_expire(&s_o, now_ms()); /* logged below: no logging inside a critical section */
        uint32_t gen = s_o.gen;
        bool live = s_o.state == DM_OTA_BUSY || s_o.state == DM_OTA_READY;
        bool begin = s_begin_pending && s_begin_gen == gen && s_o.state == DM_OTA_BUSY;
        bool finish = s_finish_pending && s_finish_gen == gen && s_o.state == DM_OTA_BUSY;
        uint32_t size = s_o.size;
        dm_ota_target_t target = (dm_ota_target_t)s_o.target;
        uint32_t cut_at = s_cut_at;
        s_begin_pending = s_finish_pending = false;
        taskEXIT_CRITICAL(&s_mux);
        if (expired) {
            ESP_LOGW(TAG, "update timed out (no data and no command for %u ms), aborted", (unsigned)DM_OTA_TIMEOUT_MS);
        }

        if (s_handle && (!live || begin)) { /* the slot of an update that is gone: unactivated */
            esp_ota_abort(s_handle);
            s_handle = 0;
        }
        if (!live || begin) {
            s_boot_active = false;
        }
        if (begin) {
            esp_err_t e;
            if (target == DM_OTA_T_APP) {
                s_part = esp_ota_get_next_update_partition(NULL);
                e = s_part ? esp_ota_begin(s_part, size, &s_handle) : ESP_ERR_NOT_FOUND;
                if (e == ESP_OK) {
                    ESP_LOGI(TAG, "update of %lu B into %s", (unsigned long)size, s_part->label);
                }
            } else {
                e = bootarea_stage_begin(target);
                s_boot_active = e == ESP_OK;
                if (e == ESP_OK) {
                    ESP_LOGI(TAG, "boot area update (%s) of %lu B staged", target == DM_OTA_T_TABLE ? "table" : "bootloader",
                             (unsigned long)size);
                }
            }
            if (e != ESP_OK) {
                s_handle = 0;
                fail(gen, DM_OTA_E_BEGIN, e);
                continue;
            }
            taskENTER_CRITICAL(&s_mux);
            if (s_o.gen == gen) {
                dm_ota_ready(&s_o);
                dm_ota_touch(&s_o, now_ms());
            }
            taskEXIT_CRITICAL(&s_mux);
            if (!alive(gen)) { /* aborted while the slot was erased */
                if (s_handle) {
                    esp_ota_abort(s_handle);
                }
                s_handle = 0;
                s_boot_active = false;
                continue;
            }
        }
        while (cmd & CMD_CHUNK) {
            taskENTER_CRITICAL(&s_mux);
            uint32_t len = s_o.gen == gen ? dm_ota_to_write(&s_o) : 0;
            uint32_t at = s_o.written;
            taskEXIT_CRITICAL(&s_mux);
            if (!len || !(s_handle || s_boot_active)) {
                break;
            }
            const uint8_t *chunk = s_buf[at / DM_OTA_CHUNK % DM_OTA_BUFFERS];
            esp_err_t e = s_boot_active ? bootarea_stage_write(target, at, chunk, len) : esp_ota_write(s_handle, chunk, len);
            if (e != ESP_OK) {
                fail(gen, DM_OTA_E_WRITE, e);
                break;
            }
            taskENTER_CRITICAL(&s_mux);
            if (s_o.gen == gen) {
                dm_ota_wrote(&s_o, len);
                dm_ota_touch(&s_o, now_ms());
            }
            taskEXIT_CRITICAL(&s_mux);
        }
        if (finish && s_boot_active) {
            s_boot_active = false;
            uint32_t detail = 0;
            dm_ota_err_t r = bootarea_commit(target, size, (int)cut_at, &detail);
            if (r == DM_OTA_OK) {
                ESP_LOGI(TAG, "boot area updated, rebooting");
            } else if (r == DM_OTA_E_SAME) {
                ESP_LOGI(TAG, "boot area already up to date");
            }
            if (r != DM_OTA_OK) {
                taskENTER_CRITICAL(&s_mux);
                dm_ota_fail(&s_o, r, detail);
                s_boot_gate = DM_OTA_BOOT_IDLE;
                taskEXIT_CRITICAL(&s_mux);
                continue; /* ROM download remains available to recover from a failed commit. */
            }
            taskENTER_CRITICAL(&s_mux);
            dm_ota_done(&s_o);
            taskEXIT_CRITICAL(&s_mux);
            ui_settings_flush();
            vTaskDelay(pdMS_TO_TICKS(1000));
            usb_restart();
        }
        if (finish && s_handle) {
            esp_err_t e = esp_ota_end(s_handle);
            s_handle = 0;
            if (e != ESP_OK) {
                fail(gen, DM_OTA_E_IMAGE, e);
                continue;
            }
            esp_app_desc_t d;
            e = esp_ota_get_partition_description(s_part, &d);
            if (e != ESP_OK || strncmp(d.project_name, esp_app_get_description()->project_name, sizeof d.project_name)) {
                fail(gen, DM_OTA_E_PROJECT, e);
                continue;
            }
            if (!alive(gen)) { /* aborted while it verified: the slot stays unactivated */
                continue;
            }
            e = esp_ota_set_boot_partition(s_part);
            if (e != ESP_OK) {
                fail(gen, DM_OTA_E_BOOT, e);
                continue;
            }
            ESP_LOGI(TAG, "%s %s written to %s, rebooting", d.project_name, d.version, s_part->label);
            taskENTER_CRITICAL(&s_mux);
            dm_ota_done(&s_o); /* the new image is the boot partition now: it boots whatever came since */
            taskEXIT_CRITICAL(&s_mux);
            ui_settings_flush();
            vTaskDelay(pdMS_TO_TICKS(1000)); /* the host reads DONE first, its request is long answered */
            usb_restart(); /* soft-disconnects first */
        }
    }
}

void ota_start(void)
{
    dm_ota_init(&s_o);
    esp_ota_img_states_t st;
    bool pending = esp_ota_get_state_partition(esp_ota_get_running_partition(), &st) == ESP_OK &&
                   st == ESP_OTA_IMG_PENDING_VERIFY;
    s_o.pending = pending;
    dm_health_init(&s_h, pending, now_ms());
    /* core 0: next to the INA228 sampler (core 1, ~65 % busy) an update took 16 s instead of 11 */
    xTaskCreatePinnedToCore(ota_task, "ota", 4096, NULL, 3, &s_task, 0);
}

size_t ota_status(uint8_t out[DM_OTA_STATUS_SIZE])
{
    taskENTER_CRITICAL(&s_mux);
    dm_ota_t o = s_o;
    taskEXIT_CRITICAL(&s_mux);
    dm_ota_status_pack(&o, out);
    return DM_OTA_STATUS_SIZE;
}

int ota_percent(void)
{
    taskENTER_CRITICAL(&s_mux);
    dm_ota_t o = s_o;
    taskEXIT_CRITICAL(&s_mux);
    bool running = (o.state == DM_OTA_BUSY || o.state == DM_OTA_READY) && o.size;
    return running ? (int)((uint64_t)o.written * 100 / o.size) : -1;
}

bool ota_begin(uint32_t size)
{
    return ota_begin_target(DM_OTA_T_APP, size, 0);
}

bool ota_begin_target(dm_ota_target_t target, uint32_t size, uint32_t cut_at)
{
    uint32_t cap = slot_size();
    taskENTER_CRITICAL(&s_mux);
    if (s_boot_gate != DM_OTA_BOOT_IDLE) {
        taskEXIT_CRITICAL(&s_mux);
        return false;
    }
    s_fill = 0;
    bool ok = dm_ota_begin_target(&s_o, target, size, cap); /* always: a stale update is replaced */
    s_cut_at = cut_at;
    dm_ota_touch(&s_o, now_ms());
    bool go = ok && s_o.state == DM_OTA_BUSY;
    s_begin_pending = go;
    s_finish_pending = false;
    s_begin_gen = s_o.gen;
    taskEXIT_CRITICAL(&s_mux);
    if (go) {
        xTaskNotify(s_task, CMD_BEGIN, eSetBits);
    }
    return ok;
}

void ota_rx(const uint8_t *d, uint32_t n)
{
    taskENTER_CRITICAL(&s_mux);
    uint32_t want = dm_ota_expect(&s_o);
    uint8_t *buf = s_buf[s_o.received / DM_OTA_CHUNK % DM_OTA_BUFFERS];
    bool ok = want && s_fill + n <= want;
    if (!ok && s_o.state == DM_OTA_READY) {
        dm_ota_fail(&s_o, DM_OTA_E_DATA, 0); /* more than announced, or with both buffers full */
    }
    taskEXIT_CRITICAL(&s_mux);
    if (!ok) {
        s_fill = 0;
        return;
    }
    memcpy(buf + s_fill, d, n);
    s_fill += n;
    if (s_fill == want) {
        s_fill = 0;
        taskENTER_CRITICAL(&s_mux);
        dm_ota_received(&s_o, want);
        dm_ota_touch(&s_o, now_ms());
        taskEXIT_CRITICAL(&s_mux);
        xTaskNotify(s_task, CMD_CHUNK, eSetBits);
    }
}

bool ota_finish(void)
{
    taskENTER_CRITICAL(&s_mux);
    bool ok = s_boot_gate == DM_OTA_BOOT_IDLE && dm_ota_finish_ok(&s_o);
    if (ok && s_o.target != DM_OTA_T_APP) {
        ok = dm_ota_boot_claim(&s_boot_gate, DM_OTA_BOOT_COMMIT);
    }
    if (ok) {
        dm_ota_finishing(&s_o); /* BUSY while it verifies; the command is set in the same section */
        dm_ota_touch(&s_o, now_ms());
        s_finish_pending = true;
        s_finish_gen = s_o.gen;
    }
    taskEXIT_CRITICAL(&s_mux);
    if (ok) {
        xTaskNotify(s_task, CMD_FINISH, eSetBits);
    }
    return ok;
}

void ota_abort(void)
{
    taskENTER_CRITICAL(&s_mux);
    if (s_boot_gate != DM_OTA_BOOT_COMMIT) {
        dm_ota_abort(&s_o);
    }
    taskEXIT_CRITICAL(&s_mux);
}


bool ota_claim_rom_reboot(void)
{
    taskENTER_CRITICAL(&s_mux);
    bool ok = dm_ota_boot_claim(&s_boot_gate, DM_OTA_BOOT_ROM);
    taskEXIT_CRITICAL(&s_mux);
    return ok;
}
