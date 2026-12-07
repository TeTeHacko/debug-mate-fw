/* The core dump of the last crash, see coredump.c. */
#pragma once

#include <stddef.h>
#include <stdint.h>

#include "dm_coredump.h"

void coredump_start(void);
/* From the TinyUSB task (vendor requests); none of them blocks. */
size_t coredump_info(char *out, size_t cap);                 /* dm_coredump_text, "" while scanning */
size_t coredump_read(uint32_t off, uint8_t *out, size_t n); /* the stored dump's bytes */
void coredump_erase(void);                                   /* then scanned again */
void coredump_crash_test(void);                              /* abort() 200 ms later: a test dump */
