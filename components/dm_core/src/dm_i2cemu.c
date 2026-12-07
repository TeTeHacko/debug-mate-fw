#include "dm_i2cemu.h"

#include <string.h>

#include "dm_i2cdev.h"

const char *const dm_emu_name[DM_EMU_KINDS] = {"DS3231", "AHT20"};
const uint8_t dm_emu_addr[DM_EMU_KINDS] = {0x68, 0x38};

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

/* ── devices ─────────────────────────────────────────────────────────────── */

void dm_i2cemu_init(dm_i2cemu_t *e, dm_emu_kind_t kind)
{
    memset(e, 0, sizeof *e);
    e->kind = kind;
    if (kind == DM_EMU_DS3231) {
        e->reg[0x0E] = 0x1C; /* control after power-up: INTCN, RS2, RS1 */
        e->reg[0x0F] = 0x88; /* status: OSF (time not valid yet), EN32kHz */
        e->reg[0x11] = 25;   /* temperature 25.00 °C */
        e->offset_s = 946684800; /* 2000-01-01 00:00:00 at now_s = 0 */
    } else {
        e->t_c = 22.0;
        e->rh = 45.0;
    }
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

void dm_i2cemu_set_env(dm_i2cemu_t *e, double t_c, double rh)
{
    e->t_c = t_c;
    e->rh = rh < 0 ? 0 : rh > 100 ? 100 : rh;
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

void dm_i2cemu_rx(dm_i2cemu_t *e, const uint8_t *d, size_t n, uint64_t now_s)
{
    if (n == 0) {
        return;
    }
    e->writes++;
    if (e->kind == DM_EMU_AHT20) {
        e->last_cmd = d[0];
        return;
    }
    /* DS3231: pointer, then data with auto-increment */
    uint8_t p = (uint8_t)(d[0] % 0x13);
    e->ptr_written = n == 1;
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

size_t dm_i2cemu_tx(dm_i2cemu_t *e, uint8_t *out, size_t cap, uint64_t now_s)
{
    e->reads++;
    if (e->kind == DM_EMU_AHT20) {
        uint8_t st = 0x18; /* calibrated, not busy */
        if (e->last_cmd != 0xAC || cap < 7) {
            if (cap) {
                out[0] = st;
            }
            return cap ? 1 : 0;
        }
        uint32_t h = (uint32_t)(e->rh / 100.0 * 1048576.0 + 0.5);
        uint32_t t = (uint32_t)((e->t_c + 50.0) / 200.0 * 1048576.0 + 0.5);
        h = h > 0xFFFFF ? 0xFFFFF : h;
        t = t > 0xFFFFF ? 0xFFFFF : t;
        out[0] = st;
        out[1] = (uint8_t)(h >> 12);
        out[2] = (uint8_t)(h >> 4);
        out[3] = (uint8_t)((h & 15) << 4 | t >> 16);
        out[4] = (uint8_t)(t >> 8);
        out[5] = (uint8_t)t;
        out[6] = dm_crc8_sensirion(out, 6);
        e->last_cmd = 0; /* the measurement is read once; then reads are status again */
        return 7;
    }
    uint8_t t[7];
    ds3231_time_regs(e, now_s, t);
    e->ptr_written = false;
    size_t n = 0;
    for (; n < cap; n++) {
        out[n] = e->ptr < 7 ? t[e->ptr] : e->reg[e->ptr];
        e->ptr = (uint8_t)((e->ptr + 1) % 0x13);
    }
    return n;
}

size_t dm_i2cemu_tx_len(const dm_i2cemu_t *e)
{
    if (e->kind == DM_EMU_AHT20) {
        return e->last_cmd == 0xAC ? 7 : 1;
    }
    if (!e->ptr_written) {
        return 1;
    }
    switch (e->ptr) {
    case 0x00:
        return 7;
    case 0x11:
        return 2;
    default:
        return 1;
    }
}
