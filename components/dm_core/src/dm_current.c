/*
 * Port stock `0_Firmware/src/Tool.cpp` (Seeed-Studio/OSHW-XIAO-Debug-Mate @ 51769f4).
 *
 * Constants and order of operations are taken verbatim — host tests (tests/native)
 * compare the output bit-exactly with the stock code over all VSHUNT register codes.
 * Do not change polynomials into "more readable" rewrites: that changes rounding.
 */
#include "dm_current.h"

#include <math.h>

#include <stddef.h>

typedef struct {
    double umin, umax;
    double cmin_mA, cmax_mA;
} clamp_seg_t;

static const clamp_seg_t clamp_10[] = {
    {0.0, 9.86e-05, -8.48112692237e-05, -4.69616047198e-05},
    {9.86e-05, 0.002075875, -8.61787944278e-04, -8.48112692237e-05},
    {0.002075875, 0.00213061, -9.52794616127e-03, -8.61787944278e-04},
    {0.00213061, 0.005489525, -9.52794616127e-03, -5.97878307524e-04},
    {0.005489525, 0.00795575, -5.97878307524e-04, 1.41867587583e-02},
    {0.00795575, 0.010019594, -1.56392297064e-02, 1.41867587583e-02},
    {0.010019594, 0.021018875, -1.56392297064e-02, 4.45660115955e-03},
    {0.021018875, 0.02638275, 4.45660115955e-03, 4.45660115955e-03},
};

static const clamp_seg_t clamp_1L[] = {
    {0.005489525, 0.00795575, -1.92964802838e-03, 2.35871423428e-02},
    {0.00795575, 0.010000000, -3.32966809910e-02, 2.35871423428e-02},
};

static const clamp_seg_t clamp_1H[] = {
    {0.010000000, 0.010019594, 1.99173356672e-02, 1.99174131238e-02},
    {0.010019594, 0.021018875, 1.99174131238e-02, 2.00495119225e-02},
    {0.021018875, 0.02638275, 1.96273396812e-02, 2.00495119225e-02},
    {0.02638275, 0.047608391, 1.92620376901e-02, 1.96273396812e-02},
    {0.047608391, 0.076459006, 1.92620376901e-02, 1.97879914415e-02},
    {0.076459006, 0.101737855, 1.95208084211e-02, 1.97879914415e-02},
    {0.101737855, 0.104738533, 1.95208084211e-02, 1.99486497893e-02},
    {0.104738533, 0.1075482, 1.87823399531e-02, 1.99486497893e-02},
};

static const clamp_seg_t clamp_01[] = {
    {0.010019594, 0.021018875, -3.26653169049e-01, -3.22430462952e-02},
    {0.021018875, 0.02638275, -3.26653169049e-01, 6.14246995043e-01},
    {0.02638275, 0.047608391, 6.14246995043e-01, 1.42839977400e+00},
    {0.047608391, 0.076459006, 2.56200556005e-01, 1.42839977400e+00},
    {0.076459006, 0.101737855, 2.56200556005e-01, 8.51674448332e-01},
    {0.101737855, 0.104738533, -1.01860564654e-01, 8.51674448332e-01},
    {0.104738533, 0.1075482, -1.01860564654e-01, 2.49750767675e+00},
};

#define N_OF(a) (sizeof(a) / sizeof((a)[0]))

dm_range_t dm_range_from_mos(int mos1, int mos2)
{
    if (mos1 == 0 && mos2 == 0) {
        return DM_RANGE_LOW;
    }
    if (mos1 == 1 && mos2 == 0) {
        return DM_RANGE_MID;
    }
    if (mos1 == 1 && mos2 == 1) {
        return DM_RANGE_HIGH;
    }
    return DM_RANGE_INVALID;
}

int dm_range_offset(dm_range_t range)
{
    switch (range) {
    case DM_RANGE_MID:
        return 12;
    case DM_RANGE_HIGH:
        return 24;
    default:
        return 0;
    }
}

