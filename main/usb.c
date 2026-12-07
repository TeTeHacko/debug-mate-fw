/*
 * USB composite: CDC-ACM (bridge to the target) + vendor bulk CMSIS-DAP v2.
 *
 * IN endpoints: CDC notif 0x81 + CDC data 0x82 + DAP 0x83 + sample stream 0x84 = all 4 data
 * IN FIFOs of the S3. The stream interface is a second vendor interface (TinyUSB vendor index 1). The DAP interface has "CMSIS-DAP" in its name — that is how
 * OpenOCD and its udev rule (uaccess) find it. Serial number = MAC (esp_tinyusb
 * fills it in after NULL), vendor control requests on EP0 are served by remote.c.
 */
#include "usb.h"

#include "tinyusb.h"
#include "tinyusb_default_config.h"
#include "tusb.h"

enum { ITF_CDC = 0, ITF_CDC_DATA, ITF_DAP, ITF_STREAM, ITF_TOTAL };

#define EP_CDC_NOTIF 0x81
#define EP_CDC_OUT 0x02
#define EP_CDC_IN 0x82
#define EP_DAP_OUT 0x03
#define EP_DAP_IN 0x83
#define EP_STREAM_OUT 0x04 /* firmware updates (ota.c) */
#define EP_STREAM_IN 0x84

enum { STR_LANG = 0, STR_MANUF, STR_PRODUCT, STR_SERIAL, STR_CDC, STR_DAP, STR_STREAM, STR_COUNT };

static const tusb_desc_device_t k_device = {
    .bLength = sizeof(tusb_desc_device_t),
    .bDescriptorType = TUSB_DESC_DEVICE,
    .bcdUSB = 0x0210,
    .bDeviceClass = TUSB_CLASS_MISC, /* IAD composite (required by esp_tinyusb) */
    .bDeviceSubClass = MISC_SUBCLASS_COMMON,
    .bDeviceProtocol = MISC_PROTOCOL_IAD,
    .bMaxPacketSize0 = CFG_TUD_ENDPOINT0_SIZE,
    .idVendor = 0x303A,
    .idProduct = 0x8440, /* allocated by Espressif: espressif/usb-pids, "TeTeHacko - XIAO Debug Mate open firmware" */
    .bcdDevice = 0x0100,
    .iManufacturer = STR_MANUF,
    .iProduct = STR_PRODUCT,
    .iSerialNumber = STR_SERIAL,
    .bNumConfigurations = 1,
};

#define CFG_LEN (TUD_CONFIG_DESC_LEN + TUD_CDC_DESC_LEN + 2 * TUD_VENDOR_DESC_LEN)

static const uint8_t k_config[] = {
    TUD_CONFIG_DESCRIPTOR(1, ITF_TOTAL, 0, CFG_LEN, 0, 100),
    TUD_CDC_DESCRIPTOR(ITF_CDC, STR_CDC, EP_CDC_NOTIF, 8, EP_CDC_OUT, EP_CDC_IN, 64),
    TUD_VENDOR_DESCRIPTOR(ITF_DAP, STR_DAP, EP_DAP_OUT, EP_DAP_IN, 64),
    TUD_VENDOR_DESCRIPTOR(ITF_STREAM, STR_STREAM, EP_STREAM_OUT, EP_STREAM_IN, 64),
};

/* The array must be writable: esp_tinyusb fills in the serial number (MAC) after NULL. */
static const char *s_strings[STR_COUNT] = {
    [STR_LANG] = (const char[]){0x09, 0x04},
    [STR_MANUF] = "tth",
    [STR_PRODUCT] = "XIAO Debug Mate CMSIS-DAP",
    [STR_SERIAL] = NULL,
    [STR_CDC] = "Debug Mate UART",
    [STR_DAP] = "XIAO Debug Mate CMSIS-DAP",
    [STR_STREAM] = "Debug Mate Sample Stream",
};

void usb_init(void)
{
    tinyusb_config_t cfg = TINYUSB_DEFAULT_CONFIG();
    /* Core split (measured with a 64 KB SWD read @ 4 MHz):
     *  - TinyUSB and the DAP task must run on DIFFERENT cores, so USB transfers overlap with
     *    SWD bit-banging (both on core 0: ~55 KiB/s instead of ~140);
     *  - the INA228 sampler shares core 1 with TinyUSB but at a LOWER priority — USB must never wait
     *    for it (sampler above TinyUSB: ~50 KiB/s). It blocks between the INA228's conversions and
     *    is busy ~65 % of core 1 (polled I²C reads, power.c); SWD still ~140 KiB/s (2026-12-07).
     * Layout: core 0 = DAP (10), I2C emulator (6), LVGL + port sampler (4), OTA (3), port (3);
     * core 1 = TinyUSB (7), INA228 sampler (6, its ALERT interrupt there too), stream (5).
     * Unpinned: uart2usb (7; 921600 Bd costs the sampler ~1 %), UI (3). Measured 2026-12-07. */
    cfg.task.xCoreID = 1;
    cfg.task.priority = 7;
    cfg.descriptor.device = &k_device;
    cfg.descriptor.full_speed_config = k_config;
    cfg.descriptor.string = s_strings;
    cfg.descriptor.string_count = STR_COUNT;
    ESP_ERROR_CHECK(tinyusb_driver_install(&cfg));
}
