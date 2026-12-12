#include "leds.h"

#include "board.h"
#include "driver/gpio.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"

static SemaphoreHandle_t s_lock;
static uint16_t s_last = 0xFFFF; /* forces the first write */
static uint16_t s_want;          /* the UI's frame, whatever is shown */
static bool s_dark;

void leds_init(void)
{
    gpio_config_t cfg = {
        .pin_bit_mask = (1ULL << PIN_LED_DATA) | (1ULL << PIN_LED_CLOCK) | (1ULL << PIN_LED_LATCH),
        .mode = GPIO_MODE_OUTPUT,
    };
    ESP_ERROR_CHECK(gpio_config(&cfg));
    gpio_set_level(PIN_LED_CLOCK, 0);
    gpio_set_level(PIN_LED_LATCH, 0);
    s_lock = xSemaphoreCreateMutex();
    leds_write(0);
}

static void leds_out(uint16_t frame);

void leds_write(uint16_t frame)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    s_want = frame;
    leds_out(s_dark ? 0 : frame);
    xSemaphoreGive(s_lock);
}

void leds_set_dark(bool dark)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    s_dark = dark;
    leds_out(dark ? 0 : s_want);
    xSemaphoreGive(s_lock);
}

/* The caller holds s_lock. */
static void leds_out(uint16_t frame)
{
    if (frame != s_last) {
        /* MSB first: bit 15 shifts all the way to U2 Q7. Latch holds the outputs during shifting → no flicker. */
        for (int bit = 15; bit >= 0; bit--) {
            gpio_set_level(PIN_LED_DATA, (frame >> bit) & 1);
            gpio_set_level(PIN_LED_CLOCK, 1);
            gpio_set_level(PIN_LED_CLOCK, 0);
        }
        gpio_set_level(PIN_LED_LATCH, 1);
        gpio_set_level(PIN_LED_LATCH, 0);
        s_last = frame;
    }
}
