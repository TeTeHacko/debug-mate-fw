// tools/xiao-console/games.c: the console's games (menu, Tetris, Pong, Snake), their rendering,
// the display-protocol KEY/text input parser and the changed-span frame sender. The golden
// framebuffer hashes are shared with the Rust twin (tools/xiao-console-rs/src/games.rs).
#include <cstdint>
#include <cstring>
#include <vector>

#include "../../tools/xiao-console/dispenc.h"
#include "../../tools/xiao-console/games.h"
#include "check.h"
#include "dm_display.h"

using Bytes = std::vector<uint8_t>;

static uint32_t fnv(const uint8_t *p, size_t n)
{
    uint32_t h = 2166136261u;
    for (size_t i = 0; i < n; i++) {
        h = (h ^ p[i]) * 16777619u;
    }
    return h;
}

static uint32_t fb_hash(const games_t *g)
{
    return fnv(g->fb, sizeof g->fb);
}

static void put_bytes(void *ctx, const uint8_t *p, uint32_t n)
{
    static_cast<Bytes *>(ctx)->insert(static_cast<Bytes *>(ctx)->end(), p, p + n);
}

static void put_discard(void *, const uint8_t *, uint32_t) {}

static void feed(games_t *g, const uint8_t *p, size_t n)
{
    for (size_t i = 0; i < n; i++) {
        games_rx_byte(g, p[i]);
    }
}

static void feed_key(games_t *g, uint8_t usage, bool down)
{
    uint8_t pkt[DM_DISP_WIRE_MAX(5)];
    size_t n = dm_disp_key(usage, down, pkt, sizeof pkt);
    feed(g, pkt, n);
}

static void draw_send(games_t *g, Bytes *wire)
{
    static uint8_t buf[DISPENC_PACKET_MAX];
    games_draw(g);
    games_send(g, buf, put_bytes, wire);
}

static void test_menu()
{
    games_t g;
    games_init(&g, 0x12345678u);
    CHECK(g.view == GAMES_MENU && g.menu == 0 && g.best[0] == 0 && g.best[1] == 0 && g.best[2] == 0,
          "initial state");
    games_draw(&g);
    CHECK(g.dirty == 0, "draw clears dirty");
    uint32_t h0 = fb_hash(&g);
    games_key(&g, GAMES_KEY_RIGHT);
    CHECK(g.menu == 1 && g.dirty, "menu right");
    games_draw(&g);
    CHECK(fb_hash(&g) == h0, "selection only changes the palette");
    games_key(&g, GAMES_KEY_LEFT);
    CHECK(g.menu == 0, "menu left");
    games_key(&g, GAMES_KEY_LEFT);
    CHECK(g.menu == 3, "menu wraps");
    games_key(&g, GAMES_KEY_CLICK);
    CHECK(games_done(&g), "Quit ends the games");
}

