// Host tests: UART scrollback and auto-baud.
#include <cstdint>
#include <cstring>
#include <string>
#include <vector>

#include "check.h"
#include "dm_uartlog.h"

static std::string text(const dm_sb_line_t *l) { return l ? std::string(l->text, l->len) : std::string("<null>"); }

static void feed(dm_sb_t *sb, const char *s, uint32_t t) { dm_sb_feed(sb, (const uint8_t *)s, strlen(s), t); }

static void test_lines()
{
    static dm_sb_line_t slots[8];
    dm_sb_t sb;
    dm_sb_init(&sb, slots, 8);
    CHECK(dm_sb_get(&sb, 0, nullptr) == nullptr, "empty");
    feed(&sb, "boot\r\nhel", 100);
    feed(&sb, "lo\tw\x01rld\r\n\n", 250);
    uint32_t seq;
    CHECK(sb.count == 3, "3 lines incl. the empty one: %u", sb.count);
    CHECK(text(dm_sb_get(&sb, 0, &seq)) == "" && seq == 2, "empty line newest");
    const dm_sb_line_t *l = dm_sb_get(&sb, 1, &seq);
    CHECK(text(l) == "hello w.rld" && l->t_ms == 100 && seq == 1, "'%s' t=%u: CR dropped, tab, ctrl→'.', time of the first char",
          text(l).c_str(), l ? l->t_ms : 0);
    CHECK(text(dm_sb_get(&sb, 2, nullptr)) == "boot" && dm_sb_get(&sb, 3, nullptr) == nullptr, "oldest / out of range");
    // An open (partial) line is visible and keeps its start time.
    feed(&sb, "prompt> ", 400);
    feed(&sb, "x", 900);
    l = dm_sb_get(&sb, 0, nullptr);
    CHECK(text(l) == "prompt> x" && l->t_ms == 400 && sb.open, "open line");
    // A new line after '\n' takes the time of its first character, not of the newline.
    feed(&sb, "\n", 1000);
    feed(&sb, "next", 1500);
    CHECK(dm_sb_get(&sb, 0, nullptr)->t_ms == 1500, "start time");
}

static void test_wrap_and_ring()
{
    static dm_sb_line_t slots[4];
    dm_sb_t sb;
    dm_sb_init(&sb, slots, 4);
    std::string longl(DM_SB_LINE_MAX + 10, 'a');
    longl += "\n";
    feed(&sb, longl.c_str(), 5);
    CHECK(sb.count == 2, "long line split: %u", sb.count);
    CHECK(dm_sb_get(&sb, 1, nullptr)->len == DM_SB_LINE_MAX && dm_sb_get(&sb, 0, nullptr)->len == 10 &&
              (dm_sb_get(&sb, 0, nullptr)->flags & DM_SB_F_CONT) && !(dm_sb_get(&sb, 1, nullptr)->flags & DM_SB_F_CONT),
          "continuation flag");
    // Exactly DM_SB_LINE_MAX chars then newline: no empty continuation slot.
    std::string exact(DM_SB_LINE_MAX, 'b');
    exact += "\n";
    dm_sb_clear(&sb);
    feed(&sb, exact.c_str(), 1);
    CHECK(sb.count == 1, "exact-length line is one slot: %u", sb.count);

    dm_sb_clear(&sb);
    for (int i = 0; i < 10; i++) {
        std::string s = "line" + std::to_string(i) + "\n";
        feed(&sb, s.c_str(), (uint32_t)i);
    }
    uint32_t seq;
    CHECK(sb.count == 4 && text(dm_sb_get(&sb, 0, &seq)) == "line9" && seq == 9, "ring newest");
    CHECK(text(dm_sb_get(&sb, 3, &seq)) == "line6" && seq == 6 && dm_sb_get(&sb, 4, nullptr) == nullptr,
          "ring oldest kept");
    dm_sb_t z;
    dm_sb_init(&z, nullptr, 0);
    feed(&z, "x\n", 0);
    CHECK(z.count == 0, "zero capacity is inert");
}

// Synthesize the RX line of 8N1 text at `baud` as RMT would see it: run lengths in ticks of
// res_hz, the idle gap between lines as one long pulse, optional ±1 tick jitter and glitches.
static std::vector<uint32_t> uart_pulses(const char *text, double baud, uint32_t res_hz, bool jitter, bool glitch)
{
    std::vector<int> bits;
    for (const char *c = text; *c; c++) {
        bits.push_back(0); // start
        for (int b = 0; b < 8; b++) {
            bits.push_back(((unsigned char)*c >> b) & 1);
        }
        bits.push_back(1); // stop
    }
    std::vector<uint32_t> out;
    double bit_ticks = res_hz / baud, t = 0, last_edge = 0;
    unsigned rnd = 12345;
    for (size_t i = 1; i <= bits.size(); i++) {
        t += bit_ticks;
        if (i == bits.size() || bits[i] != bits[i - 1]) {
            double d = t - last_edge;
            if (jitter) {
                rnd = rnd * 1103515245u + 12345u;
                d += (int)((rnd >> 16) % 3) - 1;
            }
            out.push_back((uint32_t)(d + 0.5));
            last_edge = t;
        }
        if (glitch && i % 97 == 0) {
            out.push_back(2);
        }
    }
    out.push_back(res_hz / 1000); // idle gap (1 ms)
    return out;
}

