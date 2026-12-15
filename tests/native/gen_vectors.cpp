// Generator of the shared protocol test vectors (tests/vectors/proto): the C side is the reference.
//
//   make -C tests/native vectors      # rewrites ../vectors/proto (then commit the result)
//
// Inputs are built with the real packers (dm_stream, dm_remote, dm_display) and deliberately damaged;
// the expected outcome of each case comes from the C reference runs (vectors_ref.h) and is checked
// against what the case was constructed to show, so a generator bug cannot slip a wrong expectation
// into the files. test_vectors.cpp verifies the committed files; the Rust crate dm-proto and the
// Python tools read the same files.
#include <sys/stat.h>

#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

#include "vectors_ref.h"

extern "C" {
#include "dm_leds.h"
#include "dm_remote.h"
}

static std::string g_dir;
static FILE *g_json;

static void fail(const char *what, const std::string &name)
{
    fprintf(stderr, "gen_vectors: %s (%s)\n", what, name.c_str());
    exit(1);
}

static void write_file(const std::string &name, const Bytes &b)
{
    FILE *f = fopen((g_dir + "/" + name).c_str(), "wb");
    if (!f) fail("cannot write", name);
    if (!b.empty() && fwrite(b.data(), 1, b.size(), f) != b.size()) fail("short write", name);
    fclose(f);
}

static void put(Bytes &to, const Bytes &b) { to.insert(to.end(), b.begin(), b.end()); }
static void put(Bytes &to, const uint8_t *p, size_t n) { to.insert(to.end(), p, p + n); }
static void put(Bytes &to, const char *s) { put(to, (const uint8_t *)s, strlen(s)); }

// ── stream ──

// Frames of one session: `full` full frames (41 samples) plus, when extra > 0, a last partial one
// holding `extra` samples. Sample k is a function of k only, so cases stay comparable.
static std::vector<Bytes> frames(uint8_t session, uint32_t seq0, unsigned full, unsigned extra, unsigned k0 = 0)
{
    dm_stream_packer_t p;
    dm_stream_begin(&p, session);
    p.seq = seq0;
    std::vector<Bytes> out;
    uint8_t buf[DM_STREAM_FRAME_SIZE];
    unsigned n = full * DM_STREAM_MAX_SAMPLES + extra;
    for (unsigned i = 0; i < n; i++) {
        unsigned k = k0 + i;
        dm_stream_sample_t s;
        s.t_us = 1000000ull + (uint64_t)k * 200 + (uint64_t)(k * 7 % 23);
        s.current_A = (float)(k % 97 + 1) * 1.25e-5f * (float)(1 + k % 5);
        s.voltage_V = 3.3f + (float)(k % 11) * 0.01f;
        s.range = (uint8_t)(k % 3);
        s.flags = (uint8_t)(k % 4);
        if (dm_stream_add(&p, &s, buf)) out.emplace_back(buf, buf + sizeof buf);
    }
    if (dm_stream_flush(&p, buf)) out.emplace_back(buf, buf + sizeof buf);
    return out;
}

struct StreamCase {
    std::string name, note;
    uint8_t session;
    size_t chunk;
    Bytes data;
    StreamStats want; // what the case was built to show (samples_sha256 is not part of it)
};

static Bytes join(const std::vector<Bytes> &fs, std::initializer_list<size_t> pick)
{
    Bytes b;
    for (size_t i : pick) put(b, fs[i]);
    return b;
}

