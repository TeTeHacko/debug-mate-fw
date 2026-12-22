// dm_display: the display protocol's encoder and decoder, byte-exact with tools/dmdisplay.py.
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

#include <zlib.h>

#include "check.h"
#include "dm_display.h"

using Bytes = std::vector<uint8_t>;

static uint32_t fnv(const uint8_t *p, size_t n)
{
    uint32_t h = 0x811C9DC5u;
    for (size_t i = 0; i < n; i++) h = (h ^ p[i]) * 0x01000193u;
    return h;
}

static uint8_t g_out[DM_DISP_WIRE_MAX(DM_DISP_MAX_PACKET)];

static Bytes pixels(uint32_t off, const Bytes &px)
{
    size_t n = dm_disp_pixels(off, px.data(), px.size(), g_out, sizeof g_out);
    return Bytes(g_out, g_out + n);
}

struct Ev {
    int kind;
    uint8_t type;
    Bytes data;
    bool binary;
};

static std::vector<Ev> feed(dm_disp_rx_t *r, const Bytes &in)
{
    std::vector<Ev> out;
    for (uint8_t b : in) {
        dm_disp_rx_event_t e = dm_disp_rx_byte(r, b);
        if (e != DM_DISP_RX_NONE) {
            out.push_back({e, r->type, Bytes(r->payload, r->payload + r->payload_len), r->binary});
        }
    }
    return out;
}

static void test_crc()
{
    const char *s = "123456789";
    CHECK(dm_disp_crc16((const uint8_t *)s, 9, 0xFFFF) == 0x29B1, "check value");
    for (unsigned i = 0; i < 256; ++i) {
        uint8_t input = (uint8_t)i;
        uint16_t bitwise = (uint16_t)(i << 8);
        for (int bit = 0; bit < 8; ++bit) {
            bitwise = (uint16_t)((bitwise << 1) ^ ((bitwise & 0x8000) ? 0x1021 : 0));
        }
        CHECK(dm_disp_crc16(&input, 1, 0) == bitwise, "CRC table entry %u", i);
    }
}

static void test_vectors()
{
    // tools/dmdisplay.py: hello(320, 200, (4, 3)), frame(0x100), key(0x52, True)
    const Bytes hello = {0x00, 0x05, 0x01, 0x40, 0x01, 0xc8, 0x01, 0x05, 0x04, 0x03, 0x93, 0x23, 0x00};
    const Bytes frame = {0x00, 0x02, 0x04, 0x03, 0x01, 0x7d, 0x01, 0x00};
    const Bytes press = {0x00, 0x06, 0x10, 0x52, 0x01, 0x03, 0xf7, 0x00};
    size_t n = dm_disp_hello(320, 200, 4, 3, g_out, sizeof g_out);
    CHECK(Bytes(g_out, g_out + n) == hello, "hello (%zu)", n);
    n = dm_disp_frame(0x100, g_out, sizeof g_out);
    CHECK(Bytes(g_out, g_out + n) == frame, "frame (%zu)", n);
    n = dm_disp_key(0x52, true, g_out, sizeof g_out);
    CHECK(Bytes(g_out, g_out + n) == press, "key (%zu)", n);

    Bytes px(1000);
    for (size_t i = 0; i < px.size(); i++) px[i] = (uint8_t)(i * 7);
    Bytes p = pixels(320 * 5, px);
    CHECK(p.size() == 1014 && fnv(p.data(), p.size()) == 0xecdc381fu, "pixels %zu", p.size());
    Bytes ones = pixels(7, Bytes(600, 1)); // runs across the 254-byte COBS blocks
    CHECK(ones.size() == 613 && fnv(ones.data(), ones.size()) == 0x17cbcb2au, "ones %zu", ones.size());
    Bytes ramp;
    for (int k = 0; k < 4; k++)
        for (int i = 0; i < 256; i++) ramp.push_back((uint8_t)i);
    Bytes r = pixels(0, ramp);
    CHECK(r.size() == 1039 && fnv(r.data(), r.size()) == 0x6858e13eu, "ramp %zu", r.size());
}

