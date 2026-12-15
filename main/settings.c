#include "settings.h"

#include "esp_log.h"
#include "nvs.h"
#include "nvs_flash.h"

static const char *TAG = "settings";
#define NS "dm"

void settings_init(void)
{
    esp_err_t err = nvs_flash_init();
    if (err == ESP_ERR_NVS_NO_FREE_PAGES || err == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        /* The nvs partition left over from stock / another layout — erase only the NVS partition, nothing else. */
        ESP_LOGW(TAG, "NVS incompatible (%s), erasing the nvs partition", esp_err_to_name(err));
        ESP_ERROR_CHECK(nvs_flash_erase());
        err = nvs_flash_init();
    }
    ESP_ERROR_CHECK(err);
}

int32_t settings_get_i32(const char *key, int32_t def)
{
    nvs_handle_t h;
    int32_t v = def;
    if (nvs_open(NS, NVS_READONLY, &h) == ESP_OK) {
        if (nvs_get_i32(h, key, &v) != ESP_OK) {
            v = def;
        }
        nvs_close(h);
    }
    return v;
}

void settings_set_i32(const char *key, int32_t value)
{
    nvs_handle_t h;
    if (nvs_open(NS, NVS_READWRITE, &h) != ESP_OK) {
        return;
    }
    if (nvs_set_i32(h, key, value) == ESP_OK) {
        nvs_commit(h);
        ESP_LOGI(TAG, "%s = %ld", key, (long)value);
    }
    nvs_close(h);
}

void settings_load(dm_settings_t *out)
{
    dm_settings_defaults(out);
    out->grove = settings_get_i32("grove", out->grove) != 0;
    out->baud = (uint32_t)settings_get_i32("baud", (int32_t)out->baud);
    out->power_view = (uint8_t)settings_get_i32("pview", out->power_view);
    out->backlight = (uint8_t)settings_get_i32("bl", out->backlight);
    out->port_mode = (uint8_t)settings_get_i32("pmode", out->port_mode);
    out->i2c_role = (uint8_t)settings_get_i32("i2crole", out->i2c_role);
    out->pullups = settings_get_i32("pullup", out->pullups) != 0;
    out->saver_min = (uint8_t)settings_get_i32("saver", out->saver_min);
    out->back_leds = settings_get_i32("backleds", out->back_leds) != 0;
    out->rotation = (uint8_t)settings_get_i32("rot", out->rotation);
    out->boot_screen = (uint8_t)settings_get_i32("boot", out->boot_screen);
    out->last_page = (uint8_t)settings_get_i32("lastpg", out->last_page);
    out->wheel_invert = settings_get_i32("winv", out->wheel_invert) != 0;
    if (dm_settings_sanitize(out)) {
        ESP_LOGW(TAG, "invalid stored settings replaced by defaults");
    }
}

/* One open + one commit for all fields: a single flash write cycle instead of four, and the
 * set is stored together. */
void settings_save(const dm_settings_t *s)
{
    nvs_handle_t h;
    if (nvs_open(NS, NVS_READWRITE, &h) != ESP_OK) {
        return;
    }
    bool ok = nvs_set_i32(h, "grove", s->grove) == ESP_OK && nvs_set_i32(h, "baud", (int32_t)s->baud) == ESP_OK &&
              nvs_set_i32(h, "pview", s->power_view) == ESP_OK && nvs_set_i32(h, "bl", s->backlight) == ESP_OK &&
              nvs_set_i32(h, "pmode", s->port_mode) == ESP_OK && nvs_set_i32(h, "i2crole", s->i2c_role) == ESP_OK &&
              nvs_set_i32(h, "pullup", s->pullups) == ESP_OK && nvs_set_i32(h, "saver", s->saver_min) == ESP_OK &&
              nvs_set_i32(h, "backleds", s->back_leds) == ESP_OK && nvs_set_i32(h, "rot", s->rotation) == ESP_OK &&
              nvs_set_i32(h, "boot", s->boot_screen) == ESP_OK && nvs_set_i32(h, "lastpg", s->last_page) == ESP_OK &&
              nvs_set_i32(h, "winv", s->wheel_invert) == ESP_OK &&
              nvs_commit(h) == ESP_OK;
    nvs_close(h);
    ESP_LOGI(TAG, "settings %s: %s, %lu Bd, view %u, backlight %u %%, port mode %u / role %u", ok ? "saved" : "NOT saved",
             s->grove ? "Grove" : "XIAO", (unsigned long)s->baud, s->power_view, s->backlight, s->port_mode,
             s->i2c_role);
}
