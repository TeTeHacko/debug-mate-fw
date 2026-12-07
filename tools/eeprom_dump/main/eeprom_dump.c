/*
 * READ-ONLY dump 1 KB I²C EEPROM (FT24C08A, 0x50–0x53, SDA=IO1, SCL=IO2, 100 kHz).
 *
 * HARD RULE: the EEPROM holds the per-unit factory calibration and must never be written.
 * Only i2c_master_transmit_receive() is used: the transmitted byte is merely the address
 * for a random read (24Cxx protocol), followed by a repeated start and a read — no data is
 * programmed. (In addition, WP is hardware-tied to 3V3 on the board, see docs/HARDWARE.md.)
 *
 * Output on the USB-Serial-JTAG console, repeatedly, between markers for tools/eeprom_dump/dump.py.
 */
#include <stdio.h>

#include "driver/i2c_master.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#define EE_SDA 1
#define EE_SCL 2
#define EE_ADDR 0x50
#define EE_SIZE 1024
#define EE_PAGE 256 /* 24C08: 4 blocks of 256 B at addresses 0x50..0x53 */

static uint8_t s_buf[EE_SIZE];

void app_main(void)
{
    i2c_master_bus_config_t bus_cfg = {
        .i2c_port = I2C_NUM_0,
        .sda_io_num = EE_SDA,
        .scl_io_num = EE_SCL,
        .clk_source = I2C_CLK_SRC_DEFAULT,
        .glitch_ignore_cnt = 7,
        .flags.enable_internal_pullup = false, /* external 4.7K */
    };
    i2c_master_bus_handle_t bus;
    esp_err_t err = i2c_new_master_bus(&bus_cfg, &bus);
    int ok = (err == ESP_OK);

    for (int blk = 0; ok && blk < EE_SIZE / EE_PAGE; blk++) {
        i2c_device_config_t dev_cfg = {
            .dev_addr_length = I2C_ADDR_BIT_LEN_7,
            .device_address = EE_ADDR + blk,
            .scl_speed_hz = 100000,
        };
        i2c_master_dev_handle_t dev;
        err = i2c_master_bus_add_device(bus, &dev_cfg, &dev);
        if (err == ESP_OK) {
            const uint8_t word_addr = 0;
            err = i2c_master_transmit_receive(dev, &word_addr, 1, &s_buf[blk * EE_PAGE], EE_PAGE, 1000);
            i2c_master_bus_rm_device(dev);
        }
        if (err != ESP_OK) {
            ok = 0;
            printf("EEPROM_ERROR blk=%d addr=0x%02X err=%s\n", blk, EE_ADDR + blk, esp_err_to_name(err));
        }
    }

    for (;;) {
        if (ok) {
            printf("EEPROM_DUMP_BEGIN\n");
            for (int off = 0; off < EE_SIZE; off += 16) {
                printf("%04X:", off);
                for (int i = 0; i < 16; i++) {
                    printf(" %02X", s_buf[off + i]);
                }
                printf("\n");
            }
            printf("EEPROM_DUMP_END\n");
        } else {
            printf("EEPROM_DUMP_FAILED\n");
        }
        fflush(stdout);
        vTaskDelay(pdMS_TO_TICKS(3000));
    }
}
