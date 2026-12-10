// dm_rxsense: the display protocol, text and garbage sensed from the UART bytes.
#include <cstdint>
#include <cstring>
#include <memory>
#include <vector>

#include "check.h"
#include "dm_display.h"
#include "dm_rxsense.h"

using Bytes = std::vector<uint8_t>;

static Bytes text(const char *s)
{
    return Bytes(s, s + std::strlen(s));
}

static Bytes display_frame(uint16_t n)
{
    static uint8_t out[DM_DISP_WIRE_MAX(DM_DISP_MAX_PACKET)];
    Bytes b;
    size_t k = dm_disp_hello(320, 200, 4, 3, out, sizeof out);
    b.insert(b.end(), out, out + k);
    uint8_t px[256];
    for (int i = 0; i < 256; i++) px[i] = (uint8_t)(i * 7);
    k = dm_disp_pixels(0, px, sizeof px, out, sizeof out);
    b.insert(b.end(), out, out + k);
    k = dm_disp_frame(n, out, sizeof out);
    b.insert(b.end(), out, out + k);
    return b;
}

// What a UART set far too slow or too fast makes of a stream: mostly 0x00 / 0xFF / high bytes.
static Bytes garbage(size_t n, uint32_t seed)
{
    Bytes b(n);
    for (size_t i = 0; i < n; i++) {
        seed = seed * 1103515245u + 12345u;
        uint8_t r = (uint8_t)(seed >> 16);
        b[i] = r < 100 ? 0x00 : r < 160 ? 0xFF : (uint8_t)(0x80 | r);
    }
    return b;
}

// A UART at `rx` baud reading bytes sent at `tx` baud (8N1, idle high, a gap of `gap` bit times
// between bytes): what the Mate receives at a wrong rate. Framing errors are kept as the bytes the
// UART delivers anyway.
static Bytes misread(const Bytes &sent, double tx, double rx, int gap)
{
    std::vector<uint8_t> line; // the level per 1/16 of a tx bit
    auto put = [&](int level, double bits) {
        for (int i = 0; i < (int)(bits * 16); i++) line.push_back((uint8_t)level);
    };
    put(1, 20);
    for (uint8_t b : sent) {
        put(0, 1);
        for (int k = 0; k < 8; k++) put((b >> k) & 1, 1);
        put(1, 1 + gap);
    }
    put(1, 20);
    Bytes out;
    double step = 16.0 * tx / rx; // line samples per rx bit
    size_t i = 0;
    while (i + 1 < line.size()) {
        if (line[i] == 1) {
            i++;
            continue;
        }
        double mid = (double)i + step * 1.5; // the middle of data bit 0
        uint8_t b = 0;
        for (int k = 0; k < 8; k++) {
            size_t at = (size_t)(mid + step * k);
            if (at < line.size() && line[at]) b |= (uint8_t)(1 << k);
        }
        out.push_back(b);
        i = (size_t)(mid + step * 8.5); // after the stop bit
    }
    return out;
}

static dm_sense_event_t feed(dm_rxsense_t *s, const Bytes &b, uint32_t t)
{
    return dm_rxsense_feed(s, b.data(), b.size(), t);
}

