/*
 * Target identification: which board sits in the XIAO socket and what it runs.
 *
 *  - SWD probe (run inside the DAP task between host sessions, dap_run_exclusive): DP IDCODE,
 *    the Cortex-M core (CPUID), on nRF52 the FICR (part, package, memories, device id) and a scan of
 *    the flash for the bootloader and firmware versions (dm_verscan: the Adafruit UF2 bootloader,
 *    MeshCore TTH builds). Read-only, the core is not
 *    halted; afterwards the debug power-up request is cleared (left set, an nRF52 draws ~1 mA more
 *    and System OFF is only emulated).
 *  - UART: lines from the target are parsed (dm_target_uart_line): the ESP ROM banner and the
 *    ESP-IDF bootloader identify boards without SWD — when the bridge listens on the XIAO pins at
 *    the moment the board boots.
 *  - Pin state on request (the board page, dmctl pins): the nRF52840's GPIO and peripheral pin
 *    selection registers (dm_nrfpins), read like the probe — the core keeps running.
 *  - Presence from the measured current: a jump above PRESENT_A (a board was inserted) triggers a
 *    probe after it has booted; a drop below ABSENT_A clears what was known. Also probed at boot
 *    and on request (dmctl target).
 */
#include "target.h"
#include "port.h"

#include <stdio.h>
#include <string.h>

#include "DAP.h"
#include "DAP_config.h"
#include "bridge.h"
#include "dap_usb.h"
#include "dm_nrfpins.h"
#include "dm_target.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "power.h"

static const char *TAG = "target";

#define PRESENT_A 100e-6   /* above: a board is in the socket */
#define ABSENT_A 20e-6     /* below: it is gone (an empty socket reads ~0.5 µA) */
#define DEBOUNCE_TICKS 4   /* × 250 ms */
#define BOOT_SETTLE_MS 1500
#define SWD_HZ 2000000
#define SCAN_FROM 0x00020000u /* past the SoftDevice: where nRF52 applications start */
#define SCAN_TO 0x000F4000u   /* below the Adafruit bootloader */
#define BL_FROM SCAN_TO       /* the Adafruit bootloader (up to the end of flash) */

static SemaphoreHandle_t s_lock;
static target_info_t s_info;
static volatile bool s_probe_req;

/* ── SWD through CMSIS-DAP commands (inside the DAP task) ─────────────────── */

static uint8_t q[DAP_PACKET_SIZE], a[DAP_PACKET_SIZE];

static bool cmd(void)
{
    a[0] = 0xFF;
    dap_exec(q, a);
    return a[0] == q[0];
}

static void put32(uint8_t *p, uint32_t v)
{
    p[0] = (uint8_t)v;
    p[1] = (uint8_t)(v >> 8);
    p[2] = (uint8_t)(v >> 16);
    p[3] = (uint8_t)(v >> 24);
}

