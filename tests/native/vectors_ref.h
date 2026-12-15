// The C reference runs over the shared protocol vectors (tests/vectors/proto): what the generator
// (gen_vectors.cpp) records as the expected outcome and test_vectors.cpp verifies against the files.
// The Rust crate (dm-proto), tools/dmctl.py and tools/dmdisplay.py must reproduce these outcomes.
//
// The stream decoder here is the reference of the host-side semantics (the firmware only packs):
//   * input is any chunking of the byte stream; frames are 512 B; a header is valid when
//     magic = 0x4D44, version = 1 and count <= 41 (4 bytes decide);
//   * an invalid header at the decoding position starts a resync (`bad` += 1 once per run of
//     rejected positions) that skips one byte at a time until a valid header (a run of invalid bytes
//     is one bad event, however it is chunked); a valid header with fewer than 512 B available waits
//     (`carry`);
//   * a frame of another session than the one begun is `stale` (dropped, nothing else changes);
//   * `lost` += (seq - expected) when seq is ahead of the expected one (32 bit wrapping, as a signed
//     distance); a seq behind (or the first frame) only resets the expectation;
//   * sample time = t0 + the running sum of dt (the first sample has dt = 0).
#pragma once

#include <zlib.h>

#include <algorithm>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <string>
#include <vector>

extern "C" {
#include "dm_display.h"
#include "dm_hash.h"
#include "dm_stream.h"
}

typedef std::vector<uint8_t> Bytes;

static inline std::string hex(const uint8_t *p, size_t n)
{
    static const char *d = "0123456789abcdef";
    std::string s;
    for (size_t i = 0; i < n; i++) {
        s += d[p[i] >> 4];
        s += d[p[i] & 15];
    }
    return s;
}
static inline std::string hex(const Bytes &b) { return hex(b.data(), b.size()); }
static inline std::string sha256hex(const uint8_t *p, size_t n)
{
    uint8_t h[32];
    dm_sha256(p, n, h);
    return hex(h, 32);
}

// ── the sample stream ──

struct StreamStats {
    uint64_t frames = 0, samples = 0, lost = 0, bad = 0, stale = 0, carry = 0;
    std::string samples_sha256;
};

struct StreamRef {
    uint8_t session;
    bool resync = false, have_expect = false;
    uint32_t expect = 0;
    Bytes buf, canon; // canon: t_us u64, range, flags, current f32, voltage f32 (18 B per sample), LE
    StreamStats st;

    explicit StreamRef(uint8_t sess) : session(sess) {}

    void push(const uint8_t *p, size_t n)
    {
        buf.insert(buf.end(), p, p + n);
        size_t pos = 0;
        for (;;) {
            size_t avail = buf.size() - pos;
            if (avail < 4) break;
            const uint8_t *h = &buf[pos];
            bool ok = h[0] == (DM_STREAM_MAGIC & 0xFF) && h[1] == (DM_STREAM_MAGIC >> 8) &&
                      h[2] == DM_STREAM_VERSION && h[3] <= DM_STREAM_MAX_SAMPLES;
            if (!ok) {
                if (!resync) st.bad++;
                resync = true;
                pos++;
                continue;
            }
            if (avail < DM_STREAM_FRAME_SIZE) break;
            resync = false;
            dm_stream_header_t hd;
            dm_stream_sample_t s[DM_STREAM_MAX_SAMPLES];
            if (!dm_stream_unpack(h, &hd, s)) abort();
            pos += DM_STREAM_FRAME_SIZE;
            if (hd.session != session) {
                st.stale++;
                continue;
            }
            if (have_expect) {
                int32_t d = (int32_t)(hd.seq - expect);
                if (d > 0) st.lost += (uint64_t)d;
            }
            expect = hd.seq + 1;
            have_expect = true;
            st.frames++;
            for (unsigned i = 0; i < hd.count; i++) {
                st.samples++;
                for (int b = 0; b < 8; b++) canon.push_back((uint8_t)(s[i].t_us >> (8 * b)));
                canon.push_back(s[i].range);
                canon.push_back(s[i].flags);
                uint32_t bits;
                memcpy(&bits, &s[i].current_A, 4);
                for (int b = 0; b < 4; b++) canon.push_back((uint8_t)(bits >> (8 * b)));
                memcpy(&bits, &s[i].voltage_V, 4);
                for (int b = 0; b < 4; b++) canon.push_back((uint8_t)(bits >> (8 * b)));
            }
        }
        buf.erase(buf.begin(), buf.begin() + (long)pos);
    }

