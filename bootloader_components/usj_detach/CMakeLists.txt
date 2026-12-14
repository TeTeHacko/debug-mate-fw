# The 2nd-stage bootloader's hook that takes the USB-Serial-JTAG off the bus (usj_detach.c).
idf_component_register(SRCS "usj_detach.c")
# The hooks are weak symbols: without a reference the linker would leave this library out.
target_link_libraries(${COMPONENT_LIB} INTERFACE "-u bootloader_hooks_include")
