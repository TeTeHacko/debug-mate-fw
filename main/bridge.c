/*
 * UART bridge: TinyUSB CDC-ACM (1 CDC = 2 IN EPs, see the USB limit in AGENTS.md) ↔ UART1.
 *
 * - PC → target: the CDC RX callback wakes the UART TX task.
 * - target → PC: a task reads the UART and sends to CDC (only while a host is connected), and also feeds the monitor.
 * - Line coding from the host changes the UART baudrate (the UI shows it); the UI can change the baudrate too.
 * - 1200 bps touch (open 1200 + close) → reboot into ROM download mode (flash without BOOT).
 * - Scrollback: every received byte also goes into a line history in PSRAM (dm_uartlog),
 *   with the time of each line's first character; the display monitor and dmctl log read it.
 * - Auto-baud: RMT RX captures the RX pulse widths (25 ns resolution) while the target talks and
 *   dm_autobaud_from_pulses() finds the bit time. (The UART's own autobaud counters stay frozen at
 *   their reset value on the S3 with an external signal and are only 12 bit — verified on HW.)
 * - Self-setup (dm_rxsense): bytes that are mostly neither text nor display packets start
 *   an auto-baud by themselves (the UART at a rate the board does not send); the display protocol and
 *   text after it are passed to the UI (bridge_sense_take), which switches the port's view.
 */
#include "bridge.h"
#include "dispview.h"
#include "stream.h"
#include "ui.h"

#include <stdio.h>
#include <string.h>
#include <stdatomic.h>

#include "board.h"
#include "dm_bridge.h"
#include "dm_rxsense.h"
#include "dm_uartlog.h"
#include "esp_heap_caps.h"
#include "esp_timer.h"
#include "hal/uart_ll.h"
#include "driver/gpio.h"
#include "driver/rmt_rx.h"
#include "driver/uart.h"
#include "esp_rom_gpio.h"
#include "hal/uart_periph.h"
#include "soc/gpio_pins.h"
#include "esp_log.h"
#include "esp_system.h"
#include "freertos/FreeRTOS.h"
#include "freertos/ringbuf.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "soc/rtc_cntl_reg.h"
#include "tinyusb.h"
#include "tinyusb_cdc_acm.h"
#include "tinyusb_default_config.h"
#include "tusb.h"
#include "usb.h"
#include "ota.h"

static const char *TAG = "bridge";

#define BRIDGE_UART UART_NUM_1
#define UART_BUF 4096
#define CHUNK 512

#define SB_LINES 20000 /* × 104 B ≈ 2 MB of PSRAM */
#define AUTOBAUD_TIMEOUT_MS 5000
#define AB_PULSES 600          /* enough for a stable average; ~10 text characters */
#define AB_RES_HZ 40000000     /* RMT tick 25 ns: 921600 Bd = 43 ticks/bit */
#define AB_SYMBOLS 1024        /* DMA receive buffer (internal RAM, only while measuring) */

static SemaphoreHandle_t s_lock;
static dm_monitor_t s_mon;
static dm_sb_t s_sb;
static TaskHandle_t s_ab_task;
static volatile uint8_t s_ab_state; /* bridge_autobaud_state_t */
static dm_rxsense_t *s_sense;        /* PSRAM; only the bridge task feeds it */
static volatile uint8_t s_sense_ev;  /* DM_SENSE_DISPLAY / DM_SENSE_TEXT for the UI */
static volatile bool s_ab_auto;      /* the running auto-baud was started by the garbage sense */
static volatile uint32_t s_ab_auto_from; /* the rate before it */
static volatile bool s_rate_changed; /* bridge_set_baud: the sense window starts over */
static volatile bool s_ab_same;      /* an automatic auto-baud found no other rate: hold off */
static volatile uint32_t s_ab_baud, s_ab_raw[3]; /* low, high, edges of the last run */
static dm_touch_t s_touch;
static dm_hostbaud_t s_hostbaud;
static volatile uint32_t s_baud, s_rx;
static _Atomic uint32_t s_tx;
static volatile uint32_t s_measured; /* bridge_measured_baud() */
static volatile bool s_connected, s_grove;
static volatile bool s_ready; /* UART driver installed (bridge_start): until then nothing touches it */
static volatile bool s_loopback; /* UART TX→RX loopback in effect (GET_STATUS flag) */

