// Host tests: statistics (Ah/Wh integration with the correct /3600), calibration validation, formatting.
#include <cmath>
#include <cstring>
#include <limits>

#include "check.h"
#include "dm_power.h"

static bool near(double a, double b, double rel) { return std::fabs(a - b) <= rel * std::fabs(b); }

static void test_stats_constant_load()
{
    // 100 mA at 5 V for 1 h, samples every 200 ms (5 Hz like stock) → 0.1 Ah, 0.5 Wh.
    dm_stats_t s;
    dm_stats_reset(&s);
    uint32_t t = 12345;
    for (int i = 0; i <= 5 * 3600; i++, t += 200) {
        dm_stats_add(&s, 0.1, 0.5, (uint64_t)t * 1000);
    }
    CHECK(near(s.charge_Ah, 0.1, 1e-9), "Ah=%.12f", s.charge_Ah);
    CHECK(near(s.energy_Wh, 0.5, 1e-9), "Wh=%.12f", s.energy_Wh);
    CHECK(dm_stats_elapsed_s(&s, (uint64_t)(t - 200) * 1000) == 3600, "time=%u", dm_stats_elapsed_s(&s, (uint64_t)(t - 200) * 1000));
    // Stock bug: /1000/360 would give 10× too much — a safeguard that we do not have it.
    CHECK(!near(s.charge_Ah, 1.0, 0.01), "stock /360 bug");
}

static void test_stats_pulses()
{
    // µA background of 10 uA + a 50 mA pulse of 5 ms every second (BLE TX), sampled every 1 ms, 10 min.
    dm_stats_t s;
    dm_stats_reset(&s);
    double expect_Ah = 0;
    uint32_t t = 0;
    for (int ms = 0; ms <= 600000; ms++, t++) {
        double i = (ms % 1000) < 5 ? 0.050 : 10e-6;
        if (ms > 0) {
            expect_Ah += i / 3600000.0;
        }
        dm_stats_add(&s, i, i * 3.3, (uint64_t)t * 1000);
    }
    CHECK(near(s.charge_Ah, expect_Ah, 1e-9), "pulses Ah=%.12g exp=%.12g", s.charge_Ah, expect_Ah);
    CHECK(s.max_A == 0.050 && s.min_A == 10e-6, "min/max %g %g", s.min_A, s.max_A);
    CHECK(near(s.charge_Ah * 1000, (0.050 * 0.005 + 10e-6 * 0.995) / 3.6 * 600 / 1000 * 1000, 1e-3),
          "pulsy ≈ analyticky: %.9g mAh", s.charge_Ah * 1000);
}

static void test_stats_misc()
{
    dm_stats_t s;
    dm_stats_reset(&s);
    CHECK(dm_stats_elapsed_s(&s, 5000000) == 0, "before a sample");
    dm_stats_add(&s, 0.2, 1.0, 1000000);
    CHECK(s.charge_Ah == 0 && s.samples == 1, "the first sample does not integrate");
    dm_stats_add(&s, 0.1, 0.5, 2000000);
    CHECK(s.min_A == 0.1 && s.max_A == 0.2 && s.min_W == 0.5 && s.max_W == 1.0, "min/max");
    // millis overflow
    dm_stats_reset(&s);
    // µs resolution: kS/s samples 200 µs apart must integrate (ms resolution would give dt = 0)
    for (uint64_t us = 0; us <= 3600000000ull; us += 200) {
        dm_stats_add(&s, 1.0, 1.0, 10000000000ull + us);
    }
    CHECK(near(s.charge_Ah, 1.0, 1e-9), "5 kS/s for 1 h at 1 A = 1 Ah: %.12g", s.charge_Ah);
    CHECK(dm_stats_elapsed_s(&s, 10000000000ull + 3600000000ull) == 3600, "elapsed");
}

static void test_stats_stopped_window()
{
    // 100 mA at 5 V, a sample every 100 ms for 10 s, then the window is stopped.
    dm_stats_t s;
    dm_stats_reset(&s);
    for (uint64_t k = 0; k <= 100; k++) {
        dm_stats_add(&s, 0.1, 0.5, 1000000 + k * 100000);
    }
    dm_stats_stop(&s);
    dm_stats_t frozen = s;
    CHECK(s.stopped && dm_stats_elapsed_s(&s, 11000000) == 10, "stopped, 10 s");
    // more samples, bigger ones, later ones: nothing changes (time, average, max, Ah, Wh)
    for (uint64_t k = 101; k <= 300; k++) {
        dm_stats_add(&s, 2.0, 10.0, 1000000 + k * 100000);
    }
    CHECK(memcmp(&s, &frozen, sizeof s) == 0, "a stopped window ignores samples");
    CHECK(dm_stats_elapsed_s(&s, 1000000000) == 10, "and its time stands still");
    CHECK(near(dm_stats_mean_A(&s), 0.1, 1e-9) && near(s.max_A, 0.1, 1e-9), "average and maximum kept");
    // a reset starts a clean window that runs again
    dm_stats_reset(&s);
    CHECK(!s.stopped && !s.started, "reset: clean and running");
    dm_stats_add(&s, 0.5, 2.5, 5000000);
    dm_stats_add(&s, 0.5, 2.5, 6000000);
    CHECK(s.started && s.samples == 2 && near(s.max_A, 0.5, 1e-9), "counts again");
    // stopping an empty window keeps it empty
    dm_stats_reset(&s);
    dm_stats_stop(&s);
    dm_stats_add(&s, 0.1, 0.5, 1000);
    CHECK(!s.started && dm_stats_elapsed_s(&s, 5000000) == 0, "stopped before a sample");
}

