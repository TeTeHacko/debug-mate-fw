/* The test console as an ordinary XIAO nRF52840 application: after the MBR + S140 SoftDevice
 * (0x27000), below the bootloader's reserved region; the bootloader stays and starts it.
 * As tools/xiao-console/link.ld, plus .data / .bss symbols for the start-up code. */
MEMORY { FLASH (rx) : ORIGIN = 0x27000, LENGTH = 0xED000 - 0x27000  RAM (rwx) : ORIGIN = 0x20000000, LENGTH = 256K }
_estack = ORIGIN(RAM) + LENGTH(RAM);
ENTRY(reset_handler);
SECTIONS {
  .text : { KEEP(*(.vectors)) *(.text*) *(.rodata*) . = ALIGN(4); } > FLASH
  .data : ALIGN(4) { _sdata = .; *(.data*) . = ALIGN(4); _edata = .; } > RAM AT > FLASH
  _sidata = LOADADDR(.data);
  .bss (NOLOAD) : ALIGN(4) { _sbss = .; *(.bss*) *(COMMON) . = ALIGN(4); _ebss = .; } > RAM
  /* Fixed SWD ABI shared with tools/xiao-console/link.ld and the bench reader. */
  .rxstat 0x2003E000 (NOLOAD) : { KEEP(*(.rxstat)) } > RAM
  /DISCARD/ : { *(.ARM.exidx*) *(.ARM.extab*) }
}
