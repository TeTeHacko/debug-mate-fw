# The 2nd-stage bootloader's hooks (usj_detach.c): the USB-Serial-JTAG off the bus, the partition table rescue.
idf_component_register(SRCS "usj_detach.c" PRIV_REQUIRES bootloader_support spi_flash esp_rom soc)
# The hooks are weak symbols: without a reference the linker would leave this library out.
target_link_libraries(${COMPONENT_LIB} INTERFACE "-u bootloader_hooks_include")
