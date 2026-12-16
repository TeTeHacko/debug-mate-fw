# dm_core — pure logic with no IDF dependency (tested in tests/native).
idf_component_register(
    SRCS "src/dm_current.c" "src/dm_ina228.c" "src/dm_leds.c" "src/dm_dark.c" "src/dm_saver.c" "src/dm_input.c" "src/dm_ui.c" "src/dm_power.c" "src/dm_bridge.c" "src/dm_remote.c" "src/dm_settings.c" "src/dm_sampler.c" "src/dm_stream.c" "src/dm_chart.c" "src/dm_uartlog.c" "src/dm_target.c" "src/dm_nrfpins.c" "src/dm_swi2c.c" "src/dm_i2cdev.c" "src/dm_io.c" "src/dm_i2csniff.c" "src/dm_i2cemu.c" "src/dm_i2ccensus.c" "src/dm_la.c" "src/dm_i2cwatch.c" "src/dm_uartrx.c" "src/dm_ota.c" "src/dm_coredump.c" "src/dm_display.c" "src/dm_usbwatch.c" "src/dm_pcbar.c" "src/dm_client.c" "src/dm_rxsense.c" "src/dm_steps.c" "src/dm_health.c" "src/dm_hash.c" "src/dm_bootarea.c"
    INCLUDE_DIRS "include"
)