/*
 * Index of the fifth of segment [lo, hi] for the EEPROM fine calibration. Stock does not check
 * that (U - lo) / ((hi - lo) / 5) < 5 — at the upper bound it would give 5, which for segment 10
 * (base 52) means reading value[57] out of bounds. Clamped to 4; a host test verifies
 * that no real VSHUNT code lands on that boundary, so parity is unaffected.
 */
static int fifth_idx(double U, double lo, double hi)
{
    double seg_interval = (hi - lo) / 5;
    int idx = (int)((U - lo) / seg_interval);
    return idx > 4 ? 4 : idx;
}

static int fine_or_base(const dm_calib_t *calib, int fine_idx, int base_idx)
{
    return calib->value[fine_idx] == 0 ? base_idx : fine_idx;
}

dm_comp_seg_t dm_comp_by_shunt_voltage(double U, int offset, const dm_calib_t *calib)
{
    double I = 0.0;
    int seg_idx = -1;

    if (U > 0 && U <= 1e-06) {
        I = 0.0;
        seg_idx = -1;
    } else if (U > 1e-06 && U <= 9.86e-05) {
        I = -4.96717885515552e-05 + U * (-1.15024973780837) + U * U * (7.50380233713587e+03);
        seg_idx = 0;
    } else if (U > 9.86e-05 && U <= 0.002075875) {
        I = -1.17572123826341e-04 + U * (-3.76425950965523e-01) + U * U * (-2.64636863429469e+01);
        seg_idx = 1;
    } else if (U > 0.002075875 && U <= 0.00213061) {
        I = 4.00173135933271e-01 + U * (-1.93091389761448e+02) + U * U * (-8.12502147858271e-01);
        seg_idx = 2;
    } else if (U > 0.00213061 && U <= 0.005489525) {
        I = 2.80464450771294e+01 + U * (-1.06774687954604e+04) + U * U * (1.01433693037010e+06);
        seg_idx = 3;
    } else if (U > 0.005489525 && U <= 0.00795575) {
        I = 4.15192674006609e-01 + U * (-1.37494120471743e+02) + U * U * (1.11074715236611e+04);
        seg_idx = 4;
    } else if (U > 0.00795575 && U <= 0.010019594) {
        I = 4.73398883967983e+01 + U * (-9.45635027923620e+03) + U * U * (4.71917518500573e+05);
        seg_idx = 5;
    } else if (U > 0.010019594 && U <= 0.021018875) {
        I = -4.94687661493529e+00 + U * (7.42737702877842e+02) + U * U * (-2.48740191915014e+04);
        seg_idx = 6;
        if (offset == 24) {
            seg_idx = fine_or_base(calib, 37 + fifth_idx(U, 0.010019594, 0.021018875), 6);
        }
    } else if (U > 0.021018875 && U <= 0.02638275) {
        I = -7.42724335142089e+02 + U * (6.33783048995403e+04) + U * U * (-1.33432949251484e+06);
        seg_idx = 7;
        if (offset == 24) {
            seg_idx = fine_or_base(calib, 42 + fifth_idx(U, 0.021018875, 0.02638275), 7);
        }
    } else if (U > 0.02638275 && U <= 0.047608391) {
        I = 5.94080582648901e+01 + U * (-2.80934246583276e+03) + U * U * (3.34248352232072e+04);
        seg_idx = 8;
        if (offset == 24) {
            seg_idx = fine_or_base(calib, 47 + fifth_idx(U, 0.02638275, 0.047608391), 8);
        }
    } else if (U > 0.047608391 && U <= 0.076459006) {
        I = -2.69169784448099e+01 + U * (8.67709858761791e+02) + U * U * (-6.70079569468977e+03);
        seg_idx = 9;
    } else if (U > 0.076459006 && U <= 0.101737855) {
        I = 9.49616304079839e+01 + U * (-2.16873837281881e+03) + U * U * (1.22241630543939e+04);
        seg_idx = 10;
        if (offset == 12) {
            seg_idx = fine_or_base(calib, 52 + fifth_idx(U, 0.076459006, 0.101737855), 10);
        }
    } else if (U > 0.101737855 && U <= 0.104738533) {
        I = 2.25813965130917e+03 + U * (-4.64186589084307e+04) + U * U * (2.37333030351984e+05);
        seg_idx = 11;
    } else if (U > 0.104738533 && U <= 0.1075482) {
        /* Same polynomial as segment 11 — in stock too. */
        I = 2.25813965130917e+03 + U * (-4.64186589084307e+04) + U * U * (2.37333030351984e+05);
        seg_idx = 12;
    }

    return (dm_comp_seg_t){I, seg_idx};
}