static std::vector<StreamCase> stream_cases()
{
    std::vector<StreamCase> c;
    auto st = [](uint64_t frames, uint64_t samples, uint64_t lost, uint64_t bad, uint64_t stale, uint64_t carry) {
        StreamStats s;
        s.frames = frames, s.samples = samples, s.lost = lost, s.bad = bad, s.stale = stale, s.carry = carry;
        return s;
    };
    const uint64_t S = DM_STREAM_MAX_SAMPLES;

    auto ok = frames(7, 0, 4, 17);
    Bytes okb = join(ok, {0, 1, 2, 3, 4});
    c.push_back({"ok", "4 full frames and a partial one, read in 2048 B transfers", 7, 2048, okb, st(5, 4 * S + 17, 0, 0, 0, 0)});

    auto g = frames(7, 0, 6, 0);
    c.push_back({"gap", "frames 2 and 3 never arrived (a device queue overflow)", 7, 1536, join(g, {0, 1, 4, 5}), st(4, 4 * S, 2, 0, 0, 0)});

    auto old = frames(6, 40, 2, 0);
    auto cur = frames(7, 0, 3, 0, 100);
    Bytes sb = join(old, {0, 1});
    put(sb, join(cur, {0, 1, 2}));
    c.push_back({"stale_session", "two frames left over from the previous session, then the new one", 7, 2048, sb, st(3, 3 * S, 0, 0, 2, 0)});

    auto m = frames(7, 0, 5, 0);
    Bytes mb = join(m, {0, 1, 2, 3, 4});
    mb[size_t{2} * DM_STREAM_FRAME_SIZE] ^= 0xFF; // magic of frame 2
    c.push_back({"bad_magic", "frame 2 has a broken magic: the decoder resyncs on frame 3", 7, 2048, mb, st(4, 4 * S, 1, 1, 0, 0)});

    Bytes cb = join(m, {0, 1, 2, 3, 4});
    cb[1 * DM_STREAM_FRAME_SIZE + 3] = 200; // count > 41
    c.push_back({"bad_count", "frame 1 claims 200 samples", 7, 2048, cb, st(4, 4 * S, 1, 1, 0, 0)});

    Bytes pb(100, 0xA5);
    put(pb, join(frames(7, 0, 3, 0), {0, 1, 2}));
    c.push_back({"garbage_prefix", "100 bytes of junk before the first frame", 7, 2048, pb, st(3, 3 * S, 0, 1, 0, 0)});

    auto two = frames(7, 0, 4, 0);
    Bytes tw = two[0];
    put(tw, Bytes(50, 0x5A));
    put(tw, two[1]);
    Bytes damaged = two[2];
    damaged[1] ^= 0xFF;
    put(tw, damaged);
    put(tw, two[3]);
    c.push_back({"two_bad_runs", "junk between frames, then a frame with a broken magic: two separate resyncs", 7, 2048, tw, st(3, 3 * S, 1, 2, 0, 0)});

    auto t = frames(7, 0, 4, 0);
    Bytes tb = join(t, {0, 1, 2});
    tb.insert(tb.end(), t[3].begin(), t[3].begin() + 300);
    c.push_back({"truncated", "the last frame is cut at 300 B (waits in the carry)", 7, 1000, tb, st(3, 3 * S, 0, 0, 0, 300)});

    auto sbk = frames(7, 0, 3, 0);
    Bytes bb = join(sbk, {0, 1, 2});
    put(bb, join(sbk, {1, 2}));
    c.push_back({"seq_backwards", "seq goes back inside the session: nothing is counted lost", 7, 2048, bb, st(5, 5 * S, 0, 0, 0, 0)});

    auto w = frames(7, 0xFFFFFFFEu, 4, 0);
    c.push_back({"seq_wrap", "seq wraps 0xFFFFFFFF -> 0 without a loss", 7, 2048, join(w, {0, 1, 2, 3}), st(4, 4 * S, 0, 0, 0, 0)});
    return c;
}

// ── status ──

static uint32_t fbits(float f)
{
    uint32_t v;
    memcpy(&v, &f, 4);
    return v;
}

// ── display ──

static Bytes pkt(uint8_t type, const Bytes &head, const Bytes &data)
{
    uint8_t out[DM_DISP_WIRE_MAX(DM_DISP_MAX_PACKET)];
    size_t n = dm_disp_packet(type, head.data(), head.size(), data.data(), data.size(), out, sizeof out);
    if (!n) fail("packet does not fit", "display");
    return Bytes(out, out + n);
}
static Bytes hello(unsigned w, unsigned h, unsigned aw, unsigned ah, uint8_t fmt = 0)
{
    return pkt(DM_DISP_HELLO, {(uint8_t)w, (uint8_t)(w >> 8), (uint8_t)h, (uint8_t)(h >> 8), fmt, (uint8_t)aw, (uint8_t)ah}, {});
}
static Bytes palette(unsigned first, unsigned n, unsigned phase)
{
    Bytes rgb;
    for (unsigned i = 0; i < n; i++) {
        unsigned v = first + i;
        rgb.push_back((uint8_t)v);
        rgb.push_back((uint8_t)(255 - v));
        rgb.push_back((uint8_t)((v * 7 + phase) & 255));
    }
    return pkt(DM_DISP_PALETTE, {(uint8_t)first}, rgb);
}
static Bytes pixels(uint32_t off, uint8_t enc, const Bytes &data)
{
    return pkt(DM_DISP_PIXELS, {(uint8_t)off, (uint8_t)(off >> 8), (uint8_t)(off >> 16), (uint8_t)(off >> 24), enc}, data);
}
static Bytes frame_pkt(unsigned n) { return pkt(DM_DISP_FRAME, {(uint8_t)n, (uint8_t)(n >> 8)}, {}); }
static Bytes image(unsigned w, unsigned h, unsigned no)
{
    Bytes b(static_cast<size_t>(w) * h);
    for (unsigned y = 0; y < h; y++)
        for (unsigned x = 0; x < w; x++) b[static_cast<size_t>(y) * w + x] = (uint8_t)(x * 3 + y * 5 + no * 17);
    return b;
}
static Bytes slice(const Bytes &b, size_t from, size_t n) { return Bytes(b.begin() + (long)from, b.begin() + (long)(from + n)); }
// a whole image in `parts` raw PIXELS packets
static Bytes paint_raw(const Bytes &img, unsigned parts)
{
    Bytes out;
    size_t step = img.size() / parts;
    for (unsigned i = 0; i < parts; i++) put(out, pixels((uint32_t)(i * step), DM_DISP_ENC_RAW, slice(img, i * step, step)));
    return out;
}

