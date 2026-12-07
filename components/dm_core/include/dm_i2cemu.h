/*
 * dm_i2cemu — I2C devices the Mate can pretend to be (pure logic, host-tested: the answers decode
 * back with dm_i2cdev, the conversions the sniffer and the tester use). The firmware's slave
 * (main/i2cslave.c) passes every write to dm_i2cemu_rx(), asks dm_i2cemu_tx() for the answer when a
 * read starts (it sends as much of it as the master reads, byte by byte) and reports how much was
 * read with dm_i2cemu_read_done().
 *
 *   DS3231 (0x68)          RTC: time follows the Mate's clock + an offset (set by the master or
 *                          from the PC); OSF set until a time is set; temperature
 *   AHT20 / DHT20 (0x38)   AC 33 00 → status + 20-bit RH + 20-bit T + CRC
 *   SHT4x (0x44-0x46)      FD / F6 / E0 (and the heater commands) → T + RH with CRCs; 89 serial
 *   BMP280 (0x76/0x77)     chip id 0x58, calibration at 0x88, forced / normal mode, data at 0xF7
 *   BME280 (0x76/0x77)     the same with chip id 0x60 and humidity (0xA1, 0xE1-0xE7, 0xFD)
 *   BMP388 (0x76/0x77)     chip id 0x50, calibration at 0x31, data at 0x04, PWR_CTRL forced mode
 *   INA226 (0x40-0x4F)     shunt / bus / current / power from the bus voltage, the current and the
 *                          shunt; CALIBRATION written by the master, manufacturer / die id
 *   MAX17048 (0x36)        VCELL, SOC, CRATE, VERSION, CONFIG, … (16-bit, at even byte addresses)
 *   PCF8574 (0x20-0x27, A: 0x38-0x3F)   quasi-bidirectional port: read = written latch & inputs
 *
 * Raw register values are computed when a value is set (the Bosch ones by searching the raw value
 * that compensates to it), so a read in the interrupt only copies bytes.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum {
    DM_EMU_DS3231,
    DM_EMU_AHT20,
    DM_EMU_SHT4X,
    DM_EMU_BMP280,
    DM_EMU_BME280,
    DM_EMU_BMP388,
    DM_EMU_INA226,
    DM_EMU_MAX17048,
    DM_EMU_PCF8574,
    DM_EMU_KINDS
} dm_emu_kind_t;

extern const char *const dm_emu_name[DM_EMU_KINDS]; /* "DS3231", "AHT20", … */
extern const uint8_t dm_emu_addr[DM_EMU_KINDS];     /* the default address */
bool dm_emu_addr_ok(dm_emu_kind_t kind, uint8_t addr);

/* What a kind measures, set with dm_i2cemu_set(i, …): up to DM_EMU_VALUES values, their name with
 * the unit ("" = unused) and the value after init. */
#define DM_EMU_VALUES 4
extern const char *const dm_emu_value_name[DM_EMU_KINDS][DM_EMU_VALUES];
extern const float dm_emu_value_default[DM_EMU_KINDS][DM_EMU_VALUES];

typedef struct {
    dm_emu_kind_t kind;
    uint8_t addr;
    double v[DM_EMU_VALUES];
    uint8_t ptr;      /* register pointer (a byte address; INA226: a 16-bit register) */
    uint8_t cmd;      /* AHT20 / SHT4x: the last command; PCF8574: the output latch */
    bool fresh;       /* AHT20: a measurement waits to be read */
    uint8_t reg[256]; /* byte registers (DS3231, BMP280/BME280, BMP388) */
    uint16_t w[256];  /* 16-bit registers (INA226: by register, MAX17048: at their even address) */
    uint8_t meas[6];  /* SHT4x / AHT20 raw words, computed by set */
    int64_t offset_s; /* DS3231: RTC time = now_s + offset_s */
    bool time_set;
    uint32_t reads, writes;
} dm_i2cemu_t;

/* A device of this kind at addr (0 or an address it cannot have = the default). */
void dm_i2cemu_init(dm_i2cemu_t *e, dm_emu_kind_t kind, uint8_t addr);

/* Value i (dm_emu_value_name order); values out of range are clamped to what the device can show. */
void dm_i2cemu_set(dm_i2cemu_t *e, int i, double value);

/* The master wrote d[0..n) (a register pointer / command, then data). now_s = the Mate's clock. */
void dm_i2cemu_rx(dm_i2cemu_t *e, const uint8_t *d, size_t n, uint64_t now_s);

/* A read starts: up to cap bytes of the answer into out (state unchanged); returns their number
 * (the master reading past it gets 0xFF). */
size_t dm_i2cemu_tx(const dm_i2cemu_t *e, uint8_t *out, size_t cap, uint64_t now_s);

/* The master read n bytes of it: the register pointer moves on, a measurement is consumed. */
void dm_i2cemu_read_done(dm_i2cemu_t *e, size_t n);

/* One line: "BMP280 at 0x77: 22.00 °C  1013.25 hPa" (DS3231: the time is printed by the caller). */
size_t dm_i2cemu_text(const dm_i2cemu_t *e, char *out, size_t cap);

/* DS3231: set the time (Unix seconds, UTC) as of now_s; clears OSF. */
void dm_i2cemu_set_time(dm_i2cemu_t *e, uint32_t unix_s, uint64_t now_s);
uint32_t dm_i2cemu_time(const dm_i2cemu_t *e, uint64_t now_s);

/* Unix seconds ↔ calendar (UTC; years 2000-2099 for the DS3231's century bit). */
typedef struct {
    int year, month, day, hour, min, sec, wday; /* wday 0 = Sunday */
} dm_civil_t;
void dm_civil_from_unix(uint32_t t, dm_civil_t *c);
uint32_t dm_unix_from_civil(const dm_civil_t *c);

#ifdef __cplusplus
}
#endif
