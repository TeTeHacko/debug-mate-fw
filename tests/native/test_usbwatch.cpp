// Host tests: the USB stall watch (dm_usbwatch) — when an aborted control IN transfer counts as a stall.
#include "check.h"
#include "dm_usbwatch.h"

static const uint32_t EPENA = 1u << 31;

static dm_usbwatch_regs_t regs(bool in_enabled, uint32_t tsiz, uint32_t frame)
{
    // DIEPCTL0 as seen on the deaf core: 0x80028000 (EPENA, NAKSTS, USBACTEP)
    return {in_enabled ? 0x80028000u : 0x00008000u, tsiz, frame << 8};
}

// Feed samples every 100 ms for ms; frame advances with the time unless sof is false.
static bool run(dm_usbwatch_t *w, uint32_t *t, uint32_t ms, bool in_enabled, uint32_t tsiz, bool sof)
{
    bool fired = false;
    for (uint32_t k = 0; k < ms / 100; k++, *t += 100) { // counted: *t may wrap around
        uint32_t frame = sof ? (*t & 0x7FF) : 5;
        dm_usbwatch_regs_t r = regs(in_enabled, tsiz, frame);
        if (dm_usbwatch_step(w, &r, *t)) fired = true;
    }
    return fired;
}

int main()
{
    CHECK((regs(true, 0, 0).diepctl0 & EPENA) != 0, "EPENA");
    dm_usbwatch_t w;

    // idle bus with SOFs: never
    dm_usbwatch_init(&w);
    uint32_t t = 1000;
    CHECK(!run(&w, &t, 60000, false, 0, true), "idle fired");

    // the deaf core: EP0 IN enabled, 1472 bytes left (4096 - 2624), SOFs coming → after 3 s
    dm_usbwatch_init(&w);
    t = 1000;
    CHECK(!run(&w, &t, 2900, true, 0x00080000u | 1472, true), "fired before 3 s");
    CHECK(run(&w, &t, 300, true, 0x00080000u | 1472, true), "stall not reported after 3 s");

    // a suspended bus (no SOFs) with the same leftover: not a stall
    dm_usbwatch_init(&w);
    t = 1000;
    CHECK(!run(&w, &t, 10000, true, 0x00080000u | 1472, false), "fired without SOFs");

    // a long transfer that moves (the size changes every sample): never
    dm_usbwatch_init(&w);
    bool fired = false;
    for (uint32_t k = 0, ms = 0; k < 100; k++, ms += 100) {
        dm_usbwatch_regs_t r = regs(true, 4096 - 64 * k, ms & 0x7FF);
        fired |= dm_usbwatch_step(&w, &r, ms);
    }
    CHECK(!fired, "a moving transfer fired");

    // stuck 2.5 s, then the transfer ends (EPENA clears): the clock starts again from zero
    dm_usbwatch_init(&w);
    t = 1000;
    CHECK(!run(&w, &t, 2500, true, 64, true), "fired early");
    CHECK(!run(&w, &t, 200, false, 0, true), "fired idle");
    CHECK(!run(&w, &t, 2500, true, 64, true), "the earlier stuck time was kept");
    CHECK(run(&w, &t, 1000, true, 64, true), "the new stall not reported");

    // the millisecond clock wrapping around mid-stall
    dm_usbwatch_init(&w);
    t = 0xFFFFFFFFu - 1500;
    CHECK(run(&w, &t, 3200, true, 64, true), "wrap: stall not reported");

    return check_summary();
}
