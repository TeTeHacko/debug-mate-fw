/*
 * dm_health — confirm a new firmware image only when it is healthy (pure logic, host-tested).
 *
 * A freshly updated image boots "pending verify". It is confirmed when all of these happened:
 *   UI       the display got its first complete frame flushed,
 *   SAMPLER  the power sampler's loop ran DM_HEALTH_LOOPS times (whatever it found: a missing INA228,
 *            no calibration, no target must not count against the image — the old one cannot fix
 *            hardware, it would only ping-pong),
 *   USB      a host mounted the device.
 * If they do not all happen within DM_HEALTH_DEADLINE_MS of boot, the firmware restarts and the
 * bootloader goes back to the previous (valid) image. A running image that is not pending does nothing.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_HEALTH_UI 1u
#define DM_HEALTH_SAMPLER 2u
#define DM_HEALTH_USB 4u
#define DM_HEALTH_ALL (DM_HEALTH_UI | DM_HEALTH_SAMPLER | DM_HEALTH_USB)
#define DM_HEALTH_LOOPS 100u
#define DM_HEALTH_DEADLINE_MS 60000u

typedef enum {
    DM_HEALTH_WAIT,    /* nothing to do (yet, or already decided) */
    DM_HEALTH_CONFIRM, /* all flags set in time: mark the image valid (returned once) */
    DM_HEALTH_RESTART, /* the deadline passed with flags missing: restart to roll back (returned once) */
} dm_health_act_t;

typedef struct {
    uint8_t flags;
    bool pending, decided;
    uint32_t loops;
    uint32_t start_ms; /* now_ms at dm_health_init */
} dm_health_t;

/* `pending`: the running image awaits confirmation. */
void dm_health_init(dm_health_t *h, bool pending, uint32_t now_ms);
void dm_health_set(dm_health_t *h, uint8_t flag); /* idempotent */
void dm_health_sampler_loop(dm_health_t *h);      /* one sampler iteration; DM_HEALTH_LOOPS set the flag */
dm_health_act_t dm_health_step(dm_health_t *h, uint32_t now_ms);
uint8_t dm_health_missing(const dm_health_t *h);  /* DM_HEALTH_* bits not set yet */

#ifdef __cplusplus
}
#endif
