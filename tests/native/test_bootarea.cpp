// dm_bootarea / dm_hash: the boot area update's checks and commit plans, over the vectors shared with
// the Python checker (tools/dmbootarea.py) and the Rust crate (tests/vectors/bootarea).
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <map>
#include <sstream>
#include <string>
#include <vector>

#include "check.h"

extern "C" {
#include "dm_bootarea.h"
#include "dm_hash.h"
#include "dm_ota.h"
}

#ifndef VECTORS
#define VECTORS "../vectors/bootarea/"
#endif

// ── a minimal JSON reader (the vectors file only) ──
struct J {
    enum { NUL, NUM, STR, ARR, OBJ, BOOL } t = NUL;
    double n = 0;
    std::string s;
    std::vector<J> a;
    std::map<std::string, J> o;
    const J &operator[](const char *k) const { return o.at(k); }
    bool has(const char *k) const { return o.count(k) != 0; }
    uint32_t u() const { return (uint32_t)n; }
};

struct Parser {
    const std::string &s;
    size_t i = 0;
    void ws() { while (i < s.size() && isspace((unsigned char)s[i])) i++; }
    J parse()
    {
        ws();
        J j;
        char c = s[i];
        if (c == '{') {
            j.t = J::OBJ;
            i++;
            for (ws(); s[i] != '}'; ws()) {
                std::string k = parse().s;
                ws();
                i++; // ':'
                j.o[k] = parse();
                ws();
                if (s[i] == ',') i++;
            }
            i++;
        } else if (c == '[') {
            j.t = J::ARR;
            i++;
            for (ws(); s[i] != ']'; ws()) {
                j.a.push_back(parse());
                ws();
                if (s[i] == ',') i++;
            }
            i++;
        } else if (c == '"') {
            j.t = J::STR;
            for (i++; s[i] != '"'; i++) j.s += s[i];
            i++;
        } else if (s.compare(i, 4, "true") == 0 || s.compare(i, 5, "false") == 0) {
            j.t = J::BOOL;
            j.n = s[i] == 't';
            i += j.n ? 4 : 5;
        } else {
            j.t = J::NUM;
            char *e;
            j.n = strtod(s.c_str() + i, &e);
            i = (size_t)(e - s.c_str());
        }
        return j;
    }
};

static std::vector<uint8_t> file(const std::string &name)
{
    std::ifstream f(std::string(VECTORS) + name, std::ios::binary);
    CHECK(f.good(), "cannot open %s", name.c_str());
    return std::vector<uint8_t>(std::istreambuf_iterator<char>(f), {});
}

static const char *const NAMES[DM_BA_E_COUNT] = {
    "OK",         "BL_SIZE",    "BL_MAGIC",   "BL_CHIP",    "BL_FLASHMODE", "BL_SEGMENT", "BL_CHECKSUM", "BL_NOHASH",
    "BL_SHA",     "BL_NODESC",  "BL_GENERATION", "T_FORMAT", "T_NOMD5",    "T_MD5",      "T_RANGE",     "T_ALIGN",
    "T_OVERLAP",  "T_LABEL",    "T_FIXED",    "T_RESERVED", "T_COREDUMP", "T_STORAGE",  "T_CURRENT",
};

static std::string hex(const uint8_t *p, size_t n)
{
    static const char *d = "0123456789abcdef";
    std::string r;
    for (size_t i = 0; i < n; i++) {
        r += d[p[i] >> 4];
        r += d[p[i] & 15];
    }
    return r;
}

