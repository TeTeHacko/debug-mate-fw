// Host tests of the current conversion port: components/dm_core vs. the stock firmware.
//
// The main test is exhaustive: for each of the 2^20 VSHUNT register codes, each state
// (MOS1, MOS2) and several sets of EEPROM coefficients the port must return a bit-identical double
// to stock getCompensation(). The stock outputs are represented by FNV-1a hashes in
// golden_current.h (generated from the stock Tool.cpp, which has no license and is therefore not
// part of the public tree); the port's outputs must hash to exactly the same values.
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <initializer_list>

#include "check.h"
#include "current_vectors.h"
#include "dm_current.h"
#include "dm_ina228.h"
#include "golden_current.h"

static bool same_bits(double a, double b) { return std::memcmp(&a, &b, sizeof a) == 0; }
static bool same_bits(float a, float b) { return std::memcmp(&a, &b, sizeof a) == 0; }

// ── Adafruit_INA228.cpp expressions verbatim (reference oracle for dm_ina228) ──
namespace ada {
static float current_lsb(float max_current) { return max_current / (float)(1UL << 19); }
static uint32_t shunt_cal(float shunt_res, float max_current, int adcrange)
{
    float scale = 1;
    if (adcrange) {
        scale = 4;
    }
    float _current_lsb = current_lsb(max_current);
    float shunt_cal = 13107.2 * 1000000.0 * shunt_res * _current_lsb * scale;
    uint32_t written = shunt_cal; // Adafruit_I2CRegister::write(uint32_t)
    return written;
}
static float shunt_mV(uint32_t raw, int adcrange)
{
    float scale = 312.5;
    if (adcrange) {
        scale = 78.125;
    }
    int32_t v = raw;
    if (v & 0x800000)
        v |= 0xFF000000;
    return (float)v / 16.0 * scale / 1000000.0;
}
static float bus_uV(uint32_t raw) { return (float)((uint32_t)raw >> 4) * 195.3125; }
static float current_mA(uint32_t raw, float _current_lsb)
{
    int32_t i = raw;
    if (i & 0x800000)
        i |= 0xFF000000;
    return (float)i / 16.0 * _current_lsb * 1000.0;
}
} // namespace ada

// ─────────────────────────────────────────────────────────────────────────────

static void test_range_from_mos()
{
    CHECK(dm_range_from_mos(0, 0) == DM_RANGE_LOW, "(0,0)");
    CHECK(dm_range_from_mos(1, 0) == DM_RANGE_MID, "(1,0)");
    CHECK(dm_range_from_mos(1, 1) == DM_RANGE_HIGH, "(1,1)");
    CHECK(dm_range_from_mos(0, 1) == DM_RANGE_INVALID, "(0,1)");
    CHECK(dm_range_offset(DM_RANGE_LOW) == 0, "offset");
    CHECK(dm_range_offset(DM_RANGE_MID) == 12, "offset");
    CHECK(dm_range_offset(DM_RANGE_HIGH) == 24, "offset");
    CHECK(dm_range_offset(DM_RANGE_INVALID) == 0, "offset");
}

