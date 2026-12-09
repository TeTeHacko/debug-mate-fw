/*
 * CMSIS-DAP v2 transport: vendor bulk without FIFO (each USB transfer = one DAP request,
 * tud_vendor_rx_cb). Packets go through a queue to a task that calls DAP_ExecuteCommand and sends
 * the response as one IN transfer. DAP_TransferAbort is handled right in the callback (like DAPLink).
 */
#include "dap_usb.h"

#include <string.h>

#include "DAP.h"
#include "DAP_config.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "ota.h"
#include "stream.h"
#include "tusb.h"
#include "usb.h"

static const char *TAG = "dap";

typedef struct {
    uint16_t len;
    uint8_t data[DAP_PACKET_SIZE];
} dap_pkt_t;

static QueueHandle_t s_rx;
static SemaphoreHandle_t s_tx_done;

/* An exclusive job of the Mate itself (target identification) run by the DAP task between host
 * sessions, so it never interleaves with OpenOCD's commands. */
/* A job for the DAP task between host sessions (dap_run_exclusive). Its state changes under s_job_mux:
 * the caller may cancel it only while it is still pending; once the DAP task has started it, the
 * caller waits for it to finish (a job is short), so a timed-out job can neither drop the next
 * caller's job nor write into a result the caller has already reused. */
typedef enum { JOB_NONE, JOB_PENDING, JOB_RUNNING } job_state_t;
static portMUX_TYPE s_job_mux = portMUX_INITIALIZER_UNLOCKED;
static volatile job_state_t s_job_state;
static void (*s_job)(void *);
static void *s_job_arg;
static SemaphoreHandle_t s_job_done, s_job_lock;
static volatile int64_t s_last_host_us;
static volatile uint32_t s_bytes; /* DAP request + response bytes, running (the menu's throughput) */

uint32_t dap_bytes(void)
{
    return s_bytes;
}
#define HOST_QUIET_US 1000000 /* no host packet for 1 s and no debug port connected = idle */

/* IN transfer finished (TinyUSB task) → the next response may go out. Waiting on this instead
 * of polling with vTaskDelay(1): a 1 ms tick per busy endpoint cut SWD throughput from ~140 to
 * ~54 KiB/s once DAP and TinyUSB shared a core (measured). */
void tud_vendor_tx_cb(uint8_t idx, uint32_t sent_bytes)
{
    (void)sent_bytes;
    if (idx == USB_VENDOR_STREAM) {
        stream_tx_done();
        return;
    }
    xSemaphoreGive(s_tx_done);
}

#if CFG_TUD_API_V0_19_COMPAT
void tud_vendor_rx_cb(uint8_t idx, const uint8_t *buffer, uint16_t bufsize)
#else
void tud_vendor_rx_cb(uint8_t idx, const uint8_t *buffer, uint32_t bufsize)
#endif
{
    if (idx == USB_VENDOR_STREAM && buffer && bufsize) {
        ota_rx(buffer, bufsize); /* the stream interface's OUT endpoint carries firmware updates */
        return;
    }
    if (idx != USB_VENDOR_DAP || bufsize == 0 || buffer == NULL) {
        return;
    }
    if (buffer[0] == ID_DAP_TransferAbort) {
        DAP_TransferAbort = 1U;
        return;
    }
    dap_pkt_t p = {.len = (uint16_t)(bufsize > DAP_PACKET_SIZE ? DAP_PACKET_SIZE : bufsize)};
    memcpy(p.data, buffer, p.len);
    if (xQueueSend(s_rx, &p, 0) != pdTRUE) {
        ESP_LOGW(TAG, "DAP queue full, packet dropped");
    }
}

static bool host_idle(void)
{
    return DAP_Data.debug_port == DAP_PORT_DISABLED && esp_timer_get_time() - s_last_host_us > HOST_QUIET_US &&
           uxQueueMessagesWaiting(s_rx) == 0;
}