/*
 * Reboot into ROM download mode. Runs in its own task: CDC callbacks are called from the TinyUSB task
 * and tinyusb_driver_uninstall() from there would wait for itself (deadlock — verified on HW).
 * The internal USB PHY is switched back to USB-Serial-JTAG in an RTC register that survives the reset,
 * so the ROM bootloader comes up as "USB JTAG/serial debug unit" (just like Arduino-ESP32
 * usb_switch_to_cdc_jtag + RTC_CNTL_FORCE_DOWNLOAD_BOOT).
 */
static TaskHandle_t s_reboot_task;

static void reboot_task(void *arg)
{
    (void)arg;
    ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
    ESP_LOGW(TAG, "1200 bps touch → ROM bootloader");
    ui_settings_flush();
    vTaskDelay(pdMS_TO_TICKS(100)); /* let the host finish the control transfer and close the port */
    /* Soft disconnect (D+ pull-up off): without it the host does not notice the detach and the ROM on USJ
     * stays invisible under the old enumeration (verified on HW: EPROTO, no reconnect). */
    usb_detach(); /* then 200 ms: the host (a hub: ~100 ms) has seen the device go before the reset */
    vTaskDelay(pdMS_TO_TICKS(200));
    CLEAR_PERI_REG_MASK(RTC_CNTL_USB_CONF_REG,
                        RTC_CNTL_SW_HW_USB_PHY_SEL | RTC_CNTL_SW_USB_PHY_SEL | RTC_CNTL_USB_PAD_ENABLE);
    REG_WRITE(RTC_CNTL_OPTION1_REG, RTC_CNTL_FORCE_DOWNLOAD_BOOT);
    esp_restart();
}

/* The task exists from boot with a static stack: the way back to the bootloader must never depend
 * on free heap (with the internal RAM exhausted xTaskCreate failed here and the Mate could only
 * be recovered with the BOOT button — happened on HW). */
static void reboot_task_create(void)
{
    static StaticTask_t tcb;
    static StackType_t stack[2048];
    s_reboot_task = xTaskCreateStatic(reboot_task, "reboot", sizeof stack / sizeof stack[0], NULL,
                                      configMAX_PRIORITIES - 1, stack, &tcb);
}

bool bridge_reboot_to_rom(void)
{
    if (!s_reboot_task || !ota_claim_rom_reboot()) {
        return false;
    }
    xTaskNotifyGive(s_reboot_task);
    return true;
}

static RingbufHandle_t s_tx_queue;
static TaskHandle_t s_tx_task;

bool bridge_write(const uint8_t *data, size_t n)
{
    if (!s_ready || xRingbufferSend(s_tx_queue, data, n, 0) != pdTRUE) {
        return false;
    }
    xTaskNotifyGive(s_tx_task);
    return true;
}

static void cdc_rx_cb(int itf, cdcacm_event_t *event)
{
    (void)itf;
    (void)event;
    xTaskNotifyGive(s_tx_task);
}

/* This is the only task that can wait for UART TX space. Leaving unread CDC bytes in TinyUSB
 * also keeps its USB flow control intact when the host sends faster than the target baud. */
static void usb_to_uart_task(void *arg)
{
    (void)arg;
    uint8_t buf[CHUNK];
    for (;;) {
        ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
        size_t n;
        uint8_t *queued;
        do {
            queued = xRingbufferReceiveUpTo(s_tx_queue, &n, 0, sizeof buf);
            if (queued) {
                int sent = uart_write_bytes(BRIDGE_UART, queued, n);
                if (sent > 0) {
                    s_tx += (uint32_t)sent;
                }
                vRingbufferReturnItem(s_tx_queue, queued);
            }
            n = tud_cdc_n_read(TINYUSB_CDC_ACM_0, buf, sizeof buf);
            if (n) {
                int sent = uart_write_bytes(BRIDGE_UART, buf, n);
                if (sent > 0) {
                    s_tx += (uint32_t)sent;
                }
            }
        } while (queued || n);
    }
}