static void test_ina228_scaling()
{
    for (const RangeDef &r : kRanges) {
        if (r.max_A == 0) {
            continue;
        }
        for (int adc = 0; adc <= 1; adc++) {
            uint32_t want = ada::shunt_cal(r.shunt_ohm, r.max_A, adc);
            uint16_t got = dm_ina228_shunt_cal(r.shunt_ohm, r.max_A, adc);
            CHECK(want == got && want < 0x8000, "SHUNT_CAL %.7f Ω/%.4f A adc=%d: %u vs %u",
                  (double)r.shunt_ohm, (double)r.max_A, adc, (unsigned)want, (unsigned)got);
        }
    }
    // Manual check: 13107.2e6 * R * Imax / 2^19 (truncated down).
    CHECK(dm_ina228_shunt_cal(9.936290f, 0.0070f, false) == 1738, "%u",
          (unsigned)dm_ina228_shunt_cal(9.936290f, 0.0070f, false));
    CHECK(dm_ina228_shunt_cal(1.023875f, 0.1394f, false) == 3568, "%u",
          (unsigned)dm_ina228_shunt_cal(1.023875f, 0.1394f, false));
    CHECK(dm_ina228_shunt_cal(0.1075482f, 1.5f, false) == 4033, "%u",
          (unsigned)dm_ina228_shunt_cal(0.1075482f, 1.5f, false));

    // All 20-bit codes (the register has data in bits 23:4).
    const float lsbs[] = {dm_ina228_current_lsb(0.0070f), dm_ina228_current_lsb(0.1394f),
                          dm_ina228_current_lsb(1.5f)};
    long mismatches = 0;
    for (uint32_t code = 0; code < (1u << 20); code++) {
        uint32_t raw = code << 4;
        for (int adc = 0; adc <= 1; adc++) {
            mismatches += !same_bits(dm_ina228_shunt_mV(raw, adc), ada::shunt_mV(raw, adc));
        }
        mismatches += !same_bits(dm_ina228_bus_uV(raw), ada::bus_uV(raw));
        for (float lsb : lsbs) {
            mismatches += !same_bits(dm_ina228_current_mA(raw, lsb), ada::current_mA(raw, lsb));
        }
    }
    CHECK(mismatches == 0, "%ld differences in register scaling", mismatches);

    // Known points: full range ±163.84 mV, bus 1 LSB = 195.3125 µV.
    CHECK(dm_ina228_shunt_mV(0x7FFFF0, false) > 163.83f, "%f", (double)dm_ina228_shunt_mV(0x7FFFF0, false));
    CHECK(dm_ina228_shunt_mV(0x800000, false) == -163.84f, "%f", (double)dm_ina228_shunt_mV(0x800000, false));
    CHECK(dm_ina228_bus_uV(0x10) == 195.3125f, "%f", (double)dm_ina228_bus_uV(0x10));
}

static dm_calib_t g_calib[CALIB_KINDS];

// Main parity test: all VSHUNT codes × ranges × EEPROM sets, hashed and compared with the stock hashes.
static void test_compensation_exhaustive()
{
    for (int k = 0; k < CALIB_KINDS; k++) {
        for (unsigned ri = 0; ri < 4; ri++) {
            const RangeDef &r = kRanges[ri];
            dm_range_t range = dm_range_from_mos(r.mos1, r.mos2);
            Fnv h;
            long nonzero = 0;
            for (uint32_t code = 0; code < (1u << 20); code++) {
                double got = dm_compensation_A(dm_ina228_shunt_mV(code << 4, false), range, &g_calib[k]);
                h.add(got);
                nonzero += (got != 0);
            }
            CHECK(h.h == kGoldenComp[k][ri], "calib=%s mos=(%d,%d): hash %016llx, stock %016llx", calib_name(k),
                  r.mos1, r.mos2, (unsigned long long)h.h, (unsigned long long)kGoldenComp[k][ri]);
            // Safeguard that the test actually tests something (with a zero EEPROM and INVALID everything may be 0).
            if (!(k == CALIB_ZERO && range == DM_RANGE_INVALID)) {
                CHECK(nonzero > 1000, "calib=%s mos=(%d,%d): only %ld non-zero", calib_name(k), r.mos1, r.mos2,
                      nonzero);
            }
        }
    }
}

// Upper bound of the fifths: stock without a check computes index 5 (for segment 10 → value[57] out of bounds).
// The port clamps to 4. Verify that no real VSHUNT code reaches index 5 → parity is unaffected.
static void test_fifth_index_unreachable()
{
    struct Seg {
        double lo, hi;
    } segs[] = {{0.010019594, 0.021018875}, {0.021018875, 0.02638275},
                {0.02638275, 0.047608391},  {0.076459006, 0.101737855}};
    long hits = 0;
    for (uint32_t code = 0; code < (1u << 20); code++) {
        float mV = dm_ina228_shunt_mV(code << 4, false);
        const dm_range_t ranges[] = {DM_RANGE_LOW, DM_RANGE_MID, DM_RANGE_HIGH, DM_RANGE_INVALID};
        for (dm_range_t rg : ranges) {
            double U = dm_clamp_shunt_voltage((double)(mV / 1000), rg);
            for (const Seg &s : segs) {
                if (U > s.lo && U <= s.hi) {
                    double seg_interval = (s.hi - s.lo) / 5;
                    int idx = (U - s.lo) / seg_interval;
                    hits += (idx >= 5);
                }
            }
        }
    }
    CHECK(hits == 0, "%ld real codes hit fifth no. 5", hits);
}

