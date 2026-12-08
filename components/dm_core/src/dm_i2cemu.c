#include "dm_i2cemu.h"

#include <math.h>
#include <stdio.h>
#include <string.h>

#include "dm_i2cdev.h"

const char *const dm_emu_name[DM_EMU_KINDS] = {"DS3231", "AHT20",  "SHT4x",    "BMP280", "BME280",
                                               "BMP388", "INA226", "MAX17048", "PCF8574"};
const uint8_t dm_emu_addr[DM_EMU_KINDS] = {0x68, 0x38, 0x44, 0x77, 0x77, 0x77, 0x40, 0x36, 0x20};

const char *const dm_emu_value_name[DM_EMU_KINDS][DM_EMU_VALUES] = {
    {"T °C", "", "", ""},
    {"T °C", "RH %", "", ""},
    {"T °C", "RH %", "", ""},
    {"T °C", "p hPa", "", ""},
    {"T °C", "p hPa", "RH %", ""},
    {"T °C", "p hPa", "", ""},
    {"bus V", "I A", "shunt Ω", ""},
    {"cell V", "SoC %", "rate %/h", ""},
    {"inputs", "", "", ""},
};
const float dm_emu_value_default[DM_EMU_KINDS][DM_EMU_VALUES] = {
    {25.0f}, {22.0f, 45.0f}, {22.0f, 45.0f}, {22.0f, 1013.25f}, {22.0f, 1013.25f, 45.0f}, {22.0f, 1013.25f},
    {5.0f, 0.1f, 0.1f}, {3.9f, 80.0f, -1.0f}, {255.0f},
};

bool dm_emu_addr_ok(dm_emu_kind_t kind, uint8_t a)
{
    switch (kind) {
    case DM_EMU_SHT4X:
        return a >= 0x44 && a <= 0x46;
    case DM_EMU_BMP280:
    case DM_EMU_BME280:
    case DM_EMU_BMP388:
        return a == 0x76 || a == 0x77;
    case DM_EMU_INA226:
        return a >= 0x40 && a <= 0x4F;
    case DM_EMU_PCF8574:
        return (a >= 0x20 && a <= 0x27) || (a >= 0x38 && a <= 0x3F);
    default:
        return kind < DM_EMU_KINDS && a == dm_emu_addr[kind];
    }
}

/* ── calendar (Howard Hinnant's days_from_civil / civil_from_days) ─────────────── */

static int64_t days_from_civil(int y, int m, int d)
{
    y -= m <= 2;
    int64_t era = (y >= 0 ? y : y - 399) / 400;
    int64_t yoe = y - era * 400;
    int64_t doy = (153 * (m + (m > 2 ? -3 : 9)) + 2) / 5 + d - 1;
    int64_t doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    return era * 146097 + doe - 719468;
}

void dm_civil_from_unix(uint32_t t, dm_civil_t *c)
{
    int64_t z = t / 86400, s = t % 86400;
    c->wday = (int)((z + 4) % 7); /* 1970-01-01 was a Thursday */
    z += 719468;
    int64_t era = z / 146097;
    int64_t doe = z - era * 146097;
    int64_t yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    int64_t doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    int64_t mp = (5 * doy + 2) / 153;
    c->day = (int)(doy - (153 * mp + 2) / 5 + 1);
    c->month = (int)(mp < 10 ? mp + 3 : mp - 9);
    c->year = (int)(yoe + era * 400 + (c->month <= 2));
    c->hour = (int)(s / 3600);
    c->min = (int)(s / 60 % 60);
    c->sec = (int)(s % 60);
}

uint32_t dm_unix_from_civil(const dm_civil_t *c)
{
    int64_t d = days_from_civil(c->year, c->month, c->day);
    return (uint32_t)(d * 86400 + c->hour * 3600 + c->min * 60 + c->sec);
}

static uint8_t bcd(int v)
{
    return (uint8_t)((v / 10) << 4 | (v % 10));
}

static int unbcd(uint8_t v)
{
    return (v >> 4) * 10 + (v & 15);
}

static double clampd(double v, double lo, double hi)
{
    return v < lo ? lo : v > hi ? hi : v;
}

static long lround_clamp(double v, long lo, long hi)
{
    return (long)floor(clampd(v, (double)lo, (double)hi) + 0.5);
}