struct DisplayCase {
    std::string name, note;
    size_t chunk;
    Bytes data;
    unsigned want_frames, want_packets, want_errors, want_bad, want_lost, want_junk;
};

static std::vector<DisplayCase> display_cases()
{
    std::vector<DisplayCase> c;
    {
        Bytes d;
        put(d, hello(64, 48, 4, 3));
        put(d, palette(0, 256, 0));
        put(d, paint_raw(image(64, 48, 0), 4));
        put(d, frame_pkt(0));
        put(d, paint_raw(image(64, 48, 1), 4));
        put(d, frame_pkt(1));
        c.push_back({"raw", "64x48 4:3, a full palette, two frames in raw PIXELS packets", 4096, d, 2, 1 + 1 + 4 + 1 + 4 + 1, 0, 0, 0, 0});
    }
    {
        Bytes d;
        put(d, hello(32, 24, 0, 0));
        put(d, palette(16, 32, 3));
        Bytes i0 = image(32, 24, 0), i1 = image(32, 24, 5);
        put(d, pixels(0, DM_DISP_ENC_DEFLATE, zdeflate(i0)));
        put(d, frame_pkt(0));
        put(d, pixels(0, DM_DISP_ENC_DEFLATE, zdeflate(slice(i1, 0, 384))));
        put(d, pixels(384, DM_DISP_ENC_DEFLATE, zdeflate(slice(i1, 384, 384))));
        put(d, frame_pkt(1));
        c.push_back({"deflate", "32x24, a partial palette, DEFLATE pixels (a whole frame, then two halves)", 64, d, 2, 1 + 1 + 1 + 1 + 2 + 1, 0, 0, 0, 0});
    }
    {
        Bytes d;
        put(d, hello(16, 12, 0, 0));
        for (unsigned n : {0u, 1u, 5u}) {
            put(d, paint_raw(image(16, 12, n), 1));
            put(d, frame_pkt(n));
        }
        c.push_back({"frame_gap", "the frame counter jumps 1 -> 5: three frames lost", 4096, d, 3, 1 + 6, 0, 0, 3, 0});
    }
    {
        Bytes d;
        put(d, hello(16, 12, 0, 0));
        for (unsigned n : {65534u, 65535u, 0u, 1u}) {
            put(d, paint_raw(image(16, 12, n), 1));
            put(d, frame_pkt(n));
        }
        c.push_back({"frame_wrap", "the frame counter wraps 65535 -> 0 without a loss", 4096, d, 4, 1 + 8, 0, 0, 0, 0});
    }
    {
        Bytes d;
        put(d, "boot: hello\r\n");
        put(d, hello(16, 12, 0, 0));
        put(d, "I (12) doom: start\r\n");
        put(d, paint_raw(image(16, 12, 0), 1));
        put(d, frame_pkt(0));
        put(d, "I (40) doom: level 1\r\n");
        put(d, paint_raw(image(16, 12, 1), 1));
        put(d, frame_pkt(1));
        c.push_back({"text_between", "log lines between the packets, read in 5 B pieces", 5, d, 2, 5, 0, 0, 0, 3});
    }
    {
        Bytes d;
        put(d, hello(16, 12, 0, 0));
        put(d, paint_raw(image(16, 12, 0), 1));
        put(d, frame_pkt(0));
        Bytes flip = pixels(0, DM_DISP_ENC_RAW, image(16, 12, 9));
        flip[flip.size() / 2] ^= 0x5A; // a line error: the CRC fails
        put(d, flip);
        Bytes cut = pixels(0, DM_DISP_ENC_RAW, image(16, 12, 9));
        cut.resize(40); // the wire loses the rest: the next packet's delimiter ends the run
        put(d, cut);
        put(d, frame_pkt(1)); // shows the unchanged previous image
        c.push_back({"damaged", "a flipped byte (CRC) and a cut packet: both counted, the stream recovers", 4096, d, 2, 1 + 1 + 1 + 1, 2, 0, 0, 2});
    }
    {
        Bytes d;
        put(d, hello(16, 12, 0, 0));
        put(d, pixels(0xFFFF, DM_DISP_ENC_RAW, Bytes(4, 1)));                              // offset past the frame: bad
        put(d, pixels(190, DM_DISP_ENC_RAW, Bytes(8, 1)));                                 // runs past the end: bad
        put(d, pixels(0, 2, Bytes(4, 1)));                                                 // unknown encoding: bad
        put(d, pixels(0, DM_DISP_ENC_DEFLATE, Bytes{0x07}));                               // invalid DEFLATE block: bad
        put(d, pkt(DM_DISP_PALETTE, {0}, Bytes{1, 2}));                                    // not a multiple of 3: bad
        put(d, hello(16, 12, 0, 0, 1));                                                    // a format other than indexed: bad
        put(d, pkt(0x7F, {}, Bytes{1, 2, 3}));                                             // a newer sender's packet: ignored
        put(d, paint_raw(image(16, 12, 4), 1));
        put(d, frame_pkt(7));
        c.push_back({"bad_packets", "packets that do not fit the mode are counted bad, an unknown type is ignored", 4096, d, 1, 1 + 8 + 1, 0, 6, 0, 0});
    }
    return c;
}

