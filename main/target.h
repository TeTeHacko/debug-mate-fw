#pragma once
#include <stdbool.h>
#include <stdint.h>

#include "dm_nrfpins.h"

/* The board in the XIAO socket (see target.c). */
typedef enum { TARGET_IDLE = 0, TARGET_PROBING, TARGET_DONE, TARGET_BUSY } target_state_t;

typedef struct {
    target_state_t state;
    bool present;          /* draws current (> 100 µA) */
    bool swd;              /* answered on SWD */
    uint32_t idcode;       /* DP IDCODE */
    uint32_t cpuid;        /* SCB CPUID (0 if memory not readable) */
    uint32_t deviceid[2];  /* nRF52 FICR DEVICEID (0 if not nRF52) */
    uint32_t probe_ms;     /* duration of the last probe */
    bool interrupted;      /* the host took the DAP during the flash scan (probe repeated later) */
    char chip[64];         /* "nRF52840-QIAA, 1024 KB flash, 256 KB RAM", "Cortex-M0+", … */
    char firmware[48];     /* "MeshCore v1.18.0-tth1a2b3c4", "MeshCore", "" */
    char bootloader[33];   /* "UF2 0.11.0-10-g307cfeb" (Adafruit nRF52 bootloader), "" */
    char uart_chip[24];    /* from the UART: "ESP32-S3" */
    char uart_firmware[48];/* from the UART: "app …", a FW-ID */
    char uart_bootloader[32]; /* from the UART: "ESP-IDF v6.1.1" (2nd stage bootloader) */
} target_info_t;

void target_init(void);  /* before usb_init(): vendor requests may read the state at once */
void target_start(void); /* the presence / probe task */
void target_get(target_info_t *out);
void target_request_probe(void); /* probe now (dmctl target) */

/* Pin state of an nRF52840 XIAO over SWD: request a fresh read (done by the target task within
 * ~250 ms), get the last one and its age. false = never read / not an nRF52840 answering on SWD. */
void target_request_pins(void);
bool target_get_pins(dm_nrf_pin_t out[DM_NRF_PINS], uint32_t *age_ms);