/* ── Bosch calibration (fixed, plausible values; drivers read them like a real chip's) ───────── */

/* BMP280 datasheet §3.11.2 example. */
static const int32_t BMP280_CAL[12] = {27504, 26435, -1000, 36477, -10685, 3024, 2855, 140, -7, 15500, -14600, 6000};
/* BME280 humidity: H1, H2, H3, H4, H5, H6. */
static const int32_t BME280_HUM[6] = {75, 362, 0, 313, 50, 30};
/* BMP388 NVM: T1 T2 T3 P1 P2 P3 P4 P5 P6 P7 P8 P9 P10 P11 and their sizes (bytes, negative = signed). */
static const int32_t BMP388_CAL[14] = {27575, 19194, -7, -342, -2797, 35, 0, 25349, 30285, -10, -2, 15218, 22, -60};
static const int8_t BMP388_SIZE[14] = {2, 2, -1, -2, -2, -1, -1, 2, 2, -1, -1, -2, -1, -1};

static void put_le16(uint8_t *p, int32_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
}

/* The raw value in [0, top] whose f() is closest to want (f monotonic, either direction). */
static int32_t search(double (*f)(const dm_i2cemu_t *, int32_t), const dm_i2cemu_t *e, int32_t top, double want)
{
    int32_t lo = 0, hi = top;
    bool up = f(e, hi) > f(e, lo);
    while (hi - lo > 1) {
        int32_t m = lo + (hi - lo) / 2;
        if ((f(e, m) < want) == up) {
            lo = m;
        } else {
            hi = m;
        }
    }
    return fabs(f(e, lo) - want) <= fabs(f(e, hi) - want) ? lo : hi;
}

static int32_t s_adc_t; /* the temperature raw value while searching the pressure / humidity one */

/* 0x80000 is the BMP280's "measurement skipped" value: compensation refuses it and a driver shows
 * no reading. The search stands its neighbour in for it, and never emits it. */
static int32_t bmp280_raw(int32_t v)
{
    return v == 0x80000 ? 0x80001 : v;
}

static double bmp280_t(const dm_i2cemu_t *e, int32_t adc_t)
{
    dm_bmp280_calib_t c;
    dm_bmp280_calib(&e->reg[0x88], &c);
    double t = 0, p = 0;
    dm_bmp280_compensate(&c, bmp280_raw(adc_t), 0x40000, &t, &p);
    return t;
}

static double bmp280_p(const dm_i2cemu_t *e, int32_t adc_p)
{
    dm_bmp280_calib_t c;
    dm_bmp280_calib(&e->reg[0x88], &c);
    double t = 0, p = 0;
    dm_bmp280_compensate(&c, bmp280_raw(s_adc_t), bmp280_raw(adc_p), &t, &p);
    return p;
}

/* BME280 datasheet §8.1, double precision. */
static double bme280_h(const dm_i2cemu_t *e, int32_t adc_h)
{
    const uint8_t *r = e->reg;
    double h1 = r[0xA1], h2 = (int16_t)(r[0xE2] << 8 | r[0xE1]), h3 = r[0xE3];
    double h4 = (int16_t)((int8_t)r[0xE4] * 16 | (r[0xE5] & 0x0F));
    double h5 = (int16_t)((int8_t)r[0xE6] * 16 | r[0xE5] >> 4);
    double h6 = (int8_t)r[0xE7];
    double t_fine = bmp280_t(e, s_adc_t) * 5120.0;
    double v = t_fine - 76800.0;
    v = (adc_h - (h4 * 64.0 + h5 / 16384.0 * v)) * (h2 / 65536.0 * (1.0 + h6 / 67108864.0 * v * (1.0 + h3 / 67108864.0 * v)));
    v = v * (1.0 - h1 * v / 524288.0);
    return clampd(v, 0, 100);
}

static void bmp388_data(int32_t up, int32_t ut, uint8_t d[6])
{
    d[0] = (uint8_t)up;
    d[1] = (uint8_t)(up >> 8);
    d[2] = (uint8_t)(up >> 16);
    d[3] = (uint8_t)ut;
    d[4] = (uint8_t)(ut >> 8);
    d[5] = (uint8_t)(ut >> 16);
}