// ── manifest ──

static void emit_stream(const std::vector<StreamCase> &cs)
{
    fprintf(g_json, " \"stream\": {\n  \"frame_size\": %d, \"max_samples\": %d,\n  \"cases\": [\n", DM_STREAM_FRAME_SIZE, DM_STREAM_MAX_SAMPLES);
    for (size_t i = 0; i < cs.size(); i++) {
        const StreamCase &s = cs[i];
        StreamStats r = stream_run(s.data, s.chunk, s.session);
        if (r.frames != s.want.frames || r.samples != s.want.samples || r.lost != s.want.lost || r.bad != s.want.bad ||
            r.stale != s.want.stale || r.carry != s.want.carry)
            fail("the reference decoder disagrees with what the case was built to show", s.name);
        for (size_t chunk : {(size_t)1, (size_t)7, (size_t)511, (size_t)512, (size_t)513, s.data.size() + 1}) {
            StreamStats q = stream_run(s.data, chunk, s.session);
            if (q.frames != r.frames || q.lost != r.lost || q.bad != r.bad || q.stale != r.stale || q.carry != r.carry ||
                q.samples_sha256 != r.samples_sha256)
                fail("the outcome depends on the chunking", s.name);
        }
        write_file("stream_" + s.name + ".bin", s.data);
        fprintf(g_json,
                "   {\"name\": \"%s\", \"note\": \"%s\", \"file\": \"stream_%s.bin\", \"session\": %u, \"chunk\": %zu,\n"
                "    \"expect\": {\"frames\": %llu, \"samples\": %llu, \"lost\": %llu, \"bad\": %llu, \"stale\": %llu, \"carry\": %llu,\n"
                "     \"samples_sha256\": \"%s\"}}%s\n",
                s.name.c_str(), s.note.c_str(), s.name.c_str(), s.session, s.chunk, (unsigned long long)r.frames,
                (unsigned long long)r.samples, (unsigned long long)r.lost, (unsigned long long)r.bad,
                (unsigned long long)r.stale, (unsigned long long)r.carry, r.samples_sha256.c_str(), i + 1 < cs.size() ? "," : "");
    }
    fprintf(g_json, "  ]\n },\n");
}

struct StatusCase {
    std::string name;
    Bytes data;
    bool ok;
    const char *err;
    dm_status_t s;
};

