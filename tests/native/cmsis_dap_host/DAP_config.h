/*
 * Host stand-in for components/cmsis_dap/port/DAP_config.h: the same configuration, the pins as
 * plain variables and a timestamp that advances by one tick per read — enough to run the vendored
 * DAP.c / SW_DP.c on the host (tests/native/test_cmsis_dap.cpp). DAP.h is compiled with
 * -D__CC_ARM there, which selects its plain C PIN_DELAY_SLOW loop.
 */
#ifndef __DAP_CONFIG_H__
#define __DAP_CONFIG_H__

#include <stdint.h>

#include "cmsis_compiler.h"

#define CPU_CLOCK 240000000U
#define IO_PORT_WRITE_CYCLES 8U
#define DELAY_SLOW_CYCLES 3U

#define DAP_SWD 1
#define DAP_JTAG 0
#define DAP_JTAG_DEV_CNT 0U
#define DAP_DEFAULT_PORT 1U
#define DAP_DEFAULT_SWJ_CLOCK 1000000U

#define DAP_PACKET_SIZE 64U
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

#define TIMESTAMP_CLOCK 1000000U /* 1 tick = 1 µs */
#define TARGET_FIXED 0

#ifdef __cplusplus
extern "C" {
#endif
/* Pin levels as the target drives them back (inputs) and as the DAP drives them (outputs). */
extern uint32_t host_swclk, host_swdio, host_nreset;
extern uint32_t host_nreset_stuck; /* the target holds nRESET high: driving it low has no effect */
extern uint32_t host_timestamp_reads; /* TIMESTAMP_GET() calls, = ticks elapsed */
#ifdef __cplusplus
}
#endif

__STATIC_INLINE uint8_t DAP_GetVendorString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetProductString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetSerNumString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetTargetDeviceVendorString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetTargetDeviceNameString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetTargetBoardVendorString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetTargetBoardNameString(char *str) { (void)str; return 0U; }
__STATIC_INLINE uint8_t DAP_GetProductFirmwareVersionString(char *str) { (void)str; return 0U; }

__STATIC_INLINE void PORT_JTAG_SETUP(void) {}
__STATIC_INLINE void PORT_SWD_SETUP(void) { host_swclk = host_swdio = host_nreset = 1U; }
__STATIC_INLINE void PORT_OFF(void) { host_nreset = 1U; }

__STATIC_FORCEINLINE uint32_t PIN_SWCLK_TCK_IN(void) { return host_swclk; }
__STATIC_FORCEINLINE void PIN_SWCLK_TCK_SET(void) { host_swclk = 1U; }
__STATIC_FORCEINLINE void PIN_SWCLK_TCK_CLR(void) { host_swclk = 0U; }
__STATIC_FORCEINLINE uint32_t PIN_SWDIO_TMS_IN(void) { return host_swdio; }
__STATIC_FORCEINLINE void PIN_SWDIO_TMS_SET(void) { host_swdio = 1U; }
__STATIC_FORCEINLINE void PIN_SWDIO_TMS_CLR(void) { host_swdio = 0U; }
__STATIC_FORCEINLINE uint32_t PIN_SWDIO_IN(void) { return host_swdio; }
__STATIC_FORCEINLINE void PIN_SWDIO_OUT(uint32_t bit) { host_swdio = bit & 1U; }
__STATIC_FORCEINLINE void PIN_SWDIO_OUT_ENABLE(void) {}
__STATIC_FORCEINLINE void PIN_SWDIO_OUT_DISABLE(void) {}
__STATIC_FORCEINLINE uint32_t PIN_TDI_IN(void) { return 0U; }
__STATIC_FORCEINLINE void PIN_TDI_OUT(uint32_t bit) { (void)bit; }
__STATIC_FORCEINLINE uint32_t PIN_TDO_IN(void) { return 0U; }
__STATIC_FORCEINLINE uint32_t PIN_nTRST_IN(void) { return 0U; }
__STATIC_FORCEINLINE void PIN_nTRST_OUT(uint32_t bit) { (void)bit; }
__STATIC_FORCEINLINE uint32_t PIN_nRESET_IN(void) { return host_nreset; }
__STATIC_FORCEINLINE void PIN_nRESET_OUT(uint32_t bit) { host_nreset = host_nreset_stuck ? 1U : (bit & 1U); }

__STATIC_INLINE void LED_CONNECTED_OUT(uint32_t bit) { (void)bit; }
__STATIC_INLINE void LED_RUNNING_OUT(uint32_t bit) { (void)bit; }

__STATIC_INLINE uint32_t TIMESTAMP_GET(void) { return host_timestamp_reads++; }

__STATIC_INLINE void DAP_SETUP(void) { PORT_OFF(); }
__STATIC_INLINE uint8_t RESET_TARGET(void) { return 0U; }

#endif /* __DAP_CONFIG_H__ */
