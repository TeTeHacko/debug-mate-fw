/*
 * The menu's PC status line: a pictogram per thing the PC does with the Mate right now, with a
 * short number where it says something new. Each vendor request counts for its activity for
 * DM_PCACT_MS; the table of pictograms is in docs/USAGE.md "Getting around".
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* What a vendor request (dm_remote.h) is about. */
typedef enum {
    DM_PCACT_POLL,   /* reads the state: status, measurements, graph, port view, diagnostics */
    DM_PCACT_SCREEN, /* the Mate's own screen from the PC: screenshot, wheel / button, page, pattern */
    DM_PCACT_LOG,    /* reads the target's UART output (scrollback) */
    DM_PCACT_TYPE,   /* sends text to the target's UART */
    DM_PCACT_SET,    /* changes a setting: port, mode, baud, pull-ups, backlight, statistics reset */
    DM_PCACT_BUS,    /* works the bus: I2C transactions, the emulated device, an IO output */
    DM_PCACT_LA,     /* the logic analyzer: arm, read the capture */
    DM_PCACT_BOARD,  /* the board in the socket: a probe, pin state (over SWD, by the Mate) */
    DM_PCACT_OTA,    /* a firmware update */
    DM_PCACT_CRASH,  /* reads the crash core dump's data, erases it, a crash test (not its summary) */
    DM_PCACT_N,
    DM_PCACT_NONE = DM_PCACT_N, /* shown otherwise (the sample stream has its own pictogram) */
} dm_pcact_kind_t;

#define DM_PCACT_MS 3000u

dm_pcact_kind_t dm_pcact_classify(uint8_t request, uint16_t w_value);

typedef struct {
    bool seen[DM_PCACT_N];
    uint32_t last_ms[DM_PCACT_N];
} dm_pcact_t;

void dm_pcact_init(dm_pcact_t *a);
void dm_pcact_note(dm_pcact_t *a, dm_pcact_kind_t act, uint32_t now_ms);
/* Bit (1 << act) for each activity in the last DM_PCACT_MS. */
uint32_t dm_pcact_recent(const dm_pcact_t *a, uint32_t now_ms);

/* Throughput of a running byte count, over windows of DM_RATE_WINDOW_MS. */
#define DM_RATE_WINDOW_MS 1000u

typedef struct {
    bool started;
    uint32_t t0_ms, b0; /* the window's start */
    uint32_t bps;       /* bytes per second of the last full window */
} dm_rate_t;

void dm_rate_init(dm_rate_t *r);
/* Feed the running total (may wrap) at now_ms; returns the bytes per second of the last window. */
uint32_t dm_rate_step(dm_rate_t *r, uint32_t now_ms, uint32_t total);

typedef struct {
    bool cdc_open;    /* the UART bridge's serial port open on the PC (DTR) */
    uint32_t acts;    /* dm_pcact_recent() */
    int ota_percent;  /* 0..100 while an update runs, else -1 */
    bool stream;      /* the raw sample stream runs */
    bool swd;         /* a debugger uses the SWD probe */
    uint32_t swd_bps; /* its throughput */
} dm_pcbar_t;

/* The pictograms (LVGL symbols, UTF-8) and their colours (0xRRGGBB). */
typedef struct {
    const char *usb, *stream, *swd;
    const char *act[DM_PCACT_N];
    uint32_t c_usb, c_stream, c_swd;
    uint32_t c_act[DM_PCACT_N];
} dm_pcbar_style_t;

/* LVGL recolour text ("#rrggbb …#" pieces, two spaces apart) in a fixed order: serial port, the
 * activities in dm_pcact_kind_t order, stream, SWD; "" when the PC does nothing. The update shows its
 * progress ("47 %") while it runs, SWD its throughput ("140 KiB/s", from 1 KiB/s). Always
 * NUL-terminated, cut to cap. Returns its length. */
size_t dm_pcbar_text(const dm_pcbar_t *s, const dm_pcbar_style_t *st, char *out, size_t cap);

#ifdef __cplusplus
}
#endif
