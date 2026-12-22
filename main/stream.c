/*
 * Sample stream: the sampler packs every sample into fixed 512 B frames (dm_stream) and
 * submits them here; a small task feeds them to the second vendor interface (bulk IN 0x84,
 * 4th and last data IN endpoint of the S3). A queue of STREAM_QUEUE frames (~260 ms at 5 kS/s)
 * absorbs host scheduling jitter; when the host does not read, frames are dropped on the device
 * and the host sees a gap in seq. Streaming is off until the host enables it (DM_REQ_STREAM).
 */
#include "stream.h"

#include "esp_log.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "tusb.h"
#include "usb.h"

static const char *TAG = "stream";

#define STREAM_QUEUE 32

static QueueHandle_t s_q;
static SemaphoreHandle_t s_tx_done;
static volatile bool s_enabled;
static volatile uint8_t s_session;
static volatile uint32_t s_frames, s_dropped;

uint8_t stream_enable(bool on)
{
    if (on) {
        s_session++; /* the sampler restarts its packer when it sees a new session */
    }
    s_enabled = on;
    xQueueReset(s_q);
    xSemaphoreGive(s_tx_done);
    ESP_LOGI(TAG, "%s (session %u)", on ? "on" : "off", s_session);
    return s_session;
}

bool stream_enabled(void) { return s_enabled; }
uint8_t stream_session(void) { return s_session; }

void stream_submit(const uint8_t frame[DM_STREAM_FRAME_SIZE])
{
    if (s_enabled && xQueueSend(s_q, frame, 0) != pdTRUE) {
        s_dropped++;
    }
}

void stream_tx_done(void) { xSemaphoreGive(s_tx_done); }

void stream_counters(uint32_t *frames, uint32_t *dropped)
{
    *frames = s_frames;
    *dropped = s_dropped;
}

static void stream_task(void *arg)
{
    (void)arg;
    static uint8_t frame[DM_STREAM_FRAME_SIZE];
    for (;;) {
        xQueueReceive(s_q, frame, portMAX_DELAY);
        /* Previous transfer still pending (host not reading yet) → wait; checked via the stack's
         * own busy flag, so a bus reset in between cannot leave us waiting forever. */
        while (s_enabled && frame[DM_STREAM_SESSION_OFFSET] == s_session &&
               tud_vendor_n_mounted(USB_VENDOR_STREAM) && tud_vendor_n_write_available(USB_VENDOR_STREAM) == 0) {
            xSemaphoreTake(s_tx_done, pdMS_TO_TICKS(50));
        }
        if (!s_enabled || frame[DM_STREAM_SESSION_OFFSET] != s_session) {
            continue;
        }
        if (!tud_vendor_n_mounted(USB_VENDOR_STREAM)) {
            s_dropped++;
            continue;
        }
        if (tud_vendor_n_write(USB_VENDOR_STREAM, frame, DM_STREAM_FRAME_SIZE) == DM_STREAM_FRAME_SIZE) {
            s_frames++;
        } else {
            s_dropped++;
        }
    }
}

void stream_start(void)
{
    s_q = xQueueCreate(STREAM_QUEUE, DM_STREAM_FRAME_SIZE);
    s_tx_done = xSemaphoreCreateBinary();
    /* Core 1 below the sampler (6) and TinyUSB (7): it only copies 512 B per 8 ms (see usb.c). */
    xTaskCreatePinnedToCore(stream_task, "stream", 3072, NULL, 5, NULL, 1);
}
