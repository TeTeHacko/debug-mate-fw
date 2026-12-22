#include "dm_remote.h"

#include <string.h>

bool dm_remote_direction_ok(uint8_t request, uint16_t value, bool in)
{
    switch (request) {
    case DM_REQ_OTA:
        return in ? (value <= 3 && value != 1) || value == 5 : value == 1 || value == 4;
    case DM_REQ_SET_TARGET:
    case DM_REQ_SET_BAUD:
    case DM_REQ_RESET_STATS:
    case DM_REQ_BOOTLOADER:
    case DM_REQ_PATTERN:
    case DM_REQ_SET_CORNER:
    case DM_REQ_SET_VIEW:
    case DM_REQ_EMU:
    case DM_REQ_IO_OUT:
    case DM_REQ_I2C:
    case DM_REQ_UART_TX:
    case DM_REQ_COMP:
    case DM_REQ_INPUT:
    case DM_REQ_LOOPBACK:
    case DM_REQ_CLIENT:
        return !in;
    case DM_REQ_GET_STATUS:
    case DM_REQ_PORT:
    case DM_REQ_PULLUP:
    case DM_REQ_GET_MONITOR:
    case DM_REQ_GET_CORNER:
    case DM_REQ_GET_SAMPLER:
    case DM_REQ_INA_READ:
    case DM_REQ_TARGET:
    case DM_REQ_LA:
    case DM_REQ_LA_READ:
    case DM_REQ_COREDUMP:
    case DM_REQ_COREDUMP_READ:
    case DM_REQ_DIAG:
    case DM_REQ_PORT_LIVE:
    case DM_REQ_I2C_RESULT:
    case DM_REQ_PINS:
    case DM_REQ_HEAP:
    case DM_REQ_AUTOBAUD:
    case DM_REQ_LOG:
    case DM_REQ_SCREENSHOT:
    case DM_REQ_SCREEN_READ:
    case DM_REQ_STATS:
    case DM_REQ_CHART:
    case DM_REQ_BACKLIGHT:
    case DM_REQ_DARK:
    case DM_REQ_PREFS:
    case DM_REQ_STREAM:
    case DM_REQ_GET_VIEW:
    case DM_REQ_GET_VERSION:
        return in;
    default:
        return false;
    }
}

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

void dm_view_pack(const dm_view_state_t *v, uint8_t out[DM_VIEW_SIZE])
{
    out[0] = DM_VIEW_VERSION;
    out[1] = v->page;
    out[2] = v->subview;
    out[3] = v->param;
    out[4] = v->flags;
    out[5] = (uint8_t)(DM_VIEW_OPT_EXT | (v->uart_ts ? DM_VIEW_OPT_UART_TS : 0) |
                       (v->disp_inside ? DM_VIEW_OPT_DISP_INSIDE : 0));
    out[6] = v->power_view;
    out[7] = 0;
}

void dm_prefs_pack(const dm_prefs_t *p, uint8_t out[DM_PREFS_SIZE])
{
    out[0] = p->saver_minutes;
    out[1] = p->back_leds;
    out[2] = p->dimmed;
    out[3] = p->rotation;
    out[4] = p->boot_screen;
    out[5] = p->wheel_inverted;
    out[6] = p->uart_ts;
    out[7] = p->disp_inside;
}

void dm_autobaud_status_pack(const dm_autobaud_status_t *a, uint8_t out[DM_AUTOBAUD_SIZE])
{
    uint8_t *p = out;
    *p++ = a->state;
    p = put_u32(p, a->measured_Bd);
    p = put_u32(p, a->shortest_pulse_25ns);
    p = put_u32(p, a->bit_time_16x25ns);
    put_u32(p, a->pulses);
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
