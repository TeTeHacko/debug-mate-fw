/*
 * USB-Serial-JTAG off the bus as the first thing the 2nd-stage bootloader does.
 *
 * After a chip reset (esptool's watchdog reset out of the ROM, a reset over the USJ's RTS) the internal
 * PHY belongs to the USB-Serial-JTAG with its D+ pull-up on, so the host starts to enumerate a
 * "USB JTAG/serial debug unit" — and the application takes the PHY for the OTG core ~0.5 s later, in
 * the middle of that enumeration. Through a USB 2.0 hub (full speed behind a transaction translator)
 * a device that vanishes inside a SETUP / SET_ADDRESS sometimes wedges the hub's port for good
 * (-71 / -110, "device not accepting address", until the whole hub is replugged; seen on HW with the
 * C and the Rust firmware alike).
 *
 * Here, tens of milliseconds after the reset, the PHY goes to the (still idle) OTG core, which is what
 * the application does anyway: the USJ leaves the bus before the host's 100 ms connect debounce ends,
 * the host never starts an enumeration, and the application's own connect is the only one it sees.
 * The ROM download mode (BOOT held, or RTC_CNTL_FORCE_DOWNLOAD_BOOT) never runs the bootloader, so
 * flashing over the USJ is unaffected; the way into it (dmctl bootloader) gives the PHY back to the
 * USJ first, as before.
 *
 * The rescue hook (bootloader generation 2, docs/design/bootloader-ota.md 4.3): with the USJ off the
 * bus a missing / torn partition table would end in the IDF bootloader's reset loop, invisible to the
 * host (BOOT + replug). So bootloader_after_init (flash readable, the table not read yet) checks the
 * table at 0x8000 — valid, with its MD5 record, an otadata and an app partition — and, when it is not,
 * gives the PHY back to the USJ and resets into the ROM download mode (RTC_CNTL_FORCE_DOWNLOAD_BOOT,
 * what the app's 1200 bps touch does), where the host can write the table again. It only reads; which
 * app boots stays the IDF bootloader's job.
 */
#include <stdbool.h>
#include <stdint.h>

#include "bootloader_flash_priv.h"
#include "esp_flash_partitions.h"
#include "esp_rom_sys.h"
#include "soc/rtc_cntl_reg.h"
#include "soc/soc.h"

#define TABLE_ADDR 0x8000u
#define TABLE_READ (ESP_PARTITION_TABLE_MAX_ENTRIES * sizeof(esp_partition_info_t))

/* Referenced from CMakeLists.txt (-u): keeps the hooks in the link. */
void bootloader_hooks_include(void)
{
}

void bootloader_before_init(void)
{
    /* The internal PHY to the OTG core, as the application sets it anyway: the core is still held in
     * reset with its pads off, so nothing pulls D+ up and the host sees a detach. */
    SET_PERI_REG_MASK(RTC_CNTL_USB_CONF_REG, RTC_CNTL_SW_HW_USB_PHY_SEL | RTC_CNTL_SW_USB_PHY_SEL);
}

/* A table the bootloader can work with: well-formed (esp_partition_table_verify: magics, the MD5 over the
 * entries, the end marker), the MD5 record present (a table torn after a few complete entries passes
 * the verify without it — the writer puts the first entry last, so a missing MD5 is a torn one), an
 * otadata partition and at least one app partition. */
static bool table_bootable(void)
{
    static esp_partition_info_t table[ESP_PARTITION_TABLE_MAX_ENTRIES + 1];
    if (bootloader_flash_read(TABLE_ADDR, table, TABLE_READ, false) != ESP_OK) {
        return false;
    }
    int n = 0;
    if (esp_partition_table_verify(table, false, &n) != ESP_OK || n <= 0) {
        return false;
    }
    bool md5 = false, otadata = false, app = false;
    for (int i = 0; i < ESP_PARTITION_TABLE_MAX_ENTRIES; i++) {
        const esp_partition_info_t *p = &table[i];
        if (p->magic == ESP_PARTITION_MAGIC_MD5) {
            md5 = true;
        } else if (p->magic == ESP_PARTITION_MAGIC) {
            otadata |= p->type == PART_TYPE_DATA && p->subtype == PART_SUBTYPE_DATA_OTA;
            app |= p->type == PART_TYPE_APP;
        } else {
            break;
        }
    }
    return md5 && otadata && app;
}

void bootloader_after_init(void)
{
    if (table_bootable()) {
        return;
    }
    /* The PHY back to the USB-Serial-JTAG, the ROM download mode on the next reset (as bridge.c does). */
    CLEAR_PERI_REG_MASK(RTC_CNTL_USB_CONF_REG,
                        RTC_CNTL_SW_HW_USB_PHY_SEL | RTC_CNTL_SW_USB_PHY_SEL | RTC_CNTL_USB_PAD_ENABLE);
    REG_WRITE(RTC_CNTL_OPTION1_REG, RTC_CNTL_FORCE_DOWNLOAD_BOOT);
    esp_rom_software_reset_system();
    for (;;) {
    }
}
