// Shared test vectors of the current conversion (dm_current): the EEPROM coefficient sets, the
// ranges and the order in which outputs are hashed. Used by test_current.cpp (port → hashes vs.
// golden_current.h) and by the generator that produced golden_current.h from the stock firmware.
#pragma once

#include <cmath>
#include <cstdint>
#include <cstring>
#include <initializer_list>

#include "dm_current.h"

// Stock ranges (DisplayContext::updateShuntOfINA()): MOS1, MOS2, shunt, max current.
struct RangeDef {
    int mos1, mos2;
    float shunt_ohm, max_A;
};
static const RangeDef kRanges[] = {
    {0, 0, 9.936290f, 0.0070f},
    {1, 0, 1.023875f, 0.1394f},
    {1, 1, 0.1075482f, 1.5f},
    {0, 1, 0, 0}, // undefined state: stock computes it anyway, the port must match
};

// Deterministic generator (LCG) for the EEPROM sets.
static uint64_t g_rng;
static double rnd_unit()
{
    g_rng = g_rng * 6364136223846793005ull + 1442695040888963407ull;
    return (double)(g_rng >> 11) / (double)(1ull << 53);
}

// A real factory calibration (EEPROM 0x50 dump of one unit; literals are bit-exact).
// Indices 37/38 are 0 → also covers the fallback of fifths to the base segment.
static const double kRealCalib[DM_CALIB_N_VALUES] = {
    0.00084,  0.000525, 0.005309, -9.6e-05, -0.000879, -0.016182, -0.008366, 0.058946, 0.0,       0.0,
    0.0,      0.0,      0.0,      0.0,      0.0,       0.0,       0.041867,  0.018965, 0.023457,  0.023417,
    0.028058, 0.034192, 0.017658, 0.001992, -0.000297, 0.0,       0.0,       0.0,      0.0,       0.0,
    5.209837, 7.847957, 10.75487, 18.314372, 26.435687, 29.44265, 26.781269, 0.0,     0.0,       5.204999,
    0.336286, 7.308696, 7.202315, 7.468292, 7.771391,  8.112813,  8.496217,  8.509128, 9.735208,  10.769678,
    12.689509, 14.081403, 0.02534, 0.021411, 0.020671, 0.012223, 0.00413,
};

enum CalibKind { CALIB_ZERO, CALIB_RANDOM, CALIB_SPARSE, CALIB_REAL, CALIB_KINDS };

// The sets are generated in a fixed order from a fixed seed: call reset_calib_rng() first.
static void reset_calib_rng() { g_rng = 0x9E3779B97F4A7C15ull; }

static void make_calib(CalibKind kind, dm_calib_t *c)
{
    if (kind == CALIB_REAL) {
        std::memcpy(c->value, kRealCalib, sizeof kRealCalib);
        return;
    }
    for (int i = 0; i < DM_CALIB_N_VALUES; i++) {
        double v = 0;
        if (kind != CALIB_ZERO) {
            v = (rnd_unit() - 0.5) * 0.1; // ±0.05 mA: same order of magnitude as the factory correction
        }
        if (kind == CALIB_SPARSE && i >= 37 && (i % 2) == 0) {
            v = 0; // forces the fallback to the base segment
        }
        c->value[i] = v;
    }
}

static const char *calib_name(int k)
{
    return k == CALIB_ZERO ? "zero" : k == CALIB_RANDOM ? "random" : k == CALIB_SPARSE ? "sparse" : "real";
}

// FNV-1a 64 over the exact bit patterns.
struct Fnv {
    uint64_t h = 0xcbf29ce484222325ull;
    uint64_t n = 0;
    void bytes(const void *p, size_t len)
    {
        const uint8_t *b = (const uint8_t *)p;
        for (size_t i = 0; i < len; i++) {
            h = (h ^ b[i]) * 0x100000001b3ull;
        }
    }
    void add(double v)
    {
        bytes(&v, sizeof v);
        n++;
    }
    void add(int v)
    {
        int32_t x = v;
        bytes(&x, sizeof x);
    }
};

// Segment sweep: the exact segment boundaries ±4 neighbouring doubles, then a dense grid.
static const double kSegBounds[] = {0,           1e-06,       9.86e-05,    0.002075875, 0.00213061,
                                    0.005489525, 0.00795575,  0.010019594, 0.021018875, 0.02638275,
                                    0.047608391, 0.076459006, 0.101737855, 0.104738533, 0.1075482};

template <typename F> static void for_each_sweep_voltage(F f)
{
    for (double b : kSegBounds) {
        double x = b;
        for (int i = 0; i < 4; i++) {
            x = std::nextafter(x, -1.0);
        }
        for (int i = 0; i < 9; i++) {
            f(x);
            x = std::nextafter(x, 1.0);
        }
    }
    for (double U = -0.01; U < 0.2; U += 1.3e-7) {
        f(U);
    }
}

// Stock without a check computes fifth index 5 at the upper end of these segments (value[57] out of
// bounds in the mA range); the port clamps to 4. Those points are excluded from the comparison
// (test_fifth_index_unreachable shows no real ADC code reaches them).
static bool stock_fifth_is_5(double U)
{
    static const double lo[] = {0.010019594, 0.021018875, 0.02638275, 0.076459006};
    static const double hi[] = {0.021018875, 0.02638275, 0.047608391, 0.101737855};
    for (int k = 0; k < 4; k++) {
        if (U > lo[k] && U <= hi[k]) {
            int idx = (U - lo[k]) / ((hi[k] - lo[k]) / 5);
            return idx >= 5;
        }
    }
    return false;
}
