#include "leds.h"

#include "board.h"
#include "driver/gpio.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"

static SemaphoreHandle_t s_lock;
static uint16_t s_last = 0xFFFF; /* forces the first write */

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

void leds_write(uint16_t frame)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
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
    xSemaphoreGive(s_lock);
}
