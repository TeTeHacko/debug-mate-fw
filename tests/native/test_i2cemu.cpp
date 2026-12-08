// Host tests: emulated I2C devices (dm_i2cemu) driven the way their usual drivers do; the answers
// are decoded back with the sniffer's / tester's own conversions (dm_i2cdev).
#include <cmath>
#include <cstring>
#include <initializer_list>

#include "check.h"
#include "dm_i2cdev.h"
#include "dm_i2cemu.h"

// A master transaction: write w (may be empty), then read n bytes (as the slave sends them).
static size_t xfer(dm_i2cemu_t *e, std::initializer_list<uint8_t> w, uint8_t *r, size_t n, uint64_t now = 0)
{
    if (w.size()) {
        dm_i2cemu_rx(e, w.begin(), w.size(), now);
    }
    if (!n) {
        return 0;
    }
    uint8_t a[64];
    size_t k = dm_i2cemu_tx(e, a, sizeof a, now);
    for (size_t i = 0; i < n; i++) {
        r[i] = i < k ? a[i] : 0xFF;
    }
    dm_i2cemu_read_done(e, n);
    return k;
}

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
    dm_i2cemu_init(&e, DM_EMU_DS3231, 0);
    CHECK(e.addr == 0x68, "address %02x", e.addr);
    uint8_t r[8];
    // RTClib lostPower(): read 0x0F → OSF set before a time is known
    xfer(&e, {0x0F}, r, 1, 100);
    CHECK(r[0] & 0x80, "OSF set at start: %02x", r[0]);

    dm_i2cemu_set_time(&e, 1796596245, 1000);
    xfer(&e, {0x00}, r, 7, 1003); // 3 s later: 22:30:48, Sunday 6 Dec 2026
    const uint8_t want[7] = {0x48, 0x30, 0x22, 7, 0x06, 0x12, 0x26};
    CHECK(std::memcmp(r, want, 7) == 0, "now(): %02x %02x %02x %02x %02x %02x %02x", r[0], r[1], r[2], r[3], r[4],
          r[5], r[6]);
    CHECK(e.ptr == 7, "the pointer moved by what was read: %d", e.ptr);
    xfer(&e, {}, r, 1, 1003);
    CHECK(r[0] == 0x00, "a read without a pointer continues at 0x07 (alarm 1): %02x", r[0]);
    xfer(&e, {0x0F}, r, 1, 1003);
    CHECK(!(r[0] & 0x80), "OSF cleared by setting the time");

    // RTClib adjust(): pointer 0 + 7 bytes (2024-02-29 12:00:00 Thu)
    xfer(&e, {0x00, 0x00, 0x00, 0x12, 4, 0x29, 0x02, 0x24}, r, 0, 5000);
    CHECK(dm_i2cemu_time(&e, 5010) == 1709208010, "adjust: %u", dm_i2cemu_time(&e, 5010));
    xfer(&e, {0x12}, r, 2, 5000);
    CHECK(r[1] == 0x00, "the pointer wraps past 0x12 to the seconds");
    // temperature: read-only, set as a value; OSF can only be cleared
    dm_i2cemu_set(&e, 0, -3.25);
    xfer(&e, {0x11, 99, 0}, r, 0, 5000);
    xfer(&e, {0x0F, 0x80}, r, 0, 5000);
    xfer(&e, {0x0F}, r, 4, 5000);
    CHECK(!(r[0] & 0x80) && (int8_t)r[2] == -4 && r[3] == 0xC0, "status %02x, temp %d %02x", r[0], (int8_t)r[2], r[3]);
}

static void test_aht20()
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, DM_EMU_AHT20, 0);
    dm_i2cemu_set(&e, 0, 23.4);
    dm_i2cemu_set(&e, 1, 45.6);
    uint8_t r[7];
    xfer(&e, {0x71}, r, 1);
    CHECK(r[0] == 0x18, "status: calibrated");
    xfer(&e, {0xAC, 0x33, 0x00}, r, 7);
    double t, h;
    CHECK(dm_aht20_decode(r, &t, &h) && std::fabs(t - 23.4) < 0.01 && std::fabs(h - 45.6) < 0.01,
          "decoded: %.3f C %.3f %%", t, h);
    xfer(&e, {}, r, 1);
    CHECK(r[0] == 0x18, "after the measurement a read is the status again");
}

