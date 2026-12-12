#include "dm_nrfpins.h"

#include <stdio.h>
#include <string.h>

/* XIAO nRF52840 D0..D10 → nRF52840 pins (Seeed variant: D0 P0.02 … D5 P0.05 SCL, D6 P1.11 TX …
 * D10 P1.15 MOSI). */
static const uint8_t k_dpin[DM_NRF_PINS] = {2, 3, 28, 29, 4, 5, 43, 44, 45, 46, 47};

/* nRF52840 product specification: register addresses. */
#define P0 0x50000000u
#define P1 0x50000300u
#define GPIO_OUT 0x504u
#define GPIO_IN 0x510u
#define GPIO_DIR 0x514u
#define GPIO_CNF 0x700u
#define ENABLE 0x500u
#define PSEL0 0x508u /* first PSEL of the serial peripherals (4 consecutive registers) */

/* Serial peripherals with ENABLE + 4 PSEL registers at 0x508..0x514; the meaning of the PSELs
 * depends on the ENABLE value (the instances share their address space). */
static const struct {
    uint32_t base;
    char idx; /* instance number */
} k_serial[] = {
    {0x40002000u, '0'}, /* UART(E)0 */
    {0x40028000u, '1'}, /* UARTE1 */
    {0x40003000u, '0'}, /* SPI(M/S)0 / TWI(M/S)0 */
    {0x40004000u, '1'}, /* SPI(M/S)1 / TWI(M/S)1 */
    {0x40023000u, '2'}, /* SPI(M/S)2 */
    {0x4002F000u, '3'}, /* SPIM3 */
};
#define N_SERIAL (sizeof k_serial / sizeof k_serial[0])
#define N_PWM 4
#define PWM_PSEL 0x560u
#define SAADC 0x40007000u
#define SAADC_PSELP 0x510u /* + 16 × channel */
#define GPIOTE_CONFIG 0x40006510u

/* Layout of the value array (indices into dm_nrfpins_addr). */
enum {
    R_P0_OUT,
    R_P0_IN,
    R_P0_DIR,
    R_P1_OUT,
    R_P1_IN,
    R_P1_DIR,
    R_CNF,                              /* DM_NRF_PINS */
    R_SERIAL = R_CNF + DM_NRF_PINS,     /* N_SERIAL × (ENABLE, PSEL0..3) */
    R_PWM = R_SERIAL + 5 * N_SERIAL,    /* N_PWM × (ENABLE, OUT0..3) */
    R_SAADC = R_PWM + 5 * N_PWM,        /* ENABLE, PSELP 0..7 */
    R_GPIOTE = R_SAADC + 9,             /* CONFIG 0..7 */
    R_COUNT = R_GPIOTE + 8,
};

const uint32_t dm_nrfpins_addr[R_COUNT] = {
    P0 + GPIO_OUT, P0 + GPIO_IN, P0 + GPIO_DIR, P1 + GPIO_OUT, P1 + GPIO_IN, P1 + GPIO_DIR,
    /* PIN_CNF of D0..D10 */
    P0 + GPIO_CNF + 4u * 2, P0 + GPIO_CNF + 4u * 3, P0 + GPIO_CNF + 4u * 28, P0 + GPIO_CNF + 4u * 29,
    P0 + GPIO_CNF + 4u * 4, P0 + GPIO_CNF + 4u * 5, P1 + GPIO_CNF + 4u * 11, P1 + GPIO_CNF + 4u * 12,
    P1 + GPIO_CNF + 4u * 13, P1 + GPIO_CNF + 4u * 14, P1 + GPIO_CNF + 4u * 15,
    /* serial */
    0x40002000u + ENABLE, 0x40002000u + PSEL0, 0x40002000u + PSEL0 + 4, 0x40002000u + PSEL0 + 8, 0x40002000u + PSEL0 + 12,
    0x40028000u + ENABLE, 0x40028000u + PSEL0, 0x40028000u + PSEL0 + 4, 0x40028000u + PSEL0 + 8, 0x40028000u + PSEL0 + 12,
    0x40003000u + ENABLE, 0x40003000u + PSEL0, 0x40003000u + PSEL0 + 4, 0x40003000u + PSEL0 + 8, 0x40003000u + PSEL0 + 12,
    0x40004000u + ENABLE, 0x40004000u + PSEL0, 0x40004000u + PSEL0 + 4, 0x40004000u + PSEL0 + 8, 0x40004000u + PSEL0 + 12,
    0x40023000u + ENABLE, 0x40023000u + PSEL0, 0x40023000u + PSEL0 + 4, 0x40023000u + PSEL0 + 8, 0x40023000u + PSEL0 + 12,
    0x4002F000u + ENABLE, 0x4002F000u + PSEL0, 0x4002F000u + PSEL0 + 4, 0x4002F000u + PSEL0 + 8, 0x4002F000u + PSEL0 + 12,
    /* PWM */
    0x4001C000u + ENABLE, 0x4001C000u + PWM_PSEL, 0x4001C000u + PWM_PSEL + 4, 0x4001C000u + PWM_PSEL + 8, 0x4001C000u + PWM_PSEL + 12,
    0x40021000u + ENABLE, 0x40021000u + PWM_PSEL, 0x40021000u + PWM_PSEL + 4, 0x40021000u + PWM_PSEL + 8, 0x40021000u + PWM_PSEL + 12,
    0x40022000u + ENABLE, 0x40022000u + PWM_PSEL, 0x40022000u + PWM_PSEL + 4, 0x40022000u + PWM_PSEL + 8, 0x40022000u + PWM_PSEL + 12,
    0x4002D000u + ENABLE, 0x4002D000u + PWM_PSEL, 0x4002D000u + PWM_PSEL + 4, 0x4002D000u + PWM_PSEL + 8, 0x4002D000u + PWM_PSEL + 12,
    /* SAADC */
    SAADC + ENABLE, SAADC + SAADC_PSELP, SAADC + SAADC_PSELP + 0x10, SAADC + SAADC_PSELP + 0x20,
    SAADC + SAADC_PSELP + 0x30, SAADC + SAADC_PSELP + 0x40, SAADC + SAADC_PSELP + 0x50, SAADC + SAADC_PSELP + 0x60,
    SAADC + SAADC_PSELP + 0x70,
    /* GPIOTE */
    GPIOTE_CONFIG, GPIOTE_CONFIG + 4, GPIOTE_CONFIG + 8, GPIOTE_CONFIG + 12, GPIOTE_CONFIG + 16, GPIOTE_CONFIG + 20,
    GPIOTE_CONFIG + 24, GPIOTE_CONFIG + 28,
};
const size_t dm_nrfpins_count = R_COUNT;

