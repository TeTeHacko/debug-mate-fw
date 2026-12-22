// Host tests: identifying the board in the XIAO socket (dm_target).
#include <cstring>
#include <string>
#include <vector>

#include "check.h"
#include "dm_target.h"

static void test_core_and_nrf52()
{
    CHECK(std::string(dm_target_core_name(0x410FC241)) == "Cortex-M4", "nRF52840 CPUID");
    CHECK(std::string(dm_target_core_name(0x410CC601)) == "Cortex-M0+", "SAMD21 / RP2040 CPUID");
    CHECK(std::string(dm_target_core_name(0x410FD214)) == "Cortex-M33", "M33");
    CHECK(dm_target_core_name(0) == nullptr && dm_target_core_name(0x420FC241) == nullptr, "unknown");

    char s[64];
    // The X8: PART 0x52840, VARIANT "AAD0", PACKAGE 0x2004 (QI), 256 KB RAM, 1024 KB flash.
    CHECK(dm_target_nrf52_name(0x52840, 0x41414430, 0x2004, 256, 1024, s, sizeof s), "nRF52840");
    CHECK(std::string(s) == "nRF52840-QIAA, 1024 KB flash, 256 KB RAM", "'%s'", s);
    CHECK(dm_target_nrf52_name(0x52832, 0x41414230, 0x2000, 64, 512, s, sizeof s) &&
              std::string(s) == "nRF52832-QFAA, 512 KB flash, 64 KB RAM",
          "'%s'", s);
    CHECK(dm_target_nrf52_name(0x52840, 0xFFFFFFFF, 0xFFFFFFFF, 256, 1024, s, sizeof s) &&
              std::string(s) == "nRF52840, 1024 KB flash, 256 KB RAM",
          "unknown package / variant: '%s'", s);
    CHECK(!dm_target_nrf52_name(0xFFFFFFFF, 0, 0, 0, 0, s, sizeof s), "erased / unreadable FICR");
    CHECK(!dm_target_nrf52_name(0x51822, 0, 0, 0, 0, s, sizeof s), "not nRF52");

    // MeshCore on a XIAO nRF52840: MBR (stack 0x20000400), S140 info at 0x3000 → the application at 0x27000
    CHECK(dm_target_nrf52_app(0x20000400, 0x51B1E5DB, 0x27000) == 0x27000, "MBR + SoftDevice");
    // the test console flashed over it: its own vector table at 0x0, the SoftDevice info and the
    // old MeshCore left above it — that MeshCore does not run
    CHECK(dm_target_nrf52_app(0x20040000, 0x51B1E5DB, 0x27000) == 0, "no MBR: an image at 0x0");
    CHECK(dm_target_nrf52_app(0x20000400, 0xFFFFFFFF, 0xFFFFFFFF) == 0, "MBR without a SoftDevice");
    CHECK(dm_target_nrf52_app(0xFFFFFFFF, 0xFFFFFFFF, 0xFFFFFFFF) == 0, "erased");
}

static std::string scan_chunks(const std::string &flash, size_t chunk)
{
    dm_verscan_t v;
    dm_verscan_init(&v);
    for (size_t i = 0; i < flash.size(); i += chunk) {
        size_t n = std::min(chunk, flash.size() - i);
        dm_verscan_feed(&v, (const uint8_t *)flash.data() + i, n);
    }
    char out[64];
    dm_verscan_result(&v, out, sizeof out);
    return out;
}

