// dm_uartrx: 8N1 decoded from the sniffer's 4 MS/s two-line samples.
#include <string>
#include <vector>

#include "check.h"
#include "dm_uartrx.h"

// Samples of one line (the other held high), 4 per byte, first in the top bits.
struct Line {
    int bit;
    std::vector<uint8_t> s;
    void level(int v, double n)
    {
        for (int i = 0; i < (int)(n + 0.5); i++) s.push_back((uint8_t)(v ? 3 : (3 & ~(1 << bit))));
    }
    void text(const std::string &t, double spb)
    {
        for (unsigned char c : t) {
            level(0, spb);
            for (int b = 0; b < 8; b++) level((c >> b) & 1, spb);
            level(1, spb);
        }
    }
    std::vector<uint8_t> pack() const
    {
        std::vector<uint8_t> out;
        for (size_t i = 0; i + 3 < s.size(); i += 4)
            out.push_back((uint8_t)(s[i] << 6 | s[i + 1] << 4 | s[i + 2] << 2 | s[i + 3]));
        return out;
    }
};

static void emit(const char *line, void *ctx) { static_cast<std::vector<std::string> *>(ctx)->push_back(line); }

static std::string run(const Line &l, int line_bit, size_t chunk = 4096)
{
    dm_uartrx_t u;
    dm_uartrx_init(&u, 4000000, 115200, line_bit);
    std::vector<std::string> got;
    auto b = l.pack();
    for (size_t i = 0; i < b.size(); i += chunk) dm_uartrx_feed(&u, b.data() + i, std::min(chunk, b.size() - i), emit, &got);
    std::string all;
    for (auto &g : got) all += g + ";";
    return all;
}

int main()
{
    const double spb = 4e6 / 115200;
    // an ESP32-S3 board's boot (chytra-budka): ROM banner, then its FW-ID line on D6 (bit 0)
    Line d6{0, {}};
    d6.level(1, 400);
    d6.text("ESP-ROM:esp32s3-20210327\r\n", spb);
    d6.level(1, 2000);
    d6.text("FW-ID: chytra-budka v1.42.0 rev4\r\n", spb);
    d6.level(1, 400);
    for (size_t chunk : {1u, 13u, 4096u})
        CHECK(run(d6, 0, chunk) == "ESP-ROM:esp32s3-20210327;FW-ID: chytra-budka v1.42.0 rev4;", "chunk %zu: '%s'", chunk,
              run(d6, 0, chunk).c_str());
    CHECK(run(d6, 1) == "", "the other line is idle");

    // its real boot: the ROM text, D6 then held low for a while (its pin not a UART any
    // more: the fall decodes as a broken character), and the FW-ID line sent right after the pin
    // rises again — the break separates the lines, the FW-ID is not lost
    Line boot{0, {}};
    boot.level(1, 400);
    boot.text("entry 0x403c8924\r\n", spb);
    boot.level(1, 1000);
    boot.level(0, 40000); // 10 ms low
    boot.level(1, 3);     // the UART driver takes the pin: idle high only a moment
    boot.text("FW-ID: chytra-budka v0.19.20-31-g6689060 rev3.2\r\n", spb);
    boot.level(1, 400);
    CHECK(run(boot, 0) == "entry 0x403c8924;FW-ID: chytra-budka v0.19.20-31-g6689060 rev3.2;", "after a break: '%s'",
          run(boot, 0).c_str());

    // a spike right before the first line (shorter than half a bit: a false start) and a broken
    // character before it (noise before a line starts): the ROM banner that follows is kept
    Line glitch{0, {}};
    glitch.level(1, 2000);
    glitch.level(0, 8);
    glitch.level(1, 40);
    glitch.text("\x01", spb);
    glitch.level(1, 40);
    glitch.text("ESP-ROM:esp32s3-20210327\r\n", spb);
    glitch.level(1, 400);
    CHECK(run(glitch, 0) == "ESP-ROM:esp32s3-20210327;", "after a glitch: '%s'", run(glitch, 0).c_str());

    // the same on D7 (bit 1), a slightly fast sender (+2 %)
    Line d7{1, {}};
    d7.level(1, 100);
    d7.text("FW-ID: x 1\n", spb * 0.98);
    d7.level(1, 100);
    CHECK(run(d7, 1) == "FW-ID: x 1;", "D7, +2 %%: '%s'", run(d7, 1).c_str());

    // an I2C clock on the line (100 kHz: 20 samples low / 20 high) is garbage, then a pause, then a
    // real line still comes through
    Line i2c{0, {}};
    i2c.level(1, 100);
    for (int k = 0; k < 300; k++) {
        i2c.level(0, 20);
        i2c.level(1, 20);
    }
    i2c.text("\n", spb); // even a newline right after the garbage does not pass it on
    i2c.level(1, 1000);
    i2c.text("FW-ID: after i2c\n", spb);
    CHECK(run(i2c, 0) == "FW-ID: after i2c;", "garbage dropped: '%s'", run(i2c, 0).c_str());

    // too short / non-printable lines are not passed on
    Line junk{0, {}};
    junk.level(1, 100);
    junk.text("ok\n", spb);
    junk.text("a\x01" "bcdefg\n", spb);
    CHECK(run(junk, 0) == "", "short and binary lines dropped: '%s'", run(junk, 0).c_str());

    // a capture gap inside a line drops that line
    {
        dm_uartrx_t u;
        dm_uartrx_init(&u, 4000000, 115200, 0);
        std::vector<std::string> got;
        auto b = d6.pack();
        size_t cut = b.size() / 4;
        dm_uartrx_feed(&u, b.data(), cut, emit, &got);
        dm_uartrx_gap(&u);
        dm_uartrx_feed(&u, b.data() + cut + 50, b.size() - cut - 50, emit, &got);
        CHECK(got.size() == 1 && got[0] == "FW-ID: chytra-budka v1.42.0 rev4", "%zu lines", got.size());
    }
    // a gap while the line is idle (every DMA block ends with one) loses nothing
    {
        dm_uartrx_t u;
        dm_uartrx_init(&u, 4000000, 115200, 0);
        std::vector<std::string> got;
        auto b = d6.pack();
        size_t idle_at = 50; // inside the leading 400 idle samples
        dm_uartrx_feed(&u, b.data(), idle_at, emit, &got);
        dm_uartrx_gap(&u);
        dm_uartrx_feed(&u, b.data() + idle_at, b.size() - idle_at, emit, &got);
        CHECK(got.size() == 2, "idle gap: %zu lines", got.size());
    }
    return check_summary();
}
