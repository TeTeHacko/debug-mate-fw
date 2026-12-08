#include "dm_i2cwatch.h"

#include <stdio.h>
#include <string.h>

void dm_i2cwatch_init(dm_i2cwatch_t *w)
{
    memset(w, 0, sizeof *w);
}

const char *dm_watch_name(dm_watch_kind_t k)
{
    static const char *const n[] = {"", "SHT4x", "SHT3x", "AHT20", "BMP280", "BMP3xx", "INA219", "INA226", "DS3231",
                                    "MAX17048"};
    return (unsigned)k <= DM_W_MAX17048 ? n[k] : ""; /* (unsigned): a negative value too */
}

static int hexv(char c)
{
    return c >= '0' && c <= '9' ? c - '0' : c >= 'A' && c <= 'F' ? c - 'A' + 10 : c >= 'a' && c <= 'f' ? c - 'a' + 10 : -1;
}

/* "0x40 W 02 | R 13 A0" → addr, written bytes, read bytes, address NACK. Only the first write and
 * the first read segment count (a register read is "W reg | R data"). */
typedef struct {
    uint8_t addr;
    bool nack;
    uint8_t w[8], r[32];
    size_t wn, rn;
    bool has_w, has_r;
} txn_t;

static bool parse(const char *s, txn_t *t)
{
    memset(t, 0, sizeof *t);
    if (s[0] != '0' || s[1] != 'x' || hexv(s[2]) < 0 || hexv(s[3]) < 0) {
        return false;
    }
    t->addr = (uint8_t)((hexv(s[2]) << 4 | hexv(s[3])) & 0x7F);
    const char *p = s + 4;
    int seg = -1; /* 0 = W, 1 = R */
    while (*p) {
        while (*p == ' ' || *p == '|') {
            p++;
        }
        if (!*p) {
            break;
        }
        if ((p[0] == 'W' || p[0] == 'R') && (p[1] == ' ' || p[1] == 0)) {
            seg = p[0] == 'R';
            if (seg && t->has_r) {
                break; /* a second read: ignore */
            }
            if (seg) {
                t->has_r = true;
            } else if (!t->has_w) {
                t->has_w = true;
            } else {
                seg = -1;
            }
            p++;
            continue;
        }
        if (!strncmp(p, "NACK", 4)) {
            if (!t->wn && !t->rn) {
                t->nack = true;
            }
            p += 4;
            continue;
        }
        if (hexv(p[0]) >= 0 && hexv(p[1]) >= 0) {
            uint8_t v = (uint8_t)(hexv(p[0]) << 4 | hexv(p[1]));
            if (seg == 0 && t->wn < sizeof t->w) {
                t->w[t->wn++] = v;
            } else if (seg == 1 && t->rn < sizeof t->r) {
                t->r[t->rn++] = v;
            }
            p += 2;
            if (*p == '!') {
                p++;
            }
            continue;
        }
        while (*p && *p != ' ') {
            p++; /* "..." etc. */
        }
    }
    return true;
}

static dm_watch_dev_t *dev_of(dm_i2cwatch_t *w, uint8_t addr, bool create)
{
    for (int i = 0; i < w->n; i++) {
        if (w->dev[i].addr == addr) {
            return &w->dev[i];
        }
    }
    if (!create || w->n >= DM_WATCH_DEVS) {
        return NULL;
    }
    /* keep them sorted by address */
    int i = w->n++;
    while (i > 0 && w->dev[i - 1].addr > addr) {
        w->dev[i] = w->dev[i - 1];
        i--;
    }
    memset(&w->dev[i], 0, sizeof w->dev[i]);
    w->dev[i].addr = addr;
    return &w->dev[i];
}

static uint16_t be16(const uint8_t *b)
{
    return (uint16_t)(b[0] << 8 | b[1]);
}

static void ina_text(dm_watch_dev_t *d)
{
    char s[24] = "", v[24] = "";
    if (d->has_bus) {
        snprintf(v, sizeof v, "%.3f V", d->bus_v);
    }
    if (d->has_shunt) {
        snprintf(s, sizeof s, "%.3f mV", d->shunt_mv);
    }
    snprintf(d->value, sizeof d->value, "%s%s%s", v, v[0] && s[0] ? "  " : "", s);
}

