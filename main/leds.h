#pragma once
#include <stdint.h>

/* Driver for 2× 74HC595 (bit-bang GPIO). See dm_leds.h for the frame. Thread-safe. */
void leds_init(void);
void leds_write(uint16_t frame);