double dm_clamp_shunt_voltage(double shunt_V, dm_range_t range)
{
    if (range == DM_RANGE_LOW) {
        shunt_V = (shunt_V > 0.020702038) ? 0.020702038 : shunt_V;
    } else if (range == DM_RANGE_MID) {
        shunt_V = (shunt_V < 0.004849256) ? 0.004849256 : shunt_V;
        shunt_V = (shunt_V > 0.130323311) ? 0.130323311 : shunt_V;
    }
    return shunt_V;
}

static void find_clamp(const clamp_seg_t *tab, size_t n, double U, double *cmin, double *cmax)
{
    for (size_t i = 0; i < n; i++) {
        if (U >= tab[i].umin && U < tab[i].umax) {
            *cmin = tab[i].cmin_mA;
            *cmax = tab[i].cmax_mA;
            return;
        }
    }
}

double dm_compensation_A(float shunt_mV, dm_range_t range, const dm_calib_t *calib)
{
    const double p0 = 0.945438167, p1 = -45.633764711;
    const double dl = -0.001059181, gl = 1.011767876, dh = 0.019902946, gh = -0.000451617;
    const double g01 = 1.006524039;
    double cmin_mA = 0, cmax_mA = 0;
    const int offset = dm_range_offset(range);

    double shunt_V = shunt_mV / 1000; /* float / int → float, like stock */
    shunt_V = dm_clamp_shunt_voltage(shunt_V, range);
    dm_comp_seg_t r = dm_comp_by_shunt_voltage(shunt_V, offset, calib);
    double comp = r.base_mA;

    switch (range) {
    case DM_RANGE_LOW:
        comp = (p0 + p1 * shunt_V) * comp;
        find_clamp(clamp_10, N_OF(clamp_10), shunt_V, &cmin_mA, &cmax_mA);
        break;
    case DM_RANGE_MID:
        comp = (shunt_V < 0.01) ? dl + gl * comp : dh + gh * comp;
        /* Stock walks both tables, 1H overwrites 1L (the ranges do not overlap). */
        find_clamp(clamp_1L, N_OF(clamp_1L), shunt_V, &cmin_mA, &cmax_mA);
        find_clamp(clamp_1H, N_OF(clamp_1H), shunt_V, &cmin_mA, &cmax_mA);
        break;
    case DM_RANGE_HIGH:
        comp = g01 * comp;
        find_clamp(clamp_01, N_OF(clamp_01), shunt_V, &cmin_mA, &cmax_mA);
        break;
    default:
        /* (0,1): stock leaves cmin = cmax = 0 → the base is clamped to 0. */
        break;
    }

    comp = (comp < cmin_mA) ? cmin_mA : comp;
    comp = (comp > cmax_mA) ? cmax_mA : comp;

    if (r.seg_idx >= 0) {
        comp += (r.seg_idx > 36) ? calib->value[r.seg_idx] : calib->value[offset + r.seg_idx];
    }

    return comp / 1000;
}

double dm_stock_current_A(float current_mA, double comp_A)
{
    double cur = current_mA / 1000 + comp_A; /* float / int stays float, as in stock */
    return (0.0 > cur) ? 0.0 : cur; /* Arduino _max(0.0, cur) also for -0.0 and NaN */
}

double dm_current_A(float current_mA, double comp_A, dm_comp_mode_t mode)
{
    return mode == DM_COMP_RAW ? (double)current_mA / 1000.0 : dm_stock_current_A(current_mA, comp_A);
}

bool dm_range_stuck_hint(dm_range_t range, double current_A)
{
    return range == DM_RANGE_MID && fabs(current_A) < DM_RANGE_HINT_BELOW_A;
}

double dm_stock_load_voltage_V(float bus_uV, float shunt_mV)
{
    return (bus_uV / 1000 - shunt_mV) / 1000;
}