static void decode(dm_watch_dev_t *d, const txn_t *t)
{
    uint8_t a = d->addr;
    const uint8_t *r = t->r;
    uint8_t reg = t->wn ? t->w[0] : (d->cmd_n ? d->cmd[0] : 0xFF);
    double tc, rh, p;
    /* the device's kind from what it says */
    if (a >= 0x44 && a <= 0x46 && d->kind == DM_W_UNKNOWN) {
        d->kind = DM_W_SHT4X;
    } else if (a == 0x38) {
        d->kind = DM_W_AHT20;
    } else if (a == 0x68) {
        d->kind = DM_W_DS3231;
    } else if (a == 0x36) {
        d->kind = DM_W_MAX17048;
    }
    if ((a == 0x76 || a == 0x77) && t->has_r && t->rn == 1) {
        if (reg == 0xD0 && (r[0] == 0x58 || r[0] == 0x60)) {
            d->kind = DM_W_BMP280;
        } else if (reg == 0x00 && (r[0] == 0x50 || r[0] == 0x60)) {
            d->kind = DM_W_BMP3;
        }
    }
    if (a >= 0x40 && a <= 0x4F && t->rn == 2) {
        uint16_t v = be16(r);
        if ((reg == 0x00 && v == 0x4127) || (reg == 0xFE && v == 0x5449)) {
            d->kind = DM_W_INA226;
        } else if (reg == 0x00 && v == 0x399F && d->kind == DM_W_UNKNOWN) {
            d->kind = DM_W_INA219;
        }
    }
    if (!t->has_r || !t->rn) {
        return;
    }
    switch (d->kind) {
    case DM_W_SHT4X:
    case DM_W_SHT3X:
        if (t->rn == 6 && d->cmd_n) {
            bool sht3 = d->cmd_n >= 2 && (d->cmd[0] == 0x24 || d->cmd[0] == 0x2C);
            bool sht4 = d->cmd[0] == 0xFD || d->cmd[0] == 0xF6 || d->cmd[0] == 0xE0;
            if (sht3) {
                d->kind = DM_W_SHT3X;
            }
            if ((sht3 && dm_sht3x_decode(r, &tc, &rh)) || (sht4 && dm_sht4x_decode(r, &tc, &rh))) {
                snprintf(d->value, sizeof d->value, "%.1f °C  %.0f %%", tc, rh);
            } else if (sht3 || sht4) {
                d->crc_errors++;
            }
        }
        break;
    case DM_W_AHT20:
        if (t->rn >= 6 && !(r[0] & 0x80)) {
            uint8_t b[7];
            memcpy(b, r, 6);
            b[6] = t->rn >= 7 ? r[6] : dm_crc8_sensirion(r, 6); /* 6 bytes: a read without the CRC */
            if (dm_aht20_decode(b, &tc, &rh)) {
                snprintf(d->value, sizeof d->value, "%.1f °C  %.0f %%", tc, rh);
            } else {
                d->crc_errors++;
            }
        }
        break;
    case DM_W_BMP280:
        if (reg == 0x88 && t->rn >= 24) {
            dm_bmp280_calib(r, &d->c2);
            d->has_cal = true;
        } else if (reg == 0xF7 && t->rn >= 6) {
            if (d->has_cal && dm_bmp280_decode(&d->c2, r, &tc, &p)) {
                snprintf(d->value, sizeof d->value, "%.1f °C  %.1f hPa", tc, p / 100);
            } else {
                snprintf(d->value, sizeof d->value, "data (no cal. seen)");
            }
        }
        break;
    case DM_W_BMP3:
        if (reg == 0x31 && t->rn >= 21) {
            dm_bmp3_calib(r, &d->c3);
            d->has_cal = true;
        } else if (reg == 0x04 && t->rn >= 6) {
            if (d->has_cal) {
                dm_bmp3_compensate(&d->c3, r, &tc, &p);
                snprintf(d->value, sizeof d->value, "%.1f °C  %.1f hPa", tc, p / 100);
            } else {
                snprintf(d->value, sizeof d->value, "data (no cal. seen)");
            }
        }
        break;
    case DM_W_INA219:
    case DM_W_INA226:
        if (t->rn == 2 && (reg == 0x01 || reg == 0x02)) {
            int16_t v = (int16_t)be16(r);
            bool i226 = d->kind == DM_W_INA226;
            if (reg == 0x02) {
                d->bus_v = i226 ? (uint16_t)v * 1.25e-3 : ((uint16_t)v >> 3) * 4e-3;
                d->has_bus = true;
            } else {
                d->shunt_mv = v * (i226 ? 2.5e-3 : 10e-3);
                d->has_shunt = true;
            }
            ina_text(d);
        } else if (!d->value[0]) {
            snprintf(d->value, sizeof d->value, "reg %02X = %02X %02X", reg, r[0], t->rn > 1 ? r[1] : 0);
        }
        break;
    case DM_W_DS3231:
        if (reg == 0x00 && t->rn >= 7) {
            snprintf(d->value, sizeof d->value, "20%02X-%02X-%02X %02X:%02X:%02X", r[6], r[5] & 0x1F, r[4], r[2] & 0x3F,
                     r[1], r[0]);
        }
        break;
    case DM_W_MAX17048:
        if (t->rn == 2 && (reg == 0x02 || reg == 0x04)) {
            if (reg == 0x02) {
                d->gauge_v = dm_max17048_volts(be16(r));
                d->has_gauge_v = true;
            } else {
                d->gauge_soc = dm_max17048_soc(be16(r));
                d->has_gauge_soc = true;
            }
            char v[16] = "", soc[16] = "";
            if (d->has_gauge_v) {
                snprintf(v, sizeof v, "%.3f V", d->gauge_v);
            }
            if (d->has_gauge_soc) {
                snprintf(soc, sizeof soc, "%.0f %%", d->gauge_soc);
            }
            snprintf(d->value, sizeof d->value, "%s%s%s", v, v[0] && soc[0] ? "  " : "", soc);
        }
        break;
    default:
        if (t->wn) {
            int n = snprintf(d->value, sizeof d->value, "reg %02X:", reg);
            for (size_t i = 0; i < t->rn && i < 6 && n > 0 && (size_t)n < sizeof d->value - 1; i++) {
                int w = snprintf(d->value + n, sizeof d->value - (size_t)n, " %02X", r[i]);
                n += w < 0 ? 0 : w < (int)sizeof d->value - n ? w : (int)sizeof d->value - n - 1;
            }
        }
        break;
    }
}