static double bmp388_t(const dm_i2cemu_t *e, int32_t ut)
{
    dm_bmp3_calib_t c;
    dm_bmp3_calib(&e->reg[0x31], &c);
    uint8_t d[6];
    bmp388_data(0, ut, d);
    double t, p;
    dm_bmp3_compensate(&c, d, &t, &p);
    return t;
}

static double bmp388_p(const dm_i2cemu_t *e, int32_t up)
{
    dm_bmp3_calib_t c;
    dm_bmp3_calib(&e->reg[0x31], &c);
    uint8_t d[6];
    bmp388_data(up, s_adc_t, d);
    double t, p;
    dm_bmp3_compensate(&c, d, &t, &p);
    return p;
}

/* ── registers from the values ─────────────────────────────────────────────── */

static void ina226_derived(dm_i2cemu_t *e)
{
    int32_t shunt = (int16_t)e->w[1];
    int32_t cur = (int32_t)((int64_t)shunt * e->w[5] / 2048);
    cur = cur > 32767 ? 32767 : cur < -32768 ? -32768 : cur;
    e->w[4] = (uint16_t)(int16_t)cur;
    int64_t pw = (int64_t)(cur < 0 ? -cur : cur) * e->w[2] / 20000;
    e->w[3] = (uint16_t)(pw > 0xFFFF ? 0xFFFF : pw);
}

static void recompute(dm_i2cemu_t *e)
{
    const double *v = e->v;
    switch (e->kind) {
    case DM_EMU_DS3231: {
        long q = lround_clamp(v[0] * 4.0, -128 * 4, 127 * 4 + 3); /* 0.25 °C */
        e->reg[0x11] = (uint8_t)(int8_t)(q >> 2);
        e->reg[0x12] = (uint8_t)((q & 3) << 6);
        break;
    }
    case DM_EMU_AHT20: {
        long h = lround_clamp(v[1] / 100.0 * 1048576.0, 0, 0xFFFFF);
        long t = lround_clamp((v[0] + 50.0) / 200.0 * 1048576.0, 0, 0xFFFFF);
        e->meas[0] = (uint8_t)(h >> 12);
        e->meas[1] = (uint8_t)(h >> 4);
        e->meas[2] = (uint8_t)((h & 15) << 4 | t >> 16);
        e->meas[3] = (uint8_t)(t >> 8);
        e->meas[4] = (uint8_t)t;
        break;
    }
    case DM_EMU_SHT4X: {
        long t = lround_clamp((v[0] + 45.0) / 175.0 * 65535.0, 0, 65535);
        long h = lround_clamp((v[1] + 6.0) / 125.0 * 65535.0, 0, 65535);
        e->meas[0] = (uint8_t)(t >> 8);
        e->meas[1] = (uint8_t)t;
        e->meas[2] = (uint8_t)(h >> 8);
        e->meas[3] = (uint8_t)h;
        break;
    }
    case DM_EMU_BMP280:
    case DM_EMU_BME280: {
        s_adc_t = bmp280_raw(search(bmp280_t, e, 0xFFFFF, v[0]));
        int32_t adc_p = bmp280_raw(search(bmp280_p, e, 0xFFFFF, v[1] * 100.0));
        e->reg[0xF7] = (uint8_t)(adc_p >> 12);
        e->reg[0xF8] = (uint8_t)(adc_p >> 4);
        e->reg[0xF9] = (uint8_t)((adc_p & 15) << 4);
        e->reg[0xFA] = (uint8_t)(s_adc_t >> 12);
        e->reg[0xFB] = (uint8_t)(s_adc_t >> 4);
        e->reg[0xFC] = (uint8_t)((s_adc_t & 15) << 4);
        if (e->kind == DM_EMU_BME280) {
            int32_t adc_h = search(bme280_h, e, 0xFFFF, v[2]);
            e->reg[0xFD] = (uint8_t)(adc_h >> 8);
            e->reg[0xFE] = (uint8_t)adc_h;
        }
        break;
    }
    case DM_EMU_BMP388: {
        s_adc_t = search(bmp388_t, e, 0xFFFFFF, v[0]);
        int32_t up = search(bmp388_p, e, 0xFFFFFF, v[1] * 100.0);
        bmp388_data(up, s_adc_t, &e->reg[0x04]);
        break;
    }
    case DM_EMU_INA226: {
        e->w[1] = (uint16_t)(int16_t)lround_clamp(v[1] * v[2] / 2.5e-6, -32768, 32767);
        e->w[2] = (uint16_t)lround_clamp(v[0] / 1.25e-3, 0, 0x7FFF);
        ina226_derived(e);
        break;
    }
    case DM_EMU_MAX17048:
        e->w[0x02] = (uint16_t)lround_clamp(v[0] / 78.125e-6, 0, 0xFFFF);
        e->w[0x04] = (uint16_t)lround_clamp(v[1] * 256.0, 0, 0xFFFF);
        e->w[0x16] = (uint16_t)(int16_t)lround_clamp(v[2] / 0.208, -32768, 32767);
        break;
    default:
        break;
    }
}

