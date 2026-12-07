/*
 * dm_bridge — pure UART bridge logic and switching to the bootloader:
 *
 *  - dm_monitor: ring buffer of the last bytes from the target for display output
 *    (non-printable characters → '.', CR dropped, LF kept).
 *  - dm_touch: "1200 bps touch" like Arduino: the host sets line coding to 1200 Bd and drops
 *    DTR → reboot into ROM download mode (flash without the BOOT button).
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_MONITOR_SIZE 1024
#define DM_TOUCH_BAUD 1200

typedef struct {
    char buf[DM_MONITOR_SIZE];
    size_t head; /* index of the next write */
    size_t len;  /* number of valid characters (≤ DM_MONITOR_SIZE) */
} dm_monitor_t;

void dm_monitor_init(dm_monitor_t *m);
void dm_monitor_append(dm_monitor_t *m, const uint8_t *data, size_t n);
/* Copies the last max(out_len-1) characters as a C string. Returns the length. */
size_t dm_monitor_tail(const dm_monitor_t *m, char *out, size_t out_len);

typedef struct {
    uint32_t baud; /* last line coding from the host */
    bool dtr;
} dm_touch_t;

void dm_touch_init(dm_touch_t *t);
/* Returns true if the device should reboot into the ROM bootloader (only the falling edge of DTR at 1200 Bd). */
bool dm_touch_line_coding(dm_touch_t *t, uint32_t baud);
bool dm_touch_line_state(dm_touch_t *t, bool dtr);

/*
 * Host baud policy: the host's line coding applies only while the port is open (DTR = 1).
 * Linux cdc_acm sends 9600 8N1 at enumeration, before anybody opens the port — that must not
 * override the UI/persisted baud. When the port opens, the host's last coding is applied
 * (the kernel does not resend an unchanged coding, so the terminal would otherwise run at a
 * different rate than the UART). 1200 Bd is the bootloader touch, never applied.
 */
typedef struct {
    uint32_t coding; /* last line coding from the host (0 = none yet) */
    bool dtr;
} dm_hostbaud_t;

void dm_hostbaud_init(dm_hostbaud_t *h);
/* Return the baud rate to apply to the UART now, or 0 for "leave it". */
uint32_t dm_hostbaud_line_coding(dm_hostbaud_t *h, uint32_t baud);
uint32_t dm_hostbaud_line_state(dm_hostbaud_t *h, bool dtr);

/*
 * Traffic indicator (RX/TX "LED" on the display): lit while a byte counter keeps moving and for
 * DM_ACTIVITY_HOLD_MS after its last change, so a single byte is still visible at a 100 ms UI tick.
 * The first update only latches the counter (traffic before the UI started does not light it).
 */
#define DM_ACTIVITY_HOLD_MS 300u

typedef struct {
    uint32_t last;     /* counter at the previous update */
    uint32_t until_ms; /* lit until this time */
    bool init, lit;
} dm_activity_t;

bool dm_activity_update(dm_activity_t *a, uint32_t counter, uint32_t now_ms);

#ifdef __cplusplus
}
#endif