void dm_i2cwatch_feed(dm_i2cwatch_t *w, const char *line, uint32_t now_ms)
{
    txn_t t;
    if (!parse(line, &t)) {
        return;
    }
    dm_watch_dev_t *d = dev_of(w, t.addr, !t.nack && (t.rn || t.wn || t.has_w));
    if (!d) {
        return;
    }
    if (t.nack) {
        d->nacks++;
        return;
    }
    d->acks++;
    d->last_ms = now_ms;
    if (now_ms - d->win_ms >= 1000) {
        d->per_s = d->win_n;
        d->win_n = 0;
        d->win_ms = now_ms;
    }
    d->win_n++;
    if (t.wn && !t.has_r) { /* a command / pointer for a later read */
        d->cmd_n = (uint8_t)(t.wn < sizeof d->cmd ? t.wn : sizeof d->cmd);
        memcpy(d->cmd, t.w, d->cmd_n);
    }
    decode(d, &t);
    if (t.wn && t.has_r) {
        d->cmd_n = 1;
        d->cmd[0] = t.w[0];
    }
}

size_t dm_i2cwatch_text(const dm_i2cwatch_t *w, char *out, size_t cap)
{
    size_t n = 0;
    if (!cap) {
        return 0;
    }
    out[0] = 0;
    for (int i = 0; i < w->n && n + 1 < cap; i++) {
        const dm_watch_dev_t *d = &w->dev[i];
        if (d->acks < 2) {
            continue; /* a glitch answers once */
        }
        const char *name = d->kind ? dm_watch_name(d->kind) : dm_i2c_hint(d->addr);
        int k = snprintf(out + n, cap - n, "0x%02X %s%s%s%s\n", d->addr, name[0] ? name : "?",
                         d->value[0] ? "  " : "", d->value, d->crc_errors ? "  CRC!" : "");
        if (k < 0) {
            break;
        }
        n += (size_t)k < cap - n ? (size_t)k : cap - n - 1;
    }
    return n;
}