static void reset_regs(dm_i2cemu_t *e)
{
    memset(e->reg, 0, sizeof e->reg);
    memset(e->w, 0, sizeof e->w);
    e->ptr = 0;
    e->fresh = false;
    switch (e->kind) {
    case DM_EMU_DS3231:
        e->reg[0x0E] = 0x1C; /* control after power-up: INTCN, RS2, RS1 */
        e->reg[0x0F] = 0x88; /* status: OSF (time not valid yet), EN32kHz */
        break;
    case DM_EMU_BMP280:
    case DM_EMU_BME280:
        e->reg[0xD0] = e->kind == DM_EMU_BME280 ? 0x60 : 0x58;
        for (int i = 0; i < 12; i++) {
            put_le16(&e->reg[0x88 + 2 * i], BMP280_CAL[i]);
        }
        if (e->kind == DM_EMU_BME280) {
            const int32_t *h = BME280_HUM;
            e->reg[0xA1] = (uint8_t)h[0];
            put_le16(&e->reg[0xE1], h[1]);
            e->reg[0xE3] = (uint8_t)h[2];
            e->reg[0xE4] = (uint8_t)(h[3] >> 4);
            e->reg[0xE5] = (uint8_t)((h[4] & 15) << 4 | (h[3] & 15));
            e->reg[0xE6] = (uint8_t)(h[4] >> 4);
            e->reg[0xE7] = (uint8_t)h[5];
        }
        break;
    case DM_EMU_BMP388: {
        e->reg[0x00] = 0x50;
        e->reg[0x03] = 0x70; /* cmd_rdy, drdy_press, drdy_temp */
        e->reg[0x10] = 0x01; /* EVENT: por_detected */
        e->reg[0x1C] = 0x02; /* OSR, ODR, CONFIG: reset values */
        e->reg[0x1D] = 0x00;
        int at = 0x31;
        for (int i = 0; i < 14; i++) {
            int n = BMP388_SIZE[i] < 0 ? -BMP388_SIZE[i] : BMP388_SIZE[i];
            e->reg[at] = (uint8_t)BMP388_CAL[i];
            if (n == 2) {
                e->reg[at + 1] = (uint8_t)(BMP388_CAL[i] >> 8);
            }
            at += n;
        }
        break;
    }
    case DM_EMU_INA226:
        e->w[0x00] = 0x4127;
        e->w[0x06] = 0x0008; /* CVRF: a conversion is ready */
        e->w[0xFE] = 0x5449; /* "TI" */
        e->w[0xFF] = 0x2260;
        break;
    case DM_EMU_MAX17048:
        e->w[0x06] = 0x0000;
        e->w[0x08] = 0x0012;
        e->w[0x0A] = 0x8030;
        e->w[0x0C] = 0x971C;
        e->w[0x14] = 0x00FF;
        e->w[0x18] = 0x9600;
        break;
    case DM_EMU_PCF8574:
        e->cmd = 0xFF; /* the latch after power-up: all released (high) */
        break;
    default:
        break;
    }
    recompute(e);
}

void dm_i2cemu_init(dm_i2cemu_t *e, dm_emu_kind_t kind, uint8_t addr)
{
    memset(e, 0, sizeof *e);
    e->kind = (unsigned)kind < DM_EMU_KINDS ? kind : DM_EMU_DS3231; /* (unsigned): a negative value too */
    e->addr = dm_emu_addr_ok(e->kind, addr) ? addr : dm_emu_addr[e->kind];
    for (int i = 0; i < DM_EMU_VALUES; i++) {
        e->v[i] = dm_emu_value_default[e->kind][i];
    }
    e->offset_s = 946684800; /* DS3231: 2000-01-01 00:00:00 at now_s = 0 */
    reset_regs(e);
}

