#pragma once
#include <stdbool.h>

/* Remote control via USB vendor control requests (dm_remote.h). Call from app_main. */
void remote_init(void);
/* A PC client (dmctl, the Web UI, the TUI) sent a vendor request within the last 3 s. */
bool remote_active(void);
