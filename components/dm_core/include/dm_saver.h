/*
 * dm_saver — the screen saver: the backlight dims after N idle minutes, the first local input only wakes it.
 *
 * "Local" = the wheel, the click, the long press (main/input.c) and a remote wake (DM_REQ_PREFS wIndex 1).
 * Any other remote request (status polling, screenshots, dmctl press) does not restart the timer.
 * Dimmed = the backlight at DM_BACKLIGHT_MIN; the saved % stays. DARK (dm_dark) is independent and wins.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_SAVER_DEFAULT_MIN 10u
#define DM_SAVER_CHOICES 5 /* never, 1, 5, 10, 30 */
extern const uint8_t dm_saver_choices[DM_SAVER_CHOICES];

/* One of dm_saver_choices (0 = never). */
bool dm_saver_minutes_valid(unsigned minutes);

typedef struct {
    uint8_t minutes; /* 0 = never dims */
    bool dimmed;
    uint32_t idle_since_ms; /* the last local input / wake / settings change */
} dm_saver_t;

void dm_saver_init(dm_saver_t *s, uint8_t minutes, uint32_t now_ms);
/* A local input. Returns true when the event is to be swallowed (the screen was dimmed: it only woke). */
bool dm_saver_input(dm_saver_t *s, uint32_t now_ms);
/* A remote wake: restarts the timer and undims. Returns true if it was dimmed. */
bool dm_saver_wake(dm_saver_t *s, uint32_t now_ms);
/* Periodic. Returns true when the screen became dimmed now. */
bool dm_saver_tick(dm_saver_t *s, uint32_t now_ms);
/* Changes the idle time (restarts the timer and wakes). An invalid value is ignored (false). */
bool dm_saver_set_minutes(dm_saver_t *s, unsigned minutes, uint32_t now_ms);

#define DM_PREFS_SAVER_CHANGED 1u
#define DM_PREFS_LEDS_CHANGED 2u
#define DM_PREFS_ROT_CHANGED 4u
#define DM_PREFS_BOOT_CHANGED 8u
#define DM_PREFS_WHEEL_CHANGED 16u
#define DM_PREFS_UART_TS_CHANGED 32u
#define DM_PREFS_DISP_INSIDE_CHANGED 64u
/* DM_REQ_PREFS wValue: low byte = saver minutes (0xFF = keep), high byte = back LEDs 0 / 1 (0xFF = keep);
 * wIndex bit 0 = wake (caller), bits 1..2 = physical wheel direction: 0 keep, 1 = normal, 2 = inverted
 * (3 invalid); bits 4..5 = UART log timestamps, bits 6..7 = display fit inside the corners (each: 0 keep,
 * 1 = off / fill, 2 = on / inside, 3 invalid); bits 8..9 = rotation: 0 keep, 1 = 0 degrees, 2 = 180 degrees
 * (3 is invalid); bits 12..14 = boot screen: 0 keep, 1 menu, 2 power, 3 port, 4 last (5..7 ignored); *boot
 * is dm_boot_t (0 menu .. 3 last). An invalid value is kept. Returns DM_PREFS_* for what changed. */
unsigned dm_prefs_request(uint8_t *minutes, bool *back_leds, uint8_t *rotation, uint8_t *boot, bool *wheel_invert,
                          bool *uart_ts, bool *disp_inside, uint16_t wValue, uint16_t wIndex);

#ifdef __cplusplus
}
#endif