void dm_i2cemu_set(dm_i2cemu_t *e, int i, double value)
{
    if (i < 0 || i >= DM_EMU_VALUES || !dm_emu_value_name[e->kind][i][0] || isnan(value)) {
        return;
    }
    static const double lim[DM_EMU_KINDS][DM_EMU_VALUES][2] = {
        {{-40, 85}},
        {{-40, 85}, {0, 100}},
        {{-40, 125}, {0, 100}},
        {{-40, 85}, {300, 1100}},
        {{-40, 85}, {300, 1100}, {0, 100}},
        {{-40, 85}, {300, 1250}},
        {{0, 40.95}, {-8, 8}, {0.001, 100}},
        {{0, 5.12}, {0, 255.99}, {-6815, 6815}},
        {{0, 255}},
    };
    e->v[i] = clampd(value, lim[e->kind][i][0], lim[e->kind][i][1]);
    if (e->kind == DM_EMU_PCF8574) {
        e->v[i] = floor(e->v[i]);
    }
    recompute(e);
}

void dm_i2cemu_set_time(dm_i2cemu_t *e, uint32_t unix_s, uint64_t now_s)
{
    e->offset_s = (int64_t)unix_s - (int64_t)now_s;
    e->time_set = true;
    e->reg[0x0F] &= (uint8_t)~0x80;
}

uint32_t dm_i2cemu_time(const dm_i2cemu_t *e, uint64_t now_s)
{
    return (uint32_t)((int64_t)now_s + e->offset_s);
}

static void ds3231_time_regs(const dm_i2cemu_t *e, uint64_t now_s, uint8_t r[7])
{
    dm_civil_t c;
    dm_civil_from_unix(dm_i2cemu_time(e, now_s), &c);
    r[0] = bcd(c.sec);
    r[1] = bcd(c.min);
    r[2] = bcd(c.hour); /* 24 h mode */
    r[3] = (uint8_t)(c.wday == 0 ? 7 : c.wday);
    r[4] = bcd(c.day);
    r[5] = (uint8_t)(bcd(c.month) | (c.year >= 2100 ? 0x80 : 0));
    r[6] = bcd(c.year % 100);
}

static void ds3231_rx(dm_i2cemu_t *e, const uint8_t *d, size_t n, uint64_t now_s)
{
    uint8_t p = (uint8_t)(d[0] % 0x13);
    uint8_t t[7];
    ds3231_time_regs(e, now_s, t);
    bool time_written = false;
    for (size_t i = 1; i < n; i++, p = (uint8_t)((p + 1) % 0x13)) {
        if (p < 7) {
            t[p] = d[i];
            time_written = true;
        } else if (p == 0x0F) {
            e->reg[p] = (uint8_t)((e->reg[p] & d[i] & 0x80) | (d[i] & 0x7F)); /* OSF can only be cleared */
        } else if (p != 0x11 && p != 0x12) {                                  /* temperature: read-only */
            e->reg[p] = d[i];
        }
    }
    if (time_written) {
        dm_civil_t c = {
            .year = 2000 + unbcd(t[6]) + ((t[5] & 0x80) ? 100 : 0),
            .month = unbcd(t[5] & 0x1F),
            .day = unbcd(t[4]),
            .hour = unbcd(t[2] & 0x3F),
            .min = unbcd(t[1]),
            .sec = unbcd(t[0]),
        };
        e->offset_s = (int64_t)dm_unix_from_civil(&c) - (int64_t)now_s;
        e->time_set = true;
    }
    e->ptr = p;
}

