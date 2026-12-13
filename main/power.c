/*
 * Fast INA228 sampler.
 *
 * INA228 runs continuous shunt+bus conversions without averaging (VSHUNT 150 µs + VBUS 50 µs: a
 * conversion every ~210 µs, ≈ 4.8 kS/s). Its ALERT pin (CNVR) marks each finished conversion; the
 * task waits for it blocked (the GPIO interrupt notifies it), reads DIAG_ALRT, which ends the alert,
 * then VSHUNT (VBUS every VBUS_EVERY samples) — one sample per conversion, none twice, and core 1
 * is free in between for TinyUSB, the stream and the rest. The CURRENT register is derived in
 * software (dm_ina228_current_raw_from_vshunt — verified on HW to ≤ 1 LSB), so SHUNT_CAL is never
 * rewritten on range changes and there is no stale-CURRENT race. Per sample the stock conversion
 * applies (polynomials + clamps + EEPROM, dm_current), the range comes from MOS1/MOS2 read with
 * the sample, samples right after a range switch are blanked (dm_blank).
 *
 * The reads poll the I2C controller (ina228.c): ~71 µs each at 1 MHz instead of ~182 µs through the
 * IDF driver, whose interrupt / semaphore / task switch per read also made the sampler sensitive
 * to the port sampler's PSRAM traffic (3.9 → 3.2 kS/s in I2C mode; now 4.76 → 4.65 kS/s).
 * alert_rate in the sampler status counts the ALERT edges (a conversion during a late sample has
 * none), sample_rate the samples read.
 *
 * With streaming enabled every sample also goes to the PC (stream.c).
 * Every sample feeds the session statistics (charge/energy with µs timestamps) and the
 * 200 ms display window (mean of all samples instead of stock's 10 reads, plus min/max).
 */
#include "power.h"

#include <stdatomic.h>
#include <string.h>

#include "board.h"
#include "calib.h"
#include "dm_ina228.h"
#include "dm_ui.h"
#include "dm_sampler.h"
#include "driver/gpio.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "ina228.h"
#include "ota.h"
#include "stream.h"

static const char *TAG = "power";

#define SAMPLER_I2C_HZ 1000000
/* MODE=0xB (continuous shunt+bus), VBUSCT=0 (50 µs), VSHCT=2 (150 µs), VTCT=0, AVG=0 (1) */
#define ADC_CONFIG_FAST 0xB080
#define VBUS_EVERY 16         /* bus voltage changes slowly — save I²C time */
#define BLANK_SAMPLES 2       /* samples replaced after a MOS range switch */
#define WINDOW_US 200000      /* display window (5 Hz like stock) */
#define REINIT_US 2000000

/* Display: EMA α 0.2 @ 5 Hz (τ ~1 s); a jump > 10 % (and > 1 mV / 2 µA / 10 µW) is taken over immediately. */
#define DISP_ALPHA 0.2
#define DISP_JUMP_REL 0.10

/* Graph time bases: one column (= pixel) per bin, DM_CHART_COLS columns on screen
 * → 2.4 s, 12 s, 60 s, 5 min windows. All are fed all the time, so switching keeps history. */
static const uint32_t k_chart_bin_us[DM_CHART_TIMEBASES] = {10000, 50000, 250000, 1250000};
static dm_chart_t s_chart[DM_CHART_TIMEBASES];
static volatile float s_peak;
static volatile dm_comp_mode_t s_comp_mode = DM_COMP_DEFAULT;

static dm_calib_t s_calib;
static power_snapshot_t s_snap;
static SemaphoreHandle_t s_lock;
static atomic_bool s_reset_req;
static atomic_bool s_stop_req; /* the statistics window is stopped (power_stop_stats); a reset clears it */

static TaskHandle_t s_task;
static volatile uint32_t s_alerts;

static void alert_isr(void *arg)
{
    (void)arg;
    s_alerts++;
    BaseType_t woken = pdFALSE;
    vTaskNotifyGiveFromISR(s_task, &woken);
    portYIELD_FROM_ISR(woken);
}

