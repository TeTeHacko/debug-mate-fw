// The shared protocol vectors (tests/vectors/proto, written by gen_vectors.cpp): the committed files
// are checked against the C reference — the stream decoder of vectors_ref.h over dm_stream, the status
// packers, dm_display's receiver and screen. Rust (dm-proto) and the Python tools read the same files.
#include <fstream>
#include <iterator>

#include "check.h"
#include "minijson.h"
#include "vectors_ref.h"

extern "C" {
#include "dm_leds.h"
#include "dm_remote.h"
}

#ifndef VECTORS
#define VECTORS "../vectors/proto/"
#endif

static Bytes file(const std::string &name)
{
    std::ifstream f(std::string(VECTORS) + name, std::ios::binary);
    CHECK(f.good(), "cannot open %s", name.c_str());
    return Bytes(std::istreambuf_iterator<char>(f), {});
}

static void test_stream(const J &v)
{
    CHECK(v["frame_size"].u() == DM_STREAM_FRAME_SIZE && v["max_samples"].u() == DM_STREAM_MAX_SAMPLES, "layout");
    CHECK(v["cases"].a.size() >= 9, "cases");
    for (const J &c : v["cases"].a) {
        const std::string &name = c["name"].s;
        Bytes data = file(c["file"].s);
        const J &e = c["expect"];
        // the recorded chunking, and others: the outcome never depends on how the reads cut the stream
        for (size_t chunk : {(size_t)c["chunk"].u(), (size_t)1, (size_t)100, (size_t)512, data.size() + 1}) {
            StreamStats r = stream_run(data, chunk, (uint8_t)c["session"].u());
            CHECK(r.frames == e["frames"].u() && r.samples == e["samples"].u(), "%s frames/samples (chunk %zu)", name.c_str(), chunk);
            CHECK(r.lost == e["lost"].u() && r.bad == e["bad"].u() && r.stale == e["stale"].u() && r.carry == e["carry"].u(),
                  "%s lost/bad/stale/carry (chunk %zu)", name.c_str(), chunk);
            CHECK(r.samples_sha256 == e["samples_sha256"].s, "%s samples (chunk %zu)", name.c_str(), chunk);
        }
    }
}

static dm_status_t status_of(const J &e)
{
    auto f = [](uint32_t b) {
        float x;
        memcpy(&x, &b, 4);
        return x;
    };
    dm_status_t s = {};
    s.target = (uint8_t)e["target"].u(), s.range = (uint8_t)e["range"].u(), s.flags = (uint8_t)e["flags"].u();
    s.baud = e["baud"].u();
    s.voltage_V = f(e["voltage_bits"].u()), s.current_A = f(e["current_bits"].u()), s.power_W = f(e["power_bits"].u());
    s.charge_Ah = f(e["charge_bits"].u()), s.energy_Wh = f(e["energy_bits"].u());
    s.elapsed_s = e["elapsed_s"].u(), s.uart_rx = e["uart_rx"].u(), s.uart_tx = e["uart_tx"].u(), s.uptime_ms = e["uptime_ms"].u();
    s.backlight = (uint8_t)e["backlight"].u();
    return s;
}

static void test_status(const J &v)
{
    CHECK(v["size"].u() == DM_STATUS_SIZE && v["size_v0"].u() == DM_STATUS_SIZE_V0 && v["sampler_size"].u() == DM_SAMPLER_STATUS_SIZE, "sizes");
    for (const J &c : v["cases"].a) {
        Bytes d = file(c["file"].s);
        const J &e = c["expect"];
        if (e["ok"].n != 0) {
            dm_status_t s = status_of(e);
            Bytes b(DM_STATUS_SIZE);
            dm_status_pack(&s, b.data());
            if (d.size() == DM_STATUS_SIZE_V0) { // firmware before the backlight byte: the 44 B, backlight reads as 0
                CHECK(s.backlight == 0 && std::equal(d.begin(), d.end(), b.begin()) && e["version"].u() == DM_REMOTE_VERSION,
                      "status %s packs to the file's 44 B", c["name"].s.c_str());
            } else {
                CHECK(b == d && e["version"].u() == DM_REMOTE_VERSION, "status %s packs to the file", c["name"].s.c_str());
            }
        } else if (e["err"].s == "length") {
            CHECK(d.size() < DM_STATUS_SIZE_V0, "status %s is shorter than 44 B", c["name"].s.c_str());
        } else {
            CHECK(d.size() >= DM_STATUS_SIZE_V0 && d[0] != DM_REMOTE_VERSION, "status %s has another version", c["name"].s.c_str());
        }
    }
    for (const J &c : v["sampler"].a) {
        Bytes d = file(c["file"].s);
        const J &e = c["expect"];
        if (e["ok"].n != 0) {
            dm_sampler_status_t s = {e["sample_rate"].u(), e["alert_rate"].u(), e["i2c_errors"].u(), e["range_switches"].u(), e["blanked"].u(), 0, 0,
                                     e["stream_frames"].u(), e["stream_dropped"].u(), e["lcd_flushes"].u(), e["lcd_pixels"].u()};
            uint32_t lo = e["win_min_bits"].u(), hi = e["win_max_bits"].u();
            memcpy(&s.win_min_A, &lo, 4);
            memcpy(&s.win_max_A, &hi, 4);
            Bytes b(DM_SAMPLER_STATUS_SIZE);
            dm_sampler_status_pack(&s, b.data());
            CHECK(d.size() >= 28 && d.size() <= b.size() && std::equal(d.begin(), d.end(), b.begin()), "sampler %s packs to the file", c["name"].s.c_str());
        } else {
            CHECK(d.size() < 28, "sampler %s is short", c["name"].s.c_str());
        }
    }
}

