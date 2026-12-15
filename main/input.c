/*
 * Inputs: the encoder wheel via HW PCNT (x4 quadrature, glitch filter) and the BOOT button (GPIO0).
 * Debounce / short / long press logic and counter-to-steps conversion (re-synced at every detent from the raw
 * A/B pins) live in dm_core (tested).
 */
#include "input.h"

#include "board.h"
#include "dark.h"
#include "saver.h"
#include "dm_input.h"
#include "driver/gpio.h"
#include "driver/pulse_cnt.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/task.h"

static const char *TAG = "input";

#define INPUT_PERIOD_MS 5
#define PCNT_LIMIT 1000
/* Direction: CW must yield positive steps. If it turns out reversed, flip it. */
#define ENC_INVERT 1 /* on this unit a right turn counted negative (2026-12-06) */

static QueueHandle_t s_queue;
static pcnt_unit_handle_t s_pcnt;

static void encoder_init(void)
{
    pcnt_unit_config_t unit_cfg = {
        .low_limit = -PCNT_LIMIT,
        .high_limit = PCNT_LIMIT,
        .flags.accum_count = true, /* overflow past the limit is accumulated, nothing is lost */
    };
    ESP_ERROR_CHECK(pcnt_new_unit(&unit_cfg, &s_pcnt));
    pcnt_glitch_filter_config_t filter = {.max_glitch_ns = 1000};
    ESP_ERROR_CHECK(pcnt_unit_set_glitch_filter(s_pcnt, &filter));

    pcnt_chan_config_t a_cfg = {.edge_gpio_num = PIN_ENC_A, .level_gpio_num = PIN_ENC_B};
    pcnt_chan_config_t b_cfg = {.edge_gpio_num = PIN_ENC_B, .level_gpio_num = PIN_ENC_A};
    pcnt_channel_handle_t ch_a, ch_b;
    ESP_ERROR_CHECK(pcnt_new_channel(s_pcnt, &a_cfg, &ch_a));
    ESP_ERROR_CHECK(pcnt_new_channel(s_pcnt, &b_cfg, &ch_b));
    ESP_ERROR_CHECK(pcnt_channel_set_edge_action(ch_a, PCNT_CHANNEL_EDGE_ACTION_DECREASE,
                                                 PCNT_CHANNEL_EDGE_ACTION_INCREASE));
    ESP_ERROR_CHECK(pcnt_channel_set_level_action(ch_a, PCNT_CHANNEL_LEVEL_ACTION_KEEP,
                                                  PCNT_CHANNEL_LEVEL_ACTION_INVERSE));
    ESP_ERROR_CHECK(pcnt_channel_set_edge_action(ch_b, PCNT_CHANNEL_EDGE_ACTION_INCREASE,
                                                 PCNT_CHANNEL_EDGE_ACTION_DECREASE));
    ESP_ERROR_CHECK(pcnt_channel_set_level_action(ch_b, PCNT_CHANNEL_LEVEL_ACTION_KEEP,
                                                  PCNT_CHANNEL_LEVEL_ACTION_INVERSE));
    ESP_ERROR_CHECK(pcnt_unit_add_watch_point(s_pcnt, PCNT_LIMIT));
    ESP_ERROR_CHECK(pcnt_unit_add_watch_point(s_pcnt, -PCNT_LIMIT));
    ESP_ERROR_CHECK(pcnt_unit_enable(s_pcnt));
    ESP_ERROR_CHECK(pcnt_unit_clear_count(s_pcnt));
    ESP_ERROR_CHECK(pcnt_unit_start(s_pcnt));
}

static void post(dm_ev_t ev)
{
    bool swallow = saver_local_input(); /* restarts the idle timer; a dimmed screen only wakes */
    dark_local_input();                 /* a person at the bench: LEDs and backlight back on */
    if (swallow) {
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
    int last_count = 0;
    dm_encoder_t enc;
    dm_encoder_init(&enc);

    for (;;) {
        int count = 0;
        pcnt_unit_get_count(s_pcnt, &count);
        uint32_t now_ms = (uint32_t)(esp_timer_get_time() / 1000);
        unsigned ab = (unsigned)gpio_get_level(PIN_ENC_A) | ((unsigned)gpio_get_level(PIN_ENC_B) << 1);
        int steps = dm_encoder_update(&enc, count - last_count, ab, now_ms);
        last_count = count;
        /* Only the physical detents are mapped here; remote INPUT events stay literal. */
        steps = dm_encoder_map(steps, ENC_INVERT != 0, saver_wheel_invert());
        for (; steps > 0; steps--) {
            post(DM_EV_CW);
        }
        for (; steps < 0; steps++) {
            post(DM_EV_CCW);
        }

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
