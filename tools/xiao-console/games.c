/* games.c — see games.h. Bare-metal friendly: no libc, no allocations; every state field is
 * explicitly set before use (the console's .bss is not zeroed at start-up). */
#include "games.h"
#include <stdbool.h>
#include <stddef.h>

#include "dispenc.h"

/* Palette index 0..9: see k_games_palette. */
enum {
    C_BLACK = 0,
    C_WHITE = 1,
    C_GREY = 2,
    C_RED = 3,
    C_GREEN = 4,
    C_BLUE = 5,
    C_YELLOW = 6,
    C_CYAN = 7,
    C_MAGENTA = 8,
    C_ORANGE = 9,
};

const uint8_t k_games_palette[GAMES_PALETTE_N * 3] = {
    0,   0,   0,   /* 0 black */
    255, 255, 255, /* 1 white */
    96,  96,  96,  /* 2 grey */
    255, 0,   0,   /* 3 red */
    0,   200, 0,   /* 4 green */
    0,   64,  255, /* 5 blue */
    255, 220, 0,   /* 6 yellow */
    0,   220, 220, /* 7 cyan */
    220, 0,   220, /* 8 magenta */
    255, 140, 0,   /* 9 orange */
};

/* 5x7 font, columns top-to-bottom bit 0..6, ASCII 32..90 (' ' .. 'Z'). */
static const uint8_t k_font[59][5] = {
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* space */
    {0x00, 0x00, 0x5f, 0x00, 0x00}, /* ! */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* " */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* # */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* $ */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* % */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* & */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* ' */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* ( */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* ) */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* * */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* + */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* , */
    {0x08, 0x08, 0x08, 0x08, 0x08}, /* - */
    {0x00, 0x00, 0x60, 0x60, 0x00}, /* . */
    {0x40, 0x30, 0x08, 0x06, 0x01}, /* / */
    {0x3e, 0x51, 0x49, 0x45, 0x3e}, /* 0 */
    {0x00, 0x42, 0x7f, 0x40, 0x00}, /* 1 */
    {0x42, 0x61, 0x51, 0x49, 0x46}, /* 2 */
    {0x41, 0x49, 0x49, 0x49, 0x36}, /* 3 */
    {0x18, 0x14, 0x12, 0x7f, 0x10}, /* 4 */
    {0x27, 0x45, 0x45, 0x45, 0x39}, /* 5 */
    {0x3e, 0x49, 0x49, 0x49, 0x30}, /* 6 */
    {0x01, 0x71, 0x09, 0x05, 0x03}, /* 7 */
    {0x36, 0x49, 0x49, 0x49, 0x36}, /* 8 */
    {0x06, 0x49, 0x49, 0x49, 0x3e}, /* 9 */
    {0x00, 0x00, 0x36, 0x00, 0x00}, /* : */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* ; */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* < */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* = */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* > */
    {0x02, 0x01, 0x51, 0x09, 0x06}, /* ? */
    {0x00, 0x00, 0x00, 0x00, 0x00}, /* @ */
    {0x7e, 0x09, 0x09, 0x09, 0x7e}, /* A */
    {0x7f, 0x49, 0x49, 0x49, 0x36}, /* B */
    {0x3e, 0x41, 0x41, 0x41, 0x22}, /* C */
    {0x7f, 0x41, 0x41, 0x41, 0x3e}, /* D */
    {0x7f, 0x49, 0x49, 0x49, 0x41}, /* E */
    {0x7f, 0x09, 0x09, 0x09, 0x01}, /* F */
    {0x3e, 0x41, 0x49, 0x49, 0x3a}, /* G */
    {0x7f, 0x08, 0x08, 0x08, 0x7f}, /* H */
    {0x41, 0x41, 0x7f, 0x41, 0x41}, /* I */
    {0x20, 0x40, 0x41, 0x3f, 0x01}, /* J */
    {0x7f, 0x08, 0x14, 0x22, 0x41}, /* K */
    {0x7f, 0x40, 0x40, 0x40, 0x40}, /* L */
    {0x7f, 0x02, 0x0c, 0x02, 0x7f}, /* M */
    {0x7f, 0x02, 0x0c, 0x10, 0x7f}, /* N */
    {0x3e, 0x41, 0x41, 0x41, 0x3e}, /* O */
    {0x7f, 0x09, 0x09, 0x09, 0x06}, /* P */
    {0x3e, 0x41, 0x51, 0x21, 0x5e}, /* Q */
    {0x7f, 0x09, 0x19, 0x29, 0x46}, /* R */
    {0x26, 0x49, 0x49, 0x49, 0x32}, /* S */
    {0x01, 0x01, 0x7f, 0x01, 0x01}, /* T */
    {0x3f, 0x40, 0x40, 0x40, 0x3f}, /* U */
    {0x1f, 0x20, 0x40, 0x20, 0x1f}, /* V */
    {0x7f, 0x20, 0x18, 0x20, 0x7f}, /* W */
    {0x63, 0x14, 0x08, 0x14, 0x63}, /* X */
    {0x03, 0x04, 0x78, 0x04, 0x03}, /* Y */
    {0x61, 0x51, 0x49, 0x45, 0x43}, /* Z */
};

/* ── small helpers ───────────────────────────────────────────────────────────────────────── */

static uint32_t games_rand(games_t *g)
{
    uint32_t x = g->rng;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    g->rng = x;
    return x;
}

static void update_best(games_t *g, int idx, uint32_t score)
{
    if (idx >= 0 && idx < 3 && score > g->best[idx]) {
        g->best[idx] = score;
    }
}

static void clamp_i16(int *v, int lo, int hi)
{
    if (*v < lo) {
        *v = lo;
    }
    if (*v > hi) {
        *v = hi;
    }
}

static void rx_poll_if(games_t *g)
{
    if (g->rx_poll) {
        g->rx_poll(g);
    }
}