// Dense sweep directly through the segment lookup (doubles off the ADC grid, the exact segment
// boundaries and neighbouring doubles), hashed like the stock calCompensationByShuntVol().
static void test_segments_sweep()
{
    Fnv h;
    long compared = 0, skipped = 0;
    for_each_sweep_voltage([&](double U) {
        for (int offset : {0, 12, 24}) {
            if (stock_fifth_is_5(U) && offset != 0) {
                skipped++; // intentional deviation (index 5 → 4), see test_fifth_index_unreachable
                continue;
            }
            dm_comp_seg_t got = dm_comp_by_shunt_voltage(U, offset, &g_calib[CALIB_SPARSE]);
            h.add(got.base_mA);
            h.add(got.seg_idx);
            compared++;
        }
    });
    CHECK(compared == kGoldenSweepCount, "%ld comparisons, golden %ld", compared, kGoldenSweepCount);
    CHECK(h.h == kGoldenSweep, "segment sweep hash %016llx, stock %016llx", (unsigned long long)h.h,
          (unsigned long long)kGoldenSweep);
    std::printf("  segment sweep: %ld comparisons, %ld boundary points with index 5 skipped\n", compared, skipped);
}

static void test_fifth_index_clamped()
{
    // At the exact upper bound of segment 10 in the mA range stock reads value[57]; the port must stay within the array.
    dm_calib_t calib;
    for (double &v : calib.value) {
        v = 1.0;
    }
    dm_comp_seg_t r = dm_comp_by_shunt_voltage(0.101737855, 12, &calib);
    CHECK(r.seg_idx >= 52 && r.seg_idx <= 56, "seg_idx=%d", r.seg_idx);
    r = dm_comp_by_shunt_voltage(0.021018875, 24, &calib);
    CHECK(r.seg_idx >= 37 && r.seg_idx <= 41, "seg_idx=%d", r.seg_idx);
}

static void test_known_values()
{
    const dm_calib_t &zero = g_calib[CALIB_ZERO];
    // Zero and negative voltage → no correction. Exception: the µA range at U=0 falls into clamp_10[0]
    // and stock clamps the base 0 to cmax = -4.69616047198e-05 mA (a small negative offset).
    CHECK(dm_compensation_A(0.0f, DM_RANGE_LOW, &zero) == -4.69616047198e-05 / 1000, "U=0 low: %g",
          dm_compensation_A(0.0f, DM_RANGE_LOW, &zero));
    for (dm_range_t rg : {DM_RANGE_MID, DM_RANGE_HIGH, DM_RANGE_INVALID}) {
        CHECK(dm_compensation_A(0.0f, rg, &zero) == 0.0, "U=0 range=%d", rg);
    }
    CHECK(dm_compensation_A(-1.0f, DM_RANGE_LOW, &zero) == 0.0, "U<0 low");
    CHECK(dm_compensation_A(-1.0f, DM_RANGE_HIGH, &zero) == 0.0, "U<0 high");
    // U_shunt clamping per range (stock getShuntVoltage).
    CHECK(dm_clamp_shunt_voltage(0.5, DM_RANGE_LOW) == 0.020702038, "low max");
    CHECK(dm_clamp_shunt_voltage(0.0, DM_RANGE_MID) == 0.004849256, "mid min");
    CHECK(dm_clamp_shunt_voltage(0.5, DM_RANGE_MID) == 0.130323311, "mid max");
    CHECK(dm_clamp_shunt_voltage(0.5, DM_RANGE_HIGH) == 0.5, "high without clamping");
    // The correction is on the order of units to hundreds of µA (sanity: |comp| < 3 mA across the whole range).
    for (uint32_t code = 0; code < (1u << 20); code += 97) {
        float mV = dm_ina228_shunt_mV(code << 4, false);
        for (dm_range_t rg : {DM_RANGE_LOW, DM_RANGE_MID, DM_RANGE_HIGH}) {
            double c = dm_compensation_A(mV, rg, &zero);
            CHECK(std::fabs(c) < 0.003, "comp=%g A mV=%g range=%d", c, (double)mV, rg);
        }
    }
}