static void test_view_prefs_autobaud(const J &root)
{
    const J &vw = root["view"];
    CHECK(vw["size"].u() == DM_VIEW_SIZE && vw["version"].u() == DM_VIEW_VERSION, "view layout");
    CHECK(vw["unsupported"].s == "STALL", "view unsupported signal");
    for (const J &c : vw["cases"].a) {
        Bytes d = file(c["file"].s);
        const J &e = c["expect"];
        if (e["ok"].n != 0) {
            bool extended = e["extended"].n != 0;
            dm_view_state_t v = {(uint8_t)e["page"].u(), (uint8_t)e["subview"].u(), (uint8_t)e["param"].u(),
                                 (uint8_t)e["flags"].u(), (uint8_t)(extended ? e["uart_ts"].u() : 0),
                                 (uint8_t)(extended ? e["disp_inside"].u() : 0),
                                 (uint8_t)(extended ? e["power_view"].u() : 0)};
            Bytes b(DM_VIEW_SIZE);
            dm_view_pack(&v, b.data());
            CHECK(d.size() == DM_VIEW_SIZE && d[0] == DM_VIEW_VERSION, "view %s size/version", c["name"].s.c_str());
            if (extended) {
                CHECK(b == d, "view %s packs to the file", c["name"].s.c_str());
                CHECK((d[5] & DM_VIEW_OPT_EXT) != 0 && (d[5] & DM_VIEW_OPT_UART_TS) == (v.uart_ts ? DM_VIEW_OPT_UART_TS : 0) &&
                          (d[5] & DM_VIEW_OPT_DISP_INSIDE) == (v.disp_inside ? DM_VIEW_OPT_DISP_INSIDE : 0) && d[6] == v.power_view,
                      "view %s options", c["name"].s.c_str());
            } else {
                CHECK(d[5] == 0 && d[6] == 0 && d[7] == 0 && e["uart_ts"].n == 0 && e["disp_inside"].n == 0 &&
                          e["power_view"].n == 0,
                      "view %s legacy reserved bytes stay unknown", c["name"].s.c_str());
            }
        } else if (e["err"].s == "length") {
            CHECK(d.size() < DM_VIEW_SIZE, "view %s short", c["name"].s.c_str());
        } else {
            CHECK(d.size() == DM_VIEW_SIZE && d[0] != DM_VIEW_VERSION, "view %s version", c["name"].s.c_str());
        }
    }
    const J &pf = root["prefs"];
    CHECK(pf["size"].u() == DM_PREFS_SIZE, "prefs size");
    for (const J &c : pf["cases"].a) {
        Bytes d = file(c["file"].s);
        const J &e = c["expect"];
        if (e["ok"].n != 0) {
            dm_prefs_t p = {(uint8_t)e["saver_minutes"].u(), (uint8_t)e["back_leds"].u(), (uint8_t)e["dimmed"].u(),
                            (uint8_t)e["rotation"].u(), (uint8_t)e["boot_screen"].u(),
                            e["wheel_inverted"].n ? ((uint8_t)e["wheel_inverted"].u() != 0) : false,
                            e["uart_ts"].n ? ((uint8_t)e["uart_ts"].u() != 0) : false,
                            e["disp_inside"].n ? ((uint8_t)e["disp_inside"].u() != 0) : false};
            uint8_t b[DM_PREFS_SIZE];
            dm_prefs_pack(&p, b);
            CHECK(d.size() >= 3 && d.size() <= DM_PREFS_SIZE && std::equal(d.begin(), d.end(), b), "prefs %s packs to the file",
                  c["name"].s.c_str());
            CHECK(d.size() >= 6 || e["wheel_inverted"].n == 0, "prefs %s older reply has no wheel byte", c["name"].s.c_str());
            CHECK(d.size() >= 8 || (e["uart_ts"].n == 0 && e["disp_inside"].n == 0),
                  "prefs %s older reply has no runtime option bytes", c["name"].s.c_str());
        } else {
            CHECK(d.size() < 3, "prefs %s short", c["name"].s.c_str());
        }
    }
    const J &ab = root["autobaud"];
    CHECK(ab["size"].u() == DM_AUTOBAUD_SIZE && ab["min_size"].u() == DM_AUTOBAUD_MIN_SIZE, "autobaud layout");
    for (const J &c : ab["cases"].a) {
        Bytes d = file(c["file"].s);
        const J &e = c["expect"];
        if (e["ok"].n != 0) {
            dm_autobaud_status_t a = {(uint8_t)e["state"].u(), e["measured"].u(), 0, 0, 0};
            if (d.size() >= DM_AUTOBAUD_SIZE) {
                a.shortest_pulse_25ns = e["shortest_pulse"].u();
                a.bit_time_16x25ns = e["bit_time"].u();
                a.pulses = e["pulses"].u();
                uint8_t b[DM_AUTOBAUD_SIZE];
                dm_autobaud_status_pack(&a, b);
                CHECK(d.size() == DM_AUTOBAUD_SIZE && std::equal(d.begin(), d.end(), b), "autobaud %s packs to the file",
                      c["name"].s.c_str());
            } else {
                CHECK(d.size() == DM_AUTOBAUD_MIN_SIZE && e["diagnostics"].n == 0, "autobaud %s prefix", c["name"].s.c_str());
            }
        } else {
            CHECK(d.size() < DM_AUTOBAUD_MIN_SIZE, "autobaud %s short", c["name"].s.c_str());
        }
    }
    CHECK(root["baud_presets"].a.size() == DM_BAUD_COUNT, "baud presets count");
    for (int i = 0; i < DM_BAUD_COUNT; i++) {
        CHECK(root["baud_presets"].a[i].u() == dm_baud_rates[i], "baud preset %d", i);
    }
}