static void fill_rect(games_t *g, int x, int y, int w, int h, uint8_t col)
{
    int x0 = x, y0 = y, x1 = x + w, y1 = y + h;
    if (x0 < 0) {
        x0 = 0;
    }
    if (y0 < 0) {
        y0 = 0;
    }
    if (x1 > (int)GAMES_W) {
        x1 = (int)GAMES_W;
    }
    if (y1 > (int)GAMES_H) {
        y1 = (int)GAMES_H;
    }
    uint32_t word = (uint32_t)col * 0x01010101u;
    for (int yy = y0; yy < y1; yy++) {
        uint8_t *row = g->fb + (uint32_t)yy * GAMES_W;
        int xx = x0;
        for (; xx + 4 <= x1; xx += 4) {
            __builtin_memcpy(row + xx, &word, sizeof word);
        }
        for (; xx < x1; xx++) {
            row[xx] = col;
        }
    }
}

static void rect_outline(games_t *g, int x, int y, int w, int h, uint8_t col)
{
    fill_rect(g, x, y, w, 1, col);
    fill_rect(g, x, y + h - 1, w, 1, col);
    fill_rect(g, x, y, 1, h, col);
    fill_rect(g, x + w - 1, y, 1, h, col);
}

static const uint8_t *glyph_for(char c)
{
    unsigned idx = (c >= ' ' && c <= 'Z') ? (unsigned)(c - ' ') : 0u;
    return k_font[idx];
}

static int text_width(const char *s, int scale)
{
    int n = 0;
    while (s[n]) {
        n++;
    }
    return n ? n * 5 * scale + (n - 1) * scale : 0;
}

static void draw_text(games_t *g, int x, int y, int scale, uint8_t col, const char *s)
{
    for (int i = 0; s[i]; i++) {
        const uint8_t *gl = glyph_for(s[i]);
        for (int c = 0; c < 5; c++) {
            for (int r = 0; r < 7; r++) {
                if (gl[c] & (1u << r)) {
                    fill_rect(g, x + c * scale, y + r * scale, scale, scale, col);
                }
            }
        }
        x += 6 * scale;
    }
}

static void draw_text_center(games_t *g, int y, int scale, uint8_t col, const char *s)
{
    int x = ((int)GAMES_W - text_width(s, scale)) / 2;
    draw_text(g, x, y, scale, col, s);
}

static int append_str(char *buf, int len, const char *s)
{
    while (*s) {
        buf[len++] = *s++;
    }
    buf[len] = 0;
    return len;
}

static int append_u32(char *buf, int len, uint32_t v)
{
    char tmp[10];
    int n = 0;
    do {
        tmp[n++] = (char)('0' + v % 10u);
        v /= 10u;
    } while (v);
    while (n > 0) {
        buf[len++] = tmp[--n];
    }
    buf[len] = 0;
    return len;
}

static void draw_uint(games_t *g, int x, int y, int scale, uint8_t col, uint32_t v)
{
    char buf[12];
    append_u32(buf, 0, v);
    draw_text(g, x, y, scale, col, buf);
}

static void draw_uint_center(games_t *g, int cx, int y, int scale, uint8_t col, uint32_t v)
{
    char buf[12];
    append_u32(buf, 0, v);
    draw_text(g, cx - text_width(buf, scale) / 2, y, scale, col, buf);
}

static void draw_label_u32_center(games_t *g, int y, int scale, uint8_t col, const char *label, uint32_t v)
{
    char buf[24];
    int len = append_str(buf, 0, label);
    append_u32(buf, len, v);
    draw_text(g, ((int)GAMES_W - text_width(buf, scale)) / 2, y, scale, col, buf);
}

/* The enclosure cut-out: a rounded rectangle (radius 64) whose corners are black. */
static void mask_rounded(games_t *g)
{
    const int r = (int)GAMES_RADIUS;
    int x = r;
    for (int y = 0; y < r; y++) {
        int dy = r - y;
        while (x > 0) {
            int dx = r - (x - 1);
            if (dx * dx + dy * dy > r * r) {
                break;
            }
            x--;
        }
        for (int i = 0; i < x; i++) {
            g->fb[(uint32_t)y * GAMES_W + (uint32_t)i] = C_BLACK;
            g->fb[(uint32_t)y * GAMES_W + GAMES_W - 1u - (uint32_t)i] = C_BLACK;
            g->fb[(GAMES_H - 1u - (uint32_t)y) * GAMES_W + (uint32_t)i] = C_BLACK;
            g->fb[(GAMES_H - (uint32_t)y) * GAMES_W - 1u - (uint32_t)i] = C_BLACK;
        }
    }
}

static uint32_t view_score(const games_t *g)
{
    switch (g->view) {
    case GAMES_TETRIS:
        return g->t_score;
    case GAMES_PONG:
        return g->p_score;
    case GAMES_SNAKE:
        return g->s_score;
    default:
        return 0;
    }
}

static uint32_t view_best(const games_t *g)
{
    switch (g->view) {
    case GAMES_TETRIS:
        return g->best[0];
    case GAMES_PONG:
        return g->best[1];
    case GAMES_SNAKE:
        return g->best[2];
    default:
        return 0;
    }
}

static void draw_over_overlay(games_t *g)
{
    fill_rect(g, 48, 65, 200, 110, C_BLACK);
    rect_outline(g, 48, 65, 200, 110, C_GREY);
    draw_text_center(g, 82, 3, C_WHITE, "GAME OVER");
    draw_label_u32_center(g, 116, 2, C_YELLOW, "SCORE ", view_score(g));
    draw_label_u32_center(g, 140, 2, C_GREEN, "BEST ", view_best(g));
}

/* ── menu ────────────────────────────────────────────────────────────────────────────────── */

static void draw_menu(games_t *g)
{
    static const char *const items[4] = {"TETRIS", "PONG", "SNAKE", "QUIT"};
    draw_text_center(g, 36, 4, C_WHITE, "GAMES");
    fill_rect(g, 40, 80, 216, 2, C_GREY);
    for (int i = 0; i < 4; i++) {
        int y = 100 + i * 30;
        /* Each row has its own palette entry, so moving the highlight sends no pixels. */
        fill_rect(g, 78, y - 2, 140, 25, (uint8_t)(GAMES_PALETTE_N + (uint32_t)i));
        draw_text_center(g, y, 3, C_WHITE, items[i]);
    }
}

