/*
 * Remote control via USB vendor control requests (protocol: dm_core/dm_remote.h,
 * host tool tools/dmctl.py). Runs in the TinyUSB task — short operations only, nothing blocks.
 */
#include <string.h>

#include "bridge.h"
#include "dm_client.h"
#include "dm_pcbar.h"
#include "dm_remote.h"
#include "dm_settings.h"
#include "esp_app_desc.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "power.h"
#include "remote.h"
#include "ina228.h"
#include "coredump.h"
#include "bootarea.h"
#include "ota.h"
#include "stream.h"
#include "esp_system.h"
#include "port.h"
#include "target.h"
#include "dark.h"
#include "saver.h"
#include "display.h"
#include "ui.h"
#include "usb.h"
#include "tusb.h"

static const char *TAG = "remote";

/*
 * Called from app_main. remote.c otherwise contains only the strong version of a weak TinyUSB callback that
 * nothing references — the linker would not pull the object from libmain.a and the weak version from usbd.c would remain
 * (all requests STALL; verified on HW and in `nm`). Even `-u` is not enough, the weak definition already exists.
 */
void remote_init(void)
{
    ESP_LOGI(TAG, "vendor control requests active (tools/dmctl.py)");
}

static uint8_t s_buf[512];

static bool reply(uint8_t rhport, tusb_control_request_t const *req, const void *data, size_t len)
{
    len = len < req->wLength ? len : req->wLength;
    len = len < sizeof s_buf ? len : sizeof s_buf;
    if (data != s_buf) {
        memcpy(s_buf, data, len);
    }
    return tud_control_xfer(rhport, req, s_buf, (uint16_t)len);
}

static void fill_status(dm_status_t *st)
{
    power_snapshot_t p;
    power_get(&p);
    bridge_stats_t b;
    bridge_get_stats(&b);
    *st = (dm_status_t){
        .target = bridge_get_grove() ? 1 : 0,
        .range = (uint8_t)p.range,
        .flags = (uint8_t)((p.ina_ok ? DM_STATUS_FLAG_INA_OK : 0) | (p.calib_ok ? DM_STATUS_FLAG_CALIB_OK : 0) |
                           (b.usb_connected ? DM_STATUS_FLAG_USB_OPEN : 0) |
                           (power_get_comp_mode() == DM_COMP_RAW ? DM_STATUS_FLAG_RAW : 0) |
                           DM_STATUS_FLAG_LOOPBACK_KNOWN | (bridge_loopback() ? DM_STATUS_FLAG_LOOPBACK : 0)),
        .baud = bridge_get_baud(),
        .voltage_V = (float)p.voltage_V,
        .current_A = (float)p.current_A,
        .power_W = (float)p.power_W,
        .charge_Ah = (float)p.stats.charge_Ah,
        .energy_Wh = (float)p.stats.energy_Wh,
        .elapsed_s = dm_stats_elapsed_s(&p.stats, p.now_us),
        .uart_rx = b.rx_bytes,
        .uart_tx = b.tx_bytes,
        .uptime_ms = (uint32_t)(esp_timer_get_time() / 1000),
        .backlight = (uint8_t)display_get_brightness(),
    };
}

/* What the PC did lately, by activity (the menu's PC status line, dm_pcbar.h). Written by the
 * TinyUSB task, read by the UI task: whole 32-bit words. */
static dm_pcact_t s_pcact;

uint32_t remote_activities(void)
{
    return dm_pcact_recent(&s_pcact, (uint32_t)(esp_timer_get_time() / 1000));
}

/* The last client hello (DM_REQ_CLIENT, dm_client.h). Written by the TinyUSB task, read by the UI. */
static dm_client_t s_client;

dm_client_kind_t remote_client(void)
{
    return dm_client_current(&s_client, (uint32_t)(esp_timer_get_time() / 1000));
}