    StreamStats finish()
    {
        st.carry = buf.size();
        st.samples_sha256 = sha256hex(canon.data(), canon.size());
        return st;
    }
};

static inline StreamStats stream_run(const Bytes &data, size_t chunk, uint8_t session)
{
    StreamRef r(session);
    for (size_t i = 0; i < data.size(); i += chunk) r.push(&data[i], std::min(chunk, data.size() - i));
    return r.finish();
}

// ── the display ──

static inline size_t zinflate(const uint8_t *in, size_t n, uint8_t *out, size_t cap)
{
    z_stream z{};
    if (inflateInit2(&z, -15) != Z_OK) return SIZE_MAX;
    z.next_in = const_cast<uint8_t *>(in);
    z.avail_in = (uInt)n;
    z.next_out = out;
    z.avail_out = (uInt)cap;
    int r = inflate(&z, Z_FINISH);
    size_t got = cap - z.avail_out;
    inflateEnd(&z);
    return r == Z_STREAM_END ? got : SIZE_MAX;
}

static inline Bytes zdeflate(const Bytes &in)
{
    z_stream z{};
    if (deflateInit2(&z, 9, Z_DEFLATED, -15, 8, Z_DEFAULT_STRATEGY) != Z_OK) abort();
    Bytes out(deflateBound(&z, (uLong)in.size()) + 16);
    z.next_in = const_cast<uint8_t *>(in.data());
    z.avail_in = (uInt)in.size();
    z.next_out = out.data();
    z.avail_out = (uInt)out.size();
    if (deflate(&z, Z_FINISH) != Z_STREAM_END) abort();
    out.resize(out.size() - z.avail_out);
    deflateEnd(&z);
    return out;
}

struct Junk {
    std::string hex;
    bool binary;
};
struct FrameOut {
    unsigned counter;
    std::string indices_sha256, rgb565_sha256;
};
struct DisplayStats {
    uint64_t packets = 0, rx_errors = 0;
    std::vector<Junk> junk;
    std::vector<FrameOut> frames;
    unsigned w = 0, h = 0, aspect_w = 0, aspect_h = 0;
    uint64_t screen_frames = 0, lost = 0, bad = 0;
};

static const size_t DISPLAY_CAP = size_t{640} * 480;

struct DisplayRef {
    std::unique_ptr<dm_disp_rx_t> rx{new dm_disp_rx_t};
    Bytes build = Bytes(DISPLAY_CAP), shown = Bytes(DISPLAY_CAP);
    dm_disp_screen_t sc;
    DisplayStats st;

    DisplayRef()
    {
        dm_disp_rx_init(rx.get());
        dm_disp_screen_init(&sc, build.data(), shown.data(), DISPLAY_CAP);
        sc.inflate = zinflate;
    }

    void push(const uint8_t *p, size_t n)
    {
        for (size_t i = 0; i < n; i++) {
            dm_disp_rx_event_t e = dm_disp_rx_byte(rx.get(), p[i]);
            if (e == DM_DISP_RX_PACKET) {
                st.packets++;
                if (dm_disp_screen_apply(&sc, rx->type, rx->payload, rx->payload_len, true)) {
                    size_t px = (size_t)sc.w * sc.h;
                    std::vector<uint16_t> rgb(px);
                    dm_disp_scale565(&sc, rgb.data(), sc.w, sc.w, sc.h);
                    Bytes le;
                    for (uint16_t v : rgb) {
                        le.push_back((uint8_t)v);
                        le.push_back((uint8_t)(v >> 8));
                    }
                    st.frames.push_back({(unsigned)sc.last_frame, sha256hex(sc.shown, px), sha256hex(le.data(), le.size())});
                }
            } else if (e == DM_DISP_RX_JUNK) {
                st.junk.push_back({hex(rx->payload, rx->payload_len), rx->binary});
            }
        }
    }

    DisplayStats finish()
    {
        st.rx_errors = rx->errors;
        st.w = sc.w;
        st.h = sc.h;
        st.aspect_w = sc.aspect_w;
        st.aspect_h = sc.aspect_h;
        st.screen_frames = sc.frames;
        st.lost = sc.lost;
        st.bad = sc.bad;
        return st;
    }
};

static inline DisplayStats display_run(const Bytes &data, size_t chunk)
{
    DisplayRef r;
    for (size_t i = 0; i < data.size(); i += chunk) r.push(&data[i], std::min(chunk, data.size() - i));
    return r.finish();
}