/* BMP280 / BME280 / BMP388: a write is a register address and then address / data pairs. */
static void bosch_write(dm_i2cemu_t *e, uint8_t r, uint8_t v)
{
    if (e->kind == DM_EMU_BMP388) {
        if (r == 0x7E && v == 0xB6) {
            reset_regs(e);
        } else if (r == 0x1B) {
            /* forced mode (01 / 10) measures once and is back in sleep at once */
            e->reg[r] = (uint8_t)((v & 0x30) == 0x30 ? v : v & 0x03);
            e->reg[0x03] = 0x70;
        } else if (r >= 0x15 && r <= 0x1F) {
            e->reg[r] = v;
        }
        return;
    }
    if (r == 0xE0 && v == 0xB6) {
        reset_regs(e);
    } else if (r == 0xF4) {
        e->reg[r] = (uint8_t)((v & 3) == 3 ? v : v & 0xFC); /* forced: done at once, back to sleep */
    } else if (r == 0xF5 || (r == 0xF2 && e->kind == DM_EMU_BME280)) {
        e->reg[r] = v;
    }
}

static bool word_writable(const dm_i2cemu_t *e, uint8_t r)
{
    if (e->kind == DM_EMU_INA226) {
        return r == 0x00 || r == 0x05 || r == 0x06 || r == 0x07;
    }
    return r == 0x06 || r == 0x0A || r == 0x0C || r == 0x14 || r == 0x18 || r == 0x1A || r == 0xFE;
}

static void word_write(dm_i2cemu_t *e, uint8_t r, uint16_t v)
{
    if (!word_writable(e, r)) {
        return;
    }
    if ((e->kind == DM_EMU_INA226 && r == 0x00 && (v & 0x8000)) || (e->kind == DM_EMU_MAX17048 && r == 0xFE && v == 0x5400)) {
        reset_regs(e); /* INA226 RST bit / MAX17048 power-on reset command */
        return;
    }
    if (e->kind == DM_EMU_MAX17048 && r == 0xFE) {
        return; /* other commands: nothing to keep */
    }
    e->w[r] = v;
    if (e->kind == DM_EMU_INA226) {
        ina226_derived(e);
    }
}

void dm_i2cemu_rx(dm_i2cemu_t *e, const uint8_t *d, size_t n, uint64_t now_s)
{
    if (n == 0) {
        return;
    }
    e->writes++;
    switch (e->kind) {
    case DM_EMU_DS3231:
        ds3231_rx(e, d, n, now_s);
        break;
    case DM_EMU_AHT20:
        e->cmd = d[0];
        e->fresh = d[0] == 0xAC;
        break;
    case DM_EMU_SHT4X:
        e->cmd = d[0];
        break;
    case DM_EMU_BMP280:
    case DM_EMU_BME280:
    case DM_EMU_BMP388:
        e->ptr = d[0];
        for (size_t i = 0; i + 1 < n; i += 2) {
            bosch_write(e, d[i], d[i + 1]);
        }
        break;
    case DM_EMU_INA226:
    case DM_EMU_MAX17048:
        e->ptr = d[0];
        /* data words; the MAX17048 moves on to the next register (2 byte addresses), the INA226 stays */
        for (size_t i = 1, r = d[0]; i + 1 < n; i += 2) {
            word_write(e, (uint8_t)r, (uint16_t)(d[i] << 8 | d[i + 1]));
            r = e->kind == DM_EMU_MAX17048 ? (uint8_t)(r + 2) : r;
        }
        break;
    case DM_EMU_PCF8574:
        e->cmd = d[n - 1];
        break;
    default:
        break;
    }
}

static bool sht4x_measures(uint8_t c)
{
    return c == 0xFD || c == 0xF6 || c == 0xE0 || c == 0x39 || c == 0x32 || c == 0x2F || c == 0x24 || c == 0x1E ||
           c == 0x15;
}

