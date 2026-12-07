/* tools/swd-selftest: minimal nRF52840 test for SWD/GDB via Debug Mate: blink green LED (P0.30, active low), count loops. */
#include <stdint.h>

#define P0_OUTSET (*(volatile uint32_t *)0x50000508)
#define P0_OUTCLR (*(volatile uint32_t *)0x5000050C)
#define P0_DIRSET (*(volatile uint32_t *)0x50000518)
#define LED_GREEN (1u << 30)

volatile uint32_t loop_counter;
volatile uint32_t led_on;

static void delay(uint32_t n)
{
    for (volatile uint32_t i = 0; i < n; i++) {
    }
}

static void toggle(void)
{
    led_on = !led_on;
    if (led_on) {
        P0_OUTCLR = LED_GREEN;
    } else {
        P0_OUTSET = LED_GREEN;
    }
}

int main(void)
{
    P0_DIRSET = LED_GREEN;
    for (;;) {
        loop_counter++;
        toggle();
        delay(400000);
    }
}

extern uint32_t _estack;
void Reset_Handler(void) { main(); }
void Default_Handler(void) { for (;;) { } }

__attribute__((section(".vectors"), used)) const void *vectors[16] = {
    &_estack, Reset_Handler, Default_Handler, Default_Handler,
};
