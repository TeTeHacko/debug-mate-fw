// Host tests: emulated I2C devices (dm_i2cemu) — DS3231 as RTClib drives it, AHT20.
#include <cmath>
#include <cstring>

#include "check.h"
#include "dm_i2cdev.h"
#include "dm_i2cemu.h"

static void test_civil()
{
    struct {
        uint32_t t;
        dm_civil_t c;
    } v[] = {
        {1796596245, {2026, 12, 6, 22, 30, 45, 0}},
        {946684800, {2000, 1, 1, 0, 0, 0, 6}},
        {4102444799u, {2099, 12, 31, 23, 59, 59, 4}},
        {1709208000, {2024, 2, 29, 12, 0, 0, 4}},
    };
    bool ok = true;
    for (auto &x : v) {
        dm_civil_t c;
        dm_civil_from_unix(x.t, &c);
        ok &= c.year == x.c.year && c.month == x.c.month && c.day == x.c.day && c.hour == x.c.hour &&
              c.min == x.c.min && c.sec == x.c.sec && c.wday == x.c.wday && dm_unix_from_civil(&c) == x.t;
    }
    CHECK(ok, "calendar both ways (incl. a leap day and 2099)");
}

static void test_ds3231()
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, DM_EMU_DS3231);
    uint8_t r[8];
    // RTClib lostPower(): read 0x0F → OSF set before a time is known
    const uint8_t p_status[1] = {0x0F};
    dm_i2cemu_rx(&e, p_status, 1, 100);
    CHECK(dm_i2cemu_tx(&e, r, 1, 100) == 1 && (r[0] & 0x80), "OSF set at start: %02x", r[0]);

    CHECK(dm_i2cemu_tx_len(&e) == 1, "a probe read (no pointer): 1 byte");
    // dmctl sets the PC time; RTClib now(): pointer 0, read 7
    dm_i2cemu_set_time(&e, 1796596245, 1000);
    const uint8_t p0[1] = {0x00};
    dm_i2cemu_rx(&e, p0, 1, 1003);
    CHECK(dm_i2cemu_tx_len(&e) == 7, "now(): 7 bytes");
    dm_i2cemu_tx(&e, r, 7, 1003); // 3 s later: 22:30:48, Sunday 6 Dec 2026
    CHECK(dm_i2cemu_tx_len(&e) == 1, "then a pointer-less read again: 1");
    const uint8_t want[7] = {0x48, 0x30, 0x22, 7, 0x06, 0x12, 0x26};
    CHECK(std::memcmp(r, want, 7) == 0, "now(): %02x %02x %02x %02x %02x %02x %02x", r[0], r[1], r[2], r[3], r[4],
          r[5], r[6]);
    dm_i2cemu_rx(&e, p_status, 1, 1003);
    CHECK(dm_i2cemu_tx_len(&e) == 1, "lostPower(): 1");
    dm_i2cemu_tx(&e, r, 1, 1003);
    CHECK(!(r[0] & 0x80), "OSF cleared by setting the time");

    // RTClib adjust(): pointer 0 + 7 bytes (2024-02-29 12:00:00 Thu), then clears OSF
    const uint8_t adj[8] = {0x00, 0x00, 0x00, 0x12, 4, 0x29, 0x02, 0x24};
    dm_i2cemu_rx(&e, adj, 8, 5000);
    CHECK(dm_i2cemu_time(&e, 5010) == 1709208010, "adjust: %u", dm_i2cemu_time(&e, 5010));
    // read wraps past 0x12 back to 0x00
    const uint8_t p12[1] = {0x12};
    dm_i2cemu_rx(&e, p12, 1, 5000);
    CHECK(dm_i2cemu_tx(&e, r, 2, 5000) == 2 && r[1] == 0x00, "pointer wraps");
    // temperature is read-only, OSF can only be cleared
    const uint8_t wtemp[3] = {0x11, 99, 0};
    dm_i2cemu_rx(&e, wtemp, 3, 5000);
    const uint8_t setosf[2] = {0x0F, 0x80};
    dm_i2cemu_rx(&e, setosf, 2, 5000);
    dm_i2cemu_rx(&e, p_status, 1, 5000);
    dm_i2cemu_tx(&e, r, 3, 5000);
    CHECK(!(r[0] & 0x80) && r[2] == 25, "status %02x, temp %d", r[0], r[2]);
}

static void test_aht20()
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, DM_EMU_AHT20);
    dm_i2cemu_set_env(&e, 23.4, 45.6);
    uint8_t r[7];
    const uint8_t st[1] = {0x71};
    dm_i2cemu_rx(&e, st, 1, 0);
    CHECK(dm_i2cemu_tx(&e, r, 1, 0) == 1 && r[0] == 0x18, "status: calibrated");
    const uint8_t meas[3] = {0xAC, 0x33, 0x00};
    dm_i2cemu_rx(&e, meas, 3, 0);
    double t, h;
    CHECK(dm_i2cemu_tx(&e, r, 7, 0) == 7 && dm_aht20_decode(r, &t, &h) && std::fabs(t - 23.4) < 0.01 &&
              std::fabs(h - 45.6) < 0.01,
          "the tester's own decoder reads it back: %.3f C %.3f %%", t, h);
    CHECK(dm_i2cemu_tx_len(&e) == 1, "after the measurement a probe / status read is 1 byte");
}

int main()
{
    test_civil();
    test_ds3231();
    test_aht20();
    return check_summary();
}
