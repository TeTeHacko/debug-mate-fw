/*
 * dm_i2cdev — what sits at an I2C address and what it measures (pure logic, host-tested against
 * datasheet examples). The bus work (which bytes to send, when to wait) is in main/port.c; here
 * are the address hints, CRCs and the conversions of the sensors the tester measures:
 *
 *   SHT4x (0x44-0x46)   T + RH            Sensirion, cmd 0xFD, 6 B with CRC-8
 *   SHT3x (0x44/0x45)   T + RH            cmd 0x2400, 6 B with CRC-8
 *   AHT20 / DHT20 (0x38) T + RH           cmd AC 33 00, 7 B (status, 5 data, CRC-8)
 *   BMP388 / BMP390 (0x76/0x77) T + p     21 B calibration at 0x31, data 6 B at 0x04
 *   BMP280 / BME280 (0x76/0x77) T + p     24 B calibration at 0x88, data 6 B at 0xF7
 *   MAX17048 (0x36)     cell V + SoC      VCELL 0x02 (78.125 µV), SOC 0x04 (1/256 %)
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum {
    DM_BMP_UNKNOWN, DM_BMP180, DM_BMP280, DM_BME280, DM_BMP388, DM_BMP390
} dm_bmp_model_t;
typedef bool (*dm_i2c_reg_read_t)(uint8_t addr, uint8_t reg, uint8_t *out, size_t n);

/* Identify by chip ID and read the appropriate calibration block when available. */
dm_bmp_model_t dm_bmp_identify(dm_i2c_reg_read_t read, uint8_t addr, uint8_t nvm[24], bool *has_cal);

/* Usual devices at an address ("SHT3x/SHT4x", "OLED SSD1306", …); "" when unknown. */
const char *dm_i2c_hint(uint8_t addr);

/* Sensirion CRC-8 (poly 0x31, init 0xFF) — also AHT20. */
uint8_t dm_crc8_sensirion(const uint8_t *d, size_t n);

/* SHT4x / SHT3x 6-byte answer (T msb lsb crc, RH msb lsb crc); false on a CRC error. */
bool dm_sht4x_decode(const uint8_t d[6], double *t_c, double *rh);
bool dm_sht3x_decode(const uint8_t d[6], double *t_c, double *rh);

/* AHT20 / DHT20 7-byte answer; false while busy (status bit 7) or on a CRC error. */
bool dm_aht20_decode(const uint8_t d[7], double *t_c, double *rh);

/* Bosch BMP3 (BMP388/390): calibration from the 21 NVM bytes at 0x31, compensation of the
 * 24-bit raw values (data bytes 0x04..0x09: press xlsb lsb msb, temp xlsb lsb msb). */
typedef struct {
    double t1, t2, t3, p1, p2, p3, p4, p5, p6, p7, p8, p9, p10, p11;
} dm_bmp3_calib_t;
void dm_bmp3_calib(const uint8_t nvm[21], dm_bmp3_calib_t *c);
void dm_bmp3_compensate(const dm_bmp3_calib_t *c, const uint8_t data[6], double *t_c, double *p_pa);

/* Bosch BMP280 / BME280 (T + p): calibration from the 24 bytes at 0x88, data bytes 0xF7..0xFC
 * (press msb lsb xlsb, temp msb lsb xlsb). false for an empty calibration or a skipped value. */
typedef struct {
    uint16_t t1, p1;
    int16_t t2, t3, p2, p3, p4, p5, p6, p7, p8, p9;
} dm_bmp280_calib_t;
void dm_bmp280_calib(const uint8_t nvm[24], dm_bmp280_calib_t *c);
bool dm_bmp280_compensate(const dm_bmp280_calib_t *c, int32_t adc_t, int32_t adc_p, double *t_c, double *p_pa);
bool dm_bmp280_decode(const dm_bmp280_calib_t *c, const uint8_t data[6], double *t_c, double *p_pa);

/* MAX17048 registers (big endian 16 bit): VCELL → volts, SOC → percent. */
double dm_max17048_volts(uint16_t vcell);
double dm_max17048_soc(uint16_t soc);

#ifdef __cplusplus
}
#endif