/* A PSEL register: connected (CONNECT bit 31 clear) to port.pin = abs pin number. */
static bool psel_is(uint32_t v, uint8_t abs_pin)
{
    return !(v & 0x80000000u) && (v & 0x3Fu) == abs_pin;
}

/* Analog input n (1..8 in PSELP = AIN0..7) → absolute pin. */
static const uint8_t k_ain_pin[8] = {2, 3, 4, 5, 28, 29, 30, 31};

static void set(dm_nrf_pin_t *p, const char *func, char idx, const char *role, bool output)
{
    snprintf(p->func, sizeof p->func, "%s%c", func, idx);
    snprintf(p->role, sizeof p->role, "%s", role);
    p->output = output;
}

/* Which serial peripheral owns the pin (ENABLE selects the meaning of the PSELs). */
static bool serial_owner(const uint32_t *v, uint8_t pin, dm_nrf_pin_t *p)
{
    for (size_t i = 0; i < N_SERIAL; i++) {
        const uint32_t *r = v + R_SERIAL + 5 * i;
        uint32_t en = r[0];
        const char *fn = NULL;
        const char *roles[4] = {NULL, NULL, NULL, NULL};
        bool outs[4] = {false, false, false, false};
        bool uart = k_serial[i].base == 0x40002000u || k_serial[i].base == 0x40028000u;
        if (uart && (en == 4 || en == 8)) {
            fn = en == 8 ? "UARTE" : "UART";
            roles[0] = "RTS", roles[1] = "TX", roles[2] = "CTS", roles[3] = "RX";
            outs[0] = outs[1] = true;
        } else if (!uart && (en == 5 || en == 6 || en == 9)) {
            fn = en == 6 ? "TWIM" : en == 5 ? "TWI" : "TWIS";
            roles[0] = "SCL", roles[1] = "SDA";
            outs[0] = en != 9; /* the master drives SCL (open drain) */
        } else if (!uart && (en == 1 || en == 7)) {
            fn = en == 7 ? "SPIM" : "SPI";
            roles[0] = "SCK", roles[1] = "MOSI", roles[2] = "MISO", roles[3] = "CSN";
            outs[0] = outs[1] = outs[3] = true;
        } else if (!uart && en == 2) {
            fn = "SPIS";
            roles[0] = "SCK", roles[1] = "MISO", roles[2] = "MOSI", roles[3] = "CSN";
            outs[1] = true;
        }
        if (!fn) {
            continue;
        }
        for (int k = 0; k < 4; k++) {
            if (roles[k] && psel_is(r[1 + k], pin)) {
                set(p, fn, k_serial[i].idx, roles[k], outs[k]);
                return true;
            }
        }
    }
    return false;
}

