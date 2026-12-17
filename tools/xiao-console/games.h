/* games.h — the XIAO test console's games (menu: Tetris, Pong, Snake, Quit) on a 296x240
 * framebuffer sent in the Mate display protocol (docs/DISPLAY.md). Pure logic + rendering + the
 * protocol's changed-area sender; the console (console.c) provides the UART and time.
 *
 * Input comes back from the Mate's display view as KEY packets: Keypad 4 (0x5C) / Keypad 6 (0x5E)
 * are the wheel's detents (left / right), Enter (0x28, sent together with Ctrl) is the short
 * click. A long press is not used. Ctrl-C or any UART text command ends the games.
 *
 * The C module is host-tested (tests/native/test_games.cpp); tools/xiao-console-rs/src/games.rs is
 * its Rust twin and renders the same framebuffer for the same state.
 */
#pragma once
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Full Mate panel resolution; the corners of the rounded enclosure cut-out (radius 64 px) are
 * masked black, and the layouts keep their content clear of them. */
#define GAMES_W 296u
#define GAMES_H 240u
#define GAMES_RADIUS 64u
#define GAMES_PALETTE_N 10u

#define GAMES_TETRIS_COLS 10
#define GAMES_TETRIS_ROWS 20
#define GAMES_SNAKE_COLS 28
#define GAMES_SNAKE_ROWS 18
#define GAMES_SNAKE_MAX (GAMES_SNAKE_COLS * GAMES_SNAKE_ROWS)

extern const uint8_t k_games_palette[GAMES_PALETTE_N * 3];

typedef enum {
    GAMES_MENU = 0,
    GAMES_TETRIS = 1,
    GAMES_PONG = 2,
    GAMES_SNAKE = 3,
    GAMES_QUIT = 4,
} games_view_t;

typedef enum {
    GAMES_KEY_LEFT = 0,  /* Keypad 4 / Left, one wheel detent */
    GAMES_KEY_RIGHT = 1, /* Keypad 6 / Right, one wheel detent */
    GAMES_KEY_CLICK = 2, /* Enter (the Mate's short click) */
} games_key_t;

typedef void (*games_put_fn)(void *ctx, const uint8_t *p, uint32_t len);

typedef struct games {
    uint8_t fb[GAMES_W * GAMES_H];
    uint8_t shown[GAMES_W * GAMES_H]; /* what the receiver has: the diff base */
    uint8_t view;                     /* games_view_t */
    uint8_t menu;                     /* 0..3 */
    uint8_t dirty;                    /* redraw + send */
    uint8_t full_pending;             /* HELLO + PALETTE + a whole frame */
    uint8_t frame_due;                /* the 30 Hz game frame is due: send FRAME even if unchanged */
    uint16_t frame_no;
    uint8_t shown_menu; /* current menu highlight in the receiver palette */
    void (*rx_poll)(struct games *);  /* process queued UART input between packets and rows */
    uint8_t have_time;
    uint32_t last_ms;
    uint32_t rng;
    uint32_t best[3]; /* Tetris, Pong, Snake (RAM, across games) */
    uint8_t over;     /* game over overlay */
    uint32_t over_ms; /* until the return to the menu */
    /* Tetris */
    uint8_t board[GAMES_TETRIS_COLS * GAMES_TETRIS_ROWS];
    uint8_t t_piece, t_next, t_rot;
    int16_t t_x, t_y;
    uint32_t t_score, t_lines;
    uint32_t t_acc;
    /* Pong */
    int16_t p_paddle_y, p_cpu_y;
    int16_t p_ball_x, p_ball_y, p_vx, p_vy;
    uint32_t p_score, p_cpu_score;
    uint32_t p_acc;
    /* Snake */
    uint16_t s_body[GAMES_SNAKE_MAX];
    uint16_t s_len;
    uint8_t s_dir;
    uint8_t s_turn[2]; /* queued relative turns, at most two wheel detents */
    uint8_t s_turn_n;
    uint16_t s_food;
    uint32_t s_score;
    uint32_t s_acc;
    uint8_t s_paused;
    uint32_t frame_acc; /* 30 Hz render cadence */
    /* UART receive parser: a run between 0x00 delimiters */
    uint8_t rx[32];
    uint8_t rx_len;
    uint8_t rx_text;
    uint8_t rx_last_len;
    uint32_t rx_change_ms;
} games_t;

void games_init(games_t *g, uint32_t seed);
void games_request_hello(games_t *g);
void games_quit(games_t *g);
int games_done(const games_t *g);
int games_dirty(const games_t *g);

/* All input, parsed from a raw UART byte: KEY packets (HID usages), the receiver's `hello` line,
 * Ctrl-C (0x03) and any other UART text line (which ends the games). */
void games_rx_byte(games_t *g, uint8_t b);
void games_hid_key(games_t *g, uint8_t usage, int down);
void games_key(games_t *g, games_key_t key);

void games_tick(games_t *g, uint32_t now_ms);
void games_draw(games_t *g);
/* Sends HELLO/PALETTE/a full frame when asked (start, `hello`), else only the changed spans of
 * each row and FRAME. Returns 1 if a frame went out. `buf` is DISPENC_PACKET_MAX bytes of scratch. */
int games_send(games_t *g, uint8_t *buf, games_put_fn put, void *ctx);

/* Tetris gravity interval for a given line count (it gets shorter with every level). */
uint32_t games_tetris_drop_ms(uint32_t lines);

/* Snake step interval for a given length: 220 ms at length 3, 10 ms faster per food, min 150 ms. */
uint32_t games_snake_step_ms(uint16_t len);

#ifdef __cplusplus
}
#endif
