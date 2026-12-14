// Host tests: status layout for tools/dmctl.py ("<BBBBIfffffIIII") and baud decoding.
#include <cstdint>
#include <cstring>

#include "check.h"
#include "dm_remote.h"

static uint32_t u32(const uint8_t *p) { return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24; }
static float f32(const uint8_t *p)
{
    uint32_t v = u32(p);
    float f;
    std::memcpy(&f, &v, 4);
    return f;
}

static void test_status_layout()
{
    dm_status_t s = {};
    s.target = 1;
    s.range = 2;
    s.flags = DM_STATUS_FLAG_INA_OK | DM_STATUS_FLAG_USB_OPEN;
    s.baud = 921600;
    s.voltage_V = 5.0f;
    s.current_A = 0.00742f;
    s.power_W = 0.0371f;
    s.charge_Ah = 1e-6f;
    s.energy_Wh = 5e-6f;
    s.elapsed_s = 3600;
    s.uart_rx = 123456;
    s.uart_tx = 42;
    s.uptime_ms = 0xDEADBEEF;
    s.backlight = 65;
    uint8_t b[DM_STATUS_SIZE + 4];
    std::memset(b, 0xAA, sizeof b);
    dm_status_pack(&s, b);
    CHECK(b[0] == DM_REMOTE_VERSION && b[1] == 1 && b[2] == 2 && b[3] == 5, "header");
    CHECK(u32(b + 4) == 921600, "baud");
    CHECK(f32(b + 8) == 5.0f && f32(b + 12) == 0.00742f && f32(b + 16) == 0.0371f, "U I P");
    CHECK(f32(b + 20) == 1e-6f && f32(b + 24) == 5e-6f, "Ah Wh");
    CHECK(u32(b + 28) == 3600 && u32(b + 32) == 123456 && u32(b + 36) == 42 && u32(b + 40) == 0xDEADBEEF, "u32 fields");
    CHECK(b[44] == 65 && DM_STATUS_SIZE == 45, "backlight byte after the 44 B of the older reply");
    CHECK(b[DM_STATUS_SIZE] == 0xAA, "does not write past the end (%d B)", DM_STATUS_SIZE);
}

static void test_baud()
{
    uint32_t b = 0;
    CHECK(dm_remote_baud(0xC200, 0x0001, &b) && b == 115200, "115200 = 0x1C200: %u", b);
    CHECK(dm_remote_baud(0x1000, 0x000E, &b) && b == 921600, "921600");
    CHECK(!dm_remote_baud(0, 0, &b), "0 Bd");
    CHECK(!dm_remote_baud(0xFFFF, 0xFFFF, &b), "garbage");
}

static void test_sampler_layout()
{
    dm_sampler_status_t s = {5000, 4998, 3, 7, 14, 0.0071f, 0.052f, 123456, 9, 321, 654321};
    uint8_t b[DM_SAMPLER_STATUS_SIZE + 2];
    std::memset(b, 0xAA, sizeof b);
    dm_sampler_status_pack(&s, b);
    CHECK(u32(b) == 5000 && u32(b + 4) == 4998 && u32(b + 8) == 3 && u32(b + 12) == 7 && u32(b + 16) == 14, "u32");
    CHECK(f32(b + 20) == 0.0071f && f32(b + 24) == 0.052f, "f32");
    CHECK(u32(b + 28) == 123456 && u32(b + 32) == 9, "stream counters");
    CHECK(u32(b + 36) == 321 && u32(b + 40) == 654321, "lcd counters");
    CHECK(b[DM_SAMPLER_STATUS_SIZE] == 0xAA, "size %d", DM_SAMPLER_STATUS_SIZE);
}

int main()
{
    test_sampler_layout();
    test_status_layout();
    test_baud();
    return check_summary();
}
