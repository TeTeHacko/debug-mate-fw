// dm_ota: the order of an update over USB (two receive buffers) and its status.
#include "check.h"

extern "C" {
#include "dm_ota.h"
}

static void full_update()
{
    dm_ota_t o;
    dm_ota_init(&o);
    CHECK(o.state == DM_OTA_IDLE, "state %d", o.state);
    CHECK(dm_ota_expect(&o) == 0, "nothing begun");
    const uint32_t size = 3 * DM_OTA_CHUNK + 100;
    CHECK(dm_ota_begin(&o, size, 0x380000), "begin");
    CHECK(o.state == DM_OTA_BUSY, "state %d", o.state);
    CHECK(!dm_ota_begin(&o, size, 0x380000), "the task is still erasing");
    CHECK(dm_ota_expect(&o) == 0, "not ready yet");
    dm_ota_ready(&o);
    CHECK(dm_ota_to_write(&o) == 0, "nothing received");
    CHECK(!dm_ota_finish_ok(&o), "nothing written");

    // two chunks fill both buffers, the third waits for a write
    CHECK(dm_ota_expect(&o) == DM_OTA_CHUNK, "%u", dm_ota_expect(&o));
    dm_ota_received(&o, DM_OTA_CHUNK);
    CHECK(dm_ota_expect(&o) == DM_OTA_CHUNK, "%u", dm_ota_expect(&o));
    dm_ota_received(&o, DM_OTA_CHUNK);
    CHECK(dm_ota_expect(&o) == 0, "both buffers full: %u", dm_ota_expect(&o));
    CHECK(dm_ota_to_write(&o) == DM_OTA_CHUNK, "%u", dm_ota_to_write(&o));
    dm_ota_wrote(&o, DM_OTA_CHUNK);
    CHECK(dm_ota_expect(&o) == DM_OTA_CHUNK, "a buffer is free: %u", dm_ota_expect(&o));
    dm_ota_received(&o, DM_OTA_CHUNK);
    CHECK(dm_ota_expect(&o) == 0, "%u", dm_ota_expect(&o));
    dm_ota_wrote(&o, dm_ota_to_write(&o));
    CHECK(dm_ota_expect(&o) == 100, "the last, short chunk: %u", dm_ota_expect(&o));
    dm_ota_received(&o, 100);
    CHECK(dm_ota_expect(&o) == 0, "all received: %u", dm_ota_expect(&o));
    CHECK(!dm_ota_finish_ok(&o), "not all written");
    CHECK(dm_ota_to_write(&o) == DM_OTA_CHUNK, "%u", dm_ota_to_write(&o));
    dm_ota_wrote(&o, DM_OTA_CHUNK);
    CHECK(dm_ota_to_write(&o) == 100, "%u", dm_ota_to_write(&o));
    dm_ota_wrote(&o, 100);
    CHECK(dm_ota_to_write(&o) == 0, "%u", dm_ota_to_write(&o));
    CHECK(dm_ota_finish_ok(&o), "written %u", o.written);
    dm_ota_finishing(&o);
    CHECK(o.state == DM_OTA_BUSY && !dm_ota_finish_ok(&o), "state %d", o.state);
    dm_ota_done(&o);
    CHECK(o.state == DM_OTA_DONE, "state %d", o.state);

    uint8_t s[DM_OTA_STATUS_SIZE];
    dm_ota_status_pack(&o, s);
    CHECK(s[0] == DM_OTA_DONE && s[1] == 0 && s[2] == 0 && s[3] == 0, "%d %d", s[0], s[1]);
    CHECK(s[4] == (uint8_t)size && s[5] == (uint8_t)(size >> 8) && s[6] == 0 && s[7] == 0, "size");
    CHECK(s[8] == s[4] && s[9] == s[5], "written");
}

static void errors()
{
    dm_ota_t o;
    dm_ota_init(&o);
    CHECK(dm_ota_begin(&o, 0x380001, 0x380000), "accepted, but fails");
    CHECK(o.state == DM_OTA_ERROR && o.err == DM_OTA_E_SIZE, "state %d err %d", o.state, o.err);
    CHECK(dm_ota_begin(&o, 0, 0x380000), "empty");
    CHECK(o.state == DM_OTA_ERROR && o.err == DM_OTA_E_SIZE, "state %d err %d", o.state, o.err);

    CHECK(dm_ota_begin(&o, 10, 0x380000), "an error is cleared by a new begin");
    CHECK(o.state == DM_OTA_BUSY && o.err == DM_OTA_OK, "state %d err %d", o.state, o.err);
    dm_ota_ready(&o);
    dm_ota_received(&o, 10);
    dm_ota_fail(&o, DM_OTA_E_WRITE, 0x105);
    CHECK(o.state == DM_OTA_ERROR && o.esp_err == 0x105, "state %d", o.state);
    CHECK(dm_ota_expect(&o) == 0 && dm_ota_to_write(&o) == 0, "nothing after an error");
    uint8_t s[DM_OTA_STATUS_SIZE];
    dm_ota_status_pack(&o, s);
    CHECK(s[0] == DM_OTA_ERROR && s[1] == DM_OTA_E_WRITE && s[12] == 0x05 && s[13] == 0x01, "status");

    dm_ota_abort(&o);
    CHECK(o.state == DM_OTA_IDLE, "state %d", o.state);
    CHECK(dm_ota_begin(&o, 10, 0x380000), "begin");
    dm_ota_abort(&o);
    CHECK(o.state == DM_OTA_BUSY, "not aborted while the task works: %d", o.state);
}

int main()
{
    full_update();
    errors();
    return check_summary();
}
