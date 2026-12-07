/*
 * READ-ONLY access to the calibration EEPROM (FT24C08A, 0x50–0x53, SDA=IO1, SCL=IO2, 100 kHz).
 *
 * HARD RULE: the EEPROM is NEVER written. This file may only use
 * i2c_master_transmit_receive() (address byte + repeated start + read = 24Cxx random
 * read, nothing gets programmed). CI (pr-check) verifies there is no I²C write call here.
 * In addition, WP is hardware-tied to 3V3 on the board (docs/HARDWARE.md §6).
 */
#include "calib.h"

#include <string.h>

#include "board.h"
#include "dm_power.h"
#include "driver/i2c_master.h"
#include "esp_check.h"
#include "esp_log.h"
#include "esp_rom_crc.h"

static const char *TAG = "calib";

#define EE_ADDR 0x50
#define EE_BLOCK 256 /* 24C08: 256 B block at address 0x50 + (addr >> 8), like stock I2C_eeprom */

static esp_err_t ee_read(i2c_master_bus_handle_t bus, uint16_t addr, uint8_t *dst, size_t len)
{
    while (len > 0) {
        size_t chunk = EE_BLOCK - (addr % EE_BLOCK);
        chunk = chunk < len ? chunk : len;
        i2c_device_config_t dev_cfg = {
            .dev_addr_length = I2C_ADDR_BIT_LEN_7,
            .device_address = EE_ADDR + (addr >> 8),
            .scl_speed_hz = 100000,
        };
        i2c_master_dev_handle_t dev;
        ESP_RETURN_ON_ERROR(i2c_master_bus_add_device(bus, &dev_cfg, &dev), TAG, "add device");
        const uint8_t word_addr = (uint8_t)(addr & 0xFF);
        esp_err_t err = i2c_master_transmit_receive(dev, &word_addr, 1, dst, chunk, 100);
        i2c_master_bus_rm_device(dev);
        ESP_RETURN_ON_ERROR(err, TAG, "read 0x%02X:%02X", EE_ADDR + (addr >> 8), word_addr);
        addr += chunk;
        dst += chunk;
        len -= chunk;
    }
    return ESP_OK;
}

esp_err_t calib_load(dm_calib_t *out)
{
    memset(out, 0, sizeof *out);
    i2c_master_bus_config_t bus_cfg = {
        .i2c_port = I2C_NUM_0,
        .sda_io_num = PIN_EE_SDA,
        .scl_io_num = PIN_EE_SCL,
        .clk_source = I2C_CLK_SRC_DEFAULT,
        .glitch_ignore_cnt = 7,
    };
    i2c_master_bus_handle_t bus;
    ESP_RETURN_ON_ERROR(i2c_new_master_bus(&bus_cfg, &bus), TAG, "I2C0");

    dm_calib_t tmp;
    esp_err_t err = ee_read(bus, 0, (uint8_t *)&tmp, sizeof tmp);
    i2c_del_master_bus(bus);
    ESP_RETURN_ON_ERROR(err, TAG, "EEPROM 0x50 unreadable — measuring without calibration");

    uint32_t crc = esp_rom_crc32_le(0, (const uint8_t *)&tmp, sizeof tmp);
    if (!dm_calib_valid(&tmp)) {
        ESP_LOGE(TAG, "EEPROM calibration invalid (crc32 %08lx) — measuring without calibration", (unsigned long)crc);
        return ESP_ERR_INVALID_CRC;
    }
    *out = tmp;
    int nonzero = 0;
    for (int i = 0; i < DM_CALIB_N_VALUES; i++) {
        nonzero += out->value[i] != 0;
    }
    ESP_LOGI(TAG, "calibration OK: %d/57 non-zero, crc32 %08lx", nonzero, (unsigned long)crc);
    return ESP_OK;
}
