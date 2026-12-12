#pragma once
#include <stdbool.h>
#include <stdint.h>

/* Driver for 2× 74HC595 (bit-bang GPIO). See dm_leds.h for the frame. Thread-safe. */
void leds_init(void);
void leds_write(uint16_t frame);
/* Dark mode (DM_REQ_DARK): while set every write outputs 0; the UI's last frame is kept and comes back at once. */
void leds_set_dark(bool dark);