/* ── Tetris ──────────────────────────────────────────────────────────────────────────────── */

static const uint8_t k_piece_color[7] = {C_CYAN, C_YELLOW, C_MAGENTA, C_GREEN,
                                         C_RED,  C_BLUE,   C_ORANGE};

/* 4x4 bit masks (bit r*4+c), rotations 0..3 clockwise. I O T S Z J L. */
static const uint16_t k_tetris_shapes[7][4] = {
    {0x00f0, 0x4444, 0x0f00, 0x2222},
    {0x0660, 0x0660, 0x0660, 0x0660},
    {0x0270, 0x0464, 0x0e40, 0x2620},
    {0x0360, 0x0462, 0x06c0, 0x4620},
    {0x0630, 0x0264, 0x0c60, 0x2640},
    {0x0170, 0x0446, 0x0e80, 0x6220},
    {0x0470, 0x0644, 0x0e20, 0x2260},
};

uint32_t games_tetris_drop_ms(uint32_t lines)
{
    uint32_t level = 1u + lines / 10u;
    uint32_t dec = level > 1u ? (level - 1u) * 60u : 0u;
    uint32_t ms = dec >= 600u ? 100u : 700u - dec;
    return ms < 100u ? 100u : ms;
}

static void game_over(games_t *g)
{
    g->over = 1;
    g->over_ms = 2500u;
    g->dirty = 1;
}

static int tetris_collide_at(const games_t *g, int ox, int oy, uint8_t rot)
{
    uint16_t m = k_tetris_shapes[g->t_piece][rot];
    for (int r = 0; r < 4; r++) {
        for (int c = 0; c < 4; c++) {
            if (m & (1u << (r * 4 + c))) {
                int bx = ox + c;
                int by = oy + r;
                if (bx < 0 || bx >= GAMES_TETRIS_COLS || by >= GAMES_TETRIS_ROWS) {
                    return 1;
                }
                if (by >= 0 && g->board[(uint32_t)by * GAMES_TETRIS_COLS + (uint32_t)bx]) {
                    return 1;
                }
            }
        }
    }
    return 0;
}

static void tetris_spawn(games_t *g)
{
    g->t_piece = g->t_next;
    g->t_next = (uint8_t)(games_rand(g) % 7u);
    g->t_rot = 0;
    g->t_x = 3;
    g->t_y = 0;
    if (tetris_collide_at(g, 3, 0, 0)) {
        game_over(g);
    }
}

static void tetris_move(games_t *g, int dx)
{
    int nx = (int)g->t_x + dx;
    if (!tetris_collide_at(g, nx, (int)g->t_y, g->t_rot)) {
        g->t_x = (int16_t)nx;
        g->dirty = 1;
    }
}

static void tetris_rotate(games_t *g)
{
    static const int kicks[5] = {0, -1, 1, -2, 2};
    uint8_t nr = (uint8_t)((g->t_rot + 1u) & 3u);
    for (int k = 0; k < 5; k++) {
        int nx = (int)g->t_x + kicks[k];
        if (!tetris_collide_at(g, nx, (int)g->t_y, nr)) {
            g->t_x = (int16_t)nx;
            g->t_rot = nr;
            g->dirty = 1;
            return;
        }
    }
}

static void tetris_lock(games_t *g)
{
    uint16_t m = k_tetris_shapes[g->t_piece][g->t_rot];
    uint8_t col = k_piece_color[g->t_piece];
    for (int r = 0; r < 4; r++) {
        for (int c = 0; c < 4; c++) {
            if (m & (1u << (r * 4 + c))) {
                int bx = (int)g->t_x + c;
                int by = (int)g->t_y + r;
                if (bx >= 0 && bx < GAMES_TETRIS_COLS && by >= 0 && by < GAMES_TETRIS_ROWS) {
                    g->board[(uint32_t)by * GAMES_TETRIS_COLS + (uint32_t)bx] = col;
                }
            }
        }
    }
    int cleared = 0;
    for (int r = GAMES_TETRIS_ROWS - 1; r >= 0;) {
        int full = 1;
        for (int c = 0; c < GAMES_TETRIS_COLS; c++) {
            if (!g->board[(uint32_t)r * GAMES_TETRIS_COLS + (uint32_t)c]) {
                full = 0;
                break;
            }
        }
        if (full) {
            for (int rr = r; rr > 0; rr--) {
                for (int c = 0; c < GAMES_TETRIS_COLS; c++) {
                    g->board[(uint32_t)rr * GAMES_TETRIS_COLS + (uint32_t)c] =
                        g->board[(uint32_t)(rr - 1) * GAMES_TETRIS_COLS + (uint32_t)c];
                }
            }
            for (int c = 0; c < GAMES_TETRIS_COLS; c++) {
                g->board[(uint32_t)c] = 0;
            }
            cleared++;
        } else {
            r--;
        }
    }
    if (cleared) {
        static const uint32_t tab[5] = {0, 100, 300, 500, 800};
        uint32_t level = 1u + g->t_lines / 10u;
        uint32_t idx = cleared < 4 ? (uint32_t)cleared : 4u;
        g->t_score += tab[idx] * level;
        g->t_lines += (uint32_t)cleared;
        update_best(g, 0, g->t_score);
    }
    g->dirty = 1;
    tetris_spawn(g);
}

static void tetris_drop(games_t *g)
{
    int ny = (int)g->t_y + 1;
    if (!tetris_collide_at(g, (int)g->t_x, ny, g->t_rot)) {
        g->t_y = (int16_t)ny;
        g->dirty = 1;
    } else {
        tetris_lock(g);
    }
}

static void start_tetris(games_t *g)
{
    g->view = GAMES_TETRIS;
    g->over = 0;
    g->over_ms = 0;
    g->dirty = 1;
    g->full_pending = 1;
    g->frame_due = 0;
    g->frame_acc = 0;
    for (uint32_t i = 0; i < sizeof g->board; i++) {
        g->board[i] = 0;
    }
    g->t_score = 0;
    g->t_lines = 0;
    g->t_acc = 0;
    g->t_piece = 0;
    g->t_rot = 0;
    g->t_x = 3;
    g->t_y = 0;
    g->t_next = (uint8_t)(games_rand(g) % 7u);
    tetris_spawn(g);
}