size_t dm_i2cemu_tx(const dm_i2cemu_t *e, uint8_t *out, size_t cap, uint64_t now_s)
{
    uint8_t a[40];
    size_t n = 0;
    switch (e->kind) {
    case DM_EMU_DS3231: {
        uint8_t t[7];
        ds3231_time_regs(e, now_s, t);
        for (uint8_t p = e->ptr; n < sizeof a; n++, p = (uint8_t)((p + 1) % 0x13)) {
            a[n] = p < 7 ? t[p] : e->reg[p];
        }
        break;
    }
    case DM_EMU_AHT20:
        a[n++] = 0x18; /* calibrated, not busy */
        if (e->fresh) {
            memcpy(&a[1], e->meas, 5);
            a[6] = dm_crc8_sensirion(a, 6);
            n = 7;
        }
        break;
    case DM_EMU_SHT4X:
        if (sht4x_measures(e->cmd) || e->cmd == 0x89 || e->cmd == 0x8F) {
            static const uint8_t serial[4] = {0x0F, 0x5D, 0x3A, 0x19};
            const uint8_t *s = sht4x_measures(e->cmd) ? e->meas : serial;
            for (int i = 0; i < 2; i++) {
                a[3 * i] = s[2 * i];
                a[3 * i + 1] = s[2 * i + 1];
                a[3 * i + 2] = dm_crc8_sensirion(&a[3 * i], 2);
            }
            n = 6;
        }
        break;
    case DM_EMU_BMP280:
    case DM_EMU_BME280:
    case DM_EMU_BMP388:
        for (uint8_t p = e->ptr; n < sizeof a; n++, p++) {
            a[n] = e->reg[p];
        }
        break;
    case DM_EMU_INA226: /* register pointer, no auto-increment: the same register again */
        for (; n + 1 < sizeof a; n += 2) {
            a[n] = (uint8_t)(e->w[e->ptr] >> 8);
            a[n + 1] = (uint8_t)e->w[e->ptr];
        }
        break;
    case DM_EMU_MAX17048: /* byte addresses (VCELL = 02h-03h), auto-increment */
        for (uint8_t b = e->ptr; n < sizeof a; n++, b++) {
            a[n] = (b & 1) ? (uint8_t)e->w[b - 1] : (uint8_t)(e->w[b] >> 8);
        }
        break;
    case DM_EMU_PCF8574:
        for (; n < 8; n++) {
            a[n] = (uint8_t)(e->cmd & (uint8_t)e->v[0]);
        }
        break;
    default:
        break;
    }
    n = n < cap ? n : cap;
    memcpy(out, a, n);
    return n;
}

void dm_i2cemu_read_done(dm_i2cemu_t *e, size_t n)
{
    e->reads++;
    switch (e->kind) {
    case DM_EMU_DS3231:
        e->ptr = (uint8_t)((e->ptr + n) % 0x13);
        break;
    case DM_EMU_AHT20:
        if (n >= 6) {
            e->fresh = false; /* read once; then reads are the status again */
        }
        break;
    case DM_EMU_BMP280:
    case DM_EMU_BME280:
    case DM_EMU_BMP388:
        e->ptr = (uint8_t)(e->ptr + n);
        break;
    case DM_EMU_MAX17048:
        e->ptr = (uint8_t)(e->ptr + n);
        break;
    default:
        break;
    }
}

size_t dm_i2cemu_text(const dm_i2cemu_t *e, char *out, size_t cap)
{
    const double *v = e->v;
    int n = snprintf(out, cap, "%s at 0x%02X:", dm_emu_name[e->kind], e->addr);
    if (n < 0 || (size_t)n >= cap) {
        return cap ? cap - 1 : 0;
    }
    char *p = out + n;
    size_t left = cap - (size_t)n;
    switch (e->kind) {
    case DM_EMU_DS3231:
        n = snprintf(p, left, " %.2f °C", v[0]);
        break;
    case DM_EMU_AHT20:
    case DM_EMU_SHT4X:
        n = snprintf(p, left, " %.2f °C  %.1f %%RH", v[0], v[1]);
        break;
    case DM_EMU_BMP280:
    case DM_EMU_BMP388:
        n = snprintf(p, left, " %.2f °C  %.2f hPa", v[0], v[1]);
        break;
    case DM_EMU_BME280:
        n = snprintf(p, left, " %.2f °C  %.2f hPa  %.1f %%RH", v[0], v[1], v[2]);
        break;
    case DM_EMU_INA226:
        n = snprintf(p, left, " %.3f V  %.4f A  (shunt %.3f Ω)", v[0], v[1], v[2]);
        break;
    case DM_EMU_MAX17048:
        n = snprintf(p, left, " %.3f V  %.1f %%  %+.1f %%/h", v[0], v[1], v[2]);
        break;
    case DM_EMU_PCF8574:
        n = snprintf(p, left, " outputs %02X  inputs %02X", e->cmd, (unsigned)v[0]);
        break;
    default:
        n = 0;
        break;
    }
    if (n < 0) {
        n = 0;
    }
    size_t total = (size_t)(p - out) + (size_t)n;
    return total < cap ? total : cap - 1;
}