static void hashes()
{
    uint8_t h[32], m[16];
    dm_sha256((const uint8_t *)"abc", 3, h);
    CHECK(hex(h, 32) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", "sha abc");
    dm_sha256((const uint8_t *)"", 0, h);
    CHECK(hex(h, 32) == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", "sha empty");
    const char *l = "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"; // 56 bytes: the padding spills over
    dm_sha256((const uint8_t *)l, strlen(l), h);
    CHECK(hex(h, 32) == "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1", "sha 56");
    dm_md5((const uint8_t *)"abc", 3, m);
    CHECK(hex(m, 16) == "900150983cd24fb0d6963f7d28e17f72", "md5 abc");
    dm_md5((const uint8_t *)"", 0, m);
    CHECK(hex(m, 16) == "d41d8cd98f00b204e9800998ecf8427e", "md5 empty");
    dm_md5((const uint8_t *)l, strlen(l), m);
    CHECK(hex(m, 16) == "8215ef0796a20bcaaae116d3876c664a", "md5 56");
}

static void bootloaders(const J &v)
{
    dm_ba_bl_ref_t ref = {(uint8_t)v["ref"]["spi_mode"].u(), (uint8_t)v["ref"]["spi_speed_size"].u(),
                          (uint16_t)v["ref"]["chip_rev"].u()};
    for (const J &e : v["bootloaders"].a) {
        auto img = file(e["file"].s);
        dm_ba_bl_info_t info;
        dm_ba_err_t err = dm_ba_bl_check(img.data(), (uint32_t)img.size(), &ref, &info);
        CHECK(e["err"].s == NAMES[err], "%s: %s, expected %s", e["file"].s.c_str(), NAMES[err], e["err"].s.c_str());
        if (e.has("length")) {
            CHECK(info.length == e["length"].u(), "%s length", e["file"].s.c_str());
            CHECK(info.generation == e["generation"].u(), "%s generation %u", e["file"].s.c_str(), info.generation);
            CHECK(hex(info.sha256, 32) == e["sha256"].s, "%s sha", e["file"].s.c_str());
        }
    }
}

static dm_ba_err_t parse(const char *name, dm_ba_table_t *t)
{
    auto raw = file(name);
    return dm_ba_table_parse(raw.data(), (uint32_t)raw.size(), t);
}

static void tables(const J &v)
{
    for (const J &e : v["tables"].a) {
        dm_ba_table_t t;
        dm_ba_err_t err = parse(e["file"].s.c_str(), &t);
        CHECK(e["err"].s == NAMES[err], "%s: %s, expected %s", e["file"].s.c_str(), NAMES[err], e["err"].s.c_str());
        if (e.has("n")) {
            CHECK(t.n == (int)e["n"].u(), "%s n=%d", e["file"].s.c_str(), t.n);
            CHECK(hex(t.md5, 16) == e["md5"].s, "%s md5", e["file"].s.c_str());
        }
    }
    for (const J &e : v["compat"].a) {
        dm_ba_table_t cur, neu;
        CHECK(parse(e["cur"].s.c_str(), &cur) == DM_BA_OK, "cur");
        CHECK(parse(e["new"].s.c_str(), &neu) == DM_BA_OK, "new");
        dm_ba_range_t erase[DM_BA_MAX_PARTS];
        int n;
        dm_ba_err_t err = dm_ba_table_compat(&cur, &neu, e["need_storage"].n != 0, erase, &n);
        CHECK(e["err"].s == NAMES[err], "%s -> %s: %s, expected %s", e["cur"].s.c_str(), e["new"].s.c_str(), NAMES[err],
              e["err"].s.c_str());
        if (err == DM_BA_OK) {
            CHECK(n == (int)e["erase"].a.size(), "%s -> %s: %d erases", e["cur"].s.c_str(), e["new"].s.c_str(), n);
            for (int i = 0; i < n && i < (int)e["erase"].a.size(); i++) {
                CHECK(erase[i].offset == e["erase"].a[(size_t)i].a[0].u() && erase[i].size == e["erase"].a[(size_t)i].a[1].u(),
                      "erase %d", i);
            }
        }
    }
}

static const char *KINDS[] = {"erase", "write", "verify"};

static void check_plan(const dm_ba_plan_t &p, const J &e, const char *what)
{
    CHECK(p.n == (int)e["ops"].a.size(), "%s: %d ops, expected %zu", what, p.n, e["ops"].a.size());
    for (int i = 0; i < p.n && i < (int)e["ops"].a.size(); i++) {
        const J &o = e["ops"].a[(size_t)i];
        CHECK(o.a[0].s == KINDS[p.op[i].kind] && p.op[i].addr == o.a[1].u() && p.op[i].src == o.a[2].u() &&
                  p.op[i].len == o.a[3].u(),
              "%s: op %d", what, i);
    }
    CHECK(p.restart == (int)e["restart"].u(), "%s: restart %d", what, p.restart);
    for (int k = 0; k < 3; k++) {
        CHECK(p.cut[k] == (int)e["cut"].a[(size_t)k].u(), "%s: cut %d = %d", what, k, p.cut[k]);
    }
}

static void plans(const J &v)
{
    for (const J &e : v["plans"]["bootloader"].a) {
        dm_ba_plan_t p;
        dm_ba_plan_bootloader(e["length"].u(), &p);
        check_plan(p, e, "bootloader plan");
    }
    for (const J &e : v["plans"]["table"].a) {
        dm_ba_range_t r[DM_BA_MAX_PARTS];
        int n = (int)e["erase"].a.size();
        for (int i = 0; i < n; i++) {
            r[i].offset = e["erase"].a[(size_t)i].a[0].u();
            r[i].size = e["erase"].a[(size_t)i].a[1].u();
        }
        dm_ba_plan_t p;
        dm_ba_plan_table(r, n, &p);
        check_plan(p, e, "table plan");
    }
}

// ── executing a plan on a simulated flash, with cuts ──

struct Sim {
    std::vector<uint8_t> flash = std::vector<uint8_t>(0x800000, 0xFF);
    std::vector<uint8_t> staged;
    std::vector<uint8_t> snap; // the flash when the (simulated) power was cut
    bool cut_seen = false;
    int fail_verify = 0; // corrupt the next N writes of the first sector's page
    int ops = 0;
    uint32_t last_write_addr = 0;
    std::vector<std::pair<uint32_t, uint32_t>> erased;
};

static bool s_erase(void *c, uint32_t a, uint32_t l)
{
    Sim *s = (Sim *)c;
    CHECK(a % 0x1000 == 0 && l % 0x1000 == 0, "erase alignment %x %x", a, l);
    memset(&s->flash[a], 0xFF, l);
    s->erased.push_back({a, l});
    return true;
}
static bool s_write(void *c, uint32_t a, uint32_t src, uint32_t l)
{
    Sim *s = (Sim *)c;
    for (uint32_t i = 0; i < l; i++) {
        CHECK(s->flash[a + i] == 0xFF, "write to a non-erased byte %x", a + i);
        s->flash[a + i] = s->staged[src + i];
    }
    if (s->fail_verify > 0 && a == 0x100) {
        s->flash[a] ^= 1; // a bit that did not take
        s->fail_verify--;
    }
    s->last_write_addr = a;
    return true;
}
static bool s_verify(void *c, uint32_t a, uint32_t src, uint32_t l)
{
    Sim *s = (Sim *)c;
    return memcmp(&s->flash[a], &s->staged[src], l) == 0;
}
static void s_cut(void *c)
{
    Sim *s = (Sim *)c;
    s->snap = s->flash;
    s->cut_seen = true;
}

static dm_ba_io_t io(Sim *s)
{
    return {s, s_erase, s_write, s_verify, s_cut, nullptr};
}

static void bootloader_commit()
{
    auto old_bl = file("bl_gen1.bin"), neu = file("bl_gen3.bin");
    dm_ba_bl_ref_t ref = {2, 0x3F, 2};
    dm_ba_bl_info_t info;
    CHECK(dm_ba_bl_check(neu.data(), (uint32_t)neu.size(), &ref, &info) == DM_BA_OK, "new image");
    dm_ba_plan_t p;
    dm_ba_plan_bootloader((uint32_t)neu.size(), &p);
    for (int cut = 0; cut <= 3; cut++) {
        Sim s;
        memcpy(&s.flash[0], old_bl.data(), old_bl.size());
        s.staged = neu;
        dm_ba_io_t i = io(&s);
        int tries = 0;
        CHECK(dm_ba_run(&p, &i, cut, &tries) && tries == 1, "cut %d: committed", cut);
        CHECK(memcmp(&s.flash[0], neu.data(), neu.size()) == 0, "cut %d: the new image is in flash", cut);
        if (cut) {
            CHECK(s.cut_seen, "cut %d seen", cut);
            // the state at the cut: the ROM must reject it (a header page that is not the old or the new
            // image's: the first byte is not the 0xE9 magic) — here sector 0 is erased, so byte 0 is 0xFF
            bool old_all = memcmp(&s.snap[0], old_bl.data(), old_bl.size()) == 0;
            CHECK(!old_all && s.snap[0] == 0xFF && s.snap[0x80] == 0xFF, "cut %d: the ROM rejects the torn state (byte0 %02x)", cut, s.snap[0]);
        }
        // the header page was the last thing programmed before the verify
        CHECK(s.last_write_addr == 0, "cut %d: the header is the last write (%x)", cut, s.last_write_addr);
    }
    // a bit that does not take on the first two tries: three tries in all → committed on the third
    Sim s;
    memcpy(&s.flash[0], old_bl.data(), old_bl.size());
    s.staged = neu;
    s.fail_verify = 2;
    dm_ba_io_t i = io(&s);
    int tries = 0;
    CHECK(dm_ba_run(&p, &i, 0, &tries) && tries == 3, "retry: tries %d", tries);
    CHECK(s.erased.size() == 3 * 6, "every try erased the 6 sectors again: %zu", s.erased.size());
    // never: three failures → E_COMMIT, the executor gives up
    Sim f;
    memcpy(&f.flash[0], old_bl.data(), old_bl.size());
    f.staged = neu;
    f.fail_verify = 3;
    i = io(&f);
    CHECK(!dm_ba_run(&p, &i, 0, &tries) && tries == DM_BA_TRIES, "gives up after %d tries", tries);
}

static void table_commit()
{
    auto a = file("table_A.bin"), b = file("table_B.bin");
    a.resize(0x1000, 0xFF);
    b.resize(0x1000, 0xFF);
    dm_ba_table_t ta, tb;
    CHECK(dm_ba_table_parse(a.data(), (uint32_t)a.size(), &ta) == DM_BA_OK, "A");
    CHECK(dm_ba_table_parse(b.data(), (uint32_t)b.size(), &tb) == DM_BA_OK, "B");
    dm_ba_range_t erase[DM_BA_MAX_PARTS];
    int n;
    CHECK(dm_ba_table_compat(&ta, &tb, false, erase, &n) == DM_BA_OK && n == 2, "A -> B erases %d", n);
    dm_ba_plan_t p;
    dm_ba_plan_table(erase, n, &p);
    for (int cut = 0; cut <= 3; cut++) {
        Sim s;
        memcpy(&s.flash[0x8000], a.data(), a.size());
        memset(&s.flash[0x720000], 0xAB, 0xE0000); // the old storage
        s.staged = b;
        dm_ba_io_t i = io(&s);
        int tries = 0;
        CHECK(dm_ba_run(&p, &i, cut, &tries) && tries == 1, "table cut %d", cut);
        CHECK(memcmp(&s.flash[0x8000], b.data(), 0x1000) == 0, "table cut %d: B in flash", cut);
        CHECK(s.flash[0x720000] == 0xFF && s.flash[0x7E0000] == 0xFF, "storage and coredump erased");
        CHECK(s.last_write_addr == 0x8000, "the first entry is the last write (%x)", s.last_write_addr);
        if (cut) {
            // at the cut the table is the old one (partitions erased only), erased, or without its first entry:
            // every one of them is "old, valid" or "rejected" — never a table that passes with a different layout
            dm_ba_table_t t;
            dm_ba_err_t err = dm_ba_table_parse(&s.snap[0x8000], 0x1000, &t);
            bool is_old = memcmp(&s.snap[0x8000], a.data(), 0x1000) == 0;
            CHECK(is_old || err != DM_BA_OK, "table cut %d: torn state accepted (%s)", cut, NAMES[err]);
            CHECK(cut == 1 ? is_old : !is_old, "table cut %d: old=%d", cut, is_old);
        }
    }
}

static void ota_targets()
{
    dm_ota_t o;
    dm_ota_init(&o);
    CHECK(dm_ota_begin_target(&o, DM_OTA_T_BOOTLOADER, 0x7000, 0) && o.state == DM_OTA_BUSY && o.target == DM_OTA_T_BOOTLOADER, "bl begin");
    uint8_t st[DM_OTA_STATUS_SIZE];
    dm_ota_status_pack(&o, st);
    CHECK(st[3] == DM_OTA_T_BOOTLOADER, "target in the status");
    dm_ota_begin_target(&o, DM_OTA_T_BOOTLOADER, 0x8001, 0);
    CHECK(o.state == DM_OTA_ERROR && o.err == DM_OTA_E_SIZE, "bootloader over 0x8000");
    dm_ota_begin_target(&o, DM_OTA_T_TABLE, 0x1000, 0);
    CHECK(o.state == DM_OTA_BUSY, "table 0x1000");
    dm_ota_begin_target(&o, DM_OTA_T_TABLE, 0x1001, 0x380000);
    CHECK(o.state == DM_OTA_ERROR && o.err == DM_OTA_E_SIZE, "table over 0x1000 (the app slot's size is ignored)");
    dm_ota_begin(&o, 1000, 0x380000);
    CHECK(o.state == DM_OTA_BUSY && o.target == DM_OTA_T_APP, "an app begin resets the target");
    dm_ota_fail(&o, DM_OTA_E_SAME, 0);
    CHECK(o.state == DM_OTA_ERROR && o.err == DM_OTA_E_SAME, "E_SAME");
    dm_ota_begin_target(&o, DM_OTA_T_TABLE, 0x1000, 0);
    CHECK(o.err == 0 && o.state == DM_OTA_BUSY, "a new begin starts over");
}

static void info()
{
    dm_ba_info_t i = {};
    i.generation = 2;
    i.flags = DM_BA_INFO_DIRTY;
    strcpy(i.idf_ver, "v6.1.1");
    memset(i.bl_sha256, 0xAA, 32);
    i.bl_length = 22368;
    memset(i.table_md5, 0xBB, 16);
    uint8_t out[DM_BA_INFO_SIZE];
    dm_ba_info_pack(&i, out);
    CHECK(out[0] == 2 && out[4] == 1 && out[5] == 0 && out[8] == 'v' && out[40] == 0xAA && out[71] == 0xAA, "layout");
    CHECK(out[72] == (22368 & 0xFF) && out[73] == (22368 >> 8) && out[76] == 0xBB && out[91] == 0xBB, "tail");
}

int main()
{
    hashes();
    std::string text;
    {
        std::ifstream f(std::string(VECTORS) + "vectors.json");
        CHECK(f.good(), "vectors.json");
        std::stringstream ss;
        ss << f.rdbuf();
        text = ss.str();
    }
    Parser p{text};
    J v = p.parse();
    bootloaders(v);
    tables(v);
    plans(v);
    bootloader_commit();
    table_commit();
    ota_targets();
    info();
    CHECK(dm_ba_rule(DM_BA_T_FIXED) == 2 && dm_ba_rule(DM_BA_T_MD5) == 1 && dm_ba_rule(DM_BA_OK) == 0, "rules");
    return check_summary();
}