static void draw_tetris(games_t *g)
{
    const int cell = 12;
    fill_rect(g, 87, 0, 1, (int)GAMES_H, C_GREY);
    fill_rect(g, 208, 0, 1, (int)GAMES_H, C_GREY);
    for (int r = 0; r < GAMES_TETRIS_ROWS; r++) {
        for (int c = 0; c < GAMES_TETRIS_COLS; c++) {
            uint8_t col = g->board[(uint32_t)r * GAMES_TETRIS_COLS + (uint32_t)c];
            if (col) {
                fill_rect(g, 88 + c * cell, r * cell, cell - 1, cell - 1, col);
            }
        }
    }
    uint16_t m = k_tetris_shapes[g->t_piece][g->t_rot];
    uint8_t col = k_piece_color[g->t_piece];
    for (int r = 0; r < 4; r++) {
        for (int c = 0; c < 4; c++) {
            if (m & (1u << (r * 4 + c))) {
                int bx = (int)g->t_x + c;
                int by = (int)g->t_y + r;
                if (bx >= 0 && bx < GAMES_TETRIS_COLS && by >= 0 && by < GAMES_TETRIS_ROWS) {
                    fill_rect(g, 88 + bx * cell, by * cell, cell - 1, cell - 1, col);
                }
            }
        }
    }
    draw_text(g, 14, 54, 2, C_GREY, "SCORE");
    draw_uint(g, 14, 70, 2, C_WHITE, g->t_score);
    draw_text(g, 14, 110, 2, C_GREY, "BEST");
    draw_uint(g, 14, 126, 2, C_WHITE, g->best[0]);
    draw_text(g, 14, 166, 2, C_GREY, "LEVEL");
    draw_uint(g, 14, 182, 2, C_WHITE, 1u + g->t_lines / 10u);
    draw_text(g, 229, 54, 2, C_GREY, "NEXT");
    uint16_t nm = k_tetris_shapes[g->t_next][0];
    uint8_t ncol = k_piece_color[g->t_next];
    for (int r = 0; r < 4; r++) {
        for (int c = 0; c < 4; c++) {
            if (nm & (1u << (r * 4 + c))) {
                fill_rect(g, 236 + c * 8, 78 + r * 8, 8, 8, ncol);
            }
        }
    }
}

/* ── Pong ────────────────────────────────────────────────────────────────────────────────── */

#define PONG_FIELD_X 24
#define PONG_FIELD_Y 72
#define PONG_FIELD_W 248
#define PONG_FIELD_H 144
#define PONG_TOP 76
#define PONG_BOTTOM 212
#define PONG_PADDLE_H 36
#define PONG_PADDLE_W 10
#define PONG_PLAYER_X 36
#define PONG_CPU_X 252
#define PONG_BALL 8
#define PONG_STEP_MS 33
#define PONG_WIN 5

static void pong_serve(games_t *g, int vx)
{
    g->p_ball_x = 144;
    g->p_ball_y = 140;
    g->p_vx = (int16_t)vx;
    g->p_vy = (games_rand(g) & 1u) ? 2 : -2;
}

static void pong_move_paddle(games_t *g, int dy)
{
    int ny = (int)g->p_paddle_y + dy;
    clamp_i16(&ny, PONG_TOP, PONG_BOTTOM - PONG_PADDLE_H);
    if (ny != (int)g->p_paddle_y) {
        g->p_paddle_y = (int16_t)ny;
        g->dirty = 1;
    }
}

static void pong_step(games_t *g)
{
    int target = (int)g->p_ball_y + PONG_BALL / 2 - PONG_PADDLE_H / 2;
    clamp_i16(&target, PONG_TOP, PONG_BOTTOM - PONG_PADDLE_H);
    if (target > (int)g->p_cpu_y) {
        g->p_cpu_y = (int16_t)(g->p_cpu_y + 2);
    } else if (target < (int)g->p_cpu_y) {
        g->p_cpu_y = (int16_t)(g->p_cpu_y - 2);
    }
    g->p_ball_x = (int16_t)(g->p_ball_x + g->p_vx);
    g->p_ball_y = (int16_t)(g->p_ball_y + g->p_vy);
    if (g->p_ball_y <= PONG_TOP) {
        g->p_ball_y = PONG_TOP;
        g->p_vy = (int16_t)(-g->p_vy);
    }
    if (g->p_ball_y >= PONG_BOTTOM - PONG_BALL) {
        g->p_ball_y = PONG_BOTTOM - PONG_BALL;
        g->p_vy = (int16_t)(-g->p_vy);
    }
    if (g->p_vx < 0 && g->p_ball_x <= PONG_PLAYER_X + PONG_PADDLE_W &&
        g->p_ball_x + PONG_BALL >= PONG_PLAYER_X && g->p_ball_y + PONG_BALL > g->p_paddle_y &&
        g->p_ball_y < g->p_paddle_y + PONG_PADDLE_H) {
        g->p_ball_x = PONG_PLAYER_X + PONG_PADDLE_W;
        g->p_vx = 4;
        int rel = (int)g->p_ball_y + PONG_BALL / 2 - ((int)g->p_paddle_y + PONG_PADDLE_H / 2);
        if (rel < -9) {
            g->p_vy = -4;
        } else if (rel > 9) {
            g->p_vy = 4;
        } else if (g->p_vy == 0) {
            g->p_vy = (int16_t)(rel < 0 ? -2 : 2);
        }
    }
    if (g->p_vx > 0 && g->p_ball_x + PONG_BALL >= PONG_CPU_X &&
        g->p_ball_x <= PONG_CPU_X + PONG_PADDLE_W && g->p_ball_y + PONG_BALL > g->p_cpu_y &&
        g->p_ball_y < g->p_cpu_y + PONG_PADDLE_H) {
        g->p_ball_x = PONG_CPU_X - PONG_BALL;
        g->p_vx = -4;
        int rel = (int)g->p_ball_y + PONG_BALL / 2 - ((int)g->p_cpu_y + PONG_PADDLE_H / 2);
        if (rel < -9) {
            g->p_vy = -4;
        } else if (rel > 9) {
            g->p_vy = 4;
        } else if (g->p_vy == 0) {
            g->p_vy = (int16_t)(rel < 0 ? -2 : 2);
        }
    }
    if (g->p_ball_x + PONG_BALL <= PONG_FIELD_X) {
        g->p_cpu_score++;
        if (g->p_cpu_score >= PONG_WIN) {
            game_over(g);
            return;
        }
        pong_serve(g, -4);
    } else if (g->p_ball_x >= PONG_FIELD_X + PONG_FIELD_W) {
        g->p_score++;
        update_best(g, 1, g->p_score);
        if (g->p_score >= PONG_WIN) {
            game_over(g);
            return;
        }
        pong_serve(g, 4);
    }
    g->dirty = 1;
}