/* Until the next conversion is ready (ALERT low); false after `ms` without one. A notification can
 * be stale: an edge during the previous sample whose conversion that sample's DIAG_ALRT read then
 * ended too — so the level decides, the notification only wakes. */
static bool wait_conversion(uint32_t ms)
{
    TickType_t end = xTaskGetTickCount() + pdMS_TO_TICKS(ms);
    while (gpio_get_level(PIN_INA_ALERT) != 0) {
        TickType_t now = xTaskGetTickCount();
        if (now >= end || ulTaskNotifyTake(pdTRUE, end - now) == 0) {
            return gpio_get_level(PIN_INA_ALERT) == 0;
        }
    }
    return true;
}

static void sampler_task(void *arg)
{
    (void)arg;
    s_task = xTaskGetCurrentTaskHandle();
    /* ALERT: open drain with a pull-up on the board, low = a conversion is ready */
    gpio_config_t io = {.pin_bit_mask = 1ULL << PIN_INA_ALERT, .mode = GPIO_MODE_INPUT,
                        .pull_up_en = GPIO_PULLUP_ENABLE, .intr_type = GPIO_INTR_NEGEDGE};
    gpio_config(&io);
    esp_err_t isr = gpio_install_isr_service(0); /* here: its interrupt on core 1, next to this task */
    if (isr == ESP_OK || isr == ESP_ERR_INVALID_STATE) {
        gpio_isr_handler_add(PIN_INA_ALERT, alert_isr, NULL);
    }
    bool ina_ok = ina228_init(SAMPLER_I2C_HZ, ADC_CONFIG_FAST, true) == ESP_OK;
    uint64_t last_init = (uint64_t)esp_timer_get_time();

    dm_blank_t blank;
    dm_blank_init(&blank, BLANK_SAMPLES);
    dm_window_t win;
    dm_window_reset(&win);
    dm_stats_t stats;
    dm_stats_reset(&stats);
    bool v_init = false, i_init = false, p_init = false;
    double disp_v = 0, disp_i = 0, disp_p = 0;
    double bus_uV = 0;
    uint32_t n = 0, errors = 0, blanked = 0;
    uint64_t win_start = (uint64_t)esp_timer_get_time();
    uint32_t alerts_seen = s_alerts;
    dm_range_t range = DM_RANGE_INVALID;
    static dm_stream_packer_t packer; /* 0.5 KB, off the task stack */
    static uint8_t frame[DM_STREAM_FRAME_SIZE];
    dm_stream_begin(&packer, stream_session());

    for (;;) {
        ota_health_sampler_loop(); /* the loop runs, whatever the INA228 answers: it counts for the image's health */
        if (!ina_ok) {
            vTaskDelay(pdMS_TO_TICKS(100));
            uint64_t t = (uint64_t)esp_timer_get_time();
            if (t - last_init >= REINIT_US) {
                ina_ok = ina228_init(SAMPLER_I2C_HZ, ADC_CONFIG_FAST, true) == ESP_OK;
                last_init = t;
            }
            xSemaphoreTake(s_lock, portMAX_DELAY);
            s_snap.ina_ok = ina_ok;
            xSemaphoreGive(s_lock);
            continue;
        }

        if (!wait_conversion(20)) {
            if (++errors % 100 == 1) {
                ESP_LOGW(TAG, "no conversion from the INA228 (total %lu)", (unsigned long)errors);
            }
            uint16_t diag; /* a missed alert stays asserted until DIAG_ALRT is read: clear it */
            ina228_read16_fast(INA228_REG_DIAG_ALRT, &diag);
            if (errors % 50 == 0) {
                ina_ok = false;
            }
            continue;
        }
        /* DIAG_ALRT first: it ends the alert as early as possible, so a sample that also reads
         * VBUS cannot overlap the next conversion's alert; VSHUNT is rewritten only by that next
         * conversion (~210 µs later) */
        uint16_t diag;
        esp_err_t err = ina228_read16_fast(INA228_REG_DIAG_ALRT, &diag);
        range = dm_range_from_mos(gpio_get_level(PIN_MOS1), gpio_get_level(PIN_MOS2));
        uint32_t raw_v = 0;
        if (err == ESP_OK) {
            err = ina228_read24(INA228_REG_VSHUNT, &raw_v);
        }
        uint32_t raw_b = 0;
        bool vbus_fresh = err == ESP_OK && (n % VBUS_EVERY) == 0;
        if (vbus_fresh) {
            err = ina228_read24(INA228_REG_VBUS, &raw_b);
            if (err == ESP_OK) {
                bus_uV = dm_ina228_bus_uV(raw_b);
            }
        }
        if (err != ESP_OK) {
            if (++errors % 100 == 1) {
                ESP_LOGW(TAG, "I²C error %s (total %lu)", esp_err_to_name(err), (unsigned long)errors);
            }
            if (errors % 1000 == 0) {
                ina_ok = false; /* persistent trouble → re-init */
            }
            continue;
        }
        uint64_t t = (uint64_t)esp_timer_get_time();
        n++;

        uint16_t cal;
        float lsb;
        ina228_range_cal(range, &cal, &lsb);
        float shunt_mV = dm_ina228_shunt_mV(raw_v, false);
        float cur_mA = dm_ina228_current_mA(dm_ina228_current_raw_from_vshunt(raw_v, cal), lsb);
        dm_comp_mode_t mode = s_comp_mode;
        double i = dm_current_A(cur_mA, mode == DM_COMP_STOCK ? dm_compensation_A(shunt_mV, range, &s_calib) : 0,
                                mode);
        bool was_blanked;
        i = dm_blank_filter(&blank, (int)range, i, &was_blanked);
        blanked += was_blanked;
        double v = dm_stock_load_voltage_V((float)bus_uV, shunt_mV);

        if (atomic_exchange(&s_reset_req, false)) {
            dm_stats_reset(&stats);
        }
        if (atomic_load(&s_stop_req) && !stats.stopped) {
            dm_stats_stop(&stats);
            /* the frozen numbers are on the display at once, not with the next 200 ms window */
            xSemaphoreTake(s_lock, portMAX_DELAY);
            s_snap.stats = stats;
            xSemaphoreGive(s_lock);
        }
        dm_stats_add(&stats, i, v * i, t);

        if (stream_enabled()) {
            if (packer.session != stream_session()) {
                dm_stream_begin(&packer, stream_session());
            }
            dm_stream_sample_t smp = {.t_us = t,
                                      .current_A = (float)i,
                                      .voltage_V = (float)v,
                                      .range = (uint8_t)range,
                                      .flags = (uint8_t)((was_blanked ? DM_STREAM_F_BLANKED : 0) |
                                                         (vbus_fresh ? DM_STREAM_F_VBUS : 0))};
            if (dm_stream_add(&packer, &smp, frame)) {
                stream_submit(frame);
            }
        }
        dm_window_add_current(&win, i);
        for (int k = 0; k < DM_CHART_TIMEBASES; k++) {
            dm_chart_t *c = &s_chart[k];
            if (c->open && t >= c->bin_start + c->bin_us) { /* completes a column → the UI may be reading */
                xSemaphoreTake(s_lock, portMAX_DELAY);
                dm_chart_add(c, t, i);
                xSemaphoreGive(s_lock);
            } else {
                dm_chart_add(c, t, i); /* accumulator only, not read by the UI */
            }
        }
        if ((float)i > s_peak) {
            s_peak = (float)i;
        }
        dm_window_add_voltage(&win, v);

        if (t - win_start >= WINDOW_US) {
            double mean_i = dm_window_mean_A(&win);
            mean_i = (mean_i <= 0.000001) ? 0 : mean_i; /* stock: ≤ 1 µA shown as 0 */
            double mean_v = dm_window_mean_V(&win);
            disp_v = dm_display_filter(disp_v, mean_v, DISP_ALPHA, DISP_JUMP_REL, 1e-3, &v_init);
            disp_i = dm_display_filter(disp_i, mean_i, DISP_ALPHA, DISP_JUMP_REL, 2e-6, &i_init);
            disp_p = dm_display_filter(disp_p, mean_v * mean_i, DISP_ALPHA, DISP_JUMP_REL, 1e-5, &p_init);
            double secs = (double)(t - win_start) / 1e6;

            xSemaphoreTake(s_lock, portMAX_DELAY);
            s_snap.ina_ok = true;
            s_snap.voltage_V = mean_v;
            s_snap.current_A = mean_i;
            s_snap.power_W = mean_v * mean_i;
            s_snap.disp_voltage_V = disp_v;
            s_snap.disp_current_A = disp_i;
            s_snap.disp_power_W = disp_p;
            s_snap.win_min_A = win.min_A;
            s_snap.win_max_A = win.max_A;
            s_snap.range = range;
            s_snap.stats = stats;
            s_snap.sample_rate = (uint32_t)(win.n / secs + 0.5);
            uint32_t alerts = s_alerts;
            s_snap.alert_rate = (uint32_t)((alerts - alerts_seen) / secs + 0.5);
            alerts_seen = alerts;
            s_snap.i2c_errors = errors;
            s_snap.range_switches = blank.switches;
            s_snap.blanked = blanked;
            xSemaphoreGive(s_lock);

            dm_window_reset(&win);
            win_start = t;
        }
    }
}

