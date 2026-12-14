/* The test console as an ordinary XIAO nRF52840 application: after the MBR + S140 SoftDevice
 * (0x27000), below the bootloader's reserved region; the bootloader stays and starts it.
 * .rxstat: the UART receive diagnostics (console.c `rxstat`) at a FIXED address near the top of
 * RAM, so a host can read them over SWD (`mdw 0x2003E000 200`) without touching the UART. */
MEMORY { FLASH (rx) : ORIGIN = 0x27000, LENGTH = 0xED000 - 0x27000  RAM (rwx) : ORIGIN = 0x20000000, LENGTH = 256K }
_estack = ORIGIN(RAM) + LENGTH(RAM);
SECTIONS {
  .text : { KEEP(*(.vectors)) *(.text*) *(.rodata*) } > FLASH
  .bss (NOLOAD) : { *(.bss*) *(COMMON) } > RAM
  .rxstat 0x2003E000 (NOLOAD) : { KEEP(*(.rxstat)) } > RAM
}
