/*
 * CMSIS-DAP configuration for the XIAO Debug Mate (ESP32-S3) — SWD to the target XIAO.
 *
 * Pins per schematic V1.0 (docs/HARDWARE.md §2): SWCLK = IO39, SWDIO = IO40,
 * target nRESET = IO47 (stock DAP_config.h wrongly has 45, which is NC). Direct via 0R, 3V3.
 * JTAG disabled (XIAO targets are SWD; TDI/TMS share nets with other functions).
 *
 * GPIO 32–47 are in the out1/enable1/in1 registers, bit = pin − 32. Direct writes to
 * GPIO.out1_w1ts/w1tc are atomic and the fastest path through the GPIO matrix without dedicated
 * GPIO (that is a possible speed optimization for the future).
 */
#ifndef __DAP_CONFIG_H__
#define __DAP_CONFIG_H__

#include <stdint.h>

#include "cmsis_compiler.h"
#include "driver/gpio.h"
#include "esp_cpu.h"
#include "soc/gpio_struct.h"

#define CPU_CLOCK 240000000U      /* CONFIG_ESP_DEFAULT_CPU_FREQ_MHZ_240 */
#define IO_PORT_WRITE_CYCLES 8U   /* GPIO write over APB — an estimate, it only affects SWCLK accuracy */
#define DELAY_SLOW_CYCLES 3U      /* addi + bnez (taken) on LX7 */

#define DAP_SWD 1
#define DAP_JTAG 0
#define DAP_JTAG_DEV_CNT 0U
#define DAP_DEFAULT_PORT 1U       /* SWD */
#define DAP_DEFAULT_SWJ_CLOCK 1000000U

#define DAP_PACKET_SIZE 64U       /* USB FS bulk */
#define DAP_PACKET_COUNT 8U

#define SWO_UART 0
#define SWO_UART_DRIVER 0
#define SWO_UART_MAX_BAUDRATE 0U
#define SWO_MANCHESTER 0
#define SWO_BUFFER_SIZE 0U
#define SWO_STREAM 0
#define DAP_UART 0
#define DAP_UART_DRIVER 0
#define DAP_UART_RX_BUFFER_SIZE 0U
#define DAP_UART_TX_BUFFER_SIZE 0U
#define DAP_UART_USB_COM_PORT 0

#define TIMESTAMP_CLOCK CPU_CLOCK
#define TARGET_FIXED 0

#define DAP_PIN_SWCLK 39
#define DAP_PIN_SWDIO 40
#define DAP_PIN_NRESET 47
#define DAP_HI(pin) (1UL << ((pin) - 32))

__STATIC_INLINE uint8_t DAP_GetVendorString(char *str) { (void)str; return 0U; }       /* from the USB descriptor */
__STATIC_INLINE uint8_t DAP_GetProductString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetSerNumString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetTargetDeviceVendorString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetTargetDeviceNameString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetTargetBoardVendorString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetTargetBoardNameString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetProductFirmwareVersionString(char *str) { (void)str; return 0U; }

/* ── ports ────────────────────────────────────────────────────────────── */

__STATIC_INLINE void PORT_JTAG_SETUP(void) {}

/* SWD: SWCLK and SWDIO outputs at logic 1, nRESET released (open-drain high). */
__STATIC_INLINE void PORT_SWD_SETUP(void)
{
    GPIO.out1_w1ts.val = DAP_HI(DAP_PIN_SWCLK) | DAP_HI(DAP_PIN_SWDIO) | DAP_HI(DAP_PIN_NRESET);
    GPIO.enable1_w1ts.val = DAP_HI(DAP_PIN_SWCLK) | DAP_HI(DAP_PIN_SWDIO);
}

/* Disconnected: SWCLK/SWDIO high-impedance, nRESET released. */
__STATIC_INLINE void PORT_OFF(void)
{
    GPIO.enable1_w1tc.val = DAP_HI(DAP_PIN_SWCLK) | DAP_HI(DAP_PIN_SWDIO);
    GPIO.out1_w1ts.val = DAP_HI(DAP_PIN_NRESET);
}

/* ── SWCLK / SWDIO ─────────────────────────────────────────────────────── */

__STATIC_FORCEINLINE uint32_t PIN_SWCLK_TCK_IN(void) { return (GPIO.in1.val >> (DAP_PIN_SWCLK - 32)) & 1U; }
__STATIC_FORCEINLINE void PIN_SWCLK_TCK_SET(void) { GPIO.out1_w1ts.val = DAP_HI(DAP_PIN_SWCLK); }
__STATIC_FORCEINLINE void PIN_SWCLK_TCK_CLR(void) { GPIO.out1_w1tc.val = DAP_HI(DAP_PIN_SWCLK); }

