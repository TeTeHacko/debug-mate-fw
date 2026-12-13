#include "dm_steps.h"

void dm_steps_undo(const dm_step_t *steps, size_t n, void *ctx)
{
    while (n > 0) {
        n--;
        if (steps[n].undo) {
            steps[n].undo(ctx);
        }
    }
}

int dm_steps_run(const dm_step_t *steps, size_t n, void *ctx)
{
    for (size_t i = 0; i < n; i++) {
        if (!steps[i].run(ctx)) {
            dm_steps_undo(steps, i, ctx);
            return (int)i;
        }
    }
    return -1;
}