static void emit_status()
{
    std::vector<StatusCase> cs;
    dm_status_t a = {};
    a.target = 1, a.range = 2, a.flags = DM_STATUS_FLAG_INA_OK | DM_STATUS_FLAG_USB_OPEN | DM_STATUS_FLAG_CALIB_OK;
    a.baud = 921600, a.voltage_V = 5.0f, a.current_A = 0.00742f, a.power_W = 0.0371f, a.charge_Ah = 1e-6f, a.energy_Wh = 5e-6f;
    a.elapsed_s = 3600, a.uart_rx = 123456, a.uart_tx = 42, a.uptime_ms = 0xDEADBEEF, a.backlight = 65;
    dm_status_t z = {};
    dm_status_t x = {};
    x.target = 0, x.range = 3, x.flags = 0xFF, x.baud = 5000000, x.voltage_V = -0.5f, x.current_A = -1.5e-7f, x.power_W = 1e30f,
    x.charge_Ah = -2.5f, x.energy_Wh = 3.4e38f, x.elapsed_s = 0xFFFFFFFFu, x.uart_rx = 0xFFFFFFFFu, x.uart_tx = 1, x.uptime_ms = 1, x.backlight = 255;
    dm_status_t lb = a;
    lb.flags |= DM_STATUS_FLAG_LOOPBACK_KNOWN | DM_STATUS_FLAG_LOOPBACK;
    for (auto &p : {std::make_pair("typical", a), std::make_pair("zero", z), std::make_pair("extremes", x),
                    std::make_pair("loopback", lb)}) {
        Bytes b(DM_STATUS_SIZE);
        dm_status_pack(&p.second, b.data());
        cs.push_back({p.first, b, true, "", p.second});
    }
    Bytes good = cs[0].data;
    Bytes v2 = good;
    v2[0] = 2;
    cs.push_back({"version2", v2, false, "version", {}});
    // Firmware before the backlight byte answers with 44 B: it reads as backlight 0.
    dm_status_t o = a;
    o.backlight = 0;
    cs.push_back({"old44", Bytes(good.begin(), good.end() - 1), true, "", o});
    cs.push_back({"short", Bytes(good.begin(), good.end() - 2), false, "length", {}});
    cs.push_back({"empty", Bytes(), false, "length", {}});

    fprintf(g_json, " \"status\": {\n  \"size\": %d,\n  \"size_v0\": %d,\n  \"cases\": [\n", DM_STATUS_SIZE, DM_STATUS_SIZE_V0);
    for (size_t i = 0; i < cs.size(); i++) {
        const StatusCase &c = cs[i];
        write_file("status_" + c.name + ".bin", c.data);
        fprintf(g_json, "   {\"name\": \"%s\", \"file\": \"status_%s.bin\", \"expect\": ", c.name.c_str(), c.name.c_str());
        if (c.ok) {
            const dm_status_t &s = c.s;
            fprintf(g_json,
                    "{\"ok\": true, \"version\": %d, \"target\": %u, \"range\": %u, \"flags\": %u, \"baud\": %u,\n"
                    "     \"voltage_bits\": %u, \"current_bits\": %u, \"power_bits\": %u, \"charge_bits\": %u, \"energy_bits\": %u,\n"
                    "     \"elapsed_s\": %u, \"uart_rx\": %u, \"uart_tx\": %u, \"uptime_ms\": %u, \"backlight\": %u, "
                    "\"loopback\": %s}}",
                    DM_REMOTE_VERSION, s.target, s.range, s.flags, s.baud, fbits(s.voltage_V), fbits(s.current_A),
                    fbits(s.power_W), fbits(s.charge_Ah), fbits(s.energy_Wh), s.elapsed_s, s.uart_rx, s.uart_tx, s.uptime_ms, s.backlight,
                    (s.flags & DM_STATUS_FLAG_LOOPBACK_KNOWN) ? ((s.flags & DM_STATUS_FLAG_LOOPBACK) ? "true" : "false") : "null");
        } else {
            fprintf(g_json, "{\"ok\": false, \"err\": \"%s\"}}", c.err);
        }
        fprintf(g_json, "%s\n", i + 1 < cs.size() ? "," : "");
    }
    fprintf(g_json, "  ],\n  \"sampler_size\": %d,\n  \"sampler\": [\n", DM_SAMPLER_STATUS_SIZE);
    // Older firmware answers with fewer fields (28 B, 36 B): what a reply does not carry reads as 0.
    dm_sampler_status_t t = {5000, 4998, 3, 7, 14, 0.0071f, 0.052f, 123456, 9, 321, 654321};
    dm_sampler_status_t m = {0xFFFFFFFFu, 0, 0xFFFFFFFFu, 1, 0, -1.0f, 1e20f, 0xFFFFFFFFu, 0xFFFFFFFFu, 0xFFFFFFFFu, 0xFFFFFFFFu};
    dm_sampler_status_t zs = {};
    dm_sampler_status_t t36 = t, t28 = t;
    t36.lcd_flushes = t36.lcd_pixels = 0;
    t28.lcd_flushes = t28.lcd_pixels = t28.stream_frames = t28.stream_dropped = 0;
    struct SC {
        const char *name;
        dm_sampler_status_t s;
        size_t len;
    };
    for (const SC &p : {SC{"typical", t, 44}, SC{"extremes", m, 44}, SC{"zero", zs, 44}, SC{"old36", t36, 36}, SC{"old28", t28, 28}}) {
        Bytes b(DM_SAMPLER_STATUS_SIZE);
        dm_sampler_status_pack(&p.s, b.data());
        b.resize(p.len);
        write_file(std::string("sampler_") + p.name + ".bin", b);
        const dm_sampler_status_t &s = p.s;
        fprintf(g_json,
                "   {\"name\": \"%s\", \"file\": \"sampler_%s.bin\", \"expect\": {\"ok\": true, \"sample_rate\": %u, \"alert_rate\": %u,\n"
                "     \"i2c_errors\": %u, \"range_switches\": %u, \"blanked\": %u, \"win_min_bits\": %u, \"win_max_bits\": %u,\n"
                "     \"stream_frames\": %u, \"stream_dropped\": %u, \"lcd_flushes\": %u, \"lcd_pixels\": %u}},\n",
                p.name, p.name, s.sample_rate, s.alert_rate, s.i2c_errors, s.range_switches, s.blanked, fbits(s.win_min_A),
                fbits(s.win_max_A), s.stream_frames, s.stream_dropped, s.lcd_flushes, s.lcd_pixels);
    }
    Bytes sb(27);
    write_file("sampler_short.bin", sb);
    fprintf(g_json, "   {\"name\": \"short\", \"file\": \"sampler_short.bin\", \"expect\": {\"ok\": false, \"err\": \"length\"}}\n");
    fprintf(g_json, "  ]\n },\n");
}

