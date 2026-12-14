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
 */
#include "soc/rtc_cntl_reg.h"
#include "soc/soc.h"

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