static void test_verscan()
{
    std::string blob(4000, '\xff');
    blob.replace(100, 9, std::string("MeshCore\0", 9));
    blob.replace(1000, 6, std::string("v1.16.0", 6)); // upstream fallback literal: not a TTH version
    std::string ver = std::string("v1.18.0-tth1a2b3c4") + '\0';
    blob.replace(2500, ver.size(), ver);
    // Every chunk size, so the string straddles every possible boundary.
    bool all = true;
    for (size_t chunk : {1u, 2u, 3u, 7u, 13u, 60u, 64u, 255u, 256u, 1000u, 4096u}) {
        std::string r = scan_chunks(blob, chunk);
        if (r != "MeshCore v1.18.0-tth1a2b3c4") {
            all = false;
            printf("  chunk %zu: '%s'\n", chunk, r.c_str());
        }
    }
    CHECK(all, "found across all chunk boundaries");

    // The Adafruit nRF52 bootloader's INFO_UF2.TXT (as in a XIAO nRF52840's flash at 0xFBDB8).
    std::string bl(3000, '\xff');
    std::string info = "UF2 Bootloader 0.11.0-10-g307cfeb\r\nModel: Seeed XIAO nRF52840\r\n";
    bl.replace(1990, info.size(), info);
    bool bl_all = true;
    for (size_t chunk : {1u, 2u, 5u, 13u, 60u, 64u, 4096u}) {
        dm_verscan_t v;
        dm_verscan_init(&v);
        for (size_t i = 0; i < bl.size(); i += chunk) {
            dm_verscan_feed(&v, (const uint8_t *)bl.data() + i, std::min(chunk, bl.size() - i));
        }
        if (std::string(v.bootloader) != "UF2 0.11.0-10-g307cfeb") {
            bl_all = false;
            printf("  chunk %zu: '%s'\n", chunk, v.bootloader);
        }
    }
    CHECK(bl_all, "UF2 bootloader version across all chunk boundaries");
    dm_verscan_t nv;
    dm_verscan_init(&nv);
    const char *nover = "UF2 Bootloader \r\nUF2 Bootloader x.y ";
    dm_verscan_feed(&nv, (const uint8_t *)nover, strlen(nover));
    CHECK(!nv.bootloader[0], "a version must start with a digit: '%s'", nv.bootloader);

    std::string dirty = blob;
    dirty.replace(2500, 20, std::string("v1.18.0-tth1a2b3c4+") + '\0');
    CHECK(scan_chunks(dirty, 60) == "MeshCore v1.18.0-tth1a2b3c4+", "dirty build");

    std::string up(500, 'x');
    up.replace(10, 8, "MeshCore");
    CHECK(scan_chunks(up, 60) == "MeshCore", "upstream MeshCore without a unique version");
    CHECK(scan_chunks(std::string(500, '\0'), 60).empty(), "nothing");

    std::string bad = std::string(100, ' ') + "v1.18.0-tth1a2b3" + std::string(50, ' ');
    CHECK(scan_chunks(bad, 60).empty(), "6 hex digits are not a version");
    std::string pre = std::string(100, ' ') + "2v1.18.0-tth1a2b3c4 " + std::string(50, ' ');
    CHECK(scan_chunks(pre, 60).empty(), "must not start inside a number");

    // A firmware's FW-ID (tools/xiao-console: in .rodata, NUL-terminated; CR LF in a banner too)
    std::string fw(3000, '\xff');
    std::string id = std::string("FW-ID: xiao-console v0.2.0-6-g6cf8d15-dirty") + '\0'; // 37 characters
    fw.replace(1789, id.size(), id);
    bool fw_all = true;
    for (size_t chunk : {1u, 2u, 3u, 7u, 13u, 60u, 64u, 4096u}) {
        std::string r = scan_chunks(fw, chunk);
        if (r != "xiao-console v0.2.0-6-g6cf8d15-dirty") {
            fw_all = false;
            printf("  chunk %zu: '%s'\n", chunk, r.c_str());
        }
    }
    CHECK(fw_all, "FW-ID across all chunk boundaries");
    std::string both = blob;
    both.replace(3000, 30, std::string("FW-ID: budka 2.1.0\r\n") + std::string(8, '\0'));
    CHECK(scan_chunks(both, 60) == "budka 2.1.0", "an FW-ID wins over a MeshCore version");
    CHECK(scan_chunks(std::string(50, ' ') + "FW-ID: \0" + std::string(50, ' '), 60).empty(), "empty FW-ID");
    CHECK(scan_chunks(std::string(50, ' ') + "FW-ID: abc" "\x01" "def" + std::string(50, ' '), 60).empty(),
          "binary right after: not a string");
}

static void test_uart_lines()
{
    dm_target_uart_t t{};
    const char *rom = "ESP-ROM:esp32s3-20210327";
    CHECK(dm_target_uart_line(rom, strlen(rom), &t) && std::string(t.chip) == "ESP32-S3", "'%s'", t.chip);
    CHECK(!dm_target_uart_line(rom, strlen(rom), &t), "same again → no change");
    const char *c3 = "ESP-ROM:esp32c3-api1-20210207";
    CHECK(dm_target_uart_line(c3, strlen(c3), &t) && std::string(t.chip) == "ESP32-C3", "'%s'", t.chip);
    const char *boot = "I (27) boot: ESP-IDF v6.1.1 2nd stage bootloader";
    CHECK(dm_target_uart_line(boot, strlen(boot), &t) && std::string(t.bootloader) == "ESP-IDF v6.1.1" &&
              !t.firmware[0],
          "bootloader '%s', firmware '%s'", t.bootloader, t.firmware);
    const char *app = "I (310) app_init: App version: 2026.11.3-abc";
    CHECK(dm_target_uart_line(app, strlen(app), &t) && std::string(t.firmware) == "app 2026.11.3-abc", "'%s'",
          t.firmware);
    const char *id = "FW-ID: garden-node v2026.12.06-1a2b3c4 rev4\r";
    CHECK(dm_target_uart_line(id, strlen(id), &t) && std::string(t.firmware) == "garden-node v2026.12.06-1a2b3c4 rev4",
          "'%s'", t.firmware);
    CHECK(!dm_target_uart_line(id, strlen(id), &t), "same again");
    CHECK(std::string(t.bootloader) == "ESP-IDF v6.1.1", "the app does not overwrite the bootloader");
    const char *empty_id = "FW-ID: ";
    CHECK(!dm_target_uart_line(empty_id, strlen(empty_id), &t), "empty id ignored");
    const char *noise = "some other line with ESP and boot words";
    dm_target_uart_t u{};
    CHECK(!dm_target_uart_line(noise, strlen(noise), &u) && !u.chip[0] && !u.firmware[0], "noise");
}

