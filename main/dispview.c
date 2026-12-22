#include "dispview.h"

#include <stdatomic.h>
#include <stdio.h>
#include <string.h>

#include "bridge.h"
#include "dm_display.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "miniz.h" /* the ROM's tinfl */
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/stream_buffer.h"
#include "freertos/task.h"

static const char *TAG = "dispview";

#define CAP (320 * 240) /* the largest mode taken (pixels) */
#define QUEUE (64 * 1024) /* bytes between the bridge task and the decoder: ~130 ms at 5 Mbaud */

static dm_disp_rx_t *s_rx;
static dm_disp_screen_t s_scr;
static SemaphoreHandle_t s_lock; /* `shown` / `shown_pal`: the UI scales them, the bridge copies into them */
static atomic_bool s_active;
static bool s_new; /* under s_lock */
static volatile bool s_reset;
static StaticSemaphore_t s_key_lock_mem;
static SemaphoreHandle_t s_key_lock;
static StreamBufferHandle_t s_q; /* the bridge task only copies into it: reading the UART never waits */
static uint32_t s_dropped;       /* bytes the decoder could not take in time */
static uint32_t s_fps_frames;
static int64_t s_fps_t;
static float s_fps;

static void decode_task(void *arg);

static tinfl_decompressor *s_inf; /* ~11 KB: on the heap, not the decoder task's stack */

/* DEFLATE-encoded pixels: the ROM's inflate straight into the frame being built */
static size_t inflate_rom(const uint8_t *in, size_t n, uint8_t *out, size_t cap)
{
    tinfl_init(s_inf);
    size_t in_len = n, out_len = cap;
    tinfl_status st = tinfl_decompress(s_inf, in, &in_len, out, out, &out_len,
                                       TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF);
    return st == TINFL_STATUS_DONE ? out_len : SIZE_MAX;
}

void dispview_init(void)
{
    s_rx = heap_caps_malloc(sizeof *s_rx, MALLOC_CAP_SPIRAM);
    uint8_t *build = heap_caps_malloc(CAP, MALLOC_CAP_SPIRAM);
    uint8_t *shown = heap_caps_malloc(CAP, MALLOC_CAP_SPIRAM);
    s_lock = xSemaphoreCreateMutex();
    s_key_lock = xSemaphoreCreateMutexStatic(&s_key_lock_mem);
    if (!s_rx || !build || !shown || !s_lock) {
        ESP_LOGE(TAG, "no memory: the display view is off");
        s_rx = NULL;
        return;
    }
    dm_disp_rx_init(s_rx);
    dm_disp_screen_init(&s_scr, build, shown, CAP);
    s_inf = heap_caps_malloc(sizeof *s_inf, MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT);
    if (!s_inf) {
        s_inf = heap_caps_malloc(sizeof *s_inf, MALLOC_CAP_SPIRAM);
    }
    s_scr.inflate = s_inf ? inflate_rom : NULL;
    s_q = xStreamBufferCreateWithCaps(QUEUE, 1, MALLOC_CAP_SPIRAM);
    if (!s_q || xTaskCreatePinnedToCore(decode_task, "dispview", 4096, NULL, 4, NULL, 0) != pdPASS) {
        ESP_LOGE(TAG, "no decoder task: the display view is off");
        s_rx = NULL;
    }
}