static void test_sht4x()
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, DM_EMU_SHT4X, 0x45);
    CHECK(e.addr == 0x45, "the SHT4x's B address");
    dm_i2cemu_init(&e, DM_EMU_SHT4X, 0x50);
    CHECK(e.addr == 0x44, "an address it cannot have → the default");
    dm_i2cemu_set(&e, 0, -12.5);
    dm_i2cemu_set(&e, 1, 87.0);
    uint8_t r[6];
    double t, h;
    for (uint8_t cmd : {0xFD, 0xF6, 0xE0, 0x39}) {
        xfer(&e, {cmd}, r, 6);
        CHECK(dm_sht4x_decode(r, &t, &h) && std::fabs(t + 12.5) < 0.01 && std::fabs(h - 87.0) < 0.01,
              "cmd %02x: %.3f C %.3f %%", cmd, t, h);
    }
    xfer(&e, {0x89}, r, 6);
    CHECK(r[2] == dm_crc8_sensirion(r, 2) && r[5] == dm_crc8_sensirion(r + 3, 2), "serial number with CRCs");
    uint8_t a[8];
    xfer(&e, {0x94}, r, 0);
    CHECK(dm_i2cemu_tx(&e, a, sizeof a, 0) == 0, "no answer without a measurement command");
}

static void bmp280_check(dm_emu_kind_t kind)
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, kind, 0x76);
    uint8_t id;
    xfer(&e, {0xD0}, &id, 1);
    CHECK(id == (kind == DM_EMU_BME280 ? 0x60 : 0x58), "chip id %02x", id);
    dm_i2cemu_set(&e, 0, 31.7);
    dm_i2cemu_set(&e, 1, 987.65);
    uint8_t cal[24], d[6];
    xfer(&e, {0x88}, cal, 24); // one burst (BMP280 driver); Adafruit reads it 2 bytes at a time:
    uint8_t cal2[24];
    for (int i = 0; i < 24; i += 2) {
        xfer(&e, {(uint8_t)(0x88 + i)}, cal2 + i, 2);
    }
    CHECK(std::memcmp(cal, cal2, 24) == 0, "the calibration is the same whatever the read length");
    xfer(&e, {0xF4, 0x25}, d, 0); // forced, T x1, p x1
    uint8_t mode;
    xfer(&e, {0xF4}, &mode, 1);
    CHECK(mode == 0x24, "forced measurement done at once (back in sleep): %02x", mode);
    xfer(&e, {0xF7}, d, 6);
    dm_bmp280_calib_t c;
    dm_bmp280_calib(cal, &c);
    double t, p;
    CHECK(dm_bmp280_decode(&c, d, &t, &p) && std::fabs(t - 31.7) < 0.01 && std::fabs(p - 98765) < 1.0,
          "decoded: %.3f C %.2f Pa", t, p);
    // reads continue where the last one ended (auto-increment): 0xF7 + 6 = 0xFD
    CHECK(e.ptr == 0xFD, "pointer after the data: %02x", e.ptr);
    xfer(&e, {0xE0, 0xB6}, d, 0);
    xfer(&e, {0xF4}, &mode, 1);
    CHECK(mode == 0x00, "soft reset");
}

static void test_bme280_humidity()
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, DM_EMU_BME280, 0);
    dm_i2cemu_set(&e, 0, 24.0);
    dm_i2cemu_set(&e, 2, 63.5);
    uint8_t r[32];
    xfer(&e, {0xA1}, r, 1);
    uint8_t h1 = r[0];
    xfer(&e, {0xE1}, r, 7);
    double h2 = (int16_t)(r[1] << 8 | r[0]), h3 = r[2];
    double h4 = (int16_t)((int8_t)r[3] * 16 | (r[4] & 15)), h5 = (int16_t)((int8_t)r[5] * 16 | r[4] >> 4);
    double h6 = (int8_t)r[6];
    uint8_t cal[24], d[8];
    xfer(&e, {0x88}, cal, 24);
    xfer(&e, {0xF7}, d, 8); // BME280: p, T, H in one burst
    dm_bmp280_calib_t c;
    dm_bmp280_calib(cal, &c);
    double t, p;
    dm_bmp280_decode(&c, d, &t, &p);
    // BME280 datasheet §8.1 (double), as a driver computes it
    double v = t * 5120.0 - 76800.0;
    double adc_h = d[6] << 8 | d[7];
    v = (adc_h - (h4 * 64.0 + h5 / 16384.0 * v)) * (h2 / 65536.0 * (1.0 + h6 / 67108864.0 * v * (1.0 + h3 / 67108864.0 * v)));
    v = v * (1.0 - h1 * v / 524288.0);
    CHECK(std::fabs(t - 24.0) < 0.01 && std::fabs(v - 63.5) < 0.05, "BME280: %.3f C %.3f %%RH", t, v);
}

