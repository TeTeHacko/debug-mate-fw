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

/*
 * The back LEDs as a function of what the Mate shows (the whole frame, so host tests cover it):
 *   Power page  the bar graph (`bar` groups) + the line, as before
 *   BAUD page   the cursor group + the line, both blinking at 1 Hz, as before
 *   elsewhere   the group of the set rate lit steadily; if the board really sends a rate in another group
 *               (`measured_idx`, -1 = unknown) that group blinks (250 ms on / 250 ms off); the line = UART
 *               activity: lit until `active_until_ms`
 *   back_leds off (the persisted setting): 0 on every page
 * Rates are mapped to groups by dm_leds_rate_group() (nearest preset; every rate above 921600 = the last group).
 */
typedef enum { DM_LEDS_PAGE_OTHER, DM_LEDS_PAGE_BAUD, DM_LEDS_PAGE_POWER } dm_leds_page_t;

#define DM_LEDS_BLINK_MS 250   /* the measured group: on / off */
#define DM_LEDS_BAUD_BLINK_MS 1000 /* the BAUD page's cursor and line */
#define DM_LEDS_ACTIVITY_MS 60 /* the line stays lit this long after a byte moved */

typedef struct {
    dm_leds_page_t page;
    bool back_leds;
    int set_group;      /* OTHER: group of the set rate (dm_leds_rate_group), -1 none */
    int measured_group; /* OTHER: group of the rate the board sends, -1 unknown */
    int cursor_idx;     /* BAUD: index in dm_baud_rates */
    int bar;            /* POWER: groups lit */
    uint32_t active_until_ms;
} dm_leds_scene_t;

uint16_t dm_leds_frame(const dm_leds_scene_t *s, uint32_t now_ms);

/* LED group (0..8) of a baud rate: the nearest preset on a log scale, above 921600 the last; -1 for 0. */
int dm_leds_rate_group(uint32_t baud);

/* UART activity: feed the byte counters (rx + tx) each tick; `until_ms` is when the line goes off. */
typedef struct {
    uint32_t last_count;
    uint32_t until_ms;
    bool seeded;
} dm_leds_activity_t;
void dm_leds_activity_update(dm_leds_activity_t *a, uint32_t count, uint32_t now_ms);

#ifdef __cplusplus
}
#endif
