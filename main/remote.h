#pragma once
#include <stdbool.h>
#include <stdint.h>

#include "dm_client.h"

/* Remote control via USB vendor control requests (dm_remote.h). Call from app_main. */
void remote_init(void);
/* The activities (bits 1 << dm_pcact_kind_t, dm_pcbar.h) of the PC's vendor requests in the last 3 s. */
uint32_t remote_activities(void);
/* The client whose hello (DM_REQ_CLIENT) is fresh, DM_CLIENT_NONE without one. */
dm_client_kind_t remote_client(void);
