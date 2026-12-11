#include "saver.h"

#include "display.h"
#include "dm_saver.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"

static SemaphoreHandle_t s_lock;
static dm_saver_t s_saver;
static bool s_back_leds = true;

static uint32_t now_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

void saver_init(uint8_t minutes, bool back_leds)
{
    SemaphoreHandle_t lock = xSemaphoreCreateMutex();
    dm_saver_init(&s_saver, minutes, now_ms());
    s_back_leds = back_leds;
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

void saver_prefs_request(uint16_t wValue, uint16_t wIndex, uint8_t out[3])
{
    if (s_lock) {
        xSemaphoreTake(s_lock, portMAX_DELAY);
        uint8_t minutes = s_saver.minutes;
        bool leds = s_back_leds;
        if (dm_prefs_request(&minutes, &leds, wValue) & DM_PREFS_SAVER_CHANGED) {
            dm_saver_set_minutes(&s_saver, minutes, now_ms());
        }
        s_back_leds = leds;
        if (wIndex == 1) {
            dm_saver_wake(&s_saver, now_ms());
        }
        apply();
        xSemaphoreGive(s_lock);
    }
    out[0] = s_saver.minutes;
    out[1] = s_back_leds;
    out[2] = s_saver.dimmed;
}
