/*
 * dm_remote — remote control of the Mate from a PC via USB vendor control requests on EP0
 * (bmRequestType: vendor, recipient device). Consumes no IN endpoint (limit of 4 on the S3)
 * and does not interfere with the transparent CDC bridge. Host tool: tools/dmctl.py.
 *
 * Status (DM_REQ_GET_STATUS, IN) — little endian, Python struct format "<BBBBIfffffIIII" (44 B):
 *   u8  version (=1), u8 target (0 XIAO, 1 Grove), u8 range (dm_range_t), u8 flags
 *   u32 baud
 *   f32 voltage_V, current_A, power_W        (latest sample, unsmoothed)
 *   f32 charge_Ah, energy_Wh                 (session statistics)
 *   u32 elapsed_s, uart_rx_bytes, uart_tx_bytes, uptime_ms
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_REMOTE_VERSION 1

enum {
    DM_REQ_GET_STATUS = 0x01,  /* IN: dm_status (45 B; older firmware: 44 B without the backlight) */
    DM_REQ_SET_TARGET = 0x02,  /* wValue: 0 = XIAO, 1 = Grove */
    DM_REQ_SET_BAUD = 0x03,    /* baud = wValue | (wIndex << 16) */
    DM_REQ_RESET_STATS = 0x04, /* reset the measurement statistics */
    DM_REQ_BOOTLOADER = 0x05,  /* reboot into ROM download mode */
    DM_REQ_GET_MONITOR = 0x06, /* IN: the last ≤ wLength characters from the target (ASCII) */
    DM_REQ_GET_VERSION = 0x07, /* IN: FW version (ASCII) */
    DM_REQ_PATTERN = 0x08,     /* test frame: wValue = radius (0 = hide), wIndex = inset */
    DM_REQ_SET_CORNER = 0x09,  /* corner mask radius at runtime: wValue = radius */
    DM_REQ_GET_CORNER = 0x0A,  /* IN: u16 LE current corner mask radius */
    DM_REQ_GET_SAMPLER = 0x0C, /* IN: dm_sampler_status (44 B, "<IIIIIffIIII") */
    DM_REQ_INA_READ = 0x0B,    /* IN: raw INA228 register wValue, wLength = 2 or 3 bytes (MSB first); read-only */
    DM_REQ_SET_VIEW = 0x0E,    /* wValue = Power view (3 = graph, 0xFD = board, 0xFC = board pins, 0xFE = boot splash preview, other ≥ 4 = menu), wIndex = graph time base (0xFFFF keep) */
    /* 0x0F–0x12: removed (WiFi provisioning, WiFi status, OTA key, BLE probe); do not reuse. */
    DM_REQ_HEAP = 0x13,        /* IN: "<IIII" internal free, internal largest block, internal minimum ever, PSRAM free */
    DM_REQ_AUTOBAUD = 0x14,    /* IN: wValue 1 = start detection; returns "<BIIII" state (0 idle, 1 running, 2 ok, 3 failed), measured Bd, shortest pulse [25 ns], bit time [1/16 × 25 ns], pulses */
    DM_REQ_LOG = 0x15,         /* IN: scrollback line wValue|wIndex<<16 back from the newest: "<IIBB" seq, t_ms, flags, len + text; STALL past the end */
    DM_REQ_LOOPBACK = 0x16,    /* wValue 1/0: internal UART TX→RX loopback (self-test without a target); its state is reported in GET_STATUS flags bit 4 (bit 7 says known) */
    DM_REQ_COMP = 0x17,        /* wValue 0 = stock compensation, 1 = raw INA228 current */
    DM_REQ_SCREENSHOT = 0x18,  /* IN: wValue 1 = capture; returns "<BHH" ready, width, height */
    DM_REQ_SCREEN_READ = 0x19, /* IN: RGB565 LE bytes from offset wValue|wIndex<<16, up to wLength (≤ 4096) */
    DM_REQ_INPUT = 0x1A,       /* wValue = dm_ev_t (0 CW, 1 CCW, 2 click, 3 long press): remote wheel / button */
    DM_REQ_BACKLIGHT = 0x1B,   /* IN: wValue 0 = query, DM_BACKLIGHT_MIN..MAX = set display backlight %; returns u8 current % (saved to NVS) */
    DM_REQ_CHART = 0x1C,       /* IN: graph columns of time base wValue: "<II" bin_us, n + n × "<fff" min, max, mean [A] (≤ 2888 B) */
    DM_REQ_TARGET = 0x1F,      /* IN: the board in the XIAO socket as "key=value\n" text; wValue 1 = probe it now */
    DM_REQ_PORT_LIVE = 0x22,   /* IN: the port's live view as text (I2C devices + readings, IO values); "" in UART mode */
    DM_REQ_I2C = 0x23,         /* OUT data: addr, rn, write bytes (≤ 32): a raw transaction on the Grove I2C bus (I2C mode) */
    DM_REQ_I2C_RESULT = 0x24,  /* IN: "<BBB" seq, status (dm_i2c_status_t, 0xFF pending), rn + the bytes read */
    DM_REQ_IO_OUT = 0x25,      /* wValue 1 = release pin 1 (high), 0 = drive it low (IO output mode) */
    DM_REQ_EMU = 0x27,         /* OUT data "<BBI4f" (22 B): emulated I2C device kind (dm_emu_kind_t), address (0 = keep / default), DS3231 Unix time (0 = keep), its values (dm_emu_value_name order, NaN = keep) */
    DM_REQ_LA = 0x28,          /* IN: logic analyzer; wValue 1 = arm (wIndex = trigger 0 now / 1 edge / 2 I2C START | blocks of 16 KB << 8, 0 = all), 0 = query; returns "<BBIIIIII" state (0 idle 1 armed 2 capturing 3 done), trigger, len, trigger sample, rate Hz, block bytes, capacity, captures finished */
    DM_REQ_PULLUP = 0x2A,      /* IN: wValue 0 / 1 sets the internal pull-ups of the XIAO port's D6 / D7 (I2C / IO; 0xFFFF = only read); reply 1 byte: in effect */
    DM_REQ_LA_READ = 0x29,     /* IN: capture bytes from offset wValue | wIndex << 16, up to wLength (≤ 4096): 4 samples per byte, bit 1 = pin 2, bit 0 = pin 1 */
    DM_REQ_OTA = 0x2B,         /* firmware update (dm_ota.h): OUT wValue 1 + "<I" size = begin; IN wValue 0 = status, 2 = finish (STALL until all written), 3 = abort; IN returns the dm_ota status (16 B); the image goes to bulk OUT 0x04 in 4 KB chunks, each after READY. Boot area (dm_bootarea.h): OUT wValue 4 + "<IBxxxI" size, target (1 bootloader, 2 partition table), cut_at (test hook, only with wIndex 0xC0DE) = begin; IN wValue 5 = "<IB3x32s32sI16s" bootloader generation, flags (bit 0 dirty), IDF version, SHA-256 and length of the bootloader at 0x0 (0 = none), MD5 of the table at 0x8000 (zero = invalid). Older firmware STALLs both; the status byte 3 is the target */
    DM_REQ_COREDUMP = 0x2D,    /* IN: the stored crash core dump's summary (dm_coredump_text); wValue 1 = erase it, 2 with wIndex 0xC0DE = crash test (abort after the answer) */
    DM_REQ_DARK = 0x2F,        /* IN: wValue 0xFFFF = query only, else bit 0 = LEDs off (all 16 shift-register outputs), bit 1 = display backlight off (both flags set from wValue, 0 = all on); returns u8 the flags now in effect. Not saved; local input clears both, DM_REQ_BACKLIGHT 5..100 clears bit 1 */
    DM_REQ_PREFS = 0x30,       /* IN: wValue low byte = screen saver minutes (0, 1, 5, 10, 30; 0xFF = keep), high byte = back LEDs (0 off, 1 on, 0xFF = keep); wValue 0xFFFF = query only; wIndex bit 0 = wake (restart the idle timer, undim), bits 1..2 = physical wheel direction, bits 4..5 = UART log timestamps, bits 6..7 = display fit inside the corners (each: 0 keep, 1 off/fill, 2 on/inside, 3 ignored), bits 8..9 = display rotation (0 keep, 1 = 0 degrees, 2 = 180 degrees), bits 12..14 = boot screen (0 keep, 1 menu, 2 power, 3 port, 4 last; 5..7 ignored); returns 8 bytes "<BBBBBBBB": saver minutes, back LEDs, dimmed (0/1), rotation (0/1), boot screen (0 menu, 1 power, 2 port, 3 last), physical wheel inverted (0/1), UART log timestamps (0/1), display fit inside corners (0/1) now in effect (a shorter wLength gets the first bytes; older firmware replies 3, 4, 5 or 6 bytes, so bytes 6 and 7 are the firmware's support signal: fewer than 8 bytes = those two options unknown). Persistent settings are saved (deferred, like the rest); uart_ts and disp_inside are runtime UI options (reset to off after a restart), not saved; an invalid value is ignored (kept) */
    DM_REQ_COREDUMP_READ = 0x2E, /* IN: the core dump's bytes from offset wValue | wIndex << 16, up to wLength (≤ 4096); STALL past the end */
    DM_REQ_DIAG = 0x26,        /* IN: "<II" esp_reset_reason() of the last boot (or DM_RESET_USB_STALL), port breadcrumb (RTC no-init) */
    DM_REQ_PORT = 0x21,        /* IN: wValue = dm_port_mode_t, wIndex = dm_io_type_t | dm_i2c_role_t << 8 (wValue 0xFFFF = query only); returns "<BBBBB" mode, IO type, grove, I2C role (normalized to what the port allows), pull-ups (DM_REQ_PULLUP) */
    DM_REQ_PINS = 0x20,        /* IN: XIAO pin state over SWD (nRF52840): "age_ms=N\n" + dm_nrfpins_text lines, or empty; wValue 1 = read again (async) */
    DM_REQ_UART_TX = 0x1E,     /* OUT data (≤ DM_UART_TX_MAX B): bytes sent to the target UART, like typing into the CDC port */
    DM_REQ_STATS = 0x1D,       /* IN: session extremes "<ffff" I avg, I min, I max [A], P max [W] (0 before the first sample) */
    DM_REQ_STREAM = 0x0D,      /* IN: wValue 1 = start a new stream session, 0 = stop; returns u8 session (dm_stream.h) */
    DM_REQ_GET_VIEW = 0x31,    /* IN: dm_view_state_t (8 B): the page/subview the UI task has applied; read-only. An older firmware STALLs 0x31 (the unambiguous unsupported signal) */
    DM_REQ_CLIENT = 0x32,      /* OUT, no data: client hello / heartbeat; wValue = dm_client_kind_t (0 = clear), wIndex low byte = the client's hello version (DM_CLIENT_VERSION), high byte = flags (0). Shown on the menu's PC status line until DM_CLIENT_TIMEOUT_MS without a heartbeat (dm_client.h). An older firmware STALLs 0x32: the client ignores it and stops sending */
};

