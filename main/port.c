/*
 * Port modes (port.h). In I2C / IO mode the UART is taken off the pins (bridge_attach(false)) and
 * they become plain GPIOs. Grove has 10 kΩ pull-ups on both sides of its level shifter, so the
 * ESP's own pulls stay off; on the XIAO side nothing of ours is imposed on the target.
 *
 * I2C master: bit-banged (dm_swi2c) on pin 1 = SCL (IO44) and pin 2 = SDA (IO43), ~100 kHz — on
 * Grove, or as an explicit choice on the XIAO port (D6 = SCL, D7 = SDA: the board in the socket as an
 * I2C slave, or a 3.3 V sensor on the header with the socket empty); there the internal pull-ups are
 * on with it, and arriving in I2C on XIAO always starts as the sniffer (dm_port_enter). Every second: bus check (+ recovery of a stuck SDA), scan 0x08..0x77, identify new
 * devices and take one measurement of each sensor dm_i2cdev knows — an ACK alone says little
 * (a broken SHT41 still answers its address). Only identified devices get their documented
 * measurement commands; anything else is written only on request (dmctl i2c write).
 *
 * IO: pin 1 = IO44 (Grove pin 1 / XIAO D6), pin 2 = IO43 (Grove pin 2 / XIAO D7).
 *  - levels (passive, also on XIAO): level, rising edges and frequency of both pins (PCNT);
 *  - DHT11 / DHT22 on pin 1 (Grove): 18 ms start pulse, the answer captured by an RMT receiver;
 *  - ultrasonic ranger on pin 1 (Grove): a ~10 µs trigger, the echo captured by RMT;
 *  - output on pin 1 (Grove): open drain — low is driven, high is the module side's pull-up.
 * Pins are only ever driven low (open drain): Grove's level shifter makes high itself.
 *
 * I2C sniff (both ports; on XIAO the target's own bus): both lines sampled continuously at 4 MS/s
 * by the LCD_CAM peripheral (below), decoded by dm_i2csniff; whole transactions go into the scrollback
 * (the monitor, dmctl log). Edge interrupts could not do it: FreeRTOS critical sections mask
 * them, and most edges of a 100 kHz scan were lost.
 */
#include "port.h"

#include <stdio.h>
#include <string.h>

#include "board.h"
#include "bridge.h"
#include "dm_i2cdev.h"
#include "dm_i2ccensus.h"
#include "dm_i2cwatch.h"
#include "dm_la.h"
#include "dm_steps.h"
#include "dm_i2cemu.h"
#include "dm_i2csniff.h"
#include "dm_uartrx.h"
#include "i2cslave.h"
#include "hal/i2c_ll.h"
#include "soc/i2c_struct.h"
#include "dm_io.h"
#include "dm_power.h"
#include "dm_swi2c.h"
#include "driver/gpio.h"
#include "driver/ledc.h"
#include "esp_cache.h"
#include "esp_private/gdma.h"
#include "esp_private/gdma_link.h"
#include "esp_private/periph_ctrl.h"
#include "hal/cam_ll.h"
#include "soc/gpio_pins.h"
#include "soc/lcd_cam_struct.h"
#include "esp_attr.h"
#include "esp_heap_caps.h"
#include "esp_rom_gpio.h"
#include "soc/gpio_sig_map.h"
#include "driver/pulse_cnt.h"
#include "driver/rmt_rx.h"
#include "esp_log.h"
#include "esp_rom_sys.h"
#include "esp_attr.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"
#include "freertos/semphr.h"
#include "freertos/task.h"

static const char *TAG = "port";

#define I2C_SCL PIN_UART_RX /* Grove pin 1 (yellow) */
#define I2C_SDA PIN_UART_TX /* Grove pin 2 (white) */
#define I2C_HALF_US 4       /* half period: ~100 kHz with the GPIO overhead */
#define I2C_PERIOD_MS 1000
#define MAX_DEV 16

static SemaphoreHandle_t s_lock;
static dm_port_mode_t s_mode = DM_PORT_UART;
static dm_io_type_t s_io = DM_IO_LEVELS;
static dm_i2c_role_t s_role = DM_I2C_MASTER;
static volatile uint32_t s_gen; /* bumped by every port_set (the task restarts its work) */

/* ── pins ─────────────────────────────────────────────────────────────── */

static volatile bool s_pullup;   /* port_set_pullups */
static volatile bool s_master_pu; /* the master on the XIAO port: open drain needs them */

static bool pullups_on(void)
{
    return (s_pullup || s_master_pu) && !bridge_get_grove();
}

static void pins_config(gpio_mode_t mode)
{
    const gpio_config_t c = {
        .pin_bit_mask = (1ULL << PIN_UART_TX) | (1ULL << PIN_UART_RX),
        .mode = mode,
        .pull_up_en = pullups_on() ? GPIO_PULLUP_ENABLE : GPIO_PULLUP_DISABLE,
        .pull_down_en = GPIO_PULLDOWN_DISABLE,
    };
    gpio_set_level(PIN_UART_TX, 1);
    gpio_set_level(PIN_UART_RX, 1);
    gpio_config(&c);
}

/* ── I2C ──────────────────────────────────────────────────────────────── */

static void hw_scl(void *ctx, bool high)
{
    (void)ctx;
    gpio_set_level(I2C_SCL, high);
}
static void hw_sda(void *ctx, bool high)
{
    (void)ctx;
    gpio_set_level(I2C_SDA, high);
}
static bool hw_get_scl(void *ctx)
{
    (void)ctx;
    return gpio_get_level(I2C_SCL);
}
static bool hw_get_sda(void *ctx)
{
    (void)ctx;
    return gpio_get_level(I2C_SDA);
}
static void hw_half(void *ctx)
{
    (void)ctx;
    esp_rom_delay_us(I2C_HALF_US);
}
static const dm_swi2c_t s_bus = {hw_scl, hw_sda, hw_get_scl, hw_get_sda, hw_half, NULL};
/* The same bus with the two lines swapped: only to tell "nothing answers" from "wired the wrong
 * way round" (a device answering on the swapped bus has its SDA / SCL crossed). */
static const dm_swi2c_t s_bus_swapped = {hw_sda, hw_scl, hw_get_sda, hw_get_scl, hw_half, NULL};

/* The master's bus: normal, or — on the XIAO port, where a board's own wiring decides (the owner's
 * boards have SDA on D6) — swapped once only the swapped one answers. Back to normal on every
 * port_set. On Grove the cable fixes the pinout: a swapped answer there is a wiring fault. */
static const dm_swi2c_t *volatile s_mbus = &s_bus;

/* No device on the master's bus: does one answer with SDA / SCL the other way round? Returns its
 * address or 0. */
static uint8_t swapped_probe(void)
{
    const dm_swi2c_t *other = s_mbus == &s_bus ? &s_bus_swapped : &s_bus;
    if (dm_swi2c_recover(other, NULL, NULL) != DM_I2C_OK) {
        return 0;
    }
    uint8_t hit = 0;
    for (uint8_t a = 0x08; a <= 0x77 && !hit; a++) {
        if (dm_swi2c_xfer(other, a, NULL, 0, NULL, 0) == DM_I2C_OK) {
            hit = a;
        }
    }
    dm_swi2c_recover(s_mbus, NULL, NULL); /* leave the master's bus idle */
    return hit;
}

typedef enum { DEV_OTHER, DEV_SHT4X, DEV_SHT3X, DEV_AHT20, DEV_BMP3, DEV_BMP280, DEV_MAX17048, DEV_INA226 } dev_kind_t;

typedef struct {
    uint8_t addr;
    dev_kind_t kind;
    char name[24];
    char value[32];
    dm_bmp3_calib_t c3;
    dm_bmp280_calib_t c2;
} i2c_found_t;

/* Shared with readers (under s_lock): the last scan. */
static i2c_found_t s_dev[MAX_DEV];
static int s_ndev;
static char s_bus_note[64];

/* A raw transaction from dmctl (DM_REQ_I2C), run by the task between its own work. */
static struct {
    bool pending;
    uint8_t addr, wn, rn, seq, status, r[PORT_I2C_MAX];
    uint8_t w[PORT_I2C_MAX];
} s_raw;

static dm_i2c_status_t xfer(uint8_t addr, const uint8_t *w, size_t wn, uint8_t *r, size_t rn)
{
    return dm_swi2c_xfer(s_mbus, addr, w, wn, r, rn);
}

static bool reg_read(uint8_t addr, uint8_t reg, uint8_t *r, size_t n)
{
    return xfer(addr, &reg, 1, r, n) == DM_I2C_OK;
}

static bool cmd_then_read(uint8_t addr, const uint8_t *cmd, size_t cn, uint32_t wait_ms, uint8_t *r, size_t n)
{
    if (xfer(addr, cmd, cn, NULL, 0) != DM_I2C_OK) {
        return false;
    }
    vTaskDelay(pdMS_TO_TICKS(wait_ms));
    return xfer(addr, NULL, 0, r, n) == DM_I2C_OK;
}

