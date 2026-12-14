#include "dm_remote.h"

#include <string.h>

static uint8_t *put_u32(uint8_t *p, uint32_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
    p[2] = (uint8_t)(v >> 16);
    p[3] = (uint8_t)(v >> 24);
    return p + 4;
}

static uint8_t *put_f32(uint8_t *p, float f)
{
    uint32_t v;
    memcpy(&v, &f, sizeof v);
    return put_u32(p, v);
}

void dm_status_pack(const dm_status_t *s, uint8_t out[DM_STATUS_SIZE])
{
    uint8_t *p = out;
    *p++ = DM_REMOTE_VERSION;
    *p++ = s->target;
    *p++ = s->range;
    *p++ = s->flags;
    p = put_u32(p, s->baud);
    p = put_f32(p, s->voltage_V);
    p = put_f32(p, s->current_A);
    p = put_f32(p, s->power_W);
    p = put_f32(p, s->charge_Ah);
    p = put_f32(p, s->energy_Wh);
    p = put_u32(p, s->elapsed_s);
    p = put_u32(p, s->uart_rx);
    p = put_u32(p, s->uart_tx);
    p = put_u32(p, s->uptime_ms);
    *p = s->backlight;
}

void dm_sampler_status_pack(const dm_sampler_status_t *s, uint8_t out[DM_SAMPLER_STATUS_SIZE])
{
    uint8_t *p = out;
    p = put_u32(p, s->sample_rate);
    p = put_u32(p, s->alert_rate);
    p = put_u32(p, s->i2c_errors);
    p = put_u32(p, s->range_switches);
    p = put_u32(p, s->blanked);
    p = put_f32(p, s->win_min_A);
    p = put_f32(p, s->win_max_A);
    p = put_u32(p, s->stream_frames);
    p = put_u32(p, s->stream_dropped);
    p = put_u32(p, s->lcd_flushes);
    put_u32(p, s->lcd_pixels);
}

bool dm_remote_baud(uint16_t wValue, uint16_t wIndex, uint32_t *baud)
{
    uint32_t b = (uint32_t)wValue | ((uint32_t)wIndex << 16);
    if (b == 0 || b > 5000000u) {
        return false;
    }
    *baud = b;
    return true;
}