static void test_short()
{
    char s[24];
    dm_target_short("nRF52840-QIAA, 1024 KB flash, 256 KB RAM", "", true, s, sizeof s);
    CHECK(std::string(s) == "nRF52840", "'%s'", s);
    dm_target_short("Cortex-M0+", "", true, s, sizeof s);
    CHECK(std::string(s) == "Cortex-M0+", "'%s'", s);
    dm_target_short("", "ESP32-S3", true, s, sizeof s);
    CHECK(std::string(s) == "ESP32-S3", "'%s'", s);
    dm_target_short("", "", true, s, sizeof s);
    CHECK(std::string(s) == "board", "'%s'", s);
    dm_target_short("", "", false, s, sizeof s);
    CHECK(std::string(s).empty(), "nothing");
    char tiny[6];
    dm_target_short("nRF52840, x", "", true, tiny, sizeof tiny);
    CHECK(std::string(tiny) == "nRF52", "truncated: '%s'", tiny);
}

static std::string rows_text(const dm_target_desc_t &d)
{
    dm_target_row_t r[DM_TARGET_ROWS];
    int n = dm_target_rows(&d, r);
    std::string all;
    for (int i = 0; i < n; i++) all += std::string(r[i].label) + "=" + r[i].value + ";";
    return all;
}

static void test_rows()
{
    dm_target_desc_t none{};
    CHECK(rows_text(none).empty(), "no board");

    dm_target_desc_t x8{};
    x8.chip = "nRF52840-QIAA, 1024 KB flash, 256 KB RAM";
    x8.firmware = "MeshCore v1.19.0-tth1bdf4ef";
    x8.bootloader = "UF2 0.11.0-10-g307cfeb";
    x8.uart_firmware = "ignored: SWD wins";
    x8.present = x8.probed = x8.swd = true;
    x8.idcode = 0x2BA01477;
    x8.cpuid = 0x410FC241;
    x8.deviceid[0] = 0x89abcdef;
    x8.deviceid[1] = 0x01234567;
    std::string all = rows_text(x8);
    CHECK(all == "chip=nRF52840-QIAA;core=Cortex-M4;MEM=1024 KB flash, 256 KB RAM;"
                 "FW=MeshCore v1.19.0-tth1bdf4ef;BL=UF2 0.11.0-10-g307cfeb;SWD=2BA01477;"
                 "ID=0123456789ABCDEF;",
          "'%s'", all.c_str());

    dm_target_desc_t esp{};
    esp.uart_chip = "ESP32-S3";
    esp.uart_firmware = "app 2026.11.3-abc";
    esp.uart_bootloader = "ESP-IDF v6.1.1";
    esp.present = esp.probed = true;
    all = rows_text(esp);
    CHECK(all == "chip=ESP32-S3;FW=app 2026.11.3-abc;BL=ESP-IDF v6.1.1;SWD=no answer;", "'%s'",
          all.c_str());

    dm_target_desc_t bare{};
    bare.present = true;
    CHECK(rows_text(bare) == "chip=unknown;", "present, not probed yet");
}

// The pins view's "needs an nRF52840" hint: only once the probe finished without one, never while it waits for
// its first read.
static void test_pins_unreadable()
{
    CHECK(!dm_target_pins_unreadable(false, false, false, ""), "not probed yet: no message");
    CHECK(dm_target_pins_unreadable(false, true, false, ""), "probed, nothing on SWD");
    CHECK(!dm_target_pins_unreadable(false, true, true, "nRF52840-QIAA, 1024 KB flash"), "an nRF52840: the read is coming");
    CHECK(dm_target_pins_unreadable(false, true, true, "Cortex-M0+"), "another chip");
    CHECK(dm_target_pins_unreadable(false, true, true, nullptr), "no chip name");
    CHECK(!dm_target_pins_unreadable(true, true, false, ""), "pins read: never");
}

static void test_flash_sizes()
{
    char out[64];
    for (uint32_t kb : {192u, 256u, 512u, 1024u}) {
        CHECK(dm_target_nrf52_name(0x52840, 0, 0, 256, kb, out, sizeof out), "valid capacity %u", kb);
    }
    for (uint32_t kb : {0u, 1025u, 0xFFFFFFFFu}) {
        CHECK(!dm_target_nrf52_name(0x52840, 0, 0, 256, kb, out, sizeof out), "invalid capacity %u", kb);
    }
}

int main()
{
    test_flash_sizes();
    test_pins_unreadable();
    test_rows();
    test_short();
    test_core_and_nrf52();
    test_verscan();
    test_uart_lines();
    return check_summary();
}
