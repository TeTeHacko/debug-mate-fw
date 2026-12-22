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
    CHECK(dm_ota_begin(&o, size, 0x380000), "a begin while busy starts over");
    CHECK(o.state == DM_OTA_BUSY, "state %d", o.state);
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
    CHECK(o.state == DM_OTA_IDLE, "abort works while the task is busy too: %d", o.state);
}

// Abort from every state returns to a clean IDLE, bumps the generation, and a new begin works.
static void abort_from_every_state()
{
    for (int setup = 0; setup < 8; setup++) {
        dm_ota_t o;
        dm_ota_init(&o);
        if (setup >= 1) {
            dm_ota_begin(&o, 8192, 0x380000); // BUSY: the task prepares the slot
        }
        if (setup >= 2) {
            dm_ota_ready(&o); // READY, nothing received
        }
        if (setup == 3 || setup == 4 || setup == 5) {
            dm_ota_received(&o, DM_OTA_CHUNK);
        }
        if (setup == 4) {
            dm_ota_wrote(&o, DM_OTA_CHUNK); // between chunks
        }
        if (setup == 5) {
            dm_ota_received(&o, DM_OTA_CHUNK);
            dm_ota_wrote(&o, 2 * DM_OTA_CHUNK); // all written, before finish
        }
        if (setup == 6) {
            dm_ota_fail(&o, DM_OTA_E_WRITE, 1);
        }
        if (setup == 7) {
            dm_ota_done(&o);
        }
        uint32_t gen = o.gen;
        dm_ota_abort(&o);
        CHECK(o.state == DM_OTA_IDLE, "setup %d: state %d", setup, o.state);
        CHECK(o.size == 0 && o.received == 0 && o.written == 0 && o.err == 0, "setup %d: not clean", setup);
        CHECK(o.gen == gen + 1, "setup %d: gen %u -> %u", setup, gen, o.gen);
        CHECK(!dm_ota_finish_ok(&o) && dm_ota_expect(&o) == 0 && dm_ota_to_write(&o) == 0, "setup %d", setup);
        CHECK(dm_ota_begin(&o, 4096, 0x380000) && o.state == DM_OTA_BUSY, "setup %d: new update", setup);
        CHECK(o.gen == gen + 2, "setup %d: begin bumps gen", setup);
    }
}

// BUSY with every byte written and the finish command never taken (the host died): abort and a new begin
// recover it, whatever the task waits on.
static void finishing_wedge_recovers()
{
    dm_ota_t o;
    dm_ota_init(&o);
    dm_ota_begin(&o, 4096, 0x380000);
    dm_ota_ready(&o);
    dm_ota_received(&o, 4096);
    dm_ota_wrote(&o, 4096);
    dm_ota_finishing(&o);
    CHECK(o.state == DM_OTA_BUSY && o.written == o.size, "wedged state");
    CHECK(dm_ota_begin(&o, 12288, 0x380000), "a begin replaces it");
    CHECK(o.state == DM_OTA_BUSY && o.size == 12288 && o.received == 0 && o.written == 0, "fresh");
    dm_ota_finishing(&o);
    dm_ota_abort(&o);
    CHECK(o.state == DM_OTA_IDLE, "abort frees it: %d", o.state);
}

// ready() is only valid from BUSY: an abort while the task erases the slot stays IDLE.
static void ready_after_abort_stays_idle()
{
    dm_ota_t o;
    dm_ota_init(&o);
    dm_ota_begin(&o, 4096, 0x380000);
    dm_ota_abort(&o);
    dm_ota_ready(&o);
    CHECK(o.state == DM_OTA_IDLE, "state %d", o.state);
    dm_ota_begin(&o, 0x380001, 0x380000);
    dm_ota_ready(&o);
    CHECK(o.state == DM_OTA_ERROR, "an error stays: %d", o.state);
}

static void watchdog()
{
    dm_ota_t o;
    dm_ota_init(&o);
    dm_ota_touch(&o, 1000);
    CHECK(!dm_ota_expire(&o, 1000 + 5 * DM_OTA_TIMEOUT_MS), "idle: nothing to abort");
    dm_ota_begin(&o, 4096, 0x380000);
    dm_ota_touch(&o, 5000);
    CHECK(!dm_ota_expire(&o, 5000 + DM_OTA_TIMEOUT_MS - 1) && o.state == DM_OTA_BUSY, "not yet");
    CHECK(dm_ota_expire(&o, 5000 + DM_OTA_TIMEOUT_MS) && o.state == DM_OTA_IDLE, "BUSY silent for 10 s");

    // all written, no FINISH: READY times out too; progress restarts the clock
    dm_ota_begin(&o, 4096, 0x380000);
    dm_ota_touch(&o, 20000);
    dm_ota_ready(&o);
    dm_ota_received(&o, 4096);
    dm_ota_touch(&o, 28000);
    CHECK(!dm_ota_expire(&o, 30000), "progress restarted the clock");
    CHECK(dm_ota_expire(&o, 28000 + DM_OTA_TIMEOUT_MS) && o.state == DM_OTA_IDLE, "READY silent for 10 s");

    // an ERROR is left alone (the host reads it)
    dm_ota_begin(&o, 4096, 0x380000);
    dm_ota_fail(&o, DM_OTA_E_WRITE, 1);
    CHECK(!dm_ota_expire(&o, 100 * DM_OTA_TIMEOUT_MS) && o.state == DM_OTA_ERROR, "error stays");

    // the 32-bit millisecond clock wraps
    dm_ota_begin(&o, 4096, 0x380000);
    dm_ota_touch(&o, UINT32_MAX - 100);
    CHECK(!dm_ota_expire(&o, UINT32_MAX), "before the wrap");
    CHECK(dm_ota_expire(&o, DM_OTA_TIMEOUT_MS), "after the wrap");
}

// the status tells whether the running image is confirmed; an update's begin / abort leave it alone
static void pending_flag()
{
    dm_ota_t o;
    dm_ota_init(&o);
    uint8_t s[DM_OTA_STATUS_SIZE];
    dm_ota_status_pack(&o, s);
    CHECK(s[2] == 0, "confirmed by default");
    o.pending = 1;
    dm_ota_status_pack(&o, s);
    CHECK(s[2] == 1 && s[3] == 0, "pending");
    dm_ota_begin(&o, 100, 1000);
    dm_ota_abort(&o);
    dm_ota_status_pack(&o, s);
    CHECK(s[2] == 1, "a begin / abort does not confirm");
}

static void test_boot_gate()
{
    dm_ota_boot_t gate = DM_OTA_BOOT_IDLE;
    CHECK(dm_ota_boot_claim(&gate, DM_OTA_BOOT_COMMIT), "first commit");
    CHECK(!dm_ota_boot_claim(&gate, DM_OTA_BOOT_ROM) && gate == DM_OTA_BOOT_COMMIT, "ROM waits on commit");
    gate = DM_OTA_BOOT_IDLE; // a commit failure allows a recovery reset
    CHECK(dm_ota_boot_claim(&gate, DM_OTA_BOOT_ROM), "ROM reset after commit");
    CHECK(!dm_ota_boot_claim(&gate, DM_OTA_BOOT_COMMIT) && gate == DM_OTA_BOOT_ROM, "commit waits on ROM");
}

int main()
{
    test_boot_gate();
    pending_flag();
    full_update();
    errors();
    abort_from_every_state();
    finishing_wedge_recovers();
    ready_after_abort_stays_idle();
    watchdog();
    return check_summary();
}
