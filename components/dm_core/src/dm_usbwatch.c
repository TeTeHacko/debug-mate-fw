#include "dm_usbwatch.h"

#include <string.h>

#define EPENA (1u << 31)
#define SOFFN(dsts) (((dsts) >> 8) & 0x3FFFu)

void dm_usbwatch_init(dm_usbwatch_t *w)
{
    memset(w, 0, sizeof *w);
}

bool dm_usbwatch_step(dm_usbwatch_t *w, const dm_usbwatch_regs_t *r, uint32_t now_ms)
{
    /* stuck: EP0 IN enabled and its transfer exactly where it was, while the host sends SOFs */
    bool stuck = (r->diepctl0 & EPENA) && (w->last.diepctl0 & EPENA) && r->dieptsiz0 == w->last.dieptsiz0 &&
                 SOFFN(r->dsts) != SOFFN(w->last.dsts);
    w->last = *r;
    if (!stuck) {
        w->armed = false;
        return false;
    }
    if (!w->armed) {
        w->armed = true;
        w->since_ms = now_ms;
    }
    return now_ms - w->since_ms >= DM_USBWATCH_MS;
}