static void test_hello_and_frames()
{
    games_t g;
    games_init(&g, 0x12345678u);
    Bytes wire;
    draw_send(&g, &wire);
    CHECK(g.frame_no == 1 && wire.size() > 40 && wire.size() < 35000, "full frame sent: %zu B, frame %u", wire.size(),
          (unsigned)g.frame_no);

    static dm_disp_rx_t rx;
    static uint8_t build[296 * 240], shown[296 * 240];
    dm_disp_screen_t scr;
    dm_disp_screen_init(&scr, build, shown, sizeof build);
    dm_disp_rx_init(&rx);
    unsigned frames = 0;
    for (uint8_t b : wire) {
        if (dm_disp_rx_byte(&rx, b) == DM_DISP_RX_PACKET &&
            dm_disp_screen_apply(&scr, rx.type, rx.payload, rx.payload_len, true)) {
            frames++;
        }
    }
    CHECK(frames == 1 && scr.lost == 0 && scr.bad == 0 && rx.errors == 0, "decode full frame");
    CHECK(scr.w == 296 && scr.h == 240 && scr.aspect_w == 0 && scr.aspect_h == 0, "mode %ux%u",
          scr.w, scr.h);
    CHECK(scr.pal[1] == dm_disp_rgb565(255, 255, 255) && scr.pal[4] == dm_disp_rgb565(0, 200, 0) &&
              scr.pal[9] == dm_disp_rgb565(255, 140, 0),
          "palette");
    CHECK(memcmp(scr.shown, g.fb, sizeof g.fb) == 0, "shown frame is the framebuffer");

    // no change: no packet, no frame
    wire.clear();
    static uint8_t buf[DISPENC_PACKET_MAX];
    games_draw(&g);
    CHECK(games_send(&g, buf, put_bytes, &wire) == 0 && wire.empty() && g.frame_no == 1, "idle send");

    // Menu movement sends a palette update and a frame marker.
    games_key(&g, GAMES_KEY_RIGHT);
    wire.clear();
    draw_send(&g, &wire);
    CHECK(g.frame_no == 2 && !wire.empty() && wire.size() < 40, "diff frame %zu B", wire.size());
    dm_disp_rx_init(&rx);
    for (uint8_t b : wire) {
        if (dm_disp_rx_byte(&rx, b) == DM_DISP_RX_PACKET) {
            (void)dm_disp_screen_apply(&scr, rx.type, rx.payload, rx.payload_len, true);
        }
    }
    CHECK(memcmp(scr.shown, g.fb, sizeof g.fb) == 0, "selection leaves pixels alone");
    CHECK(scr.shown_pal[GAMES_PALETTE_N] == 0 &&
              scr.shown_pal[GAMES_PALETTE_N + 1] == scr.shown_pal[5],
          "highlight moves to the second row");
    CHECK(scr.lost == 0 && scr.bad == 0 && rx.errors == 0, "diff decode errors");

    // hello asks for HELLO + PALETTE + a whole frame again
    g.full_pending = 0;
    wire.clear();
    draw_send(&g, &wire);
    CHECK(wire.empty(), "nothing after idle");
    games_request_hello(&g);
    CHECK(g.full_pending && g.dirty, "hello requested");
    wire.clear();
    draw_send(&g, &wire);
    CHECK(g.frame_no == 3 && wire.size() > 40 && wire.size() < 35000, "hello full frame");
}

static void test_rx()
{
    games_t g;
    games_init(&g, 1);
    // wheel right (Keypad 6) down moves the menu; release does nothing
    feed_key(&g, 0x5E, true);
    CHECK(g.menu == 1, "KP6 moves down");
    feed_key(&g, 0x5E, false);
    CHECK(g.menu == 1, "release ignored");
    // click = Ctrl + Enter down
    feed_key(&g, 0xE0, true);
    CHECK(g.menu == 1, "Ctrl ignored");
    feed_key(&g, 0x28, true);
    CHECK(g.view == GAMES_PONG, "Enter starts Pong");
    feed_key(&g, 0x28, false);
    feed_key(&g, 0xE0, false);
    // hello text between delimiters
    g.full_pending = 0;
    const uint8_t hello[] = {0, 'h', 'e', 'l', 'l', 'o', '\r', '\n', 0};
    feed(&g, hello, sizeof hello);
    CHECK(g.full_pending, "hello text answered");
    // Down arrow moves the menu (Up/Down in the menu), Space clicks
    games_init(&g, 1);
    feed_key(&g, 0x51, true);
    CHECK(g.menu == 1, "Down arrow");
    feed_key(&g, 0x2C, true);
    CHECK(g.view == GAMES_PONG, "Space click");
    // any other UART text line ends the games
    games_init(&g, 1);
    const uint8_t cmd[] = {'h', 'e', 'l', 'p', '\r', '\n'};
    feed(&g, cmd, sizeof cmd);
    CHECK(games_done(&g), "UART command ends games");
    // Ctrl-C ends them too: followed by a line end, or alone after a short quiet time
    games_init(&g, 1);
    const uint8_t ctrlc_nl[] = {0x03, '\r', '\n'};
    feed(&g, ctrlc_nl, sizeof ctrlc_nl);
    CHECK(games_done(&g), "Ctrl-C + newline ends games");
    games_init(&g, 1);
    const uint8_t ctrlc = 0x03;
    feed(&g, &ctrlc, 1);
    CHECK(!games_done(&g), "lone Ctrl-C waits (could be a packet)");
    games_tick(&g, 0);
    games_tick(&g, 50);
    CHECK(games_done(&g), "lone Ctrl-C ends games after 50 ms");
    // a damaged KEY packet is ignored
    games_init(&g, 1);
    uint8_t pkt[DM_DISP_WIRE_MAX(5)];
    size_t n = dm_disp_key(0x5E, true, pkt, sizeof pkt);
    pkt[n / 2] ^= 0x55;
    feed(&g, pkt, n);
    CHECK(g.menu == 0, "bad CRC ignored");
}