static void identify(i2c_found_t *d)
{
    uint8_t b[24];
    d->kind = DEV_OTHER;
    snprintf(d->name, sizeof d->name, "%s", dm_i2c_hint(d->addr));
    if (d->addr >= 0x44 && d->addr <= 0x46) {
        static const uint8_t serial4[1] = {0x89}, status3[2] = {0xF3, 0x2D};
        if (cmd_then_read(d->addr, serial4, 1, 2, b, 6) && dm_crc8_sensirion(b, 2) == b[2] &&
            dm_crc8_sensirion(b + 3, 2) == b[5]) {
            d->kind = DEV_SHT4X;
            snprintf(d->name, sizeof d->name, "SHT4x");
        } else if (cmd_then_read(d->addr, status3, 2, 1, b, 3) && dm_crc8_sensirion(b, 2) == b[2]) {
            d->kind = DEV_SHT3X;
            snprintf(d->name, sizeof d->name, "SHT3x");
        }
    } else if (d->addr == 0x38) {
        if (xfer(d->addr, NULL, 0, b, 1) == DM_I2C_OK) {
            d->kind = DEV_AHT20;
            snprintf(d->name, sizeof d->name, "AHT20 / DHT20");
        }
    } else if (d->addr == 0x76 || d->addr == 0x77) {
        static const char *const names[] = {
            [DM_BMP180] = "BMP180", [DM_BMP280] = "BMP280", [DM_BME280] = "BME280",
            [DM_BMP388] = "BMP388", [DM_BMP390] = "BMP390",
        };
        bool has_cal;
        dm_bmp_model_t model = dm_bmp_identify(reg_read, d->addr, b, &has_cal);
        if (model != DM_BMP_UNKNOWN) {
            snprintf(d->name, sizeof d->name, "%s", names[model]);
        }
        if (has_cal && (model == DM_BMP388 || model == DM_BMP390)) {
            d->kind = DEV_BMP3;
            dm_bmp3_calib(b, &d->c3);
        } else if (has_cal) {
            d->kind = DEV_BMP280;
            dm_bmp280_calib(b, &d->c2);
        }
    } else if (d->addr >= 0x40 && d->addr <= 0x4F) {
        /* INA226: manufacturer "TI" (0xFE) and die id 0x226x (0xFF) — read-only registers */
        if (reg_read(d->addr, 0xFE, b, 2) && b[0] == 0x54 && b[1] == 0x49 && reg_read(d->addr, 0xFF, b, 2) &&
            (b[0] << 4 | b[1] >> 4) == 0x226) {
            d->kind = DEV_INA226;
            snprintf(d->name, sizeof d->name, "INA226");
        }
    } else if (d->addr == 0x36) {
        if (reg_read(d->addr, 0x08, b, 2) && (b[0] == 0x00) && (b[1] & 0xF0) == 0x10) {
            d->kind = DEV_MAX17048;
            snprintf(d->name, sizeof d->name, "MAX17048");
        }
    }
}

static void measure(i2c_found_t *d)
{
    uint8_t b[8];
    double t = 0, h = 0, p = 0;
    bool ok = false;
    switch (d->kind) {
    case DEV_SHT4X: {
        static const uint8_t c[1] = {0xFD};
        ok = cmd_then_read(d->addr, c, 1, 10, b, 6) && dm_sht4x_decode(b, &t, &h);
        break;
    }
    case DEV_SHT3X: {
        static const uint8_t c[2] = {0x24, 0x00};
        ok = cmd_then_read(d->addr, c, 2, 16, b, 6) && dm_sht3x_decode(b, &t, &h);
        break;
    }
    case DEV_AHT20: {
        static const uint8_t c[3] = {0xAC, 0x33, 0x00};
        ok = cmd_then_read(d->addr, c, 3, 80, b, 7) && dm_aht20_decode(b, &t, &h);
        break;
    }
    case DEV_BMP3: {
        static const uint8_t forced[2] = {0x1B, 0x13}; /* PWR_CTRL: press + temp, forced mode */
        ok = xfer(d->addr, forced, 2, NULL, 0) == DM_I2C_OK;
        for (int i = 0; ok && i < 20; i++) { /* STATUS: drdy_press | drdy_temp */
            vTaskDelay(pdMS_TO_TICKS(5));
            if (reg_read(d->addr, 0x03, b, 1) && (b[0] & 0x60) == 0x60) {
                break;
            }
        }
        ok = ok && reg_read(d->addr, 0x04, b, 6);
        if (ok) {
            dm_bmp3_compensate(&d->c3, b, &t, &p);
        }
        break;
    }
    case DEV_BMP280: {
        static const uint8_t forced[2] = {0xF4, (1 << 5) | (1 << 2) | 1}; /* T ×1, p ×1, forced */
        ok = xfer(d->addr, forced, 2, NULL, 0) == DM_I2C_OK;
        for (int i = 0; ok && i < 20; i++) { /* status bit 3: measuring */
            vTaskDelay(pdMS_TO_TICKS(5));
            if (reg_read(d->addr, 0xF3, b, 1) && !(b[0] & 0x08)) {
                break;
            }
        }
        ok = ok && reg_read(d->addr, 0xF7, b, 6) && dm_bmp280_decode(&d->c2, b, &t, &p);
        break;
    }
    case DEV_MAX17048: {
        uint8_t s[2];
        ok = reg_read(d->addr, 0x02, b, 2) && reg_read(d->addr, 0x04, s, 2);
        if (ok) {
            snprintf(d->value, sizeof d->value, "%.3f V  %.0f %%", dm_max17048_volts((uint16_t)(b[0] << 8 | b[1])),
                     dm_max17048_soc((uint16_t)(s[0] << 8 | s[1])));
        }
        break;
    }
    case DEV_INA226: { /* bus 1.25 mV / LSB, shunt 2.5 µV / LSB: its own continuous conversions */
        uint8_t sh[2];
        ok = reg_read(d->addr, 0x02, b, 2) && reg_read(d->addr, 0x01, sh, 2);
        if (ok) {
            snprintf(d->value, sizeof d->value, "%.3f V  shunt %.3f mV", (b[0] << 8 | b[1]) * 1.25e-3,
                     (int16_t)(sh[0] << 8 | sh[1]) * 2.5e-3);
        }
        break;
    }
    case DEV_OTHER:
        return;
    }
    if (!ok) {
        snprintf(d->value, sizeof d->value, "answers, measurement failed");
    } else if (d->kind == DEV_BMP3 || d->kind == DEV_BMP280) {
        snprintf(d->value, sizeof d->value, "%.1f °C  %.1f hPa", t, p / 100.0);
    } else if (d->kind != DEV_MAX17048 && d->kind != DEV_INA226) {
        snprintf(d->value, sizeof d->value, "%.1f °C  %.0f %%", t, h);
    }
}

static void run_raw(void)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (!s_raw.pending) {
        xSemaphoreGive(s_lock);
        return;
    }
    uint8_t addr = s_raw.addr, wn = s_raw.wn, rn = s_raw.rn;
    uint8_t w[PORT_I2C_MAX];
    memcpy(w, s_raw.w, wn);
    xSemaphoreGive(s_lock);

    uint8_t r[PORT_I2C_MAX] = {0};
    dm_i2c_status_t st = xfer(addr, w, wn, r, rn);
    xSemaphoreTake(s_lock, portMAX_DELAY);
    memcpy(s_raw.r, r, rn);
    s_raw.status = (uint8_t)st;
    s_raw.seq++;
    s_raw.pending = false;
    xSemaphoreGive(s_lock);
}