/* USB vendor request direction for the operation (OTA has IN and OUT subcommands). */
bool dm_remote_direction_ok(uint8_t request, uint16_t value, bool in);

/* DM_REQ_CLIENT's wValue: who talks to the Mate. Informational only (any host can claim any kind). A
 * kind the firmware does not know is shown as no client. */
typedef enum {
    DM_CLIENT_NONE = 0,    /* unknown / clear: no icon */
    DM_CLIENT_ANDROID = 1, /* the Android app */
    DM_CLIENT_DMCTL = 2,   /* dmctl on a PC (a command line call) */
    DM_CLIENT_WEB = 3,     /* dmctl web */
    DM_CLIENT_TUI = 4,     /* dmctl tui */
    DM_CLIENT_KINDS,
} dm_client_kind_t;
#define DM_CLIENT_VERSION 1 /* wIndex low byte of this protocol revision */

/* DIAG's reason when the USB stall watch restarted the Mate (dm_usbwatch.h); esp_reset_reason_t ends far below. */
#define DM_RESET_USB_STALL 100u

enum {
    DM_STATUS_FLAG_INA_OK = 1u << 0,
    DM_STATUS_FLAG_CALIB_OK = 1u << 1,
    DM_STATUS_FLAG_USB_OPEN = 1u << 2, /* host has the CDC open (DTR) */
    DM_STATUS_FLAG_RAW = 1u << 3,      /* current without stock compensation */
    DM_STATUS_FLAG_LOOPBACK = 1u << 4, /* UART TX→RX loopback is on (valid only with LOOPBACK_KNOWN) */
    DM_STATUS_FLAG_LOOPBACK_KNOWN = 1u << 7, /* newer firmware: the loopback bit is reported (old firmware leaves it 0) */
};

