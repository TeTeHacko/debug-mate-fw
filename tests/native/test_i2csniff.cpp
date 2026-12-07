// Host tests: passive I2C decoder (dm_i2csniff) fed with bus events as the edge ISR sees them.
#include <algorithm>
#include <cstring>
#include <string>
#include <vector>

#include "check.h"
#include "dm_i2csniff.h"

static dm_i2csniff_t s;
static std::vector<std::string> lines;

static void byte(uint8_t v, bool ack)
{
    for (int i = 7; i >= 0; i--) dm_i2csniff_bit(&s, (v >> i) & 1);
    dm_i2csniff_bit(&s, !ack);
}

// The SCL rise that precedes a STOP / repeated START samples a stray bit; the decoder drops it.
static void stop()
{
    dm_i2csniff_bit(&s, false);
    char out[DM_I2CSNIFF_LINE + 8];
    if (dm_i2csniff_stop(&s, out, sizeof out)) lines.push_back(out);
}

static void rstart()
{
    dm_i2csniff_bit(&s, true);
    char out[DM_I2CSNIFF_LINE + 8];
    if (dm_i2csniff_start(&s, out, sizeof out)) lines.push_back(out);
}

static void start()
{
    char out[DM_I2CSNIFF_LINE + 8];
    if (dm_i2csniff_start(&s, out, sizeof out)) lines.push_back(out);
}

// ── sampled bus: build SCL/SDA waveforms at N samples per half clock, pack 4 per byte ──
struct Wave {
    std::vector<uint8_t> smp; // bit1 SDA, bit0 SCL
    int q = 5;                // samples per quarter period (4 MS/s, 100 kHz: 10)
    bool scl = true, sda = true;
    void hold(int n) { for (int i = 0; i < n; i++) smp.push_back((uint8_t)((sda << 1) | scl)); }
    void start() { sda = false; hold(q); scl = false; hold(q); }
    void bit(bool v) { sda = v; hold(q); scl = true; hold(2 * q); scl = false; hold(q); }
    void byte(uint8_t v, bool ack) { for (int i = 7; i >= 0; i--) bit((v >> i) & 1); bit(!ack); }
    void stop() { sda = false; hold(q); scl = true; hold(q); sda = true; hold(4 * q); }
    void rstart() { sda = true; hold(q); scl = true; hold(q); sda = false; hold(q); scl = false; hold(q); }
    std::vector<uint8_t> pack() const
    {
        std::vector<uint8_t> out;
        for (size_t i = 0; i < smp.size(); i += 4) {
            uint8_t b = 0;
            for (size_t k = 0; k < 4; k++) b = (uint8_t)(b << 2 | (i + k < smp.size() ? smp[i + k] : 3));
            out.push_back(b);
        }
        return out;
    }
};

static void emit(const char *line, void *ctx) { static_cast<std::vector<std::string> *>(ctx)->push_back(line); }

static void test_sampled()
{
    Wave w;
    w.hold(40);
    for (uint8_t a = 0x40; a < 0x43; a++) { // a scan: probes back to back
        w.start();
        w.byte((uint8_t)(a << 1), a == 0x41);
        w.stop();
    }
    w.start(); // register read with a repeated START
    w.byte(0x76 << 1, true);
    w.byte(0xD0, true);
    w.rstart();
    w.byte(0x76 << 1 | 1, true);
    w.byte(0x60, false);
    w.stop();
    w.hold(400);
    auto bytes = w.pack();
    // fed in odd chunk sizes (DMA buffers end anywhere)
    for (size_t chunk : {1u, 7u, 64u, 4096u}) {
        dm_i2csniff_t z;
        dm_i2csniff_init(&z);
        std::vector<std::string> got;
        for (size_t i = 0; i < bytes.size(); i += chunk)
            dm_i2csniff_feed(&z, bytes.data() + i, std::min(chunk, bytes.size() - i), emit, &got);
        std::string all;
        for (auto &l : got) all += l + ";";
        CHECK(all == "0x40 W NACK;0x41 W;0x42 W NACK;0x76 W D0 | R 60;", "chunk %zu: %s", chunk, all.c_str());
    }
    // a capture gap in the middle of the register read: that transaction is dropped, the rest kept
    {
        dm_i2csniff_t z;
        dm_i2csniff_init(&z);
        std::vector<std::string> got;
        size_t cut = bytes.size() * 3 / 4; // inside the last transaction
        dm_i2csniff_feed(&z, bytes.data(), cut, emit, &got);
        CHECK(dm_i2csniff_gap(&z), "a transaction was in flight");
        dm_i2csniff_feed(&z, bytes.data() + cut + 3, bytes.size() - cut - 3, emit, &got);
        std::string all;
        for (auto &l : got) all += l + ";";
        CHECK(all == "0x40 W NACK;0x41 W;0x42 W NACK;", "dropped, not garbage: %s", all.c_str());
    }
}

