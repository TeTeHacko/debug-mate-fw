/*
 * dm_i2ccensus — who answers on a sniffed I2C bus (pure logic, host-tested). Fed with the
 * sniffer's transaction lines ("0x40 W 00 | R 41 27", "0x38 W NACK"); keeps the addresses that
 * acknowledged and notices when one stops: DM_CENSUS_LOST_AFTER NACKs in a row of an address
 * that answered before — a sensor unplugged, unpowered or wired with SDA / SCL swapped (the
 * sniffer cannot test the wiring itself on a bus it does not drive).
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_CENSUS_LOST_AFTER 3
#define DM_CENSUS_NEW_AFTER 2 /* answers before an address counts (a glitch answers once) */
/* An address that answered fewer times than this and then stops was noise (a master rebooting with
 * its pins changing hands, a half-powered device): forgotten, not reported as lost. The reserved
 * addresses 0x00-0x07 and 0x78-0x7F are never counted. */
#define DM_CENSUS_REAL 4

typedef struct {
    uint8_t seen[16];   /* bit per address: answered at least once */
    uint8_t lost[16];   /* bit per address: answered before, now does not */
    uint8_t misses[128];
    uint8_t hits[128];
} dm_i2ccensus_t;

typedef enum { DM_CENSUS_NONE, DM_CENSUS_NEW, DM_CENSUS_LOST, DM_CENSUS_BACK } dm_census_ev_t;

void dm_i2ccensus_init(dm_i2ccensus_t *c);
/* One sniffed line; returns what changed for its address (*addr set). */
dm_census_ev_t dm_i2ccensus_feed(dm_i2ccensus_t *c, const char *line, uint8_t *addr);
bool dm_i2ccensus_present(const dm_i2ccensus_t *c, uint8_t addr);
bool dm_i2ccensus_lost(const dm_i2ccensus_t *c, uint8_t addr);

#ifdef __cplusplus
}
#endif
