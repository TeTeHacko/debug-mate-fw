#include "saver.h"

#include "display.h"
#include "dm_saver.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"

static SemaphoreHandle_t s_lock;
static dm_saver_t s_saver;
static bool s_back_leds = true;
static uint8_t s_boot; /* dm_boot_t: persisted by the UI task, set here by DM_REQ_PREFS */
static uint8_t s_rotation; /* the display is turned by display.c, which starts with the stored value */
static volatile bool s_wheel_invert; /* physical wheel detents inverted (PREFS); false = the current direction */
static volatile bool s_uart_ts;      /* UART monitor timestamps (runtime UI option, PREFS) */
static volatile bool s_disp_inside;  /* display view fit inside the corners (runtime UI option, PREFS) */

static uint32_t now_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

void saver_init(uint8_t minutes, bool back_leds, uint8_t rotation, uint8_t boot, bool wheel_invert)
{
    SemaphoreHandle_t lock = xSemaphoreCreateMutex();
    dm_saver_init(&s_saver, minutes, now_ms());
    s_back_leds = back_leds;
    s_rotation = rotation; /* what display_init() was given */
    s_boot = boot;
    s_wheel_invert = wheel_invert;
    s_uart_ts = false; /* runtime UI options, not saved */
    s_disp_inside = false;
    s_lock = lock; /* the others see a finished state */
}

/* The caller holds s_lock: the backlight follows the state. */
static void apply(void)
{
    display_set_dimmed(s_saver.dimmed);
}

bool saver_local_input(void)
{
    if (!s_lock) {
        return false;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    bool swallow = dm_saver_input(&s_saver, now_ms());
    if (swallow) {
        apply();
    }
    xSemaphoreGive(s_lock);
    return swallow;
}

void saver_wake(void)
{
    if (!s_lock) {
        return;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (dm_saver_wake(&s_saver, now_ms())) {
        apply();
    }
    xSemaphoreGive(s_lock);
}

void saver_tick(void)
{
    if (!s_lock) {
        return;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (dm_saver_tick(&s_saver, now_ms())) {
        apply();
    }
    xSemaphoreGive(s_lock);
}

uint8_t saver_minutes(void)
{
    return s_saver.minutes;
}

void saver_set_minutes(uint8_t minutes)
{
    if (!s_lock) {
        return;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    dm_saver_set_minutes(&s_saver, minutes, now_ms());
    apply();
    xSemaphoreGive(s_lock);
}

bool saver_back_leds(void)
{
    return s_back_leds;
}

void saver_set_back_leds(bool on)
{
    s_back_leds = on;
}

bool saver_dimmed(void)
{
    return s_saver.dimmed;
}

uint8_t saver_boot(void)
{
    return s_boot;
}

void saver_set_boot(uint8_t boot)
{
    if (boot <= 3) {
        s_boot = boot;
    }
}

uint8_t saver_rotation(void)
{
    return s_rotation;
}

void saver_set_rotation(uint8_t rotation)
{
    if (rotation > 1 || rotation == s_rotation) {
        return;
    }
    s_rotation = rotation;
    display_set_rotation(rotation != 0);
}

bool saver_wheel_invert(void)
{
    return s_wheel_invert;
}

void saver_set_wheel_invert(bool invert)
{
    s_wheel_invert = invert;
}

bool saver_uart_ts(void)
{
    return s_uart_ts;
}

void saver_set_uart_ts(bool on)
{
    s_uart_ts = on;
}

bool saver_disp_inside(void)
{
    return s_disp_inside;
}

void saver_set_disp_inside(bool on)
{
    s_disp_inside = on;
}

void saver_prefs_request(uint16_t wValue, uint16_t wIndex, dm_prefs_t *out)
{
    if (s_lock) {
        uint8_t want_rot = s_rotation;
        xSemaphoreTake(s_lock, portMAX_DELAY);
        uint8_t minutes = s_saver.minutes;
        bool leds = s_back_leds;
        uint8_t rot = s_rotation, boot = s_boot;
        bool inv = s_wheel_invert;
        bool ts = s_uart_ts, fit = s_disp_inside;
        if (dm_prefs_request(&minutes, &leds, &rot, &boot, &inv, &ts, &fit, wValue, wIndex) &
            DM_PREFS_SAVER_CHANGED) {
            dm_saver_set_minutes(&s_saver, minutes, now_ms());
        }
        s_back_leds = leds;
        want_rot = rot;
        s_boot = boot;
        s_wheel_invert = inv;
        s_uart_ts = ts;
        s_disp_inside = fit;
        if (wIndex & 1) {
            dm_saver_wake(&s_saver, now_ms());
        }
        apply();
        xSemaphoreGive(s_lock);
        saver_set_rotation(want_rot); /* outside the lock: it takes LVGL's, which the UI task holds when it calls us */
    }
    out->saver_minutes = s_saver.minutes;
    out->back_leds = s_back_leds;
    out->dimmed = s_saver.dimmed;
    out->rotation = s_rotation;
    out->boot_screen = s_boot;
    out->wheel_inverted = s_wheel_invert;
    out->uart_ts = s_uart_ts;
    out->disp_inside = s_disp_inside;
}
