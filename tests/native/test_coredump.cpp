// dm_coredump: the crash summary text dmctl coredump parses.
#include <cstring>
#include <string>

#include "check.h"

extern "C" {
#include "dm_coredump.h"
}

int main()
{
    dm_coredump_t c{};
    char out[512];
    c.state = DM_COREDUMP_NO_PARTITION;
    dm_coredump_text(&c, out, sizeof out);
    CHECK(std::string(out) == "state=no-partition\n", "%s", out);
    c.state = DM_COREDUMP_NONE;
    dm_coredump_text(&c, out, sizeof out);
    CHECK(std::string(out) == "state=none\n", "%s", out);
    c.state = DM_COREDUMP_CORRUPT;
    c.size = 4096;
    dm_coredump_text(&c, out, sizeof out);
    CHECK(std::string(out) == "state=corrupt\nsize=4096\n", "%s", out);

    c.state = DM_COREDUMP_OK;
    c.size = 52312;
    std::strcpy(c.task, "TinyUSB");
    c.pc = 0x4037a1b2;
    c.bt[0] = 0x4037a1af;
    c.bt[1] = 0x42013f00;
    c.bt[2] = 0x4200dead;
    c.depth = 3;
    c.exc_cause = 0;
    c.exc_vaddr = 0;
    std::strcpy(c.elf_sha, "0123456789abcdef");
    std::strcpy(c.reason, "crash test (dmctl coredump --crash-test)");
    size_t n = dm_coredump_text(&c, out, sizeof out);
    const char *want = "state=ok\nsize=52312\ntask=TinyUSB\npc=0x4037a1b2\nbt=0x4037a1af 0x42013f00 0x4200dead\n"
                       "bt_corrupted=0\ncause=0\nvaddr=0x00000000\nelf_sha=0123456789abcdef\n"
                       "reason=crash test (dmctl coredump --crash-test)\n";
    CHECK(std::string(out) == want && n == std::strlen(want), "%s", out);
    c.depth = 40; // clamped to what the summary can hold
    for (auto &b : c.bt) {
        b = 0x40000000;
    }
    dm_coredump_text(&c, out, sizeof out);
    CHECK(std::string(out).find("bt=" + std::string("0x40000000 ") ) != std::string::npos, "bt");
    size_t short_n = dm_coredump_text(&c, out, 20);
    CHECK(short_n == 19 && std::strlen(out) == 19, "truncated: %zu", short_n);
    return check_summary();
}
