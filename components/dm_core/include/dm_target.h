/*
 * dm_target — identifying the board in the XIAO socket (pure logic, host-tested):
 *
 *  - dm_target_core_name(): Cortex-M core from the SCB CPUID register read over SWD.
 *  - dm_target_nrf52_name(): nRF52 part / package / memories from its FICR.
 *  - dm_target_nrf52_app(): where the running application starts (Nordic MBR + SoftDevice or not).
 *  - dm_verscan_*: streaming search of firmware version strings in flash read in chunks
 *    (a match may straddle chunk boundaries).
 *  - dm_target_uart_line(): what a target says about itself on the UART at boot (ESP ROM banner,
 *    ESP-IDF bootloader, firmware banners).
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* "Cortex-M4", "Cortex-M0+", "Cortex-M33", … from CPUID (0xE000ED00); NULL if not a known ARM core. */
const char *dm_target_core_name(uint32_t cpuid);

/* nRF52 FICR INFO block (0x10000100…): PART, VARIANT (4 ASCII chars, big endian), PACKAGE, RAM and
 * FLASH in KB. Writes e.g. "nRF52840-QIAA, 1024 KB flash, 256 KB RAM"; false if PART is not an
 * nRF52 part (then the chip is not an nRF52 or its FICR is not readable). */
bool dm_target_nrf52_name(uint32_t part, uint32_t variant, uint32_t package, uint32_t ram_kb, uint32_t flash_kb,
                          char *out, size_t cap);

/* Where an nRF52's application starts, from WORD0 (flash 0x0, the initial stack pointer), SD_MAGIC
 * and SD_SIZE (0x3004 / 0x3008, the SoftDevice info structure). With the Nordic MBR at 0x0 (its
 * fixed stack 0x20000400) and a SoftDevice, the application starts right after the SoftDevice
 * (returned). 0: no MBR — the image at 0x0 is the firmware itself, and whatever lies above it (an
 * earlier firmware a small image did not erase) does not run, so it must not be reported. */
uint32_t dm_target_nrf52_app(uint32_t word0, uint32_t sd_magic, uint32_t sd_size);

/* Firmware version search over flash read in arbitrary chunks. Recognized:
 *  - MeshCore TTH builds: "v<maj>.<min>.<patch>-tth<7 hex>" with an optional '+' (dirty tree)
 *    — the FIRMWARE_VERSION stamped by tools/build_version.py of the fork;
 *  - otherwise the presence of the string "MeshCore" (upstream builds carry no unique version);
 *  - the Adafruit nRF52 bootloader (XIAO nRF52840): "UF2 Bootloader <version>" (its INFO_UF2.TXT)
 *    → dm_verscan_t.bootloader "UF2 0.11.0-10-g307cfeb";
 *  - any firmware that carries "FW-ID: <name> <version>" (the string it also prints on its UART
 *    for the Mate, ended by a NUL / CR / LF): "xiao-console v0.3.0" (tools/xiao-console).
 * The first TTH version / FW-ID / bootloader found wins. */
#define DM_VERSCAN_MAX 32
#define DM_VERSCAN_FWID 47 /* an FW-ID: name + version, as long as the UART path takes */
#define DM_VERSCAN_TAIL 56 /* longest match: "FW-ID: " + 47 characters + end */
typedef struct {
    char tail[DM_VERSCAN_TAIL]; /* end of the previous chunk (matches across boundaries) */
    size_t tail_len;
    char version[DM_VERSCAN_MAX + 1];
    char bootloader[DM_VERSCAN_MAX + 1];
    char fwid[DM_VERSCAN_FWID + 1];
    bool meshcore;
} dm_verscan_t;

void dm_verscan_init(dm_verscan_t *v);
void dm_verscan_feed(dm_verscan_t *v, const uint8_t *data, size_t n);
static inline bool dm_verscan_found(const dm_verscan_t *v)
{
    return v->version[0] || v->fwid[0];
}
/* The firmware's FW-ID, "MeshCore v1.18.0-tth1a2b3c4", "MeshCore" or "" (nothing recognized). */
void dm_verscan_result(const dm_verscan_t *v, char *out, size_t cap);

/* Short board name for small spaces: the SWD chip up to its first ',' (nRF without the package:
 * "nRF52840"), else the
 * chip the UART reported ("ESP32-S3"), else "board" when something draws current, else "". */
void dm_target_short(const char *swd_chip, const char *uart_chip, bool present, char *out, size_t cap);

/* The board summary page: what is known about the board as label / value rows (only rows with a
 * value). chip / firmware / bootloader from SWD win over what the UART said. Returns the number
 * of rows; 0 when nothing is known and nothing draws current (no board). */
typedef struct {
    const char *chip, *uart_chip, *firmware, *uart_firmware, *bootloader, *uart_bootloader;
    bool present; /* draws current */
    bool probed;  /* an SWD probe finished since the board appeared */
    bool swd;     /* it answered on SWD */
    uint32_t idcode, cpuid, deviceid[2];
} dm_target_desc_t;

#define DM_TARGET_ROWS 7
typedef struct {
    const char *label;
    char value[48];
} dm_target_row_t;

int dm_target_rows(const dm_target_desc_t *d, dm_target_row_t rows[DM_TARGET_ROWS]);

/* Whether the pins view should say there is no nRF52840 to read: only once the probe finished (`probed`)
 * without finding one on SWD, and no pins were read. Before that (not probed yet, probing, busy) the view
 * just waits for its first read, which must not flash a message. */
bool dm_target_pins_unreadable(bool have_pins, bool probed, bool swd, const char *chip);

/* What a UART line tells about the target. Fields are filled only when the line carries them.
 * Recognized: the ESP ROM banner "ESP-ROM:esp32s3-…", the ESP-IDF 2nd stage bootloader
 * "boot: ESP-IDF v…" (→ bootloader), "App version: …", and "FW-ID: <name> <version>" — a line any firmware can print at boot on the
 * XIAO UART (D6 = TX) to be identified by the Mate. */
typedef struct {
    char chip[24];     /* "ESP32-S3", "ESP32-C3", … from the ESP ROM banner */
    char firmware[48]; /* "app 2026.11.3-abc", a FW-ID, … */
    char bootloader[32]; /* "ESP-IDF v6.1.1" from the 2nd stage bootloader */
} dm_target_uart_t;

/* Returns true if the line changed *out. */
bool dm_target_uart_line(const char *line, size_t len, dm_target_uart_t *out);

#ifdef __cplusplus
}
#endif
