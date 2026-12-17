// tools/xiao-console/dispenc.h (the test console's `disp` sender) against dm_display.c: the same packets
// byte for byte, and the picture it sends decodes into the frame the bench expects.
#include <cstring>
#include <vector>

#include "../../tools/xiao-console/dispenc.h"
#include "check.h"
#include "dm_display.h"

using Bytes = std::vector<uint8_t>;

static void collect(void *ctx, const uint8_t *p, uint32_t n)
{
    static_cast<Bytes *>(ctx)->insert(static_cast<Bytes *>(ctx)->end(), p, p + n);
}

static void test_packets()
{
    static uint8_t a[DM_DISP_WIRE_MAX(DM_DISP_MAX_PACKET)], b[DISPENC_PACKET_MAX + 1100];
    // payload lengths around the 254-byte COBS block edges, with and without zeros
    for (uint32_t zeros = 0; zeros < 3; zeros++) {
        for (uint32_t n = 0; n < 1100; n += (n < 520 ? 1 : 37)) {
            Bytes px(n);
            for (uint32_t i = 0; i < n; i++) {
                px[i] = zeros == 0 ? 1 : zeros == 1 ? (uint8_t)(i * 7) : (i % 5 ? 0 : (uint8_t)i);
            }
            uint8_t head[5] = {0x40, 0x0B, 0, 0, 0};
            size_t want = dm_disp_packet(DM_DISP_PIXELS, head, sizeof head, px.data(), n, a, sizeof a);
            uint32_t got = dispenc_packet(DM_DISP_PIXELS, head, sizeof head, px.data(), n, b);
            CHECK(want == got && memcmp(a, b, got) == 0, "zeros %u n %u: %zu vs %u", zeros, n, want, got);
        }
    }
    uint8_t h[7] = {64, 0, 48, 0, 0, 4, 3};
    size_t want = dm_disp_hello(64, 48, 4, 3, a, sizeof a);
    uint32_t got = dispenc_packet(DM_DISP_HELLO, h, sizeof h, 0, 0, b);
    CHECK(want == got && memcmp(a, b, got) == 0, "hello");
    got = dispenc_hello_pkt(64, 48, 4, 3, b);
    CHECK(want == got && memcmp(a, b, got) == 0, "hello_pkt");
    want = dm_disp_frame(0x100, a, sizeof a);
    uint8_t f[2] = {0, 1};
    got = dispenc_packet(DM_DISP_FRAME, f, 2, 0, 0, b);
    CHECK(want == got && memcmp(a, b, got) == 0, "frame");
    got = dispenc_frame_pkt(0x100, b);
    CHECK(want == got && memcmp(a, b, got) == 0, "frame_pkt");
    uint8_t first = 0, pal[30];
    for (int i = 0; i < 30; i++) pal[i] = (uint8_t)(i * 7 + 1);
    want = dm_disp_packet(DM_DISP_PALETTE, &first, 1, pal, sizeof pal, a, sizeof a);
    got = dispenc_palette_pkt(0, pal, sizeof pal, b);
    CHECK(want == got && memcmp(a, b, got) == 0, "palette_pkt");
    uint8_t px[130];
    for (int i = 0; i < 130; i++) px[i] = (i % 5) ? (uint8_t)(i + 1) : 0;
    want = dm_disp_pixels(130, px, sizeof px, a, sizeof a);
    got = dispenc_pixels_pkt(130, px, sizeof px, b);
    CHECK(want == got && memcmp(a, b, got) == 0, "pixels_pkt");
}

static void test_picture()
{
    static uint8_t scratch[DISPENC_PACKET_MAX];
    static uint8_t build[DISPENC_W * DISPENC_H], shown[DISPENC_W * DISPENC_H];
    static dm_disp_rx_t rx;
    dm_disp_screen_t s;
    dm_disp_screen_init(&s, build, shown, sizeof build);
    dm_disp_rx_init(&rx);
    Bytes wire;
    for (char c : "disp 3 frames\r\n") if (c) wire.push_back((uint8_t)c); // text between the packets
    for (uint16_t n : {0xA5C1, 0xA5C2, 0xA5C3}) {
        dispenc_frame(n, scratch, collect, &wire);
        uint8_t line[] = "disp\r\n";
        wire.insert(wire.end(), line, line + 6);
    }
    unsigned frames = 0;
    uint16_t last = 0;
    for (uint8_t byte : wire) {
        if (dm_disp_rx_byte(&rx, byte) == DM_DISP_RX_PACKET && dm_disp_screen_apply(&s, rx.type, rx.payload, rx.payload_len, true)) {
            frames++;
            last = (uint16_t)(s.last_frame);
        }
    }
    CHECK(frames == 3 && s.lost == 0 && s.bad == 0 && rx.errors == 0, "frames %u lost %u bad %u errors %u", frames,
          (unsigned)s.lost, (unsigned)s.bad, (unsigned)rx.errors);
    CHECK(last == 0xA5C3, "last frame 0x%x", last);
    CHECK(s.w == 64 && s.h == 48 && s.aspect_w == 4 && s.aspect_h == 3, "mode %ux%u", s.w, s.h);
    unsigned bad = 0;
    for (uint32_t y = 0; y < 48; y++) {
        for (uint32_t x = 0; x < 64; x++) {
            bad += shown[y * 64 + x] != dispenc_pixel(x, y, 0xA5C3);
        }
    }
    CHECK(bad == 0, "%u wrong pixels", bad);
    constexpr size_t counter = size_t{40} * 64;
    CHECK(shown[0] == 1 && shown[63] == 8 && shown[counter] == 9, "bars: %u %u, counter: %u", shown[0], shown[63],
          shown[counter]); // 0xA5C3 = 1010...: the first cell is a set bit
    CHECK(s.pal[1] == dm_disp_rgb565(255, 0, 0) && s.shown_pal[8] == dm_disp_rgb565(255, 128, 0), "palette");
}

int main()
{
    test_packets();
    test_picture();
    return check_summary();
}
