/*
 * dm_stream — framing of the raw sample stream sent to the PC over the second vendor bulk
 * IN endpoint. Every frame is exactly DM_STREAM_FRAME_SIZE bytes, so the host can read
 * any multiple of it and never resynchronize. Little endian:
 *
 *   header (20 B, "<HBBBxxxIQ"):
 *     u16 magic 0x4D44 ("DM"), u8 version, u8 count (samples in this frame),
 *     u8 session (changes each time streaming is enabled), 3 B reserved,
 *     u32 seq (frame number within the session, from 0; a gap = frames lost on the device),
 *     u64 t0_us (device time of the first sample, esp_timer µs since boot)
 *   count × sample (12 B, "<HBBff"):
 *     u16 dt_us (from the previous sample; 0 for the first), u8 range (dm_range_t),
 *     u8 flags (DM_STREAM_F_*), f32 current_A, f32 voltage_V
 *   zero padding up to DM_STREAM_FRAME_SIZE.
 *
 * A sample more than 65535 µs after the previous one (I²C trouble) starts a new frame.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_STREAM_MAGIC 0x4D44u
#define DM_STREAM_VERSION 1
#define DM_STREAM_FRAME_SIZE 512
#define DM_STREAM_HDR_SIZE 20
#define DM_STREAM_SESSION_OFFSET 4
#define DM_STREAM_SAMPLE_SIZE 12
#define DM_STREAM_MAX_SAMPLES ((DM_STREAM_FRAME_SIZE - DM_STREAM_HDR_SIZE) / DM_STREAM_SAMPLE_SIZE) /* 41 */

enum {
    DM_STREAM_F_BLANKED = 1u << 0, /* current replaced after a range switch */
    DM_STREAM_F_VBUS = 1u << 1,    /* voltage was measured with this sample (otherwise held) */
};

typedef struct {
    uint64_t t_us;
    float current_A, voltage_V;
    uint8_t range, flags;
} dm_stream_sample_t;

typedef struct {
    uint8_t frame[DM_STREAM_FRAME_SIZE];
    uint8_t count, session;
    uint32_t seq;
    uint64_t last_t;
} dm_stream_packer_t;

/* Start a new session: seq from 0, nothing pending. */
void dm_stream_begin(dm_stream_packer_t *p, uint8_t session);

/* Add one sample. Returns true when a finished frame was copied to out (at most one per call):
 * either the frame just became full, or this sample could not join the pending frame (dt overflow)
 * and the pending frame was emitted while this sample starts the next one. */
bool dm_stream_add(dm_stream_packer_t *p, const dm_stream_sample_t *s, uint8_t out[DM_STREAM_FRAME_SIZE]);

/* Emit the pending (partial) frame, if any. */
bool dm_stream_flush(dm_stream_packer_t *p, uint8_t out[DM_STREAM_FRAME_SIZE]);

typedef struct {
    uint8_t version, count, session;
    uint32_t seq;
    uint64_t t0_us;
} dm_stream_header_t;

/* Parse a frame (reference decoder for tests; tools/dmctl.py stream does the same). Absolute sample times
 * are reconstructed from t0 and dt. Returns false on a bad magic/version/count. */
bool dm_stream_unpack(const uint8_t frame[DM_STREAM_FRAME_SIZE], dm_stream_header_t *h,
                      dm_stream_sample_t samples[DM_STREAM_MAX_SAMPLES]);

#ifdef __cplusplus
}
#endif