/* One scan + measurement round; dropped half-way when the mode changes (gen). */
static void i2c_cycle(uint32_t gen)
{
    static i2c_found_t found[MAX_DEV];
    int n = 0;
    char note[64] = "";
    bool sda_low = false, scl_low = false;
    dm_i2c_status_t st = dm_swi2c_recover(s_mbus, &sda_low, &scl_low);
    if (st != DM_I2C_OK) {
        snprintf(note, sizeof note, "bus stuck: %s held low", scl_low ? "SCL" : "SDA");
    } else {
        if (sda_low) {
            snprintf(note, sizeof note, "SDA was stuck low, recovered");
        }
        for (uint8_t a = 0x08; a <= 0x77 && n < MAX_DEV; a++) {
            if (gen != s_gen) {
                return;
            }
            run_raw();
            if (xfer(a, NULL, 0, NULL, 0) != DM_I2C_OK) {
                continue;
            }
            i2c_found_t *d = &found[n++];
            /* keep what was identified at this address last time */
            bool known = false;
            xSemaphoreTake(s_lock, portMAX_DELAY);
            for (int i = 0; i < s_ndev; i++) {
                if (s_dev[i].addr == a) {
                    *d = s_dev[i];
                    known = true;
                }
            }
            xSemaphoreGive(s_lock);
            if (!known) {
                memset(d, 0, sizeof *d);
                d->addr = a;
                identify(d);
            }
        }
        for (int i = 0; i < n; i++) {
            if (gen != s_gen) {
                return;
            }
            run_raw();
            measure(&found[i]);
        }
        uint8_t sw = n == 0 ? swapped_probe() : 0;
        if (sw && !bridge_get_grove()) {
            s_mbus = s_mbus == &s_bus ? &s_bus_swapped : &s_bus; /* follow the board's wiring */
            snprintf(note, sizeof note, "0x%02X answers with SDA on D%d: using it that way", sw,
                     s_mbus == &s_bus ? 7 : 6);
        } else if (sw) {
            snprintf(note, sizeof note, "0x%02X answers with SDA/SCL SWAPPED: check the wiring", sw);
        }
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (gen != s_gen) {
        xSemaphoreGive(s_lock);
        return;
    }
    memcpy(s_dev, found, sizeof s_dev);
    s_ndev = n;
    snprintf(s_bus_note, sizeof s_bus_note, "%s", note);
    xSemaphoreGive(s_lock);
}

/* ── IO ───────────────────────────────────────────────────────────────── */

#define IO_PIN1 PIN_UART_RX /* Grove pin 1 / XIAO D6 */
#define IO_PIN2 PIN_UART_TX /* Grove pin 2 / XIAO D7 */
#define RMT_SYMBOLS 96

static pcnt_unit_handle_t s_cnt[2];
static uint32_t s_rise_total[2];  /* rising edges since IO mode started */
static double s_freq[2];          /* Hz over the last second */
static int s_level[2];
static char s_io_text[64];        /* DHT / ultrasonic / output result */
static char s_io_short[16];       /* the same for the menu tile: "17.3 cm", "23.4° 45%" */
static volatile bool s_io_out = true;

static void counters_init(void)
{
    const int pins[2] = {IO_PIN1, IO_PIN2};
    for (int i = 0; i < 2; i++) {
        pcnt_unit_config_t u = {.low_limit = -1, .high_limit = 30000, .flags.accum_count = true};
        pcnt_chan_config_t c = {.edge_gpio_num = pins[i], .level_gpio_num = -1};
        pcnt_channel_handle_t ch;
        if (pcnt_new_unit(&u, &s_cnt[i]) != ESP_OK || pcnt_new_channel(s_cnt[i], &c, &ch) != ESP_OK) {
            ESP_LOGE(TAG, "no PCNT unit for pin %d", pins[i]);
            s_cnt[i] = NULL;
            continue;
        }
        pcnt_channel_set_edge_action(ch, PCNT_CHANNEL_EDGE_ACTION_INCREASE, PCNT_CHANNEL_EDGE_ACTION_HOLD);
        pcnt_unit_add_watch_point(s_cnt[i], 30000);
        pcnt_unit_enable(s_cnt[i]);
        pcnt_unit_clear_count(s_cnt[i]);
        pcnt_unit_start(s_cnt[i]);
    }
}

/* Levels + frequency of both pins, updated about every second. */
static void io_levels(bool reset)
{
    static int last[2];
    static int64_t last_us;
    int64_t now = esp_timer_get_time();
    int cnt[2] = {0, 0};
    for (int i = 0; i < 2; i++) {
        if (s_cnt[i]) {
            pcnt_unit_get_count(s_cnt[i], &cnt[i]);
        }
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    s_level[0] = gpio_get_level(IO_PIN1);
    s_level[1] = gpio_get_level(IO_PIN2);
    if (reset) {
        s_rise_total[0] = s_rise_total[1] = 0;
        s_freq[0] = s_freq[1] = 0;
    } else if (now - last_us >= 1000000) {
        for (int i = 0; i < 2; i++) {
            uint32_t d = (uint32_t)(cnt[i] - last[i]);
            s_rise_total[i] += d;
            s_freq[i] = dm_io_freq(d, (uint32_t)(now - last_us));
        }
    }
    xSemaphoreGive(s_lock);
    if (reset || now - last_us >= 1000000) {
        last[0] = cnt[0];
        last[1] = cnt[1];
        last_us = now;
    }
}

/* RMT capture on pin 1 around `start` (which produces the stimulus), up to max_us of signal. */
static QueueHandle_t s_rmt_q;
static bool rmt_done(rmt_channel_handle_t ch, const rmt_rx_done_event_data_t *ed, void *ctx)
{
    (void)ch;
    BaseType_t woken = pdFALSE;
    xQueueSendFromISR((QueueHandle_t)ctx, ed, &woken);
    return woken == pdTRUE;
}

static size_t capture(void (*start)(void), uint32_t max_us, uint32_t wait_ms, dm_pulse_t *out, size_t cap)
{
    static rmt_symbol_word_t sym[RMT_SYMBOLS];
    rmt_channel_handle_t ch = NULL;
    const rmt_rx_channel_config_t cfg = {
        .gpio_num = IO_PIN1,
        .clk_src = RMT_CLK_SRC_DEFAULT,
        .resolution_hz = 1000000,
        .mem_block_symbols = RMT_SYMBOLS,
    };
    size_t n = 0;
    if (!s_rmt_q) {
        s_rmt_q = xQueueCreate(2, sizeof(rmt_rx_done_event_data_t));
    }
    if (!s_rmt_q || rmt_new_rx_channel(&cfg, &ch) != ESP_OK) {
        return 0;
    }
    gpio_set_direction(IO_PIN1, GPIO_MODE_INPUT_OUTPUT_OD); /* the RX channel keeps the input */
    const rmt_rx_event_callbacks_t cbs = {.on_recv_done = rmt_done};
    rmt_rx_register_event_callbacks(ch, &cbs, s_rmt_q);
    rmt_enable(ch);
    xQueueReset(s_rmt_q);
    const rmt_receive_config_t rc = {.signal_range_min_ns = 1000, .signal_range_max_ns = max_us * 1000};
    if (rmt_receive(ch, sym, sizeof sym, &rc) == ESP_OK) {
        start();
        rmt_rx_done_event_data_t ed;
        if (xQueueReceive(s_rmt_q, &ed, pdMS_TO_TICKS(wait_ms)) == pdTRUE) {
            for (size_t i = 0; i < ed.num_symbols && n + 2 <= cap; i++) {
                if (ed.received_symbols[i].duration0) {
                    out[n++] = (dm_pulse_t){ed.received_symbols[i].level0, ed.received_symbols[i].duration0};
                }
                if (ed.received_symbols[i].duration1) {
                    out[n++] = (dm_pulse_t){ed.received_symbols[i].level1, ed.received_symbols[i].duration1};
                }
            }
        }
    }
    rmt_disable(ch);
    rmt_del_channel(ch);
    gpio_set_direction(IO_PIN1, GPIO_MODE_INPUT_OUTPUT_OD);
    gpio_set_level(IO_PIN1, 1);
    return n;
}

static void dht_release(void)
{
    gpio_set_level(IO_PIN1, 1); /* end of the 18 ms start pulse: the sensor answers */
}

static void io_dht(void)
{
    static dm_pulse_t p[2 * RMT_SYMBOLS];
    gpio_set_level(IO_PIN1, 0);
    vTaskDelay(pdMS_TO_TICKS(18));
    size_t n = capture(dht_release, 200, 20, p, sizeof p / sizeof p[0]);
    double t, h;
    bool d11;
    char txt[64];
    if (dm_dht_decode(p, n, &t, &h, &d11)) {
        snprintf(txt, sizeof txt, "%s  %.1f °C  %.1f %%", d11 ? "DHT11" : "DHT22", t, h);
        snprintf(s_io_short, sizeof s_io_short, "%.1f° %.0f%%", t, h);
    } else {
        snprintf(txt, sizeof txt, n > 4 ? "DHT: bad frame (%u edges)" : "DHT: no answer", (unsigned)n);
        snprintf(s_io_short, sizeof s_io_short, "no answer");
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    snprintf(s_io_text, sizeof s_io_text, "%s", txt);
    xSemaphoreGive(s_lock);
}

static void ultra_trigger(void)
{
    gpio_set_level(IO_PIN1, 0);
    esp_rom_delay_us(4);
    gpio_set_level(IO_PIN1, 1); /* released: the module side's pull-up makes the trigger pulse */
    esp_rom_delay_us(10);
    gpio_set_level(IO_PIN1, 0);
    esp_rom_delay_us(20);
    gpio_set_level(IO_PIN1, 1); /* the module drives the line from here */
}

static void io_ultrasonic(void)
{
    static dm_pulse_t p[2 * RMT_SYMBOLS];
    size_t n = capture(ultra_trigger, 30000, 60, p, sizeof p / sizeof p[0]);
    double cm;
    char txt[64];
    if (dm_ultrasonic_cm(p, n, &cm)) {
        snprintf(txt, sizeof txt, "distance  %.1f cm", cm);
        snprintf(s_io_short, sizeof s_io_short, "%.1f cm", cm);
    } else {
        snprintf(s_io_short, sizeof s_io_short, "no echo");
        int w = snprintf(txt, sizeof txt, "no echo:");
        for (size_t i = 0; i < n && i < 6 && w > 0 && (size_t)w < sizeof txt - 1; i++) {
            int k = snprintf(txt + w, sizeof txt - (size_t)w, " %c%lu", p[i].level ? 'H' : 'L', (unsigned long)p[i].us);
            w += k < 0 ? 0 : k < (int)sizeof txt - w ? k : (int)sizeof txt - w - 1;
        }
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    snprintf(s_io_text, sizeof s_io_text, "%s", txt);
    xSemaphoreGive(s_lock);
}

/* ── I2C sniffer ──────────────────────────────────────────────────────── */

/* Sampling: the LCD_CAM peripheral as a camera that never ends a frame. Its data inputs D0 / D1
 * take the bus pins through the GPIO matrix (no pads: nothing is ever driven onto the target's
 * bus), D2-D7 and the enable inputs are constants, its pixel clock (SN_HZ) comes from LEDC through
 * an unconnected pad (the camera samples PCLK with its own, faster clock: 40 MHz) and its VSYNC
 * from another one (it records from a rising edge of VSYNC on). GDMA writes one byte per sample (bit 1 = SDA,
 * bit 0 = SCL — dm_i2csniff's 2-bit sample) into a circular chain of PSRAM buffers with no CPU
 * in between, so the samples are continuous; the only gap is the reader falling a whole ring
 * behind (counted). Each finished buffer is packed 4 samples per byte into SN_BUF blocks.
 * (Before: SPI3 transactions, losing several bits between every two of them; the S3's I2S PDM RX
 * reads only line 0 in raw mode.) */
#define SN_HZ 4000000
#define SN_BUF 16384      /* bytes of packed samples handled at once: 64 k samples = 16 ms */
#define SN_DESC 256       /* ~1 MB of PSRAM, ~256 ms of slack: a burst of logged transactions takes ~60 ms */
#define SN_DESC_BYTES 4032 /* samples per buffer: a multiple of 64 (PSRAM cache line) and of 4 */
#define SN_PCLK_GPIO 46   /* NC on the Mate (docs/HARDWARE.md): LEDC out, back in as PCLK */
#define SN_VSYNC_GPIO 45  /* NC too: the camera's VSYNC (inverted: the pad stays low, see sn_cam_open) */
#define SN_PCLK_TIMER LEDC_TIMER_1     /* timer 0 / channel 0: the display backlight */
#define SN_PCLK_CHANNEL LEDC_CHANNEL_1

static dm_i2csniff_t s_sn;
/* The same samples as a UART (115200 8N1) on each line: a board's boot text on D6 — its ESP ROM
 * banner, a "FW-ID:" line — is logged (and so identifies the board) although the port listens to
 * I2C; nothing is driven for it. */
static dm_uartrx_t s_urx[2];
/* The target's bus wired the other way round (its SDA on pin 1): found from the traffic
 * (dm_i2csniff_lines), the sampler's and the emulated device's lines follow it. */
static volatile bool s_swap;
static volatile bool s_slave;                   /* the emulated device answers (below) */
static volatile bool s_emu_want, s_slave_restart;

/* The camera's two data inputs from the bus pins: bit 0 of a sample = SCL, bit 1 = SDA. */
static void sn_route(void)
{
    /* the pads' inputs on (an output pad, e.g. the UART's TX, has its input off): only reading */
    gpio_input_enable(I2C_SCL);
    gpio_input_enable(I2C_SDA);
    esp_rom_gpio_connect_in_signal(s_swap ? I2C_SDA : I2C_SCL, CAM_DATA_IN0_IDX, false);     /* bit 0 */
    esp_rom_gpio_connect_in_signal(s_swap ? I2C_SCL : I2C_SDA, CAM_DATA_IN0_IDX + 1, false); /* bit 1 */
}
static volatile uint32_t s_sn_lines, s_sn_cut;
RTC_NOINIT_ATTR uint32_t port_breadcrumb; /* survives a reset: where the sniffer last was */
static volatile bool s_sn_on, s_sn_want;
static TaskHandle_t s_sn_task;

static dm_i2ccensus_t s_census;

/* UTF-8 of the explanations → ASCII for the scrollback: "→" "->", "←" "<-", "°" dropped, "…" "...". */
static void ascii_only(char *s, size_t cap)
{
    static const struct {
        const char *from, *to;
    } map[] = {{"\xE2\x86\x92", "->"}, {"\xE2\x86\x90", "<-"}, {"\xC2\xB0", ""}, {"\xE2\x80\xA6", "..."}};
    char out[256];
    size_t n = 0;
    for (const char *p = s; *p && n + 4 < sizeof out;) {
        bool done = false;
        for (size_t k = 0; k < sizeof map / sizeof map[0] && !done; k++) {
            size_t l = strlen(map[k].from);
            if (!strncmp(p, map[k].from, l)) {
                for (const char *t = map[k].to; *t; t++) {
                    out[n++] = *t;
                }
                p += l;
                done = true;
            }
        }
        if (!done) {
            out[n++] = (unsigned char)*p >= 0x80 ? '?' : *p;
            p++;
        }
    }
    out[n] = 0;
    snprintf(s, cap, "%s", out); /* "..." for "…" grows the text: bounded by the caller's buffer */
}
static dm_i2cwatch_t s_watch; /* the devices' values (under s_lock) */

static void urx_emit(const char *line, void *ctx)
{
    int k = (int)(intptr_t)ctx ^ (s_swap ? 1 : 0); /* sample bit → pin */
    bool grove = bridge_get_grove();
    char t[DM_UARTRX_LINE + 16];
    snprintf(t, sizeof t, "%s> %s", k ? (grove ? "pin 2" : "D7") : (grove ? "pin 1" : "D6"), line);
    bridge_log_text(t);
}

static void sn_emit(const char *line, void *ctx)
{
    (void)ctx;
    char what[96], full[DM_I2CSNIFF_LINE + 104];
    xSemaphoreTake(s_lock, portMAX_DELAY);
    dm_i2cwatch_feed(&s_watch, line, (uint32_t)(esp_timer_get_time() / 1000));
    dm_i2cwatch_explain(&s_watch, line, what, sizeof what);
    xSemaphoreGive(s_lock);
    /* the bytes, then what they mean: "0x77 W D0 | R 58  = BMP280: chip id -> BMP280"; the
     * scrollback keeps printable ASCII only (it is built for a target's raw UART output) */
    snprintf(full, sizeof full, "%s%s%s", line, what[0] ? "  = " : "", what);
    ascii_only(full, sizeof full);
    bridge_log_text(full);
    s_sn_lines++;
    uint8_t a = 0;
    char t[112];
    const char *hint;
    switch (dm_i2ccensus_feed(&s_census, line, &a)) {
    case DM_CENSUS_NEW:
        hint = dm_i2c_hint(a);
        snprintf(t, sizeof t, "(i2c: 0x%02X answers%s%s)", a, hint[0] ? ": " : "", hint);
        bridge_log_text(t);
        break;
    case DM_CENSUS_LOST:
        snprintf(t, sizeof t, "(i2c: 0x%02X stopped answering: unplugged, unpowered or SDA/SCL swapped?)", a);
        bridge_log_text(t);
        break;
    case DM_CENSUS_BACK:
        snprintf(t, sizeof t, "(i2c: 0x%02X answers again)", a);
        bridge_log_text(t);
        break;
    default:
        break;
    }
}

/* Logic analyzer: the sampler's blocks into a capture in PSRAM (dm_la), in any port mode — the
 * camera reads the pads through the GPIO matrix whoever drives them (their inputs enabled). */
#define LA_MEM (32 * SN_BUF) /* 512 KB = 2 M samples = 0.5 s at 4 MS/s */
/* The analyzer's state and memory: armed / read by the USB task (remote.c) and the UI task, fed
 * by the sampler task — all under s_la_lock (dm_la_init clears s_la, a feed copies into s_la_mem). */
static dm_la_t s_la;
static volatile uint32_t s_la_seq;
static uint8_t *s_la_mem;
static SemaphoreHandle_t s_la_lock;

static bool la_busy(void)
{
    return s_la.state == DM_LA_ARMED || s_la.state == DM_LA_CAPTURING;
}

static uint8_t held_shown; /* which line the log last said is held low (sniff_task) */

static gdma_channel_handle_t s_dma;
static gdma_link_list_handle_t s_link;
static uint8_t *s_ring;            /* SN_DESC × SN_DESC_BYTES, PSRAM */
static intptr_t s_item0, s_item_step; /* the DMA nodes' addresses: node i = s_item0 + i × step */
static QueueHandle_t s_sn_q;       /* finished buffers (their index), from the EOF interrupt */
static volatile uint32_t s_sn_ovf; /* the reader fell behind: buffers not queued */

static bool IRAM_ATTR sn_eof_cb(gdma_channel_handle_t ch, gdma_event_data_t *ev, void *arg)
{
    (void)ch;
    (void)arg;
    uint16_t idx = (uint16_t)((ev->rx_eof_desc_addr - s_item0) / s_item_step);
    BaseType_t woken = pdFALSE;
    if (xQueueSendFromISR(s_sn_q, &idx, &woken) != pdTRUE && s_sn_on) {
        s_sn_ovf++; /* while the reader runs: it fell behind (not counted while it starts / stops) */
    }
    return woken == pdTRUE;
}

/* LCD_CAM + GDMA + the ring, once: a sequence of steps (dm_steps) each of which acquires one thing,
 * so a failure halfway releases exactly what was acquired (sn_cam_close) and the next try starts clean. */
static bool s_clk_held;

static bool sn_step_ring(void *c)
{
    (void)c;
    s_ring = heap_caps_aligned_alloc(64, SN_DESC * SN_DESC_BYTES, MALLOC_CAP_SPIRAM);
    return s_ring != NULL;
}
static void sn_undo_ring(void *c)
{
    (void)c;
    heap_caps_free(s_ring);
    s_ring = NULL;
}

static bool sn_step_queue(void *c)
{
    (void)c;
    s_sn_q = xQueueCreate(SN_DESC - 4, sizeof(uint16_t)); /* full a little before the DMA laps the reader */
    return s_sn_q != NULL;
}
static void sn_undo_queue(void *c)
{
    (void)c;
    if (s_sn_q) {
        vQueueDelete(s_sn_q);
        s_sn_q = NULL;
    }
}

static bool sn_step_clock(void *c)
{
    (void)c;
    PERIPH_RCC_ACQUIRE_ATOMIC(PERIPH_LCD_CAM_MODULE, ref_count) {
        if (ref_count == 0) {
            cam_ll_enable_bus_clock(0, true);
            cam_ll_reset_register(0);
        }
    }
    s_clk_held = true;
    return true;
}
static void sn_undo_clock(void *c)
{
    (void)c;
    if (!s_clk_held) {
        return;
    }
    s_clk_held = false;
    PERIPH_RCC_RELEASE_ATOMIC(PERIPH_LCD_CAM_MODULE, ref_count) {
        if (ref_count == 0) {
            cam_ll_enable_bus_clock(0, false);
        }
    }
}

static void sn_undo_dma(void *c)
{
    (void)c;
    if (s_dma) {
        gdma_disconnect(s_dma);
        gdma_del_channel(s_dma);
        s_dma = NULL;
    }
}
static bool sn_step_dma(void *c)
{
    (void)c;
    gdma_channel_alloc_config_t ac = {0};
    if (gdma_new_ahb_channel(&ac, NULL, &s_dma) != ESP_OK) {
        s_dma = NULL;
        return false;
    }
    const gdma_transfer_config_t tc = {.max_data_burst_size = 32, .access_ext_mem = true};
    const gdma_strategy_config_t sc = {.owner_check = false, .auto_update_desc = false};
    gdma_rx_event_callbacks_t cb = {.on_recv_eof = sn_eof_cb};
    if (gdma_connect(s_dma, GDMA_MAKE_TRIGGER(GDMA_TRIG_PERIPH_CAM, 0)) != ESP_OK ||
        gdma_config_transfer(s_dma, &tc) != ESP_OK || gdma_apply_strategy(s_dma, &sc) != ESP_OK ||
        gdma_register_rx_event_callbacks(s_dma, &cb, NULL) != ESP_OK) {
        sn_undo_dma(NULL);
        return false;
    }
    return true;
}

static void sn_undo_link(void *c)
{
    (void)c;
    if (s_link) {
        gdma_del_link_list(s_link);
        s_link = NULL;
    }
}
static bool sn_step_link(void *c)
{
    (void)c;
    const gdma_link_list_config_t lc = {.num_items = SN_DESC, .item_alignment = 4, .flags.check_owner = false};
    if (gdma_new_link_list(&lc, &s_link) != ESP_OK) {
        s_link = NULL;
        return false;
    }
    static gdma_buffer_mount_config_t mc[SN_DESC];
    for (int i = 0; i < SN_DESC; i++) {
        mc[i] = (gdma_buffer_mount_config_t){
            .buffer = s_ring + i * SN_DESC_BYTES,
            .buffer_alignment = 64,
            .length = SN_DESC_BYTES,
            .flags = {.mark_eof = 1, .mark_final = i == SN_DESC - 1 ? GDMA_FINAL_LINK_TO_HEAD : GDMA_FINAL_LINK_TO_DEFAULT},
        };
    }
    if (gdma_link_mount_buffers(s_link, 0, mc, SN_DESC, NULL) != ESP_OK) {
        sn_undo_link(NULL);
        return false;
    }
    s_item0 = (intptr_t)gdma_link_get_item_addr(s_link, 0);
    s_item_step = (intptr_t)gdma_link_get_item_addr(s_link, 1) - s_item0;
    return true;
}

static void sn_undo_pclk(void *c)
{
    (void)c;
    ledc_stop(LEDC_LOW_SPEED_MODE, SN_PCLK_CHANNEL, 0);
    const ledc_channel_config_t lch = {
        .speed_mode = LEDC_LOW_SPEED_MODE, .channel = SN_PCLK_CHANNEL, .deconfigure = true,
    };
    ledc_channel_config(&lch); /* errors ignored: not configured = nothing to release */
    ledc_timer_pause(LEDC_LOW_SPEED_MODE, SN_PCLK_TIMER);
    const ledc_timer_config_t lt = {.speed_mode = LEDC_LOW_SPEED_MODE, .timer_num = SN_PCLK_TIMER, .deconfigure = true};
    ledc_timer_config(&lt);
}
static bool sn_step_pclk(void *c)
{
    (void)c;
    /* a camera with a 4 MHz pixel clock of its own, 8 data bits, no frames: an EOF every buffer */
    LCD_CAM.lcd_clock.clk_en = 1; /* the module's clock gate (as the LCD drivers set it) */
    LCD_CAM.cam_ctrl.val = 0;
    cam_ll_select_clk_src(0, CAM_CLK_SRC_PLL160M);
    cam_ll_set_group_clock_coeff(0, 4, 0, 0); /* the camera's own clock, 40 MHz: it samples PCLK, so well above it */
    LCD_CAM.cam_ctrl.cam_vsync_filter_thres = 4;
    LCD_CAM.cam_ctrl.cam_vs_eof_en = 0; /* EOF after cam_rec_data_bytelen, not on VSYNC */
    LCD_CAM.cam_ctrl1.val = 0;
    LCD_CAM.cam_ctrl1.cam_rec_data_bytelen = SN_DESC_BYTES - 1;
    LCD_CAM.cam_rgb_yuv.val = 0;
    /* the pixel clock: LEDC at SN_HZ out on the unconnected pad, back in as PCLK */
    const ledc_timer_config_t lt = {
        .speed_mode = LEDC_LOW_SPEED_MODE,
        .timer_num = SN_PCLK_TIMER,
        .duty_resolution = LEDC_TIMER_1_BIT,
        .freq_hz = SN_HZ,
        .clk_cfg = LEDC_AUTO_CLK, /* the same choice as the backlight's timer (one clock for all) */
    };
    const ledc_channel_config_t lch = {
        .gpio_num = SN_PCLK_GPIO,
        .speed_mode = LEDC_LOW_SPEED_MODE,
        .channel = SN_PCLK_CHANNEL,
        .timer_sel = SN_PCLK_TIMER,
        .duty = 1, /* 50 % */
    };
    if (ledc_timer_config(&lt) != ESP_OK) {
        return false;
    }
    if (ledc_channel_config(&lch) != ESP_OK) {
        sn_undo_pclk(NULL);
        return false;
    }
    return true;
}

static void sn_undo_matrix(void *c)
{
    (void)c;
    /* the camera's inputs back to constants (the pads themselves stay as they are) */
    esp_rom_gpio_connect_in_signal(GPIO_MATRIX_CONST_ZERO_INPUT, CAM_PCLK_IDX, false);
    esp_rom_gpio_connect_in_signal(GPIO_MATRIX_CONST_ZERO_INPUT, CAM_H_ENABLE_IDX, false);
    esp_rom_gpio_connect_in_signal(GPIO_MATRIX_CONST_ZERO_INPUT, CAM_H_SYNC_IDX, false);
    esp_rom_gpio_connect_in_signal(GPIO_MATRIX_CONST_ZERO_INPUT, CAM_V_SYNC_IDX, false);
    for (int k = 0; k < 8; k++) {
        esp_rom_gpio_connect_in_signal(GPIO_MATRIX_CONST_ZERO_INPUT, CAM_DATA_IN0_IDX + k, false);
    }
}
static bool sn_step_matrix(void *c)
{
    (void)c;
    gpio_input_enable(SN_PCLK_GPIO);
    esp_rom_gpio_connect_in_signal(SN_PCLK_GPIO, CAM_PCLK_IDX, false);
    esp_rom_gpio_connect_in_signal(GPIO_MATRIX_CONST_ONE_INPUT, CAM_H_ENABLE_IDX, false);
    esp_rom_gpio_connect_in_signal(GPIO_MATRIX_CONST_ONE_INPUT, CAM_H_SYNC_IDX, false);
    /* VSYNC from the other unconnected pad, inverted: the camera records after the rising edge it
     * sees (the pad falling, sn_cam_start) — one endless frame. The pad is a strapping pin (VDD_SPI
     * at a chip reset): inverted it is high only for microseconds at a start, low all the time. */
    esp_rom_gpio_pad_select_gpio(SN_VSYNC_GPIO);
    gpio_set_direction(SN_VSYNC_GPIO, GPIO_MODE_INPUT_OUTPUT);
    gpio_set_level(SN_VSYNC_GPIO, 0);
    esp_rom_gpio_connect_in_signal(SN_VSYNC_GPIO, CAM_V_SYNC_IDX, true); /* inverted in the GPIO matrix */
    for (int k = 2; k < 8; k++) {
        esp_rom_gpio_connect_in_signal(GPIO_MATRIX_CONST_ZERO_INPUT, CAM_DATA_IN0_IDX + k, false);
    }
    return true;
}

/* In order of acquisition; released in reverse. */
static const dm_step_t sn_steps[] = {
    {"ring", sn_step_ring, sn_undo_ring},     {"queue", sn_step_queue, sn_undo_queue},
    {"bus clock", sn_step_clock, sn_undo_clock}, {"dma", sn_step_dma, sn_undo_dma},
    {"link list", sn_step_link, sn_undo_link}, {"pclk", sn_step_pclk, sn_undo_pclk},
    {"gpio matrix", sn_step_matrix, sn_undo_matrix},
};
#define SN_STEPS (sizeof sn_steps / sizeof sn_steps[0])

/* Releases whatever is held, in reverse order; safe at any time (also when nothing is). */
static void sn_cam_close(void)
{
    dm_steps_undo(sn_steps, SN_STEPS, NULL);
}

/* false when a step failed (named in the log); everything acquired before it is released again. */
static bool sn_cam_open(void)
{
    sn_cam_close(); /* whatever an earlier try left (nothing, normally) */
    int failed = dm_steps_run(sn_steps, SN_STEPS, NULL);
    if (failed >= 0) {
        char t[64];
        snprintf(t, sizeof t, "(port sampler: %s failed)", sn_steps[failed].name);
        bridge_log_text(t);
    }
    return failed < 0;
}

static void sn_cam_start(void)
{
    xQueueReset(s_sn_q);
    gdma_reset(s_dma);
    LCD_CAM.cam_ctrl1.cam_reset = 1;
    LCD_CAM.cam_ctrl1.cam_reset = 0;
    LCD_CAM.cam_ctrl1.cam_afifo_reset = 1;
    LCD_CAM.cam_ctrl1.cam_afifo_reset = 0;
    gdma_start(s_dma, (intptr_t)gdma_link_get_head_addr(s_link));
    gpio_set_level(SN_VSYNC_GPIO, 1); /* VSYNC (inverted) low… */
    LCD_CAM.cam_ctrl.cam_update = 1;
    LCD_CAM.cam_ctrl1.cam_start = 1;
    esp_rom_delay_us(10);
    gpio_set_level(SN_VSYNC_GPIO, 0); /* …and high: the frame starts, every PCLK from here is a sample */
}

static void sn_cam_stop(void)
{
    LCD_CAM.cam_ctrl1.cam_start = 0;
    gdma_stop(s_dma);
}

/* one byte per sample (bit 1 / bit 0) → 4 samples per byte, the first in the top bits */
static void sn_pack(const uint8_t *in, uint8_t *out, size_t samples)
{
    const uint32_t *w = (const uint32_t *)(const void *)in; /* the ring and every buffer are 64-byte aligned */
    for (size_t i = 0; i < samples / 16; i++) {
        uint32_t v0 = w[0], v1 = w[1], v2 = w[2], v3 = w[3]; /* 16 samples, one line of loads */
        w += 4;
        /* bytes b0..b3 (values 0..3) of a word → b0 b1 b2 b3 as 2-bit fields, b0 on top */
#define SN_P(v) (uint8_t)(((v) << 6 & 0xC0) | ((v) >> 4 & 0x30) | ((v) >> 14 & 0x0C) | ((v) >> 24 & 0x03))
        out[0] = SN_P(v0);
        out[1] = SN_P(v1);
        out[2] = SN_P(v2);
        out[3] = SN_P(v3);
#undef SN_P
        out += 4;
    }
}

/* The sampler's state: STOPPED until it is wanted, RUNNING while it samples, FAILED after its init
 * failed (no retry by itself: the next sniffer enable / LA arm from the host makes one new attempt). */
static volatile port_sampler_t s_samp = PORT_SAMPLER_STOPPED;

port_sampler_t port_sampler_state(void)
{
    return s_samp;
}

static void sniff_task(void *arg)
{
    (void)arg;
    static bool ready;
    static uint8_t *pk;
    static uint8_t part[SN_DESC_BYTES / 4];
    for (;;) {
        ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
        if (!s_sn_want && !la_busy()) {
            continue;
        }
        port_breadcrumb = 0xB0;
        if (!ready) {
            if (!pk) {
                pk = heap_caps_malloc(SN_BUF, MALLOC_CAP_INTERNAL);
            }
            ready = pk && sn_cam_open();
            if (!ready) {
                heap_caps_free(pk);
                pk = NULL;
                s_samp = PORT_SAMPLER_FAILED;
                bridge_log_text("(port sampler: no LCD_CAM / GDMA / memory)");
                xSemaphoreTake(s_la_lock, portMAX_DELAY); /* an armed capture will never start */
                if (la_busy()) {
                    s_la.state = DM_LA_IDLE;
                }
                xSemaphoreGive(s_la_lock);
                continue;
            }
        }
        /* the camera's data inputs from the bus pins; which line is which is found again on every start */
        s_swap = false;
        sn_route();
        port_breadcrumb = 0xB4;
        dm_i2csniff_init(&s_sn);
        dm_uartrx_init(&s_urx[0], SN_HZ, 115200, 0);
        dm_uartrx_init(&s_urx[1], SN_HZ, 115200, 1);
        dm_i2ccensus_init(&s_census);
        xSemaphoreTake(s_lock, portMAX_DELAY);
        dm_i2cwatch_init(&s_watch);
        xSemaphoreGive(s_lock);
        sn_cam_start();
        uint32_t ovf_seen = s_sn_ovf;
        size_t fill = 0, left = 0; /* bytes in pk; packed bytes of `part` not yet in pk */
        s_sn_on = true;
        s_samp = PORT_SAMPLER_RUNNING;
        held_shown = 0; /* a new start: the lines' state is reported afresh */
        port_breadcrumb = 0xB5;
        while (s_sn_want || la_busy()) {
            if (left == 0) {
                uint16_t idx;
                if (xQueueReceive(s_sn_q, &idx, pdMS_TO_TICKS(200)) != pdTRUE || idx >= SN_DESC) {
                    continue;
                }
                uint8_t *src = s_ring + idx * SN_DESC_BYTES;
                esp_cache_msync(src, SN_DESC_BYTES, ESP_CACHE_MSYNC_FLAG_DIR_M2C); /* written by DMA, not through the cache */
                sn_pack(src, part, SN_DESC_BYTES);
                left = sizeof part;
            }
            size_t n = SN_BUF - fill < left ? SN_BUF - fill : left;
            memcpy(pk + fill, part + sizeof part - left, n);
            fill += n;
            left -= n;
            if (fill < SN_BUF) {
                continue;
            }
            fill = 0;
            bool ovf = s_sn_ovf != ovf_seen;
            ovf_seen = s_sn_ovf;
            uint8_t *b = pk;

            xSemaphoreTake(s_la_lock, portMAX_DELAY);
            if (la_busy() && dm_la_feed(&s_la, b, SN_BUF)) {
                s_la_seq++;
            }
            xSemaphoreGive(s_la_lock);
            if (!s_sn_want) {
                continue; /* capturing only: no decoding */
            }
            port_breadcrumb = 0xB6;
            /* a line never high through a whole buffer (16 ms): held low, not clocking */
            uint32_t any4 = 0;
            for (size_t i = 0; i < SN_BUF / 4; i++) {
                any4 |= ((const uint32_t *)(const void *)b)[i];
            }
            uint8_t any = (uint8_t)(any4 | any4 >> 8 | any4 >> 16 | any4 >> 24);

            uint8_t held = (uint8_t)(((any & 0x55) == 0 ? 1 : 0) | ((any & 0xAA) == 0 ? 2 : 0));
            if (held != held_shown) {
                bridge_log_text(held == 0   ? "(i2c bus released)"
                                : held == 1 ? "(i2c bus: SCL held low)"
                                : held == 2 ? "(i2c bus: SDA held low)"
                                            : "(i2c bus: SCL and SDA held low: driven low, no pull-ups or not powered?)");
                held_shown = held;
            }
            /* the samples are continuous; only an overrun of the DMA ring loses some, and what was
             * in flight there would decode as garbage */
            if (ovf) {
                if (dm_i2csniff_gap(&s_sn)) {
                    s_sn_cut++;
                }
                for (int k = 0; k < 2; k++) {
                    dm_uartrx_gap(&s_urx[k]);
                }
            }
            dm_i2csniff_feed(&s_sn, b, SN_BUF, sn_emit, NULL);
            for (int k = 0; k < 2; k++) {
                dm_uartrx_feed(&s_urx[k], b, SN_BUF, urx_emit, (void *)(intptr_t)k);
            }
            if (dm_i2csniff_lines(&s_sn) == DM_LINES_SWAPPED) {
                s_swap = !s_swap;
                sn_route();
                dm_i2csniff_init(&s_sn); /* what was decoded so far was the wrong way round */
                s_slave_restart = s_slave;
                bool grove = bridge_get_grove();
                bridge_log_text(s_swap ? (grove ? "(i2c: SDA on pin 1, SCL on pin 2 here: decoding them that way)"
                                                : "(i2c: SDA on D6, SCL on D7 here: decoding them that way)")
                                       : "(i2c: SCL on pin 1 / D6 again)");
            }
            port_breadcrumb = 0xB7;
        }
        sn_cam_stop();
        s_sn_on = false;
        s_samp = PORT_SAMPLER_STOPPED;
    }
}

static void sniff_enable(bool on)
{
    if (!s_sn_task) {
        xTaskCreatePinnedToCore(sniff_task, "sniff", 4096, NULL, 4, &s_sn_task, 0); /* not core 1: next to the power sampler it kept up with a quarter of the blocks */
    }
    s_sn_want = on;
    if (on) {
        if (s_samp == PORT_SAMPLER_FAILED) {
            s_samp = PORT_SAMPLER_STOPPED; /* one clean new attempt */
        }
        xTaskNotifyGive(s_sn_task);
    }
}

/* ── I2C device (emulation): I2C0 as a slave ─────────────────────────────────
 * I2C0 only reads the calibration EEPROM at boot (calib.c deletes that bus), so it is free here and
 * gets other pins: SDA IO43, SCL IO44 — the EEPROM's IO1 / IO2 are never touched. i2cslave.c answers
 * in its interrupt, byte by byte, from dm_i2cemu (the slave stretches SCL meanwhile; nRF52 TWIM and
 * most masters wait). s_emu is shared with that interrupt: s_emu_mux, held only for copies. */
static dm_i2cemu_t s_emu;
static portMUX_TYPE s_emu_mux = portMUX_INITIALIZER_UNLOCKED;
static int s_emu_kind = DM_EMU_DS3231;
static uint8_t s_emu_addr; /* 0 = the kind's default */
static TaskHandle_t s_emu_task;

static uint64_t now_s(void)
{
    return (uint64_t)(esp_timer_get_time() / 1000000);
}

static void emu_write(const uint8_t *d, size_t n, void *arg)
{
    (void)arg;
    portENTER_CRITICAL_ISR(&s_emu_mux);
    dm_i2cemu_rx(&s_emu, d, n, now_s());
    portEXIT_CRITICAL_ISR(&s_emu_mux);
}

static size_t emu_read(uint8_t *out, size_t cap, void *arg)
{
    (void)arg;
    portENTER_CRITICAL_ISR(&s_emu_mux);
    size_t n = dm_i2cemu_tx(&s_emu, out, cap, now_s());
    portEXIT_CRITICAL_ISR(&s_emu_mux);
    return n;
}

static void emu_done(size_t n, void *arg)
{
    (void)arg;
    portENTER_CRITICAL_ISR(&s_emu_mux);
    dm_i2cemu_read_done(&s_emu, n);
    portEXIT_CRITICAL_ISR(&s_emu_mux);
}

static void emu_stop(void)
{
    if (s_slave) {
        i2cs_stop();
        s_slave = false;
        pins_config(GPIO_MODE_INPUT); /* nothing of ours drives the bus any more */
    }
}

static void emu_start(void)
{
    if (s_slave) { /* a restart: between two transfers (i2cs_stop_if_idle), at most 100 ms later */
        bool idle = false;
        for (int i = 0; i < 100 && !(idle = i2cs_stop_if_idle(false)); i++) {
            vTaskDelay(1);
        }
        if (!idle) {
            i2cs_stop_if_idle(true);
            bridge_log_text("(i2c device: restarted in the middle of a transfer)");
        }
    }
    emu_stop();
    portENTER_CRITICAL(&s_emu_mux);
    uint8_t addr = s_emu.addr;
    portEXIT_CRITICAL(&s_emu_mux);
    esp_err_t e = i2cs_start(s_swap ? I2C_SCL : I2C_SDA, s_swap ? I2C_SDA : I2C_SCL, addr, pullups_on(), emu_write,
                             emu_read, emu_done, NULL);
    if (e != ESP_OK) {
        ESP_LOGE(TAG, "I2C slave: %s", esp_err_to_name(e));
        return;
    }
    s_slave = true;
    /* the sniffer keeps listening: its inputs come from the same pads */
    sn_route();
    ESP_LOGI(TAG, "emulating %s at 0x%02X", dm_emu_name[s_emu_kind], addr);
}

static void emu_task(void *arg)
{
    (void)arg;
    for (;;) {
        ulTaskNotifyTake(pdTRUE, pdMS_TO_TICKS(100));
        if (s_emu_want && (!s_slave || s_slave_restart)) {
            s_slave_restart = false;
            emu_start();
        } else if (!s_emu_want && s_slave) {
            emu_stop();
        }
    }
}

static void emu_enable(bool on)
{
    if (!s_emu_task) {
        xTaskCreatePinnedToCore(emu_task, "i2cemu", 3072, NULL, 6, &s_emu_task, 0);
    }
    s_emu_want = on;
    if (on && s_slave) { /* a new kind / address: restart */
        s_slave_restart = true;
    }
    xTaskNotifyGive(s_emu_task);
}

/* Values are set on a copy (the Bosch ones search raw values: ~1 ms, too long with interrupts off)
 * and what that changed goes back into s_emu — the interrupt's pointer / command state stays. */
void port_emu_set(int kind, int addr, uint32_t unix_s, const float v[DM_EMU_VALUES])
{
    static dm_i2cemu_t before, after; /* under s_lock */
    if (!s_lock || kind < 0 || kind >= DM_EMU_KINDS) {
        return;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    bool restart = kind != s_emu_kind || (addr > 0 && addr != s_emu_addr);
    s_emu_addr = addr > 0 ? (uint8_t)addr : kind != s_emu_kind ? 0 : s_emu_addr; /* another kind: its default */
    s_emu_kind = kind;
    if (restart) {
        portENTER_CRITICAL(&s_emu_mux);
        uint32_t keep = s_emu.time_set ? dm_i2cemu_time(&s_emu, now_s()) : 0;
        portEXIT_CRITICAL(&s_emu_mux);
        dm_i2cemu_init(&after, (dm_emu_kind_t)kind, s_emu_addr);
        if (keep) {
            dm_i2cemu_set_time(&after, keep, now_s());
        }
        portENTER_CRITICAL(&s_emu_mux);
        s_emu = after;
        portEXIT_CRITICAL(&s_emu_mux);
    }
    portENTER_CRITICAL(&s_emu_mux);
    before = s_emu;
    portEXIT_CRITICAL(&s_emu_mux);
    after = before;
    if (unix_s && after.kind == DM_EMU_DS3231) {
        dm_i2cemu_set_time(&after, unix_s, now_s());
    }
    for (int i = 0; v && i < DM_EMU_VALUES; i++) {
        dm_i2cemu_set(&after, i, v[i]); /* NaN / unused: kept */
    }
    portENTER_CRITICAL(&s_emu_mux);
    memcpy(s_emu.v, after.v, sizeof s_emu.v);
    memcpy(s_emu.meas, after.meas, sizeof s_emu.meas);
    for (size_t i = 0; i < sizeof s_emu.reg; i++) {
        if (after.reg[i] != before.reg[i]) {
            s_emu.reg[i] = after.reg[i];
        }
    }
    for (size_t i = 0; i < 256; i++) {
        if (after.w[i] != before.w[i]) {
            s_emu.w[i] = after.w[i];
        }
    }
    s_emu.offset_s = after.offset_s;
    s_emu.time_set = after.time_set;
    portEXIT_CRITICAL(&s_emu_mux);
    xSemaphoreGive(s_lock);
    if (restart && s_emu_want) {
        s_slave_restart = true;
        xTaskNotifyGive(s_emu_task);
    }
}

int port_emu_kind(void)
{
    return s_emu_kind;
}

bool port_la_arm(int trigger, size_t bytes)
{
    if (trigger < 0 || trigger >= DM_LA_TRIGGERS || !s_lock) {
        return false;
    }
    if (s_samp == PORT_SAMPLER_FAILED) {
        s_samp = PORT_SAMPLER_STOPPED; /* an error now; the next arm makes one clean new attempt */
        return false;
    }
    xSemaphoreTake(s_la_lock, portMAX_DELAY);
    if (!s_la_mem) {
        s_la_mem = heap_caps_malloc(LA_MEM, MALLOC_CAP_SPIRAM);
        if (!s_la_mem) {
            xSemaphoreGive(s_la_lock);
            return false;
        }
    }
    if (bytes < (trigger == DM_LA_TRIG_NOW ? SN_BUF : 2 * SN_BUF) || bytes > LA_MEM) {
        bytes = LA_MEM;
    }
    dm_la_init(&s_la, s_la_mem, bytes, SN_BUF);
    dm_la_arm(&s_la, (dm_la_trigger_t)trigger);
    xSemaphoreGive(s_la_lock);
    if (!s_sn_task) {
        xTaskCreatePinnedToCore(sniff_task, "sniff", 4096, NULL, 4, &s_sn_task, 0); /* not core 1: next to the power sampler it kept up with a quarter of the blocks */
    }
    xTaskNotifyGive(s_sn_task); /* starts the sampler if the sniffer is not running it */
    return true;
}

void port_la_status(port_la_status_t *out)
{
    if (!s_la_lock) {
        memset(out, 0, sizeof *out);
        return;
    }
    xSemaphoreTake(s_la_lock, portMAX_DELAY);
    out->state = (uint8_t)s_la.state;
    out->trigger = (uint8_t)s_la.trigger;
    out->len = (uint32_t)s_la.len;
    out->trig = (uint32_t)s_la.trig;
    out->rate_hz = SN_HZ;
    out->block = SN_BUF;
    out->cap = (uint32_t)s_la.cap;
    out->seq = s_la_seq;
    out->sampler = (uint8_t)s_samp;
    xSemaphoreGive(s_la_lock);
}

/* The finished capture in place (the UI draws it before it arms the next one: the sampler does
 * not write into a DONE capture). */
const uint8_t *port_la_data(port_la_status_t *st)
{
    port_la_status(st);
    return st->state == DM_LA_DONE ? s_la_mem : NULL;
}

size_t port_la_read(uint32_t off, uint8_t *out, size_t n)
{
    if (!s_la_lock) {
        return 0;
    }
    xSemaphoreTake(s_la_lock, portMAX_DELAY);
    if (s_la.state != DM_LA_DONE || off >= s_la.len) {
        xSemaphoreGive(s_la_lock);
        return 0;
    }
    if (n > s_la.len - off) {
        n = s_la.len - off;
    }
    memcpy(out, s_la_mem + off, n);
    xSemaphoreGive(s_la_lock);
    return n;
}

size_t port_i2c_explain(const char *line, char *out, size_t cap)
{
    if (!s_lock) {
        return 0;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    dm_i2cwatch_explain(&s_watch, line, out, cap);
    xSemaphoreGive(s_lock);
    ascii_only(out, cap); /* the display's font has no arrows */
    return strlen(out);
}

uint32_t port_sniff_count(void)
{
    return s_sn_lines;
}

/* ── task ─────────────────────────────────────────────────────────────── */

static void port_task(void *arg)
{
    (void)arg;
    for (;;) {
        dm_port_mode_t mode;
        dm_io_type_t io;
        xSemaphoreTake(s_lock, portMAX_DELAY);
        mode = s_mode;
        io = s_io;
        dm_i2c_role_t role = s_role;
        xSemaphoreGive(s_lock);
        static uint32_t io_gen;
        if (mode == DM_PORT_I2C && role != DM_I2C_MASTER) {
            vTaskDelay(pdMS_TO_TICKS(20));
        } else if (mode == DM_PORT_I2C) {
            uint32_t gen = s_gen;
            i2c_cycle(gen);
            for (int i = 0; i < I2C_PERIOD_MS / 10 && gen == s_gen; i++) {
                run_raw();
                vTaskDelay(pdMS_TO_TICKS(10));
            }
        } else if (mode == DM_PORT_IO) {
            uint32_t gen = s_gen;
            bool fresh = gen != io_gen;
            io_gen = gen;
            io_levels(fresh);
            switch (io) {
            case DM_IO_DHT:
                io_dht();
                for (int i = 0; i < 200 && gen == s_gen; i++) { /* a DHT wants ≥ 2 s between reads */
                    io_levels(false);
                    vTaskDelay(pdMS_TO_TICKS(10));
                }
                break;
            case DM_IO_ULTRASONIC:
                io_ultrasonic();
                vTaskDelay(pdMS_TO_TICKS(150));
                break;
            case DM_IO_OUTPUT:
                gpio_set_level(IO_PIN1, s_io_out);
                vTaskDelay(pdMS_TO_TICKS(50));
                break;
            default:
                vTaskDelay(pdMS_TO_TICKS(100));
                break;
            }
        } else {
            io_gen = 0;
            vTaskDelay(pdMS_TO_TICKS(50));
        }
    }
}

/* ── API ──────────────────────────────────────────────────────────────── */

void port_init(void)
{
    s_lock = xSemaphoreCreateMutex();
    s_la_lock = xSemaphoreCreateMutex();
    dm_i2cemu_init(&s_emu, (dm_emu_kind_t)s_emu_kind, 0);
    counters_init();
    xTaskCreatePinnedToCore(port_task, "port", 4096, NULL, 3, NULL, 0);
}

void port_set(bool grove, dm_port_mode_t mode, dm_io_type_t io, dm_i2c_role_t role)
{
    if (!s_lock) {
        return;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    dm_port_mode_t was_mode = s_mode;
    dm_i2c_role_t was_role = s_role;
    xSemaphoreGive(s_lock);
    bool was_grove = bridge_get_grove();
    dm_port_enter(was_grove, was_mode, grove, mode, &role); /* XIAO: arrive as the sniffer */
    dm_port_normalize(grove, &mode, &io, &role);
    s_master_pu = !grove && mode == DM_PORT_I2C && role == DM_I2C_MASTER;
    s_mbus = &s_bus; /* the wiring is found again */
    if (grove || mode == DM_PORT_UART) {
        s_pullup = false; /* the pull-ups belong to the XIAO port's I2C / IO: off when it leaves them */
    }
    bool sniff = mode == DM_PORT_I2C && role != DM_I2C_MASTER;
    bool device = mode == DM_PORT_I2C && role == DM_I2C_DEVICE;
    /* the device role chosen again (each `dmctl i2c device …`): the slave keeps its pins and goes on —
     * reconfiguring them cut a transfer in flight (a STOP inside a byte, see i2cs_stop_if_idle) */
    bool device_kept = s_slave && dm_port_keeps_device(was_grove, was_mode, was_role, grove, mode, role);
    if (!device && s_slave) {
        /* the emulator's task releases the pins (gpio reset): wait for it before anything else
         * takes them, or it would reset them under the UART / the next mode */
        s_emu_want = false;
        xTaskNotifyGive(s_emu_task);
        for (int i = 0; i < 30 && s_slave; i++) {
            vTaskDelay(pdMS_TO_TICKS(10));
        }
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    bool was_uart = s_mode == DM_PORT_UART;
    if (mode != DM_PORT_UART && was_uart) {
        bridge_attach(false);
    }
    bridge_set_grove(grove); /* the mux after the UART left the pins, before it comes back */
    if (!sniff) {
        sniff_enable(false);
    }
    if ((mode == DM_PORT_I2C && !sniff) || (mode == DM_PORT_IO && io != DM_IO_LEVELS)) {
        pins_config(GPIO_MODE_INPUT_OUTPUT_OD); /* released (1) = pulled up; only ever driven low */
        if (mode == DM_PORT_IO) {
            gpio_set_direction(IO_PIN2, GPIO_MODE_INPUT); /* pin 2 stays an input */
        }
    } else if (mode != DM_PORT_UART && !device_kept) {
        pins_config(GPIO_MODE_INPUT);
    } else if (mode == DM_PORT_UART && !was_uart) {
        bridge_attach(true);
    }
    if (sniff) {
        sniff_enable(true);
    }
    if (!device_kept) {
        emu_enable(device);
    }
    if (mode != s_mode || io != s_io || role != s_role) {
        ESP_LOGI(TAG, "%s %s %s", grove ? "Grove" : "XIAO", dm_port_mode_name[mode],
                 mode == DM_PORT_IO ? dm_io_type_name[io] : mode == DM_PORT_I2C ? dm_i2c_role_name[role] : "");
        s_sn_lines = 0;
        s_ndev = 0;
        s_bus_note[0] = 0;
        s_io_text[0] = 0;
        s_io_short[0] = 0;
        s_io_out = true;
    }
    s_mode = mode;
    s_io = io;
    s_role = role;
    s_gen++;
    xSemaphoreGive(s_lock);
}

void port_get(bool *grove, dm_port_mode_t *mode, dm_io_type_t *io, dm_i2c_role_t *role)
{
    *grove = bridge_get_grove();
    if (!s_lock) {
        *mode = DM_PORT_UART;
        *io = DM_IO_LEVELS;
        *role = DM_I2C_MASTER;
        return;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    *mode = s_mode;
    *io = s_io;
    *role = s_role;
    xSemaphoreGive(s_lock);
}

void port_io_out(bool high)
{
    s_io_out = high;
}

bool port_i2c_request(uint8_t addr, const uint8_t *w, size_t wn, size_t rn)
{
    if (!s_lock || wn > PORT_I2C_MAX || rn > PORT_I2C_MAX || addr > 0x7F) {
        return false;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    bool ok = s_mode == DM_PORT_I2C && s_role == DM_I2C_MASTER && !s_raw.pending;
    if (ok) {
        s_raw.addr = addr;
        memcpy(s_raw.w, w, wn);
        s_raw.wn = (uint8_t)wn;
        s_raw.rn = (uint8_t)rn;
        s_raw.pending = true;
    }
    xSemaphoreGive(s_lock);
    return ok;
}

size_t port_i2c_result(uint8_t *out, size_t cap)
{
    if (!s_lock || cap < 3) {
        return 0;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    out[0] = s_raw.seq;
    out[1] = s_raw.pending ? 0xFF : s_raw.status;
    out[2] = s_raw.rn;
    size_t n = s_raw.rn < cap - 3 ? s_raw.rn : cap - 3;
    memcpy(out + 3, s_raw.r, n);
    xSemaphoreGive(s_lock);
    return 3 + n;
}

size_t port_live_text(char *out, size_t cap)
{
    if (cap == 0) {
        return 0;
    }
    out[0] = 0;
    if (!s_lock) {
        return 0;
    }
    size_t n = 0;
#define PUT(...)                                                                                                 \
    do {                                                                                                         \
        int w_ = snprintf(out + n, cap - n, __VA_ARGS__);                                                        \
        n += w_ < 0 ? 0 : (size_t)w_ < cap - n ? (size_t)w_ : cap - n - 1;                                       \
    } while (0)
    xSemaphoreTake(s_lock, portMAX_DELAY);
    switch (s_mode) {
    case DM_PORT_I2C:
        if (s_role == DM_I2C_DEVICE) {
            static dm_i2cemu_t e; /* under s_lock */
            portENTER_CRITICAL(&s_emu_mux);
            e = s_emu;
            portEXIT_CRITICAL(&s_emu_mux);
            char line[96];
            dm_i2cemu_text(&e, line, sizeof line);
            PUT("emulating %s\n", line);
            if (e.kind == DM_EMU_DS3231) {
                dm_civil_t c;
                dm_civil_from_unix(dm_i2cemu_time(&e, now_s()), &c);
                PUT("%04d-%02d-%02d %02d:%02d:%02d UTC%s\n", c.year, c.month, c.day, c.hour, c.min, c.sec,
                    e.time_set ? "" : " (not set: dmctl i2c device ds3231)");
            }
            i2cs_stats_t st;
            i2cs_get_stats(&st);
            PUT("%lu reads (%lu bytes), %lu writes%s\n", (unsigned long)st.reads, (unsigned long)st.bytes_read,
                (unsigned long)st.writes, st.overruns ? ", read past the answer" : "");
        }
        if (s_role != DM_I2C_MASTER) {
            size_t before = n;
            n += dm_i2cwatch_text(&s_watch, out + n, cap - n);
            for (uint8_t a = 0x08; a <= 0x77; a++) { /* who stopped answering */
                if (dm_i2ccensus_lost(&s_census, a)) {
                    PUT("0x%02X LOST: unplugged / unpowered / SDA-SCL swapped?\n", a);
                }
            }
            if (n == before) {
                PUT("listening… nothing answered yet\n");
            }
            PUT("%lu transactions", (unsigned long)s_sn_lines);
            if (s_sn_ovf) { /* the sampler's reader fell a whole ring behind (a busy CPU): samples lost */
                PUT("  %lu overruns, %lu cut", (unsigned long)s_sn_ovf, (unsigned long)s_sn_cut);
            }
            PUT("%s\n", s_swap ? (bridge_get_grove() ? "  SCL = pin 2" : "  SCL = D7") : "");
            break;
        }
        if (s_bus_note[0]) {
            PUT("%s\n", s_bus_note);
        }
        if (s_ndev == 0 && !strstr(s_bus_note, "stuck") && !strstr(s_bus_note, "using it")) {
            PUT("no device answers 0x08-0x77\n");
        }
        if (!bridge_get_grove()) {
            PUT("(SCL = D%d, SDA = D%d, 100 kHz)\n", s_mbus == &s_bus ? 6 : 7, s_mbus == &s_bus ? 7 : 6);
        } else if (s_ndev == 0) {
            PUT("(pin 1 SCL, pin 2 SDA, 100 kHz)\n");
        }
        for (int i = 0; i < s_ndev; i++) {
            const i2c_found_t *d = &s_dev[i];
            PUT("0x%02X %s%s%s\n", d->addr, d->name[0] ? d->name : "?", d->value[0] ? "  " : "", d->value);
        }
        break;
    case DM_PORT_IO: {
        bool grove = bridge_get_grove();
        const char *name[2] = {grove ? "pin 1" : "D6", grove ? "pin 2" : "D7"};
        if (s_io == DM_IO_OUTPUT) {
            PUT("%s output: %s\n(wheel: CW high, CCW low)\n", name[0], s_io_out ? "H (released)" : "L (driven)");
        } else if (s_io != DM_IO_LEVELS) {
            PUT("%s\n", s_io_text[0] ? s_io_text : "measuring...");
        }
        for (int i = (s_io == DM_IO_LEVELS ? 0 : 1); i < 2; i++) {
            char f[16];
            if (s_freq[i] > 0) {
                dm_fmt_si(f, sizeof f, s_freq[i], "Hz");
            } else {
                snprintf(f, sizeof f, "0 Hz");
            }
            PUT("%s  %c  %s  %lu edges\n", name[i], s_level[i] ? 'H' : 'L', f, (unsigned long)s_rise_total[i]);
        }
        break;
    }
    default:
        break;
    }
    xSemaphoreGive(s_lock);
#undef PUT
    return n;
}

size_t port_tile_text(char *out, size_t cap)
{
    if (cap == 0) {
        return 0;
    }
    int n = 0;
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (s_mode == DM_PORT_I2C && s_role != DM_I2C_MASTER) {
        n = snprintf(out, cap, "%s %lu", dm_i2c_role_name[s_role], (unsigned long)s_sn_lines);
    } else if (s_mode == DM_PORT_I2C) {
        if (strstr(s_bus_note, "stuck") && !strstr(s_bus_note, "recovered")) {
            n = snprintf(out, cap, "bus stuck");
        } else if (s_ndev == 1 && s_dev[0].value[0]) {
            n = snprintf(out, cap, "%.10s", s_dev[0].name);
        } else {
            n = snprintf(out, cap, "%d device%s", s_ndev, s_ndev == 1 ? "" : "s");
        }
    } else if (s_io == DM_IO_LEVELS) {
        n = snprintf(out, cap, "%c %c", s_level[0] ? 'H' : 'L', s_level[1] ? 'H' : 'L');
    } else if (s_io == DM_IO_OUTPUT) {
        n = snprintf(out, cap, "out %c", s_io_out ? 'H' : 'L');
    } else {
        n = snprintf(out, cap, "%s", s_io_short[0] ? s_io_short : dm_io_type_name[s_io]);
    }
    xSemaphoreGive(s_lock);
    return n < 0 ? 0 : (size_t)n < cap ? (size_t)n : cap - 1;
}

void port_set_pullups(bool on)
{
    s_pullup = on;
    if (!s_lock) {
        return;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    bool apply = s_mode != DM_PORT_UART; /* UART: the driver owns the pads (its RX has a pull-up) */
    xSemaphoreGive(s_lock);
    if (apply) {
        if (pullups_on()) {
            gpio_pullup_en(PIN_UART_TX);
            gpio_pullup_en(PIN_UART_RX);
        } else {
            gpio_pullup_dis(PIN_UART_TX);
            gpio_pullup_dis(PIN_UART_RX);
        }
    }
}

bool port_get_pullups(void)
{
    bool mode_ok;
    xSemaphoreTake(s_lock, portMAX_DELAY);
    mode_ok = s_mode != DM_PORT_UART;
    xSemaphoreGive(s_lock);
    /* the user's XIAO+PU choice (stored in the settings); the master on XIAO adds its own on top */
    return s_pullup && mode_ok && !bridge_get_grove();
}

static volatile int64_t s_la_host_us;

void port_la_host(void)
{
    s_la_host_us = esp_timer_get_time();
}

bool port_la_host_busy(void)
{
    int64_t t = s_la_host_us;
    return t && esp_timer_get_time() - t < PORT_LA_HOST_MS * 1000LL;
}

bool port_sampling(void)
{
    return s_sn_on;
}