void dispview_set_active(bool on)
{
    if (!s_rx || on == s_active) {
        return;
    }
    if (on) {
        s_reset = true; /* the decoder starts afresh: nothing was fed while inactive */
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
    size_t sent = xStreamBufferSend(s_q, data, n, 0);
    s_dropped += (uint32_t)(n - sent);
}

static void decode(const uint8_t *data, size_t n)
{
    bool may = xSemaphoreTake(s_lock, 0) == pdTRUE; /* the UI may be scaling `shown`: copy later */
    for (size_t i = 0; i < n; i++) {
        if (dm_disp_rx_byte(s_rx, data[i]) != DM_DISP_RX_PACKET) {
            continue;
        }
        /* HELLO changes the dimensions and can invalidate the displayed frame. */
        bool hello_lock = !may && s_rx->type == DM_DISP_HELLO;
        if (hello_lock) {
            xSemaphoreTake(s_lock, portMAX_DELAY);
        }
        if (dm_disp_screen_apply(&s_scr, s_rx->type, s_rx->payload, s_rx->payload_len, may) && may) {
            s_new = true;
        }
        if (hello_lock) {
            xSemaphoreGive(s_lock);
        }
    }
    if (may) {
        if (dm_disp_screen_publish(&s_scr)) {
            s_new = true;
        }
        xSemaphoreGive(s_lock);
    }
}

/* The sender sends only the rows that changed since what it believes we have: a packet lost on the
 * way (bytes dropped here, a damaged packet, a gap in the frame numbers) leaves rows stale until they
 * change again — a menu drawn half. On a loss ask for the mode and a whole frame ("hello"), at most
 * once a second. */
static void resync_on_loss(void)
{
    static uint32_t seen;
    static int64_t last;
    uint32_t loss = s_dropped + s_rx->errors + s_scr.bad + s_scr.lost;
    if (loss == seen) {
        return;
    }
    int64_t now = esp_timer_get_time();
    if (now - last < 1000000) {
        return; /* counted next time */
    }
    seen = loss;
    last = now;
    static const uint8_t hello[] = "\0hello\r\n";
    bridge_write(hello, sizeof hello);
}

static void decode_task(void *arg)
{
    (void)arg;
    static uint8_t buf[2048];
    for (;;) {
        size_t n = xStreamBufferReceive(s_q, buf, sizeof buf, pdMS_TO_TICKS(20));
        if (s_reset) {
            s_reset = false;
            dm_disp_rx_init(s_rx);
            continue;
        }
        if (n) {
            decode(buf, n);
            resync_on_loss();
        } else if (s_scr.copy_pending && xSemaphoreTake(s_lock, 0) == pdTRUE) {
            if (dm_disp_screen_publish(&s_scr)) { /* a frame that waited for the UI: no more bytes came */
                s_new = true;
            }
            xSemaphoreGive(s_lock);
        }
    }
}

bool dispview_render(uint16_t *dst, int dst_w, int dst_h, int corner_r)
{
    if (!s_rx) {
        return false;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (!s_new || !s_scr.have) {
        xSemaphoreGive(s_lock);
        return false;
    }
    s_new = false;
    int ow, oh;
    dm_disp_fit_rounded(s_scr.w, s_scr.h, s_scr.aspect_w, s_scr.aspect_h, dst_w, dst_h, corner_r, &ow, &oh);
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

static dm_disp_wheel_t s_wheel;

static void send_events(const uint8_t ev[][2], int n)
{
    uint8_t out[2 * DM_DISP_WIRE_MAX(5)];
    size_t len = 0;
    for (int i = 0; i < n; i++) {
        len += dm_disp_key(ev[i][0], ev[i][1] != 0, out + len, sizeof out - len);
    }
    if (len) {
        bridge_write(out, len);
    }
}

static uint32_t now_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

void dispview_wheel(uint8_t usage)
{
    xSemaphoreTake(s_key_lock, portMAX_DELAY);
    uint8_t ev[2][2];
    send_events(ev, dm_disp_wheel_turn(&s_wheel, usage, now_ms(), ev));
    xSemaphoreGive(s_key_lock);
}

/* The button: Enter + Ctrl down, up after CLICK_MS (a game reads keys once a tic: a tap of zero
 * length could fall between two). Doom: Enter selects in a menu, Ctrl fires in the game. */
#define CLICK_MS 120u
static bool s_click_down;
static uint32_t s_click_up_ms;

void dispview_click(void)
{
    if (s_click_down) {
        return;
    }
    static const uint8_t down[2][2] = {{0xE0, 1}, {0x28, 1}};
    send_events(down, 2);
    s_click_down = true;
    s_click_up_ms = now_ms() + CLICK_MS;
}

void dispview_wheel_tick(void)
{
    if (!s_key_lock || xSemaphoreTake(s_key_lock, 0) != pdTRUE) {
        return;
    }
    uint8_t ev[1][2];
    send_events(ev, dm_disp_wheel_tick(&s_wheel, now_ms(), !s_active, ev));
    xSemaphoreGive(s_key_lock);
}

void dispview_tick(void)
{
    if (s_click_down && (!s_active || (int32_t)(now_ms() - s_click_up_ms) >= 0)) {
        static const uint8_t up[2][2] = {{0x28, 0}, {0xE0, 0}};
        send_events(up, 2);
        s_click_down = false;
    }
}

void dispview_status(char *out, size_t n)
{
    if (!s_scr.have) {
        snprintf(out, n, "no frames at %lu Bd\n(the board's rate: dmctl baud N)",
                 (unsigned long)bridge_get_baud());
        return;
    }
    snprintf(out, n, "%ux%u  %.0f fps  lost %lu  errors %lu  dropped %lu B", s_scr.w, s_scr.h, (double)s_fps,
             (unsigned long)s_scr.lost, (unsigned long)(s_scr.bad + (s_rx ? s_rx->errors : 0)),
             (unsigned long)s_dropped);
}