// The lines the other way round (the target's SDA on the Mate's SCL input): the decoder sees no
// sense, the edge count says so; the right way round it says OK.
static void test_lines()
{
    Wave w;
    w.hold(40);
    for (int k = 0; k < 6; k++) {
        w.start();
        w.byte(0x77 << 1, true);
        w.byte(0xF7, true);
        w.rstart();
        w.byte(0x77 << 1 | 1, true);
        for (uint8_t v : {0x55, 0xAA, 0x00, 0xFF, 0x48, 0x8F}) w.byte(v, v != 0x8F);
        w.stop();
        w.hold(40);
    }
    auto bytes = w.pack();
    auto swap = [](uint8_t b) { return (uint8_t)(((b & 0x55) << 1) | ((b & 0xAA) >> 1)); };
    std::vector<uint8_t> crossed;
    for (uint8_t b : bytes) crossed.push_back(swap(b));
    dm_i2csniff_t z;
    dm_i2csniff_init(&z);
    CHECK(dm_i2csniff_lines(&z) == DM_LINES_UNKNOWN, "no traffic yet");
    dm_i2csniff_feed(&z, bytes.data(), bytes.size(), nullptr, nullptr);
    CHECK(dm_i2csniff_lines(&z) == DM_LINES_OK, "right way round (%u / %u edges)", (unsigned)z.edges[0],
          (unsigned)z.edges[1]);
    CHECK(z.edges[0] == 0 && z.edges[1] == 0, "decided: counts start over");
    dm_i2csniff_init(&z);
    dm_i2csniff_feed(&z, crossed.data(), crossed.size(), nullptr, nullptr);
    CHECK(dm_i2csniff_lines(&z) == DM_LINES_SWAPPED, "crossed (%u / %u edges)", (unsigned)z.edges[0],
          (unsigned)z.edges[1]);
    // lines held low for minutes (a board driving its pins) with a capture gap after every block:
    // the gaps are no edges, and the crossed traffic that follows is still recognized
    dm_i2csniff_init(&z);
    std::vector<uint8_t> low(4096, 0x00);
    for (int k = 0; k < 20000; k++) {
        dm_i2csniff_gap(&z);
        dm_i2csniff_feed(&z, low.data(), low.size(), nullptr, nullptr);
    }
    CHECK(z.edges[0] + z.edges[1] < 300, "gaps counted as edges: %u / %u", (unsigned)z.edges[0], (unsigned)z.edges[1]);
    // even with an ambiguous history (noise on both lines), new crossed traffic wins
    z.edges[0] = z.edges[1] = 40000;
    bool found = false;
    for (int k = 0; k < 8 && !found; k++) {
        found = dm_i2csniff_lines(&z) == DM_LINES_SWAPPED;
        dm_i2csniff_gap(&z);
        dm_i2csniff_feed(&z, crossed.data(), crossed.size(), nullptr, nullptr);
    }
    CHECK(found, "swapped found after a noisy history");

    // a board booting: its ROM text as a UART on pin 1 (pin 2 idle high) — thousands of edges on one
    // line only are no clock; the crossed bus that follows still decides
    {
        std::vector<uint8_t> uart;
        std::vector<uint8_t> smp;
        for (int ch = 0; ch < 400; ch++)
            for (int bit = 0; bit < 10; bit++)
                for (int k = 0; k < 35; k++) smp.push_back((uint8_t)(2 | ((ch * 7 + bit) % 3 == 0 ? 0 : 1)));
        for (size_t i = 0; i + 3 < smp.size(); i += 4)
            uart.push_back((uint8_t)(smp[i] << 6 | smp[i + 1] << 4 | smp[i + 2] << 2 | smp[i + 3]));
        dm_i2csniff_init(&z);
        dm_i2csniff_feed(&z, uart.data(), uart.size(), nullptr, nullptr);
        CHECK(dm_i2csniff_lines(&z) == DM_LINES_UNKNOWN && z.edges[0] == 0,
              "a UART on one pin is no clock (%u edges counted)", (unsigned)z.edges[0]);
        dm_i2csniff_feed(&z, crossed.data(), crossed.size(), nullptr, nullptr);
        CHECK(dm_i2csniff_lines(&z) == DM_LINES_SWAPPED, "then the crossed bus decides");
    }

    // a single short transaction is not enough to tell
    dm_i2csniff_init(&z);
    dm_i2csniff_feed(&z, crossed.data(), 40, nullptr, nullptr);
    CHECK(dm_i2csniff_lines(&z) == DM_LINES_UNKNOWN, "too few edges");
}

