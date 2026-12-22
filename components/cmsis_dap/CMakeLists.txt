# CMSIS-DAP core from ARM (Apache-2.0, vendor/) + port for ESP32-S3 (port/).
idf_component_register(
    SRCS "vendor/Source/DAP.c" "vendor/Source/SW_DP.c" "vendor/Source/DAP_vendor.c" "port/dap_packet.c"
    INCLUDE_DIRS "vendor/Include" "port"
    REQUIRES esp_driver_gpio esp_hw_support soc
)
# ARM code: its own warnings do not belong in our -Werror.
target_compile_options(${COMPONENT_LIB} PRIVATE -Wno-unused-parameter -Wno-unused-variable)
