#pragma once

/* TinyUSB vendor interface indexes (order of the vendor interfaces in the descriptor). */
#define USB_VENDOR_DAP 0
#define USB_VENDOR_STREAM 1

/* Installs TinyUSB with a composite descriptor: CDC-ACM (UART bridge) + vendor bulk CMSIS-DAP v2
 * + vendor bulk sample stream = all 4 data IN endpoints of the ESP32-S3. Call first. */
void usb_init(void);
