#include "dm_health.h"

void dm_health_init(dm_health_t *h, bool pending, uint32_t now_ms)
{
    h->flags = 0;
    h->pending = pending;
    h->decided = !pending;
    h->loops = 0;
    h->start_ms = now_ms;
}

void dm_health_set(dm_health_t *h, uint8_t flag)
{
    h->flags |= (uint8_t)(flag & DM_HEALTH_ALL);
}

void dm_health_sampler_loop(dm_health_t *h)
{
    if (h->loops < DM_HEALTH_LOOPS && ++h->loops >= DM_HEALTH_LOOPS) {
        dm_health_set(h, DM_HEALTH_SAMPLER);
    }
}

uint8_t dm_health_missing(const dm_health_t *h)
{
    return (uint8_t)(DM_HEALTH_ALL & ~h->flags);
}

dm_health_act_t dm_health_step(dm_health_t *h, uint32_t now_ms)
{
    if (h->decided) {
        return DM_HEALTH_WAIT;
    }
    if (dm_health_missing(h) == 0) {
        h->decided = true;
        return DM_HEALTH_CONFIRM;
    }
    if ((uint32_t)(now_ms - h->start_ms) >= DM_HEALTH_DEADLINE_MS) { /* unsigned: a wrapped clock still works */
        h->decided = true;
        return DM_HEALTH_RESTART;
    }
    return DM_HEALTH_WAIT;
}
