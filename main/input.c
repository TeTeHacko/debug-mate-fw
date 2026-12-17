/*
 * Inputs: the encoder wheel (1 ms A / B samples into a full-step quadrature state machine) and the BOOT
 * button (GPIO0). Debounce / short / long press logic and the wheel's state machine live in dm_core (tested).
 */
#include "input.h"

#include "board.h"
#include "dark.h"
#include "dispview.h"
#include "saver.h"
#include "dm_input.h"
#include "driver/gpio.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/task.h"

static const char *TAG = "input";

#define INPUT_PERIOD_MS 1
/* Direction: CW must yield positive steps. If it turns out reversed, flip it (the decoder's + is the counter's +). */
#define ENC_INVERT 1 /* on this unit a right turn counted negative (2026-12-06) */

static QueueHandle_t s_queue;

static void encoder_init(void)
{
    gpio_config_t cfg = {
        .pin_bit_mask = (1ULL << PIN_ENC_A) | (1ULL << PIN_ENC_B),
        .mode = GPIO_MODE_INPUT,
        .pull_up_en = GPIO_PULLUP_ENABLE,
    };
    ESP_ERROR_CHECK(gpio_config(&cfg));
}

static void post(dm_ev_t ev)
{
    bool swallow = saver_local_input(); /* restarts the idle timer; a dimmed screen only wakes */
    dark_local_input();                 /* a person at the bench: LEDs and backlight back on */
    if (swallow) {
        return;
    }
    if ((ev == DM_EV_CW || ev == DM_EV_CCW) && dispview_active()) {
        dispview_wheel(ev == DM_EV_CW ? 0x5E : 0x5C);
        return;
    }
    if (xQueueSend(s_queue, &ev, 0) != pdTRUE) {
        ESP_LOGW(TAG, "queue full, event %d dropped", ev);
    }
}

static void input_task(void *arg)
{
    (void)arg;
    dm_button_t btn;
    dm_button_init(&btn);
    dm_encoder_t enc;
    dm_encoder_init(&enc);

    for (;;) {
        uint32_t now_ms = (uint32_t)(esp_timer_get_time() / 1000);
        unsigned ab = (unsigned)gpio_get_level(PIN_ENC_A) | ((unsigned)gpio_get_level(PIN_ENC_B) << 1);
        int steps = dm_encoder_feed(&enc, ab);
        /* Only the physical detents are mapped here; remote INPUT events stay literal. */
        steps = dm_encoder_map(steps, ENC_INVERT != 0, saver_wheel_invert());
        for (; steps > 0; steps--) {
            post(DM_EV_CW);
        }
        for (; steps < 0; steps++) {
            post(DM_EV_CCW);
        }

        dispview_wheel_tick();
        switch (dm_button_update(&btn, gpio_get_level(PIN_BTN_BOOT) == 0, now_ms)) {
        case DM_BTN_SHORT:
            post(DM_EV_CLICK);
            break;
        case DM_BTN_LONG:
            post(DM_EV_LONG);
            break;
        default:
            break;
        }
        vTaskDelay(pdMS_TO_TICKS(INPUT_PERIOD_MS));
    }
}

QueueHandle_t input_start(void)
{
    gpio_config_t btn = {.pin_bit_mask = 1ULL << PIN_BTN_BOOT, .mode = GPIO_MODE_INPUT};
    ESP_ERROR_CHECK(gpio_config(&btn));
    encoder_init();
    s_queue = xQueueCreate(32, sizeof(dm_ev_t));
    xTaskCreate(input_task, "input", 3072, NULL, 5, NULL);
    return s_queue;
}