static void cdc_line_state_cb(int itf, cdcacm_event_t *event)
{
    (void)itf;
    bool dtr = event->line_state_changed_data.dtr;
    if (s_connected && !dtr) {
        stream_enable(false);
    }
    s_connected = dtr;
    if (dm_touch_line_state(&s_touch, dtr)) {
        bridge_reboot_to_rom();
    }
    uint32_t baud = dm_hostbaud_line_state(&s_hostbaud, dtr);
    if (baud && baud != s_baud) {
        bridge_set_baud(baud);
        ESP_LOGI(TAG, "port opened at %lu Bd", (unsigned long)baud);
    }
}

static void cdc_line_coding_cb(int itf, cdcacm_event_t *event)
{
    (void)itf;
    uint32_t coding = event->line_coding_changed_data.p_line_coding->bit_rate;
    dm_touch_line_coding(&s_touch, coding);
    uint32_t baud = dm_hostbaud_line_coding(&s_hostbaud, coding); /* 0 while the port is closed */
    if (baud && baud != s_baud) {
        bridge_set_baud(baud);
        ESP_LOGI(TAG, "host set %lu Bd", (unsigned long)baud);
    }
}

/* What the bytes say (dm_rxsense): the wrong rate starts an auto-baud, the display protocol and
 * text after it go to the UI. In the bridge task, the only one feeding s_sense. */
static void sense(const uint8_t *buf, size_t n)
{
    if (!s_sense) {
        return;
    }
    uint32_t now = (uint32_t)(esp_timer_get_time() / 1000);
    if (s_rate_changed) {
        s_rate_changed = false;
        dm_rxsense_rate_changed(s_sense);
    }
    if (s_ab_same) {
        s_ab_same = false;
        dm_rxsense_holdoff(s_sense, now, 60000); /* a binary protocol at the right rate: leave it */
    }
    dm_sense_event_t ev = dm_rxsense_feed(s_sense, buf, n, now);
    if (ev == DM_SENSE_GARBAGE && s_ab_state != BRIDGE_AB_RUNNING) {
        ESP_LOGI(TAG, "undecodable bytes at %lu Bd: auto-baud", (unsigned long)s_baud);
        s_ab_auto = true;
        s_ab_auto_from = s_baud;
        bridge_autobaud_start();
    } else if (ev == DM_SENSE_DISPLAY || ev == DM_SENSE_TEXT) {
        ESP_LOGI(TAG, "the board sends %s", ev == DM_SENSE_DISPLAY ? "display frames" : "text");
        s_sense_ev = (uint8_t)ev;
    }
}

int bridge_sense_take(void)
{
    int ev = s_sense_ev;
    s_sense_ev = DM_SENSE_NONE;
    return ev;
}

static void uart_to_usb_task(void *arg)
{
    (void)arg;
    uint8_t buf[CHUNK];
    for (;;) {
        int n = uart_read_bytes(BRIDGE_UART, buf, sizeof buf, pdMS_TO_TICKS(10));
        if (n <= 0) {
            continue;
        }
        s_rx += (uint32_t)n;
        sense(buf, (size_t)n);
        if (dispview_active()) {
            dispview_feed(buf, (size_t)n); /* frames, not text: the scrollback would fill with noise */
        } else {
            xSemaphoreTake(s_lock, portMAX_DELAY);
            dm_monitor_append(&s_mon, buf, (size_t)n);
            dm_sb_feed(&s_sb, buf, (size_t)n, (uint32_t)(esp_timer_get_time() / 1000));
            xSemaphoreGive(s_lock);
        }
        if (s_connected) {
            /* Keep draining the UART and processing the local log even when CDC is backpressured. */
            tinyusb_cdcacm_write_queue(TINYUSB_CDC_ACM_0, buf, (size_t)n);
            tinyusb_cdcacm_write_flush(TINYUSB_CDC_ACM_0, 0);
        }
    }
}

void bridge_set_baud(uint32_t baud)
{
    if (baud == 0) {
        return;
    }
    if (baud != s_baud) {
        s_rate_changed = true;
        s_measured = 0;
    }
    s_baud = baud; /* before bridge_start() the persisted rate it starts with wins */
    if (s_ready) {
        uart_set_baudrate(BRIDGE_UART, baud);
    }
}

uint32_t bridge_get_baud(void)
{
    return s_baud;
}

void bridge_set_grove(bool grove)
{
    gpio_set_level(PIN_UART_MUX, grove ? 1 : 0);
    s_grove = grove;
}

bool bridge_get_grove(void)
{
    return s_grove;
}

