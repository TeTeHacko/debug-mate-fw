#include "dispview.h"

#include <stdio.h>
#include <string.h>

#include "bridge.h"
#include "dm_display.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"

static const char *TAG = "dispview";

#define CAP (320 * 240) /* the largest mode taken (pixels) */

static dm_disp_rx_t *s_rx;
static dm_disp_screen_t s_scr;
static SemaphoreHandle_t s_lock; /* `shown` / `shown_pal`: the UI scales them, the bridge copies into them */
static volatile bool s_active, s_new;
static uint32_t s_fps_frames;
static int64_t s_fps_t;
static float s_fps;

void dispview_init(void)
{
    s_rx = heap_caps_malloc(sizeof *s_rx, MALLOC_CAP_SPIRAM);
    uint8_t *build = heap_caps_malloc(CAP, MALLOC_CAP_SPIRAM);
    uint8_t *shown = heap_caps_malloc(CAP, MALLOC_CAP_SPIRAM);
    s_lock = xSemaphoreCreateMutex();
    if (!s_rx || !build || !shown || !s_lock) {
        ESP_LOGE(TAG, "no memory: the display view is off");
        s_rx = NULL;
        return;
    }
    dm_disp_rx_init(s_rx);
    dm_disp_screen_init(&s_scr, build, shown, CAP);
}

void dispview_set_active(bool on)
{
    if (!s_rx || on == s_active) {
        return;
    }
    if (on) {
        dm_disp_rx_init(s_rx); /* a fresh start: the bridge task does not feed while inactive */
        s_active = true;
        static const uint8_t hello[] = "\0hello\r\n"; /* + the terminating 0 of the literal */
        bridge_write(hello, sizeof hello);            /* the board answers with its mode and a whole frame */
    } else {
        s_active = false;
    }
}

bool dispview_active(void)
{
    return s_active;
}

void dispview_feed(const uint8_t *data, size_t n)
{
    if (!s_active || !s_rx) {
        return;
    }
    bool may = xSemaphoreTake(s_lock, 0) == pdTRUE; /* never wait: the UART must be read on time */
    for (size_t i = 0; i < n; i++) {
        if (dm_disp_rx_byte(s_rx, data[i]) == DM_DISP_RX_PACKET &&
            dm_disp_screen_apply(&s_scr, s_rx->type, s_rx->payload, s_rx->payload_len, may) && may) {
            s_new = true;
        }
    }
    if (may) {
        if (dm_disp_screen_publish(&s_scr)) {
            s_new = true;
        }
        xSemaphoreGive(s_lock);
    }
}

bool dispview_render(uint16_t *dst, int dst_w, int dst_h)
{
    if (!s_new || !s_rx) {
        return false;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    s_new = false;
    int ow, oh;
    dm_disp_fit(s_scr.w, s_scr.h, s_scr.aspect_w, s_scr.aspect_h, dst_w, dst_h, &ow, &oh);
    int x0 = (dst_w - ow) / 2, y0 = (dst_h - oh) / 2;
    static int last_ow, last_oh;
    if (ow != last_ow || oh != last_oh) { /* another size: clear the borders */
        memset(dst, 0, (size_t)dst_w * dst_h * sizeof *dst);
        last_ow = ow;
        last_oh = oh;
    }
    dm_disp_scale565(&s_scr, dst + (size_t)y0 * dst_w + x0, dst_w, ow, oh);
    xSemaphoreGive(s_lock);
    s_fps_frames++;
    int64_t now = esp_timer_get_time();
    if (now - s_fps_t >= 1000000) {
        s_fps = (float)s_fps_frames * 1e6f / (float)(now - s_fps_t);
        s_fps_frames = 0;
        s_fps_t = now;
    }
    return true;
}

bool dispview_have_frame(void)
{
    return s_scr.have;
}

void dispview_key_tap(uint8_t usage)
{
    uint8_t out[2 * DM_DISP_WIRE_MAX(5)];
    size_t n = dm_disp_key(usage, true, out, sizeof out);
    n += dm_disp_key(usage, false, out + n, sizeof out - n);
    bridge_write(out, n);
}

void dispview_status(char *out, size_t n)
{
    if (!s_scr.have) {
        snprintf(out, n, "no frames at %lu Bd\n(the board's rate: dmctl baud N)",
                 (unsigned long)bridge_get_baud());
        return;
    }
    snprintf(out, n, "%ux%u  %.0f fps  lost %lu  errors %lu", s_scr.w, s_scr.h, (double)s_fps,
             (unsigned long)s_scr.lost, (unsigned long)(s_scr.bad + (s_rx ? s_rx->errors : 0)));
}
