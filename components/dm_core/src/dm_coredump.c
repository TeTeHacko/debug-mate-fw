#include "dm_coredump.h"

#include <stdio.h>

size_t dm_coredump_text(const dm_coredump_t *c, char *out, size_t cap)
{
    static const char *const st[] = {"no-partition", "none", "corrupt", "ok"};
    if (cap == 0) {
        return 0;
    }
    size_t n = 0;
#define PUT(...)                                                                                     \
    do {                                                                                             \
        int w_ = snprintf(out + n, cap - n, __VA_ARGS__);                                            \
        n += w_ < 0 ? 0 : (size_t)w_ < cap - n ? (size_t)w_ : cap - n - 1;                           \
    } while (0)
    PUT("state=%s\n", st[c->state <= DM_COREDUMP_OK ? c->state : DM_COREDUMP_NONE]);
    if (c->state == DM_COREDUMP_CORRUPT) {
        PUT("size=%lu\n", (unsigned long)c->size);
    }
    if (c->state != DM_COREDUMP_OK) {
        return n;
    }
    PUT("size=%lu\ntask=%.15s\npc=0x%08lx\nbt=", (unsigned long)c->size, c->task, (unsigned long)c->pc);
    uint32_t depth = c->depth < DM_COREDUMP_BT_MAX ? c->depth : DM_COREDUMP_BT_MAX;
    for (uint32_t i = 0; i < depth; i++) {
        PUT(i ? " 0x%08lx" : "0x%08lx", (unsigned long)c->bt[i]);
    }
    PUT("\nbt_corrupted=%d\ncause=%lu\nvaddr=0x%08lx\nelf_sha=%.16s\nreason=%.95s\n", c->corrupted ? 1 : 0,
        (unsigned long)c->exc_cause, (unsigned long)c->exc_vaddr, c->elf_sha, c->reason);
#undef PUT
    return n;
}
