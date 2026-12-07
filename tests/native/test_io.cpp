// Host tests: IO port mode decoding (dm_io) — DHT11 / DHT22 frames, ultrasonic echo, frequency.
#include <cmath>
#include <vector>

#include "check.h"
#include "dm_io.h"

static std::vector<dm_pulse_t> dht_frame(const uint8_t b[5], uint32_t one_us = 70)
{
    std::vector<dm_pulse_t> p = {{1, 30}, {0, 82}, {1, 78}}; // host release, response low / high
    for (int i = 0; i < 40; i++) {
        bool bit = (b[i / 8] >> (7 - i % 8)) & 1;
        p.push_back({0, 52});
        p.push_back({1, bit ? one_us : 27u});
    }
    p.push_back({0, 54});
    return p;
}

static bool near(double a, double b) { return std::fabs(a - b) < 1e-9; }

static void test_dht()
{
    double t, h;
    bool d11;
    // AM2302 datasheet example: RH 65.2 %, T 35.1 °C
    const uint8_t dht22[5] = {0x02, 0x8C, 0x01, 0x5F, 0xEE};
    auto p = dht_frame(dht22);
    CHECK(dm_dht_decode(p.data(), p.size(), &t, &h, &d11) && !d11 && near(h, 65.2) && near(t, 35.1),
          "DHT22 %.1f %% %.1f C", h, t);
    // negative temperature: -10.1 °C
    const uint8_t neg[5] = {0x02, 0x8C, 0x80, 0x65, (uint8_t)(0x02 + 0x8C + 0x80 + 0x65)};
    p = dht_frame(neg);
    CHECK(dm_dht_decode(p.data(), p.size(), &t, &h, &d11) && near(t, -10.1), "DHT22 negative %.1f", t);
    // DHT11: 45 % 23.4 °C
    const uint8_t dht11[5] = {45, 0, 23, 4, 72};
    p = dht_frame(dht11, 68);
    CHECK(dm_dht_decode(p.data(), p.size(), &t, &h, &d11) && d11 && near(h, 45.0) && near(t, 23.4),
          "DHT11 %.1f %% %.1f C", h, t);
    // checksum error, truncated frame, no response
    const uint8_t bad[5] = {0x02, 0x8C, 0x01, 0x5F, 0xEF};
    p = dht_frame(bad);
    CHECK(!dm_dht_decode(p.data(), p.size(), &t, &h, &d11), "checksum");
    p = dht_frame(dht22);
    p.resize(40);
    CHECK(!dm_dht_decode(p.data(), p.size(), &t, &h, &d11), "truncated");
    std::vector<dm_pulse_t> idle = {{1, 30000}};
    CHECK(!dm_dht_decode(idle.data(), idle.size(), &t, &h, &d11), "nothing connected");
}

static void test_ultrasonic()
{
    double cm;
    // our trigger (short), the module holds low, then the echo: 1160 µs = 20 cm
    std::vector<dm_pulse_t> p = {{1, 10}, {0, 450}, {1, 1160}, {0, 100}};
    CHECK(dm_ultrasonic_cm(p.data(), p.size(), &cm) && near(cm, 20.0), "20 cm: %.2f", cm);
    std::vector<dm_pulse_t> none = {{1, 10}, {1, 30000}};
    CHECK(!dm_ultrasonic_cm(none.data(), none.size(), &cm), "no module");
    std::vector<dm_pulse_t> far = {{0, 400}, {1, 31000}};
    CHECK(!dm_ultrasonic_cm(far.data(), far.size(), &cm), "out of range");
}

int main()
{
    test_dht();
    test_ultrasonic();
    CHECK(near(dm_io_freq(250, 250000), 1000.0) && dm_io_freq(5, 0) == 0.0, "frequency");
    return check_summary();
}
