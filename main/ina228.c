#include "ina228.h"

#include "board.h"
#include "dm_ina228.h"
#include "driver/i2c_master.h"
#include "esp_check.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "hal/i2c_ll.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"

static const char *TAG = "ina228";

#define INA_ADDR 0x43
#define REG_CONFIG 0x00
#define REG_ADC_CONFIG 0x01
#define REG_MFG_UID 0x3E
#define REG_DVC_UID 0x3F
#define DIAG_ALRT_CNVR (1u << 14)
#define I2C_TIMEOUT_MS 10

/* Stock shunts by (MOS1, MOS2) — DisplayContext::updateShuntOfINA(). */
static const struct {
    float shunt_ohm, max_A;
} k_range[] = {
    [DM_RANGE_LOW] = {9.936290f, 0.0070f},
    [DM_RANGE_MID] = {1.023875f, 0.1394f},
    [DM_RANGE_HIGH] = {0.1075482f, 1.5f},
};

static i2c_master_bus_handle_t s_bus;
static i2c_master_dev_handle_t s_dev;
/* s_dev is replaced by ina228_init() (sampler task, after persistent I2C errors) while
 * ina228_read_raw() may run in the TinyUSB task: both hold this lock around the bus. The sampler's
 * own hot-path reads run in the same task as ina228_init(); against ina228_read_raw() they take
 * the lock too (both drive the controller directly, see read_poll). */
static SemaphoreHandle_t s_dev_lock;

static esp_err_t read_locked(uint8_t reg, uint8_t *b, size_t n);

static esp_err_t write16(uint8_t reg, uint16_t v)
{
    uint8_t b[3] = {reg, (uint8_t)(v >> 8), (uint8_t)v};
    return i2c_master_transmit(s_dev, b, sizeof b, I2C_TIMEOUT_MS);
}

static esp_err_t read16(uint8_t reg, uint16_t *v)
{
    uint8_t b[2];
    ESP_RETURN_ON_ERROR(i2c_master_transmit_receive(s_dev, &reg, 1, b, 2, I2C_TIMEOUT_MS), TAG, "read16 0x%02X",
                        reg);
    *v = (uint16_t)(b[0] << 8 | b[1]);
    return ESP_OK;
}

esp_err_t ina228_read_raw(uint8_t reg, uint8_t *buf, size_t n)
{
    if (n == 0 || n > 3) {
        return ESP_ERR_INVALID_ARG;
    }
    return read_locked(reg, buf, n);
}

/* A register read by driving I2C1's command list and polling for its end: ~71 µs for 3 bytes at
 * 1 MHz against ~182 µs through i2c_master_transmit_receive (its interrupt, semaphore and task
 * switches), and far less sensitive to the MSPI traffic of the port sampler. The IDF driver
 * still set the bus up (pins, timing for this device in ina228_init); its interrupt is masked here
 * and stays masked — after init it is not used for transfers any more. */
static esp_err_t read_poll(uint8_t reg, uint8_t *b, size_t n)
{
    i2c_dev_t *hw = &I2C1;
    i2c_ll_disable_intr_mask(hw, I2C_LL_INTR_MASK);
    i2c_ll_clear_intr_mask(hw, I2C_LL_INTR_MASK);
    i2c_ll_txfifo_rst(hw);
    i2c_ll_rxfifo_rst(hw);
    const uint8_t tx[3] = {INA_ADDR << 1, reg, INA_ADDR << 1 | 1};
    i2c_ll_write_txfifo(hw, tx, sizeof tx);
    const i2c_ll_hw_cmd_t cmd[] = {
        {.op_code = I2C_LL_CMD_RESTART},
        {.op_code = I2C_LL_CMD_WRITE, .byte_num = 2, .ack_en = 1},
        {.op_code = I2C_LL_CMD_RESTART},
        {.op_code = I2C_LL_CMD_WRITE, .byte_num = 1, .ack_en = 1},
        {.op_code = I2C_LL_CMD_READ, .byte_num = (uint32_t)(n - 1), .ack_val = 0},
        {.op_code = I2C_LL_CMD_READ, .byte_num = 1, .ack_val = 1},
        {.op_code = I2C_LL_CMD_STOP},
    };
    int k = 0;
    for (size_t i = 0; i < sizeof cmd / sizeof cmd[0]; i++) {
        if (cmd[i].op_code == I2C_LL_CMD_READ && cmd[i].byte_num == 0) {
            continue; /* a 1-byte read: only the NACKed one */
        }
        i2c_ll_master_write_cmd_reg(hw, cmd[i], k++);
    }
    i2c_ll_update(hw);
    i2c_ll_start_trans(hw);
    const uint32_t done = I2C_TRANS_COMPLETE_INT_RAW | I2C_NACK_INT_RAW | I2C_TIME_OUT_INT_RAW |
                          I2C_ARBITRATION_LOST_INT_RAW;
    int64_t t0 = esp_timer_get_time();
    uint32_t st;
    while (!((st = hw->int_raw.val) & done)) {
        if (esp_timer_get_time() - t0 > 2000) {
            i2c_ll_master_fsm_rst(hw);
            return ESP_ERR_TIMEOUT;
        }
    }
    if (!(st & I2C_TRANS_COMPLETE_INT_RAW)) {
        i2c_ll_master_fsm_rst(hw);
        return ESP_FAIL;
    }
    i2c_ll_read_rxfifo(hw, b, (uint8_t)n);
    return ESP_OK;
}