static void start_pong(games_t *g)
{
    g->view = GAMES_PONG;
    g->over = 0;
    g->over_ms = 0;
    g->dirty = 1;
    g->full_pending = 1;
    g->frame_due = 0;
    g->frame_acc = 0;
    g->p_paddle_y = 126;
    g->p_cpu_y = 126;
    g->p_score = 0;
    g->p_cpu_score = 0;
    g->p_acc = 0;
    uint32_t r = games_rand(g);
    pong_serve(g, (r & 1u) ? 4 : -4);
}

static void draw_pong(games_t *g)
{
    draw_uint_center(g, 78, 20, 4, C_WHITE, g->p_score);
    draw_uint_center(g, 218, 20, 4, C_WHITE, g->p_cpu_score);
    fill_rect(g, PONG_FIELD_X, 58, PONG_FIELD_W, 1, C_GREY);
    rect_outline(g, PONG_FIELD_X, PONG_FIELD_Y, PONG_FIELD_W, PONG_FIELD_H, C_GREY);
    for (int y = PONG_TOP + 6; y <= PONG_BOTTOM - 16; y += 16) {
        fill_rect(g, 147, y, 2, 8, C_GREY);
    }
    fill_rect(g, PONG_PLAYER_X, g->p_paddle_y, PONG_PADDLE_W, PONG_PADDLE_H, C_CYAN);
    fill_rect(g, PONG_CPU_X, g->p_cpu_y, PONG_PADDLE_W, PONG_PADDLE_H, C_ORANGE);
    fill_rect(g, g->p_ball_x, g->p_ball_y, PONG_BALL, PONG_BALL, C_WHITE);
}

/* ── Snake ───────────────────────────────────────────────────────────────────────────────── */

#define SNAKE_STEP_START_MS 220u
#define SNAKE_STEP_MIN_MS 150u
#define SNAKE_STEP_RAMP_MS 10u
#define SNAKE_FOOD_NONE 0xFFFFu

uint32_t games_snake_step_ms(uint16_t len)
{
    uint32_t extra = len > 3u ? (uint32_t)(len - 3u) : 0u;
    uint32_t dec = extra * SNAKE_STEP_RAMP_MS;
    if (dec > SNAKE_STEP_START_MS - SNAKE_STEP_MIN_MS) {
        dec = SNAKE_STEP_START_MS - SNAKE_STEP_MIN_MS;
    }
    return SNAKE_STEP_START_MS - dec;
}

static int snake_occupied(const games_t *g, uint16_t cell)
{
    for (uint16_t i = 0; i < g->s_len; i++) {
        if (g->s_body[i] == cell) {
            return 1;
        }
    }
    return 0;
}

static uint16_t snake_find_food(games_t *g)
{
    uint32_t start = games_rand(g) % (uint32_t)GAMES_SNAKE_MAX;
    for (uint32_t k = 0; k < GAMES_SNAKE_MAX; k++) {
        uint16_t cell = (uint16_t)((start + k) % (uint32_t)GAMES_SNAKE_MAX);
        if (!snake_occupied(g, cell)) {
            return cell;
        }
    }
    return (uint16_t)SNAKE_FOOD_NONE;
}

static void snake_turn(games_t *g, int delta)
{
    uint8_t base = g->s_turn_n ? g->s_turn[g->s_turn_n - 1u] : g->s_dir;
    uint8_t nd = (uint8_t)((base + (delta > 0 ? 1u : 3u)) & 3u);
    if (g->s_turn_n < sizeof g->s_turn) {
        g->s_turn[g->s_turn_n++] = nd;
        g->dirty = 1;
    }
}

static void snake_step(games_t *g)
{
    if (g->s_turn_n) {
        g->s_dir = g->s_turn[0];
        for (unsigned i = 1; i < g->s_turn_n; i++) {
            g->s_turn[i - 1u] = g->s_turn[i];
        }
        g->s_turn_n--;
    }
    uint16_t head = g->s_body[0];
    int col = (int)(head % (uint16_t)GAMES_SNAKE_COLS);
    int row = (int)(head / (uint16_t)GAMES_SNAKE_COLS);
    int dx = 0, dy = 0;
    switch (g->s_dir) {
    case 0:
        dy = -1;
        break;
    case 1:
        dx = 1;
        break;
    case 2:
        dy = 1;
        break;
    default:
        dx = -1;
        break;
    }
    int nc = col + dx;
    int nr = row + dy;
    if (nc < 0 || nc >= GAMES_SNAKE_COLS || nr < 0 || nr >= GAMES_SNAKE_ROWS) {
        game_over(g);
        return;
    }
    uint16_t next = (uint16_t)((uint32_t)nr * GAMES_SNAKE_COLS + (uint32_t)nc);
    int grow = next == g->s_food;
    uint16_t limit = grow ? g->s_len : (uint16_t)(g->s_len - 1u);
    for (uint16_t i = 0; i < limit; i++) {
        if (g->s_body[i] == next) {
            game_over(g);
            return;
        }
    }
    if (grow) {
        if (g->s_len >= GAMES_SNAKE_MAX) {
            game_over(g);
            return;
        }
        uint32_t n = g->s_len;
        for (uint32_t i = n; i > 0; i--) {
            g->s_body[i] = g->s_body[i - 1u];
        }
        g->s_body[0] = next;
        g->s_len = (uint16_t)(g->s_len + 1u);
        g->s_score += 10u;
        update_best(g, 2, g->s_score);
        g->s_food = snake_find_food(g);
        if (g->s_food == SNAKE_FOOD_NONE) {
            game_over(g);
            return;
        }
    } else {
        for (uint32_t i = (uint32_t)g->s_len - 1u; i > 0; i--) {
            g->s_body[i] = g->s_body[i - 1u];
        }
        g->s_body[0] = next;
    }
    g->dirty = 1;
}

