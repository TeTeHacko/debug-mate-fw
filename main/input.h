#pragma once
#include "dm_ui.h"
#include "freertos/FreeRTOS.h"
#include "freertos/queue.h"

/* Starts the input task (PCNT encoder + BOOT button); dm_ev_t events go into the returned queue. */
QueueHandle_t input_start(void);