static void test_limits()
{
    Bytes big(DM_DISP_MAX_PACKET);
    CHECK(dm_disp_pixels(0, big.data(), big.size(), g_out, sizeof g_out) == 0, "too long");
    size_t fits = DM_DISP_MAX_PACKET - 1 - 5 - 2;
    CHECK(dm_disp_pixels(0, big.data(), fits, g_out, sizeof g_out) > 0, "the longest fits");
    uint8_t small[8];
    CHECK(dm_disp_hello(1, 1, 0, 0, small, sizeof small) == 0, "out too small");
}

static void test_roundtrip()
{
    srand(1);
    dm_disp_rx_t *r = (dm_disp_rx_t *)malloc(sizeof *r);
    dm_disp_rx_init(r);
    for (int t = 0; t < 300; t++) {
        Bytes px((size_t)(rand() % 3000));
        for (auto &b : px) b = (uint8_t)((rand() % 4 == 0) ? 0 : rand());
        if (t % 7 == 0) std::fill(px.begin(), px.end(), (uint8_t)0xAB);
        Bytes p = pixels((uint32_t)t, px);
        auto ev = feed(r, p);
        CHECK(ev.size() == 1 && ev[0].kind == DM_DISP_RX_PACKET && ev[0].type == DM_DISP_PIXELS, "t=%d", t);
        if (ev.size() == 1) {
            CHECK(ev[0].data.size() == px.size() + 5 && std::memcmp(ev[0].data.data() + 5, px.data(), px.size()) == 0,
                  "payload t=%d", t);
        }
    }
    CHECK(r->errors == 0, "no errors");
    free(r);
}

static void test_text_and_damage()
{
    dm_disp_rx_t *r = (dm_disp_rx_t *)malloc(sizeof *r);
    dm_disp_rx_init(r);
    size_t n = dm_disp_frame(5, g_out, sizeof g_out);
    Bytes fr(g_out, g_out + n);
    std::string log = "I (42) sender: hello\r\n";
    Bytes in(log.begin(), log.end());
    in.insert(in.end(), fr.begin(), fr.end());
    Bytes bad = fr;
    bad[3] ^= 0x40;
    in.insert(in.end(), bad.begin(), bad.end());
    in.insert(in.end(), fr.begin(), fr.end());
    auto ev = feed(r, in);
    CHECK(ev.size() == 4, "%zu events", ev.size());
    if (ev.size() == 4) {
        CHECK(ev[0].kind == DM_DISP_RX_JUNK && !ev[0].binary && std::string(ev[0].data.begin(), ev[0].data.end()) == log,
              "text");
        CHECK(ev[1].kind == DM_DISP_RX_PACKET && ev[1].type == DM_DISP_FRAME && ev[1].data == Bytes({5, 0}), "frame");
        CHECK(ev[2].kind == DM_DISP_RX_JUNK && ev[2].binary, "damaged");
        CHECK(ev[3].kind == DM_DISP_RX_PACKET, "resync");
    }
    CHECK(r->errors == 1, "errors %u", (unsigned)r->errors);

    // a run longer than the buffer: dropped at its end, the next packet decodes
    Bytes runaway(sizeof r->buf + 101, 0x55);
    runaway.back() = 0;
    runaway.insert(runaway.end(), fr.begin(), fr.end());
    ev = feed(r, runaway);
    CHECK(ev.size() == 2 && ev[0].kind == DM_DISP_RX_JUNK && ev[1].kind == DM_DISP_RX_PACKET, "overflow");
    CHECK(r->errors == 2, "errors %u", (unsigned)r->errors);
    free(r);
}

