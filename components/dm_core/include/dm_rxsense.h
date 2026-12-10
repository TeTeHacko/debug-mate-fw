/*
 * dm_rxsense — what the target sends over the UART, sensed from the received bytes, so the Mate can
 * set itself up without a person: the display protocol (docs/DISPLAY.md) switches the
 * port to its display view, text after the frames stop switches it back, and bytes that are mostly
 * neither text nor packets (the UART at a rate the board does not send) start an auto-baud.
 *
 * Fed every received byte. Decides in windows of DM_SENSE_WINDOW_MS; each event is reported once,
 * on the change, so a person can still pick another view or rate afterwards.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dm_display.h"

#ifdef __cplusplus
extern "C" {
#endif

#define DM_SENSE_WINDOW_MS 500u
#define DM_SENSE_MIN_BYTES 64u    /* fewer bytes in a window say nothing */
#define DM_SENSE_GARBAGE_PCT 30u  /* this share of the window's bytes neither text nor packets (a log
                                   * with colour escapes has ~3 %; 1 Mbaud frames read at 115200: 64 %) */
#define DM_SENSE_QUIET_MS 3000u   /* no display packet this long: the frames stopped */
#define DM_SENSE_TEXT_LINES 2u    /* this many text lines after they stopped: back to text */
#define DM_SENSE_RETRY_MS 10000u  /* a garbage report at most this often */

typedef enum {
    DM_SENSE_NONE,
    DM_SENSE_DISPLAY, /* the first valid display packet (after none for DM_SENSE_QUIET_MS) */
    DM_SENSE_TEXT,    /* the frames stopped and text lines came */
    DM_SENSE_GARBAGE, /* a window of mostly undecodable bytes: probably the wrong baud rate */
} dm_sense_event_t;

typedef struct {
    dm_disp_rx_t rx; /* the packet framer (CRC-checked): ~33 KB, keep it out of internal RAM */
    bool started, display;
    uint32_t t0_ms, bytes, bad, packets; /* the current window */
    uint32_t last_packet_ms;
    uint32_t text_lines;                  /* since the last packet */
    uint32_t line_len, line_bad;          /* the line being received */
    uint8_t utf8_more;                    /* continuation bytes the last UTF-8 lead byte promised */
    uint32_t holdoff_until_ms;            /* no garbage report before this */
} dm_rxsense_t;

void dm_rxsense_init(dm_rxsense_t *s);
/* The bytes received at now_ms; the event they completed, if any (one per call: display first). */
dm_sense_event_t dm_rxsense_feed(dm_rxsense_t *s, const uint8_t *data, size_t n, uint32_t now_ms);
/* No garbage report for `ms` from now_ms (an auto-baud that changed nothing: a binary protocol). */
void dm_rxsense_holdoff(dm_rxsense_t *s, uint32_t now_ms, uint32_t ms);
/* The rate changed: forget the window (its bytes were received at the old one). */
void dm_rxsense_rate_changed(dm_rxsense_t *s);

#ifdef __cplusplus
}
#endif
