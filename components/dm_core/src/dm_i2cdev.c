#include "dm_i2cdev.h"

const char *dm_i2c_hint(uint8_t a)
{
    switch (a) {
    case 0x0D:
    case 0x1E:
        return "magnetometer";
    case 0x18:
    case 0x19:
        return "LIS3DH accel";
    case 0x1D:
        return "ADXL345 accel";
    case 0x53:
        return "ADXL345 / EEPROM";
    case 0x20:
    case 0x21:
    case 0x22:
    case 0x23:
        return a == 0x23 ? "BH1750 light / IO exp." : "IO expander";
    case 0x24:
    case 0x25:
    case 0x26:
    case 0x27:
        return "IO exp. / LCD backpack";
    case 0x29:
        return "VL53L0X / TSL2591";
    case 0x36:
        return "MAX1704x fuel gauge";
    case 0x38:
        return "AHT20 / DHT20";
    case 0x39:
        return "APDS9960 / TSL2561";
    case 0x3C:
    case 0x3D:
        return "OLED SSD1306 / SH1106";
    case 0x40:
        return "INA219 / HDC1080 / SHT2x";
    case 0x44:
    case 0x45:
        return "SHT3x / SHT4x";
    case 0x46:
        return "SHT4x";
    case 0x48:
    case 0x49:
    case 0x4A:
    case 0x4B:
        return "ADS1115 / TMP102";
    case 0x50:
    case 0x51:
    case 0x52:
    case 0x54:
    case 0x55:
    case 0x56:
        return "EEPROM";
    case 0x57:
        return "EEPROM / MAX3010x";
    case 0x5A:
        return "MLX90614 / CCS811";
    case 0x5C:
        return "BH1750 / AM2320";
    case 0x60:
        return "SI1145 / MPL3115";
    case 0x61:
        return "SCD30 CO2";
    case 0x62:
        return "SCD4x CO2";
    case 0x68:
    case 0x69:
        return "MPU6050 / DS3231 RTC";
    case 0x70:
        return "TCA9548A mux";
    case 0x76:
    case 0x77:
        return "BMP/BME280 / BMP3xx";
    default:
        return "";
    }
}

uint8_t dm_crc8_sensirion(const uint8_t *d, size_t n)
{
    uint8_t crc = 0xFF;
    for (size_t i = 0; i < n; i++) {
        crc ^= d[i];
        for (int k = 0; k < 8; k++) {
            crc = (crc & 0x80) ? (uint8_t)((crc << 1) ^ 0x31) : (uint8_t)(crc << 1);
        }
    }
    return crc;
}

static bool sensirion_words(const uint8_t d[6], uint16_t *a, uint16_t *b)
{
    if (dm_crc8_sensirion(d, 2) != d[2] || dm_crc8_sensirion(d + 3, 2) != d[5]) {
        return false;
    }
    *a = (uint16_t)(d[0] << 8 | d[1]);
    *b = (uint16_t)(d[3] << 8 | d[4]);
    return true;
}

static double clamp(double v, double lo, double hi)
{
    return v < lo ? lo : v > hi ? hi : v;
}

bool dm_sht4x_decode(const uint8_t d[6], double *t_c, double *rh)
{
    uint16_t t, h;
    if (!sensirion_words(d, &t, &h)) {
        return false;
    }
    *t_c = -45.0 + 175.0 * t / 65535.0;
    *rh = clamp(-6.0 + 125.0 * h / 65535.0, 0, 100);
    return true;
}

bool dm_sht3x_decode(const uint8_t d[6], double *t_c, double *rh)
{
    uint16_t t, h;
    if (!sensirion_words(d, &t, &h)) {
        return false;
    }
    *t_c = -45.0 + 175.0 * t / 65535.0;
    *rh = clamp(100.0 * h / 65535.0, 0, 100);
    return true;
}

bool dm_aht20_decode(const uint8_t d[7], double *t_c, double *rh)
{
    if ((d[0] & 0x80) || dm_crc8_sensirion(d, 6) != d[6]) {
        return false;
    }
    uint32_t h = (uint32_t)d[1] << 12 | (uint32_t)d[2] << 4 | d[3] >> 4;
    uint32_t t = (uint32_t)(d[3] & 0x0F) << 16 | (uint32_t)d[4] << 8 | d[5];
    *rh = h * 100.0 / 1048576.0;
    *t_c = t * 200.0 / 1048576.0 - 50.0;
    return true;
}

dm_bmp_model_t dm_bmp_identify(dm_i2c_reg_read_t read, uint8_t addr, uint8_t nvm[24], bool *has_cal)
{
    uint8_t id;
    *has_cal = false;
    /* Check the BMP180/BMP280/BME280 ID register before 0x00, which they do not use for ID. */
    if (read(addr, 0xD0, &id, 1)) {
        if (id == 0x55) {
            return DM_BMP180;
        }
        if (id == 0x58 || id == 0x60) {
            *has_cal = read(addr, 0x88, nvm, 24);
            return id == 0x58 ? DM_BMP280 : DM_BME280;
        }
    }
    if (read(addr, 0x00, &id, 1) && (id == 0x50 || id == 0x60)) {
        *has_cal = read(addr, 0x31, nvm, 21);
        return id == 0x50 ? DM_BMP388 : DM_BMP390;
    }
    return DM_BMP_UNKNOWN;
}