/* GET_STATUS reply, little endian "<BBBBIfffffIIIIB" (45 B):
 * u8 version (1), target, range, flags; u32 baud; f32 voltage, current, power, charge, energy; u32 elapsed_s,
 * uart_rx, uart_tx, uptime_ms; u8 backlight (offset 44, display backlight % 5..100, 5 % steps).
 * Firmware before the backlight byte sends only the first 44 B: a reader takes 44 as well as 45 B and reads a
 * missing backlight as 0 (unknown). */
#define DM_STATUS_SIZE 45
#define DM_STATUS_SIZE_V0 44
#define DM_UART_TX_MAX 256

typedef struct {
    uint8_t target, range, flags;
    uint32_t baud;
    float voltage_V, current_A, power_W, charge_Ah, energy_Wh;
    uint32_t elapsed_s, uart_rx, uart_tx, uptime_ms;
    uint8_t backlight; /* display backlight % (the saved level; 0 = unknown) */
} dm_status_t;

/* Serialization into exactly DM_STATUS_SIZE bytes (little endian, independent of struct padding). */
void dm_status_pack(const dm_status_t *s, uint8_t out[DM_STATUS_SIZE]);

/* Sampler health (DM_REQ_GET_SAMPLER), little endian "<IIIIIffIIII":
 * u32 sample_rate, alert_rate, i2c_errors, range_switches, blanked; f32 win_min_A, win_max_A;
 * u32 stream_frames (sent), stream_dropped (frames lost on the device);
 * u32 lcd_flushes, lcd_pixels (cumulative LVGL flush calls and flushed pixels: how much the display redraws). */
