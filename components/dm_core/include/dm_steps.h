/*
 * dm_steps — a start-up sequence of steps with undo (pure logic, host-tested).
 *
 * Each step acquires one thing (memory, a queue, a DMA channel, ...); `undo` releases it and must be
 * safe to call when the step did not run (the resource is NULL / not held). When step k fails, the
 * steps k-1 .. 0 are undone in reverse order and the index k is reported: nothing stays held, and the
 * sequence can be run again. A failing `run` cleans up its own partial work itself.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    const char *name;
    bool (*run)(void *ctx);  /* true = acquired */
    void (*undo)(void *ctx); /* NULL = nothing to release */
} dm_step_t;

/* Runs steps 0 .. n-1. Returns -1 when all succeeded, else the index of the step that failed
 * (the earlier ones are undone already). */
int dm_steps_run(const dm_step_t *steps, size_t n, void *ctx);

/* Undoes steps n-1 .. 0 (a close after a successful run). */
void dm_steps_undo(const dm_step_t *steps, size_t n, void *ctx);

#ifdef __cplusplus
}
#endif
