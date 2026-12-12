// Host tests: XIAO nRF52840 pin state from registers read over SWD (dm_nrfpins).
#include <cstring>
#include <string>
#include <vector>

#include "check.h"
#include "dm_nrfpins.h"

static std::vector<uint32_t> regs;

static void put(uint32_t addr, uint32_t v)
{
    for (size_t i = 0; i < dm_nrfpins_count; i++) {
        if (dm_nrfpins_addr[i] == addr) {
            regs[i] = v;
            return;
        }
    }
    printf("  no register %08x in the list\n", addr);
    CHECK(false, "register listed");
}

static std::string line(const dm_nrf_pin_t *p, int d)
{
    char buf[1024];
    dm_nrfpins_text(p, buf, sizeof buf);
    std::string all(buf);
    size_t at = 0;
    for (int i = 0; i < d; i++) at = all.find('\n', at) + 1;
    return all.substr(at, all.find('\n', at) - at);
}

static void test_list()
{
    bool nonzero = true, unique = true;
    for (size_t i = 0; i < dm_nrfpins_count; i++) {
        nonzero &= dm_nrfpins_addr[i] != 0 && (dm_nrfpins_addr[i] & 3) == 0;
        for (size_t k = 0; k < i; k++) unique &= dm_nrfpins_addr[i] != dm_nrfpins_addr[k];
    }
    CHECK(dm_nrfpins_count == 84 && nonzero && unique, "register list: %zu, aligned, unique", dm_nrfpins_count);
}

// A MeshCore-like XIAO: UARTE0 on D6/D7, TWIM0 on D4/D5, SPIM2 on D8-D10 (LoRa), D0 a GPIO output,
// D1 a GPIOTE interrupt input with pull-down, D2 an analog input, D3 PWM.
static void setup_meshcore()
{
    regs.assign(dm_nrfpins_count, 0);
    const uint32_t P0 = 0x50000000, P1 = 0x50000300, OFF = 0xFFFFFFFF;
    put(0x40002500, 8); // UARTE0
    put(0x40002508, OFF);
    put(0x4000250C, 32 + 11); // TXD P1.11
    put(0x40002510, OFF);
    put(0x40002514, 32 + 12); // RXD P1.12
    put(0x40003500, 6);       // TWIM0
    put(0x40003508, 5);       // SCL P0.05
    put(0x4000350C, 4);       // SDA P0.04
    put(0x40023500, 7);       // SPIM2
    put(0x40023508, 32 + 13); // SCK
    put(0x4002350C, 32 + 15); // MOSI
    put(0x40023510, 32 + 14); // MISO
    put(0x4001C500, 1);       // PWM0
    put(0x4001C560, 0x80000000u | 29); // OUT0 disconnected (CONNECT bit) — must not match
    put(0x4001C564, 29);               // OUT1 P0.29 = D3
    put(0x40007500, 1);                // SAADC
    put(0x40007510, 5);                // CH0 PSELP = AIN4 = P0.28 = D2
    put(0x40006510, 1 | (3u << 8));    // GPIOTE CONFIG0: event on P0.03 = D1
    // GPIO: D0 output high (input connected), D1 pull-down low, D2 analog (input disconnected),
    // D4/D5 pull-ups, high.
    put(P0 + 0x514, 1u << 2);
    put(P0 + 0x504, 1u << 2);
    put(P0 + 0x510, (1u << 2) | (1u << 4) | (1u << 5));
    put(P0 + 0x700 + 4 * 2, 1);
    put(P0 + 0x700 + 4 * 3, 1u << 2);
    put(P0 + 0x700 + 4 * 28, 2);
    put(P0 + 0x700 + 4 * 29, 2);
    put(P0 + 0x700 + 4 * 4, (3u << 2) | (6u << 8));
    put(P0 + 0x700 + 4 * 5, (3u << 2) | (6u << 8));
    put(P1 + 0x510, 1u << 12); // RX idles high
    put(P1 + 0x700 + 4 * 11, 2);
}

