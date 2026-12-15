#include "dm_settings.h"

#include "dm_saver.h"
#include "dm_ui.h"

void dm_settings_defaults(dm_settings_t *s)
{
    *s = (dm_settings_t){.grove = true, .baud = 9600, .power_view = 0, .backlight = DM_BACKLIGHT_MAX,
                           .saver_min = DM_SAVER_DEFAULT_MIN, .back_leds = true, .rotation = 0,
                           .boot_screen = 0, .last_page = 0, .wheel_invert = false};
}

bool dm_settings_sanitize(dm_settings_t *s)
{
    dm_settings_t d;
    dm_settings_defaults(&d);
    bool fixed = false;
    if (s->baud < DM_SETTINGS_BAUD_MIN || s->baud > DM_SETTINGS_BAUD_MAX) {
        s->baud = d.baud;
        fixed = true;
    }
    if (s->power_view >= DM_POWER_VIEWS) {
        s->power_view = d.power_view;
        fixed = true;
    }
    if (s->backlight < DM_BACKLIGHT_MIN || s->backlight > DM_BACKLIGHT_MAX) {
        s->backlight = d.backlight;
        fixed = true;
    } else if (s->backlight != dm_backlight_round(s->backlight)) {
        s->backlight = dm_backlight_round(s->backlight); /* an older remote value */
        fixed = true;
    }
    if (s->port_mode >= DM_PORT_MODES || s->i2c_role >= DM_I2C_ROLES) {
        s->port_mode = DM_PORT_UART;
        s->i2c_role = DM_I2C_MASTER;
        fixed = true;
    }
    if (s->i2c_role == DM_I2C_DEVICE || (s->i2c_role == DM_I2C_MASTER && !s->grove)) {
        s->i2c_role = DM_I2C_SNIFF; /* what drives the XIAO port is never restored at boot */
        fixed = true;
    }
    dm_port_mode_t m = (dm_port_mode_t)s->port_mode;
    dm_io_type_t io = DM_IO_LEVELS;
    dm_i2c_role_t r = (dm_i2c_role_t)s->i2c_role;
    if (dm_port_normalize(s->grove, &m, &io, &r)) {
        s->port_mode = (uint8_t)m;
        s->i2c_role = (uint8_t)r;
        fixed = true;
    }
    if (s->pullups && (s->grove || s->port_mode == DM_PORT_UART)) {
        s->pullups = false; /* only the XIAO port in I2C / IO has them */
        fixed = true;
    }
    if (!dm_saver_minutes_valid(s->saver_min)) {
        s->saver_min = d.saver_min;
        fixed = true;
    }
    if (s->rotation > 1) {
        s->rotation = d.rotation;
        fixed = true;
    }
    if (s->boot_screen > 3) {
        s->boot_screen = d.boot_screen;
        fixed = true;
    }
    if (s->last_page > 3) {
        s->last_page = d.last_page;
        fixed = true;
    }
    return fixed;
}

bool dm_settings_equal(const dm_settings_t *a, const dm_settings_t *b)
{
    return a->grove == b->grove && a->baud == b->baud && a->power_view == b->power_view &&
           a->backlight == b->backlight && a->port_mode == b->port_mode && a->i2c_role == b->i2c_role &&
           a->pullups == b->pullups && a->saver_min == b->saver_min && a->back_leds == b->back_leds && a->rotation == b->rotation &&
           a->boot_screen == b->boot_screen && a->last_page == b->last_page && a->wheel_invert == b->wheel_invert;
}

void dm_settings_saver_init(dm_settings_saver_t *sv, const dm_settings_t *loaded)
{
    sv->saved = *loaded;
    sv->pending = *loaded;
    sv->dirty = false;
    sv->changed_ms = 0;
}

bool dm_settings_saver_update(dm_settings_saver_t *sv, const dm_settings_t *current, uint32_t now_ms)
{
    if (!dm_settings_equal(current, &sv->pending)) {
        sv->pending = *current;
        sv->changed_ms = now_ms;
        sv->dirty = !dm_settings_equal(current, &sv->saved);
        return false;
    }
    return sv->dirty && (uint32_t)(now_ms - sv->changed_ms) >= DM_SETTINGS_SAVE_DELAY_MS;
}

void dm_settings_saver_saved(dm_settings_saver_t *sv)
{
    sv->saved = sv->pending;
    sv->dirty = false;
}

int dm_panel_gap(int ram, int visible, int gap, bool flip)
{
    return flip ? ram - visible - gap : gap;
}

uint32_t dm_backlight_duty(unsigned percent, uint32_t max_duty)
{
    if (percent < DM_BACKLIGHT_MIN) {
        percent = DM_BACKLIGHT_MIN;
    } else if (percent > DM_BACKLIGHT_MAX) {
        percent = DM_BACKLIGHT_MAX;
    }
    uint64_t d = ((uint64_t)max_duty * percent * percent + 5000) / 10000;
    return d ? (uint32_t)d : 1;
}

uint8_t dm_backlight_round(unsigned percent)
{
    if (percent > 1000) {
        percent = 1000; /* no overflow below, any large value is the maximum */
    }
    unsigned r = (percent + DM_BACKLIGHT_STEP / 2) / DM_BACKLIGHT_STEP * DM_BACKLIGHT_STEP;
    return (uint8_t)(r < DM_BACKLIGHT_MIN ? DM_BACKLIGHT_MIN : r > DM_BACKLIGHT_MAX ? DM_BACKLIGHT_MAX : r);
}