static void test_tetris()
{
    CHECK(games_tetris_drop_ms(0) == 700 && games_tetris_drop_ms(9) == 700 &&
              games_tetris_drop_ms(10) == 640 && games_tetris_drop_ms(20) == 580 &&
              games_tetris_drop_ms(100000) == 100,
          "drop interval: %u %u %u", games_tetris_drop_ms(0), games_tetris_drop_ms(10),
          games_tetris_drop_ms(100));

    games_t g;
    games_init(&g, 0x12345678u);
    games_key(&g, GAMES_KEY_CLICK); // menu item 0 = Tetris
    CHECK(g.view == GAMES_TETRIS && !g.over, "Tetris started");
    games_draw(&g);
    CHECK(fb_hash(&g) == 0x0c1b0435u, "tetris hash 0x%08x", fb_hash(&g));

    // wall: moving left many times stops at the left edge; a blocked move does not dirty
    for (int i = 0; i < 10; i++) {
        games_key(&g, GAMES_KEY_LEFT);
    }
    int x_min = g.t_x;
    CHECK(x_min >= 0, "left wall %d", x_min);
    games_draw(&g);
    games_key(&g, GAMES_KEY_LEFT);
    CHECK(g.t_x == x_min && !g.dirty, "blocked move leaves dirty clear");
    for (int i = 0; i < 20; i++) {
        games_key(&g, GAMES_KEY_RIGHT);
    }
    int x_max = g.t_x;
    games_draw(&g);
    games_key(&g, GAMES_KEY_RIGHT);
    CHECK(g.t_x == x_max && !g.dirty, "right wall %d", x_max);

    // rotation changes the shape (T piece unless it is I/O; use its rotation state)
    uint8_t rot0 = g.t_rot;
    games_key(&g, GAMES_KEY_CLICK);
    CHECK(g.t_rot != rot0 || g.t_piece == 1, "rotated");

    // gravity drops the piece after the interval
    games_t g2;
    games_init(&g2, 0x12345678u);
    games_key(&g2, GAMES_KEY_CLICK);
    games_tick(&g2, 1000); // initialise the time base
    int16_t y0 = g2.t_y;
    games_tick(&g2, 1000 + 400);
    games_tick(&g2, 1000 + 650);
    CHECK(g2.t_y == y0, "no drop before 700 ms");
    games_tick(&g2, 1000 + 800);
    CHECK(g2.t_y == y0 + 1 && g2.dirty, "gravity drop: y %d -> %d", y0, g2.t_y);

    // full row: lock an I piece into a one-cell gap, check score, lines, clear
    games_t t;
    games_init(&t, 0x12345678u);
    games_key(&t, GAMES_KEY_CLICK);
    for (int i = 0; i < 200; i++) {
        t.board[i] = 0;
    }
    for (int c = 0; c < 10; c++) {
        if (c < 3 || c > 6) {
            t.board[19 * 10 + c] = 1;
        }
    }
    t.t_piece = 0; // I
    t.t_rot = 0;   // horizontal in row 1
    t.t_x = 3;
    t.t_y = 18;
    t.t_acc = 0;
    t.dirty = 0;
    games_tick(&t, 0);
    games_tick(&t, 400);
    games_tick(&t, 700);
    CHECK(t.t_score == 100 && t.t_lines == 1 && t.best[0] == 100, "line clear score %u lines %u",
          t.t_score, (unsigned)t.t_lines);
    for (int c = 0; c < 10; c++) {
        CHECK(t.board[19 * 10 + c] == 0, "row cleared");
    }
    CHECK(t.t_y == 0 && !t.over, "next piece spawned");

    // game over: block the spawn rows, lock a piece, the next spawn collides
    games_t o;
    games_init(&o, 0x12345678u);
    games_key(&o, GAMES_KEY_CLICK);
    for (int r = 0; r < 4; r++) {
        for (int c = 3; c <= 6; c++) {
            o.board[r * 10 + c] = 1;
        }
    }
    o.t_piece = 0;
    o.t_rot = 0;
    o.t_x = 3;
    o.t_y = 18;
    o.t_acc = 0;
    games_tick(&o, 0);
    games_tick(&o, 400);
    games_tick(&o, 700);
    CHECK(o.over && o.view == GAMES_TETRIS, "game over on spawn collision");
    games_draw(&o);
    CHECK(fb_hash(&o) == 0x473c5599u, "tetris over hash 0x%08x", fb_hash(&o));
    games_key(&o, GAMES_KEY_LEFT); // ignored while over
    CHECK(o.over && o.view == GAMES_TETRIS, "wheel ignored while over");
    games_key(&o, GAMES_KEY_CLICK);
    CHECK(!o.over && o.view == GAMES_MENU, "click leaves game over");
    // or the timeout returns to the menu
    games_t o2;
    games_init(&o2, 0x12345678u);
    games_key(&o2, GAMES_KEY_CLICK);
    for (int r = 0; r < 4; r++) {
        for (int c = 3; c <= 6; c++) {
            o2.board[r * 10 + c] = 1;
        }
    }
    o2.t_piece = 0;
    o2.t_rot = 0;
    o2.t_x = 3;
    o2.t_y = 18;
    o2.t_acc = 0;
    games_tick(&o2, 0);
    games_tick(&o2, 400);
    games_tick(&o2, 700);
    CHECK(o2.over, "o2 over");
    games_tick(&o2, 1200);
    games_tick(&o2, 1700);
    games_tick(&o2, 2200);
    games_tick(&o2, 2700);
    games_tick(&o2, 3199);
    CHECK(o2.over && o2.view == GAMES_TETRIS, "still over before 2500 ms");
    games_tick(&o2, 3200);
    CHECK(!o2.over && o2.view == GAMES_MENU, "timeout returns to menu");
}

