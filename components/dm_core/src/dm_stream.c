#include "dm_stream.h"

#include <string.h>

static void put16(uint8_t *p, uint16_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
}

static void put32(uint8_t *p, uint32_t v)
{
    put16(p, (uint16_t)v);
    put16(p + 2, (uint16_t)(v >> 16));
}

static void put64(uint8_t *p, uint64_t v)
{
    put32(p, (uint32_t)v);
    put32(p + 4, (uint32_t)(v >> 32));
}

static uint16_t get16(const uint8_t *p) { return (uint16_t)(p[0] | p[1] << 8); }
static uint32_t get32(const uint8_t *p) { return get16(p) | (uint32_t)get16(p + 2) << 16; }
static uint64_t get64(const uint8_t *p) { return get32(p) | (uint64_t)get32(p + 4) << 32; }

static void putf(uint8_t *p, float f)
{
    uint32_t v;
    memcpy(&v, &f, sizeof v);
    put32(p, v);
}

static float getf(const uint8_t *p)
{
    uint32_t v = get32(p);
    float f;
    memcpy(&f, &v, sizeof f);
    return f;
}

void dm_stream_begin(dm_stream_packer_t *p, uint8_t session)
{
    memset(p, 0, sizeof *p);
    p->session = session;
}

static void emit(dm_stream_packer_t *p, uint8_t out[DM_STREAM_FRAME_SIZE])
{
    uint8_t *f = p->frame;
    put16(f, DM_STREAM_MAGIC);
    f[2] = DM_STREAM_VERSION;
    f[3] = p->count;
    f[DM_STREAM_SESSION_OFFSET] = p->session;
    f[5] = f[6] = f[7] = 0;
    put32(f + 8, p->seq++);
    /* t0 was stored at bytes 12..19 when the first sample was added */
    size_t used = DM_STREAM_HDR_SIZE + (size_t)p->count * DM_STREAM_SAMPLE_SIZE;
    memset(f + used, 0, DM_STREAM_FRAME_SIZE - used);
    memcpy(out, f, DM_STREAM_FRAME_SIZE);
    p->count = 0;
}

static void append(dm_stream_packer_t *p, const dm_stream_sample_t *s)
{
    uint16_t dt = 0;
    if (p->count == 0) {
        put64(p->frame + 12, s->t_us);
    } else {
        dt = (uint16_t)(s->t_us - p->last_t);
    }
    uint8_t *q = p->frame + DM_STREAM_HDR_SIZE + (size_t)p->count * DM_STREAM_SAMPLE_SIZE;
    put16(q, dt);
    q[2] = s->range;
    q[3] = s->flags;
    putf(q + 4, s->current_A);
    putf(q + 8, s->voltage_V);
    p->count++;
    p->last_t = s->t_us;
}

bool dm_stream_add(dm_stream_packer_t *p, const dm_stream_sample_t *s, uint8_t out[DM_STREAM_FRAME_SIZE])
{
    bool emitted = false;
    if (p->count > 0 && (s->t_us < p->last_t || s->t_us - p->last_t > 0xFFFFu)) {
        emit(p, out);
        emitted = true;
    }
    append(p, s);
    if (!emitted && p->count == DM_STREAM_MAX_SAMPLES) {
        emit(p, out);
        emitted = true;
    }
    /* Overflow emit + full in one call cannot happen: the new frame holds one sample. */
    return emitted;
}

bool dm_stream_flush(dm_stream_packer_t *p, uint8_t out[DM_STREAM_FRAME_SIZE])
{
    if (p->count == 0) {
        return false;
    }
    emit(p, out);
    return true;
}

bool dm_stream_unpack(const uint8_t frame[DM_STREAM_FRAME_SIZE], dm_stream_header_t *h,
                      dm_stream_sample_t samples[DM_STREAM_MAX_SAMPLES])
{
    if (get16(frame) != DM_STREAM_MAGIC || frame[2] != DM_STREAM_VERSION || frame[3] > DM_STREAM_MAX_SAMPLES) {
        return false;
    }
    h->version = frame[2];
    h->count = frame[3];
    h->session = frame[DM_STREAM_SESSION_OFFSET];
    h->seq = get32(frame + 8);
    h->t0_us = get64(frame + 12);
    uint64_t t = h->t0_us;
    for (unsigned i = 0; i < h->count; i++) {
        const uint8_t *q = frame + DM_STREAM_HDR_SIZE + i * DM_STREAM_SAMPLE_SIZE;
        t += get16(q);
        samples[i] = (dm_stream_sample_t){
            .t_us = t, .current_A = getf(q + 4), .voltage_V = getf(q + 8), .range = q[2], .flags = q[3]};
    }
    return true;
}