int main()
{
    auto s = std::make_unique<dm_rxsense_t>(); // ~33 KB: not on the stack
    dm_rxsense_init(s.get());

    // a console at the right rate, in any language: nothing to do
    for (uint32_t t = 0; t < 3000; t += 100) {
        CHECK(feed(s.get(), text("[  12.345] booting, all fine here\r\n"), t) == DM_SENSE_NONE, "text t=%u", t);
        CHECK(feed(s.get(), text("teplota 23 °C, vlhkost 45 % — žádná chyba ✓\r\n"), t + 50) == DM_SENSE_NONE,
              "UTF-8 t=%u", t);
    }

    // the display protocol: reported once, on its first packet
    CHECK(feed(s.get(), display_frame(1), 3100) == DM_SENSE_DISPLAY, "display");
    for (uint32_t t = 3200; t < 6000; t += 100) {
        CHECK(feed(s.get(), display_frame((uint16_t)t), t) == DM_SENSE_NONE, "frames t=%u", t);
    }
    // binary frames are no garbage
    CHECK(s->display, "still display");

    // the board reboots: text lines, but the frames stopped only a moment ago
    CHECK(feed(s.get(), text("rst:0x1 (POWERON),boot:0x8\r\nload:0x3fce\r\n"), 6500) == DM_SENSE_NONE,
          "text too soon after the frames");
    // after DM_SENSE_QUIET_MS without a packet the text switches back
    CHECK(feed(s.get(), text("I (31) boot: ESP-IDF v5.4\r\n"), 9100) == DM_SENSE_TEXT, "text again");
    CHECK(!s->display, "text");
    // and frames again later: display once more
    CHECK(feed(s.get(), display_frame(9), 9500) == DM_SENSE_DISPLAY, "display again");

    // the wrong rate: a window of mostly undecodable bytes, once per DM_SENSE_RETRY_MS
    dm_rxsense_init(s.get());
    dm_sense_event_t ev = DM_SENSE_NONE;
    uint32_t t = 0;
    for (; t <= 600 && ev == DM_SENSE_NONE; t += 50) {
        ev = feed(s.get(), garbage(200, t), t);
    }
    CHECK(ev == DM_SENSE_GARBAGE, "garbage within a window (%d)", (int)ev);
    int more = 0;
    for (uint32_t u = t; u < t + DM_SENSE_RETRY_MS - 100; u += 50) {
        more += feed(s.get(), garbage(200, u), u) == DM_SENSE_GARBAGE;
    }
    CHECK(more == 0, "at most once per DM_SENSE_RETRY_MS (%d)", more);
    for (uint32_t u = t + DM_SENSE_RETRY_MS; u < t + DM_SENSE_RETRY_MS + 1200; u += 50) {
        more += feed(s.get(), garbage(200, u), u) == DM_SENSE_GARBAGE;
    }
    CHECK(more == 1, "again after DM_SENSE_RETRY_MS (%d)", more);

    // the real cases: 1 Mbaud display frames read at 115200 (Doom on a XIAO nRF52840),
    // 5 Mbaud read at 115200, and a 115200 console read at 1 and 5 Mbaud — each is garbage
    struct {
        bool frames;
        double tx, rx;
    } wrong[] = {{true, 1e6, 115200}, {true, 5e6, 115200}, {true, 5e6, 921600}, {false, 115200, 1e6},
                 {false, 115200, 5e6}, {false, 9600, 115200}};
    for (auto &w : wrong) {
        Bytes sent;
        for (int f = 0; f < 6; f++) {
            Bytes b = w.frames ? display_frame((uint16_t)f) : text("I (1234) app: temperature 23.5 C, all fine\r\n");
            sent.insert(sent.end(), b.begin(), b.end());
        }
        Bytes got = misread(sent, w.tx, w.rx, 2);
        dm_rxsense_init(s.get());
        ev = DM_SENSE_NONE;
        for (uint32_t u = 0; u <= 2000 && ev == DM_SENSE_NONE; u += 100) {
            ev = feed(s.get(), got, u);
        }
        CHECK(ev == DM_SENSE_GARBAGE, "%g read at %g: %zu bytes → %d", w.tx, w.rx, got.size(), (int)ev);
        // and at the right rate it is what it is
        Bytes right = misread(sent, w.tx, w.tx, 2);
        dm_rxsense_init(s.get());
        dm_sense_event_t ok = feed(s.get(), right, 0);
        ok = ok != DM_SENSE_NONE ? ok : feed(s.get(), right, 600);
        CHECK(ok == (w.frames ? DM_SENSE_DISPLAY : DM_SENSE_NONE), "%g at the right rate: %d", w.tx, (int)ok);
    }

    // a holdoff (an auto-baud that found the same rate: a binary protocol) keeps it quiet
    dm_rxsense_init(s.get());
    dm_rxsense_holdoff(s.get(), 0, 60000);
    more = 0;
    for (uint32_t u = 0; u < 30000; u += 50) {
        more += feed(s.get(), garbage(200, u), u) == DM_SENSE_GARBAGE;
    }
    CHECK(more == 0, "holdoff (%d)", more);

    // a few stray bytes (a reset glitch) say nothing
    dm_rxsense_init(s.get());
    CHECK(feed(s.get(), garbage(20, 1), 0) == DM_SENSE_NONE && feed(s.get(), garbage(20, 2), 700) == DM_SENSE_NONE,
          "too few bytes");

    // garbage mixed with valid packets (a noisy but working link) is not the wrong rate
    dm_rxsense_init(s.get());
    feed(s.get(), display_frame(1), 0);
    more = 0;
    for (uint32_t u = 50; u < 3000; u += 50) {
        Bytes b = garbage(100, u);
        Bytes f = display_frame((uint16_t)u);
        b.insert(b.end(), f.begin(), f.end());
        more += feed(s.get(), b, u) == DM_SENSE_GARBAGE;
    }
    CHECK(more == 0, "packets keep it from garbage (%d)", more);

    // the rate changed: the window starts over (its bytes were from the old rate)
    dm_rxsense_init(s.get());
    feed(s.get(), garbage(400, 3), 0);
    dm_rxsense_rate_changed(s.get());
    CHECK(feed(s.get(), text("hello at the new rate, a whole line\r\n"), 600) == DM_SENSE_NONE, "new rate");

    return check_summary();
}
