/* Minimal replacement for CMSIS cmsis_compiler.h for GCC/Xtensa (ESP32-S3) — macros only,
 * used by DAP.c, SW_DP.c and DAP.h. */
#pragma once

#ifndef __STATIC_INLINE
#define __STATIC_INLINE static inline
#endif
#ifndef __STATIC_FORCEINLINE
#define __STATIC_FORCEINLINE __attribute__((always_inline)) static inline
#endif
#ifndef __WEAK
#define __WEAK __attribute__((weak))
#endif
#ifndef __NOP
#define __NOP() __asm__ volatile("nop")
#endif
#ifndef __ASM
#define __ASM __asm__
#endif
