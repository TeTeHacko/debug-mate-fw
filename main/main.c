/*
 * debug-mate-fw — entry point.
 *
 * HARD RULE: the I²C EEPROM 0x50 (factory calibration) is READ-ONLY. No code
 * in this firmware may ever write to it.
 */
#include "display.h"
#include "esp_app_desc.h"
#include "esp_log.h"
#include "esp_psram.h"
#include "input.h"
#include "leds.h"
#include "power.h"
#include "remote.h"
#include "settings.h"
#include "stream.h"
#include "usb.h"
#include "bridge.h"
#include "dispview.h"
#include "coredump.h"
#include "ota.h"
#include "port.h"
#include "dap_usb.h"
#include "target.h"
#include "ui.h"

static const char *TAG = "debug-mate";

void app_main(void)
{
    const esp_app_desc_t *app = esp_app_get_description();
    ESP_LOGI(TAG, "debug-mate-fw %s (IDF %s), PSRAM %u KB", app->version, app->idf_ver,
             (unsigned)(esp_psram_get_size() / 1024));

    ota_start(); /* first: the health flags of the running image (dm_health) are set by the tasks below */
    settings_init();
    leds_init();
    stream_start();
    power_start();
    display_init();
    /* Everything USB callbacks and vendor requests use exists before TinyUSB enumerates. */
    dap_start();
    bridge_init();
    dispview_init();
    port_init();
    target_init();
    coredump_start();
    usb_init();
    ui_start(input_start()); /* → bridge_start(): UART driver + CDC (needs TinyUSB installed) */
    remote_init();
    target_start();
}
