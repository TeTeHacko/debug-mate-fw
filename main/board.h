/*
 * XIAO Debug Mate V1.0 pins — verified from the schematic, see docs/HARDWARE.md.
 */
#pragma once

/* ST7789 display (SPI) */
#define PIN_LCD_SCLK 12
#define PIN_LCD_MOSI 11
#define PIN_LCD_CS 10
#define PIN_LCD_DC 14
#define PIN_LCD_RST 21
#define PIN_LCD_BL 38 /* active HIGH */

/* 2× 74HC595 (36 LED) */
#define PIN_LED_DATA 9
#define PIN_LED_CLOCK 7 /* SHCP */
#define PIN_LED_LATCH 8 /* STCP */

/* Inputs */
#define PIN_ENC_A 18
#define PIN_ENC_B 17
#define PIN_BTN_BOOT 0 /* active LOW, external pull-up */

/* UART to the target + mux TS5A23157 (LOW = XIAO, HIGH = Grove) */
#define PIN_UART_TX 43
#define PIN_UART_RX 44
#define PIN_UART_MUX 48

/* INA228 (I2C1) and the calibration EEPROM (I2C0, READ-ONLY!) */
#define PIN_INA_SDA 4
#define PIN_INA_SCL 3
#define PIN_INA_ALERT 6
#define PIN_MOS1 16
#define PIN_MOS2 15
#define PIN_EE_SDA 1
#define PIN_EE_SCL 2

/* SWD to the target */
#define PIN_SWDIO 40
#define PIN_SWCLK 39
#define PIN_TGT_NRESET 47