static esp_err_t read_locked(uint8_t reg, uint8_t *b, size_t n)
{
    if (s_dev_lock == NULL || xSemaphoreTake(s_dev_lock, pdMS_TO_TICKS(50)) != pdTRUE) {
        return ESP_ERR_INVALID_STATE;
    }
    esp_err_t err = s_dev ? read_poll(reg, b, n) : ESP_ERR_INVALID_STATE;
    xSemaphoreGive(s_dev_lock);
    return err;
}

/* Hot path (kS/s): no logging here, the caller counts errors. */
esp_err_t ina228_read24(uint8_t reg, uint32_t *raw)
{
    uint8_t b[3];
    esp_err_t err = read_locked(reg, b, 3);
    if (err == ESP_OK) {
        *raw = (uint32_t)b[0] << 16 | (uint32_t)b[1] << 8 | b[2];
    }
    return err;
}

esp_err_t ina228_read16_fast(uint8_t reg, uint16_t *v)
{
    uint8_t b[2];
    esp_err_t err = read_locked(reg, b, 2);
    if (err == ESP_OK) {
        *v = (uint16_t)(b[0] << 8 | b[1]);
    }
    return err;
}

void ina228_range_cal(dm_range_t range, uint16_t *shunt_cal, float *current_lsb)
{
    if (range > DM_RANGE_HIGH) {
        range = DM_RANGE_LOW; /* (0,1) is undefined in stock; its compensation clamps to 0 anyway */
    }
    *shunt_cal = dm_ina228_shunt_cal(k_range[range].shunt_ohm, k_range[range].max_A, false);
    *current_lsb = dm_ina228_current_lsb(k_range[range].max_A);
}

/* Keep the IDF driver's register accesses serialized with the raw polling reader. */
static esp_err_t configure(uint32_t i2c_hz, uint16_t adc_config, bool cnvr_alert)
{
    uint16_t mfg = 0, dvc = 0;
    ESP_RETURN_ON_ERROR(read16(REG_MFG_UID, &mfg), TAG, "INA228 does not respond at 0x43");
    ESP_RETURN_ON_ERROR(read16(REG_DVC_UID, &dvc), TAG, "DEVICE_ID");
    ESP_RETURN_ON_FALSE(mfg == 0x5449 && (dvc >> 4) == 0x228, ESP_ERR_NOT_FOUND, TAG,
                        "unexpected ID mfg=0x%04X dev=0x%04X", mfg, dvc);

    ESP_RETURN_ON_ERROR(write16(REG_CONFIG, 0x8000), TAG, "reset");
    vTaskDelay(pdMS_TO_TICKS(2));
    ESP_RETURN_ON_ERROR(write16(INA228_REG_DIAG_ALRT, cnvr_alert ? DIAG_ALRT_CNVR : 0), TAG, "DIAG_ALRT");
    ESP_RETURN_ON_ERROR(write16(REG_ADC_CONFIG, adc_config), TAG, "ADC_CONFIG");
    ESP_LOGI(TAG, "INA228 rev %u, I2C %lu kHz, ADC_CONFIG 0x%04X, CNVR alert %s", dvc & 0xF,
             (unsigned long)(i2c_hz / 1000), adc_config, cnvr_alert ? "on" : "off");
    return ESP_OK;
}

esp_err_t ina228_init(uint32_t i2c_hz, uint16_t adc_config, bool cnvr_alert)
{
    if (s_bus == NULL) {
        i2c_master_bus_config_t bus_cfg = {
            .i2c_port = I2C_NUM_1,
            .sda_io_num = PIN_INA_SDA,
            .scl_io_num = PIN_INA_SCL,
            .clk_source = I2C_CLK_SRC_DEFAULT,
            .glitch_ignore_cnt = 7,
        };
        ESP_RETURN_ON_ERROR(i2c_new_master_bus(&bus_cfg, &s_bus), TAG, "I2C1");
    }
    if (s_dev_lock == NULL) {
        s_dev_lock = xSemaphoreCreateMutex();
        ESP_RETURN_ON_FALSE(s_dev_lock, ESP_ERR_NO_MEM, TAG, "I2C1 mutex");
    }
    i2c_device_config_t dev_cfg = {
        .dev_addr_length = I2C_ADDR_BIT_LEN_7,
        .device_address = INA_ADDR,
        .scl_speed_hz = i2c_hz,
    };
    xSemaphoreTake(s_dev_lock, portMAX_DELAY);
    if (s_dev != NULL) {
        i2c_master_bus_rm_device(s_dev);
        s_dev = NULL;
    }
    esp_err_t add = i2c_master_bus_add_device(s_bus, &dev_cfg, &s_dev);
    esp_err_t err = add;
    if (add == ESP_OK) {
        err = configure(i2c_hz, adc_config, cnvr_alert);
    }
    xSemaphoreGive(s_dev_lock);
    if (add != ESP_OK) {
        ESP_LOGE(TAG, "add 0x43: %s", esp_err_to_name(add));
    }
    return err;
}