static void test_autobaud()
{
    const uint32_t res = 40000000; // RMT RX at 40 MHz
    const char *line = "baud 115200 line 17 The quick brown fox jumps over the lazy dog\r\n";
    const uint32_t rates[] = {1200,   2400,   9600,    19200,   57600,   115200,  230400,
                              460800, 921600, 1000000, 2000000, 3000000, 4000000, 5000000};
    for (uint32_t r : rates) {
        for (int mode = 0; mode < 3; mode++) {
            auto p = uart_pulses(line, r, res, mode >= 1, mode == 2);
            uint32_t u16;
            uint32_t est = dm_autobaud_from_pulses(p.data(), p.size(), res, &u16);
            CHECK(dm_autobaud_snap(est) == r, "%u mode %d → %u (unit %u/16, %zu pulses)", r, mode, est, u16, p.size());
            CHECK(est > r * 99 / 100 && est < r * 101 / 100, "%u mode %d accurate within 1 %%: %u", r, mode, est);
        }
    }
    // nRF52 "921600" really runs at ~941 kBd: still snaps to 921600.
    auto nrf = uart_pulses(line, 941176, res, true, false);
    CHECK(dm_autobaud_snap(dm_autobaud_from_pulses(nrf.data(), nrf.size(), res, nullptr)) == 921600, "nRF 921600");
    // Text without any single-bit pulse ('U' = 0x55 is all single bits; '\0' only start + 8 zeros).
    auto zeros = uart_pulses("\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0\xF0", 9600,
                             res, false, false);
    uint32_t e = dm_autobaud_from_pulses(zeros.data(), zeros.size(), res, nullptr);
    // 0xF0 8N1 = start+4 zeros (5 bits low), 4 ones + stop (5 bits high): every pulse is 5 bits → 1920
    // is indistinguishable from 9600 on this data; must at least not claim garbage between rates.
    CHECK(e == 0 || dm_autobaud_snap(e) == 1920 || dm_autobaud_snap(e) == 0, "ambiguous data: %u", e);
    std::vector<uint32_t> few(DM_AUTOBAUD_MIN_EDGES - 1, 347);
    CHECK(dm_autobaud_from_pulses(few.data(), few.size(), res, nullptr) == 0, "too few pulses");
    CHECK(dm_autobaud_from_pulses(nullptr, 0, res, nullptr) == 0, "none");
    std::vector<uint32_t> idle(100, res); // only long gaps (> 10 bits of anything plausible)
    CHECK(dm_autobaud_from_pulses(idle.data(), idle.size(), res, nullptr) == 0 ||
              dm_autobaud_snap(dm_autobaud_from_pulses(idle.data(), idle.size(), res, nullptr)) == 0,
          "idle only → no rate");

    CHECK(dm_autobaud_snap(115200 * 105 / 100) == 115200, "+5 %%");
    CHECK(dm_autobaud_snap(100000) == 0, "between rates → 0 (%u)", dm_autobaud_snap(100000));
    CHECK(dm_autobaud_snap(0) == 0 && dm_autobaud_snap(10000000) == 0, "out of range");
}

static void test_complete_cursor()
{
    dm_sb_line_t slots[3];
    dm_sb_t sb;
    dm_sb_init(&sb, slots, 3);
    const uint8_t partial[] = "FW-ID: test";
    dm_sb_feed(&sb, partial, sizeof partial - 1, 0);
    uint32_t seq;
    CHECK(!dm_sb_next_complete(&sb, -1, 2000, &seq), "open line is not scanned");
    const uint8_t tail[] = " v1\n";
    dm_sb_feed(&sb, tail, sizeof tail - 1, 1);
    const auto *line = dm_sb_next_complete(&sb, -1, 2000, &seq);
    CHECK(line && seq == 0 && std::string(line->text, line->len) == "FW-ID: test v1",
          "completion is visible immediately");
    const uint8_t burst[] = "one\ntwo\nthree\npartial";
    dm_sb_feed(&sb, burst, sizeof burst - 1, 2);
    CHECK(dm_sb_next_complete(&sb, 0, 2000, &seq) && seq == 2, "resume from oldest available");
    CHECK(dm_sb_next_complete(&sb, 0, 1, &seq) && seq == 3, "limit counts complete lines");
    CHECK(!dm_sb_next_complete(&sb, 3, 2000, &seq), "no repeated line");
}

int main()
{
    test_complete_cursor();
    test_lines();
    test_wrap_and_ring();
    test_autobaud();
    return check_summary();
}