static void emit_view()
{
    struct VC {
        const char *name;
        dm_view_state_t v;
    };
    const VC cs[] = {
        {"menu", {DM_VIEW_PAGE_MENU, 1, 0, 0, 0, 0, 2}},
        {"port_live_logic", {DM_VIEW_PAGE_PORT, 2, 2, DM_VIEW_FLAG_PORT_LIVE, 1, 0, 1}},
        {"port_settings", {DM_VIEW_PAGE_PORT, 4, 0, DM_VIEW_FLAG_SETTINGS_EDITING, 0, 1, 0}},
        {"power_graph", {DM_VIEW_PAGE_POWER, 3, 2, DM_VIEW_FLAG_POWER_HOLD | DM_VIEW_FLAG_STATS_STOPPED, 1, 1, 3}},
        {"board_pins", {DM_VIEW_PAGE_BOARD, 1, 0, 0, 0, 0, 2}},
    };
    fprintf(g_json, " \"view\": {\n  \"size\": %d, \"version\": %d, \"unsupported\": \"STALL\",\n"
                    "  \"options\": {\"ext\": %u, \"uart_ts\": %u, \"disp_inside\": %u},\n  \"cases\": [\n",
            DM_VIEW_SIZE, DM_VIEW_VERSION, DM_VIEW_OPT_EXT, DM_VIEW_OPT_UART_TS, DM_VIEW_OPT_DISP_INSIDE);
    for (size_t i = 0; i < sizeof cs / sizeof *cs; i++) {
        Bytes b(DM_VIEW_SIZE);
        dm_view_pack(&cs[i].v, b.data());
        std::string file = std::string("view_") + cs[i].name + ".bin";
        write_file(file, b);
        fprintf(g_json,
                "   {\"name\": \"%s\", \"file\": \"%s\", \"expect\": {\"ok\": true, \"version\": %d, \"page\": %u, "
                "\"subview\": %u, \"param\": %u, \"flags\": %u, \"extended\": true, \"uart_ts\": %u, "
                "\"disp_inside\": %u, \"power_view\": %u}},\n",
                cs[i].name, file.c_str(), DM_VIEW_VERSION, cs[i].v.page, cs[i].v.subview, cs[i].v.param, cs[i].v.flags,
                cs[i].v.uart_ts, cs[i].v.disp_inside, cs[i].v.power_view);
    }
    // An older firmware writes zeros in the reserved bytes 5..7: the old fields stay valid, the
    // extended options and stored power view are unknown (null), not false / 0.
    Bytes legacy = {DM_VIEW_VERSION, DM_VIEW_PAGE_MENU, 0 /* DM_MENU_PORT */, 0, 0, 0, 0, 0};
    write_file("view_legacy.bin", legacy);
    fprintf(g_json,
            "   {\"name\": \"legacy\", \"file\": \"view_legacy.bin\", \"expect\": {\"ok\": true, \"version\": %d, "
            "\"page\": %u, \"subview\": %u, \"param\": 0, \"flags\": 0, \"extended\": false, \"uart_ts\": null, "
            "\"disp_inside\": null, \"power_view\": null}},\n",
            DM_VIEW_VERSION, DM_VIEW_PAGE_MENU, 0);
    Bytes shortb(DM_VIEW_SIZE - 1);
    write_file("view_short.bin", shortb);
    fprintf(g_json, "   {\"name\": \"short\", \"file\": \"view_short.bin\", \"expect\": {\"ok\": false, \"err\": \"length\"}},\n");
    Bytes v2 = Bytes(DM_VIEW_SIZE);
    dm_view_pack(&cs[0].v, v2.data());
    v2[0] = 2;
    write_file("view_version2.bin", v2);
    fprintf(g_json, "   {\"name\": \"version2\", \"file\": \"view_version2.bin\", \"expect\": {\"ok\": false, \"err\": \"version\"}}\n");
    fprintf(g_json, "  ]\n },\n");
}