#define DM_SAMPLER_STATUS_SIZE 44

typedef struct {
    uint32_t sample_rate, alert_rate, i2c_errors, range_switches, blanked;
    float win_min_A, win_max_A;
    uint32_t stream_frames, stream_dropped;
    uint32_t lcd_flushes, lcd_pixels;
} dm_sampler_status_t;

void dm_sampler_status_pack(const dm_sampler_status_t *s, uint8_t out[DM_SAMPLER_STATUS_SIZE]);

/* The active view (DM_REQ_GET_VIEW), 8 B little endian: u8 version (1), page, subview, param, flags,
 * options, power_view, reserved (0). The reply is the state the UI task has applied after physical
 * input, SET_VIEW or boot.
 * page: 0 menu, 1 port, 2 power, 3 board (dm_page_t / dm_last_page_t codes).
 * subview: menu = the selected menu item (DM_MENU_*); port = the live view's dm_port_view_t while
 *          flags & DM_VIEW_FLAG_PORT_LIVE, else the selected Settings row of dm_ui_set_rows();
 *          power = dm_ui_t.power_view (0 U/I/P, 1 low power, 2 statistics, 3 graph);
 *          board = the board view (0 summary, 1 pins).
 * param:   menu = 0; port live = logic analyzer time base (0..3, meaningful in the logic view; 0 otherwise);
 *          port Settings = 0; power = graph time base (0..3); board = 0.
 * flags:   bit 0 the port page's live view (else its Settings), bit 1 a Settings row is being edited,
 *          bit 2 Power HOLD is on, bit 3 Power statistics are stopped; bits 4..7 = 0. Bits are 0 outside
 *          their page.
 * options: bit 7 = extension present (new firmware); bits 0 = UART log timestamps on, 1 = display fit
 *          inside the corners on. Old firmware sends 0 (extension absent = both unknown, not off).
 * power_view: the stored Power page view 0..3, reported on every page (old firmware sends 0 and no
 *          extension flag, so it is unknown). reserved byte 7 = 0. */
