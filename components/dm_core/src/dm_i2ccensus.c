#include "dm_i2ccensus.h"

#include <string.h>

void dm_i2ccensus_init(dm_i2ccensus_t *c)
{
    memset(c, 0, sizeof *c);
}

static int hexval(char ch)
{
    return ch >= '0' && ch <= '9' ? ch - '0' : ch >= 'A' && ch <= 'F' ? ch - 'A' + 10 : ch >= 'a' && ch <= 'f' ? ch - 'a' + 10 : -1;
}

static bool bit(const uint8_t *m, uint8_t a)
{
    return m[a >> 3] & (1u << (a & 7));
}

static void set(uint8_t *m, uint8_t a, bool on)
{
    if (on) {
        m[a >> 3] = (uint8_t)(m[a >> 3] | 1u << (a & 7));
    } else {
        m[a >> 3] = (uint8_t)(m[a >> 3] & ~(1u << (a & 7)));
    }
}

dm_census_ev_t dm_i2ccensus_feed(dm_i2ccensus_t *c, const char *line, uint8_t *addr)
{
    if (line[0] != '0' || line[1] != 'x' || hexval(line[2]) < 0 || hexval(line[3]) < 0 || line[4] != ' ') {
        return DM_CENSUS_NONE;
    }
    uint8_t a = (uint8_t)((hexval(line[2]) << 4 | hexval(line[3])) & 0x7F);
    *addr = a;
    if (a < 0x08 || a > 0x77) {
        return DM_CENSUS_NONE; /* reserved: only noise decodes as these */
    }
    bool nack = strstr(line, "NACK") != NULL && strchr(line, '|') == NULL;
    size_t len = strlen(line);
    if (!nack && len >= 6 && line[len - 1] == 'R' && line[len - 2] == ' ') {
        return DM_CENSUS_NONE; /* "0x4D R": an ACKed read with no byte cannot happen — a glitch */
    }
    if (!nack) {
        c->misses[a] = 0;
        if (c->hits[a] < 255) {
            c->hits[a]++;
        }
        if (bit(c->lost, a)) {
            set(c->lost, a, false);
            return DM_CENSUS_BACK;
        }
        if (!bit(c->seen, a)) {
            if (c->hits[a] < DM_CENSUS_NEW_AFTER) {
                return DM_CENSUS_NONE;
            }
            set(c->seen, a, true);
            return DM_CENSUS_NEW;
        }
        return DM_CENSUS_NONE;
    }
    if (!bit(c->seen, a) || bit(c->lost, a)) {
        return DM_CENSUS_NONE;
    }
    if (++c->misses[a] >= DM_CENSUS_LOST_AFTER) {
        if (c->hits[a] < DM_CENSUS_REAL) {
            set(c->seen, a, false); /* a few answers, then silence: noise, forgotten */
            c->hits[a] = 0;
            c->misses[a] = 0;
            return DM_CENSUS_NONE;
        }
        set(c->lost, a, true);
        return DM_CENSUS_LOST;
    }
    return DM_CENSUS_NONE;
}

bool dm_i2ccensus_present(const dm_i2ccensus_t *c, uint8_t a)
{
    return bit(c->seen, a & 0x7F) && !bit(c->lost, a & 0x7F);
}

bool dm_i2ccensus_lost(const dm_i2ccensus_t *c, uint8_t a)
{
    return bit(c->lost, a & 0x7F);
}