void power_start(void)
{
    s_lock = xSemaphoreCreateMutex();
    gpio_config_t mos = {.pin_bit_mask = (1ULL << PIN_MOS1) | (1ULL << PIN_MOS2), .mode = GPIO_MODE_INPUT};
    ESP_ERROR_CHECK(gpio_config(&mos));
    s_snap.calib_ok = calib_load(&s_calib) == ESP_OK;
    s_snap.range = DM_RANGE_INVALID;
    for (int k = 0; k < DM_CHART_TIMEBASES; k++) {
        dm_chart_init(&s_chart[k], k_chart_bin_us[k]);
    }

    /* Core 1, below TinyUSB (7): see the core split in usb.c. */
    xTaskCreatePinnedToCore(sampler_task, "sampler", 4096, NULL, 6, NULL, 1);
}

void power_get(power_snapshot_t *out)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    *out = s_snap;
    out->now_us = (uint64_t)esp_timer_get_time();
    xSemaphoreGive(s_lock);
}

void power_reset_stats(void)
{
    /* the order matters: the sampler sees the reset only after the stop is gone */
    atomic_store(&s_stop_req, false);
    atomic_store(&s_reset_req, true);
}

void power_stop_stats(void)
{
    atomic_store(&s_stop_req, true);
}

bool power_stats_stopped(void)
{
    return atomic_load(&s_stop_req);
}

