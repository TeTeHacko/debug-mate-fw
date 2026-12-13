#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dm_ui.h"

/*
 * The bridge pins (ESP IO43 / IO44 through the mux to XIAO D7 / D6 or Grove pin 2 / pin 1) in a
 * mode: the UART bridge, an I2C master (Grove only) or IO. The single place that switches them;
 * the UI, dmctl and the Web UI all go through port_set(). Boot: UART.
 */
extern uint32_t port_breadcrumb; /* diagnostics (RTC no-init) */
void port_init(void); /* before usb_init(): vendor requests may read the state at once */

/* Applies port + mode + IO type, normalized to what the port allows (dm_port_normalize). */
void port_set(bool grove, dm_port_mode_t mode, dm_io_type_t io, dm_i2c_role_t role);
void port_get(bool *grove, dm_port_mode_t *mode, dm_io_type_t *io, dm_i2c_role_t *role);
/* What a sniffed transaction line means ("BMP280: chip id → BMP280"), from the sniffer's watch. */
size_t port_i2c_explain(const char *line, char *out, size_t cap);
/* I2C sniff / device: transactions logged into the scrollback so far (this session). */
uint32_t port_sniff_count(void);

/* The live view of the I2C / IO modes as text (one item per line); "" in UART mode. */
size_t port_live_text(char *out, size_t cap);
/* Second line of the menu tile in I2C / IO mode ("3 devices", "SHT4x", "levels"). */
size_t port_tile_text(char *out, size_t cap);

/* I2C device role: which device the Mate emulates (dm_emu_kind_t), the DS3231's time (Unix s,
 * UTC; 0 = keep) and the AHT20's values. */
/* The emulated I2C device: kind (dm_emu_kind_t), address (0 = keep / the kind's default), DS3231 time
 * (0 = keep) and its values (dm_emu_value_name order; NULL or NaN = keep). */
void port_emu_set(int kind, int addr, uint32_t unix_s, const float v[4]);
int port_emu_kind(void);
/* The Mate's internal pull-ups (~45 kΩ) on the bridge pins: only on the XIAO port in I2C / IO (the
 * Grove side has 10 kΩ to 5 V). For a target bus whose own pull-ups are weak or missing. */
void port_set_pullups(bool on);
/* The bridge pins' sampler is running (the sniffer or the logic analyzer). */
bool port_sampling(void);
bool port_get_pullups(void);

/* Logic analyzer on the port's two pins (any mode): arm a capture (dm_la_trigger_t; bytes of
 * PSRAM, 4 samples each, 0 = all 512 KB), its state, and reading it once done. */
typedef struct {
    uint8_t state, trigger; /* dm_la_state_t, dm_la_trigger_t */
    uint32_t len, trig;     /* captured bytes, the trigger's sample index */
    uint32_t rate_hz;       /* samples per second */
    uint32_t block;         /* bytes between the sampler's gaps */
    uint32_t cap;
    uint32_t seq;           /* bumped by every finished capture */
    uint8_t sampler;        /* port_sampler_t */
} port_la_status_t;
bool port_la_arm(int trigger, size_t bytes);
/* The sampler behind the sniffer and the analyzer: FAILED when its init failed (LCD_CAM / GDMA /
 * memory); arming the analyzer then fails at once, and the next arm (or sniffer enable) tries once more. */
typedef enum { PORT_SAMPLER_STOPPED, PORT_SAMPLER_RUNNING, PORT_SAMPLER_FAILED } port_sampler_t;
port_sampler_t port_sampler_state(void);
/* A PC works with the analyzer (remote.c on every DM_REQ_LA / LA_READ): the display's logic view
 * does not re-arm it for PORT_LA_HOST_MS, so a PC's capture is not replaced before it is read. */
#define PORT_LA_HOST_MS 3000
void port_la_host(void);
bool port_la_host_busy(void);
void port_la_status(port_la_status_t *out);
size_t port_la_read(uint32_t off, uint8_t *out, size_t n);
/* The finished capture in place (read-only; NULL while none is done) — the display draws it. */
const uint8_t *port_la_data(port_la_status_t *st);

/* IO output mode: pin 1 released (high via the pull-up) or driven low. */
void port_io_out(bool high);

/* A raw I2C transaction (I2C mode only), run by the port task: write w[0..wn), then read rn bytes
 * (wn = rn = 0: address probe). false = not in I2C mode or one still pending. */
#define PORT_I2C_MAX 32
bool port_i2c_request(uint8_t addr, const uint8_t *w, size_t wn, size_t rn);
/* "<BBB" sequence number (bumped per finished transaction), status (dm_i2c_status_t, 0xFF =
 * pending), rn + the bytes read. */
size_t port_i2c_result(uint8_t *out, size_t cap);
