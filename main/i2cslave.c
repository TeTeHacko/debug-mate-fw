/*
 * i2cslave — a minimal I2C slave on I2C0 at register level, for the emulated I2C device (port.c).
 *
 * Why not the IDF slave driver: the ESP32-S3 slave moves the next byte from the TX FIFO into its
 * shift path ahead of time, so whatever a master does not read of a queued answer starts the next
 * answer (a FIFO reset does not reach that byte) — an answer had to be exactly as long as the
 * master's read, which only the emulated device could guess. Here an answer is computed at the
 * address match (SCL stretched meanwhile) and goes out one byte at a time: the FIFO holds one byte,
 * and the slave stretches SCL with "TX FIFO empty" whenever the master wants the next one. A
 * master that reads less leaves nothing behind.
 *
 * The callbacks run in the interrupt (not IRAM: during flash writes the slave just stretches SCL).
 */
#include "i2cslave.h"

#include "driver/gpio.h"
#include "esp_private/gpio.h"
#include "soc/io_mux_reg.h"
#include "esp_intr_alloc.h"
#include "esp_private/periph_ctrl.h"
#include "esp_rom_gpio.h"
#include "freertos/FreeRTOS.h"
#include "soc/gpio_sig_map.h"
#include "hal/i2c_ll.h"
#include "hal/i2c_periph.h"

static i2c_dev_t *const hw = &I2C0;
static intr_handle_t s_intr;
static i2cs_write_cb_t s_on_write;
static i2cs_read_cb_t s_on_read;
static i2cs_done_cb_t s_on_done;
static void *s_arg;
static int s_sda = -1, s_scl = -1;

static uint8_t s_rx[I2CS_MAX];
static size_t s_rxn;
static uint8_t s_tx[I2CS_MAX];
static size_t s_txn, s_txpos;
static bool s_reading;
static i2cs_stats_t s_stats;
static portMUX_TYPE s_mux = portMUX_INITIALIZER_UNLOCKED;

#define INTR (I2C_TRANS_COMPLETE_INT_ENA_M | I2C_RXFIFO_WM_INT_ENA_M | I2C_SLAVE_STRETCH_INT_ENA_M)

static void drain_rx(void)
{
    uint32_t n = 0;
    i2c_ll_get_rxfifo_cnt(hw, &n);
    while (n) {
        uint8_t b[I2C_LL_FIFO_LEN];
        uint32_t k = n < sizeof b ? n : sizeof b;
        i2c_ll_read_rxfifo(hw, b, (uint8_t)k);
        for (uint32_t i = 0; i < k; i++) {
            if (s_rxn < sizeof s_rx) {
                s_rx[s_rxn++] = b[i];
            }
        }
        n -= k;
    }
}

static void flush_write(void)
{
    if (s_rxn) {
        s_stats.writes++;
        s_on_write(s_rx, s_rxn, s_arg);
        s_rxn = 0;
    }
}

static void push_one(void)
{
    uint8_t b = 0xFF; /* past the answer: what a missing device would read */
    if (s_txpos < s_txn) {
        b = s_tx[s_txpos];
    }
    s_txpos++;
    i2c_ll_write_txfifo(hw, &b, 1);
}

static void end_read(void)
{
    if (s_reading) {
        s_reading = false;
        size_t n = s_txpos; /* each byte the master clocks out was asked for (verified with reads of 1-24 B) */
        s_stats.reads++;
        s_stats.bytes_read += (uint32_t)n;
        if (n > s_txn) {
            s_stats.overruns++; /* the master read past the answer */
        }
        s_on_done(n, s_arg);
    }
}

static void isr(void *arg)
{
    (void)arg;
    uint32_t m = 0;
    i2c_ll_get_intr_mask(hw, &m);
    i2c_ll_clear_intr_mask(hw, m);
    if (m & I2C_RXFIFO_WM_INT_ENA_M) {
        drain_rx();
    }
    if (m & I2C_SLAVE_STRETCH_INT_ENA_M) {
        i2c_slave_stretch_cause_t cause;
        i2c_ll_slave_get_stretch_cause(hw, &cause);
        if (cause == I2C_SLAVE_STRETCH_CAUSE_ADDRESS_MATCH) {
            drain_rx();
            flush_write(); /* a register pointer before a repeated START */
            end_read();
            i2c_ll_txfifo_rst(hw);
            if (i2c_ll_slave_get_read_write_status(hw) == I2C_SLAVE_READ_BY_MASTER) {
                s_txn = s_on_read(s_tx, sizeof s_tx, s_arg);
                s_txpos = 0;
                s_reading = true;
                push_one();
            }
        } else if (cause == I2C_SLAVE_STRETCH_CAUSE_TX_EMPTY) {
            push_one();
        } else {
            drain_rx();
        }
        i2c_ll_slave_clear_stretch(hw);
    }
    if (m & I2C_TRANS_COMPLETE_INT_ENA_M) {
        drain_rx();
        flush_write();
        end_read();
    }
}

