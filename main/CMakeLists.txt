idf_component_register(
    SRCS "main.c" "dark.c" "saver.c" "leds.c" "display.c" "input.c" "ui.c" "calib.c" "ina228.c" "power.c" "bridge.c" "remote.c" "settings.c" "usb.c" "dap.c" "stream.c" "target.c" "port.c" "ota.c" "bootarea.c" "i2cslave.c" "coredump.c" "dispview.c" "lv_mem_psram.c" "fonts/dm_font_extra.c" "fonts/dm_font_tabular.c"
    INCLUDE_DIRS "."
    PRIV_REQUIRES dm_core esp_ringbuf esp_app_format app_update espcoredump esp_partition spi_flash esp_psram esp_driver_gpio esp_driver_spi esp_driver_dma esp_hal_cam esp_mm esp_driver_pcnt esp_driver_ledc esp_driver_rmt
                  esp_lcd esp_timer esp_driver_i2c esp_rom esp_driver_uart espressif__esp_tinyusb nvs_flash cmsis_dap
)


# lv_mem_psram.c is only referenced from inside LVGL (LV_USE_CUSTOM_MALLOC): pull it in explicitly.
target_link_libraries(${COMPONENT_LIB} INTERFACE "-u lv_mem_init")