__STATIC_FORCEINLINE uint32_t PIN_SWDIO_TMS_IN(void) { return (GPIO.in1.val >> (DAP_PIN_SWDIO - 32)) & 1U; }
__STATIC_FORCEINLINE void PIN_SWDIO_TMS_SET(void) { GPIO.out1_w1ts.val = DAP_HI(DAP_PIN_SWDIO); }
__STATIC_FORCEINLINE void PIN_SWDIO_TMS_CLR(void) { GPIO.out1_w1tc.val = DAP_HI(DAP_PIN_SWDIO); }
__STATIC_FORCEINLINE uint32_t PIN_SWDIO_IN(void) { return (GPIO.in1.val >> (DAP_PIN_SWDIO - 32)) & 1U; }
__STATIC_FORCEINLINE void PIN_SWDIO_OUT(uint32_t bit)
{
    if (bit & 1U) {
        GPIO.out1_w1ts.val = DAP_HI(DAP_PIN_SWDIO);
    } else {
        GPIO.out1_w1tc.val = DAP_HI(DAP_PIN_SWDIO);
    }
}
__STATIC_FORCEINLINE void PIN_SWDIO_OUT_ENABLE(void) { GPIO.enable1_w1ts.val = DAP_HI(DAP_PIN_SWDIO); }
__STATIC_FORCEINLINE void PIN_SWDIO_OUT_DISABLE(void) { GPIO.enable1_w1tc.val = DAP_HI(DAP_PIN_SWDIO); }

/* No JTAG pins (DAP_JTAG 0) — stubs because of DAP.c (SWJ_Pins). */
__STATIC_FORCEINLINE uint32_t PIN_TDI_IN(void) { return 0U; }
__STATIC_FORCEINLINE void PIN_TDI_OUT(uint32_t bit) { (void)bit; }
__STATIC_FORCEINLINE uint32_t PIN_TDO_IN(void) { return 0U; }
__STATIC_FORCEINLINE uint32_t PIN_nTRST_IN(void) { return 0U; }
__STATIC_FORCEINLINE void PIN_nTRST_OUT(uint32_t bit) { (void)bit; }

/* nRESET (IO47) open-drain: 0 = pull the target into reset, 1 = release. */
__STATIC_FORCEINLINE uint32_t PIN_nRESET_IN(void) { return (GPIO.in1.val >> (DAP_PIN_NRESET - 32)) & 1U; }
__STATIC_FORCEINLINE void PIN_nRESET_OUT(uint32_t bit)
{
    if (bit & 1U) {
        GPIO.out1_w1ts.val = DAP_HI(DAP_PIN_NRESET);
    } else {
        GPIO.out1_w1tc.val = DAP_HI(DAP_PIN_NRESET);
    }
}

__STATIC_INLINE void LED_CONNECTED_OUT(uint32_t bit) { (void)bit; }
__STATIC_INLINE void LED_RUNNING_OUT(uint32_t bit) { (void)bit; }

__STATIC_INLINE uint32_t TIMESTAMP_GET(void) { return (uint32_t)esp_cpu_get_cycle_count(); }

/* Pins as GPIO with input enabled (SWDIO read / read-back), nRESET open-drain with pull-up.
 * PORT_OFF() then releases SWCLK/SWDIO to high impedance. */
__STATIC_INLINE void DAP_SETUP(void)
{
    /* Output levels first, then the pins become outputs: the output register starts at 0, so
     * configuring nRESET as an output before setting it pulled the target into reset at every
     * boot of the Mate (seen on HW: the target restarted with each Mate reboot / flash). */
    GPIO.out1_w1ts.val = DAP_HI(DAP_PIN_SWCLK) | DAP_HI(DAP_PIN_SWDIO) | DAP_HI(DAP_PIN_NRESET);
    gpio_config_t io = {
        .pin_bit_mask = (1ULL << DAP_PIN_SWCLK) | (1ULL << DAP_PIN_SWDIO),
        .mode = GPIO_MODE_INPUT_OUTPUT,
    };
    gpio_config(&io);
    gpio_config_t rst = {
        .pin_bit_mask = 1ULL << DAP_PIN_NRESET,
        .mode = GPIO_MODE_INPUT_OUTPUT_OD,
        .pull_up_en = GPIO_PULLUP_ENABLE,
    };
    gpio_config(&rst);
    PORT_OFF();
}

__STATIC_INLINE uint8_t RESET_TARGET(void) { return 0U; }

#endif /* __DAP_CONFIG_H__ */
