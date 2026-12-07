#include "dm_swi2c.h"

const char *const dm_i2c_status_name[] = {"ok", "no ACK", "data NACK", "bus stuck", "clock stretch timeout"};

/* Release SCL and wait until it is really high (clock stretching). */
static bool scl_up(const dm_swi2c_t *b)
{
    b->scl(b->ctx, true);
    for (int i = 0; i < DM_SWI2C_STRETCH_MAX; i++) {
        if (b->get_scl(b->ctx)) {
            return true;
        }
        b->half(b->ctx);
    }
    return false;
}

static bool start(const dm_swi2c_t *b)
{
    /* From idle or after a byte (repeated START): SDA high, SCL high, then SDA falls. */
    b->sda(b->ctx, true);
    b->half(b->ctx);
    if (!scl_up(b)) {
        return false;
    }
    b->half(b->ctx);
    b->sda(b->ctx, false);
    b->half(b->ctx);
    b->scl(b->ctx, false);
    b->half(b->ctx);
    return true;
}

static void stop(const dm_swi2c_t *b)
{
    b->sda(b->ctx, false);
    b->half(b->ctx);
    scl_up(b);
    b->half(b->ctx);
    b->sda(b->ctx, true);
    b->half(b->ctx);
}

/* One bit out (SCL low on entry and exit); false = clock stretch timeout. */
static bool bit_out(const dm_swi2c_t *b, bool v)
{
    b->sda(b->ctx, v);
    b->half(b->ctx);
    if (!scl_up(b)) {
        return false;
    }
    b->half(b->ctx);
    b->scl(b->ctx, false);
    return true;
}

static bool bit_in(const dm_swi2c_t *b, bool *v)
{
    b->sda(b->ctx, true);
    b->half(b->ctx);
    if (!scl_up(b)) {
        return false;
    }
    *v = b->get_sda(b->ctx);
    b->half(b->ctx);
    b->scl(b->ctx, false);
    return true;
}

/* A byte out; *ack = the slave pulled SDA low in the 9th clock. */
static bool byte_out(const dm_swi2c_t *b, uint8_t v, bool *ack)
{
    for (int i = 7; i >= 0; i--) {
        if (!bit_out(b, (v >> i) & 1)) {
            return false;
        }
    }
    bool nack;
    if (!bit_in(b, &nack)) {
        return false;
    }
    *ack = !nack;
    return true;
}

static bool byte_in(const dm_swi2c_t *b, uint8_t *v, bool ack)
{
    uint8_t x = 0;
    for (int i = 0; i < 8; i++) {
        bool bit;
        if (!bit_in(b, &bit)) {
            return false;
        }
        x = (uint8_t)(x << 1 | bit);
    }
    *v = x;
    return bit_out(b, !ack);
}

dm_i2c_status_t dm_swi2c_recover(const dm_swi2c_t *b, bool *sda_low, bool *scl_low)
{
    b->scl(b->ctx, true);
    b->sda(b->ctx, true);
    b->half(b->ctx);
    bool sl = !b->get_sda(b->ctx), cl = !b->get_scl(b->ctx);
    if (sda_low) {
        *sda_low = sl;
    }
    if (scl_low) {
        *scl_low = cl;
    }
    if (cl) {
        return DM_I2C_BUS_STUCK; /* nothing a master can do about a held clock */
    }
    if (sl) {
        for (int i = 0; i < 9 && !b->get_sda(b->ctx); i++) {
            b->scl(b->ctx, false);
            b->half(b->ctx);
            b->scl(b->ctx, true);
            b->half(b->ctx);
        }
        stop(b);
    }
    return b->get_sda(b->ctx) && b->get_scl(b->ctx) ? DM_I2C_OK : DM_I2C_BUS_STUCK;
}

dm_i2c_status_t dm_swi2c_xfer(const dm_swi2c_t *b, uint8_t addr, const uint8_t *w, size_t wn, uint8_t *r, size_t rn)
{
    if (!b->get_scl(b->ctx) || !b->get_sda(b->ctx)) {
        return DM_I2C_BUS_STUCK;
    }
    dm_i2c_status_t st = DM_I2C_OK;
    bool ack = false;
    if (wn || !rn) {
        if (!start(b) || !byte_out(b, (uint8_t)(addr << 1), &ack)) {
            st = DM_I2C_STRETCH;
            goto out;
        }
        if (!ack) {
            st = DM_I2C_NACK_ADDR;
            goto out;
        }
        for (size_t i = 0; i < wn; i++) {
            if (!byte_out(b, w[i], &ack)) {
                st = DM_I2C_STRETCH;
                goto out;
            }
            if (!ack) {
                st = DM_I2C_NACK_DATA;
                goto out;
            }
        }
    }
    if (rn) {
        if (!start(b) || !byte_out(b, (uint8_t)(addr << 1 | 1), &ack)) {
            st = DM_I2C_STRETCH;
            goto out;
        }
        if (!ack) {
            st = DM_I2C_NACK_ADDR;
            goto out;
        }
        for (size_t i = 0; i < rn; i++) {
            if (!byte_in(b, &r[i], i + 1 < rn)) {
                st = DM_I2C_STRETCH;
                goto out;
            }
        }
    }
out:
    stop(b);
    return st;
}