void bridge_get_stats(bridge_stats_t *out)
{
    out->rx_bytes = s_rx;
    out->tx_bytes = s_tx;
    out->usb_connected = s_connected;
}

size_t bridge_monitor_tail(char *out, size_t out_len)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    size_t n = dm_monitor_tail(&s_mon, out, out_len);
    xSemaphoreGive(s_lock);
    return n;
}

bool bridge_log_line(uint32_t back, dm_sb_line_t *out, uint32_t *seq)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    const dm_sb_line_t *l = dm_sb_get(&s_sb, back, seq);
    if (l) {
        *out = *l;
    }
    xSemaphoreGive(s_lock);
    return l != NULL;
}

bool bridge_next_log_line(int64_t last, dm_sb_line_t *out, uint32_t *seq)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    const dm_sb_line_t *line = dm_sb_next_complete(&s_sb, last, 2000, seq);
    if (line) {
        *out = *line;
    }
    xSemaphoreGive(s_lock);
    return line != NULL;
}

void bridge_log_text(const char *line)
{
    uint32_t t = (uint32_t)(esp_timer_get_time() / 1000);
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (s_sb.open && s_sb.count) {
        dm_sb_feed(&s_sb, (const uint8_t *)"\n", 1, t); /* a line of its own, not after a half-received one */
    }
    dm_sb_feed(&s_sb, (const uint8_t *)line, strlen(line), t);
    dm_sb_feed(&s_sb, (const uint8_t *)"\n", 1, t);
    xSemaphoreGive(s_lock);
}

bool bridge_log_open(void)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    bool open = s_sb.open && s_sb.count;
    xSemaphoreGive(s_lock);
    return open;
}

uint32_t bridge_log_count(void)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    uint32_t n = s_sb.count;
    xSemaphoreGive(s_lock);
    return n;
}

static bool ab_rx_done(rmt_channel_handle_t ch, const rmt_rx_done_event_data_t *ed, void *ctx)
{
    (void)ch;
    BaseType_t woken = pdFALSE;
    xQueueSendFromISR((QueueHandle_t)ctx, ed, &woken);
    return woken == pdTRUE;
}

/* One measurement: capture ≥ AB_PULSES pulse widths (or until the timeout) and estimate the rate.
 * The RMT channel and its buffers exist only during the run. Returns the estimate (0 = failed). */
static uint32_t autobaud_measure(uint32_t raw[3])
{
    raw[0] = raw[1] = raw[2] = 0;
    QueueHandle_t q = xQueueCreate(4, sizeof(rmt_rx_done_event_data_t));
    rmt_symbol_word_t *sym = heap_caps_aligned_alloc(64, AB_SYMBOLS * sizeof *sym, MALLOC_CAP_INTERNAL | MALLOC_CAP_DMA);
    uint32_t *pulses = heap_caps_malloc((AB_PULSES + 2 * AB_SYMBOLS) * sizeof *pulses, MALLOC_CAP_SPIRAM);
    rmt_channel_handle_t ch = NULL;
    const rmt_rx_channel_config_t cfg = {
        .gpio_num = PIN_UART_RX,
        .clk_src = RMT_CLK_SRC_DEFAULT,
        .resolution_hz = AB_RES_HZ,
        .mem_block_symbols = AB_SYMBOLS,
        .flags.with_dma = 1,
    };
    uint32_t est = 0;
    size_t n = 0;
    if (!q || !sym || !pulses || rmt_new_rx_channel(&cfg, &ch) != ESP_OK) {
        ESP_LOGE(TAG, "auto-baud: no resources");
        goto out;
    }
    const rmt_rx_event_callbacks_t cbs = {.on_recv_done = ab_rx_done};
    rmt_rx_register_event_callbacks(ch, &cbs, q);
    rmt_enable(ch);
    /* A frame ends after 800 µs of a constant level (idle between characters / lines). */
    const rmt_receive_config_t rc = {.signal_range_min_ns = 100, .signal_range_max_ns = 800000};
    int64_t deadline = esp_timer_get_time() + AUTOBAUD_TIMEOUT_MS * 1000LL;
    while (n < AB_PULSES) {
        int64_t left = deadline - esp_timer_get_time();
        if (left <= 0 || rmt_receive(ch, sym, AB_SYMBOLS * sizeof *sym, &rc) != ESP_OK) {
            break;
        }
        rmt_rx_done_event_data_t ed;
        if (xQueueReceive(q, &ed, pdMS_TO_TICKS(left / 1000 + 1)) != pdTRUE) {
            break; /* no (more) traffic */
        }
        for (size_t i = 0; i < ed.num_symbols; i++) {
            if (ed.received_symbols[i].duration0) {
                pulses[n++] = ed.received_symbols[i].duration0;
            }
            if (ed.received_symbols[i].duration1) {
                pulses[n++] = ed.received_symbols[i].duration1;
            }
        }
    }
    rmt_disable(ch);
    est = dm_autobaud_from_pulses(pulses, n, AB_RES_HZ, &raw[1]);
    raw[0] = UINT32_MAX;
    for (size_t i = 0; i < n; i++) {
        raw[0] = pulses[i] < raw[0] ? pulses[i] : raw[0];
    }
    raw[0] = n ? raw[0] : 0;
    raw[2] = (uint32_t)n;
out:
    if (ch) {
        rmt_del_channel(ch);
    }
    heap_caps_free(sym);
    heap_caps_free(pulses);
    if (q) {
        vQueueDelete(q);
    }
    return est;
}

