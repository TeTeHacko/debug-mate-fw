// Host tests: logic analyzer capture (dm_la) — triggers, pre-trigger block, completion.
#include <cstring>
#include <vector>

#include "check.h"
#include "dm_la.h"

static std::vector<uint8_t> block(size_t n, uint8_t fill) { return std::vector<uint8_t>(n, fill); }

// Armed while both lines sit low (a bus without pull-ups) after the last capture ended with them
// high: the edge trigger waits for a real edge instead of firing on the first sample.
static void test_stale_prev()
{
    static uint8_t mem[8 * 16];
    dm_la_t la;
    dm_la_init(&la, mem, sizeof mem, 16);
    uint8_t low[16] = {0}, edge[16] = {0};
    edge[5] = 0x3F; // SCL and SDA rise at sample 21
    dm_la_arm(&la, DM_LA_TRIG_EDGE);
    dm_la_feed(&la, low, 16);
    CHECK(la.state == DM_LA_ARMED, "no edge in a block of low lines (state %d)", (int)la.state);
    dm_la_feed(&la, low, 16);
    dm_la_feed(&la, edge, 16);
    CHECK(la.state == DM_LA_CAPTURING && la.trig == 16 * 4 + 21, "the real edge: state %d trig %zu", (int)la.state,
          la.trig);
}

int main()
{
    test_stale_prev();
    // find: samples packed 4 per byte, first in the top bits
    const uint8_t idle[2] = {0xFF, 0xFF};
    CHECK(dm_la_find(DM_LA_TRIG_EDGE, 3, idle, 2) == -1, "idle: no edge");
    const uint8_t e[2] = {0xFF, 0xF7}; // sample 6 = 01: SDA low, SCL high
    CHECK(dm_la_find(DM_LA_TRIG_EDGE, 3, e, 2) == 6, "edge at sample 6: %ld", dm_la_find(DM_LA_TRIG_EDGE, 3, e, 2));
    CHECK(dm_la_find(DM_LA_TRIG_START, 3, e, 2) == 6, "that is an I2C START too");
    const uint8_t sclfirst[1] = {0xE0}; // 11 10 00 00: SCL falls first, then SDA: not a START
    CHECK(dm_la_find(DM_LA_TRIG_EDGE, 3, sclfirst, 1) == 1 && dm_la_find(DM_LA_TRIG_START, 3, sclfirst, 1) == -1,
          "SCL first is an edge but no START");
    CHECK(dm_la_find(DM_LA_TRIG_NOW, 3, idle, 2) == 0, "now");

    // capture with a pre-trigger block: blocks of 8 bytes, 4 blocks of memory
    const size_t B = 8;
    std::vector<uint8_t> mem(4 * B + 3, 0xAA); // a size that is not a whole number of blocks
    dm_la_t la;
    dm_la_init(&la, mem.data(), mem.size(), B);
    CHECK(la.cap == 4 * B, "whole blocks: %zu", la.cap);
    dm_la_arm(&la, DM_LA_TRIG_EDGE);
    auto q = block(B, 0xFF);
    CHECK(!dm_la_feed(&la, q.data(), B) && la.state == DM_LA_ARMED, "idle block: armed");
    auto pre = block(B, 0xFF);
    pre[0] = 0xFE; // ...no: a change at sample 3 of this block → the trigger
    CHECK(!dm_la_feed(&la, pre.data(), B) && la.state == DM_LA_CAPTURING, "triggered");
    CHECK(la.trig == B * 4 + 3 && la.len == 2 * B, "pre-trigger block kept, trigger at %zu", la.trig);
    CHECK(mem[B] == 0xFE && mem[0] == 0xFF, "the block before, then the triggering one");
    auto x = block(B, 0x55);
    CHECK(!dm_la_feed(&la, x.data(), B), "third block");
    CHECK(dm_la_feed(&la, x.data(), B) && la.state == DM_LA_DONE && la.len == 4 * B, "full: done");
    CHECK(mem[4 * B] == 0xAA, "nothing written past the capture");
    CHECK(!dm_la_feed(&la, x.data(), B) && la.len == 4 * B, "done stays done");

    // trigger now: no pre-trigger, starts at sample 0 of the next block
    dm_la_arm(&la, DM_LA_TRIG_NOW);
    dm_la_feed(&la, q.data(), B);
    CHECK(la.state == DM_LA_CAPTURING && la.trig == 0 && la.len == B, "now");

    // the trigger in the very first block (no pre-trigger block yet)
    dm_la_arm(&la, DM_LA_TRIG_EDGE);
    la.prev = 3;
    dm_la_feed(&la, pre.data(), B);
    CHECK(la.state == DM_LA_CAPTURING && la.trig == 3 && la.len == B, "first block triggers: %zu", la.trig);

    // one block of memory: "now" captures it, a trigger (which keeps a block before) refuses
    dm_la_t small;
    std::vector<uint8_t> m1(B);
    dm_la_init(&small, m1.data(), B, B);
    dm_la_arm(&small, DM_LA_TRIG_EDGE);
    CHECK(small.state == DM_LA_IDLE, "a trigger needs two blocks");
    dm_la_arm(&small, DM_LA_TRIG_NOW);
    CHECK(small.state == DM_LA_ARMED && dm_la_feed(&small, q.data(), B) && small.len == B, "now: one block, done");
    // columns for drawing: 16 samples, pin 1 toggles in the second half, pin 2 stays high
    const uint8_t pk[4] = {0xFF, 0xFF, 0xEE, 0xEE}; // samples 8..15: 11 10 11 10 …
    uint8_t col[4];
    dm_la_columns(pk, 0, 16, 4, col);
    CHECK(col[0] == (1 | 4) && col[1] == (1 | 4) && col[2] == (1 | 2 | 4) && col[3] == (1 | 2 | 4),
          "columns: %x %x %x %x", col[0], col[1], col[2], col[3]);
    dm_la_columns(pk, 8, 2, 4, col); // fewer samples than columns: each column at least one sample
    CHECK(col[0] == (1 | 4) && col[3] == (2 | 4), "zoomed in: %x %x", col[0], col[3]);
    return check_summary();
}
