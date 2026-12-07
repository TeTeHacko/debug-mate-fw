#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "dm_stream.h"

/* Raw sample stream to the PC over the second vendor bulk IN endpoint (frames: dm_stream.h). */
void stream_start(void);

/* Remote control (TinyUSB task): enabling starts a new session; returns its id. */
uint8_t stream_enable(bool on);
bool stream_enabled(void);
uint8_t stream_session(void);

/* Sampler task: hand over a finished frame (non-blocking; counted as dropped when the queue is full). */
void stream_submit(const uint8_t frame[DM_STREAM_FRAME_SIZE]);

/* Vendor IN transfer on the stream interface finished (TinyUSB task). */
void stream_tx_done(void);

void stream_counters(uint32_t *frames, uint32_t *dropped);