static dm_readout_t readout(double i)
{
    return {i, 3.3, i, 3.3 * i};
}

static bool same(const dm_readout_t &a, const dm_readout_t &b)
{
    return a.current_A == b.current_A && a.voltage_V == b.voltage_V && a.disp_current_A == b.disp_current_A &&
           a.power_W == b.power_W;
}

static void test_hold()
{
    dm_hold_t h = {};
    dm_readout_t r = readout(0.1), live = readout(0.2);
    CHECK(same(dm_hold_apply(&h, false, &r), r), "live without a hold");
    dm_hold_engage(&h, &r); // the click: what was on the screen
    CHECK(same(dm_hold_apply(&h, true, &live), r), "frozen");
    live = readout(5.0);
    CHECK(same(dm_hold_apply(&h, true, &live), r), "still frozen");
    live = readout(0.3);
    CHECK(same(dm_hold_apply(&h, false, &live), live), "released: live again");
    // the page state says HOLD but the copy was never taken: the next values freeze
    live = readout(0.2);
    dm_readout_t first = dm_hold_apply(&h, true, &live);
    CHECK(same(first, live), "a hold without a copy takes the next values");
    live = readout(0.9);
    CHECK(same(dm_hold_apply(&h, true, &live), first), "then it stays");
    dm_hold_apply(&h, false, &live); // release forgets, a new hold takes a new copy
    r = readout(0.5);
    dm_hold_engage(&h, &r);
    live = readout(0.6);
    CHECK(same(dm_hold_apply(&h, true, &live), r), "a new copy");
}

static void test_average()
{
    const double a[] = {0.001, 0.002, 0.003};
    CHECK(dm_stock_average_current(a, 3) == 0.002, "avg");
    const double b[] = {0.0000005, 0.000001};
    CHECK(dm_stock_average_current(b, 2) == 0, "≤ 1 uA → 0");
    CHECK(dm_stock_average_current(a, 0) == 0, "empty");
}

static void test_calib_valid()
{
    dm_calib_t c;
    std::memset(&c, 0, sizeof c);
    CHECK(!dm_calib_valid(&c), "all zeros");
    c.value[30] = 5.209837;
    CHECK(dm_calib_valid(&c), "real value");
    c.value[3] = std::numeric_limits<double>::quiet_NaN();
    CHECK(!dm_calib_valid(&c), "NaN (blank EEPROM 0xFF…)");
    std::memset(&c, 0xFF, sizeof c);
    CHECK(!dm_calib_valid(&c), "0xFF");
    std::memset(&c, 0, sizeof c);
    c.value[0] = 1e6;
    CHECK(!dm_calib_valid(&c), "garbage");
}

static void test_fmt()
{
    char b[32];
    struct {
        double v;
        const char *unit, *want;
    } cases[] = {
        {0.012345, "A", "12.35 mA"},  {987.6e-6, "A", "987.6 µA"},  {1.2345, "A", "1.234 A"},
        {0.0, "A", "0.000 A"},        {5.01234, "V", "5.012 V"},    {0.0009999, "A", "999.9 µA"},
        {0.00099999, "A", "1.000 mA"}, {-0.0025, "A", "-2.500 mA"}, {1234.5, "Wh", "1.234 kWh"},
        {1e-9, "Ah", "0.001 µAh"},
    };
    for (auto &c : cases) {
        dm_fmt_si(b, sizeof b, c.v, c.unit);
        CHECK(std::strcmp(b, c.want) == 0, "%g %s → '%s' (expected '%s')", c.v, c.unit, b, c.want);
    }
    // the same values split for a table: number, prefix, unit letter (ui.c puts them in fixed columns)
    struct {
        double v;
        const char *unit, *num, *pre, *sym;
    } parts[] = {
        {0.012345, "A", "12.35", "m", "A"},  {1.2345, "A", "1.234", "", "A"},   {987.6e-6, "A", "987.6", "µ", "A"},
        {0.0, "A", "0.000", "", "A"},        {-0.0025, "A", "-2.500", "m", "A"}, {1234.5, "Wh", "1.234", "k", "Wh"},
        {5.01234, "V", "5.012", "", "V"},
    };
    char n[24], p[4], s[8];
    for (auto &c : parts) {
        dm_fmt_si_parts(n, sizeof n, p, sizeof p, s, sizeof s, c.v, c.unit);
        CHECK(std::strcmp(n, c.num) == 0 && std::strcmp(p, c.pre) == 0 && std::strcmp(s, c.sym) == 0,
              "%g %s → '%s' '%s' '%s' (expected '%s' '%s' '%s')", c.v, c.unit, n, p, s, c.num, c.pre, c.sym);
    }
    dm_fmt_hms(b, sizeof b, 3 * 3600 + 25 * 60 + 7);
    CHECK(std::strcmp(b, "03:25:07") == 0, "hms '%s'", b);
}