static const char *reg_name(dm_watch_kind_t k, uint8_t r)
{
    switch (k) {
    case DM_W_INA219:
    case DM_W_INA226:
        switch (r) {
        case 0x00: return "config";
        case 0x01: return "shunt";
        case 0x02: return "bus";
        case 0x03: return "power";
        case 0x04: return "current";
        case 0x05: return "calibration";
        case 0x06: return "mask/enable";
        case 0x07: return "alert limit";
        case 0xFE: return "manufacturer id";
        case 0xFF: return "die id";
        default: return NULL;
        }
    case DM_W_BMP280:
        switch (r) {
        case 0xD0: return "chip id";
        case 0x88: return "calibration";
        case 0xE0: return "reset";
        case 0xF3: return "status";
        case 0xF4: return "ctrl_meas";
        case 0xF5: return "config";
        case 0xF7: return "data";
        case 0xE1: return "humidity calibration";
        case 0xF2: return "ctrl_hum";
        default: return NULL;
        }
    case DM_W_BMP3:
        switch (r) {
        case 0x00: return "chip id";
        case 0x03: return "status";
        case 0x04: return "data";
        case 0x1B: return "pwr_ctrl";
        case 0x1C: return "osr";
        case 0x1D: return "odr";
        case 0x1F: return "config";
        case 0x31: return "calibration";
        case 0x7E: return "command";
        default: return NULL;
        }
    case DM_W_DS3231:
        switch (r) {
        case 0x00: return "time";
        case 0x07: return "alarm 1";
        case 0x0B: return "alarm 2";
        case 0x0E: return "control";
        case 0x0F: return "status";
        case 0x10: return "aging";
        case 0x11: return "temperature";
        default: return NULL;
        }
    case DM_W_MAX17048:
        switch (r) {
        case 0x02: return "VCELL";
        case 0x04: return "SOC";
        case 0x06: return "MODE";
        case 0x08: return "VERSION";
        case 0x0C: return "CONFIG";
        case 0x1A: return "STATUS";
        case 0xFE: return "CMD";
        default: return NULL;
        }
    default:
        return NULL;
    }
}

static const char *sht_cmd(const uint8_t *w, size_t n)
{
    if (n == 1) {
        switch (w[0]) {
        case 0xFD: return "measure T+RH (high precision)";
        case 0xF6: return "measure T+RH (medium)";
        case 0xE0: return "measure T+RH (low precision)";
        case 0x89: return "read the serial number";
        case 0x94: return "soft reset";
        default: return NULL;
        }
    }
    if (n >= 2) {
        uint16_t c = (uint16_t)(w[0] << 8 | w[1]);
        switch (c) {
        case 0x2400: case 0x2C06: return "measure T+RH (high repeatability)";
        case 0x240B: case 0x2C0D: return "measure T+RH (medium)";
        case 0x2416: case 0x2C10: return "measure T+RH (low)";
        case 0xF32D: return "read the status";
        case 0x30A2: return "soft reset";
        default: return NULL;
        }
    }
    return NULL;
}

