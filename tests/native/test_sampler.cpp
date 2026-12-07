// Host tests: CURRENT from VSHUNT, display window, range-switch blanking.
#include <cmath>
#include <cstdint>

#include "check.h"
#include "dm_ina228.h"
#include "dm_sampler.h"

static uint32_t raw24(int32_t v20) { return ((uint32_t)v20 << 4) & 0xFFFFFFu; }
static int32_t s20(uint32_t r)
{
    int32_t v = (int32_t)(r & 0xFFFFFF);
    if (v & 0x800000) v |= (int32_t)0xFF000000;
    return v / 16;
}

static void test_current_from_vshunt()
{
    // HW pair (mA range, SHUNT_CAL 3568): VSHUNT 33276 → device 38199/38200 (±1 LSB).
    CHECK(s20(dm_ina228_current_raw_from_vshunt(raw24(33276), 3568)) == 38200, "HW pair");
    CHECK(s20(dm_ina228_current_raw_from_vshunt(raw24(24217), 3568)) == 27800, "24217*4096/3568 = 27800.68 → 27800");
    CHECK(s20(dm_ina228_current_raw_from_vshunt(raw24(-1000), 3568)) == -1147, "negative truncates to zero: %d",
          s20(dm_ina228_current_raw_from_vshunt(raw24(-1000), 3568)));
    CHECK(dm_ina228_current_raw_from_vshunt(raw24(0), 3568) == 0, "zero");
    CHECK(dm_ina228_current_raw_from_vshunt(raw24(5000), 0) == 0, "cal 0 guarded");
    CHECK(s20(dm_ina228_current_raw_from_vshunt(raw24(0x7FFFF), 1000)) == 0x7FFFF, "saturates high");
    // Through the Adafruit scaling the result must match current_lsb * value.
    float lsb = dm_ina228_current_lsb(0.1394f);
    float mA = dm_ina228_current_mA(dm_ina228_current_raw_from_vshunt(raw24(33276), 3568), lsb);
    CHECK(std::fabs(mA - 38200 * lsb * 1000) < 1e-3, "mA %f", (double)mA);
}

static void test_window()
{
    dm_window_t w;
    dm_window_reset(&w);
    CHECK(dm_window_mean_A(&w) == 0 && dm_window_mean_V(&w) == 0, "empty");
    for (int i = 0; i < 1000; i++) {
        dm_window_add_current(&w, (i % 100 == 0) ? 0.050 : 0.007); // 1 % pulses at 50 mA
    }
    dm_window_add_voltage(&w, 5.0);
    dm_window_add_voltage(&w, 5.01);
    CHECK(std::fabs(dm_window_mean_A(&w) - (0.99 * 0.007 + 0.01 * 0.050)) < 1e-12, "mean %g", dm_window_mean_A(&w));
    CHECK(w.min_A == 0.007 && w.max_A == 0.050, "min/max keep the pulse");
    CHECK(std::fabs(dm_window_mean_V(&w) - 5.005) < 1e-12, "mean V");
}

static void test_blank()
{
    dm_blank_t b;
    dm_blank_init(&b, 2);
    bool bl;
    CHECK(dm_blank_filter(&b, 0, 0.001, &bl) == 0.001 && !bl, "first sample valid");
    CHECK(dm_blank_filter(&b, 0, 0.002, &bl) == 0.002 && !bl, "same range");
    // switch µA → mA: two samples held at the last valid value, flagged
    CHECK(dm_blank_filter(&b, 1, 0.300, &bl) == 0.002 && bl, "blank 1");
    CHECK(dm_blank_filter(&b, 1, 0.020, &bl) == 0.002 && bl, "blank 2");
    CHECK(dm_blank_filter(&b, 1, 0.021, &bl) == 0.021 && !bl, "valid again");
    CHECK(b.switches == 1, "switch counted");
    // bouncing back during blanking restarts it
    dm_blank_filter(&b, 0, 0.5, &bl);
    dm_blank_filter(&b, 1, 0.5, &bl);
    CHECK(bl && b.left == 1 && b.switches == 3, "re-trigger: this sample + 1 more blanked, left=%u", b.left);
    dm_blank_init(&b, 0);
    dm_blank_filter(&b, 0, 1.0, &bl);
    CHECK(dm_blank_filter(&b, 1, 2.0, &bl) == 2.0 && !bl, "blank_n 0 = off");
}

int main()
{
    test_current_from_vshunt();
    test_window();
    test_blank();
    return check_summary();
}