static void test_bmp388()
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, DM_EMU_BMP388, 0);
    uint8_t r[21], d[6];
    xfer(&e, {0x00}, r, 1);
    CHECK(r[0] == 0x50, "chip id %02x", r[0]);
    dm_i2cemu_set(&e, 0, 8.25);
    dm_i2cemu_set(&e, 1, 1020.4);
    xfer(&e, {0x31}, r, 21);
    xfer(&e, {0x1B, 0x13}, d, 0); // PWR_CTRL: forced, press + temp on
    uint8_t pwr;
    xfer(&e, {0x1B}, &pwr, 1);
    CHECK(pwr == 0x03, "forced mode done at once: %02x", pwr);
    xfer(&e, {0x04}, d, 6);
    dm_bmp3_calib_t c;
    dm_bmp3_calib(r, &c);
    double t, p;
    dm_bmp3_compensate(&c, d, &t, &p);
    CHECK(std::fabs(t - 8.25) < 0.01 && std::fabs(p - 102040) < 1.0, "decoded: %.3f C %.2f Pa", t, p);
    xfer(&e, {0x03}, r, 1);
    CHECK(r[0] == 0x70, "status: data ready");
}

static uint16_t be(const uint8_t *r)
{
    return (uint16_t)(r[0] << 8 | r[1]);
}

static void test_ina226()
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, DM_EMU_INA226, 0x45);
    CHECK(e.addr == 0x45, "A0/A1 address");
    uint8_t r[4];
    xfer(&e, {0xFE}, r, 2);
    CHECK(be(r) == 0x5449, "manufacturer TI");
    xfer(&e, {0xFF}, r, 2);
    CHECK(be(r) == 0x2260, "die id");
    xfer(&e, {0x00}, r, 2);
    CHECK(be(r) == 0x4127, "config after reset");
    dm_i2cemu_set(&e, 0, 12.0);   // bus 12 V
    dm_i2cemu_set(&e, 1, -0.5);   // 0.5 A flowing back
    dm_i2cemu_set(&e, 2, 0.01);   // 10 mΩ
    xfer(&e, {0x05, 0x0A, 0x00}, r, 0); // calibration 2560: current LSB 0.2 mA for 10 mΩ
    xfer(&e, {0x01}, r, 2);
    CHECK((int16_t)be(r) == -2000, "shunt: -5 mV = -2000 × 2.5 µV: %d", (int16_t)be(r));
    xfer(&e, {0x02}, r, 2);
    CHECK(be(r) == 9600, "bus: 12 V / 1.25 mV: %u", be(r));
    xfer(&e, {0x04}, r, 2);
    CHECK((int16_t)be(r) == -2500, "current: -2000 × 2560 / 2048: %d", (int16_t)be(r));
    xfer(&e, {0x03}, r, 2);
    CHECK(be(r) == 1200, "power: 2500 × 9600 / 20000: %u", be(r));
    xfer(&e, {}, r, 4);
    CHECK(be(r) == 1200 && be(r + 2) == 1200, "no auto-increment: the same register again");
    xfer(&e, {0x00, 0xC1, 0x27}, r, 0); // RST
    xfer(&e, {0x05}, r, 2);
    CHECK(be(r) == 0, "reset clears the calibration");
}

static void test_max17048()
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, DM_EMU_MAX17048, 0);
    uint8_t r[4];
    xfer(&e, {0x08}, r, 2);
    CHECK(be(r) == 0x0012, "VERSION");
    dm_i2cemu_set(&e, 0, 3.712);
    dm_i2cemu_set(&e, 1, 57.3);
    dm_i2cemu_set(&e, 2, -2.5);
    xfer(&e, {0x02}, r, 4); // VCELL + SOC in one read (auto-increment)
    CHECK(std::fabs(dm_max17048_volts(be(r)) - 3.712) < 1e-4 && std::fabs(dm_max17048_soc(be(r + 2)) - 57.3) < 0.01,
          "%.4f V %.2f %%", dm_max17048_volts(be(r)), dm_max17048_soc(be(r + 2)));
    xfer(&e, {0x16}, r, 2);
    CHECK((int16_t)be(r) == -12, "CRATE: -2.5 %%/h / 0.208: %d", (int16_t)be(r));
    xfer(&e, {0x0C, 0x97, 0x00}, r, 0);
    xfer(&e, {0x0C}, r, 2);
    CHECK(be(r) == 0x9700, "CONFIG written");
}

