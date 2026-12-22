#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dm_uartlog.h"

/*
 * UART bridge: TinyUSB CDC-ACM ↔ UART1 (TX=43, RX=44, mux XIAO/Grove = GPIO48)
 * + monitor of the last bytes from the target for the display + 1200 bps touch → ROM bootloader.
 */
void bridge_init(void);                  /* before usb_init(): lock, scrollback, tasks */
void bridge_start(uint32_t baud, bool grove); /* after usb_init(): UART driver + CDC */
void bridge_set_baud(uint32_t baud); /* from the UI */
void bridge_set_grove(bool grove);
bool bridge_get_grove(void);
bool bridge_reboot_to_rom(void);     /* reboot into ROM download mode (touch and remote command) */
uint32_t bridge_get_baud(void);      /* current (the host can change it too via line coding) */

typedef struct {
    uint32_t rx_bytes; /* target → PC */
    uint32_t tx_bytes; /* PC → target */
    bool usb_connected;
} bridge_stats_t;

void bridge_get_stats(bridge_stats_t *out);
bool bridge_write(const uint8_t *data, size_t n); /* PC → target without the CDC port (dmctl send / Web UI) */
size_t bridge_monitor_tail(char *out, size_t out_len);

/* Scrollback: line `back` before the newest (0 = newest), copied out; false = out of range. */
bool bridge_log_line(uint32_t back, dm_sb_line_t *out, uint32_t *seq);
bool bridge_next_log_line(int64_t last, dm_sb_line_t *out, uint32_t *seq);
uint32_t bridge_log_count(void);
bool bridge_log_open(void); /* the newest line is still being received (no newline yet) */
void bridge_log_text(const char *line); /* a whole line into the scrollback (the I2C sniffer) */

/* Auto-baud: measure the target's rate for up to 5 s and apply it (async). */
typedef enum { BRIDGE_AB_IDLE = 0, BRIDGE_AB_RUNNING, BRIDGE_AB_OK, BRIDGE_AB_FAILED } bridge_autobaud_state_t;
void bridge_autobaud_start(void);
/* raw: shortest pulse [25 ns ticks], bit time [1/16 ticks], pulses captured in the last run (diagnostics). */
/* The rate the board really sends: the last auto-baud's result (0 = unknown). Forgotten when the set rate
 * changes by other means or the pins leave UART mode. */
uint32_t bridge_measured_baud(void);
bridge_autobaud_state_t bridge_autobaud_state(uint32_t *measured, uint32_t raw[3]);

/* What the board started to send (dm_rxsense): DM_SENSE_DISPLAY, DM_SENSE_TEXT, or
 * DM_SENSE_NONE; each event once. (The wrong rate the bridge handles itself: an auto-baud.) */
int bridge_sense_take(void);

/* The UART on the pins (UART mode) or off them (port.c uses them as I2C / GPIO). */
void bridge_attach(bool on);

/* Self-test: internal TX→RX loopback of the bridge UART (dmctl loopback on|off). */
void bridge_set_loopback(bool on);
bool bridge_loopback(void); /* the loopback state in effect (GET_STATUS flag) */
