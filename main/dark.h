#pragma once
#include <stdint.h>

/* Dark mode (dm_dark.h): LEDs and / or the backlight off from the PC. Not persisted. */
uint8_t dark_request(uint16_t wValue); /* DM_REQ_DARK; returns the flags now in effect */
void dark_local_input(void);           /* wheel / button: everything back on */
void dark_backlight_set(void);         /* a backlight % was set: the backlight comes back */