static void start_snake(games_t *g)
{
    g->view = GAMES_SNAKE;
    g->over = 0;
    g->over_ms = 0;
    g->dirty = 1;
    g->full_pending = 1;
    g->frame_due = 0;
    g->frame_acc = 0;
    g->s_score = 0;
    g->s_acc = 0;
    g->s_paused = 0;
    g->s_dir = 1; /* right */
    g->s_turn_n = 0;
    g->s_len = 3;
    uint16_t head = (uint16_t)(9u * GAMES_SNAKE_COLS + 14u);
    g->s_body[0] = head;
    g->s_body[1] = (uint16_t)(head - 1u);
    g->s_body[2] = (uint16_t)(head - 2u);
    g->s_food = snake_find_food(g);
}

static void draw_snake(games_t *g)
{
    const int cell = 8;
    const int fx = 36;
    const int fy = 72;
    char buf[24];
    int len = append_str(buf, 0, "SCORE ");
    append_u32(buf, len, g->s_score);
    draw_text(g, 24, 24, 2, C_WHITE, buf);
    len = append_str(buf, 0, "BEST ");
    append_u32(buf, len, g->best[2]);
    draw_text(g, (int)GAMES_W - 24 - text_width(buf, 2), 24, 2, C_WHITE, buf);
    fill_rect(g, 24, 48, 248, 1, C_GREY);
    rect_outline(g, fx - 1, fy - 1, GAMES_SNAKE_COLS * cell + 2, GAMES_SNAKE_ROWS * cell + 2, C_GREY);
    uint16_t food = g->s_food;
    if (food != SNAKE_FOOD_NONE && food < GAMES_SNAKE_MAX) {
        int cx = fx + (int)(food % (uint16_t)GAMES_SNAKE_COLS) * cell;
        int cy = fy + (int)(food / (uint16_t)GAMES_SNAKE_COLS) * cell;
        fill_rect(g, cx, cy, cell, cell, C_RED);
    }
    for (int i = (int)g->s_len - 1; i >= 0; i--) {
        uint16_t cur = g->s_body[i];
        int nx = (int)(cur % (uint16_t)GAMES_SNAKE_COLS) * cell;
        int ny = (int)(cur / (uint16_t)GAMES_SNAKE_COLS) * cell;
        fill_rect(g, fx + nx, fy + ny, cell, cell, i == 0 ? C_CYAN : C_GREEN);
    }
    /* Show the queued direction on this frame. The head advances on the next grid tick. */
    if (g->s_turn_n && !g->s_paused && !g->over) {
        static const uint8_t mark_x[4] = {3, 6, 3, 0};
        static const uint8_t mark_y[4] = {0, 3, 6, 3};
        unsigned dir = g->s_turn[0];
        int nx = fx + (int)(g->s_body[0] % GAMES_SNAKE_COLS) * cell;
        int ny = fy + (int)(g->s_body[0] / GAMES_SNAKE_COLS) * cell;
        fill_rect(g, nx + mark_x[dir], ny + mark_y[dir], 2, 2, C_WHITE);
    }
}

static void draw_paused(games_t *g)
{
    fill_rect(g, 68, 92, 160, 56, C_BLACK);
    rect_outline(g, 68, 92, 160, 56, C_GREY);
    draw_text_center(g, 108, 3, C_WHITE, "PAUSED");
}

/* ── state machine ───────────────────────────────────────────────────────────────────────── */

void games_init(games_t *g, uint32_t seed)
{
    g->view = GAMES_MENU;
    g->menu = 0;
    g->dirty = 1;
    g->full_pending = 1;
    g->frame_due = 0;
    g->frame_no = 0;
    g->shown_menu = UINT8_MAX;
    g->have_time = 0;
    g->last_ms = 0;
    g->frame_acc = 0;
    g->rng = seed ? seed : 0x12345678u;
    for (int i = 0; i < 3; i++) {
        g->best[i] = 0;
    }
    g->over = 0;
    g->over_ms = 0;
    g->rx_len = 0;
    g->rx_text = 1;
    g->rx_last_len = 0;
    g->rx_change_ms = 0;
    g->rx_poll = 0;
}

void games_request_hello(games_t *g)
{
    g->full_pending = 1;
    g->dirty = 1;
}

void games_quit(games_t *g)
{
    g->view = GAMES_QUIT;
}

int games_done(const games_t *g)
{
    return g->view == GAMES_QUIT;
}

int games_dirty(const games_t *g)
{
    return g->dirty || g->full_pending;
}