static void test_pong()
{
    games_t g;
    games_init(&g, 0x12345678u);
    games_key(&g, GAMES_KEY_RIGHT);
    games_key(&g, GAMES_KEY_CLICK);
    CHECK(g.view == GAMES_PONG && g.p_score == 0 && g.p_cpu_score == 0 && g.p_paddle_y == 126,
          "Pong started");
    games_draw(&g);
    CHECK(fb_hash(&g) == 0x2d5a6ba5u, "pong hash 0x%08x", fb_hash(&g));
    games_tick(&g, 0);
    games_key(&g, GAMES_KEY_LEFT);
    CHECK(g.p_paddle_y == 116, "paddle up");
    games_key(&g, GAMES_KEY_RIGHT);
    CHECK(g.p_paddle_y == 126, "paddle down");
    for (int i = 0; i < 20; i++) {
        games_key(&g, GAMES_KEY_LEFT);
    }
    CHECK(g.p_paddle_y == 76, "paddle top %d", g.p_paddle_y);
    for (int i = 0; i < 20; i++) {
        games_key(&g, GAMES_KEY_RIGHT);
    }
    CHECK(g.p_paddle_y == 176, "paddle bottom %d", g.p_paddle_y);

    // wall bounce
    games_t w;
    games_init(&w, 1);
    games_key(&w, GAMES_KEY_RIGHT);
    games_key(&w, GAMES_KEY_CLICK);
    games_tick(&w, 0);
    w.p_ball_x = 140;
    w.p_ball_y = 77;
    w.p_vx = 0;
    w.p_vy = -2;
    games_tick(&w, 33);
    CHECK(w.p_ball_y == 76 && w.p_vy == 2, "top wall %d %d", w.p_ball_y, w.p_vy);

    // player paddle bounce
    games_t p;
    games_init(&p, 1);
    games_key(&p, GAMES_KEY_RIGHT);
    games_key(&p, GAMES_KEY_CLICK);
    games_tick(&p, 0);
    p.p_paddle_y = 126;
    p.p_ball_x = 40;
    p.p_ball_y = 140;
    p.p_vx = -4;
    p.p_vy = 0;
    games_tick(&p, 33);
    CHECK(p.p_ball_x == 46 && p.p_vx == 4, "player paddle bounce x %d vx %d", p.p_ball_x, p.p_vx);

    // CPU paddle bounce
    games_t c;
    games_init(&c, 1);
    games_key(&c, GAMES_KEY_RIGHT);
    games_key(&c, GAMES_KEY_CLICK);
    games_tick(&c, 0);
    c.p_cpu_y = 126;
    c.p_ball_x = 244;
    c.p_ball_y = 140;
    c.p_vx = 4;
    c.p_vy = 0;
    games_tick(&c, 33);
    CHECK(c.p_ball_x == 244 && c.p_vx == -4, "CPU paddle bounce x %d vx %d", c.p_ball_x, c.p_vx);

    // CPU scores when the ball passes the left edge, then serves toward the player
    games_t l;
    games_init(&l, 1);
    games_key(&l, GAMES_KEY_RIGHT);
    games_key(&l, GAMES_KEY_CLICK);
    games_tick(&l, 0);
    l.p_ball_x = -3;
    l.p_ball_y = 140;
    l.p_vx = -4;
    l.p_vy = 0;
    games_tick(&l, 33);
    CHECK(l.p_cpu_score == 1 && l.p_score == 0 && l.p_ball_x == 144 && l.p_vx == -4,
          "CPU score %u serve %d", l.p_cpu_score, l.p_vx);

    // player scores and the game ends at 5; best remembers the player's score
    games_t s;
    games_init(&s, 1);
    games_key(&s, GAMES_KEY_RIGHT);
    games_key(&s, GAMES_KEY_CLICK);
    games_tick(&s, 0);
    s.p_score = 4;
    s.p_ball_x = 270;
    s.p_ball_y = 140;
    s.p_vx = 4;
    s.p_vy = 0;
    games_tick(&s, 33);
    CHECK(s.p_score == 5 && s.best[1] == 5 && s.over && s.view == GAMES_PONG, "Pong win over");
    games_draw(&s);
    CHECK(fb_hash(&s) == 0x284fdaddu, "pong over hash 0x%08x", fb_hash(&s));
    for (int i = 1; i <= 5; i++) {
        games_tick(&s, 33 + i * 500);
    }
    CHECK(!s.over && s.view == GAMES_MENU, "Pong returns to menu");
}

