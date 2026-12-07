# The protocol from debug-mate-fw's dm_core (only dm_display.c: the rest is the Mate's)
set(core "${CMAKE_CURRENT_LIST_DIR}/../../../components/dm_core")
idf_component_register(
    SRCS "sender.c" "${core}/src/dm_display.c"
    INCLUDE_DIRS "${core}/include"
    PRIV_REQUIRES esp_driver_uart esp_driver_usb_serial_jtag esp_timer esp_app_format
)
