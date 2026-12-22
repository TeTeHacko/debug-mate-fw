/*
 * dm_uartlog — UART scrollback and auto-baud logic.
 *
 * Scrollback: a ring of fixed-size line slots (storage supplied by the caller, PSRAM on the device).
 * Each line keeps the time of its first character. '\n' ends a line, '\r' is dropped, tab becomes a
 * space, other non-printable bytes become '.'. Lines longer than DM_SB_LINE_MAX continue in the next
 * slot (flag DM_SB_F_CONT). The line being received is visible as the newest entry.
 *
 * Auto-baud: the UART hardware measures the shortest low / high pulse on RX (in clock cycles);
 * the shortest pulse is one bit. The estimate is snapped to the nearest standard rate.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_SB_LINE_MAX 96

enum { DM_SB_F_CONT = 1u << 0 }; /* continuation of the previous (too long) line */

typedef struct {
    uint32_t t_ms;
    uint8_t len, flags;
    char text[DM_SB_LINE_MAX];
} dm_sb_line_t;

typedef struct {
    dm_sb_line_t *slots;
    uint32_t cap;
    uint32_t newest; /* slot index of the newest line */
    uint32_t count;  /* valid lines incl. the open one (≤ cap) */
    uint32_t seq;    /* sequence number of the newest line (total lines ever − 1) */
    bool open;       /* the newest line is still being received */
} dm_sb_t;

void dm_sb_init(dm_sb_t *sb, dm_sb_line_t *slots, uint32_t cap);
void dm_sb_clear(dm_sb_t *sb);
void dm_sb_feed(dm_sb_t *sb, const uint8_t *data, size_t n, uint32_t now_ms);

/* Line `back` positions before the newest (0 = newest); NULL when out of range.
 * *seq (optional) receives its sequence number. */
const dm_sb_line_t *dm_sb_get(const dm_sb_t *sb, uint32_t back, uint32_t *seq);
/* Oldest complete line after the cursor (-1 before sequence zero), among the newest limit lines. */
const dm_sb_line_t *dm_sb_next_complete(const dm_sb_t *sb, int64_t last, uint32_t limit, uint32_t *seq);

/*
 * Baud estimate from measured RX pulse durations (both levels, in ticks of res_hz; e.g. RMT RX).
 * Every pulse of a UART signal is a whole number of bit times: the bit time is seeded from the
 * shortest pulse that is not an isolated glitch, then refined over all pulses of 1…10 bits
 * (longer ones are idle gaps). Returns 0 with fewer than DM_AUTOBAUD_MIN_EDGES usable pulses.
 * `unit_x16` (optional) receives the bit time in 1/16 ticks (diagnostics).
 */
uint32_t dm_autobaud_from_pulses(const uint32_t *ticks, size_t n, uint32_t res_hz, uint32_t *unit_x16);

/* Nearest standard rate (300 … 5 000 000: the display protocol runs at up to 5 Mbaud) within ±6 %, else 0. */
uint32_t dm_autobaud_snap(uint32_t measured);

#define DM_AUTOBAUD_MIN_EDGES 40

#ifdef __cplusplus
}
#endif
