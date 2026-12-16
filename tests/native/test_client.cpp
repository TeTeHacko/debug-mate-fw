// Host tests: the client hello (DM_REQ_CLIENT, dm_client) — kinds, the heartbeat timeout across a
// clock wrap, clearing, unknown kinds, and the icons' shape.
#include <cstring>
#include <initializer_list>

#include "check.h"
#include "dm_client.h"
#include "dm_pcbar.h"

int main()
{
    CHECK(DM_REQ_CLIENT == 0x32, "request number");
    dm_client_t c;
    dm_client_init(&c);
    CHECK(dm_client_current(&c, 0) == DM_CLIENT_NONE, "nothing before a hello");
    CHECK(dm_client_current(&c, 100000) == DM_CLIENT_NONE, "nothing before a hello, later");

    dm_client_hello(&c, DM_CLIENT_ANDROID, DM_CLIENT_VERSION, 1000);
    CHECK(c.version == DM_CLIENT_VERSION, "version kept");
    CHECK(dm_client_current(&c, 1000) == DM_CLIENT_ANDROID, "fresh");
    CHECK(dm_client_current(&c, 1000 + DM_CLIENT_TIMEOUT_MS - 1) == DM_CLIENT_ANDROID, "just before the timeout");
    CHECK(dm_client_current(&c, 1000 + DM_CLIENT_TIMEOUT_MS) == DM_CLIENT_NONE, "expired");
    // a heartbeat keeps it
    for (uint32_t t = 2000; t < 20000; t += DM_CLIENT_HEARTBEAT_MS) {
        dm_client_hello(&c, DM_CLIENT_WEB, DM_CLIENT_VERSION, t);
        CHECK(dm_client_current(&c, t + DM_CLIENT_HEARTBEAT_MS - 1) == DM_CLIENT_WEB, "heartbeat at %u", t);
    }
    // the last one wins, kind 0 clears at once
    dm_client_hello(&c, DM_CLIENT_DMCTL, 1, 30000);
    CHECK(dm_client_current(&c, 30001) == DM_CLIENT_DMCTL, "last wins");
    dm_client_hello(&c, DM_CLIENT_NONE, 1, 30002);
    CHECK(dm_client_current(&c, 30003) == DM_CLIENT_NONE, "cleared");
    // an unknown (future) kind shows nothing; the high byte of wIndex (flags) is not the version
    dm_client_hello(&c, 77, 0x0102, 40000);
    CHECK(dm_client_current(&c, 40001) == DM_CLIENT_NONE, "unknown kind");
    CHECK(c.version == 2, "version is the low byte");
    // the clock wraps
    dm_client_hello(&c, DM_CLIENT_TUI, 1, 0xFFFFFF00u);
    CHECK(dm_client_current(&c, 0x100) == DM_CLIENT_TUI, "across the wrap");
    CHECK(dm_client_current(&c, 0xFFFFFF00u + DM_CLIENT_TIMEOUT_MS) == DM_CLIENT_NONE, "expired across the wrap");

    CHECK(dm_client_icon(DM_CLIENT_NONE) == DM_CLIENT_ICON_NONE, "none");
    CHECK(dm_client_icon(DM_CLIENT_ANDROID) == DM_CLIENT_ICON_ANDROID, "android");
    CHECK(dm_client_icon(DM_CLIENT_DMCTL) == DM_CLIENT_ICON_PC, "dmctl");
    CHECK(dm_client_icon(DM_CLIENT_WEB) == DM_CLIENT_ICON_PC, "web");
    CHECK(dm_client_icon(DM_CLIENT_TUI) == DM_CLIENT_ICON_PC, "tui");
    CHECK(dm_client_icon_rows(DM_CLIENT_ICON_NONE) == nullptr, "no rows");
    for (dm_client_icon_t i : {DM_CLIENT_ICON_ANDROID, DM_CLIENT_ICON_PC}) {
        const char *const *rows = dm_client_icon_rows(i);
        int ink = 0;
        for (int y = 0; y < DM_CLIENT_ICON_SIZE; y++) {
            CHECK(std::strlen(rows[y]) == DM_CLIENT_ICON_SIZE, "icon %d row %d width", (int)i, y);
            for (int x = 0; x < DM_CLIENT_ICON_SIZE; x++) {
                CHECK(rows[y][x] == '#' || rows[y][x] == '.', "icon %d row %d", (int)i, y);
                ink += rows[y][x] == '#';
            }
        }
        CHECK(ink > 40, "icon %d has ink", (int)i);
    }

    // the hello is no activity of its own: a heartbeat must not light the poll pictogram
    CHECK(dm_pcact_classify(DM_REQ_CLIENT, DM_CLIENT_ANDROID) == DM_PCACT_NONE, "not an activity");
    return check_summary();
}