size_t power_chart_copy(int tb, dm_chart_col_t *out, size_t max)
{
    if (tb < 0 || tb >= DM_CHART_TIMEBASES) {
        return 0;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    size_t n = dm_chart_copy(&s_chart[tb], out, max);
    xSemaphoreGive(s_lock);
    return n;
}

uint32_t power_chart_bin_us(int tb)
{
    return (tb >= 0 && tb < DM_CHART_TIMEBASES) ? k_chart_bin_us[tb] : 0;
}

/* A sample landing between the read and the reset may be lost — harmless for a 100 ms LED refresh. */
float power_take_peak(void)
{
    float p = s_peak;
    s_peak = 0;
    return p;
}

void power_set_comp_mode(dm_comp_mode_t mode)
{
    s_comp_mode = mode;
}

dm_comp_mode_t power_get_comp_mode(void)
{
    return s_comp_mode;
}

size_t power_chart_pack(int tb, uint8_t *out, size_t cap)
{
    if (tb < 0 || tb >= DM_CHART_TIMEBASES) {
        tb = 0;
    }
    if (cap < POWER_CHART_MAX) {
        return 0;
    }
    uint32_t bin_us = power_chart_bin_us(tb);
    uint32_t n = (uint32_t)power_chart_copy(tb, (dm_chart_col_t *)(out + 8), DM_CHART_COLS);
    memcpy(out, &bin_us, 4); /* ESP32-S3 is little endian */
    memcpy(out + 4, &n, 4);
    return 8 + n * sizeof(dm_chart_col_t);
}