void games_key(games_t *g, games_key_t key)
{
    if (g->view == GAMES_QUIT) {
        return;
    }
    if (g->view == GAMES_MENU) {
        if (key == GAMES_KEY_LEFT) {
            g->menu = (uint8_t)((g->menu + 3u) % 4u);
            g->dirty = 1;
        } else if (key == GAMES_KEY_RIGHT) {
            g->menu = (uint8_t)((g->menu + 1u) % 4u);
            g->dirty = 1;
        } else {
            if (g->menu == 0) {
                start_tetris(g);
            } else if (g->menu == 1) {
                start_pong(g);
            } else if (g->menu == 2) {
                start_snake(g);
            } else {
                g->view = GAMES_QUIT;
            }
        }
        return;
    }
    if (g->over) {
        if (key == GAMES_KEY_CLICK) {
            g->over = 0;
            g->over_ms = 0;
            g->view = GAMES_MENU;
            g->full_pending = 1;
            g->dirty = 1;
        }
        return;
    }
    switch (g->view) {
    case GAMES_TETRIS:
        if (key == GAMES_KEY_LEFT) {
            tetris_move(g, -1);
        } else if (key == GAMES_KEY_RIGHT) {
            tetris_move(g, 1);
        } else {
            tetris_rotate(g);
        }
        break;
    case GAMES_PONG:
        if (key == GAMES_KEY_LEFT) {
            pong_move_paddle(g, -10);
        } else if (key == GAMES_KEY_RIGHT) {
            pong_move_paddle(g, 10);
        }
        break;
    case GAMES_SNAKE:
        if (key == GAMES_KEY_CLICK) {
            g->s_paused = (uint8_t)!g->s_paused;
            g->s_acc = 0;
            g->dirty = 1;
        } else {
            snake_turn(g, key == GAMES_KEY_LEFT ? -1 : 1);
        }
        break;
    default:
        break;
    }
}

void games_hid_key(games_t *g, uint8_t usage, int down)
{
    if (!down) {
        return; /* a release does nothing; the games act on each press / wheel detent */
    }
    if (g->view == GAMES_MENU) {
        /* the wheel's detents and the PC's Up / Down arrows move the menu (Up = previous) */
        if (usage == 0x5C || usage == 0x52) {
            games_key(g, GAMES_KEY_LEFT);
        } else if (usage == 0x5E || usage == 0x51) {
            games_key(g, GAMES_KEY_RIGHT);
        } else if (usage == 0x28 || usage == 0x2C) {
            games_key(g, GAMES_KEY_CLICK);
        }
        return;
    }
    if (usage == 0x5C || usage == 0x50) {
        games_key(g, GAMES_KEY_LEFT);
    } else if (usage == 0x5E || usage == 0x4F) {
        games_key(g, GAMES_KEY_RIGHT);
    } else if (usage == 0x28 || usage == 0x2C) {
        games_key(g, GAMES_KEY_CLICK);
    }
}

static int rx_text_byte(uint8_t b)
{
    return b == '\r' || b == '\n' || b == '\t' || (b >= 0x20 && b < 0x7F);
}

static int cobs_decode(const uint8_t *in, uint32_t n, uint8_t *out)
{
    uint32_t i = 0, o = 0;
    while (i < n) {
        uint8_t code = in[i];
        if (code == 0 || i + (uint32_t)code > n) {
            return -1;
        }
        uint32_t k = (uint32_t)code - 1u;
        for (uint32_t j = 0; j < k; j++) {
            out[o++] = in[i + 1u + j];
        }
        i += code;
        if (code != 0xFF && i < n) {
            out[o++] = 0;
        }
    }
    return (int)o;
}

static void rx_process_run(games_t *g)
{
    uint32_t n = g->rx_len;
    g->rx_len = 0;
    if (!n) {
        return;
    }
    int text = 1;
    for (uint32_t i = 0; i < n; i++) {
        if (!rx_text_byte(g->rx[i])) {
            text = 0;
            break;
        }
    }
    if (text) {
        while (n > 0 && (g->rx[n - 1] == '\r' || g->rx[n - 1] == '\n')) {
            n--;
        }
        if (n == 0) {
            return;
        }
        if (n == 5 && g->rx[0] == 'h' && g->rx[1] == 'e' && g->rx[2] == 'l' && g->rx[3] == 'l' &&
            g->rx[4] == 'o') {
            games_request_hello(g);
        } else {
            games_quit(g);
        }
        return;
    }
    if (n == 1 && g->rx[0] == 0x03) {
        games_quit(g); /* a raw Ctrl-C delimited by 0x00 */
        return;
    }
    uint8_t dec[32];
    int m = cobs_decode(g->rx, n, dec);
    if (m < 5) {
        return;
    }
    uint16_t crc = 0xFFFFu;
    for (int i = 0; i < m - 2; i++) {
        crc = dispenc_crc(crc, dec[i]);
    }
    if (crc != (uint16_t)(dec[m - 2] | (dec[m - 1] << 8))) {
        return;
    }
    if (dec[0] == 0x10 && m == 5) {
        games_hid_key(g, dec[1], dec[2] != 0);
    }
}

void games_rx_byte(games_t *g, uint8_t b)
{
    if (b == 0) {
        if (g->rx_len || !g->rx_text) {
            rx_process_run(g);
        }
        g->rx_len = 0;
        g->rx_text = 1;
        return;
    }
    if (g->rx_len == 1 && g->rx[0] == 0x03 && (b == 0 || rx_text_byte(b))) {
        /* a raw Ctrl-C followed by a delimiter / text: it ends the games */
        games_quit(g);
        g->rx_len = 0;
        g->rx_text = 1;
        if (b == 0) {
            return;
        }
    } else if (b == 0x03 && g->rx_len == 0 && g->rx_text) {
        /* could be a raw Ctrl-C or the COBS code byte of a packet starting with 0x03 */
        g->rx[0] = 0x03;
        g->rx_len = 1;
        g->rx_text = 0;
        return;
    }
    if ((b == '\r' || b == '\n') && (g->rx_len == 0 || g->rx_text)) {
        if (g->rx_len) {
            rx_process_run(g);
        }
        g->rx_len = 0;
        g->rx_text = 1;
        return;
    }
    if (g->rx_len < sizeof g->rx) {
        if (g->rx_len == 0) {
            g->rx_text = (uint8_t)(rx_text_byte(b) ? 1 : 0);
        } else if (!rx_text_byte(b)) {
            g->rx_text = 0;
        }
        g->rx[g->rx_len++] = b;
    } else {
        g->rx_text = 0;
    }
}