static void autobaud_task(void *arg)
{
    (void)arg;
    for (;;) {
        ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
        uint32_t raw[3];
        uint32_t est = autobaud_measure(raw);
        uint32_t baud = dm_autobaud_snap(est);
        ESP_LOGI(TAG, "auto-baud: %lu pulses, min %lu, bit %lu/16 ticks → %lu → %lu Bd", (unsigned long)raw[2],
                 (unsigned long)raw[0], (unsigned long)raw[1], (unsigned long)est, (unsigned long)baud);
        s_ab_baud = est;
        for (int i = 0; i < 3; i++) {
            s_ab_raw[i] = raw[i];
        }
        bool automatic = s_ab_auto;
        s_ab_auto = false;
        if (automatic) {
            /* say it in the log, where the person sees the garbage stop */
            char line[80];
            if (baud && baud != s_ab_auto_from) {
                snprintf(line, sizeof line, "[Mate] undecodable bytes at %lu Bd: the board sends %lu Bd",
                         (unsigned long)s_ab_auto_from, (unsigned long)baud);
            } else {
                snprintf(line, sizeof line, "[Mate] undecodable bytes at %lu Bd, no other rate found",
                         (unsigned long)s_ab_auto_from);
                s_ab_same = true;
            }
            bridge_log_text(line);
        }
        if (baud) {
            bridge_set_baud(baud);
            s_measured = baud;
            s_ab_state = BRIDGE_AB_OK;
        } else {
            s_ab_state = BRIDGE_AB_FAILED;
        }
    }
}

static volatile bool s_attached = true;

void bridge_attach(bool on)
{
    if (!s_ready || on == s_attached) {
        return;
    }
    if (on) {
        uart_set_pin(BRIDGE_UART, PIN_UART_TX, PIN_UART_RX, UART_PIN_NO_CHANGE, UART_PIN_NO_CHANGE);
    } else {
        /* Plain GPIOs (port.c configures them); the UART's RX input is tied high so whatever the
         * pins carry now never reaches the log as bytes. */
        gpio_reset_pin(PIN_UART_TX);
        gpio_reset_pin(PIN_UART_RX);
        esp_rom_gpio_connect_in_signal(GPIO_MATRIX_CONST_ONE_INPUT,
                                       UART_PERIPH_SIGNAL(BRIDGE_UART, SOC_UART_PERIPH_SIGNAL_RX), false);
    }
    s_attached = on;
    if (!on) {
        s_measured = 0;
    }
    ESP_LOGI(TAG, "UART %s the pins", on ? "on" : "off");
}

void bridge_set_loopback(bool on)
{
    if (!s_ready) {
        return;
    }
    uart_ll_set_loop_back(UART_LL_GET_HW(BRIDGE_UART), on);
    s_loopback = on;
    ESP_LOGW(TAG, "UART loopback %s", on ? "ON (self-test)" : "off");
}

bool bridge_loopback(void)
{
    return s_loopback;
}

void bridge_autobaud_start(void)
{
    if (s_ab_task && s_ab_state != BRIDGE_AB_RUNNING && s_attached) {
        s_ab_state = BRIDGE_AB_RUNNING;
        xTaskNotifyGive(s_ab_task);
    }
}

