/*
 * dm_i2cwatch — what the devices on a sniffed I2C bus are saying (pure logic, host-tested).
 * Fed with the sniffer's transaction lines ("0x40 W 02 | R 13 A0", "0x44 W FD", "0x44 R 66 66 93
 * 80 00 A2"); per address it keeps the last command / register pointer (a measurement is often
 * read in a later transaction), the calibration a master reads at start-up, and decodes the
 * values of the devices it knows:
 *
 *   SHT4x / SHT3x (0x44-0x46)  T + RH after a measurement command (CRC checked)
 *   AHT20 / DHT20 (0x38)       T + RH (7 bytes with CRC, or 6 without)
 *   BMP280 / BME280 (0x76/77)  T + p once the master read the calibration (0x88), else "no cal."
 *   BMP388 / BMP390 (0x76/77)  T + p with the calibration at 0x31
 *   INA219 / INA226 (0x40-4F)  bus voltage, shunt voltage (the type from the config register)
 *   DS3231 (0x68)              the time
 *   MAX17048 (0x36)            cell voltage, state of charge
 *   anything else              the last register read and its bytes
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dm_i2cdev.h"

#ifdef __cplusplus
extern "C" {
#endif

#define DM_WATCH_DEVS 16

typedef enum {
    DM_W_UNKNOWN,
    DM_W_SHT4X,
    DM_W_SHT3X,
    DM_W_AHT20,
    DM_W_BMP280,
    DM_W_BMP3,
    DM_W_INA219,
    DM_W_INA226,
    DM_W_DS3231,
    DM_W_MAX17048,
} dm_watch_kind_t;

typedef struct {
    uint8_t addr;
    dm_watch_kind_t kind;
    uint32_t acks, nacks, crc_errors;
    uint32_t last_ms;
    uint8_t cmd[3], cmd_n;  /* the last bytes written (a command or a register pointer) */
    dm_bmp280_calib_t c2;
    dm_bmp3_calib_t c3;
    bool has_cal;
    double bus_v, shunt_mv; /* INA */
    bool has_bus, has_shunt;
    double gauge_v, gauge_soc; /* MAX17048: the halves arrive in separate reads */
    bool has_gauge_v, has_gauge_soc;
    char value[48];         /* decoded, ready to show */
    uint32_t win_ms, win_n, per_s;
} dm_watch_dev_t;

typedef struct {
    dm_watch_dev_t dev[DM_WATCH_DEVS];
    int n;
} dm_i2cwatch_t;

void dm_i2cwatch_init(dm_i2cwatch_t *w);
void dm_i2cwatch_feed(dm_i2cwatch_t *w, const char *line, uint32_t now_ms);

/* One line per device that answered: "0x44 SHT4x  23.4 °C 45 %  2/s". */
size_t dm_i2cwatch_text(const dm_i2cwatch_t *w, char *out, size_t cap);

const char *dm_watch_name(dm_watch_kind_t k);

/* What one sniffed transaction means, for a person: "BMP280: chip id → BMP280", "INA226: bus →
 * 5.000 V", "SHT4x: measure T+RH (high precision)", "nobody at 0x08". Uses what the watch knows
 * about the device (feed the line first). "" when there is nothing to add. */
size_t dm_i2cwatch_explain(const dm_i2cwatch_t *w, const char *line, char *out, size_t cap);

#ifdef __cplusplus
}
#endif