void games_tick(games_t *g, uint32_t now_ms)
{
    uint32_t dt;
    if (!g->have_time) {
        g->have_time = 1;
        g->last_ms = now_ms;
        dt = 0;
    } else {
        dt = now_ms - g->last_ms;
        g->last_ms = now_ms;
    }
    if (dt > 500u) {
        dt = 500u;
    }
    /* a lone raw Ctrl-C has no delimiter: take it after a short quiet time */
    if (g->rx_len != g->rx_last_len) {
        g->rx_last_len = g->rx_len;
        g->rx_change_ms = now_ms;
    } else if (g->rx_len == 1 && g->rx[0] == 0x03 &&
               (uint32_t)(now_ms - g->rx_change_ms) >= 50u) {
        games_quit(g);
        g->rx_len = 0;
        g->rx_text = 1;
        g->rx_last_len = 0;
    }
    if (g->view == GAMES_MENU || g->view == GAMES_QUIT) {
        return;
    }
    if (g->over) {
        if (dt >= g->over_ms) {
            g->over = 0;
            g->over_ms = 0;
            g->view = GAMES_MENU;
            g->full_pending = 1;
            g->dirty = 1;
        } else {
            g->over_ms -= dt;
        }
        return;
    }
    g->frame_acc += dt;
    while (g->frame_acc >= 33u) {
        g->frame_acc -= 33u;
        g->frame_due = 1;
        g->dirty = 1;
    }
    switch (g->view) {
    case GAMES_TETRIS: {
        g->t_acc += dt;
        uint32_t interval = games_tetris_drop_ms(g->t_lines);
        while (g->t_acc >= interval && !g->over) {
            g->t_acc -= interval;
            tetris_drop(g);
            interval = games_tetris_drop_ms(g->t_lines);
        }
        break;
    }
    case GAMES_PONG: {
        g->p_acc += dt;
        int changed = 0;
        while (g->p_acc >= PONG_STEP_MS && !g->over) {
            g->p_acc -= PONG_STEP_MS;
            pong_step(g);
            changed = 1;
        }
        if (changed && !g->over) {
            g->dirty = 1;
        }
        break;
    }
    case GAMES_SNAKE: {
        if (!g->s_paused) {
            g->s_acc += dt;
            int changed = 0;
            uint32_t step = games_snake_step_ms(g->s_len);
            while (g->s_acc >= step && !g->over) {
                g->s_acc -= step;
                snake_step(g);
                step = games_snake_step_ms(g->s_len);
                changed = 1;
            }
            if (changed && !g->over) {
                g->dirty = 1;
            }
        }
        break;
    }
    default:
        break;
    }
}

void games_draw(games_t *g)
{
    g->dirty = 0; /* cleared first: a key received during the draw marks it again */
    fill_rect(g, 0, 0, (int)GAMES_W, (int)GAMES_H, C_BLACK);
    switch (g->view) {
    case GAMES_MENU:
        draw_menu(g);
        break;
    case GAMES_TETRIS:
        draw_tetris(g);
        break;
    case GAMES_PONG:
        draw_pong(g);
        break;
    case GAMES_SNAKE:
        draw_snake(g);
        if (g->s_paused && !g->over) {
            draw_paused(g);
        }
        break;
    default:
        break;
    }
    if (g->over && g->view >= GAMES_TETRIS && g->view <= GAMES_SNAKE) {
        draw_over_overlay(g);
    }
    mask_rounded(g);
}

int games_send(games_t *g, uint8_t *buf, games_put_fn put, void *ctx)
{
    int sent = 0;
    bool full = g->full_pending != 0;
    bool menu = g->view == GAMES_MENU;
    uint8_t selected = g->menu;
    if (full) {
        g->full_pending = 0;
        g->frame_due = 0;
        uint32_t n = dispenc_hello_pkt((uint16_t)GAMES_W, (uint16_t)GAMES_H, 0, 0, buf);
        put(ctx, buf, n);
        n = dispenc_palette_pkt(0, k_games_palette, (uint32_t)(GAMES_PALETTE_N * 3u), buf);
        put(ctx, buf, n);
        /* HELLO already clears the receiver to index zero. Send only the non-black spans. */
        for (uint32_t i = 0; i < sizeof g->shown; i++) {
            g->shown[i] = C_BLACK;
        }
        g->shown_menu = UINT8_MAX;
        sent = 1;
    }
    if (menu && g->shown_menu != selected) {
        uint8_t colors[4 * 3] = {0};
        for (size_t i = 0; i < 3; i++) {
            colors[selected * 3u + i] = k_games_palette[C_BLUE * 3u + i];
        }
        uint32_t n = dispenc_palette_pkt(GAMES_PALETTE_N, colors, sizeof colors, buf);
        put(ctx, buf, n);
        g->shown_menu = selected;
        sent = 1;
    }
    if (menu && !full) {
        /* Only the palette changes while the menu stays open. */
        rx_poll_if(g);
        goto finish;
    }
    for (int y = 0; y < (int)GAMES_H; y++) {
        const uint8_t *row = g->fb + (uint32_t)y * GAMES_W;
        const uint8_t *old = g->shown + (uint32_t)y * GAMES_W;
        rx_poll_if(g);
        if (g->view == GAMES_QUIT) {
            return sent;
        }
        int x = 0;
        while (x < (int)GAMES_W) {
            if (row[x] == old[x]) {
                x++;
                continue;
            }
            int start = x;
            int last = x;
            int i = x + 1;
            while (i < (int)GAMES_W && i - last <= 2) {
                if (row[i] != old[i]) {
                    last = i;
                }
                i++;
            }
            uint32_t len = (uint32_t)(last - start + 1);
            uint32_t n = dispenc_pixels_pkt((uint32_t)y * GAMES_W + (uint32_t)start,
                                            row + start, len, buf);
            put(ctx, buf, n);
            rx_poll_if(g);
            for (uint32_t k = 0; k < len; k++) {
                g->shown[(uint32_t)y * GAMES_W + (uint32_t)start + k] = row[start + (int)k];
            }
            sent = 1;
            x = last + 1;
            if (g->view == GAMES_QUIT) {
                return sent;
            }
        }
    }
finish:
    if (sent || g->frame_due) {
        g->frame_due = 0;
        uint16_t fr = g->frame_no;
        g->frame_no = (uint16_t)(fr + 1u);
        uint32_t n = dispenc_frame_pkt(fr, buf);
        put(ctx, buf, n);
        return 1;
    }
    return 0;
}