static void emit_prefs()
{
    dm_prefs_t p = {10, 1, 0, 1, 3, 1, 1, 1};
    uint8_t full[DM_PREFS_SIZE];
    dm_prefs_pack(&p, full);
    struct PC {
        const char *name;
        size_t len;
        bool present, wheel, wheel_known, uart_ts, disp_inside;
        uint8_t rotation, boot;
    };
    const PC cs[] = {
        {"full", DM_PREFS_SIZE, true, true, true, true, true, 1, 3},
        {"old6", 6, true, true, true, false, false, 1, 3},
        {"old5", 5, true, false, false, false, false, 1, 3},
        {"old4", 4, true, false, false, false, false, 1, 0},
        {"old3", 3, true, false, false, false, false, 0, 0},
    };
    fprintf(g_json, " \"prefs\": {\n  \"size\": %d, \"old_sizes\": [3, 4, 5, 6],\n  \"cases\": [\n", DM_PREFS_SIZE);
    for (size_t i = 0; i < sizeof cs / sizeof *cs; i++) {
        Bytes b(full, full + cs[i].len);
        std::string file = std::string("prefs_") + cs[i].name + ".bin";
        write_file(file, b);
        fprintf(g_json,
                "   {\"name\": \"%s\", \"file\": \"%s\", \"expect\": {\"ok\": true, \"saver_minutes\": 10, \"back_leds\": 1, "
                "\"dimmed\": 0, \"rotation\": %u, \"boot_screen\": %u, \"wheel_inverted\": ",
                cs[i].name, file.c_str(), cs[i].rotation, cs[i].boot);
        if (cs[i].wheel_known) {
            fprintf(g_json, "%s", cs[i].wheel ? "1" : "0");
        } else {
            fprintf(g_json, "null");
        }
        fprintf(g_json, ", \"uart_ts\": ");
        if (cs[i].len >= 8) {
            fprintf(g_json, "%s", cs[i].uart_ts ? "1" : "0");
        } else {
            fprintf(g_json, "null");
        }
        fprintf(g_json, ", \"disp_inside\": ");
        if (cs[i].len >= 8) {
            fprintf(g_json, "%s", cs[i].disp_inside ? "1" : "0");
        } else {
            fprintf(g_json, "null");
        }
        fprintf(g_json, "}},\n");
    }
    Bytes shortb(full, full + 2);
    write_file("prefs_short.bin", shortb);
    fprintf(g_json, "   {\"name\": \"short\", \"file\": \"prefs_short.bin\", \"expect\": {\"ok\": false, \"err\": \"length\"}}\n");
    fprintf(g_json, "  ]\n },\n");
}

static void emit_autobaud()
{
    dm_autobaud_status_t typical = {2, 115200, 347, 1390, 48};
    dm_autobaud_status_t failed = {3, 0, 0, 0, 0};
    struct AC {
        const char *name;
        dm_autobaud_status_t a;
    };
    const AC cs[] = {{"typical", typical}, {"failed", failed}};
    fprintf(g_json, " \"autobaud\": {\n  \"size\": %d, \"min_size\": %d,\n  \"cases\": [\n", DM_AUTOBAUD_SIZE, DM_AUTOBAUD_MIN_SIZE);
    for (size_t i = 0; i < sizeof cs / sizeof *cs; i++) {
        uint8_t b[DM_AUTOBAUD_SIZE];
        dm_autobaud_status_pack(&cs[i].a, b);
        std::string file = std::string("autobaud_") + cs[i].name + ".bin";
        write_file(file, Bytes(b, b + sizeof b));
        fprintf(g_json,
                "   {\"name\": \"%s\", \"file\": \"%s\", \"expect\": {\"ok\": true, \"state\": %u, \"measured\": %u, "
                "\"shortest_pulse\": %u, \"bit_time\": %u, \"pulses\": %u}},\n",
                cs[i].name, file.c_str(), cs[i].a.state, cs[i].a.measured_Bd, cs[i].a.shortest_pulse_25ns,
                cs[i].a.bit_time_16x25ns, cs[i].a.pulses);
    }
    uint8_t b[DM_AUTOBAUD_SIZE];
    dm_autobaud_status_pack(&typical, b);
    write_file("autobaud_prefix5.bin", Bytes(b, b + DM_AUTOBAUD_MIN_SIZE));
    fprintf(g_json,
            "   {\"name\": \"prefix5\", \"file\": \"autobaud_prefix5.bin\", \"expect\": {\"ok\": true, \"state\": 2, "
            "\"measured\": 115200, \"diagnostics\": false}},\n");
    write_file("autobaud_short.bin", Bytes(b, b + DM_AUTOBAUD_MIN_SIZE - 1));
    fprintf(g_json, "   {\"name\": \"short\", \"file\": \"autobaud_short.bin\", \"expect\": {\"ok\": false, \"err\": \"length\"}}\n");
    fprintf(g_json, "  ]\n },\n");
}

static void emit_baud_presets()
{
    fprintf(g_json, " \"baud_presets\": [");
    for (int i = 0; i < DM_BAUD_COUNT; i++) {
        fprintf(g_json, "%s%u", i ? ", " : "", (unsigned)dm_baud_rates[i]);
    }
    fprintf(g_json, "],\n");
}