static uint32_t get32(const uint8_t *p)
{
    return p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

static void seq(uint8_t bits, const uint8_t *data, size_t n)
{
    q[0] = ID_DAP_SWJ_Sequence;
    q[1] = bits;
    memcpy(q + 2, data, n);
    cmd();
}

/* One DP/AP register transfer; request bits: APnDP, RnW, A[3:2]. */
static bool xfer(bool ap, bool read, uint8_t addr, uint32_t *v)
{
    q[0] = ID_DAP_Transfer;
    q[1] = 0; /* DAP index */
    q[2] = 1;
    q[3] = (uint8_t)((ap ? DAP_TRANSFER_APnDP : 0) | (read ? DAP_TRANSFER_RnW : 0) | (addr & 0x0C));
    if (!read) {
        put32(q + 4, *v);
    }
    if (!cmd() || a[1] != 1 || (a[2] & 0x07) != DAP_TRANSFER_OK) {
        return false;
    }
    if (read) {
        *v = get32(a + 3);
    }
    return true;
}

static bool dp_w(uint8_t addr, uint32_t v)
{
    return xfer(false, false, addr, &v);
}

static bool ap_w(uint8_t addr, uint32_t v)
{
    return xfer(true, false, addr, &v);
}

static bool mem32(uint32_t addr, uint32_t *v)
{
    return ap_w(0x04, addr) && xfer(true, true, 0x0C, v); /* TAR, DRW */
}

/* Up to 15 words from addr (one 64-byte DAP packet) into out. */
/* TAR auto-increment is only guaranteed within a 1 KB block (ADIv5): a read across a 1 KB boundary
 * wrapped back to its start — the UF2 bootloader version at 0xFBFEC read as "0.11.k". */
static bool mem_block(uint32_t addr, uint8_t *out, uint16_t words)
{
    while (words) {
        uint16_t n = (uint16_t)((0x400u - (addr & 0x3FFu)) / 4u);
        n = n < words ? n : words;
        if (!ap_w(0x04, addr)) {
            return false;
        }
        q[0] = ID_DAP_TransferBlock;
        q[1] = 0;
        q[2] = (uint8_t)n;
        q[3] = (uint8_t)(n >> 8);
        q[4] = DAP_TRANSFER_APnDP | DAP_TRANSFER_RnW | 0x0C; /* DRW */
        if (!cmd() || (a[1] | a[2] << 8) != n || (a[3] & 0x07) != DAP_TRANSFER_OK) {
            return false;
        }
        memcpy(out, a + 4, n * 4u);
        out += n * 4u;
        addr += n * 4u;
        words -= n;
    }
    return true;
}

/* Connect, line reset and read the DP IDCODE; on success power the debug domain up and select
 * AP0 with 32-bit auto-increment access. Returns whether the target answered; *mem whether its
 * memory is readable. */
static bool swd_open(uint32_t *idcode, bool *mem)
{
    q[0] = ID_DAP_Connect;
    q[1] = DAP_PORT_SWD;
    cmd();
    q[0] = ID_DAP_SWJ_Clock;
    put32(q + 1, SWD_HZ);
    cmd();
    q[0] = ID_DAP_TransferConfigure;
    q[1] = 0; /* idle cycles */
    q[2] = 100;
    q[3] = 0; /* WAIT retries */
    q[4] = 0;
    q[5] = 0; /* match retries */
    cmd();
    static const uint8_t ones[7] = {0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF};
    static const uint8_t jtag2swd[2] = {0x9E, 0xE7}, idle[1] = {0};
    seq(51, ones, sizeof ones);
    seq(16, jtag2swd, sizeof jtag2swd);
    seq(51, ones, sizeof ones);
    seq(8, idle, sizeof idle);

    uint32_t v = 0;
    *mem = false;
    if (!xfer(false, true, 0x00, idcode)) { /* DP IDCODE */
        return false;
    }
    dp_w(0x00, 0x1E);       /* ABORT: clear sticky errors */
    dp_w(0x04, 0x50000000); /* CTRL/STAT: CSYSPWRUPREQ | CDBGPWRUPREQ */
    bool up = false;
    for (int i = 0; i < 20 && !up; i++) {
        up = xfer(false, true, 0x04, &v) && (v & 0xA0000000u) == 0xA0000000u;
    }
    dp_w(0x08, 0); /* SELECT: AP0, bank 0 */
    *mem = up && ap_w(0x00, 0x23000012); /* CSW 32 bit, auto-increment */
    return true;
}

/* Power the debug domain down again (left up, an nRF52 draws ~1 mA more and System OFF is only
 * emulated) and release the lines. */
static void swd_close(bool answered)
{
    if (answered) {
        dp_w(0x04, 0);
    }
    q[0] = ID_DAP_Disconnect;
    cmd();
}


/* The probe's flash scans run in the DAP task (priority 10) for up to seconds. While the port's
 * sampler runs (on the same core, lower priority, ~35 % of it) every 5 ms of SWD work is followed
 * by 5 ms for the others: a scan without pauses made the sampler's DMA ring overrun (~0.4 s of
 * samples lost). Without the sampler the probe runs at full speed. */
static void probe_breathe(void)
{
    static int64_t last;
    if (!port_sampling()) {
        return;
    }
    int64_t now = esp_timer_get_time();
    if (now - last > 5000) {
        vTaskDelay(pdMS_TO_TICKS(5));
        last = esp_timer_get_time();
    }
}

static void probe_job(void *arg)
{
    target_info_t *r = arg;
    int64_t t0 = esp_timer_get_time();
    bool mem = false;
    r->swd = swd_open(&r->idcode, &mem);
    if (r->swd) {
        mem = mem && mem32(0xE000ED00, &r->cpuid);
        const char *core = mem ? dm_target_core_name(r->cpuid) : NULL;
        if (!mem) {
            snprintf(r->chip, sizeof r->chip, "SWD target (memory not readable, protected?)");
        } else {
            uint32_t part = 0, variant = 0, package = 0, ram = 0, flash = 0;
            bool ficr = mem32(0x10000100, &part) && mem32(0x10000104, &variant) && mem32(0x10000108, &package) &&
                        mem32(0x1000010C, &ram) && mem32(0x10000110, &flash) && mem32(0x10000060, &r->deviceid[0]) &&
                        mem32(0x10000064, &r->deviceid[1]);
            if (!(ficr && dm_target_nrf52_name(part, variant, package, ram, flash, r->chip, sizeof r->chip))) {
                snprintf(r->chip, sizeof r->chip, "%s", core ? core : "unknown Cortex-M");
                r->deviceid[0] = r->deviceid[1] = 0;
            } else {
                /* Bootloader version (its region is small: scanned first), then the firmware
                 * version in the application flash; each scan stops at the first version found or
                 * when the host wants the DAP. */
                uint8_t buf[60];
                bool interrupted = false;
                dm_verscan_t vs;
                dm_verscan_init(&vs);
                for (uint32_t addr = BL_FROM; addr < flash * 1024u && !vs.bootloader[0]; addr += sizeof buf) {
                    if (dap_host_waiting()) {
                        interrupted = true;
                        break;
                    }
                    probe_breathe();
                    if (!mem_block(addr, buf, sizeof buf / 4)) {
                        break;
                    }
                    dm_verscan_feed(&vs, buf, sizeof buf);
                }
                memcpy(r->bootloader, vs.bootloader, sizeof r->bootloader);
                dm_verscan_init(&vs);
                uint32_t end = SCAN_TO < flash * 1024u ? SCAN_TO : flash * 1024u;
                /* Only the application the MBR starts: without the MBR the image at 0x0 runs and an
                 * older firmware it did not erase may still lie above it (not running). */
                uint32_t w0 = 0, magic = 0, sd = 0;
                uint32_t from = mem32(0x0, &w0) && mem32(0x3004, &magic) && mem32(0x3008, &sd)
                                    ? dm_target_nrf52_app(w0, magic, sd)
                                    : SCAN_FROM;
                if (from == 0) {
                    end = 0; /* nothing to scan */
                }
                for (uint32_t addr = from; addr < end && !dm_verscan_found(&vs) && !interrupted; addr += sizeof buf) {
                    if (dap_host_waiting()) {
                        interrupted = true;
                        break;
                    }
                    probe_breathe();
                    if (!mem_block(addr, buf, sizeof buf / 4)) {
                        break;
                    }
                    dm_verscan_feed(&vs, buf, sizeof buf);
                }
                dm_verscan_result(&vs, r->firmware, sizeof r->firmware);
                if (from == 0) {
                    snprintf(r->firmware, sizeof r->firmware, "own image at 0x0 (no MBR)");
                }
                r->interrupted = interrupted && !dm_verscan_found(&vs);
            }
        }
    }
    swd_close(r->swd);
    r->probe_ms = (uint32_t)((esp_timer_get_time() - t0) / 1000);
}

/* ── pin state (nRF52840 XIAO) ───────────────────────────────────────────── */

typedef struct {
    uint32_t vals[96];
    bool ok;
} pins_read_t;

static void pins_job(void *arg)
{
    pins_read_t *r = arg;
    uint32_t idcode;
    bool mem = false;
    bool answered = swd_open(&idcode, &mem);
    r->ok = answered && mem;
    for (size_t i = 0; r->ok && i < dm_nrfpins_count; i++) {
        r->ok = mem32(dm_nrfpins_addr[i], &r->vals[i]);
    }
    swd_close(answered);
}

static dm_nrf_pin_t s_pins[DM_NRF_PINS];
static int64_t s_pins_us; /* when s_pins was read; 0 = never / not available */
static volatile bool s_pins_req;

void target_request_pins(void)
{
    s_pins_req = true;
}

bool target_get_pins(dm_nrf_pin_t out[DM_NRF_PINS], uint32_t *age_ms)
{
    if (!s_lock) {
        return false;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    bool ok = s_pins_us != 0;
    if (ok) {
        memcpy(out, s_pins, sizeof s_pins);
        *age_ms = (uint32_t)((esp_timer_get_time() - s_pins_us) / 1000);
    }
    xSemaphoreGive(s_lock);
    return ok;
}

/* Only an nRF52840 (the XIAO's chip): the register map and the D-pin wiring are its own. */
static void read_pins(void)
{
    static pins_read_t r;
    xSemaphoreTake(s_lock, portMAX_DELAY);
    bool nrf = s_info.swd && strncmp(s_info.chip, "nRF52840", 8) == 0;
    xSemaphoreGive(s_lock);
    _Static_assert(sizeof r.vals / sizeof r.vals[0] >= 84, "dm_nrfpins_count");
    if (!nrf || dm_nrfpins_count > sizeof r.vals / sizeof r.vals[0]) {
        return;
    }
    memset(&r, 0, sizeof r);
    if (!dap_run_exclusive(pins_job, &r, 2000) || !r.ok) {
        return;
    }
    dm_nrf_pin_t p[DM_NRF_PINS];
    dm_nrfpins_decode(r.vals, p);
    xSemaphoreTake(s_lock, portMAX_DELAY);
    memcpy(s_pins, p, sizeof s_pins);
    s_pins_us = esp_timer_get_time();
    xSemaphoreGive(s_lock);
}

/* ── state ─────────────────────────────────────────────────────────────── */

void target_get(target_info_t *out)
{
    if (!s_lock) { /* a vendor request before target_init(): nothing known yet */
        memset(out, 0, sizeof *out);
        return;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    *out = s_info;
    xSemaphoreGive(s_lock);
}

void target_request_probe(void)
{
    s_probe_req = true;
}

static void run_probe(void)
{
    static target_info_t r; /* filled in the DAP task */
    memset(&r, 0, sizeof r);
    xSemaphoreTake(s_lock, portMAX_DELAY);
    s_info.state = TARGET_PROBING;
    xSemaphoreGive(s_lock);
    bool ran = dap_run_exclusive(probe_job, &r, 20000);
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (ran && r.interrupted && s_info.deviceid[0] == r.deviceid[0] && s_info.deviceid[1] == r.deviceid[1]) {
        s_info.state = TARGET_BUSY; /* same board, scan cut short by the host: keep what we knew, retry */
    } else if (ran) {
        s_info.swd = r.swd;
        s_info.idcode = r.idcode;
        s_info.cpuid = r.cpuid;
        s_info.deviceid[0] = r.deviceid[0];
        s_info.deviceid[1] = r.deviceid[1];
        s_info.probe_ms = r.probe_ms;
        memcpy(s_info.chip, r.chip, sizeof s_info.chip);
        memcpy(s_info.firmware, r.firmware, sizeof s_info.firmware);
        memcpy(s_info.bootloader, r.bootloader, sizeof s_info.bootloader);
        s_info.state = r.interrupted ? TARGET_BUSY : TARGET_DONE;
    } else {
        s_info.state = TARGET_BUSY;
    }
    xSemaphoreGive(s_lock);
    ESP_LOGI(TAG, "probe: %s swd=%d idcode=%08lx %s | %s | %s (%lu ms)", ran ? "done" : "host busy", r.swd,
             (unsigned long)r.idcode, r.chip, r.bootloader, r.firmware, (unsigned long)r.probe_ms);
}

/* Forget what was identified; `present` is set under the same lock. */
static void reset_identity(bool present)
{
    xSemaphoreTake(s_lock, portMAX_DELAY);
    memset(&s_info, 0, sizeof s_info);
    s_info.present = present;
    s_pins_us = 0;
    xSemaphoreGive(s_lock);
}

/* New complete UART lines since the last call → dm_target_uart_line. */
static void scan_uart(void)
{
    static long long last_seq = -1;
    dm_sb_line_t l;
    uint32_t seq_no;
    /* Every complete line since the last call, oldest first: a board's FW-ID can be followed within
     * one tick by dozens of sniffed I2C lines (it scans its bus at boot) — taking only the newest
     * few skipped it. Lines that arrive meanwhile shift `back`: those are seen next time. */
    uint32_t n = 0;
    while (n < 2000 && bridge_log_line(n + 1, &l, &seq_no) && (long long)seq_no > last_seq) {
        n++;
    }
    for (uint32_t back = n; back >= 1; back--) {
        if (!bridge_log_line(back, &l, &seq_no) || (long long)seq_no <= last_seq) {
            continue;
        }
        last_seq = seq_no;
        dm_target_uart_t u;
        xSemaphoreTake(s_lock, portMAX_DELAY);
        memcpy(u.chip, s_info.uart_chip, sizeof u.chip);
        memcpy(u.firmware, s_info.uart_firmware, sizeof u.firmware);
        memcpy(u.bootloader, s_info.uart_bootloader, sizeof u.bootloader);
        if (dm_target_uart_line(l.text, l.len, &u)) {
            memcpy(s_info.uart_chip, u.chip, sizeof u.chip);
            memcpy(s_info.uart_firmware, u.firmware, sizeof u.firmware);
            memcpy(s_info.uart_bootloader, u.bootloader, sizeof u.bootloader);
        }
        xSemaphoreGive(s_lock);
    }
}

static void target_task(void *arg)
{
    (void)arg;
    int64_t probe_at = esp_timer_get_time() + 3000000; /* once after boot */
    int above = 0, below = 0;
    for (;;) {
        vTaskDelay(pdMS_TO_TICKS(250));
        int64_t now = esp_timer_get_time();
        power_snapshot_t p;
        power_get(&p);
        bool was = s_info.present;
        above = p.ina_ok && p.current_A > PRESENT_A ? above + 1 : 0;
        below = p.ina_ok && p.current_A < ABSENT_A ? below + 1 : 0;
        if (!was && above >= DEBOUNCE_TICKS) {
            reset_identity(true);
            probe_at = now + BOOT_SETTLE_MS * 1000LL; /* let it boot first */
        } else if (was && below >= DEBOUNCE_TICKS) {
            reset_identity(false);
        }
        if (s_probe_req) {
            s_probe_req = false;
            probe_at = now;
        }
        if (probe_at && now >= probe_at) {
            probe_at = 0;
            run_probe();
            if (s_info.state == TARGET_BUSY) {
                probe_at = now + 5000000; /* the host is debugging: try again later */
            }
        }
        if (s_pins_req && s_info.state != TARGET_PROBING) {
            s_pins_req = false;
            read_pins();
        }
        scan_uart();
    }
}

void target_init(void)
{
    s_lock = xSemaphoreCreateMutex();
}

void target_start(void)
{
    xTaskCreatePinnedToCore(target_task, "target", 4096, NULL, 2, NULL, 0);
}