#define DM_VIEW_VERSION 1
#define DM_VIEW_SIZE 8
enum {
    DM_VIEW_PAGE_MENU = 0,
    DM_VIEW_PAGE_PORT = 1,
    DM_VIEW_PAGE_POWER = 2,
    DM_VIEW_PAGE_BOARD = 3,
};
enum {
    DM_VIEW_FLAG_PORT_LIVE = 1u << 0,
    DM_VIEW_FLAG_SETTINGS_EDITING = 1u << 1,
    DM_VIEW_FLAG_POWER_HOLD = 1u << 2,
    DM_VIEW_FLAG_STATS_STOPPED = 1u << 3,
};
enum {
    DM_VIEW_OPT_UART_TS = 1u << 0,
    DM_VIEW_OPT_DISP_INSIDE = 1u << 1,
    DM_VIEW_OPT_EXT = 1u << 7,
};
typedef struct {
    uint8_t page, subview, param, flags;
    uint8_t uart_ts;    /* DM_VIEW_OPT_UART_TS in the options byte */
    uint8_t disp_inside; /* DM_VIEW_OPT_DISP_INSIDE in the options byte */
    uint8_t power_view; /* stored Power page view 0..3 */
} dm_view_state_t;
void dm_view_pack(const dm_view_state_t *v, uint8_t out[DM_VIEW_SIZE]);

/* PREFS reply sizes: 8 B with the wheel byte + runtime UI options; older firmware sends 3, 4, 5 or 6 B
 * (DM_PREFS_SIZE_V1 = 6 with the wheel byte, DM_PREFS_SIZE_V0 = 5 before it). */
#define DM_PREFS_SIZE 8
#define DM_PREFS_SIZE_V1 6
#define DM_PREFS_SIZE_V0 5
typedef struct {
    uint8_t saver_minutes, back_leds, dimmed, rotation, boot_screen, wheel_inverted, uart_ts, disp_inside;
} dm_prefs_t;
void dm_prefs_pack(const dm_prefs_t *p, uint8_t out[DM_PREFS_SIZE]);

/* AUTOBAUD reply (DM_REQ_AUTOBAUD), 17 B little endian "<BIIII": u8 state (0 idle, 1 running, 2 ok,
 * 3 failed), u32 measured Bd, u32 shortest pulse [25 ns], u32 bit time [1/16 x 25 ns], u32 pulses.
 * A reader accepts the 5 B state/measured prefix (an older firmware or a short wLength); the three
 * diagnostic u32s follow from offset 5. */
#define DM_AUTOBAUD_SIZE 17
#define DM_AUTOBAUD_MIN_SIZE 5
typedef struct {
    uint8_t state;
    uint32_t measured_Bd;
    uint32_t shortest_pulse_25ns;
    uint32_t bit_time_16x25ns;
    uint32_t pulses;
} dm_autobaud_status_t;
void dm_autobaud_status_pack(const dm_autobaud_status_t *a, uint8_t out[DM_AUTOBAUD_SIZE]);

/* Baud from wValue/wIndex; false for 0 or > 5 Mbd. */
bool dm_remote_baud(uint16_t wValue, uint16_t wIndex, uint32_t *baud);

#ifdef __cplusplus
}
#endif
