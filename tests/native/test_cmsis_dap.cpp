// The vendored ARM CMSIS-DAP core (components/cmsis_dap/vendor) on the host, against mocked pins
// (cmsis_dap_host/DAP_config.h): our fixes of its DAP_Delay and DAP_SWJ_Pins.
#include <csignal>
#include <cstdint>
#include <cstring>
#include <sys/time.h>
#include <unistd.h>

#include "DAP_config.h"
#include "DAP.h"
#include "dap_packet.h"
#include "check.h"

extern "C" {
uint32_t host_swclk, host_swdio, host_nreset;
uint32_t host_nreset_stuck;
uint32_t host_timestamp_reads;
}

static void on_alarm(int)
{
    static const char msg[] = "FAIL: DAP command used over 0.25 s of CPU (hang)\n";
    (void)!write(1, msg, sizeof msg - 1);
    _exit(1);
}

// A hang guard on the process's CPU time, not wall time (a busy CI machine does not trip it): the
// unfixed DAP_Delay(0) spins 2^32 iterations (~0.8 s even on a fast x86, ~53 s on the S3).
static void cpu_alarm(long usec)
{
    itimerval t = {};
    t.it_value.tv_usec = usec;
    setitimer(ITIMER_VIRTUAL, &t, nullptr);
}

static uint32_t command(const uint8_t *req, uint8_t *resp)
{
    cpu_alarm(250000);
    uint32_t n = DAP_ProcessCommand(req, resp);
    cpu_alarm(0);
    return n;
}

static void test_delay_zero()
{
    // DAP_Delay with 0 µs: PIN_DELAY_SLOW decrements before testing, so 0 wrapped to 2^32
    // iterations (~53 s on the S3). It must return at once with DAP_OK.
    const uint8_t req[] = {ID_DAP_Delay, 0x00, 0x00};
    uint8_t resp[DAP_PACKET_SIZE] = {};
    uint32_t n = command(req, resp);
    CHECK(n == ((3U << 16) | 2U), "len 0x%x", n);
    CHECK(resp[0] == ID_DAP_Delay && resp[1] == DAP_OK, "resp %02x %02x", resp[0], resp[1]);

    const uint8_t req1[] = {ID_DAP_Delay, 0x01, 0x00};  // 1 µs still delays (and returns)
    n = command(req1, resp);
    CHECK(resp[1] == DAP_OK, "1 us: resp %02x", resp[1]);
}

static uint8_t swj_pins(uint8_t value, uint8_t select, uint32_t wait_us)
{
    const uint8_t req[] = {ID_DAP_SWJ_Pins, value, select, (uint8_t)wait_us, (uint8_t)(wait_us >> 8),
                           (uint8_t)(wait_us >> 16), (uint8_t)(wait_us >> 24)};
    uint8_t resp[DAP_PACKET_SIZE] = {};
    host_timestamp_reads = 0;
    command(req, resp);
    return resp[1];
}

static void test_swj_pins_wait_masks_value()
{
    // Set SWCLK and wait for it, with nRESET's bit also set in `value` (only SWCLK selected):
    // the pin reads back 1 at once, so the wait ends at once. Upstream compared value >> n
    // unmasked (here 0b100001 >> 0), which never equals the pin, and waited the full timeout.
    const uint8_t swclk = 1U << DAP_SWJ_SWCLK_TCK, nreset = 1U << DAP_SWJ_nRESET;
    uint8_t pins = swj_pins(swclk | nreset, swclk, 1000000U);
    CHECK(host_timestamp_reads < 10, "SWCLK wait: %u ticks (timeout 1000000)", host_timestamp_reads);
    CHECK(pins & swclk, "pins 0x%02x", pins);

    // SWDIO (bit 1) with nRESET (bit 7) also set in `value`.
    swj_pins(nreset | (1U << DAP_SWJ_SWDIO_TMS), 1U << DAP_SWJ_SWDIO_TMS, 1000000U);
    CHECK(host_timestamp_reads < 10, "SWDIO wait: %u ticks", host_timestamp_reads);

    // A wait that cannot be met still runs into its timeout: nRESET driven low, held high.
    host_nreset_stuck = 1U;
    pins = swj_pins(0, nreset, 100U);
    host_nreset_stuck = 0U;
    CHECK(host_timestamp_reads >= 100 && host_timestamp_reads < 110, "stuck nRESET: %u ticks",
          host_timestamp_reads);
    CHECK(pins & nreset, "pins 0x%02x", pins);
}

static void test_usb_packet_lengths()
{
    uint8_t reply[DAP_PACKET_SIZE] = {};
    const uint8_t info[] = {ID_DAP_Info, DAP_ID_PACKET_SIZE};
    CHECK(dm_dap_packet(info, sizeof info, reply) == 4 && reply[2] == DAP_PACKET_SIZE, "packet size info");
    CHECK(dm_dap_packet(info, 1, reply) == 1 && reply[0] == ID_DAP_Invalid, "truncated info");
    const uint8_t batch[] = {ID_DAP_ExecuteCommands, 2, ID_DAP_Info, DAP_ID_PACKET_COUNT, ID_DAP_Disconnect};
    CHECK(dm_dap_packet(batch, sizeof batch, reply) == 7 && reply[1] == 2, "complete batch");
    CHECK(dm_dap_packet(batch, sizeof batch - 1, reply) == 1 && reply[0] == ID_DAP_Invalid, "truncated batch");
    uint8_t swd[DAP_PACKET_SIZE] = {ID_DAP_SWD_Sequence, 8};
    for (unsigned i = 0; i < 7; ++i) {
        swd[2 + i] = SWD_SEQUENCE_DIN; // 8 bytes of capture per sequence
    }
    swd[9] = SWD_SEQUENCE_DIN | 48;
    DAP_Data.clock_delay = 1; // keep the host's mocked clock loop finite
    cpu_alarm(250000);
    size_t n = dm_dap_packet(swd, sizeof swd, reply);
    cpu_alarm(0);
    CHECK(n == sizeof reply && reply[1] == DAP_OK, "full-sized reply");
}

int main()
{
    test_usb_packet_lengths();
    std::signal(SIGVTALRM, on_alarm);
    DAP_Setup();
    test_delay_zero();
    test_swj_pins_wait_masks_value();
    return check_summary();
}
