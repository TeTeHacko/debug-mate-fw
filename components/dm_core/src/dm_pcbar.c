#include "dm_pcbar.h"

#include <stdarg.h>
#include <stdio.h>
#include <string.h>

#include "dm_remote.h"

dm_pcact_kind_t dm_pcact_classify(uint8_t request, uint16_t w_value)
{
    switch (request) {
    case DM_REQ_SCREENSHOT:
    case DM_REQ_SCREEN_READ:
    case DM_REQ_INPUT:
    case DM_REQ_SET_VIEW:
    case DM_REQ_PATTERN:
    case DM_REQ_SET_CORNER:
        return DM_PCACT_SCREEN;
    case DM_REQ_GET_MONITOR:
    case DM_REQ_LOG:
        return DM_PCACT_LOG;
    case DM_REQ_UART_TX:
        return DM_PCACT_TYPE;
    case DM_REQ_SET_TARGET:
    case DM_REQ_SET_BAUD:
    case DM_REQ_RESET_STATS:
    case DM_REQ_BOOTLOADER:
    case DM_REQ_LOOPBACK:
    case DM_REQ_COMP:
        return DM_PCACT_SET;
    case DM_REQ_PORT:
    case DM_REQ_PULLUP:
        return w_value == 0xFFFF ? DM_PCACT_POLL : DM_PCACT_SET;
    case DM_REQ_PREFS:
        return w_value == 0xFFFF ? DM_PCACT_POLL : DM_PCACT_SET;
    case DM_REQ_BACKLIGHT:
        return w_value == 0 ? DM_PCACT_POLL : DM_PCACT_SET;
    case DM_REQ_AUTOBAUD:
        return w_value == 1 ? DM_PCACT_SET : DM_PCACT_POLL;
    case DM_REQ_I2C:
    case DM_REQ_I2C_RESULT:
    case DM_REQ_IO_OUT:
    case DM_REQ_EMU:
        return DM_PCACT_BUS;
    case DM_REQ_LA:
    case DM_REQ_LA_READ:
        return DM_PCACT_LA;
    /* The board's and the core dump's summaries are part of every status poll (the Web UI asks for
     * them each second): only a probe, the pins, an erase, a crash test or the dump's data count. */
    case DM_REQ_TARGET:
        return w_value == 1 ? DM_PCACT_BOARD : DM_PCACT_POLL;
    case DM_REQ_PINS:
        return DM_PCACT_BOARD;
    case DM_REQ_OTA:
        return DM_PCACT_OTA;
    case DM_REQ_COREDUMP:
        return w_value == 0 ? DM_PCACT_POLL : DM_PCACT_CRASH;
    case DM_REQ_COREDUMP_READ:
        return DM_PCACT_CRASH;
    case DM_REQ_STREAM:
    case DM_REQ_CLIENT: /* the client hello: its own icon, a heartbeat is no activity */
        return DM_PCACT_NONE;
    default: /* status, version, sampler, heap, statistics, graph, port view, diagnostics, … */
        return DM_PCACT_POLL;
    }
}

void dm_pcact_init(dm_pcact_t *a)
{
    memset(a, 0, sizeof *a);
}

void dm_pcact_note(dm_pcact_t *a, dm_pcact_kind_t act, uint32_t now_ms)
{
    if ((unsigned)act < DM_PCACT_N) {
        a->last_ms[act] = now_ms;
        a->seen[act] = true;
    }
}

uint32_t dm_pcact_recent(const dm_pcact_t *a, uint32_t now_ms)
{
    uint32_t m = 0;
    for (int i = 0; i < DM_PCACT_N; i++) {
        if (a->seen[i] && now_ms - a->last_ms[i] < DM_PCACT_MS) {
            m |= 1u << i;
        }
    }
    return m;
}

void dm_rate_init(dm_rate_t *r)
{
    memset(r, 0, sizeof *r);
}

uint32_t dm_rate_step(dm_rate_t *r, uint32_t now_ms, uint32_t total)
{
    if (!r->started) {
        r->started = true;
        r->t0_ms = now_ms;
        r->b0 = total;
        return r->bps;
    }
    uint32_t dt = now_ms - r->t0_ms;
    if (dt >= DM_RATE_WINDOW_MS) {
        r->bps = (uint32_t)((uint64_t)(total - r->b0) * 1000u / dt);
        r->t0_ms = now_ms;
        r->b0 = total;
    }
    return r->bps;
}

typedef struct {
    char *out;
    size_t cap, n;
} buf_t;

static void put(buf_t *b, const char *fmt, ...)
{
    if (b->n + 1 >= b->cap) {
        return;
    }
    va_list ap;
    va_start(ap, fmt);
    int w = vsnprintf(b->out + b->n, b->cap - b->n, fmt, ap);
    va_end(ap);
    /* a piece that did not fit is cut: n never passes the buffer */
    b->n += w < 0 ? 0 : (size_t)w < b->cap - b->n ? (size_t)w : b->cap - b->n - 1;
}

static void piece(buf_t *b, uint32_t color, const char *sym, const char *num)
{
    put(b, "%s#%06lx %s%s%s#", b->n ? "  " : "", (unsigned long)color, sym, num[0] ? " " : "", num);
}

size_t dm_pcbar_text(const dm_pcbar_t *s, const dm_pcbar_style_t *st, char *out, size_t cap)
{
    if (!cap) {
        return 0;
    }
    buf_t b = {out, cap, 0};
    out[0] = 0;
    char num[16];
    if (s->cdc_open) {
        piece(&b, st->c_usb, st->usb, "");
    }
    for (int i = 0; i < DM_PCACT_N; i++) {
        bool on = (s->acts >> i) & 1u;
        num[0] = 0;
        if (i == DM_PCACT_OTA && s->ota_percent >= 0) {
            on = true; /* an update in progress shows even between its requests */
            snprintf(num, sizeof num, "%d %%", s->ota_percent > 100 ? 100 : s->ota_percent);
        }
        if (on) {
            piece(&b, st->c_act[i], st->act[i], num);
        }
    }
    if (s->stream) {
        piece(&b, st->c_stream, st->stream, "");
    }
    if (s->swd) {
        num[0] = 0;
        if (s->swd_bps >= 1024) {
            snprintf(num, sizeof num, "%lu KiB/s", (unsigned long)(s->swd_bps / 1024));
        }
        piece(&b, st->c_swd, st->swd, num);
    }
    return b.n;
}