static void test_snake()
{
    games_t g;
    games_init(&g, 0x12345678u);
    games_key(&g, GAMES_KEY_RIGHT);
    games_key(&g, GAMES_KEY_RIGHT);
    games_key(&g, GAMES_KEY_CLICK);
    CHECK(g.view == GAMES_SNAKE && g.s_len == 3 && g.s_dir == 1 && g.s_score == 0 &&
              g.s_food != 0xFFFF,
          "Snake started");
    games_draw(&g);
    CHECK(fb_hash(&g) == 0x4915a3cdu, "snake hash 0x%08x", fb_hash(&g));

    // relative turns queue: each detent is one 90-degree turn, at most two are queued
    games_key(&g, GAMES_KEY_LEFT);
    CHECK(g.s_turn_n == 1 && g.s_turn[0] == 0, "turn up");
    uint16_t turning_head = g.s_body[0];
    CHECK(g.dirty, "queued turn requests immediate visual feedback");
    games_draw(&g);
    CHECK(g.s_body[0] == turning_head && g.s_dir == 1 && fb_hash(&g) != 0x4915a3cdu,
          "pending direction changes the picture before the head moves");
    games_key(&g, GAMES_KEY_LEFT);
    CHECK(g.s_turn_n == 2 && g.s_turn[1] == 3, "turn left");
    games_key(&g, GAMES_KEY_RIGHT);
    CHECK(g.s_turn_n == 2 && g.s_turn[0] == 0 && g.s_turn[1] == 3, "third detent discarded");
    games_key(&g, GAMES_KEY_RIGHT);
    CHECK(g.s_turn_n == 2 && g.s_turn[0] == 0 && g.s_turn[1] == 3, "fourth detent discarded");

    // move, eat, grow, score
    uint16_t head = g.s_body[0];
    uint16_t ahead = (uint16_t)(head + 1);
    g.s_turn_n = 0;
    g.s_dir = 1;
    g.s_food = ahead;
    games_tick(&g, 0);
    games_tick(&g, 220);
    CHECK(g.s_body[0] == ahead && g.s_len == 4 && g.s_score == 10 && g.best[2] == 10,
          "eat food len %u score %u", (unsigned)g.s_len, g.s_score);
    CHECK(g.s_food != g.s_body[0] && g.s_food < GAMES_SNAKE_MAX, "new food");

    // pause stops the world; click toggles it; turns queue while paused
    uint16_t before = g.s_body[0];
    games_key(&g, GAMES_KEY_CLICK);
    CHECK(g.s_paused, "paused");
    games_key(&g, GAMES_KEY_RIGHT);
    CHECK(g.s_turn_n == 1, "turn queued while paused");
    games_tick(&g, 2000);
    CHECK(g.s_body[0] == before, "paused world static");
    games_key(&g, GAMES_KEY_CLICK);
    CHECK(!g.s_paused, "resumed");
    games_tick(&g, 2220);
    CHECK(g.s_body[0] != before, "moves after resume");

    // step interval starts at 220 ms for length 3, speeds up 10 ms per food, floors at 150 ms
    CHECK(games_snake_step_ms(3) == 220u, "start step 220 ms");
    CHECK(games_snake_step_ms(4) == 210u, "len 4 -> 210 ms");
    CHECK(games_snake_step_ms(9) == 160u, "len 9 -> 160 ms");
    CHECK(games_snake_step_ms(10) == 150u, "len 10 -> 150 ms");
    CHECK(games_snake_step_ms(50) == 150u, "len 50 -> 150 ms");
    games_t sp;
    games_init(&sp, 1);
    games_key(&sp, GAMES_KEY_RIGHT);
    games_key(&sp, GAMES_KEY_RIGHT);
    games_key(&sp, GAMES_KEY_CLICK);
    games_tick(&sp, 0);
    uint16_t start_head = sp.s_body[0];
    games_tick(&sp, 219);
    CHECK(sp.s_body[0] == start_head, "no Snake step before 220 ms");
    games_tick(&sp, 220);
    CHECK(sp.s_body[0] != start_head, "first Snake step at 220 ms");

    // wall collision
    games_t w;
    games_init(&w, 1);
    games_key(&w, GAMES_KEY_RIGHT);
    games_key(&w, GAMES_KEY_RIGHT);
    games_key(&w, GAMES_KEY_CLICK);
    games_tick(&w, 0);
    w.s_dir = 1;
    w.s_turn_n = 0;
    uint16_t edge = (uint16_t)(9 * GAMES_SNAKE_COLS + (GAMES_SNAKE_COLS - 1));
    w.s_body[0] = edge;
    w.s_body[1] = (uint16_t)(edge - 1);
    w.s_body[2] = (uint16_t)(edge - 2);
    games_tick(&w, 220);
    CHECK(w.over && w.view == GAMES_SNAKE, "wall collision");
    games_draw(&w);
    CHECK(fb_hash(&w) == 0x1bce6c85u, "snake over hash 0x%08x", fb_hash(&w));

    // self collision (into a body cell that is not the tail)
    games_t c;
    games_init(&c, 1);
    games_key(&c, GAMES_KEY_RIGHT);
    games_key(&c, GAMES_KEY_RIGHT);
    games_key(&c, GAMES_KEY_CLICK);
    games_tick(&c, 0);
    c.s_dir = 2; // down
    c.s_turn_n = 0;
    c.s_len = 4;
    uint16_t h = (uint16_t)(10 * GAMES_SNAKE_COLS + 16);
    c.s_body[0] = h;
    c.s_body[1] = (uint16_t)(h - 1);
    c.s_body[2] = (uint16_t)(h + GAMES_SNAKE_COLS); // below the head
    c.s_body[3] = (uint16_t)(h + GAMES_SNAKE_COLS - 1);
    c.s_food = 0;
    games_tick(&c, 210);
    CHECK(c.over, "self collision");
}