uint32_t bridge_measured_baud(void)
{
    return s_measured;
}

bridge_autobaud_state_t bridge_autobaud_state(uint32_t *measured, uint32_t raw[3])
{
    *measured = s_ab_baud;
    for (int i = 0; i < 3; i++) {
        raw[i] = s_ab_raw[i];
    }
    return (bridge_autobaud_state_t)s_ab_state;
}

/* Everything the USB callbacks and vendor requests may touch, created before TinyUSB starts
 * (usb_init enumerates at once; a request then must not meet a NULL mutex). */
void bridge_init(void)
{
    s_lock = xSemaphoreCreateMutex();
    dm_sb_line_t *slots = heap_caps_malloc(SB_LINES * sizeof(dm_sb_line_t), MALLOC_CAP_SPIRAM);
    dm_sb_init(&s_sb, slots, slots ? SB_LINES : 0);
    xTaskCreatePinnedToCore(autobaud_task, "autobaud", 4096, NULL, 2, &s_ab_task, 0);
    s_sense = heap_caps_malloc(sizeof *s_sense, MALLOC_CAP_SPIRAM);
    if (s_sense) {
        dm_rxsense_init(s_sense);
    }
    dm_monitor_init(&s_mon);
    dm_touch_init(&s_touch);
    dm_hostbaud_init(&s_hostbaud);
    reboot_task_create(); /* the way back to the bootloader exists as soon as USB does */
}

void bridge_start(uint32_t baud, bool grove)
{

    gpio_config_t mux = {.pin_bit_mask = 1ULL << PIN_UART_MUX, .mode = GPIO_MODE_OUTPUT};
    ESP_ERROR_CHECK(gpio_config(&mux));
    bridge_set_grove(grove);

    uart_config_t ucfg = {
        .baud_rate = (int)baud,
        .data_bits = UART_DATA_8_BITS,
        .parity = UART_PARITY_DISABLE,
        .stop_bits = UART_STOP_BITS_1,
        .flow_ctrl = UART_HW_FLOWCTRL_DISABLE,
        .source_clk = UART_SCLK_DEFAULT,
    };
    ESP_ERROR_CHECK(uart_driver_install(BRIDGE_UART, UART_BUF, UART_BUF, 0, NULL, 0));
    ESP_ERROR_CHECK(uart_param_config(BRIDGE_UART, &ucfg));
    ESP_ERROR_CHECK(uart_set_pin(BRIDGE_UART, PIN_UART_TX, PIN_UART_RX, UART_PIN_NO_CHANGE, UART_PIN_NO_CHANGE));
    /* The RX interrupt at 64 bytes, not the driver's 120: 120 leaves 8 bytes of the 128-byte FIFO,
     * 16 µs at 5 Mbaud, and a late interrupt lost bytes from 3 Mbaud up (measured with
     * tools/display-sender); 64 leaves ~130 µs at 5 Mbaud. */
    ESP_ERROR_CHECK(uart_set_rx_full_threshold(BRIDGE_UART, 64));
    s_baud = baud;

    s_tx_queue = xRingbufferCreate(UART_BUF, RINGBUF_TYPE_BYTEBUF);
    ESP_ERROR_CHECK(s_tx_queue ? ESP_OK : ESP_ERR_NO_MEM);
    ESP_ERROR_CHECK(xTaskCreate(usb_to_uart_task, "usb2uart", 3072, NULL, 7, &s_tx_task) == pdPASS
                        ? ESP_OK : ESP_ERR_NO_MEM);

    /* TinyUSB is installed by usb_init() (CDC + CMSIS-DAP composite). */
    const tinyusb_config_cdcacm_t acm = {
        .cdc_port = TINYUSB_CDC_ACM_0,
        .callback_rx = cdc_rx_cb,
        .callback_line_state_changed = cdc_line_state_cb,
        .callback_line_coding_changed = cdc_line_coding_cb,
    };
    ESP_ERROR_CHECK(tinyusb_cdcacm_init(&acm));

    xTaskCreate(uart_to_usb_task, "uart2usb", 4096, NULL, 7, NULL);
    s_ready = true;
    ESP_LOGI(TAG, "UART bridge %lu Bd, target %s", (unsigned long)baud, grove ? "Grove" : "XIAO");
}
