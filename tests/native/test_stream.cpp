// Host tests: sample stream framing.
#include <cstdint>
#include <cstring>
#include <vector>

#include "check.h"
#include "dm_stream.h"

static dm_stream_sample_t sample(uint64_t t, float i, float v = 3.3f, uint8_t range = 1, uint8_t flags = 0)
{
    return dm_stream_sample_t{t, i, v, range, flags};
}

// Feed samples, collect all emitted frames (decoded), then flush.
static std::vector<std::vector<dm_stream_sample_t>> run(const std::vector<dm_stream_sample_t> &in,
                                                        std::vector<dm_stream_header_t> *hdrs, bool flush = true)
{
    dm_stream_packer_t p;
    dm_stream_begin(&p, 7);
    std::vector<std::vector<dm_stream_sample_t>> frames;
    uint8_t out[DM_STREAM_FRAME_SIZE];
    auto take = [&]() {
        dm_stream_header_t h;
        dm_stream_sample_t s[DM_STREAM_MAX_SAMPLES];
        bool ok = dm_stream_unpack(out, &h, s);
        CHECK(ok, "unpack");
        hdrs->push_back(h);
        frames.emplace_back(s, s + h.count);
    };
    for (const auto &s : in) {
        if (dm_stream_add(&p, &s, out)) take();
    }
    if (flush && dm_stream_flush(&p, out)) take();
    return frames;
}

static void test_layout()
{
    CHECK(DM_STREAM_MAX_SAMPLES == 41, "41 samples per frame");
    CHECK(DM_STREAM_HDR_SIZE + DM_STREAM_MAX_SAMPLES * DM_STREAM_SAMPLE_SIZE == DM_STREAM_FRAME_SIZE, "exact fit");

    dm_stream_packer_t p;
    dm_stream_begin(&p, 3);
    uint8_t out[DM_STREAM_FRAME_SIZE];
    auto s = sample(0x0102030405060708ull, 1.5f, 5.0f, 2, DM_STREAM_F_VBUS);
    CHECK(!dm_stream_add(&p, &s, out), "single sample pending");
    CHECK(dm_stream_flush(&p, out), "flush");
    const uint8_t hdr[20] = {0x44, 0x4D, 1, 1, 3, 0, 0, 0, 0, 0, 0, 0, 8, 7, 6, 5, 4, 3, 2, 1};
    CHECK(memcmp(out, hdr, sizeof hdr) == 0, "header bytes (struct <HBBBxxxIQ)");
    CHECK(out[20] == 0 && out[21] == 0 && out[22] == 2 && out[23] == DM_STREAM_F_VBUS, "sample dt/range/flags");
    float f;
    memcpy(&f, out + 24, 4);
    CHECK(f == 1.5f, "current LE f32");
    memcpy(&f, out + 28, 4);
    CHECK(f == 5.0f, "voltage LE f32");
    bool zero = true;
    for (int i = 32; i < DM_STREAM_FRAME_SIZE; i++) zero = zero && out[i] == 0;
    CHECK(zero, "padding zeroed");
    CHECK(!dm_stream_flush(&p, out), "nothing pending after flush");
}

static void test_roundtrip_and_seq()
{
    // 1000 samples at 5 kS/s (200 µs, with jitter) → 24 full frames + 16 in the flush.
    std::vector<dm_stream_sample_t> in;
    uint64_t t = 123456789;
    for (int k = 0; k < 1000; k++) {
        t += 190 + (uint64_t)(k * 7 % 23);
        in.push_back(sample(t, (float)k * 1e-6f, 3.3f + (float)k * 1e-4f, (uint8_t)(k % 3), (uint8_t)(k % 4)));
    }
    std::vector<dm_stream_header_t> h;
    auto frames = run(in, &h);
    CHECK(frames.size() == 25, "frames %zu", frames.size());
    size_t idx = 0;
    bool same = true;
    for (size_t fi = 0; fi < frames.size(); fi++) {
        CHECK(h[fi].seq == fi, "seq %u at %zu", (unsigned)h[fi].seq, fi);
        CHECK(h[fi].session == 7, "session");
        CHECK(h[fi].count == (fi < 24 ? 41 : 1000 - 24 * 41), "count %u", (unsigned)h[fi].count);
        for (const auto &s : frames[fi]) {
            const auto &e = in[idx++];
            same = same && s.t_us == e.t_us && s.current_A == e.current_A && s.voltage_V == e.voltage_V &&
                   s.range == e.range && s.flags == e.flags;
        }
    }
    CHECK(idx == in.size() && same, "all samples identical after roundtrip (%zu)", idx);
}

static void test_dt_overflow_splits()
{
    // A 70 ms hole (I²C re-init) does not fit u16 dt → new frame with its own t0.
    std::vector<dm_stream_sample_t> in = {sample(1000, 1), sample(1200, 2), sample(1200 + 70000, 3),
                                          sample(1200 + 70000 + 65535, 4), sample(1200 + 70000 + 65535 + 65536, 5)};
    std::vector<dm_stream_header_t> h;
    auto frames = run(in, &h);
    CHECK(frames.size() == 3, "frames %zu", frames.size());
    CHECK(frames[0].size() == 2 && frames[1].size() == 2 && frames[2].size() == 1, "split 2/2/1");
    CHECK(h[1].t0_us == 71200 && frames[1][1].t_us == 71200 + 65535, "65535 µs still fits");
    CHECK(frames[2][0].t_us == 1200 + 70000 + 65535 + 65536, "t0 of third frame");
    // Time going backwards (should not happen) must not produce a bogus huge dt either.
    std::vector<dm_stream_sample_t> back = {sample(5000, 1), sample(4000, 2)};
    std::vector<dm_stream_header_t> h2;
    auto f2 = run(back, &h2);
    CHECK(f2.size() == 2 && f2[1][0].t_us == 4000, "backwards time splits");
}

static void test_session_restart_and_bad_frames()
{
    dm_stream_packer_t p;
    dm_stream_begin(&p, 1);
    uint8_t out[DM_STREAM_FRAME_SIZE];
    for (int k = 0; k < 41 * 3; k++) {
        auto s = sample(100 + 200 * (uint64_t)k, 0);
        dm_stream_add(&p, &s, out);
    }
    CHECK(p.seq == 3, "3 frames");
    dm_stream_begin(&p, 2);
    auto s = sample(1, 0);
    dm_stream_add(&p, &s, out);
    dm_stream_flush(&p, out);
    dm_stream_header_t h;
    dm_stream_sample_t ss[DM_STREAM_MAX_SAMPLES];
    CHECK(dm_stream_unpack(out, &h, ss) && h.seq == 0 && h.session == 2, "new session restarts seq");

    out[0] ^= 1;
    CHECK(!dm_stream_unpack(out, &h, ss), "bad magic rejected");
    out[0] ^= 1;
    out[3] = 42;
    CHECK(!dm_stream_unpack(out, &h, ss), "count > 41 rejected");
}

int main()
{
    test_layout();
    test_roundtrip_and_seq();
    test_dt_overflow_splits();
    test_session_restart_and_bad_frames();
    return check_summary();
}