size_t dm_i2cwatch_explain(const dm_i2cwatch_t *w, const char *line, char *out, size_t cap)
{
    txn_t t;
    if (!cap) {
        return 0;
    }
    out[0] = 0;
    if (!parse(line, &t)) {
        return 0;
    }
    int n = 0;
    if (t.nack) {
        const char *h = dm_i2c_hint(t.addr);
        n = snprintf(out, cap, "nobody at 0x%02X%s%s%s", t.addr, h[0] ? " (" : "", h, h[0] ? "?)" : "");
        return n < 0 ? 0 : (size_t)n < cap ? (size_t)n : cap - 1;
    }
    const dm_watch_dev_t *d = NULL;
    for (int i = 0; i < w->n; i++) {
        if (w->dev[i].addr == t.addr) {
            d = &w->dev[i];
        }
    }
    dm_watch_kind_t k = d ? d->kind : DM_W_UNKNOWN;
    const char *name = k ? dm_watch_name(k) : dm_i2c_hint(t.addr);
    char what[96] = "";
    if (!t.wn && t.rn == 1 && !t.has_w && k != DM_W_AHT20) {
        snprintf(what, sizeof what, "present");
    } else if ((k == DM_W_SHT4X || k == DM_W_SHT3X) && t.wn && !t.has_r) {
        const char *c = sht_cmd(t.w, t.wn);
        snprintf(what, sizeof what, "%s", c ? c : "command");
    } else if ((k == DM_W_SHT4X || k == DM_W_SHT3X) && t.rn == 6) {
        snprintf(what, sizeof what, "→ %s", d && d->value[0] ? d->value : "6 bytes");
    } else if (k == DM_W_AHT20) {
        if (t.wn && t.w[0] == 0xAC) {
            snprintf(what, sizeof what, "start a measurement");
        } else if (t.wn && t.w[0] == 0xBE) {
            snprintf(what, sizeof what, "initialize");
        } else if (t.wn && t.w[0] == 0xBA) {
            snprintf(what, sizeof what, "soft reset");
        } else if (t.wn && t.w[0] == 0x71) {
            snprintf(what, sizeof what, "ask the status");
        } else if (t.rn == 1) {
            snprintf(what, sizeof what, "status %02X (%s%s)", t.r[0], t.r[0] & 0x80 ? "busy" : "idle",
                     t.r[0] & 0x08 ? ", calibrated" : ", NOT calibrated");
        } else if (t.rn >= 6) {
            snprintf(what, sizeof what, "→ %s", d && d->value[0] ? d->value : "data");
        }
    } else if (t.wn) {
        uint8_t reg = t.w[0];
        const char *rn = reg_name(k, reg);
        char rs[24];
        if (rn) {
            snprintf(rs, sizeof rs, "%s", rn);
        } else {
            snprintf(rs, sizeof rs, "reg %02X", reg);
        }
        if (!t.has_r && t.wn == 1) {
            snprintf(what, sizeof what, "point at %s", rs);
        } else if (!t.has_r && k == DM_W_BMP280 && reg == 0xF4 && t.wn == 2) {
            static const char *const mode[4] = {"sleep", "forced", "forced", "normal"};
            static const int os[8] = {0, 1, 2, 4, 8, 16, 16, 16};
            uint8_t v = t.w[1];
            snprintf(what, sizeof what, "start: %s, T x%d, p x%d", mode[v & 3], os[v >> 5], os[(v >> 2) & 7]);
        } else if (!t.has_r) {
            snprintf(what, sizeof what, "%s ← %02X%s", rs, t.w[1], t.wn > 2 ? " …" : "");
        } else if (t.rn) {
            uint16_t v = t.rn >= 2 ? be16(t.r) : t.r[0];
            if ((k == DM_W_INA226 || k == DM_W_INA219) && (reg == 0x01 || reg == 0x02) && t.rn == 2) {
                bool i226 = k == DM_W_INA226;
                if (reg == 0x02) {
                    snprintf(what, sizeof what, "bus → %.3f V", i226 ? v * 1.25e-3 : (v >> 3) * 4e-3);
                } else {
                    snprintf(what, sizeof what, "shunt → %.4f mV", (int16_t)v * (i226 ? 2.5e-3 : 10e-3));
                }
            } else if ((k == DM_W_BMP280 && reg == 0xD0) || (k == DM_W_BMP3 && reg == 0x00)) {
                const char *id = t.r[0] == 0x58   ? "BMP280"
                                 : t.r[0] == 0x60 ? (k == DM_W_BMP3 ? "BMP390" : "BME280")
                                 : t.r[0] == 0x50 ? "BMP388"
                                                  : "?";
                snprintf(what, sizeof what, "chip id → %s", id);
            } else if ((k == DM_W_BMP280 && reg == 0xF7) || (k == DM_W_BMP3 && reg == 0x04) ||
                       (k == DM_W_DS3231 && reg == 0x00) || (k == DM_W_MAX17048 && (reg == 0x02 || reg == 0x04))) {
                snprintf(what, sizeof what, "%s → %s", rs, d && d->value[0] ? d->value : "…");
            } else if (t.rn > 4) {
                snprintf(what, sizeof what, "%s (%u bytes)", rs, (unsigned)t.rn);
            } else if (t.rn >= 2) {
                snprintf(what, sizeof what, "%s → %04X%s", rs, v, t.rn > 2 ? " …" : "");
            } else {
                snprintf(what, sizeof what, "%s → %02X", rs, t.r[0]);
            }
        }
    } else if (t.rn) {
        snprintf(what, sizeof what, "read %u byte%s", (unsigned)t.rn, t.rn == 1 ? "" : "s");
    }
    if (!what[0]) {
        return 0;
    }
    n = snprintf(out, cap, "%s%s%s", name[0] ? name : "", name[0] ? ": " : "", what);
    return n < 0 ? 0 : (size_t)n < cap ? (size_t)n : cap - 1;
}