void dm_bmp3_calib(const uint8_t d[21], dm_bmp3_calib_t *c)
{
    uint16_t t1 = (uint16_t)(d[1] << 8 | d[0]), t2 = (uint16_t)(d[3] << 8 | d[2]);
    int8_t t3 = (int8_t)d[4];
    int16_t p1 = (int16_t)(d[6] << 8 | d[5]), p2 = (int16_t)(d[8] << 8 | d[7]);
    int8_t p3 = (int8_t)d[9], p4 = (int8_t)d[10];
    uint16_t p5 = (uint16_t)(d[12] << 8 | d[11]), p6 = (uint16_t)(d[14] << 8 | d[13]);
    int8_t p7 = (int8_t)d[15], p8 = (int8_t)d[16];
    int16_t p9 = (int16_t)(d[18] << 8 | d[17]);
    int8_t p10 = (int8_t)d[19], p11 = (int8_t)d[20];
    /* BMP388 datasheet §9.1: the NVM values scaled to floating point. */
    c->t1 = t1 * 256.0;                         /* / 2^-8 */
    c->t2 = t2 / 1073741824.0;                  /* / 2^30 */
    c->t3 = t3 / 281474976710656.0;             /* / 2^48 */
    c->p1 = (p1 - 16384.0) / 1048576.0;         /* (- 2^14) / 2^20 */
    c->p2 = (p2 - 16384.0) / 536870912.0;       /* (- 2^14) / 2^29 */
    c->p3 = p3 / 4294967296.0;                  /* / 2^32 */
    c->p4 = p4 / 137438953472.0;                /* / 2^37 */
    c->p5 = p5 * 8.0;                           /* / 2^-3 */
    c->p6 = p6 / 64.0;                          /* / 2^6 */
    c->p7 = p7 / 256.0;                         /* / 2^8 */
    c->p8 = p8 / 32768.0;                       /* / 2^15 */
    c->p9 = p9 / 281474976710656.0;             /* / 2^48 */
    c->p10 = p10 / 281474976710656.0;           /* / 2^48 */
    c->p11 = p11 / 36893488147419103232.0;      /* / 2^65 */
}

void dm_bmp3_compensate(const dm_bmp3_calib_t *c, const uint8_t d[6], double *t_c, double *p_pa)
{
    double up = (double)((uint32_t)d[2] << 16 | (uint32_t)d[1] << 8 | d[0]);
    double ut = (double)((uint32_t)d[5] << 16 | (uint32_t)d[4] << 8 | d[3]);
    double d1 = ut - c->t1;
    double t = d1 * c->t2 + d1 * d1 * c->t3;
    double o1 = c->p5 + c->p6 * t + c->p7 * t * t + c->p8 * t * t * t;
    double o2 = up * (c->p1 + c->p2 * t + c->p3 * t * t + c->p4 * t * t * t);
    double o3 = up * up * (c->p9 + c->p10 * t) + up * up * up * c->p11;
    *t_c = t;
    *p_pa = o1 + o2 + o3;
}

void dm_bmp280_calib(const uint8_t d[24], dm_bmp280_calib_t *c)
{
#define U16(i) (uint16_t)(d[(i) + 1] << 8 | d[i])
#define S16(i) (int16_t) U16(i)
    c->t1 = U16(0);
    c->t2 = S16(2);
    c->t3 = S16(4);
    c->p1 = U16(6);
    c->p2 = S16(8);
    c->p3 = S16(10);
    c->p4 = S16(12);
    c->p5 = S16(14);
    c->p6 = S16(16);
    c->p7 = S16(18);
    c->p8 = S16(20);
    c->p9 = S16(22);
#undef U16
#undef S16
}

/* BMP280 datasheet §8.1, the double-precision compensation. */
bool dm_bmp280_compensate(const dm_bmp280_calib_t *c, int32_t adc_t, int32_t adc_p, double *t_c, double *p_pa)
{
    if (c->t1 == 0 || c->p1 == 0 || adc_t == 0x80000 || adc_p == 0x80000) {
        return false;
    }
    double v1 = (adc_t / 16384.0 - c->t1 / 1024.0) * c->t2;
    double v2 = (adc_t / 131072.0 - c->t1 / 8192.0) * (adc_t / 131072.0 - c->t1 / 8192.0) * c->t3;
    double t_fine = v1 + v2;
    *t_c = t_fine / 5120.0;
    v1 = t_fine / 2.0 - 64000.0;
    v2 = v1 * v1 * c->p6 / 32768.0;
    v2 = v2 + v1 * c->p5 * 2.0;
    v2 = v2 / 4.0 + c->p4 * 65536.0;
    v1 = (c->p3 * v1 * v1 / 524288.0 + c->p2 * v1) / 524288.0;
    v1 = (1.0 + v1 / 32768.0) * c->p1;
    if (v1 == 0.0) {
        return false;
    }
    double p = 1048576.0 - adc_p;
    p = (p - v2 / 4096.0) * 6250.0 / v1;
    v1 = c->p9 * p * p / 2147483648.0;
    v2 = p * c->p8 / 32768.0;
    *p_pa = p + (v1 + v2 + c->p7) / 16.0;
    return true;
}

bool dm_bmp280_decode(const dm_bmp280_calib_t *c, const uint8_t d[6], double *t_c, double *p_pa)
{
    int32_t p = (int32_t)((uint32_t)d[0] << 12 | (uint32_t)d[1] << 4 | d[2] >> 4);
    int32_t t = (int32_t)((uint32_t)d[3] << 12 | (uint32_t)d[4] << 4 | d[5] >> 4);
    return dm_bmp280_compensate(c, t, p, t_c, p_pa);
}

double dm_max17048_volts(uint16_t vcell)
{
    return vcell * 78.125e-6;
}

double dm_max17048_soc(uint16_t soc)
{
    return soc / 256.0;
}
