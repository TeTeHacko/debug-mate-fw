// dm_health: confirm a pending image when UI, sampler and USB are all healthy; roll back (restart)
// when they are not within the deadline.
#include "check.h"

extern "C" {
#include "dm_health.h"
}

static void sampler_runs(dm_health_t *h, unsigned n)
{
    for (unsigned i = 0; i < n; i++) {
        dm_health_sampler_loop(h);
    }
}

int main()
{
    // all three in time: one confirm, then nothing
    {
        dm_health_t h;
        dm_health_init(&h, true, 1000);
        CHECK(dm_health_step(&h, 1000) == DM_HEALTH_WAIT, "nothing yet");
        dm_health_set(&h, DM_HEALTH_UI);
        dm_health_set(&h, DM_HEALTH_USB);
        sampler_runs(&h, DM_HEALTH_LOOPS - 1);
        CHECK(dm_health_missing(&h) == DM_HEALTH_SAMPLER, "99 loops are not enough: %u", dm_health_missing(&h));
        CHECK(dm_health_step(&h, 5000) == DM_HEALTH_WAIT, "waits");
        sampler_runs(&h, 1);
        CHECK(dm_health_missing(&h) == 0, "all set");
        CHECK(dm_health_step(&h, 6000) == DM_HEALTH_CONFIRM, "confirm");
        CHECK(dm_health_step(&h, 6100) == DM_HEALTH_WAIT, "once");
        CHECK(dm_health_step(&h, 1000 + 2 * DM_HEALTH_DEADLINE_MS) == DM_HEALTH_WAIT, "no restart after the confirm");
    }
    // one missing at the deadline: a restart naming it, once
    for (unsigned miss = 1; miss <= DM_HEALTH_USB; miss <<= 1) {
        dm_health_t h;
        dm_health_init(&h, true, 0);
        dm_health_set(&h, (uint8_t)(DM_HEALTH_ALL & ~miss));
        if (miss != DM_HEALTH_SAMPLER) {
            sampler_runs(&h, DM_HEALTH_LOOPS);
            dm_health_set(&h, DM_HEALTH_SAMPLER);
        }
        // (the sampler flag is set directly above unless it is the missing one)
        if (miss == DM_HEALTH_SAMPLER) {
            sampler_runs(&h, 50);
        }
        CHECK(dm_health_missing(&h) == miss, "missing %u vs %u", dm_health_missing(&h), miss);
        CHECK(dm_health_step(&h, DM_HEALTH_DEADLINE_MS - 1) == DM_HEALTH_WAIT, "not yet");
        CHECK(dm_health_step(&h, DM_HEALTH_DEADLINE_MS) == DM_HEALTH_RESTART, "restart, missing %u", miss);
        CHECK(dm_health_step(&h, DM_HEALTH_DEADLINE_MS + 1) == DM_HEALTH_WAIT, "once");
    }
    // the last flag arriving exactly at the deadline still confirms (checked first)
    {
        dm_health_t h;
        dm_health_init(&h, true, 0);
        dm_health_set(&h, DM_HEALTH_ALL);
        CHECK(dm_health_step(&h, DM_HEALTH_DEADLINE_MS) == DM_HEALTH_CONFIRM, "all set at the deadline");
    }
    // setting twice, junk bits, extra loops: harmless
    {
        dm_health_t h;
        dm_health_init(&h, true, 0);
        dm_health_set(&h, DM_HEALTH_UI);
        dm_health_set(&h, DM_HEALTH_UI);
        dm_health_set(&h, 0xF0);
        sampler_runs(&h, 100000);
        CHECK(dm_health_missing(&h) == DM_HEALTH_USB, "%u", dm_health_missing(&h));
    }
    // the millisecond clock wraps: the deadline is measured by difference
    {
        dm_health_t h;
        dm_health_init(&h, true, 0xFFFFFFFFu - 10000u);
        CHECK(dm_health_step(&h, 20000) == DM_HEALTH_WAIT, "30 s after, across the wrap");
        CHECK(dm_health_step(&h, 50000) == DM_HEALTH_RESTART, "60 s after, across the wrap");
    }
    // not pending (an already valid image): never acts, whatever happens
    {
        dm_health_t h;
        dm_health_init(&h, false, 0);
        CHECK(dm_health_step(&h, 0) == DM_HEALTH_WAIT, "valid image");
        dm_health_set(&h, DM_HEALTH_ALL);
        CHECK(dm_health_step(&h, 1) == DM_HEALTH_WAIT, "no confirm of a valid image");
        CHECK(dm_health_step(&h, 10 * DM_HEALTH_DEADLINE_MS) == DM_HEALTH_WAIT, "no restart of a valid image");
    }
    return check_summary();
}