static void emit_display(const std::vector<DisplayCase> &cs)
{
    static const uint8_t join[] = "\0hello\r\n\0";
    fprintf(g_json, " \"display\": {\n  \"join_hex\": \"%s\",\n  \"cases\": [\n", hex(join, 9).c_str());
    for (size_t i = 0; i < cs.size(); i++) {
        const DisplayCase &d = cs[i];
        DisplayStats r = display_run(d.data, d.chunk);
        if (r.frames.size() != d.want_frames || r.packets != d.want_packets || r.rx_errors != d.want_errors ||
            r.bad != d.want_bad || r.lost != d.want_lost || r.junk.size() != d.want_junk)
            fail("the reference receiver disagrees with what the case was built to show", d.name);
        for (size_t chunk : {(size_t)1, (size_t)3, (size_t)64, d.data.size() + 1}) {
            DisplayStats q = display_run(d.data, chunk);
            bool same = q.packets == r.packets && q.rx_errors == r.rx_errors && q.bad == r.bad && q.lost == r.lost &&
                        q.junk.size() == r.junk.size() && q.frames.size() == r.frames.size();
            for (size_t k = 0; same && k < q.frames.size(); k++)
                same = q.frames[k].indices_sha256 == r.frames[k].indices_sha256 && q.frames[k].rgb565_sha256 == r.frames[k].rgb565_sha256;
            if (!same) fail("the outcome depends on the chunking", d.name);
        }
        write_file("display_" + d.name + ".bin", d.data);
        fprintf(g_json,
                "   {\"name\": \"%s\", \"note\": \"%s\", \"file\": \"display_%s.bin\", \"chunk\": %zu,\n"
                "    \"expect\": {\"packets\": %llu, \"rx_errors\": %llu, \"w\": %u, \"h\": %u, \"aspect_w\": %u, \"aspect_h\": %u,\n"
                "     \"screen_frames\": %llu, \"lost\": %llu, \"bad\": %llu,\n     \"junk\": [",
                d.name.c_str(), d.note.c_str(), d.name.c_str(), d.chunk, (unsigned long long)r.packets,
                (unsigned long long)r.rx_errors, r.w, r.h, r.aspect_w, r.aspect_h, (unsigned long long)r.screen_frames,
                (unsigned long long)r.lost, (unsigned long long)r.bad);
        for (size_t k = 0; k < r.junk.size(); k++)
            fprintf(g_json, "%s{\"hex\": \"%s\", \"binary\": %s}", k ? ", " : "", r.junk[k].hex.c_str(), r.junk[k].binary ? "true" : "false");
        fprintf(g_json, "],\n     \"frames\": [\n");
        for (size_t k = 0; k < r.frames.size(); k++)
            fprintf(g_json, "      {\"counter\": %u, \"indices_sha256\": \"%s\",\n       \"rgb565_sha256\": \"%s\"}%s\n", r.frames[k].counter,
                    r.frames[k].indices_sha256.c_str(), r.frames[k].rgb565_sha256.c_str(), k + 1 < r.frames.size() ? "," : "");
        fprintf(g_json, "     ]}}%s\n", i + 1 < cs.size() ? "," : "");
    }
    fprintf(g_json, "  ],\n  \"keys\": [\n");
    const struct {
        uint8_t usage;
        bool down;
    } keys[] = {{0x50, true}, {0x50, false}, {0x4F, true}, {0x4F, false}, {0xE0, true}, {0x2C, false}};
    for (size_t i = 0; i < sizeof keys / sizeof *keys; i++) {
        uint8_t out[DM_DISP_WIRE_MAX(8)];
        size_t n = dm_disp_key(keys[i].usage, keys[i].down, out, sizeof out);
        fprintf(g_json, "   {\"usage\": %u, \"down\": %s, \"hex\": \"%s\"}%s\n", keys[i].usage, keys[i].down ? "true" : "false",
                hex(out, n).c_str(), i + 1 < sizeof keys / sizeof *keys ? "," : "");
    }
    fprintf(g_json, "  ]\n }\n");
}

int main(int argc, char **argv)
{
    if (argc != 2) {
        fprintf(stderr, "usage: gen_vectors OUTDIR\n");
        return 2;
    }
    g_dir = argv[1];
    mkdir(g_dir.c_str(), 0755);
    g_json = fopen((g_dir + "/vectors.json").c_str(), "w");
    if (!g_json) fail("cannot write", "vectors.json");
    fprintf(g_json, "{\n \"doc\": \"Generated by tests/native/gen_vectors.cpp (the C reference); see tests/native/vectors_ref.h for the stream decoder's semantics. A status reply is exactly 44 B; a sampler reply is 28, 36 or 44 B (older firmware), fields it does not carry read as 0, anything shorter than 28 B is an error. Floats are given as IEEE-754 bit patterns.\",\n");
    emit_stream(stream_cases());
    emit_status();
    emit_view();
    emit_prefs();
    emit_autobaud();
    emit_baud_presets();
    emit_display(display_cases());
    fprintf(g_json, "}\n");
    fclose(g_json);
    return 0;
}