static void dap_task(void *arg)
{
    (void)arg;
    static dap_pkt_t req;
    static uint8_t resp[DAP_PACKET_SIZE];
    for (;;) {
        if (xQueueReceive(s_rx, &req, pdMS_TO_TICKS(s_job_state == JOB_PENDING ? 50 : 1000)) != pdTRUE) {
            if (s_job_state == JOB_PENDING && host_idle()) {
                void (*fn)(void *) = NULL;
                void *fn_arg = NULL;
                taskENTER_CRITICAL(&s_job_mux);
                if (s_job_state == JOB_PENDING) { /* not cancelled meanwhile */
                    s_job_state = JOB_RUNNING;
                    fn = s_job;
                    fn_arg = s_job_arg;
                }
                taskEXIT_CRITICAL(&s_job_mux);
                if (fn) {
                    fn(fn_arg);
                    taskENTER_CRITICAL(&s_job_mux);
                    s_job_state = JOB_NONE;
                    taskEXIT_CRITICAL(&s_job_mux);
                    xSemaphoreGive(s_job_done);
                }
            }
            continue;
        }
        s_last_host_us = esp_timer_get_time();
        uint32_t n = DAP_ExecuteCommand(req.data, resp) & 0xFFFFU;
        s_bytes += req.len + n;
        /* Previous response still on the wire → wait for its completion (tud_vendor_tx_cb wakes us).
         * Asked from the stack's own busy flag: a flag of our own stayed set when the host
         * disconnected or reset the bus mid-transfer, and the first request after reconnecting
         * then waited forever for a completion that never came. */
        while (tud_vendor_n_mounted(USB_VENDOR_DAP) && tud_vendor_n_write_available(USB_VENDOR_DAP) == 0) {
            xSemaphoreTake(s_tx_done, pdMS_TO_TICKS(10));
        }
        while (tud_vendor_n_mounted(USB_VENDOR_DAP) && tud_vendor_n_write(USB_VENDOR_DAP, resp, n) == 0) {
            xSemaphoreTake(s_tx_done, pdMS_TO_TICKS(1));
        }
    }
}

bool dap_run_exclusive(void (*fn)(void *), void *arg, uint32_t timeout_ms)
{
    xSemaphoreTake(s_job_lock, portMAX_DELAY);
    xSemaphoreTake(s_job_done, 0); /* never stale (a started job is always waited for); belt and braces */
    taskENTER_CRITICAL(&s_job_mux);
    s_job = fn;
    s_job_arg = arg;
    s_job_state = JOB_PENDING;
    taskEXIT_CRITICAL(&s_job_mux);
    bool ok = xSemaphoreTake(s_job_done, pdMS_TO_TICKS(timeout_ms)) == pdTRUE;
    if (!ok) {
        taskENTER_CRITICAL(&s_job_mux);
        bool cancelled = s_job_state == JOB_PENDING; /* the host stayed busy: it never started */
        if (cancelled) {
            s_job_state = JOB_NONE;
        }
        taskEXIT_CRITICAL(&s_job_mux);
        if (!cancelled) { /* started right at the deadline: let it finish, its result is valid */
            xSemaphoreTake(s_job_done, portMAX_DELAY);
            ok = true;
        }
    }
    xSemaphoreGive(s_job_lock);
    return ok;
}

bool dap_host_active(void)
{
    return !host_idle();
}

bool dap_host_waiting(void)
{
    return uxQueueMessagesWaiting(s_rx) > 0;
}

uint32_t dap_exec(const uint8_t *request, uint8_t *response)
{
    return DAP_ExecuteCommand(request, response) & 0xFFFFU;
}

void dap_start(void)
{
    DAP_Setup();
    s_rx = xQueueCreate(DAP_PACKET_COUNT, sizeof(dap_pkt_t));
    s_tx_done = xSemaphoreCreateBinary();
    s_job_done = xSemaphoreCreateBinary();
    s_job_lock = xSemaphoreCreateMutex();
    /* Higher priority than UI/measurement: SWD timing and debugger responsiveness. */
    xTaskCreatePinnedToCore(dap_task, "dap", 4096, NULL, 10, NULL, 0); /* core 0, TinyUSB on core 1 (usb.c) */
    ESP_LOGI(TAG, "CMSIS-DAP v2 (SWD) ready");
}