static void test_meshcore()
{
    setup_meshcore();
    dm_nrf_pin_t p[DM_NRF_PINS];
    dm_nrfpins_decode(regs.data(), p);
    const char *want[DM_NRF_PINS] = {
        "D0 P0.02 GPIO out out - 1",     "D1 P0.03 GPIOTE in in down 0", "D2 P0.28 SAADC AIN4 in - -",
        "D3 P0.29 PWM0 out1 out - -",    "D4 P0.04 TWIM0 SDA in up 1",   "D5 P0.05 TWIM0 SCL out up 1",
        "D6 P1.11 UARTE0 TX out - -",    "D7 P1.12 UARTE0 RX in - 1",    "D8 P1.13 SPIM2 SCK out - 0",
        "D9 P1.14 SPIM2 MISO in - 0",    "D10 P1.15 SPIM2 MOSI out - 0",
    };
    for (int d = 0; d < DM_NRF_PINS; d++) {
        CHECK(line(p, d) == want[d], "D%d: '%s'", d, line(p, d).c_str());
    }
}

static void test_disabled_peripherals()
{
    // Peripherals off: the pins fall back to their GPIO configuration.
    setup_meshcore();
    put(0x4001C500, 0); // PWM0 off → D3 reset state: input disconnected
    put(0x40003500, 0); // TWIM0 off → D4 / D5 plain inputs with pull-ups
    put(0x40007500, 0); // SAADC off
    dm_nrf_pin_t p[DM_NRF_PINS];
    dm_nrfpins_decode(regs.data(), p);
    CHECK(line(p, 3) == "D3 P0.29 GPIO off in - -", "'%s'", line(p, 3).c_str());
    CHECK(line(p, 4) == "D4 P0.04 GPIO in in up 1", "'%s'", line(p, 4).c_str());
    CHECK(line(p, 2) == "D2 P0.28 GPIO off in - -", "'%s'", line(p, 2).c_str());

    // The same instance as SPIM: PSEL0 means SCK.
    put(0x40003500, 7);
    dm_nrfpins_decode(regs.data(), p);
    CHECK(line(p, 5) == "D5 P0.05 SPIM0 SCK out up 1", "'%s'", line(p, 5).c_str());
    // Legacy UART (ENABLE 4).
    put(0x40002500, 4);
    dm_nrfpins_decode(regs.data(), p);
    CHECK(std::string(p[6].func) == "UART0" && std::string(p[6].role) == "TX", "%s %s", p[6].func, p[6].role);
}

static void test_text_truncation()
{
    setup_meshcore();
    dm_nrf_pin_t p[DM_NRF_PINS];
    dm_nrfpins_decode(regs.data(), p);
    char small[20];
    size_t n = dm_nrfpins_text(p, small, sizeof small);
    CHECK(n == strlen(small) && n < sizeof small, "truncated safely: %zu '%s'", n, small);
}

// The pins view's cells before the first read: the name is there, the values are "-" placeholders, and the cell
// text of a read pin is what it was (so only values change when the read arrives).
static void test_cell_before_first_read()
{
    for (int d = 0; d < DM_NRF_PINS; d++) {
        dm_pin_cell_t c;
        dm_nrfpins_cell(d, nullptr, &c);
        char want[4];
        snprintf(want, sizeof want, "D%d", d);
        CHECK(strcmp(c.name, want) == 0, "D%d: name before the read", d);
        CHECK(!c.known && strcmp(c.level, "-") == 0 && strcmp(c.role, "-") == 0 && c.level_state == -1,
              "D%d: placeholders", d);
    }
    dm_nrf_pin_t p = {};
    snprintf(p.func, sizeof p.func, "PWM1");
    snprintf(p.role, sizeof p.role, "out2");
    p.level = 1;
    dm_pin_cell_t c;
    dm_nrfpins_cell(3, &p, &c);
    CHECK(c.known && strcmp(c.name, "D3") == 0 && strcmp(c.level, "H") == 0 && strcmp(c.role, "PWM") == 0 &&
              c.level_state == 1,
          "PWM pin, high");
    snprintf(p.func, sizeof p.func, "GPIO");
    snprintf(p.role, sizeof p.role, "off");
    p.level = 0;
    dm_nrfpins_cell(4, &p, &c);
    CHECK(strcmp(c.level, "L") == 0 && strcmp(c.role, "off") == 0 && c.level_state == 0, "low, role as is");
    p.level = -1;
    dm_nrfpins_cell(4, &p, &c);
    CHECK(strcmp(c.level, "-") == 0 && c.known && c.level_state == -1, "unreadable level: known, dash");
}

int main()
{
    test_cell_before_first_read();
    test_list();
    test_meshcore();
    test_disabled_peripherals();
    test_text_truncation();
    return check_summary();
}