static void test_ema()
{
    bool init = false;
    double v = dm_ema(0, 5.0, 0.2, &init);
    CHECK(init && v == 5.0, "first sample");
    // ±3 mV noise around 5.010 V: EMA α=0.2 keeps the deviation under 2 mV
    double maxdev = 0;
    for (int k = 0; k < 1000; k++) {
        v = dm_ema(v, 5.010 + ((k % 2) ? 0.003 : -0.003), 0.2, &init);
        if (k > 50) {
            maxdev = std::fmax(maxdev, std::fabs(v - 5.010));
        }
    }
    CHECK(maxdev < 0.002, "EMA noise %.4f", maxdev);
    // a 5 V → 3.3 V step settles (< 1 mV) within 40 samples (8 s at 5 Hz)
    for (int k = 0; k < 40; k++) {
        v = dm_ema(v, 3.3, 0.2, &init);
    }
    CHECK(std::fabs(v - 3.3) < 0.001, "step %.4f", v);
}

static void test_display_filter()
{
    bool init = false;
    double v = dm_display_filter(0, 0.00742, 0.2, 0.1, 1e-6, &init);
    CHECK(v == 0.00742, "first sample");
    // steady 7.42 mA with ±0.05 mA noise → the display holds ±0.02 mA
    double maxdev = 0;
    for (int k = 0; k < 500; k++) {
        v = dm_display_filter(v, 0.00742 + ((k % 2) ? 5e-5 : -5e-5), 0.2, 0.1, 1e-6, &init);
        if (k > 30) {
            maxdev = std::fmax(maxdev, std::fabs(v - 0.00742));
        }
    }
    CHECK(maxdev < 2e-5, "noise %.2g", maxdev);
    // 7 mA → 40 mA step (TX): immediate
    v = dm_display_filter(v, 0.040, 0.2, 0.1, 1e-6, &init);
    CHECK(v == 0.040, "step up immediate: %g", v);
    // step back → immediate
    v = dm_display_filter(v, 0.00742, 0.2, 0.1, 1e-6, &init);
    CHECK(v == 0.00742, "step down immediate: %g", v);
    // µA noise around zero below jump_abs is only averaged
    init = false;
    v = dm_display_filter(0, 0.0, 0.2, 0.1, 1e-6, &init);
    v = dm_display_filter(v, 5e-7, 0.2, 0.1, 1e-6, &init);
    CHECK(v > 0 && v < 5e-7, "below jump_abs it filters: %g", v);
}

static void test_stats_mean()
{
    dm_stats_t s;
    dm_stats_reset(&s);
    CHECK(dm_stats_mean_A(&s) == 0, "empty");
    dm_stats_add(&s, 0.010, 0.05, 1000000);
    CHECK(dm_stats_mean_A(&s) == 0, "one sample");
    // 1 s at 1 mA, then 1 s at 9 mA (5 kS/s): mean 5 mA.
    uint64_t t = 1000000;
    for (int k = 1; k <= 10000; k++) {
        t += 200;
        dm_stats_add(&s, k <= 5000 ? 0.001 : 0.009, 0, t);
    }
    CHECK(std::fabs(dm_stats_mean_A(&s) - 0.005) < 1e-9, "mean %.9f", dm_stats_mean_A(&s));
}

static void test_stats_time_going_back()
{
    dm_stats_t s;
    dm_stats_reset(&s);
    dm_stats_add(&s, 0.1, 0.5, 2000000);
    dm_stats_add(&s, 0.1, 0.5, 3000000);
    double q = s.charge_Ah;
    dm_stats_add(&s, 0.1, 0.5, 1000000); // from the past: must not wrap into a huge interval
    CHECK(s.charge_Ah == q && s.last_us == 3000000, "charge %g (was %g), last %llu", s.charge_Ah, q,
          (unsigned long long)s.last_us);
    dm_stats_add(&s, 0.1, 0.5, 4000000);
    CHECK(std::fabs(s.charge_Ah - 0.1 * 2.0 / 3600) < 1e-15, "integration continues: %g", s.charge_Ah);
}

int main()
{
    test_stats_time_going_back();
    test_stats_mean();
    test_display_filter();
    test_ema();
    test_stats_constant_load();
    test_stats_pulses();
    test_stats_misc();
    test_stats_stopped_window();
    test_hold();
    test_average();
    test_calib_valid();
    test_fmt();
    return check_summary();
}
