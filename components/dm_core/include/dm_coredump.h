/*
 * dm_coredump — the summary of a stored crash core dump as "key=value" lines for the host
 * (DM_REQ_COREDUMP; pure formatting, host-tested). The firmware (main/coredump.c) fills it from
 * esp_core_dump_get_summary() at boot; dmctl coredump parses it and symbolizes the backtrace with
 * the app's ELF (matched by elf_sha, the first characters of the ELF file's SHA-256).
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum {
    DM_COREDUMP_NO_PARTITION, /* a partition table without "coredump" (installed before it) */
    DM_COREDUMP_NONE,         /* no crash stored */
    DM_COREDUMP_CORRUPT,      /* a dump whose checksum does not match */
    DM_COREDUMP_OK,
} dm_coredump_state_t;

#define DM_COREDUMP_BT_MAX 16

typedef struct {
    dm_coredump_state_t state;
    uint32_t size; /* bytes of the dump (DM_REQ_COREDUMP_READ) */
    char task[16];
    uint32_t pc;
    uint32_t bt[DM_COREDUMP_BT_MAX];
    uint32_t depth;
    bool corrupted; /* the backtrace could not be followed to its end */
    uint32_t exc_cause, exc_vaddr;
    char reason[96];  /* the panic reason, e.g. "abort() was called at PC 0x42… on core 0" */
    char elf_sha[17]; /* hex prefix of the crashing app's ELF SHA-256 */
} dm_coredump_t;

/* "state=ok\nsize=…\ntask=…\npc=0x…\nbt=0x… 0x…\nbt_corrupted=0\ncause=…\nvaddr=0x…\n
 * elf_sha=…\nreason=…\n"; only "state=…\n" without a dump. Returns the length (≤ cap - 1). */
size_t dm_coredump_text(const dm_coredump_t *c, char *out, size_t cap);

#ifdef __cplusplus
}
#endif