void dm_nrfpins_decode(const uint32_t *v, dm_nrf_pin_t out[DM_NRF_PINS])
{
    for (int d = 0; d < DM_NRF_PINS; d++) {
        dm_nrf_pin_t *p = &out[d];
        memset(p, 0, sizeof *p);
        uint8_t abs_pin = k_dpin[d];
        snprintf(p->name, sizeof p->name, "D%d", d);
        p->port = abs_pin >> 5;
        p->pin = abs_pin & 31;
        uint32_t cnf = v[R_CNF + d];
        uint32_t bit = 1u << p->pin;
        bool dir = (p->port ? v[R_P1_DIR] : v[R_P0_DIR]) & bit;
        bool in_connected = !(cnf & 2u);
        uint32_t pull = (cnf >> 2) & 3u;
        p->pull = pull == 3 ? 1 : pull == 1 ? -1 : 0;

        bool analog = false;
        if (!serial_owner(v, abs_pin, p)) {
            bool owned = false;
            for (int i = 0; i < N_PWM && !owned; i++) {
                const uint32_t *r = v + R_PWM + 5 * i;
                for (int k = 0; k < 4 && r[0] == 1 && !owned; k++) {
                    if (psel_is(r[1 + k], abs_pin)) {
                        char role[6];
                        snprintf(role, sizeof role, "out%d", k);
                        set(p, "PWM", (char)('0' + i), role, true);
                        owned = true;
                    }
                }
            }
            for (int ch = 0; ch < 8 && !owned && v[R_SAADC] == 1; ch++) {
                uint32_t ps = v[R_SAADC + 1 + ch];
                if (ps >= 1 && ps <= 8 && k_ain_pin[ps - 1] == abs_pin) {
                    char role[6];
                    snprintf(role, sizeof role, "AIN%lu", (unsigned long)(ps - 1));
                    snprintf(p->func, sizeof p->func, "SAADC");
                    snprintf(p->role, sizeof p->role, "%s", role);
                    owned = analog = true;
                }
            }
            for (int i = 0; i < 8 && !owned; i++) {
                uint32_t c = v[R_GPIOTE + i];
                uint32_t mode = c & 3u;
                if ((mode == 1 || mode == 3) && ((c >> 8) & 0x3Fu) == abs_pin) {
                    snprintf(p->func, sizeof p->func, "GPIOTE");
                    snprintf(p->role, sizeof p->role, "%s", mode == 3 ? "out" : "in");
                    p->output = mode == 3;
                    owned = true;
                }
            }
            if (!owned) {
                snprintf(p->func, sizeof p->func, "GPIO");
                snprintf(p->role, sizeof p->role, "%s", dir ? "out" : in_connected ? "in" : "off");
                p->output = dir;
            }
        }
        uint32_t in = p->port ? v[R_P1_IN] : v[R_P0_IN];
        uint32_t o = p->port ? v[R_P1_OUT] : v[R_P0_OUT];
        if (analog) {
            p->level = -1;
        } else if (in_connected) {
            p->level = (in & bit) ? 1 : 0;
        } else if (dir) {
            p->level = (o & bit) ? 1 : 0;
        } else {
            p->level = -1;
        }
    }
}

size_t dm_nrfpins_text(const dm_nrf_pin_t pins[DM_NRF_PINS], char *out, size_t cap)
{
    size_t n = 0;
    if (cap == 0) {
        return 0;
    }
    out[0] = 0;
    for (int d = 0; d < DM_NRF_PINS && n < cap - 1; d++) {
        const dm_nrf_pin_t *p = &pins[d];
        int w = snprintf(out + n, cap - n, "%s P%u.%02u %s %s %s %s %c\n", p->name, p->port, p->pin, p->func, p->role,
                         p->output ? "out" : "in", p->pull > 0 ? "up" : p->pull < 0 ? "down" : "-",
                         p->level < 0 ? '-' : (char)('0' + p->level));
        if (w < 0) {
            break;
        }
        n += (size_t)w < cap - n ? (size_t)w : cap - n - 1;
    }
    return n;
}

void dm_nrfpins_cell(int d, const dm_nrf_pin_t *pin, dm_pin_cell_t *out)
{
    snprintf(out->name, sizeof out->name, "D%d", d);
    out->known = pin != NULL;
    if (!pin) {
        out->level_state = -1;
        snprintf(out->level, sizeof out->level, "-");
        snprintf(out->role, sizeof out->role, "-");
        return;
    }
    out->level_state = pin->level == 1 ? 1 : pin->level == 0 ? 0 : -1;
    snprintf(out->level, sizeof out->level, "%s", pin->level == 1 ? "H" : pin->level == 0 ? "L" : "-");
    snprintf(out->role, sizeof out->role, "%s", strncmp(pin->func, "PWM", 3) == 0 ? "PWM" : pin->role);
}