/* TinyUSB calls this for all vendor requests (weak symbol in usbd.c). */
bool tud_vendor_control_xfer_cb(uint8_t rhport, uint8_t stage, tusb_control_request_t const *req)
{
    if (stage == CONTROL_STAGE_SETUP) {
        dm_pcact_note(&s_pcact, dm_pcact_classify(req->bRequest, req->wValue),
                      (uint32_t)(esp_timer_get_time() / 1000));
    }
    if (stage == CONTROL_STAGE_DATA && req->bRequest == DM_REQ_UART_TX &&
        req->bmRequestType_bit.direction == TUSB_DIR_OUT) {
        bridge_write(s_buf, req->wLength); /* the OUT data received into s_buf in the SETUP stage */
        return true;
    }
    if (stage == CONTROL_STAGE_DATA && req->bRequest == DM_REQ_EMU && req->bmRequestType_bit.direction == TUSB_DIR_OUT) {
        uint32_t t;
        float v[4];
        memcpy(&t, s_buf + 2, 4);
        memcpy(v, s_buf + 6, sizeof v);
        port_emu_set(s_buf[0], s_buf[1], t, v);
        return true;
    }
    if (stage == CONTROL_STAGE_DATA && req->bRequest == DM_REQ_I2C && req->bmRequestType_bit.direction == TUSB_DIR_OUT) {
        return port_i2c_request(s_buf[0], s_buf + 2, req->wLength - 2u, s_buf[1]);
    }
    if (stage == CONTROL_STAGE_DATA && req->bRequest == DM_REQ_OTA && req->bmRequestType_bit.direction == TUSB_DIR_OUT) {
        uint32_t size;
        memcpy(&size, s_buf, 4);
        if (req->wValue == 4) { /* a boot area update: "<IBxxxI" size, target, cut_at */
            uint32_t cut_at;
            memcpy(&cut_at, s_buf + 8, 4);
            uint8_t target = s_buf[4];
            if ((target != DM_OTA_T_BOOTLOADER && target != DM_OTA_T_TABLE) || cut_at > 3 ||
                (cut_at && req->wIndex != 0xC0DE)) { /* the test hook is for the bench only */
                return false;
            }
            return ota_begin_target((dm_ota_target_t)target, size, cut_at);
        }
        return ota_begin(size);
    }
    if (stage != CONTROL_STAGE_SETUP) {
        return true; /* DATA/ACK stage: nothing more to do */
    }
    if (req->bmRequestType_bit.recipient != TUSB_REQ_RCPT_DEVICE) {
        return false;
    }
    switch (req->bRequest) {
    case DM_REQ_GET_STATUS: {
        dm_status_t st;
        fill_status(&st);
        dm_status_pack(&st, s_buf);
        return reply(rhport, req, s_buf, DM_STATUS_SIZE);
    }
    case DM_REQ_SET_TARGET: {
        bool grove;
        dm_port_mode_t mode;
        dm_io_type_t io;
        dm_i2c_role_t role;
        port_get(&grove, &mode, &io, &role);
        port_set(req->wValue != 0, mode, io, role); /* the mode falls back if the port does not allow it */
        ESP_LOGI(TAG, "target %s", req->wValue ? "Grove" : "XIAO");
        return tud_control_status(rhport, req);
    }
    case DM_REQ_PORT: {
        bool grove;
        dm_port_mode_t mode;
        dm_io_type_t io;
        dm_i2c_role_t role;
        if (req->wValue != 0xFFFF) {
            port_get(&grove, &mode, &io, &role);
            port_set(grove, (dm_port_mode_t)(req->wValue % DM_PORT_MODES), (dm_io_type_t)((req->wIndex & 0xFF) % DM_IO_TYPES),
                     (dm_i2c_role_t)((req->wIndex >> 8) % DM_I2C_ROLES));
        }
        port_get(&grove, &mode, &io, &role);
        s_buf[0] = (uint8_t)mode;
        s_buf[1] = (uint8_t)io;
        s_buf[2] = grove;
        s_buf[3] = (uint8_t)role;
        s_buf[4] = port_get_pullups();
        return reply(rhport, req, s_buf, 5);
    }
    case DM_REQ_PULLUP:
        if (req->wValue != 0xFFFF) {
            port_set_pullups(req->wValue != 0);
        }
        s_buf[0] = port_get_pullups();
        return reply(rhport, req, s_buf, 1);
    case DM_REQ_SET_BAUD: {
        uint32_t baud;
        if (!dm_remote_baud(req->wValue, req->wIndex, &baud)) {
            return false; /* STALL */
        }
        bridge_set_baud(baud);
        return tud_control_status(rhport, req);
    }
    case DM_REQ_RESET_STATS:
        power_reset_stats();
        return tud_control_status(rhport, req);
    case DM_REQ_BOOTLOADER:
        tud_control_status(rhport, req);
        bridge_reboot_to_rom(); /* own task, the ACK gets out in time */
        return true;
    case DM_REQ_GET_MONITOR: {
        size_t n = bridge_monitor_tail((char *)s_buf, sizeof s_buf);
        return reply(rhport, req, s_buf, n);
    }
    case DM_REQ_PATTERN:
        ui_request_pattern(req->wValue, req->wIndex);
        return tud_control_status(rhport, req);
    case DM_REQ_SET_CORNER:
        ui_request_corner(req->wValue);
        return tud_control_status(rhport, req);
    case DM_REQ_GET_CORNER: {
        int r = ui_get_corner_radius();
        uint8_t v[2] = {(uint8_t)r, (uint8_t)(r >> 8)};
        return reply(rhport, req, v, sizeof v);
    }
    case DM_REQ_GET_SAMPLER: {
        power_snapshot_t p;
        power_get(&p);
        dm_sampler_status_t s = {p.sample_rate, p.alert_rate, p.i2c_errors, p.range_switches, p.blanked,
                                 (float)p.win_min_A, (float)p.win_max_A, 0, 0, 0, 0};
        stream_counters(&s.stream_frames, &s.stream_dropped);
        display_flush_counters(&s.lcd_flushes, &s.lcd_pixels);
        dm_sampler_status_pack(&s, s_buf);
        return reply(rhport, req, s_buf, DM_SAMPLER_STATUS_SIZE);
    }
    case DM_REQ_INA_READ: {
        uint8_t v[3];
        size_t n = req->wLength < 3 ? req->wLength : 3;
        if (ina228_read_raw((uint8_t)req->wValue, v, n) != ESP_OK) {
            return false; /* STALL */
        }
        return reply(rhport, req, v, n);
    }
    case DM_REQ_SET_VIEW:
        ui_request_view(req->wValue, req->wIndex == 0xFFFF ? -1 : req->wIndex);
        return tud_control_status(rhport, req);
    case DM_REQ_TARGET: {
        if (req->wValue == 1) {
            target_request_probe();
        }
        target_info_t t;
        target_get(&t);
        static const char *const st[] = {"idle", "probing", "done", "busy"};
        int n = snprintf((char *)s_buf, sizeof s_buf,
                         "state=%s\npresent=%d\nswd=%d\nidcode=%08lx\ncpuid=%08lx\ndeviceid=%08lx%08lx\n"
                         "chip=%s\nfirmware=%s\nbootloader=%s\nuart_chip=%s\nuart_firmware=%s\n"
                         "uart_bootloader=%s\nprobe_ms=%lu\n",
                         st[t.state & 3], t.present, t.swd, (unsigned long)t.idcode, (unsigned long)t.cpuid,
                         (unsigned long)t.deviceid[1], (unsigned long)t.deviceid[0], t.chip, t.firmware, t.bootloader,
                         t.uart_chip, t.uart_firmware, t.uart_bootloader, (unsigned long)t.probe_ms);
        return reply(rhport, req, s_buf, n < (int)sizeof s_buf ? (size_t)n : sizeof s_buf - 1);
    }
    case DM_REQ_EMU:
        if (req->wLength != 22) {
            return false;
        }
        return tud_control_xfer(rhport, req, s_buf, 22);
    case DM_REQ_LA: {
        port_la_host();
        if (req->wValue == 1 &&
            !port_la_arm(req->wIndex & 0xFF, (size_t)(req->wIndex >> 8) * 16384u)) {
            return false;
        }
        port_la_status_t st;
        port_la_status(&st);
        s_buf[0] = st.state;
        s_buf[1] = st.trigger;
        memcpy(s_buf + 2, &st.len, 4);
        memcpy(s_buf + 6, &st.trig, 4);
        memcpy(s_buf + 10, &st.rate_hz, 4);
        memcpy(s_buf + 14, &st.block, 4);
        memcpy(s_buf + 18, &st.cap, 4);
        memcpy(s_buf + 22, &st.seq, 4);
        s_buf[26] = st.sampler; /* port_sampler_t: 2 = failed (older firmware: 26 bytes) */
        return reply(rhport, req, s_buf, 27);
    }
    case DM_REQ_LA_READ: {
        static uint8_t chunk[4096];
        port_la_host();
        size_t n = port_la_read((uint32_t)req->wValue | (uint32_t)req->wIndex << 16, chunk,
                                req->wLength < sizeof chunk ? req->wLength : sizeof chunk);
        if (n == 0) {
            return false;
        }
        return tud_control_xfer(rhport, req, chunk, (uint16_t)n);
    }
    case DM_REQ_OTA:
        if (req->bmRequestType_bit.direction == TUSB_DIR_OUT) {
            if (!((req->wValue == 1 && req->wLength == 4) || (req->wValue == 4 && req->wLength == 12))) {
                return false;
            }
            return tud_control_xfer(rhport, req, s_buf, req->wLength); /* begin(size) in the DATA stage */
        }
        if (req->wValue == 5) { /* the boot area: bootloader generation / hash, partition table MD5 */
            return reply(rhport, req, s_buf, bootarea_info(s_buf));
        }
        if ((req->wValue == 2 && !ota_finish())) {
            return false;
        }
        if (req->wValue == 3) {
            ota_abort();
        }
        return reply(rhport, req, s_buf, ota_status(s_buf));
    case DM_REQ_COREDUMP:
        if (req->wValue == 1) {
            coredump_erase();
        } else if (req->wValue == 2 && req->wIndex == 0xC0DE) {
            coredump_crash_test();
        }
        return reply(rhport, req, s_buf, coredump_info((char *)s_buf, sizeof s_buf));
    case DM_REQ_COREDUMP_READ: {
        static uint8_t chunk[4096];
        size_t n = coredump_read((uint32_t)req->wValue | (uint32_t)req->wIndex << 16, chunk,
                                 req->wLength < sizeof chunk ? req->wLength : sizeof chunk);
        if (n == 0) {
            return false;
        }
        return tud_control_xfer(rhport, req, chunk, (uint16_t)n);
    }
    case DM_REQ_DIAG: {
        uint32_t d[2] = {usb_watch_restarted() ? DM_RESET_USB_STALL : (uint32_t)esp_reset_reason(), port_breadcrumb};
        memcpy(s_buf, d, sizeof d);
        return reply(rhport, req, s_buf, sizeof d);
    }
    case DM_REQ_IO_OUT:
        port_io_out(req->wValue != 0);
        return tud_control_status(rhport, req);
    case DM_REQ_PORT_LIVE: {
        size_t n = port_live_text((char *)s_buf, sizeof s_buf);
        return reply(rhport, req, s_buf, n);
    }
    case DM_REQ_I2C_RESULT: {
        size_t n = port_i2c_result(s_buf, sizeof s_buf);
        return reply(rhport, req, s_buf, n);
    }
    case DM_REQ_I2C:
        if (req->wLength < 2 || req->wLength > 2 + PORT_I2C_MAX) {
            return false;
        }
        return tud_control_xfer(rhport, req, s_buf, req->wLength); /* run in the DATA stage */
    case DM_REQ_PINS: {
        if (req->wValue == 1) {
            target_request_pins();
        }
        dm_nrf_pin_t pins[DM_NRF_PINS];
        uint32_t age = 0;
        size_t n = 0;
        if (target_get_pins(pins, &age)) {
            n = (size_t)snprintf((char *)s_buf, sizeof s_buf, "age_ms=%lu\n", (unsigned long)age);
            n += dm_nrfpins_text(pins, (char *)s_buf + n, sizeof s_buf - n);
        }
        return reply(rhport, req, s_buf, n);
    }
    case DM_REQ_UART_TX:
        if (req->wLength == 0 || req->wLength > DM_UART_TX_MAX || req->wLength > sizeof s_buf) {
            return false;
        }
        return tud_control_xfer(rhport, req, s_buf, req->wLength); /* sent in the DATA stage above */
    case DM_REQ_HEAP: {
        uint32_t h[4] = {(uint32_t)heap_caps_get_free_size(MALLOC_CAP_INTERNAL),
                         (uint32_t)heap_caps_get_largest_free_block(MALLOC_CAP_INTERNAL),
                         (uint32_t)heap_caps_get_minimum_free_size(MALLOC_CAP_INTERNAL),
                         (uint32_t)heap_caps_get_free_size(MALLOC_CAP_SPIRAM)};
        return reply(rhport, req, h, sizeof h); /* the S3 is little endian */
    }
    case DM_REQ_AUTOBAUD: {
        if (req->wValue == 1) {
            bridge_autobaud_start();
        }
        uint32_t measured, raw[3];
        uint8_t v[17];
        v[0] = (uint8_t)bridge_autobaud_state(&measured, raw);
        memcpy(v + 1, &measured, 4);
        memcpy(v + 5, raw, sizeof raw);
        return reply(rhport, req, v, sizeof v);
    }
    case DM_REQ_LOG: {
        static dm_sb_line_t l;
        uint32_t seq;
        if (!bridge_log_line((uint32_t)req->wValue | (uint32_t)req->wIndex << 16, &l, &seq)) {
            return false; /* STALL: past the oldest line */
        }
        memcpy(s_buf, &seq, 4);
        memcpy(s_buf + 4, &l.t_ms, 4);
        s_buf[8] = l.flags;
        s_buf[9] = l.len;
        memcpy(s_buf + 10, l.text, l.len);
        return reply(rhport, req, s_buf, 10u + l.len);
    }
    case DM_REQ_COMP:
        power_set_comp_mode(req->wValue ? DM_COMP_RAW : DM_COMP_STOCK);
        return tud_control_status(rhport, req);
    case DM_REQ_SCREENSHOT: {
        if (req->wValue == 1) {
            ui_request_screenshot();
        }
        uint8_t v[5] = {ui_screenshot_ready(), DISP_HRES & 0xFF, DISP_HRES >> 8, DISP_VRES & 0xFF, DISP_VRES >> 8};
        return reply(rhport, req, v, sizeof v);
    }
    case DM_REQ_SCREEN_READ: {
        static uint8_t chunk[4096];
        size_t n = ui_screenshot_read((uint32_t)req->wValue | (uint32_t)req->wIndex << 16, chunk,
                                      req->wLength < sizeof chunk ? req->wLength : sizeof chunk);
        if (n == 0) {
            return false;
        }
        return tud_control_xfer(rhport, req, chunk, (uint16_t)n);
    }
    case DM_REQ_INPUT:
        if (req->wValue > DM_EV_LONG || !ui_inject((dm_ev_t)req->wValue)) {
            return false;
        }
        return tud_control_status(rhport, req);
    case DM_REQ_STATS: {
        power_snapshot_t p;
        power_get(&p);
        bool on = p.stats.started;
        float v[4] = {(float)dm_stats_mean_A(&p.stats), on ? (float)p.stats.min_A : 0, on ? (float)p.stats.max_A : 0,
                      on ? (float)p.stats.max_W : 0};
        return reply(rhport, req, v, sizeof v);
    }
    case DM_REQ_CHART: {
        _Alignas(dm_chart_col_t) static uint8_t chart[POWER_CHART_MAX]; /* larger than s_buf: sent directly; floats inside */
        size_t n = power_chart_pack(req->wValue, chart, sizeof chart);
        return tud_control_xfer(rhport, req, chart, (uint16_t)(n < req->wLength ? n : req->wLength));
    }
    case DM_REQ_BACKLIGHT: {
        if (req->wValue) {
            display_set_brightness(dm_backlight_round(req->wValue)); /* 5 % steps; the UI's settings saver persists it */
            dark_backlight_set();
        }
        uint8_t pct = (uint8_t)display_get_brightness();
        return reply(rhport, req, &pct, 1);
    }
    case DM_REQ_DARK: {
        uint8_t flags = dark_request(req->wValue);
        return reply(rhport, req, &flags, 1);
    }
    case DM_REQ_PREFS: {
        dm_prefs_t p;
        uint8_t v[DM_PREFS_SIZE];
        saver_prefs_request(req->wValue, req->wIndex, &p);
        dm_prefs_pack(&p, v);
        return reply(rhport, req, v, sizeof v);
    }
    case DM_REQ_LOOPBACK:
        bridge_set_loopback(req->wValue != 0);
        return tud_control_status(rhport, req);
    case DM_REQ_STREAM: {
        uint8_t session = stream_enable(req->wValue != 0);
        return reply(rhport, req, &session, 1);
    }
    case DM_REQ_GET_VIEW: {
        uint8_t v[DM_VIEW_SIZE];
        ui_get_view(v);
        return reply(rhport, req, v, sizeof v);
    }
    case DM_REQ_CLIENT:
        if (req->bmRequestType_bit.direction != TUSB_DIR_OUT) {
            return false; /* STALL */
        }
        dm_client_hello(&s_client, req->wValue, req->wIndex, (uint32_t)(esp_timer_get_time() / 1000));
        return tud_control_status(rhport, req);
    case DM_REQ_GET_VERSION: {
        const char *v = esp_app_get_description()->version;
        return reply(rhport, req, v, strlen(v));
    }
    default:
        return false; /* STALL */
    }
}