static void test_pcf8574()
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, DM_EMU_PCF8574, 0x3A);
    CHECK(e.addr == 0x3A, "PCF8574A address");
    uint8_t r[2];
    xfer(&e, {}, r, 1);
    CHECK(r[0] == 0xFF, "power-up: all high");
    dm_i2cemu_set(&e, 0, 0xF5); // inputs 1 and 3 pulled low outside
    xfer(&e, {0x0F}, r, 2);     // outputs 4-7 low, 0-3 released
    CHECK(r[0] == 0x05 && r[1] == 0x05, "latch & inputs: %02x %02x", r[0], r[1]);
}

static void test_text()
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, DM_EMU_BMP280, 0x76);
    char s[96];
    dm_i2cemu_text(&e, s, sizeof s);
    CHECK(std::strcmp(s, "BMP280 at 0x76: 22.00 °C  1013.25 hPa") == 0, "%s", s);
    CHECK(dm_i2cemu_text(&e, s, 8) == 7, "truncated");
    for (int k = 0; k < DM_EMU_KINDS; k++) {
        dm_i2cemu_init(&e, (dm_emu_kind_t)k, 0);
        CHECK(dm_emu_addr_ok((dm_emu_kind_t)k, dm_emu_addr[k]) && dm_i2cemu_text(&e, s, sizeof s) > 10, "%s", s);
    }
}

// 0x80000 is the BMP280's "skipped" raw value (compensation refuses it): the search visits it, so it
// stood for stack garbage there, and a value right at it must not be emitted either.
static void test_bmp280_skipped_raw()
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, DM_EMU_BMP280, 0x76);
    uint8_t cal[24], d[6];
    xfer(&e, {0x88}, cal, 24);
    dm_bmp280_calib_t c;
    dm_bmp280_calib(cal, &c);
    double t_at, p_at, t, p;
    CHECK(dm_bmp280_compensate(&c, 0x80001, 0x80001, &t_at, &p_at), "compensate at 0x80001");
    dm_i2cemu_set(&e, 0, t_at); // the temperature / pressure right at the skipped raw value
    dm_i2cemu_set(&e, 1, p_at / 100.0);
    xfer(&e, {0xF4, 0x25}, d, 0);
    xfer(&e, {0xF7}, d, 6);
    int32_t raw_p = (int32_t)((uint32_t)d[0] << 12 | (uint32_t)d[1] << 4 | d[2] >> 4);
    int32_t raw_t = (int32_t)((uint32_t)d[3] << 12 | (uint32_t)d[4] << 4 | d[5] >> 4);
    CHECK(raw_t == 0x80001 && raw_p == 0x80001, "raw t 0x%x p 0x%x", raw_t, raw_p);
    CHECK(dm_bmp280_decode(&c, d, &t, &p) && std::fabs(t - t_at) < 0.01 && std::fabs(p - p_at) < 1.0,
          "decoded %.3f °C %.1f Pa, want %.3f %.1f", t, p, t_at, p_at);
}

// An out-of-range kind (also a negative one) falls back to the first device, not past the tables.
static void test_bad_kind()
{
    dm_i2cemu_t e;
    dm_i2cemu_init(&e, (dm_emu_kind_t)-1, 0);
    CHECK(e.kind == DM_EMU_DS3231, "negative kind -> %d", (int)e.kind);
    dm_i2cemu_init(&e, (dm_emu_kind_t)DM_EMU_KINDS, 0);
    CHECK(e.kind == DM_EMU_DS3231, "kind past the end -> %d", (int)e.kind);
}

int main()
{
    test_civil();
    test_bad_kind();
    test_ds3231();
    test_aht20();
    test_sht4x();
    bmp280_check(DM_EMU_BMP280);
    bmp280_check(DM_EMU_BME280);
    test_bmp280_skipped_raw();
    test_bme280_humidity();
    test_bmp388();
    test_ina226();
    test_max17048();
    test_pcf8574();
    test_text();
    return check_summary();
}