static void pin(int io, uint32_t out_sig, uint32_t in_sig, bool pullup)
{
    gpio_set_level(io, 1);
    gpio_input_enable(io);
    gpio_od_enable(io);
    if (pullup) {
        gpio_pullup_en(io);
    } else {
        gpio_pullup_dis(io);
    }
    gpio_pulldown_dis(io);
    gpio_func_sel(io, PIN_FUNC_GPIO);
    esp_rom_gpio_connect_out_signal(io, out_sig, false, false);
    esp_rom_gpio_connect_in_signal(io, in_sig, false);
}

esp_err_t i2cs_start(int sda, int scl, uint8_t addr, bool pullups, i2cs_write_cb_t on_write,
                     i2cs_read_cb_t on_read, i2cs_done_cb_t on_done, void *arg)
{
    i2cs_stop();
    s_on_write = on_write;
    s_on_read = on_read;
    s_on_done = on_done;
    s_arg = arg;
    s_rxn = s_txn = s_txpos = 0;
    s_reading = false;
    s_stats = (i2cs_stats_t){0};
    PERIPH_RCC_ATOMIC() {
        i2c_ll_enable_bus_clock(0, true);
        i2c_ll_reset_register(0);
    }
    i2c_ll_enable_controller_clock(hw, true);
    i2c_ll_set_source_clk(hw, I2C_CLK_SRC_XTAL);
    i2c_ll_set_mode(hw, I2C_BUS_MODE_SLAVE);
    i2c_ll_enable_pins_open_drain(hw, true);
    i2c_ll_enable_arbitration(hw, false);
    i2c_ll_set_data_mode(hw, I2C_DATA_MODE_MSB_FIRST, I2C_DATA_MODE_MSB_FIRST);
    i2c_ll_txfifo_rst(hw);
    i2c_ll_rxfifo_rst(hw);
    i2c_ll_enable_fifo_mode(hw, true);
    i2c_ll_set_slave_addr(hw, addr, false);
    i2c_ll_set_tout(hw, I2C_LL_MAX_TIMEOUT);
    i2c_ll_set_txfifo_empty_thr(hw, 1);
    i2c_ll_set_rxfifo_full_thr(hw, I2C_LL_FIFO_LEN / 2);
    i2c_ll_set_sda_timing(hw, 10, 10);
    i2c_ll_slave_enable_auto_start(hw, true); /* the IDF driver's workaround for an S3 erratum */
    i2c_ll_disable_intr_mask(hw, I2C_LL_INTR_MASK);
    i2c_ll_clear_intr_mask(hw, I2C_LL_INTR_MASK);
    i2c_ll_slave_set_stretch_protect_num(hw, I2C_LL_STRETCH_PROTECT_TIME);
    i2c_ll_slave_enable_scl_stretch(hw, true);
    i2c_ll_slave_clear_stretch(hw);
    i2c_ll_update(hw);
    pin(sda, i2c_periph_signal[0].sda_out_sig, i2c_periph_signal[0].sda_in_sig, pullups);
    pin(scl, i2c_periph_signal[0].scl_out_sig, i2c_periph_signal[0].scl_in_sig, pullups);
    s_sda = sda;
    s_scl = scl;
    esp_err_t e = esp_intr_alloc(i2c_periph_signal[0].irq, 0, isr, NULL, &s_intr);
    if (e != ESP_OK) {
        i2cs_stop();
        return e;
    }
    i2c_ll_enable_intr_mask(hw, INTR);
    return ESP_OK;
}

void i2cs_stop(void)
{
    if (s_intr) {
        i2c_ll_disable_intr_mask(hw, I2C_LL_INTR_MASK);
        esp_intr_free(s_intr);
        s_intr = NULL;
    }
    if (s_sda >= 0) {
        gpio_reset_pin(s_sda);
        gpio_reset_pin(s_scl);
        s_sda = s_scl = -1;
        i2c_ll_slave_enable_scl_stretch(hw, false);
        PERIPH_RCC_ATOMIC() {
            i2c_ll_reset_register(0);
            i2c_ll_enable_bus_clock(0, false);
        }
    }
}

bool i2cs_stop_if_idle(bool force)
{
    if (s_sda < 0) {
        return true;
    }
    portENTER_CRITICAL(&s_mux);
    /* `sr.bus_busy` is the master's only and `sr.scl_main_state_last` keeps the last state after a
     * STOP (found on HW): neither tells */
    bool idle = !hw->sr.slave_addressed && !hw->int_raw.slave_stretch_int_raw;
    if (idle || force) {
        i2c_ll_disable_intr_mask(hw, I2C_LL_INTR_MASK);
        esp_rom_gpio_connect_out_signal(s_sda, SIG_GPIO_OUT_IDX, false, false); /* level 1: released */
        esp_rom_gpio_connect_out_signal(s_scl, SIG_GPIO_OUT_IDX, false, false);
    }
    portEXIT_CRITICAL(&s_mux);
    if (idle || force) {
        i2cs_stop();
    }
    return idle;
}

void i2cs_get_stats(i2cs_stats_t *st)
{
    *st = s_stats;
}
