/*
 * dm_dark — "dark mode" flags: the LEDs and / or the display backlight switched off from the PC
 * (DM_REQ_DARK). Not persisted; any local input and a backlight % set clear what they concern.
 */
#pragma once

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_DARK_LEDS 1u      /* all 16 shift-register outputs off */
#define DM_DARK_BACKLIGHT 2u /* display backlight PWM duty 0 */
#define DM_DARK_QUERY 0xFFFFu

/* DM_REQ_DARK: wValue DM_DARK_QUERY = no change, otherwise bits 0..1 become the flags. Returns the flags now. */
uint8_t dm_dark_request(uint8_t *flags, uint16_t wValue);

/* Wheel / button: a person at the bench gets everything back. Returns the flags now (0). */
uint8_t dm_dark_local_input(uint8_t *flags);

/* A backlight % was set: the backlight comes back, the LEDs keep their flag. Returns the flags now. */
uint8_t dm_dark_backlight_set(uint8_t *flags);

#ifdef __cplusplus
}
#endif