int main()
{
    test_lines();
    dm_i2csniff_init(&s);

    // SHT4x: write FD, STOP; later a read of 6 bytes (the master NACKs the last one)
    start();
    byte(0x44 << 1, true);
    byte(0xFD, true);
    stop();
    start();
    byte(0x44 << 1 | 1, true);
    const uint8_t r[6] = {0x66, 0x66, 0x93, 0x80, 0x00, 0xA2};
    for (int i = 0; i < 6; i++) byte(r[i], i < 5);
    stop();
    CHECK(lines.size() == 2 && lines[0] == "0x44 W FD" && lines[1] == "0x44 R 66 66 93 80 00 A2", "'%s' / '%s'",
          lines.size() > 0 ? lines[0].c_str() : "", lines.size() > 1 ? lines[1].c_str() : "");

    // register read: write reg, repeated START, read
    lines.clear();
    start();
    byte(0x76 << 1, true);
    byte(0xD0, true);
    rstart();
    byte(0x76 << 1 | 1, true);
    byte(0x60, false);
    stop();
    CHECK(lines.size() == 1 && lines[0] == "0x76 W D0 | R 60", "'%s'", lines.empty() ? "" : lines[0].c_str());

    // a probe of an empty address; a refused data byte
    lines.clear();
    start();
    byte(0x38 << 1, false);
    dm_i2csniff_bit(&s, true); // the bus may keep clocking after a NACK: ignored
    stop();
    start();
    byte(0x50 << 1, true);
    byte(0xF4, false);
    stop();
    CHECK(lines.size() == 2 && lines[0] == "0x38 W NACK" && lines[1] == "0x50 W F4!", "'%s' / '%s'",
          lines.size() > 0 ? lines[0].c_str() : "", lines.size() > 1 ? lines[1].c_str() : "");

    // a STOP with nothing before it (noise, a half-seen transaction) emits nothing
    lines.clear();
    stop();
    CHECK(lines.empty(), "lone STOP");

    // a long transfer is cut with " ..."
    start();
    byte(0x3C << 1, true);
    for (int i = 0; i < 80; i++) byte((uint8_t)i, true);
    stop();
    CHECK(lines.size() == 1 && lines[0].size() < DM_I2CSNIFF_LINE + 8 &&
              lines[0].compare(lines[0].size() - 4, 4, " ...") == 0 && lines[0].rfind("0x3C W 00 01", 0) == 0,
          "'%s'", lines.empty() ? "" : lines[0].c_str());

    // Edge-tolerant (interrupt sampling): a START not seen, a STOP merged into the next START.
    dm_i2csniff_init(&s);
    s.edge_tolerant = true;
    lines.clear();
    byte(0x68 << 1, false); // no START seen: the clocks begin the transaction
    dm_i2csniff_bit(&s, false);
    start();                // STOP + START seen as one START
    byte(0x69 << 1, false);
    stop();
    byte(0x76 << 1, true);  // register read with a repeated START: two lines
    byte(0xD0, true);
    rstart();
    byte(0x76 << 1 | 1, true);
    byte(0x60, false);
    stop();
    CHECK(lines.size() == 4 && lines[0] == "0x68 W NACK" && lines[1] == "0x69 W NACK" && lines[2] == "0x76 W D0" &&
              lines[3] == "0x76 R 60",
          "%zu: %s | %s | %s | %s", lines.size(), lines.size() > 0 ? lines[0].c_str() : "",
          lines.size() > 1 ? lines[1].c_str() : "", lines.size() > 2 ? lines[2].c_str() : "",
          lines.size() > 3 ? lines[3].c_str() : "");

    test_sampled();
    return check_summary();
}
