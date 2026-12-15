// Host tests: decoding the sensors' values from sniffed transactions (dm_i2cwatch).
#include <cstdio>
#include <cstring>
#include <string>

#include "check.h"
#include "dm_i2cwatch.h"

static std::string hex(const uint8_t *b, size_t n)
{
    std::string s;
    char t[4];
    for (size_t i = 0; i < n; i++) {
        snprintf(t, sizeof t, " %02X", b[i]);
        s += t;
    }
    return s;
}

static const dm_watch_dev_t *find(const dm_i2cwatch_t &w, uint8_t a)
{
    for (int i = 0; i < w.n; i++)
        if (w.dev[i].addr == a) return &w.dev[i];
    return nullptr;
}

int main()
{
    // names: an out-of-range kind (also a negative one) is "", not past the table
    CHECK(std::string(dm_watch_name((dm_watch_kind_t)-1)).empty(), "negative kind has a name");
    CHECK(std::string(dm_watch_name((dm_watch_kind_t)(DM_W_MAX17048 + 1))).empty(), "kind past the end has a name");
    CHECK(std::string(dm_watch_name(DM_W_MAX17048)) == "MAX17048", "MAX17048 name");

    dm_i2cwatch_t w;
    dm_i2cwatch_init(&w);
    uint32_t t = 1000;

    // INA226: the config register tells the type, then bus 0x0FA0 = 5.000 V, shunt 0xFFF4 = -0.030 mV
    dm_i2cwatch_feed(&w, "0x40 W 00 | R 41 27", t);
    dm_i2cwatch_feed(&w, "0x40 W 02 | R 0F A0", t);
    dm_i2cwatch_feed(&w, "0x40 W 01 | R FF F4", t);
    const dm_watch_dev_t *d = find(w, 0x40);
    CHECK(d && d->kind == DM_W_INA226 && std::string(d->value) == "5.000 V  -0.030 mV", "INA226: '%s'",
          d ? d->value : "");

    // MAX17048: voltage and SoC arrive in separate reads, each half kept per watch and device —
    // a fresh watch must not show a half seen by another one (they were function-static)
    {
        dm_i2cwatch_t a, b;
        dm_i2cwatch_init(&a);
        dm_i2cwatch_init(&b);
        dm_i2cwatch_feed(&a, "0x36 W 02 | R D0 00", t);
        const dm_watch_dev_t *g = find(a, 0x36);
        CHECK(g && g->kind == DM_W_MAX17048 && std::string(g->value) == "4.160 V", "gauge A: '%s'",
              g ? g->value : "");
        dm_i2cwatch_feed(&b, "0x36 W 04 | R 5A 00", t);
        g = find(b, 0x36);
        CHECK(g && std::string(g->value) == "90 %", "gauge B, SoC only: '%s'", g ? g->value : "");
        dm_i2cwatch_feed(&b, "0x36 W 02 | R D0 00", t);
        CHECK(g && std::string(g->value) == "4.160 V  90 %", "gauge B: '%s'", g ? g->value : "");
    }

    // BMP280: chip id, the calibration read at start-up (datasheet example), a forced measurement
    dm_i2cwatch_feed(&w, "0x77 W D0 | R 58", t);
    static const int dig[12] = {27504, 26435, -1000, 36477, -10685, 3024, 2855, 140, -7, 15500, -14600, 6000};
    uint8_t cal[24];
    for (size_t i = 0; i < 12; i++) cal[2 * i] = (uint8_t)(dig[i] & 0xFF), cal[2 * i + 1] = (uint8_t)((dig[i] >> 8) & 0xFF);
    dm_i2cwatch_feed(&w, ("0x77 W 88 | R" + hex(cal, 24)).c_str(), t);
    const uint8_t data[6] = {415148 >> 12, (415148 >> 4) & 0xFF, (415148 & 0xF) << 4,
                             519888 >> 12, (519888 >> 4) & 0xFF, (519888 & 0xF) << 4};
    dm_i2cwatch_feed(&w, "0x77 W F4 25", t);
    dm_i2cwatch_feed(&w, ("0x77 W F7 | R" + hex(data, 6)).c_str(), t);
    d = find(w, 0x77);
    CHECK(d && d->kind == DM_W_BMP280 && std::string(d->value) == "25.1 °C  1006.5 hPa", "BMP280: '%s'",
          d ? d->value : "");

    // SHT4x: the command in one transaction, the answer in the next (25.0 °C, 56.5 %)
    dm_i2cwatch_feed(&w, "0x44 W FD", t);
    dm_i2cwatch_feed(&w, "0x44 R 66 66 93 80 00 A2", t + 10);
    d = find(w, 0x44);
    CHECK(d && d->kind == DM_W_SHT4X && std::string(d->value) == "25.0 °C  57 %", "SHT4x: '%s'", d ? d->value : "");
    dm_i2cwatch_feed(&w, "0x44 W FD", t);
    dm_i2cwatch_feed(&w, "0x44 R 66 66 94 80 00 A2", t + 20);
    CHECK(d->crc_errors == 1, "a CRC error is counted");

    // AHT20 (7 bytes with CRC), DS3231 time, an unknown device
    dm_i2cwatch_feed(&w, "0x38 W AC 33 00", t);
    dm_i2cwatch_feed(&w, "0x38 R 18 74 BC 75 DF 3B F6", t);
    d = find(w, 0x38);
    CHECK(d && std::string(d->value) == "23.4 °C  46 %", "AHT20: '%s'", d ? d->value : "");
    dm_i2cwatch_feed(&w, "0x68 W 00 | R 06 51 21 07 06 12 26", t);
    d = find(w, 0x68);
    CHECK(d && std::string(d->value) == "2026-12-06 21:51:06", "DS3231: '%s'", d ? d->value : "");
    dm_i2cwatch_feed(&w, "0x5A W 07 | R 3A 12", t);
    dm_i2cwatch_feed(&w, "0x5A W 07 | R 3A 13", t);
    d = find(w, 0x5A);
    CHECK(d && std::string(d->value) == "reg 07: 3A 13", "unknown: '%s'", d ? d->value : "");

    // NACKed probes create nothing; the text lists answering devices in address order
    dm_i2cwatch_feed(&w, "0x10 R NACK", t);
    CHECK(!find(w, 0x10), "a NACK is not a device");
    char out[512];
    dm_i2cwatch_text(&w, out, sizeof out);
    std::string s(out);
    CHECK(s.find("0x38 AHT20") < s.find("0x40 INA226") && s.find("0x40 INA226") < s.find("0x77 BMP280") &&
              s.find("CRC!") != std::string::npos,
          "%s", out);
    // rate: transactions per second
    dm_watch_dev_t *ina = &w.dev[0];
    for (int i = 0; i < w.n; i++) if (w.dev[i].addr == 0x40) ina = &w.dev[i];
    for (int k = 0; k < 5; k++) dm_i2cwatch_feed(&w, "0x40 W 02 | R 0F A0", 3000 + 100 * k);
    dm_i2cwatch_feed(&w, "0x40 W 02 | R 0F A0", 4100);
    CHECK(ina->per_s == 5, "per second: %u", ina->per_s);
    // what a transaction means (after it was fed)
    auto say = [&](const char *line) {
        dm_i2cwatch_feed(&w, line, 5000);
        static char e[96];
        dm_i2cwatch_explain(&w, line, e, sizeof e);
        return std::string(e);
    };
    CHECK(say("0x77 W D0 | R 58") == "BMP280: chip id → BMP280", "'%s'", say("0x77 W D0 | R 58").c_str());
    CHECK(say("0x40 W 02 | R 0F A0") == "INA226: bus → 5.000 V", "'%s'", say("0x40 W 02 | R 0F A0").c_str());
    CHECK(say("0x40 W 00 | R 41 27") == "INA226: config → 4127", "'%s'", say("0x40 W 00 | R 41 27").c_str());
    CHECK(say("0x44 W FD") == "SHT4x: measure T+RH (high precision)", "'%s'", say("0x44 W FD").c_str());
    CHECK(say("0x44 R 66 66 93 80 00 A2") == "SHT4x: → 25.0 °C  57 %", "'%s'",
          say("0x44 R 66 66 93 80 00 A2").c_str());
    CHECK(say("0x38 R 18") == "AHT20: status 18 (idle, calibrated)", "'%s'", say("0x38 R 18").c_str());
    CHECK(say("0x77 W F4 25") == "BMP280: start: forced, T x1, p x1", "'%s'", say("0x77 W F4 25").c_str());
    CHECK(say("0x77 W F5 A0") == "BMP280: config ← A0", "'%s'", say("0x77 W F5 A0").c_str());
    CHECK(say("0x77 W 88 | R 70 6B 43 67 18 FC 7D 8E 43 D6 D0 0B 27 0B 8C 00 F9 FF 8C 3C F8 C6 70 17") ==
              "BMP280: calibration (24 bytes)",
          "calibration");
    CHECK(say("0x68 W 00 | R 06 51 21 07 06 12 26") == "DS3231: time → 2026-12-06 21:51:06", "'%s'",
          say("0x68 W 00 | R 06 51 21 07 06 12 26").c_str());
    CHECK(say("0x08 R NACK") == "nobody at 0x08", "'%s'", say("0x08 R NACK").c_str());
    CHECK(say("0x3C R NACK") == "nobody at 0x3C (OLED SSD1306 / SH1106?)", "'%s'", say("0x3C R NACK").c_str());
    CHECK(say("0x40 R 41") == "INA226: present", "'%s'", say("0x40 R 41").c_str());
    return check_summary();
}
