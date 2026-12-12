/*
 * The core dump of the last crash: ESP-IDF writes it into the "coredump" partition when the
 * firmware panics (ELF: every task's stack and registers, the panic reason). The summary — task,
 * PC, backtrace, reason, the app's ELF SHA — is read once at boot in a task of its own (it parses
 * the dump: too much stack for the TinyUSB task) and then served by DM_REQ_COREDUMP; the whole dump
 * is read with DM_REQ_COREDUMP_READ (dmctl coredump decodes and saves it). Erase and the crash test
 * run in a task too.
 */
#include "coredump.h"

#include <string.h>

#include "esp_core_dump.h"
#include "esp_flash.h"
#include "esp_log.h"
#include "esp_partition.h"
#include "esp_system.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "usb.h"

static const char *TAG = "coredump";

static char s_text[512];
static volatile bool s_ready;
/* The stored dump in flash (size 0 = none): set by this module's task, read by TinyUSB's
 * (coredump_read) — always as a pair, under s_dump_mux. */
static portMUX_TYPE s_dump_mux = portMUX_INITIALIZER_UNLOCKED;
static size_t s_addr, s_size;

static void set_dump(size_t addr, size_t size)
{
    taskENTER_CRITICAL(&s_dump_mux);
    s_addr = addr;
    s_size = size;
    taskEXIT_CRITICAL(&s_dump_mux);
}

enum { CMD_SCAN = 1, CMD_ERASE = 2, CMD_CRASH = 4 };
static TaskHandle_t s_task;

static void scan(void)
{
    static dm_coredump_t c;
    memset(&c, 0, sizeof c);
    set_dump(0, 0);
    size_t addr = 0, size = 0;
    if (!esp_partition_find_first(ESP_PARTITION_TYPE_DATA, ESP_PARTITION_SUBTYPE_DATA_COREDUMP, NULL)) {
        c.state = DM_COREDUMP_NO_PARTITION;
    } else if (esp_core_dump_image_get(&addr, &size) != ESP_OK || size == 0) {
        c.state = DM_COREDUMP_NONE;
    } else if (esp_core_dump_image_check() != ESP_OK) {
        c.state = DM_COREDUMP_CORRUPT;
        c.size = (uint32_t)size;
        set_dump(addr, size);
    } else {
        static esp_core_dump_summary_t sm;
        c.state = DM_COREDUMP_OK;
        c.size = (uint32_t)size;
        set_dump(addr, size);
        if (esp_core_dump_get_summary(&sm) == ESP_OK) {
            memcpy(c.task, sm.exc_task, sizeof c.task - 1);
            c.pc = sm.exc_pc;
            c.depth = sm.exc_bt_info.depth < DM_COREDUMP_BT_MAX ? sm.exc_bt_info.depth : DM_COREDUMP_BT_MAX;
            memcpy(c.bt, sm.exc_bt_info.bt, c.depth * sizeof c.bt[0]);
            c.corrupted = sm.exc_bt_info.corrupted;
            c.exc_cause = sm.ex_info.exc_cause;
            c.exc_vaddr = sm.ex_info.exc_vaddr;
            memcpy(c.elf_sha, sm.app_elf_sha256, sizeof c.elf_sha - 1);
        }
        if (esp_core_dump_get_panic_reason(c.reason, sizeof c.reason) != ESP_OK) {
            c.reason[0] = 0;
        }
        ESP_LOGW(TAG, "a core dump is stored: %s at 0x%08lx (%s)", c.task, (unsigned long)c.pc, c.reason);
    }
    s_ready = false;
    dm_coredump_text(&c, s_text, sizeof s_text);
    s_ready = true;
}

static void coredump_task(void *arg)
{
    (void)arg;
    for (;;) {
        uint32_t cmd = 0;
        xTaskNotifyWait(0, UINT32_MAX, &cmd, portMAX_DELAY);
        if (cmd & CMD_ERASE) {
            set_dump(0, 0); /* no read of the flash being erased */
            esp_err_t e = esp_core_dump_image_erase();
            ESP_LOGI(TAG, "erase: %s", esp_err_to_name(e));
            cmd |= CMD_SCAN;
        }
        if (cmd & CMD_SCAN) {
            scan();
        }
        if (cmd & CMD_CRASH) {
            vTaskDelay(pdMS_TO_TICKS(200)); /* the request's answer gets out first */
            usb_detach(); /* off the bus before the panic writes its dump: the host sees a clean detach */
            esp_system_abort("crash test (dmctl coredump --crash-test)");
        }
    }
}

void coredump_start(void)
{
    strcpy(s_text, "state=none\n");
    xTaskCreatePinnedToCore(coredump_task, "coredump", 6144, NULL, 2, &s_task, 0);
    xTaskNotify(s_task, CMD_SCAN, eSetBits);
}

size_t coredump_info(char *out, size_t cap)
{
    if (!s_ready || cap == 0) {
        return 0;
    }
    size_t n = strnlen(s_text, sizeof s_text);
    n = n < cap ? n : cap;
    memcpy(out, s_text, n);
    return n;
}

size_t coredump_read(uint32_t off, uint8_t *out, size_t n)
{
    taskENTER_CRITICAL(&s_dump_mux);
    size_t addr = s_addr, size = s_size;
    taskEXIT_CRITICAL(&s_dump_mux);
    if (!size || off >= size) {
        return 0;
    }
    n = n < size - off ? n : size - off;
    return esp_flash_read(NULL, out, (uint32_t)(addr + off), (uint32_t)n) == ESP_OK ? n : 0;
}

void coredump_erase(void)
{
    xTaskNotify(s_task, CMD_ERASE, eSetBits);
}

void coredump_crash_test(void)
{
    xTaskNotify(s_task, CMD_CRASH, eSetBits);
}