static void test_stock_composition()
{
    const float cur_mA[] = {0.0f, -0.0f, 1.5f, -0.2f, 123.456f, -1e-9f, 1500.0f, NAN};
    const double comp[] = {0.0, -0.0, 1e-5, -2e-4, 3.3e-3, -1e-3};
    for (float c : cur_mA) {
        for (double k : comp) {
            double a = 0.0, b = c / 1000 + k;
            double want = ((a) > (b) ? (a) : (b)); // Arduino-ESP32 _max(0.0, …)
            CHECK(same_bits(want, dm_stock_current_A(c, k)) || (std::isnan(want) && std::isnan(dm_stock_current_A(c, k))),
                  "cur=%g comp=%g", (double)c, k);
        }
    }
    const float bus[] = {0.0f, 3300000.0f, 5012345.6f, 195.3125f};
    const float sh[] = {0.0f, 12.5f, -0.3f, 163.0f};
    for (float b : bus) {
        for (float s : sh) {
            double want = (b / 1000 - s) / 1000; // FunctionPowerState.cpp:455 (readBus/readShunt return float)
            CHECK(same_bits(want, dm_stock_load_voltage_V(b, s)), "bus=%g shunt=%g", (double)b, (double)s);
        }
    }
}

static void test_comp_mode()
{
    CHECK(DM_COMP_DEFAULT == DM_COMP_RAW, "raw by default (reference measurements)");
    CHECK(dm_range_stuck_hint(DM_RANGE_MID, 154e-6) && dm_range_stuck_hint(DM_RANGE_MID, 0.0) &&
              dm_range_stuck_hint(DM_RANGE_MID, -2e-6),
          "mA range with µA-level current → hint");
    CHECK(!dm_range_stuck_hint(DM_RANGE_MID, 7.4e-3) && !dm_range_stuck_hint(DM_RANGE_MID, 1e-3),
          "real mA load → no hint");
    CHECK(!dm_range_stuck_hint(DM_RANGE_LOW, 9e-6) && !dm_range_stuck_hint(DM_RANGE_HIGH, 0.0) &&
              !dm_range_stuck_hint(DM_RANGE_INVALID, 0.0),
          "other ranges → no hint");
    // STOCK is exactly the stock formula, RAW drops compensation and the clamp.
    CHECK(dm_current_A(1.5f, 7.6e-7, DM_COMP_STOCK) == dm_stock_current_A(1.5f, 7.6e-7), "stock path");
    CHECK(dm_current_A(1.5f, 7.6e-7, DM_COMP_RAW) == 1.5e-3, "raw ignores compensation: %.12g",
          dm_current_A(1.5f, 7.6e-7, DM_COMP_RAW));
    CHECK(dm_current_A(-0.0003f, 0, DM_COMP_RAW) < 0, "raw keeps a negative offset");
    CHECK(dm_current_A(-0.0003f, 0, DM_COMP_STOCK) == 0, "stock clamps at 0");
}

int main()
{
    reset_calib_rng();
    for (int k = 0; k < CALIB_KINDS; k++) {
        make_calib((CalibKind)k, &g_calib[k]);
    }
    test_comp_mode();
    test_range_from_mos();
    test_ina228_scaling();
    test_compensation_exhaustive();
    test_fifth_index_unreachable();
    test_fifth_index_clamped();
    test_segments_sweep();
    test_known_values();
    test_stock_composition();
    return check_summary();
}
