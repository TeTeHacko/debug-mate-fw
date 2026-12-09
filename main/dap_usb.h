#pragma once
#include <stdbool.h>
#include <stdint.h>

/* CMSIS-DAP v2 over vendor bulk: a task processes commands from the PC (OpenOCD, pyOCD, probe-rs). */
void dap_start(void);

/* Run fn(arg) in the DAP task while the host has no debug session (no port connected, no packet
 * for 1 s). Blocks up to timeout_ms; false if it could not run (host busy). fn uses dap_exec()
 * and should give up early when dap_host_waiting() turns true. */
bool dap_run_exclusive(void (*fn)(void *), void *arg, uint32_t timeout_ms);
bool dap_host_waiting(void);
/* A debugger on the PC is using the SWD port (connected, or a packet within the last second). */
bool dap_host_active(void);
/* Bytes of DAP requests and responses so far (wraps): the SWD throughput in the menu. */
uint32_t dap_bytes(void);
/* One CMSIS-DAP command (request → response, DAP_PACKET_SIZE buffers), only from such a job. */
uint32_t dap_exec(const uint8_t *request, uint8_t *response);
