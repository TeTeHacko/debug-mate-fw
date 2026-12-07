// dm_display: the display protocol's encoder and decoder, byte-exact with tools/dmdisplay.py.
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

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

int main()
{
    test_crc();
    test_vectors();
    test_limits();
    test_roundtrip();
    test_text_and_damage();
    test_cobs_malformed();
    return check_summary();
}
