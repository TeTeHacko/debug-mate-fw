/*
 * dm_nrfpins — pin state of a XIAO nRF52840 read over SWD (pure logic, host-tested).
 *
 * The firmware reads the 32-bit registers listed in dm_nrfpins_addr[] (GPIO P0/P1 OUT/IN/DIR,
 * PIN_CNF of the D-pins, ENABLE and PSEL of the serial peripherals, PWM, SAADC channels and
 * GPIOTE) — all reads, while the core keeps running — and dm_nrfpins_decode() turns the values
 * into what each XIAO pin D0..D10 does: which peripheral owns it, direction, pull and level.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_NRF_PINS 11 /* XIAO D0..D10 */

extern const uint32_t dm_nrfpins_addr[];
extern const size_t dm_nrfpins_count; /* number of registers in dm_nrfpins_addr */

typedef struct {
    char name[4];  /* "D4" */
    uint8_t port;  /* 0 / 1 */
    uint8_t pin;   /* 0..31 */
    char func[12]; /* owner: "TWIM0", "UARTE0", "SPIM2", "PWM1", "SAADC", "GPIOTE", "GPIO" */
    char role[6];  /* "SDA", "TX", "SCK", "out2", "AIN2", "in", "out", "off" */
    bool output;   /* drives the pin (GPIO DIR or a peripheral output) */
    int8_t pull;   /* -1 pull-down, 0 none, 1 pull-up */
    int8_t level;  /* 0 / 1, -1 = not readable (input buffer disconnected and not an output, analog) */
} dm_nrf_pin_t;

/* vals[i] = the value read from dm_nrfpins_addr[i]. */
void dm_nrfpins_decode(const uint32_t *vals, dm_nrf_pin_t out[DM_NRF_PINS]);

/* One line per pin: "D4 P0.04 TWIM0 SDA in up 1" (owner, role, in/out, up/down/-, 0/1/-). Returns
 * the length written (truncated to cap - 1). */
size_t dm_nrfpins_text(const dm_nrf_pin_t pins[DM_NRF_PINS], char *out, size_t cap);

/* What the Board pins view shows for D`d` (0..10): the name, the level ("H" / "L" / "-"), the role (a PWM
 * owner as "PWM"). A pin not read yet (NULL) has its name and "-" placeholders and `known` false, so the
 * view's arrangement is the same before and after the first SWD read and only the values change.
 * level_state: 1 high, 0 low, -1 unknown. */
typedef struct {
    char name[4];
    char level[2];
    char role[6];
    int8_t level_state;
    bool known;
} dm_pin_cell_t;
void dm_nrfpins_cell(int d, const dm_nrf_pin_t *pin, dm_pin_cell_t *out);

#ifdef __cplusplus
}
#endif
