// Host tests: the menu's PC status line (dm_pcbar) — which activity a request is, how long it
// shows, the SWD throughput and the pictograms' text.
#include <cstring>
#include <string>

#include "check.h"
#include "dm_pcbar.h"
#include "dm_remote.h"

static const dm_pcbar_style_t ST = {
    "U", "S", "G",
    {"poll", "scr", "log", "type", "set", "bus", "la", "board", "ota", "crash"},
    0x00FF00, 0x0000FE, 0xACE62F,
    {1, 2, 3, 4, 5, 6, 7, 8, 9, 10},
};

static std::string text(const dm_pcbar_t &s, size_t cap = 256)
{
    char out[256];
    size_t n = dm_pcbar_text(&s, &ST, out, cap);
    CHECK(n == std::strlen(out), "returned length %zu vs %zu", n, std::strlen(out));
    return out;
}

int main()
{
    // what each request is about
    struct {
        uint8_t req;
        uint16_t w;
        dm_pcact_kind_t act;
    } cls[] = {
        {DM_REQ_GET_STATUS, 0, DM_PCACT_POLL},     {DM_REQ_GET_VERSION, 0, DM_PCACT_POLL},
        {DM_REQ_CHART, 3, DM_PCACT_POLL},          {DM_REQ_PORT_LIVE, 0, DM_PCACT_POLL},
        {DM_REQ_DIAG, 0, DM_PCACT_POLL},           {DM_REQ_HEAP, 0, DM_PCACT_POLL},
        {DM_REQ_SCREENSHOT, 1, DM_PCACT_SCREEN},   {DM_REQ_SCREEN_READ, 0, DM_PCACT_SCREEN},
        {DM_REQ_INPUT, 2, DM_PCACT_SCREEN},        {DM_REQ_SET_VIEW, 3, DM_PCACT_SCREEN},
        {DM_REQ_LOG, 0, DM_PCACT_LOG},             {DM_REQ_GET_MONITOR, 0, DM_PCACT_LOG},
        {DM_REQ_UART_TX, 0, DM_PCACT_TYPE},        {DM_REQ_SET_BAUD, 0xC200, DM_PCACT_SET},
        {DM_REQ_SET_TARGET, 1, DM_PCACT_SET},      {DM_REQ_RESET_STATS, 0, DM_PCACT_SET},
        {DM_REQ_PORT, 0xFFFF, DM_PCACT_POLL},      {DM_REQ_PORT, 1, DM_PCACT_SET},
        {DM_REQ_PULLUP, 0xFFFF, DM_PCACT_POLL},    {DM_REQ_PULLUP, 1, DM_PCACT_SET},
        {DM_REQ_PREFS, 0xFFFF, DM_PCACT_POLL},     {DM_REQ_PREFS, 0x010A, DM_PCACT_SET},
        {DM_REQ_BACKLIGHT, 0, DM_PCACT_POLL},      {DM_REQ_BACKLIGHT, 80, DM_PCACT_SET},
        {DM_REQ_AUTOBAUD, 0, DM_PCACT_POLL},       {DM_REQ_AUTOBAUD, 1, DM_PCACT_SET},
        {DM_REQ_I2C, 0, DM_PCACT_BUS},             {DM_REQ_I2C_RESULT, 0, DM_PCACT_BUS},
        {DM_REQ_EMU, 0, DM_PCACT_BUS},             {DM_REQ_IO_OUT, 1, DM_PCACT_BUS},
        {DM_REQ_LA, 1, DM_PCACT_LA},               {DM_REQ_LA_READ, 0, DM_PCACT_LA},
        {DM_REQ_TARGET, 1, DM_PCACT_BOARD},        {DM_REQ_PINS, 0, DM_PCACT_BOARD},
        // the summaries every status poll reads (the Web UI lit them for good)
        {DM_REQ_TARGET, 0, DM_PCACT_POLL},         {DM_REQ_COREDUMP, 0, DM_PCACT_POLL},
        {DM_REQ_COREDUMP, 1, DM_PCACT_CRASH},      {DM_REQ_COREDUMP, 2, DM_PCACT_CRASH},
        {DM_REQ_OTA, 0, DM_PCACT_OTA},
        {DM_REQ_COREDUMP_READ, 0, DM_PCACT_CRASH}, {DM_REQ_STREAM, 1, DM_PCACT_NONE},
        {0xEE, 0, DM_PCACT_POLL},
    };
    for (auto &c : cls) {
        dm_pcact_kind_t a = dm_pcact_classify(c.req, c.w);
        CHECK(a == c.act, "request 0x%02x w %u: %d, want %d", c.req, c.w, (int)a, (int)c.act);
    }

    // shown for 3 s after its last request
    dm_pcact_t pa;
    dm_pcact_init(&pa);
    CHECK(dm_pcact_recent(&pa, 0) == 0, "nothing seen (at t 0 too)");
    dm_pcact_note(&pa, DM_PCACT_LOG, 1000);
    dm_pcact_note(&pa, DM_PCACT_SCREEN, 2500);
    dm_pcact_note(&pa, DM_PCACT_NONE, 2500); // ignored
    CHECK(dm_pcact_recent(&pa, 3999) == ((1u << DM_PCACT_LOG) | (1u << DM_PCACT_SCREEN)), "both");
    CHECK(dm_pcact_recent(&pa, 4000) == (1u << DM_PCACT_SCREEN), "the log gone after 3 s");
    CHECK(dm_pcact_recent(&pa, 5500) == 0, "all gone");
    dm_pcact_note(&pa, DM_PCACT_POLL, 0xFFFFFF00u); // the clock wrapping
    CHECK(dm_pcact_recent(&pa, 0x00000100u) == (1u << DM_PCACT_POLL), "wrap");

    // throughput: a window of a second, then the bytes per second of it
    dm_rate_t r;
    dm_rate_init(&r);
    CHECK(dm_rate_step(&r, 1000, 0) == 0, "first sample");
    CHECK(dm_rate_step(&r, 1500, 70000) == 0, "half a window: nothing yet");
    CHECK(dm_rate_step(&r, 2000, 140000) == 140000, "140 kB in 1 s: %u", r.bps);
    CHECK(dm_rate_step(&r, 2600, 150000) == 140000, "kept until the next window ends");
    CHECK(dm_rate_step(&r, 3250, 150000) == 8000, "10 kB in 1.25 s: %u", r.bps);
    CHECK(dm_rate_step(&r, 4300, 150000) == 0, "idle: %u", r.bps);
    dm_rate_init(&r);
    dm_rate_step(&r, 0xFFFFFF00u, 0xFFFF0000u);
    CHECK(dm_rate_step(&r, 0x00000300u, 0x00010000u) == 131072 * 1000 / 1024, "wrap: %u", r.bps);

    // the line
    dm_pcbar_t s = {false, 0, -1, false, false, 0};
    CHECK(text(s).empty(), "nothing: '%s'", text(s).c_str());
    s.cdc_open = s.stream = s.swd = true;
    s.acts = (1u << DM_PCACT_POLL) | (1u << DM_PCACT_LOG) | (1u << DM_PCACT_BUS);
    CHECK(text(s) == "#00ff00 U#  #000001 poll#  #000003 log#  #000006 bus#  #0000fe S#  #ace62f G#",
          "fixed order: '%s'", text(s).c_str());
    s.swd_bps = 1023;
    CHECK(text(s).find(" G#") != std::string::npos, "below 1 KiB/s no number: '%s'", text(s).c_str());
    s.swd_bps = 140 * 1024 + 500;
    CHECK(text(s).find("#ace62f G 140 KiB/s#") != std::string::npos, "throughput: '%s'", text(s).c_str());
    // an update shows its progress, also between its requests
    s.ota_percent = 47;
    CHECK(text(s).find("#000009 ota 47 %#") != std::string::npos, "update: '%s'", text(s).c_str());
    s.ota_percent = 130;
    CHECK(text(s).find("ota 100 %#") != std::string::npos, "clamped: '%s'", text(s).c_str());
    s.ota_percent = -1;
    s.acts = 1u << DM_PCACT_OTA; // its last status reads, done: no number
    CHECK(text(s).find("#000009 ota#") != std::string::npos, "update requests: '%s'", text(s).c_str());

    // every activity at once, cut short: NUL-terminated, never past the buffer
    s.acts = (1u << DM_PCACT_N) - 1;
    s.ota_percent = 5;
    for (size_t cap = 1; cap < 200; cap++) {
        char out[256];
        std::memset(out, 'x', sizeof out);
        size_t n = dm_pcbar_text(&s, &ST, out, cap);
        CHECK(n < cap && out[n] == 0 && out[cap] == 'x', "cap %zu: n %zu", cap, n);
    }
    char none[1] = {'x'};
    CHECK(dm_pcbar_text(&s, &ST, none, 0) == 0 && none[0] == 'x', "cap 0 writes nothing");

    return check_summary();
}
