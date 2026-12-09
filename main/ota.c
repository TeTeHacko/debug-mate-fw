/*
 * Firmware update over USB (no radio on this board): the host (tools/dmctl.py update) controls it
 * with DM_REQ_OTA and sends the app image in 4 KB chunks to the stream interface's bulk OUT
 * endpoint; this task writes them into the other app slot with esp_ota_* — the TinyUSB task only
 * receives them and checks the order (dm_ota.h). esp_ota_end verifies the image (checksum + SHA-256), the project name must be ours,
 * then it becomes the boot partition and the Mate reboots. Settings (NVS) are untouched.
 *
 * Rollback (CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE, effective with a bootloader built with it): a new
 * image boots once as "pending verify" and is confirmed when the USB host enumerates it — the only
 * way to update it again; if it crashes or resets before that, the bootloader goes back.
 */
#include "ota.h"

#include <string.h>

#include "esp_app_desc.h"
#include "esp_log.h"
#include "esp_ota_ops.h"
#include "esp_system.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "tusb.h"
#include "ui.h"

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

static uint32_t slot_size(void)
{
    const esp_partition_t *p = esp_ota_get_next_update_partition(NULL);
    return p ? (uint32_t)p->size : 0;
}

static void fail(dm_ota_err_t err, esp_err_t e)
{
    ESP_LOGE(TAG, "update failed: %d (%s)", (int)err, esp_err_to_name(e));
    if (s_handle) {
        esp_ota_abort(s_handle);
        s_handle = 0;
    }
    taskENTER_CRITICAL(&s_mux);
    dm_ota_fail(&s_o, err, (uint32_t)e);
    taskEXIT_CRITICAL(&s_mux);
}

static void set_state(void (*fn)(dm_ota_t *))
{
    taskENTER_CRITICAL(&s_mux);
    fn(&s_o);
    taskEXIT_CRITICAL(&s_mux);
}

static void mark_valid_when_mounted(bool *pending)
{
    if (*pending && tud_mounted()) {
        esp_ota_mark_app_valid_cancel_rollback();
        *pending = false;
        ESP_LOGI(TAG, "this firmware is confirmed (USB host enumerated it)");
    }
}

static void ota_task(void *arg)
{
    (void)arg;
    esp_ota_img_states_t st;
    bool pending = esp_ota_get_state_partition(esp_ota_get_running_partition(), &st) == ESP_OK &&
                   st == ESP_OTA_IMG_PENDING_VERIFY;
    for (;;) {
        uint32_t cmd = 0;
        xTaskNotifyWait(0, UINT32_MAX, &cmd, pending ? pdMS_TO_TICKS(200) : portMAX_DELAY);
        mark_valid_when_mounted(&pending);
        if (cmd & CMD_BEGIN) {
            if (s_handle) {
                esp_ota_abort(s_handle);
                s_handle = 0;
            }
            s_part = esp_ota_get_next_update_partition(NULL);
            esp_err_t e = s_part ? esp_ota_begin(s_part, s_o.size, &s_handle) : ESP_ERR_NOT_FOUND;
            if (e != ESP_OK) {
                s_handle = 0;
                fail(DM_OTA_E_BEGIN, e);
                continue;
            }
            ESP_LOGI(TAG, "update of %lu B into %s", (unsigned long)s_o.size, s_part->label);
            set_state(dm_ota_ready);
        }
        while (cmd & CMD_CHUNK) {
            taskENTER_CRITICAL(&s_mux);
            uint32_t len = dm_ota_to_write(&s_o);
            uint32_t at = s_o.written;
            taskEXIT_CRITICAL(&s_mux);
            if (!len) {
                break;
            }
            esp_err_t e = esp_ota_write(s_handle, s_buf[at / DM_OTA_CHUNK % DM_OTA_BUFFERS], len);
            if (e != ESP_OK) {
                fail(DM_OTA_E_WRITE, e);
                break;
            }
            taskENTER_CRITICAL(&s_mux);
            dm_ota_wrote(&s_o, len);
            taskEXIT_CRITICAL(&s_mux);
        }
        if (cmd & CMD_FINISH) {
            esp_err_t e = esp_ota_end(s_handle);
            s_handle = 0;
            if (e != ESP_OK) {
                fail(DM_OTA_E_IMAGE, e);
                continue;
            }
            esp_app_desc_t d;
            e = esp_ota_get_partition_description(s_part, &d);
            if (e != ESP_OK || strncmp(d.project_name, esp_app_get_description()->project_name, sizeof d.project_name)) {
                fail(DM_OTA_E_PROJECT, e);
                continue;
            }
            e = esp_ota_set_boot_partition(s_part);
            if (e != ESP_OK) {
                fail(DM_OTA_E_BOOT, e);
                continue;
            }
            ESP_LOGI(TAG, "%s %s written to %s, rebooting", d.project_name, d.version, s_part->label);
            set_state(dm_ota_done);
            ui_settings_flush();
            vTaskDelay(pdMS_TO_TICKS(1000)); /* the host reads DONE first */
            esp_restart();
        }
    }
}

void ota_start(void)
{
    dm_ota_init(&s_o);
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
    uint32_t cap = slot_size();
    s_fill = 0;
    taskENTER_CRITICAL(&s_mux);
    bool ok = dm_ota_begin(&s_o, size, cap);
    bool go = ok && s_o.state == DM_OTA_BUSY;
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
        taskEXIT_CRITICAL(&s_mux);
        xTaskNotify(s_task, CMD_CHUNK, eSetBits);
    }
}

bool ota_finish(void)
{
    taskENTER_CRITICAL(&s_mux);
    bool ok = dm_ota_finish_ok(&s_o);
    if (ok) {
        dm_ota_finishing(&s_o); /* BUSY while it verifies */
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
    dm_ota_abort(&s_o);
    taskEXIT_CRITICAL(&s_mux);
}