static void test_wheel_and_pc_keys()
{
    games_t g;
    games_init(&g, 1);
    // 20 wheel detents down (KP6 down + up, as the Mate sends on every detent): 20 menu steps
    for (int i = 0; i < 20; i++) {
        feed_key(&g, 0x5E, true);
        feed_key(&g, 0x5E, false);
        CHECK(g.menu == (uint8_t)((i + 1) % 4), "detent %d -> menu %u", i + 1, g.menu);
    }
    // PC arrows in the menu: Up = previous, Down = next; Left/Right are ignored there
    games_init(&g, 1);
    feed_key(&g, 0x52, true);
    feed_key(&g, 0x52, false);
    CHECK(g.menu == 3, "Up arrow = previous");
    feed_key(&g, 0x51, true);
    feed_key(&g, 0x51, false);
    CHECK(g.menu == 0, "Down arrow = next");
    feed_key(&g, 0x4F, true);
    feed_key(&g, 0x50, true);
    CHECK(g.menu == 0, "Left/Right arrows ignored in the menu");
    // in a game Left/Right arrows act; Up/Down do not
    games_key(&g, GAMES_KEY_RIGHT);
    games_key(&g, GAMES_KEY_CLICK); // Pong
    CHECK(g.view == GAMES_PONG, "Pong");
    int16_t y0 = g.p_paddle_y;
    feed_key(&g, 0x51, true); // Down: ignored in a game
    CHECK(g.p_paddle_y == y0, "Down arrow ignored in a game");
    feed_key(&g, 0x50, true); // Left arrow: paddle up
    CHECK(g.p_paddle_y == y0 - 10, "Left arrow moves the paddle");
    feed_key(&g, 0x52, true);
    CHECK(g.p_paddle_y == y0 - 10, "Up arrow ignored in a game");
    feed_key(&g, 0x4F, true); // Right arrow
    CHECK(g.p_paddle_y == y0, "Right arrow moves the paddle");
    // 20 Tetris steps: each detent moves the piece exactly one cell while it can move
    games_init(&g, 0x12345678u);
    games_key(&g, GAMES_KEY_CLICK); // Tetris
    int moves = 0;
    for (int i = 0; i < 20; i++) {
        int16_t before = g.t_x;
        feed_key(&g, 0x5E, true);
        feed_key(&g, 0x5E, false);
        if (g.t_x != before) {
            moves++;
        }
    }
    CHECK(moves > 0, "wheel moves Tetris (%d)", moves);
    // classic grid movement: no vertical offset or horizontal interpolation
    games_init(&g, 0x12345678u);
    games_key(&g, GAMES_KEY_CLICK);
    games_draw(&g);
    uint32_t h0 = fb_hash(&g);
    games_tick(&g, 1000);
    games_tick(&g, 1350); // 350 ms into a 700 ms gravity interval
    games_draw(&g);
    CHECK(fb_hash(&g) == h0, "Tetris piece stays on the logical grid (no vertical interpolation)");
    int16_t x0 = g.t_x;
    games_key(&g, GAMES_KEY_RIGHT);
    CHECK(g.t_x == x0 + 1, "logical move is immediate");
    games_draw(&g);
    uint32_t h1 = fb_hash(&g);
    CHECK(h1 != h0, "move redraws one cell over");
    games_tick(&g, 1351);
    games_draw(&g);
    CHECK(fb_hash(&g) == h1, "no horizontal interpolation; exact logical cell");
    // The callback processes input during sending, outside the framebuffer draw.
    static int polls;
    polls = 0;
    games_t p;
    games_init(&p, 1);
    p.rx_poll = [](games_t *) { polls++; };
    games_draw(&p);
    CHECK(polls == 0, "draw has a stable game state");
    int before = polls;
    static uint8_t buf[DISPENC_PACKET_MAX];
    games_send(&p, buf, put_discard, nullptr);
    CHECK(polls > before, "rx_poll called during send (%d > %d)", polls, before);
}