static void test_cobs_malformed()
{
    uint8_t out[16];
    const uint8_t a[] = {0x05, 'a', 'b'};
    CHECK(dm_disp_cobs_decode(a, sizeof a, out) == -1, "truncated");
    const uint8_t b[] = {0x02, 'a', 0x00};
    CHECK(dm_disp_cobs_decode(b, sizeof b, out) == -1, "a zero inside");
}

static void apply_packet(dm_disp_screen_t *sc, const uint8_t *wire, size_t n, bool may_copy = true)
{
    dm_disp_rx_t *r = (dm_disp_rx_t *)malloc(sizeof *r);
    dm_disp_rx_init(r);
    for (size_t i = 0; i < n; i++) {
        if (dm_disp_rx_byte(r, wire[i]) == DM_DISP_RX_PACKET) {
            dm_disp_screen_apply(sc, r->type, r->payload, r->payload_len, may_copy);
        }
    }
    free(r);
}

static void test_screen()
{
    static uint8_t build[16], shown[16];
    dm_disp_screen_t s;
    dm_disp_screen_init(&s, build, shown, sizeof build);
    uint8_t px[2] = {1, 1};
    size_t n = dm_disp_pixels(0, px, 2, g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    n = dm_disp_frame(1, g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    CHECK(!s.have && s.frames == 0, "no mode yet: pixels and frames ignored, not errors (bad %u)", (unsigned)s.bad);

    n = dm_disp_hello(4, 4, 0, 0, g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    const uint8_t pal[1 + 6] = {0, 0, 0, 0, 255, 0, 0}; /* 0 black, 1 red */
    n = dm_disp_packet(DM_DISP_PALETTE, pal, sizeof pal, NULL, 0, g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    uint8_t row[8] = {1, 1, 1, 1, 0, 0, 0, 0};
    n = dm_disp_pixels(0, row, 8, g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    CHECK(!s.have, "nothing shown before FRAME");
    n = dm_disp_frame(7, g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    CHECK(s.have && s.frames == 1 && shown[0] == 1 && shown[4] == 0, "frame shown");
    CHECK(s.shown_pal[1] == 0xF800, "red in RGB565: %04x", s.shown_pal[1]);

    /* a HELLO clears what is being built, not what is shown */
    n = dm_disp_hello(4, 4, 0, 0, g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    CHECK(s.have && shown[0] == 1 && build[0] == 0, "the shown frame stays");

    /* the renderer holds `shown`: the copy waits */
    n = dm_disp_frame(9, g_out, sizeof g_out);
    apply_packet(&s, g_out, n, false);
    CHECK(s.copy_pending && shown[0] == 1, "pending");
    CHECK(s.lost == 1, "frame 8 lost: %u", (unsigned)s.lost);
    CHECK(dm_disp_screen_publish(&s) && shown[0] == 0 && !s.copy_pending, "published");

    /* out of bounds, a mode larger than the buffers */
    uint32_t bad0 = s.bad;
    n = dm_disp_pixels(14, row, 8, g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    n = dm_disp_hello(8, 8, 0, 0, g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    CHECK(s.bad == bad0 + 2 && s.w == 4, "rejected (%u)", (unsigned)(s.bad - bad0));
}

static void test_fit_and_scale()
{
    int w, h;
    dm_disp_fit(320, 200, 4, 3, 296, 240, &w, &h);
    CHECK(w == 296 && h == 222, "4:3 in 296x240: %dx%d", w, h);
    dm_disp_fit(160, 100, 0, 0, 296, 240, &w, &h);
    CHECK(w == 296 && h == 185, "16:10: %dx%d", w, h);
    dm_disp_fit(100, 200, 0, 0, 296, 240, &w, &h);
    CHECK(w == 120 && h == 240, "tall: %dx%d", w, h);

    // rounded: the corners must lie inside the cut-out
    dm_disp_fit_rounded(320, 200, 4, 3, 296, 240, 0, &w, &h);
    CHECK(w == 296 && h == 222, "radius 0 = plain fit: %dx%d", w, h);
    dm_disp_fit_rounded(320, 200, 4, 3, 296, 240, 80, &w, &h);
    CHECK(w < 296 && h < 222 && w * 3 / 4 >= h - 1 && w * 3 / 4 <= h + 1, "radius 80 keeps 4:3: %dx%d", w, h);
    {
        int x0 = (296 - w) / 2, y0 = (240 - h) / 2, dx = 80 - x0, dy = 80 - y0;
        CHECK(dx <= 0 || dy <= 0 || dx * dx + dy * dy <= 80 * 80, "corner inside (%dx%d)", w, h);
        int w2 = w + 1, h2 = w2 * 3 / 4, x1 = (296 - w2) / 2, y1 = (240 - h2) / 2;
        int ex = 80 - x1, ey = 80 - y1;
        CHECK(ex > 0 && ey > 0 && ex * ex + ey * ey > 80 * 80, "it is the largest");
    }
    dm_disp_fit_rounded(100, 200, 0, 0, 296, 240, 80, &w, &h); // tall: corners are clear of the arc
    CHECK(w == 120 && h == 240, "tall picture unaffected: %dx%d", w, h);
    dm_disp_fit_rounded(100, 200, 0, 0, 296, 240, 400, &w, &h); // radius clamped to half the screen
    CHECK(w >= 1 && h >= 1 && h <= 240 && w <= 296, "huge radius: %dx%d", w, h);
    dm_disp_fit_rounded(1, 1, 0, 0, 4, 4, 2, &w, &h);
    CHECK(w >= 1 && h >= 1 && w <= 4 && h <= 4, "tiny: %dx%d", w, h);

    static uint8_t build[4], shown[4];
    dm_disp_screen_t s;
    dm_disp_screen_init(&s, build, shown, 4);
    uint8_t hello[7] = {2, 0, 2, 0, 0, 0, 0};
    dm_disp_screen_apply(&s, DM_DISP_HELLO, hello, 7, true);
    const uint8_t px[5 + 4] = {0, 0, 0, 0, 0, 10, 20, 30, 40};
    dm_disp_screen_apply(&s, DM_DISP_PIXELS, px, sizeof px, true);
    const uint8_t f[2] = {0, 0};
    dm_disp_screen_apply(&s, DM_DISP_FRAME, f, 2, true);
    uint16_t out[4 * 4 + 4];
    std::memset(out, 0xAA, sizeof out);
    dm_disp_scale565(&s, out, 5, 4, 4); /* 2×2 → 4×4 into a 5-wide buffer */
    CHECK(out[0] == s.shown_pal[10] && out[1] == s.shown_pal[10] && out[2] == s.shown_pal[20], "row 0");
    CHECK(out[size_t{5} * 2] == s.shown_pal[30] && out[size_t{5} * 3 + 3] == s.shown_pal[40], "rows 2, 3");
    CHECK(out[4] == 0xAAAA, "the stride's gap untouched");
}

static size_t zinflate(const uint8_t *in, size_t n, uint8_t *out, size_t cap)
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

static Bytes zdeflate(const Bytes &in)
{
    z_stream z{};
    deflateInit2(&z, 1, Z_DEFLATED, -15, 8, Z_DEFAULT_STRATEGY);
    Bytes out(in.size() + 64);
    z.next_in = const_cast<uint8_t *>(in.data());
    z.avail_in = (uInt)in.size();
    z.next_out = out.data();
    z.avail_out = (uInt)out.size();
    deflate(&z, Z_FINISH);
    out.resize(out.size() - z.avail_out);
    deflateEnd(&z);
    return out;
}

static void test_deflate()
{
    static uint8_t build[64], shown[64];
    dm_disp_screen_t s;
    dm_disp_screen_init(&s, build, shown, sizeof build);
    uint8_t hello[7] = {8, 0, 8, 0, 0, 0, 0};
    dm_disp_screen_apply(&s, DM_DISP_HELLO, hello, 7, true);
    Bytes px(16);
    for (size_t i = 0; i < px.size(); i++) px[i] = (uint8_t)(i / 4 + 1);
    Bytes z = zdeflate(px);

    // no inflate supplied: a bad packet
    size_t n = dm_disp_pixels_enc(8, DM_DISP_ENC_DEFLATE, z.data(), z.size(), g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    CHECK(s.bad == 1 && build[8] == 0, "no inflate: bad");

    s.inflate = zinflate;
    apply_packet(&s, g_out, n);
    CHECK(s.bad == 1 && std::memcmp(build + 8, px.data(), 16) == 0, "rows 1-2 inflated");

    // a stream that would run past the frame's end
    n = dm_disp_pixels_enc(56, DM_DISP_ENC_DEFLATE, z.data(), z.size(), g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    CHECK(s.bad == 2, "past the end: bad (%u)", (unsigned)s.bad);

    // corrupt / cut streams
    Bytes broken = z;
    broken.resize(broken.size() / 2);
    n = dm_disp_pixels_enc(0, DM_DISP_ENC_DEFLATE, broken.data(), broken.size(), g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    CHECK(s.bad == 3, "cut: bad (%u)", (unsigned)s.bad);
    const uint8_t junk[] = {0xFF, 0xFF, 0xFF, 0xFF};
    n = dm_disp_pixels_enc(0, DM_DISP_ENC_DEFLATE, junk, sizeof junk, g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    CHECK(s.bad == 4, "junk: bad (%u)", (unsigned)s.bad);
    n = dm_disp_pixels_enc(0, 7, px.data(), px.size(), g_out, sizeof g_out);
    apply_packet(&s, g_out, n);
    CHECK(s.bad == 5, "unknown encoding: bad");
}

static void test_wheel()
{
    dm_disp_wheel_t w = {};
    uint8_t ev[2][2], one[1][2];
    CHECK(dm_disp_wheel_turn(&w, 0x4F, 1000, ev) == 1 && ev[0][0] == 0x4F && ev[0][1] == 1, "Right down");
    CHECK(dm_disp_wheel_turn(&w, 0x4F, 1100, ev) == 1 && ev[0][0] == 0x4F && ev[0][1] == 1,
          "another detent: a repeated press (a menu moves one item per detent)");
    CHECK(dm_disp_wheel_tick(&w, 1249, false, one) == 0, "held 150 ms after the last detent");
    CHECK(dm_disp_wheel_tick(&w, 1250, false, one) == 1 && one[0][0] == 0x4F && one[0][1] == 0, "then up");
    CHECK(dm_disp_wheel_tick(&w, 2000, false, one) == 0, "once");
    dm_disp_wheel_turn(&w, 0x4F, 3000, ev);
    CHECK(dm_disp_wheel_turn(&w, 0x50, 3010, ev) == 2 && ev[0][0] == 0x4F && ev[0][1] == 0 && ev[1][0] == 0x50 &&
              ev[1][1] == 1,
          "the other way: Right up, Left down");
    CHECK(dm_disp_wheel_tick(&w, 3011, true, one) == 1 && one[0][0] == 0x50, "force: up now");
    /* the clock wraps */
    dm_disp_wheel_turn(&w, 0x4F, 0xFFFFFFF0u, ev);
    CHECK(dm_disp_wheel_tick(&w, 0x10, false, one) == 0, "across the wrap: still held");
    CHECK(dm_disp_wheel_tick(&w, 0x90, false, one) == 1, "then up");
}

int main()
{
    test_wheel();
    test_deflate();
    test_screen();
    test_fit_and_scale();
    test_crc();
    test_vectors();
    test_limits();
    test_roundtrip();
    test_text_and_damage();
    test_cobs_malformed();
    return check_summary();
}
