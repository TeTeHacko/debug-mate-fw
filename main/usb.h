#pragma once

#include <stdbool.h>

/* TinyUSB vendor interface indexes (order of the vendor interfaces in the descriptor). */
#define USB_VENDOR_DAP 0
#define USB_VENDOR_STREAM 1

/* Installs TinyUSB with a composite descriptor: CDC-ACM (UART bridge) + vendor bulk CMSIS-DAP v2
 * + vendor bulk sample stream = all 4 data IN endpoints of the ESP32-S3. Call first. */
void usb_init(void);

/* True when this boot came from the USB stall watch's restart (dm_usbwatch.h), for DIAG. */
bool usb_watch_restarted(void);

/* Takes the D+ pull-up off the bus (soft disconnect): the host sees the device go. Register writes only,
 * callable from any task; never from inside a control transfer's handler (answer the request first). */
void usb_detach(void);

/* The one way to restart the chip on purpose: usb_detach(), a 100 ms wait until the host (a USB 2.0 hub
 * needs ~100 ms to notice) has seen the device go, then esp_restart(). A reset with the pull-up still on
 * leaves the host a device that stops answering and a "new" one without a disconnect in between: behind
 * a hub the port wedges ("device not accepting address") until the hub is replugged. */
void usb_restart(void) __attribute__((noreturn));
