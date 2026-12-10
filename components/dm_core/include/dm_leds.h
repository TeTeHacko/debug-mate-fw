/*
 * dm_leds — 16-bit frame encoding for 2× 74HC595 (36 LED, see docs/HARDWARE.md §7).
 *
 * Frame: bits 15..8 = U2 (shifted first), bits 7..0 = U1.
 *   U1 Q1..Q7 (bits 1..7)  = baud groups 0..6 (4800 … 230400)
 *   U2 Q0, Q1 (bits 8, 9)  = baud groups 7, 8 (460800, 921600)
 *   U2 Q7 (bit 15)         = backlight (14 LEDs through one MOSFET)
 * The other bits are not connected. The mapping matches stock DisplayContext::updateBaudLED().
 * The rates above 921600 (the display protocol, fast consoles) have no LED of their own
 * and light the last group ("921600 and up").
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_BAUD_GROUPS 9 /* the baud LED groups (4800 … 921600) */
#define DM_BAUD_COUNT 15 /* the rates the Mate's own BAUD page offers (up to the UART's 5 Mbaud) */
#define DM_LEDS_BACKLIGHT ((uint16_t)0x8000)

extern const uint32_t dm_baud_rates[DM_BAUD_COUNT];

/* Baudrate index in dm_baud_rates, or -1. */
int dm_baud_index(uint32_t baud);

/* Frame bit for LED group 0..8 (0 for an invalid index). */
uint16_t dm_leds_group_bit(int group);

/* Stock baudrate indication: one group + optional backlight. idx < 0 = none; a rate above 921600
 * lights the last group. */
uint16_t dm_leds_baud_frame(int idx, bool backlight);

/* Bar graph: lights groups 0..level-1 (level 0..9, clamped). */
uint16_t dm_leds_bar_frame(int level, bool backlight);

#ifdef __cplusplus
}
#endif
