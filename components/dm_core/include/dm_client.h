/*
 * dm_client — who talks to the Mate over USB (DM_REQ_CLIENT, dm_remote.h): the client sends a hello
 * when it opens the Mate and repeats it as a heartbeat every DM_CLIENT_HEARTBEAT_MS; the menu's PC
 * status line shows its icon (an Android robot, a PC monitor) while the last one is younger than
 * DM_CLIENT_TIMEOUT_MS. Kind 0 clears it at once. A client without a hello (an older dmctl / app)
 * shows no icon. The icons are 14 x 14 one-bit pictures, shared by the C and the Rust UI.
 */
#pragma once

#include <stdbool.h>
#include <stdint.h>

#include "dm_remote.h"

#ifdef __cplusplus
extern "C" {
#endif

#define DM_CLIENT_HEARTBEAT_MS 2000u /* how often a client repeats its hello */
#define DM_CLIENT_TIMEOUT_MS 6000u   /* the icon goes after this long without one (three missed) */

/* What the status line draws. */
typedef enum {
    DM_CLIENT_ICON_NONE = 0,
    DM_CLIENT_ICON_ANDROID,
    DM_CLIENT_ICON_PC, /* dmctl, dmctl web, dmctl tui */
} dm_client_icon_t;

/* The last hello. Written by the USB task, read by the UI task: a torn read shows a stale icon for
 * one refresh at most. */
typedef struct {
    uint8_t kind;    /* dm_client_kind_t; DM_CLIENT_NONE = none */
    uint8_t version; /* the client's hello version (wIndex low byte) */
    uint32_t seen_ms;
} dm_client_t;

void dm_client_init(dm_client_t *c);
/* A DM_REQ_CLIENT request at now_ms. */
void dm_client_hello(dm_client_t *c, uint16_t w_value, uint16_t w_index, uint32_t now_ms);
/* The kind of a client heard from within DM_CLIENT_TIMEOUT_MS (the clock may wrap), else NONE. */
dm_client_kind_t dm_client_current(const dm_client_t *c, uint32_t now_ms);
dm_client_icon_t dm_client_icon(dm_client_kind_t kind);

#define DM_CLIENT_ICON_SIZE 14
/* The icon's rows, '#' = ink, '.' = background; NULL for NONE. */
const char *const *dm_client_icon_rows(dm_client_icon_t icon);

#ifdef __cplusplus
}
#endif
