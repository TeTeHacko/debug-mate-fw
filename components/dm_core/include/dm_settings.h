/*
 * dm_settings — persistent user settings: validation/defaults and the deferred-save
 * logic. Storage itself (NVS) lives in main/settings.c; the calibration EEPROM 0x50 is
 * never used for settings.
 *
 * Deferred save: a change is written only after it has been stable for DM_SETTINGS_SAVE_DELAY_MS,
 * so spinning the encoder through baud rates or power views does not wear the flash.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_SETTINGS_SAVE_DELAY_MS 2000u
#define DM_SETTINGS_BAUD_MIN 300u
#define DM_SETTINGS_BAUD_MAX 5000000u
#define DM_BACKLIGHT_MIN 5u   /* % — never fully dark (the display would look dead) */
#define DM_BACKLIGHT_MAX 100u

typedef struct {
    bool grove;          /* UART target: true = Grove (default), false = XIAO */
    uint32_t baud;       /* bridge baud rate (preset or set by the host) */
    uint8_t power_view;  /* last Power page view */
    uint8_t backlight;   /* display backlight, % (DM_BACKLIGHT_MIN..MAX) */
    uint8_t port_mode;   /* dm_port_mode_t — only its passive form is kept (see sanitize) */
    uint8_t i2c_role;    /* dm_i2c_role_t: master / sniff; an emulated device comes back as sniff */
    bool pullups;        /* XIAO port, I2C / IO: the internal pull-ups on D6 / D7 */
    uint8_t saver_min;   /* idle minutes before the backlight dims: 0 (never), 1, 5, 10, 30 (dm_saver.h) */
    bool back_leds;      /* the LEDs on the back (scale + line) on; off = all 16 outputs 0 */
    uint8_t rotation;    /* the display: 0 = normal, 1 = turned 180 degrees (NVS key "rot") */
    uint8_t boot_screen; /* after a start: 0 menu, 1 power, 2 port, 3 the last page (NVS key "boot") */
    uint8_t last_page;   /* the page shown when this was saved: 0 menu, 1 power, 2 port, 3 board (NVS key "lastpg") */
    bool wheel_invert;   /* physical wheel detents inverted; false = the current direction (NVS key "winv") */
} dm_settings_t;

/* Defaults: Grove (a target XIAO often uses D6/D7 for I2C), 9600 Bd (stock), view 0, backlight 100 %. */
void dm_settings_defaults(dm_settings_t *s);

/* Replaces out-of-range fields with defaults and keeps the port mode passive: nothing that
 * drives a bus by itself comes back after a reset (the I2C device role → sniff; IO is always
 * restored as "levels", its type is not stored; the port's own rules apply: XIAO has no I2C
 * master). Returns true if anything was changed. */
bool dm_settings_sanitize(dm_settings_t *s);

bool dm_settings_equal(const dm_settings_t *a, const dm_settings_t *b);

typedef struct {
    dm_settings_t saved;   /* what is in NVS */
    dm_settings_t pending; /* latest observed state */
    bool dirty;
    uint32_t changed_ms;   /* when pending last changed */
} dm_settings_saver_t;

void dm_settings_saver_init(dm_settings_saver_t *sv, const dm_settings_t *loaded);

/* Feed the current state periodically. Returns true when `pending` should be written now
 * (the caller then stores it and calls dm_settings_saver_saved()). */
bool dm_settings_saver_update(dm_settings_saver_t *sv, const dm_settings_t *current, uint32_t now_ms);
void dm_settings_saver_saved(dm_settings_saver_t *sv);

/* The window's gap in a controller RAM axis of `ram` pixels of which `visible` show at offset `gap`: unchanged
 * normally, moved to the other end of the RAM when the picture is turned 180 degrees. */
int dm_panel_gap(int ram, int visible, int gap, bool flip);

/* Backlight PWM duty for `percent` with perceptual (≈ gamma 2) scaling, clamped to
 * DM_BACKLIGHT_MIN..MAX; never 0 so the minimum stays visible. */
uint32_t dm_backlight_duty(unsigned percent, uint32_t max_duty);

/* A requested backlight, %, as it is applied and stored: the nearest multiple of DM_BACKLIGHT_STEP (halfway
 * up), at least DM_BACKLIGHT_MIN and at most DM_BACKLIGHT_MAX. 42 gives 40, 43 gives 45, 0 the minimum,
 * 250 the maximum. The Settings row, `dmctl backlight`, the Web UI and the stored value all follow it. */
uint8_t dm_backlight_round(unsigned percent);

#ifdef __cplusplus
}
#endif
