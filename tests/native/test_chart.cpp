// Host tests: current chart decimation, log axis, LED bar level.
#include <cmath>
#include <cstdint>
#include <string>

#include "check.h"
#include "dm_chart.h"

static void test_decimation()
{
    static dm_chart_t c;
    dm_chart_init(&c, 1000); // 1 ms per column
    // 5 samples per ms, one spike in the second bin.
    unsigned pushed = 0;
    for (int k = 0; k < 15; k++) {
        double i = (k == 7) ? 0.1 : 0.001 * (k % 5 + 1);
        pushed += dm_chart_add(&c, 10000 + (uint64_t)k * 200, i);
    }
    CHECK(pushed == 2, "two complete bins: %u", pushed);
    dm_chart_col_t out[DM_CHART_COLS];
    size_t n = dm_chart_copy(&c, out, DM_CHART_COLS);
    CHECK(n == 2, "copied %zu", n);
    CHECK(out[0].min_A == 0.001f && out[0].max_A == 0.005f && std::fabs(out[0].mean_A - 0.003f) < 1e-7, "bin 0");
    CHECK(out[1].max_A == 0.1f, "spike kept in max");
    CHECK(std::fabs(out[1].mean_A - (0.001 + 0.002 + 0.1 + 0.004 + 0.005) / 5) < 1e-7, "bin 1 mean %g",
          (double)out[1].mean_A);
}

static void test_gaps_and_wrap()
{
    static dm_chart_t c;
    dm_chart_init(&c, 1000);
    dm_chart_add(&c, 0, 1e-3);
    unsigned p = dm_chart_add(&c, 3500, 2e-3); // bins 0 done, 1 and 2 empty, now in bin 3
    CHECK(p == 3, "gap pushes NAN columns: %u", p);
    dm_chart_col_t out[DM_CHART_COLS];
    size_t n = dm_chart_copy(&c, out, DM_CHART_COLS);
    CHECK(n == 3 && out[0].max_A == 1e-3f && std::isnan(out[1].min_A) && std::isnan(out[2].mean_A), "gap columns");
    // A huge gap is capped at one screen of NAN columns.
    p = dm_chart_add(&c, 3500 + 10000000, 1e-3);
    CHECK(p == 1 + DM_CHART_COLS, "capped gap: %u", p);
    CHECK(c.count == DM_CHART_COLS, "full ring");
    // Bin alignment survives the gap: next bin starts on the 1 ms grid.
    CHECK((c.bin_start - 0) % 1000 == 0, "grid kept");
    // Wrap: oldest → newest order.
    dm_chart_init(&c, 10);
    for (int k = 0; k <= DM_CHART_COLS + 50; k++) dm_chart_add(&c, (uint64_t)k * 10, k);
    n = dm_chart_copy(&c, out, DM_CHART_COLS);
    CHECK(n == DM_CHART_COLS && out[0].mean_A == 50.0f && out[DM_CHART_COLS - 1].mean_A == (float)(DM_CHART_COLS + 49),
          "ring order %g .. %g", (double)out[0].mean_A, (double)out[DM_CHART_COLS - 1].mean_A);
    n = dm_chart_copy(&c, out, 10);
    CHECK(n == 10 && out[9].mean_A == (float)(DM_CHART_COLS + 49), "copy newest 10");
    dm_chart_clear(&c);
    CHECK(c.count == 0 && c.bin_us == 10, "clear keeps the time base");
}

static void test_axis()
{
    dm_chart_col_t cols[3] = {{5e-6f, 2e-5f, 1e-5f}, {NAN, NAN, NAN}, {3e-6f, 4e-3f, 1e-3f}};
    int lo, hi;
    dm_chart_autoscale(cols, 3, 1e-7, 2, &lo, &hi);
    CHECK(lo == -6 && hi == -2, "3 uA .. 4 mA → 1e-6 .. 1e-2: %d %d", lo, hi);
    dm_chart_autoscale(cols, 1, 1e-7, 2, &lo, &hi);
    CHECK(lo == -6 && hi == -4, "5..20 uA, span 2: %d %d", lo, hi);
    dm_chart_col_t z[1] = {{0, 0, 0}};
    dm_chart_autoscale(z, 1, 1e-7, 2, &lo, &hi);
    CHECK(lo == -7 && hi == -5, "zeros sit on the floor, span grows up: %d %d", lo, hi);
    dm_chart_autoscale(cols + 1, 1, 1e-7, 3, &lo, &hi);
    CHECK(hi - lo == 3, "no data → floor, span 3");
    dm_chart_col_t exact[1] = {{1e-3f, 1e-3f, 1e-3f}};
    dm_chart_autoscale(exact, 1, 1e-7, 1, &lo, &hi);
    CHECK(lo == -3 && hi == -2, "exact decade: %d %d", lo, hi);

    CHECK(dm_chart_y(1e-2, -6, -2, 101) == 0, "top");
    CHECK(dm_chart_y(1e-6, -6, -2, 101) == 100, "bottom");
    CHECK(dm_chart_y(1e-4, -6, -2, 101) == 50, "middle");
    CHECK(dm_chart_y(0, -6, -2, 101) == 100 && dm_chart_y(-1, -6, -2, 101) == 100, "≤ 0 at bottom");
    CHECK(dm_chart_y(10, -6, -2, 101) == 0 && dm_chart_y(1e-9, -6, -2, 101) == 100, "clamped");
}

static void test_led_level()
{
    CHECK(dm_chart_led_level(0) == 0 && dm_chart_led_level(0.9e-6) == 0 && dm_chart_led_level(NAN) == 0, "off");
    CHECK(dm_chart_led_level(1e-6) == 1, "1 uA");
    CHECK(dm_chart_led_level(5e-6) == 1 && dm_chart_led_level(5.3e-6) == 2, "step ×5.18");
    CHECK(dm_chart_led_level(0.49) == 8 && dm_chart_led_level(0.5) == 9 && dm_chart_led_level(2.0) == 9, "top");
    int prev = 0;
    bool mono = true;
    for (double i = 1e-7; i < 3; i *= 1.01) {
        int l = dm_chart_led_level(i);
        mono = mono && l >= prev;
        prev = l;
    }
    CHECK(mono, "monotonic");
    // Typical loads land on distinct levels: sleeping MCU ~µA, idle radio node ~5 mA, LoRa TX ~100 mA.
    CHECK(dm_chart_led_level(10e-6) == 2 && dm_chart_led_level(5e-3) == 6 && dm_chart_led_level(0.1) == 8,
          "%d %d %d", dm_chart_led_level(10e-6), dm_chart_led_level(5e-3), dm_chart_led_level(0.1));
}

static void test_decade_label()
{
    char b[16];
    struct {
        int d;
        const char *s;
    } t[] = {{-9, "1 nA"}, {-7, "100 nA"}, {-6, "1 µA"}, {-5, "10 µA"}, {-4, "100 µA"},
             {-3, "1 mA"}, {-1, "100 mA"}, {0, "1 A"}, {1, "10 A"}, {2, "100 A"}, {-10, "1e-10 A"}, {3, "1e3 A"}};
    for (auto &e : t) {
        dm_chart_decade_label(e.d, b, sizeof b);
        CHECK(std::string(b) == e.s, "%d → '%s' (want '%s')", e.d, b, e.s);
    }
}

int main()
{
    test_decade_label();
    test_decimation();
    test_gaps_and_wrap();
    test_axis();
    test_led_level();
    return check_summary();
}