static void test_display(const J &v)
{
    static const uint8_t join[] = "\0hello\r\n\0";
    CHECK(v["join_hex"].s == hex(join, 9), "join");
    CHECK(v["cases"].a.size() >= 7, "cases");
    for (const J &c : v["cases"].a) {
        const std::string &name = c["name"].s;
        Bytes data = file(c["file"].s);
        const J &e = c["expect"];
        for (size_t chunk : {(size_t)c["chunk"].u(), (size_t)1, (size_t)7, data.size() + 1}) {
            DisplayStats r = display_run(data, chunk);
            CHECK(r.packets == e["packets"].u() && r.rx_errors == e["rx_errors"].u(), "%s packets/errors (chunk %zu)", name.c_str(), chunk);
            CHECK(r.w == e["w"].u() && r.h == e["h"].u() && r.aspect_w == e["aspect_w"].u() && r.aspect_h == e["aspect_h"].u(), "%s mode", name.c_str());
            CHECK(r.screen_frames == e["screen_frames"].u() && r.lost == e["lost"].u() && r.bad == e["bad"].u(), "%s screen counters", name.c_str());
            CHECK(r.junk.size() == e["junk"].a.size(), "%s junk runs %zu", name.c_str(), r.junk.size());
            for (size_t i = 0; i < r.junk.size() && i < e["junk"].a.size(); i++)
                CHECK(r.junk[i].hex == e["junk"].a[i]["hex"].s && r.junk[i].binary == (e["junk"].a[i]["binary"].n != 0), "%s junk %zu", name.c_str(), i);
            CHECK(r.frames.size() == e["frames"].a.size(), "%s frames", name.c_str());
            for (size_t i = 0; i < r.frames.size() && i < e["frames"].a.size(); i++) {
                const J &f = e["frames"].a[i];
                CHECK(r.frames[i].counter == f["counter"].u() && r.frames[i].indices_sha256 == f["indices_sha256"].s &&
                          r.frames[i].rgb565_sha256 == f["rgb565_sha256"].s,
                      "%s frame %zu (chunk %zu)", name.c_str(), i, chunk);
            }
        }
    }
    for (const J &k : v["keys"].a) {
        uint8_t out[DM_DISP_WIRE_MAX(8)];
        size_t n = dm_disp_key((uint8_t)k["usage"].u(), k["down"].n != 0, out, sizeof out);
        CHECK(hex(out, n) == k["hex"].s, "key %u", k["usage"].u());
    }
}

int main()
{
    std::ifstream f(std::string(VECTORS) + "vectors.json");
    CHECK(f.good(), "vectors.json");
    std::string text((std::istreambuf_iterator<char>(f)), {});
    Parser p{text};
    J root = p.parse();
    test_stream(root["stream"]);
    test_status(root["status"]);
    test_view_prefs_autobaud(root);
    test_display(root["display"]);
    return check_summary();
}
