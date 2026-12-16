#include "dm_client.h"

#include <stddef.h>

/* The Android robot: antennae, the dome with two eyes, the body with arms and legs. */
static const char *const s_android[DM_CLIENT_ICON_SIZE] = {
    "..#........#..",
    "...#......#...",
    "....######....",
    "..##########..",
    ".###.####.###.",
    ".###.####.###.",
    ".############.",
    "..............",
    "#.##########.#",
    "#.##########.#",
    "#.##########.#",
    "..##########..",
    "...##....##...",
    "...##....##...",
};

/* A PC monitor with a prompt on its screen, on a stand. */
static const char *const s_pc[DM_CLIENT_ICON_SIZE] = {
    "##############",
    "#............#",
    "#.#..........#",
    "#..#.........#",
    "#...#........#",
    "#..#.........#",
    "#.#..####....#",
    "#............#",
    "##############",
    "......##......",
    "......##......",
    "...########...",
    "..............",
    "..............",
};

void dm_client_init(dm_client_t *c)
{
    c->kind = DM_CLIENT_NONE;
    c->version = 0;
    c->seen_ms = 0;
}

void dm_client_hello(dm_client_t *c, uint16_t w_value, uint16_t w_index, uint32_t now_ms)
{
    c->seen_ms = now_ms;
    c->version = (uint8_t)(w_index & 0xFF);
    c->kind = w_value < DM_CLIENT_KINDS ? (uint8_t)w_value : (uint8_t)DM_CLIENT_NONE;
}

dm_client_kind_t dm_client_current(const dm_client_t *c, uint32_t now_ms)
{
    if (c->kind == DM_CLIENT_NONE || now_ms - c->seen_ms >= DM_CLIENT_TIMEOUT_MS) {
        return DM_CLIENT_NONE;
    }
    return (dm_client_kind_t)c->kind;
}

dm_client_icon_t dm_client_icon(dm_client_kind_t kind)
{
    switch (kind) {
    case DM_CLIENT_ANDROID:
        return DM_CLIENT_ICON_ANDROID;
    case DM_CLIENT_DMCTL:
    case DM_CLIENT_WEB:
    case DM_CLIENT_TUI:
        return DM_CLIENT_ICON_PC;
    default:
        return DM_CLIENT_ICON_NONE;
    }
}

const char *const *dm_client_icon_rows(dm_client_icon_t icon)
{
    switch (icon) {
    case DM_CLIENT_ICON_ANDROID:
        return s_android;
    case DM_CLIENT_ICON_PC:
        return s_pc;
    default:
        return NULL;
    }
}