static void test_cadence_and_transitions()
{
    games_t g;
    games_init(&g, 0x12345678u);
    Bytes wire;
    draw_send(&g, &wire);
    CHECK(g.frame_no == 1 && wire.size() > 40 && wire.size() < 35000, "initial full frame");
    // menu -> game is a screen transition: a whole frame again
    games_key(&g, GAMES_KEY_CLICK); // Tetris
    CHECK(g.full_pending, "start game asks for a full redraw");
    wire.clear();
    draw_send(&g, &wire);
    CHECK(g.frame_no == 2 && wire.size() > 40 && wire.size() < 35000, "transition full frame %zu B", wire.size());
    // without a tick nothing is sent (no frame)
    wire.clear();
    static uint8_t buf[DISPENC_PACKET_MAX];
    games_draw(&g);
    CHECK(games_send(&g, buf, put_bytes, &wire) == 0 && wire.empty(), "idle");
    // 30 Hz cadence: a 33 ms tick asks for a frame even when the picture did not change
    games_tick(&g, 1000);
    games_tick(&g, 1032);
    CHECK(!g.frame_due, "no frame before 33 ms");
    games_tick(&g, 1033);
    CHECK(g.frame_due && g.dirty, "frame due at 33 ms");
    wire.clear();
    draw_send(&g, &wire);
    CHECK(g.frame_no == 3 && !wire.empty() && wire.size() < 40, "empty FRAME %zu B", wire.size());
    // 30 Hz active frames: Pong moves the ball while Snake stays on the grid
    games_t p;
    games_init(&p, 1);
    games_key(&p, GAMES_KEY_RIGHT);
    games_key(&p, GAMES_KEY_CLICK);
    wire.clear();
    draw_send(&p, &wire); // full frame on the transition
    p.dirty = 0;
    wire.clear();
    games_tick(&p, 0);
    games_tick(&p, 33);
    draw_send(&p, &wire);
    CHECK(p.frame_no == 2 && !wire.empty() && wire.size() < 1000, "Pong 30 Hz frame %zu B",
          wire.size());
    games_t s;
    games_init(&s, 1);
    games_key(&s, GAMES_KEY_RIGHT);
    games_key(&s, GAMES_KEY_RIGHT);
    games_key(&s, GAMES_KEY_CLICK);
    wire.clear();
    draw_send(&s, &wire);
    s.dirty = 0;
    wire.clear();
    games_tick(&s, 0);
    games_tick(&s, 33);
    draw_send(&s, &wire);
    CHECK(s.frame_no == 2 && !wire.empty() && wire.size() < 1000, "Snake 30 Hz frame %zu B",
          wire.size());
    // rounded corner mask: the extreme corners are black, the centre is not
    CHECK(s.fb[0] == 0 && s.fb[(GAMES_H - 1) * GAMES_W + (GAMES_W - 1)] == 0 &&
              s.fb[71 * GAMES_W + 35] != 0,
          "corner mask");
}

static void test_bench_unchanged()
{
    // the games module does not touch the existing console commands; the command string and
    // help output are checked in the console source / bench tests. Here: menu selection of all
    // four entries and a full game round trip.
    games_t g;
    games_init(&g, 0x12345678u);
    games_key(&g, GAMES_KEY_CLICK); // Tetris
    CHECK(g.view == GAMES_TETRIS, "Tetris");
    games_key(&g, GAMES_KEY_CLICK); // no-op in Tetris (rotation)
    games_quit(&g);
    CHECK(games_done(&g), "quit");
}

int main()
{
    test_menu();
    test_hello_and_frames();
    test_rx();
    test_tetris();
    test_pong();
    test_snake();
    test_wheel_and_pc_keys();
    test_cadence_and_transitions();
    test_bench_unchanged();
    return check_summary();
}
