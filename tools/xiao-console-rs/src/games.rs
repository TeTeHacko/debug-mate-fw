//! The XIAO test console's games — the Rust twin of `tools/xiao-console/games.c`.
//!
//! A 128×96, 10-colour framebuffer sent in the Mate display protocol (`docs/DISPLAY.md`,
//! [`dm_core::display::dispenc`]): HELLO, PALETTE and a whole frame at the start / on `hello`,
//! then only the changed span of each row plus FRAME. Input comes back from the Mate's display
//! view as KEY packets: Keypad 4 (0x5C) / Keypad 6 (0x5E) are the wheel's detents (left / right),
//! Enter (0x28, together with Ctrl) is the short click; no long press. Ctrl-C or any other UART
//! text line ends the games.
//!
//! The module has no hardware access; `main.rs` provides the UART and the millisecond clock.
//! Its rendering and logic are byte-for-byte the C module's: the golden framebuffer hashes in the
//! tests below are shared with `tests/native/test_games.cpp`.

use dm_core::display::{cobs_decode, crc16, dispenc};

/// Framebuffer width: the full Mate panel.
pub const W: usize = 296;
/// Framebuffer height: the full Mate panel.
pub const H: usize = 240;
/// Radius of the enclosure's rounded corner mask (pixels).
pub const RADIUS: usize = 64;
/// Number of palette entries (RGB triples in [`PALETTE`]).
pub const PALETTE_N: usize = 10;
/// The 10-colour palette: black, white, grey, red, green, blue, yellow, cyan, magenta, orange.
pub const PALETTE: [u8; PALETTE_N * 3] = [
    0, 0, 0, // 0 black
    255, 255, 255, // 1 white
    96, 96, 96, // 2 grey
    255, 0, 0, // 3 red
    0, 200, 0, // 4 green
    0, 64, 255, // 5 blue
    255, 220, 0, // 6 yellow
    0, 220, 220, // 7 cyan
    220, 0, 220, // 8 magenta
    255, 140, 0, // 9 orange
];

const C_BLACK: u8 = 0;
const C_WHITE: u8 = 1;
const C_GREY: u8 = 2;
const C_RED: u8 = 3;
const C_GREEN: u8 = 4;
const C_BLUE: u8 = 5;
const C_YELLOW: u8 = 6;
const C_CYAN: u8 = 7;
const C_MAGENTA: u8 = 8;
const C_ORANGE: u8 = 9;

/// The console's game views.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The menu: Tetris, Pong, Snake, Quit.
    Menu,
    /// Tetris.
    Tetris,
    /// Pong.
    Pong,
    /// Snake.
    Snake,
    /// Games ended.
    Quit,
}

/// A logical action from the wheel or the short click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// One wheel detent counter-clockwise (Keypad 4 / Left).
    Left,
    /// One wheel detent clockwise (Keypad 6 / Right).
    Right,
    /// The short click (Enter / Space).
    Click,
}

/// Tetris field width.
pub const TETRIS_COLS: usize = 10;
/// Tetris field height.
pub const TETRIS_ROWS: usize = 20;
/// Snake field width.
pub const SNAKE_COLS: usize = 28;
/// Snake field height.
pub const SNAKE_ROWS: usize = 18;
/// Most cells a snake can have.
pub const SNAKE_MAX: usize = SNAKE_COLS * SNAKE_ROWS;

const PONG_STEP_MS: u32 = 33;
const PONG_WIN: u32 = 5;
const SNAKE_STEP_START_MS: u32 = 220;
const SNAKE_STEP_MIN_MS: u32 = 150;
const SNAKE_STEP_RAMP_MS: u32 = 10;
const SNAKE_TURNS_MAX: usize = 2;
const SNAKE_FOOD_NONE: u16 = 0xFFFF;

/* 5x7 font, columns top-to-bottom bit 0..6, ASCII 32..90 (' ' .. 'Z'). Shared with games.c. */
const FONT: [[u8; 5]; 59] = [
    [0x00, 0x00, 0x00, 0x00, 0x00], // space
    [0x00, 0x00, 0x5f, 0x00, 0x00], // !
    [0x00, 0x00, 0x00, 0x00, 0x00], // "
    [0x00, 0x00, 0x00, 0x00, 0x00], // #
    [0x00, 0x00, 0x00, 0x00, 0x00], // $
    [0x00, 0x00, 0x00, 0x00, 0x00], // %
    [0x00, 0x00, 0x00, 0x00, 0x00], // &
    [0x00, 0x00, 0x00, 0x00, 0x00], // '
    [0x00, 0x00, 0x00, 0x00, 0x00], // (
    [0x00, 0x00, 0x00, 0x00, 0x00], // )
    [0x00, 0x00, 0x00, 0x00, 0x00], // *
    [0x00, 0x00, 0x00, 0x00, 0x00], // +
    [0x00, 0x00, 0x00, 0x00, 0x00], // ,
    [0x08, 0x08, 0x08, 0x08, 0x08], // -
    [0x00, 0x00, 0x60, 0x60, 0x00], // .
    [0x40, 0x30, 0x08, 0x06, 0x01], // /
    [0x3e, 0x51, 0x49, 0x45, 0x3e], // 0
    [0x00, 0x42, 0x7f, 0x40, 0x00], // 1
    [0x42, 0x61, 0x51, 0x49, 0x46], // 2
    [0x41, 0x49, 0x49, 0x49, 0x36], // 3
    [0x18, 0x14, 0x12, 0x7f, 0x10], // 4
    [0x27, 0x45, 0x45, 0x45, 0x39], // 5
    [0x3e, 0x49, 0x49, 0x49, 0x30], // 6
    [0x01, 0x71, 0x09, 0x05, 0x03], // 7
    [0x36, 0x49, 0x49, 0x49, 0x36], // 8
    [0x06, 0x49, 0x49, 0x49, 0x3e], // 9
    [0x00, 0x00, 0x36, 0x00, 0x00], // :
    [0x00, 0x00, 0x00, 0x00, 0x00], // ;
    [0x00, 0x00, 0x00, 0x00, 0x00], // <
    [0x00, 0x00, 0x00, 0x00, 0x00], // =
    [0x00, 0x00, 0x00, 0x00, 0x00], // >
    [0x02, 0x01, 0x51, 0x09, 0x06], // ?
    [0x00, 0x00, 0x00, 0x00, 0x00], // @
    [0x7e, 0x09, 0x09, 0x09, 0x7e], // A
    [0x7f, 0x49, 0x49, 0x49, 0x36], // B
    [0x3e, 0x41, 0x41, 0x41, 0x22], // C
    [0x7f, 0x41, 0x41, 0x41, 0x3e], // D
    [0x7f, 0x49, 0x49, 0x49, 0x41], // E
    [0x7f, 0x09, 0x09, 0x09, 0x01], // F
    [0x3e, 0x41, 0x49, 0x49, 0x3a], // G
    [0x7f, 0x08, 0x08, 0x08, 0x7f], // H
    [0x41, 0x41, 0x7f, 0x41, 0x41], // I
    [0x20, 0x40, 0x41, 0x3f, 0x01], // J
    [0x7f, 0x08, 0x14, 0x22, 0x41], // K
    [0x7f, 0x40, 0x40, 0x40, 0x40], // L
    [0x7f, 0x02, 0x0c, 0x02, 0x7f], // M
    [0x7f, 0x02, 0x0c, 0x10, 0x7f], // N
    [0x3e, 0x41, 0x41, 0x41, 0x3e], // O
    [0x7f, 0x09, 0x09, 0x09, 0x06], // P
    [0x3e, 0x41, 0x51, 0x21, 0x5e], // Q
    [0x7f, 0x09, 0x19, 0x29, 0x46], // R
    [0x26, 0x49, 0x49, 0x49, 0x32], // S
    [0x01, 0x01, 0x7f, 0x01, 0x01], // T
    [0x3f, 0x40, 0x40, 0x40, 0x3f], // U
    [0x1f, 0x20, 0x40, 0x20, 0x1f], // V
    [0x7f, 0x20, 0x18, 0x20, 0x7f], // W
    [0x63, 0x14, 0x08, 0x14, 0x63], // X
    [0x03, 0x04, 0x78, 0x04, 0x03], // Y
    [0x61, 0x51, 0x49, 0x45, 0x43], // Z
];

const PIECE_COLOR: [u8; 7] = [
    C_CYAN, C_YELLOW, C_MAGENTA, C_GREEN, C_RED, C_BLUE, C_ORANGE,
];

/* 4x4 bit masks (bit r*4+c), rotations 0..3 clockwise. I O T S Z J L. */
const TETRIS_SHAPES: [[u16; 4]; 7] = [
    [0x00f0, 0x4444, 0x0f00, 0x2222],
    [0x0660, 0x0660, 0x0660, 0x0660],
    [0x0270, 0x0464, 0x0e40, 0x2620],
    [0x0360, 0x0462, 0x06c0, 0x4620],
    [0x0630, 0x0264, 0x0c60, 0x2640],
    [0x0170, 0x0446, 0x0e80, 0x6220],
    [0x0470, 0x0644, 0x0e20, 0x2260],
];

/// Tetris gravity interval for a given line count (shorter with every level).
#[must_use]
pub fn tetris_drop_ms(lines: u32) -> u32 {
    let level = 1 + lines / 10;
    let dec = if level > 1 { (level - 1) * 60 } else { 0 };
    let ms = if dec >= 600 { 100 } else { 700 - dec };
    if ms < 100 { 100 } else { ms }
}

/// Snake step interval for a given length: 220 ms at the starting length of 3, 10 ms faster
/// per eaten food, clamped at 150 ms from length 10 on.
#[must_use]
pub fn snake_step_ms(len: u16) -> u32 {
    let extra = u32::from(len.saturating_sub(3));
    SNAKE_STEP_START_MS
        .saturating_sub(extra * SNAKE_STEP_RAMP_MS)
        .max(SNAKE_STEP_MIN_MS)
}

/// One game session: menu, the three games, the framebuffer, the receiver mirror and the UART
/// input parser.
pub struct Game {
    /// The frame currently drawn.
    pub fb: [u8; W * H],
    /// What the receiver shows (the diff base).
    pub shown: [u8; W * H],
    /// Current view.
    pub view: View,
    /// Selected menu entry (0..3).
    pub menu: u8,
    /// Framebuffer needs redraw + send.
    pub dirty: bool,
    /// HELLO + PALETTE + a whole frame is due.
    pub full_pending: bool,
    /// The 30 Hz game frame is due: send FRAME even if nothing changed.
    pub frame_due: bool,
    /// Frame counter for FRAME packets.
    pub frame_no: u16,
    shown_menu: Option<u8>,
    /// Process queued UART input between packets and rows.
    rx_poll: Option<fn(&mut Self)>,
    have_time: bool,
    last_ms: u32,
    rng: u32,
    /// Best scores in RAM: Tetris, Pong, Snake.
    pub best: [u32; 3],
    /// Game-over overlay showing.
    pub over: bool,
    over_ms: u32,
    // Tetris
    /// Board cells: 0 empty, else palette index.
    pub board: [u8; TETRIS_COLS * TETRIS_ROWS],
    t_piece: u8,
    t_next: u8,
    t_rot: u8,
    t_x: i16,
    t_y: i16,
    t_score: u32,
    t_lines: u32,
    t_acc: u32,
    // Pong
    p_paddle_y: i16,
    p_cpu_y: i16,
    p_ball_x: i16,
    p_ball_y: i16,
    p_vx: i16,
    p_vy: i16,
    p_score: u32,
    p_cpu_score: u32,
    p_acc: u32,
    // Snake
    s_body: [u16; SNAKE_MAX],
    s_len: u16,
    s_dir: u8,
    s_turn: [u8; SNAKE_TURNS_MAX], // queued relative turns, at most two wheel detents
    s_turn_n: u8,
    s_food: u16,
    s_score: u32,
    s_acc: u32,
    s_paused: bool,
    frame_acc: u32, // 30 Hz render cadence
    // UART receive parser: a run between 0x00 delimiters
    rx: [u8; 32],
    rx_len: u8,
    rx_text: u8,
    rx_last_len: u8,
    rx_change_ms: u32,
}

impl Game {
    /// An empty game (all zero); call [`Game::init`] before use.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            fb: [0; W * H],
            shown: [0; W * H],
            view: View::Menu,
            menu: 0,
            dirty: false,
            full_pending: false,
            frame_due: false,
            frame_no: 0,
            shown_menu: None,
            rx_poll: None,
            have_time: false,
            last_ms: 0,
            rng: 0,
            best: [0; 3],
            over: false,
            over_ms: 0,
            board: [0; TETRIS_COLS * TETRIS_ROWS],
            t_piece: 0,
            t_next: 0,
            t_rot: 0,
            t_x: 0,
            t_y: 0,
            t_score: 0,
            t_lines: 0,
            t_acc: 0,
            p_paddle_y: 0,
            p_cpu_y: 0,
            p_ball_x: 0,
            p_ball_y: 0,
            p_vx: 0,
            p_vy: 0,
            p_score: 0,
            p_cpu_score: 0,
            p_acc: 0,
            s_body: [0; SNAKE_MAX],
            s_len: 0,
            s_dir: 0,
            s_turn: [0; SNAKE_TURNS_MAX],
            s_turn_n: 0,
            s_food: 0,
            s_score: 0,
            s_acc: 0,
            s_paused: false,
            frame_acc: 0,
            rx: [0; 32],
            rx_len: 0,
            rx_text: 0,
            rx_last_len: 0,
            rx_change_ms: 0,
        }
    }

    /// Resets to the menu with RAM best scores cleared and the RNG seeded.
    pub fn init(&mut self, seed: u32) {
        self.view = View::Menu;
        self.menu = 0;
        self.dirty = true;
        self.full_pending = true;
        self.frame_due = false;
        self.frame_no = 0;
        self.shown_menu = None;
        self.have_time = false;
        self.last_ms = 0;
        self.frame_acc = 0;
        self.rng = if seed != 0 { seed } else { 0x1234_5678 };
        self.best = [0; 3];
        self.over = false;
        self.over_ms = 0;
        self.rx_len = 0;
        self.rx_text = 1;
        self.rx_last_len = 0;
        self.rx_change_ms = 0;
        self.rx_poll = None;
    }

    /// Sets the hook that processes queued UART input during frame transmission.
    pub fn set_rx_poll(&mut self, poll: Option<fn(&mut Self)>) {
        self.rx_poll = poll;
    }

    /// Asks for HELLO + PALETTE + the whole current frame (the receiver joined / resync).
    pub fn request_hello(&mut self) {
        self.full_pending = true;
        self.dirty = true;
    }

    /// Ends the games.
    pub fn quit(&mut self) {
        self.view = View::Quit;
    }

    /// Whether the games have ended.
    #[must_use]
    pub fn done(&self) -> bool {
        self.view == View::Quit
    }

    /// Whether a redraw and a send are due.
    #[must_use]
    pub fn dirty(&self) -> bool {
        self.dirty || self.full_pending
    }

    fn poll_input(&mut self) {
        if let Some(poll) = self.rx_poll {
            poll(self);
        }
    }

    fn rand(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    fn update_best(&mut self, idx: usize, score: u32) {
        if score > self.best[idx] {
            self.best[idx] = score;
        }
    }

    fn game_over(&mut self) {
        self.over = true;
        self.over_ms = 2500;
        self.dirty = true;
    }

    // ── drawing helpers ───────────────────────────────────────────────────────────────────

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, col: u8) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(W as i32);
        let y1 = (y + h).min(H as i32);
        if x0 >= x1 {
            return;
        }
        for yy in y0..y1 {
            let at = yy as usize * W;
            self.fb[at + x0 as usize..at + x1 as usize].fill(col);
        }
    }

    fn rect_outline(&mut self, x: i32, y: i32, w: i32, h: i32, col: u8) {
        self.fill_rect(x, y, w, 1, col);
        self.fill_rect(x, y + h - 1, w, 1, col);
        self.fill_rect(x, y, 1, h, col);
        self.fill_rect(x + w - 1, y, 1, h, col);
    }

    fn glyph_for(c: u8) -> &'static [u8; 5] {
        let idx = if (b' '..=b'Z').contains(&c) {
            usize::from(c - b' ')
        } else {
            0
        };
        &FONT[idx]
    }

    fn text_width(s: &[u8], scale: i32) -> i32 {
        let n = s.len() as i32;
        if n == 0 {
            0
        } else {
            n * 5 * scale + (n - 1) * scale
        }
    }

    fn draw_text(&mut self, mut x: i32, y: i32, scale: i32, col: u8, s: &[u8]) {
        for &ch in s {
            let gl = Self::glyph_for(ch);
            for (c, &bits) in gl.iter().enumerate() {
                for r in 0..7i32 {
                    if bits & (1 << r) != 0 {
                        self.fill_rect(x + c as i32 * scale, y + r * scale, scale, scale, col);
                    }
                }
            }
            x += 6 * scale;
        }
    }

    fn draw_text_center(&mut self, y: i32, scale: i32, col: u8, s: &[u8]) {
        let x = (W as i32 - Self::text_width(s, scale)) / 2;
        self.draw_text(x, y, scale, col, s);
    }

    fn append_u32(buf: &mut [u8], mut len: usize, mut v: u32) -> usize {
        let mut tmp = [0u8; 10];
        let mut n = 0;
        loop {
            tmp[n] = b'0' + (v % 10) as u8;
            n += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        while n > 0 {
            n -= 1;
            buf[len] = tmp[n];
            len += 1;
        }
        len
    }

    fn draw_uint(&mut self, x: i32, y: i32, scale: i32, col: u8, v: u32) {
        let mut buf = [0u8; 12];
        let len = Self::append_u32(&mut buf, 0, v);
        self.draw_text(x, y, scale, col, &buf[..len]);
    }

    fn draw_uint_center(&mut self, cx: i32, y: i32, scale: i32, col: u8, v: u32) {
        let mut buf = [0u8; 12];
        let len = Self::append_u32(&mut buf, 0, v);
        self.draw_text(
            cx - Self::text_width(&buf[..len], scale) / 2,
            y,
            scale,
            col,
            &buf[..len],
        );
    }

    fn label_u32(label: &[u8], v: u32) -> ([u8; 24], usize) {
        let mut buf = [0u8; 24];
        let l = label.len();
        buf[..l].copy_from_slice(label);
        let len = Self::append_u32(&mut buf, l, v);
        (buf, len)
    }

    fn draw_label_u32_center(&mut self, y: i32, scale: i32, col: u8, label: &[u8], v: u32) {
        let (buf, len) = Self::label_u32(label, v);
        let x = (W as i32 - Self::text_width(&buf[..len], scale)) / 2;
        self.draw_text(x, y, scale, col, &buf[..len]);
    }

    fn view_score(&self) -> u32 {
        match self.view {
            View::Tetris => self.t_score,
            View::Pong => self.p_score,
            View::Snake => self.s_score,
            View::Menu | View::Quit => 0,
        }
    }

    fn view_best(&self) -> u32 {
        match self.view {
            View::Tetris => self.best[0],
            View::Pong => self.best[1],
            View::Snake => self.best[2],
            View::Menu | View::Quit => 0,
        }
    }

    fn draw_over_overlay(&mut self) {
        self.fill_rect(48, 65, 200, 110, C_BLACK);
        self.rect_outline(48, 65, 200, 110, C_GREY);
        self.draw_text_center(82, 3, C_WHITE, b"GAME OVER");
        self.draw_label_u32_center(116, 2, C_YELLOW, b"SCORE ", self.view_score());
        self.draw_label_u32_center(140, 2, C_GREEN, b"BEST ", self.view_best());
    }

    /// The enclosure cut-out: a rounded rectangle (radius 64) whose corners are black.
    fn mask_rounded(&mut self) {
        let mut x = RADIUS;
        for y in 0..RADIUS {
            let dy = RADIUS - y;
            while x > 0 {
                let dx = RADIUS - (x - 1);
                if dx * dx + dy * dy > RADIUS * RADIUS {
                    break;
                }
                x -= 1;
            }
            for at in [y * W, (H - 1 - y) * W] {
                self.fb[at..at + x].fill(C_BLACK);
                self.fb[at + W - x..at + W].fill(C_BLACK);
            }
        }
    }

    // ── menu ──────────────────────────────────────────────────────────────────────────────

    fn draw_menu(&mut self) {
        const ITEMS: [&[u8]; 4] = [b"TETRIS", b"PONG", b"SNAKE", b"QUIT"];
        self.draw_text_center(36, 4, C_WHITE, b"GAMES");
        self.fill_rect(40, 80, 216, 2, C_GREY);
        for (i, item) in ITEMS.iter().enumerate() {
            let y = 100 + i as i32 * 30;
            // Each row has its own palette entry, so moving the highlight sends no pixels.
            self.fill_rect(78, y - 2, 140, 25, (PALETTE.len() / 3 + i) as u8);
            self.draw_text_center(y, 3, C_WHITE, item);
        }
    }

    // ── Tetris ────────────────────────────────────────────────────────────────────────────

    fn tetris_collide_at(&self, ox: i32, oy: i32, rot: u8) -> bool {
        let m = TETRIS_SHAPES[usize::from(self.t_piece)][usize::from(rot)];
        for r in 0..4usize {
            for c in 0..4usize {
                if m & (1u16 << (r * 4 + c)) != 0 {
                    let bx = ox + c as i32;
                    let by = oy + r as i32;
                    if !(0..TETRIS_COLS as i32).contains(&bx) || by >= TETRIS_ROWS as i32 {
                        return true;
                    }
                    if by >= 0 && self.board[by as usize * TETRIS_COLS + bx as usize] != 0 {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn tetris_spawn(&mut self) {
        self.t_piece = self.t_next;
        self.t_next = (self.rand() % 7) as u8;
        self.t_rot = 0;
        self.t_x = 3;
        self.t_y = 0;
        if self.tetris_collide_at(3, 0, 0) {
            self.game_over();
        }
    }

    fn tetris_move(&mut self, dx: i32) {
        let nx = i32::from(self.t_x) + dx;
        if !self.tetris_collide_at(nx, i32::from(self.t_y), self.t_rot) {
            self.t_x = nx as i16;
            self.dirty = true;
        }
    }

    fn tetris_rotate(&mut self) {
        const KICKS: [i32; 5] = [0, -1, 1, -2, 2];
        let nr = (self.t_rot + 1) & 3;
        for k in KICKS {
            let nx = i32::from(self.t_x) + k;
            if !self.tetris_collide_at(nx, i32::from(self.t_y), nr) {
                self.t_x = nx as i16;
                self.t_rot = nr;
                self.dirty = true;
                return;
            }
        }
    }

    fn tetris_lock(&mut self) {
        let m = TETRIS_SHAPES[usize::from(self.t_piece)][usize::from(self.t_rot)];
        let col = PIECE_COLOR[usize::from(self.t_piece)];
        for r in 0..4usize {
            for c in 0..4usize {
                if m & (1u16 << (r * 4 + c)) != 0 {
                    let bx = i32::from(self.t_x) + c as i32;
                    let by = i32::from(self.t_y) + r as i32;
                    if (0..TETRIS_COLS as i32).contains(&bx)
                        && (0..TETRIS_ROWS as i32).contains(&by)
                    {
                        self.board[by as usize * TETRIS_COLS + bx as usize] = col;
                    }
                }
            }
        }
        let mut cleared = 0u32;
        let mut r = TETRIS_ROWS as i32 - 1;
        while r >= 0 {
            let ru = r as usize;
            let full = (0..TETRIS_COLS).all(|c| self.board[ru * TETRIS_COLS + c] != 0);
            if full {
                for rr in (1..=ru).rev() {
                    for c in 0..TETRIS_COLS {
                        self.board[rr * TETRIS_COLS + c] = self.board[(rr - 1) * TETRIS_COLS + c];
                    }
                }
                self.board[..TETRIS_COLS].fill(0);
                cleared += 1;
            } else {
                r -= 1;
            }
        }
        if cleared > 0 {
            const TAB: [u32; 5] = [0, 100, 300, 500, 800];
            let level = 1 + self.t_lines / 10;
            let idx = if cleared < 4 { cleared as usize } else { 4 };
            self.t_score += TAB[idx] * level;
            self.t_lines += cleared;
            self.update_best(0, self.t_score);
        }
        self.dirty = true;
        self.tetris_spawn();
    }

    fn tetris_drop(&mut self) {
        let ny = i32::from(self.t_y) + 1;
        if !self.tetris_collide_at(i32::from(self.t_x), ny, self.t_rot) {
            self.t_y = ny as i16;
            self.dirty = true;
        } else {
            self.tetris_lock();
        }
    }

    fn start_tetris(&mut self) {
        self.view = View::Tetris;
        self.over = false;
        self.over_ms = 0;
        self.dirty = true;
        self.full_pending = true;
        self.frame_due = false;
        self.frame_acc = 0;
        self.board = [0; TETRIS_COLS * TETRIS_ROWS];
        self.t_score = 0;
        self.t_lines = 0;
        self.t_acc = 0;
        self.t_piece = 0;
        self.t_rot = 0;
        self.t_x = 3;
        self.t_y = 0;
        self.t_next = (self.rand() % 7) as u8;
        self.tetris_spawn();
    }

    fn draw_tetris(&mut self) {
        const CELL: i32 = 12;
        self.fill_rect(87, 0, 1, H as i32, C_GREY);
        self.fill_rect(208, 0, 1, H as i32, C_GREY);
        for r in 0..TETRIS_ROWS {
            for c in 0..TETRIS_COLS {
                let col = self.board[r * TETRIS_COLS + c];
                if col != 0 {
                    self.fill_rect(
                        88 + c as i32 * CELL,
                        r as i32 * CELL,
                        CELL - 1,
                        CELL - 1,
                        col,
                    );
                }
            }
        }
        let m = TETRIS_SHAPES[usize::from(self.t_piece)][usize::from(self.t_rot)];
        let col = PIECE_COLOR[usize::from(self.t_piece)];
        for r in 0..4usize {
            for c in 0..4usize {
                if m & (1u16 << (r * 4 + c)) != 0 {
                    let bx = i32::from(self.t_x) + c as i32;
                    let by = i32::from(self.t_y) + r as i32;
                    if (0..TETRIS_COLS as i32).contains(&bx)
                        && (0..TETRIS_ROWS as i32).contains(&by)
                    {
                        self.fill_rect(88 + bx * CELL, by * CELL, CELL - 1, CELL - 1, col);
                    }
                }
            }
        }
        self.draw_text(14, 54, 2, C_GREY, b"SCORE");
        self.draw_uint(14, 70, 2, C_WHITE, self.t_score);
        self.draw_text(14, 110, 2, C_GREY, b"BEST");
        self.draw_uint(14, 126, 2, C_WHITE, self.best[0]);
        self.draw_text(14, 166, 2, C_GREY, b"LEVEL");
        self.draw_uint(14, 182, 2, C_WHITE, 1 + self.t_lines / 10);
        self.draw_text(229, 54, 2, C_GREY, b"NEXT");
        let nm = TETRIS_SHAPES[usize::from(self.t_next)][0];
        let ncol = PIECE_COLOR[usize::from(self.t_next)];
        for r in 0..4usize {
            for c in 0..4usize {
                if nm & (1u16 << (r * 4 + c)) != 0 {
                    self.fill_rect(236 + c as i32 * 8, 78 + r as i32 * 8, 8, 8, ncol);
                }
            }
        }
    }

    // ── Pong ──────────────────────────────────────────────────────────────────────────────

    fn pong_serve(&mut self, vx: i32) {
        self.p_ball_x = 144;
        self.p_ball_y = 140;
        self.p_vx = vx as i16;
        self.p_vy = if self.rand() & 1 != 0 { 2 } else { -2 };
    }

    fn pong_move_paddle(&mut self, dy: i32) {
        let ny = (i32::from(self.p_paddle_y) + dy).clamp(76, 212 - 36);
        if ny != i32::from(self.p_paddle_y) {
            self.p_paddle_y = ny as i16;
            self.dirty = true;
        }
    }

    fn pong_step(&mut self) {
        let target = (i32::from(self.p_ball_y) + 4 - 36 / 2).clamp(76, 212 - 36);
        if target > i32::from(self.p_cpu_y) {
            self.p_cpu_y += 2;
        } else if target < i32::from(self.p_cpu_y) {
            self.p_cpu_y -= 2;
        }
        self.p_ball_x += self.p_vx;
        self.p_ball_y += self.p_vy;
        if self.p_ball_y <= 76 {
            self.p_ball_y = 76;
            self.p_vy = -self.p_vy;
        }
        if self.p_ball_y >= 212 - 8 {
            self.p_ball_y = 212 - 8;
            self.p_vy = -self.p_vy;
        }
        if self.p_vx < 0
            && self.p_ball_x <= 36 + 10
            && self.p_ball_x + 8 >= 36
            && self.p_ball_y + 8 > self.p_paddle_y
            && self.p_ball_y < self.p_paddle_y + 36
        {
            self.p_ball_x = 36 + 10;
            self.p_vx = 4;
            let rel = i32::from(self.p_ball_y) + 4 - (i32::from(self.p_paddle_y) + 36 / 2);
            if rel < -9 {
                self.p_vy = -4;
            } else if rel > 9 {
                self.p_vy = 4;
            } else if self.p_vy == 0 {
                self.p_vy = if rel < 0 { -2 } else { 2 };
            }
        }
        if self.p_vx > 0
            && self.p_ball_x + 8 >= 252
            && self.p_ball_x <= 252 + 10
            && self.p_ball_y + 8 > self.p_cpu_y
            && self.p_ball_y < self.p_cpu_y + 36
        {
            self.p_ball_x = 252 - 8;
            self.p_vx = -4;
            let rel = i32::from(self.p_ball_y) + 4 - (i32::from(self.p_cpu_y) + 36 / 2);
            if rel < -9 {
                self.p_vy = -4;
            } else if rel > 9 {
                self.p_vy = 4;
            } else if self.p_vy == 0 {
                self.p_vy = if rel < 0 { -2 } else { 2 };
            }
        }
        if self.p_ball_x + 8 <= 24 {
            self.p_cpu_score += 1;
            if self.p_cpu_score >= PONG_WIN {
                self.game_over();
                return;
            }
            self.pong_serve(-4);
        } else if self.p_ball_x >= 24 + 248 {
            self.p_score += 1;
            self.update_best(1, self.p_score);
            if self.p_score >= PONG_WIN {
                self.game_over();
                return;
            }
            self.pong_serve(4);
        }
        self.dirty = true;
    }

    fn start_pong(&mut self) {
        self.view = View::Pong;
        self.over = false;
        self.over_ms = 0;
        self.dirty = true;
        self.full_pending = true;
        self.frame_due = false;
        self.frame_acc = 0;
        self.p_paddle_y = 126;
        self.p_cpu_y = 126;
        self.p_score = 0;
        self.p_cpu_score = 0;
        self.p_acc = 0;
        let r = self.rand();
        self.pong_serve(if r & 1 != 0 { 4 } else { -4 });
    }

    fn draw_pong(&mut self) {
        self.draw_uint_center(78, 20, 4, C_WHITE, self.p_score);
        self.draw_uint_center(218, 20, 4, C_WHITE, self.p_cpu_score);
        self.fill_rect(24, 58, 248, 1, C_GREY);
        self.rect_outline(24, 72, 248, 144, C_GREY);
        let mut y = 76 + 6;
        while y <= 212 - 16 {
            self.fill_rect(147, y, 2, 8, C_GREY);
            y += 16;
        }
        self.fill_rect(36, i32::from(self.p_paddle_y), 10, 36, C_CYAN);
        self.fill_rect(252, i32::from(self.p_cpu_y), 10, 36, C_ORANGE);
        self.fill_rect(
            i32::from(self.p_ball_x),
            i32::from(self.p_ball_y),
            8,
            8,
            C_WHITE,
        );
    }

    // ── Snake ─────────────────────────────────────────────────────────────────────────────

    fn snake_occupied(&self, cell: u16) -> bool {
        self.s_body[..usize::from(self.s_len)].contains(&cell)
    }

    fn snake_find_food(&mut self) -> u16 {
        let start = self.rand() % SNAKE_MAX as u32;
        for k in 0..SNAKE_MAX as u32 {
            let cell = ((start + k) % SNAKE_MAX as u32) as u16;
            if !self.snake_occupied(cell) {
                return cell;
            }
        }
        SNAKE_FOOD_NONE
    }

    fn snake_turn(&mut self, delta: i32) {
        let base = if self.s_turn_n != 0 {
            self.s_turn[usize::from(self.s_turn_n - 1)]
        } else {
            self.s_dir
        };
        let nd = (base + if delta > 0 { 1 } else { 3 }) & 3;
        if usize::from(self.s_turn_n) < self.s_turn.len() {
            self.s_turn[usize::from(self.s_turn_n)] = nd;
            self.s_turn_n += 1;
            self.dirty = true;
        }
    }

    fn snake_step(&mut self) {
        if self.s_turn_n != 0 {
            self.s_dir = self.s_turn[0];
            for i in 1..usize::from(self.s_turn_n) {
                self.s_turn[i - 1] = self.s_turn[i];
            }
            self.s_turn_n -= 1;
        }
        let head = self.s_body[0];
        let col = i32::from(head % SNAKE_COLS as u16);
        let row = i32::from(head / SNAKE_COLS as u16);
        let (dx, dy) = match self.s_dir {
            0 => (0, -1),
            1 => (1, 0),
            2 => (0, 1),
            _ => (-1, 0),
        };
        let nc = col + dx;
        let nr = row + dy;
        if !(0..SNAKE_COLS as i32).contains(&nc) || !(0..SNAKE_ROWS as i32).contains(&nr) {
            self.game_over();
            return;
        }
        let next = (nr * SNAKE_COLS as i32 + nc) as u16;
        let grow = next == self.s_food;
        let limit = if grow { self.s_len } else { self.s_len - 1 };
        for i in 0..usize::from(limit) {
            if self.s_body[i] == next {
                self.game_over();
                return;
            }
        }
        if grow {
            if self.s_len >= SNAKE_MAX as u16 {
                self.game_over();
                return;
            }
            let n = usize::from(self.s_len);
            for i in (1..=n).rev() {
                self.s_body[i] = self.s_body[i - 1];
            }
            self.s_body[0] = next;
            self.s_len += 1;
            self.s_score += 10;
            self.update_best(2, self.s_score);
            self.s_food = self.snake_find_food();
            if self.s_food == SNAKE_FOOD_NONE {
                self.game_over();
                return;
            }
        } else {
            let n = usize::from(self.s_len);
            for i in (1..n).rev() {
                self.s_body[i] = self.s_body[i - 1];
            }
            self.s_body[0] = next;
        }
        self.dirty = true;
    }

    fn start_snake(&mut self) {
        self.view = View::Snake;
        self.over = false;
        self.over_ms = 0;
        self.dirty = true;
        self.full_pending = true;
        self.frame_due = false;
        self.frame_acc = 0;
        self.s_score = 0;
        self.s_acc = 0;
        self.s_paused = false;
        self.s_dir = 1; // right
        self.s_turn_n = 0;
        self.s_len = 3;
        let head = (9 * SNAKE_COLS + 14) as u16;
        self.s_body[0] = head;
        self.s_body[1] = head - 1;
        self.s_body[2] = head - 2;
        self.s_food = self.snake_find_food();
    }

    fn draw_snake(&mut self) {
        const CELL: i32 = 8;
        const FX: i32 = 36;
        const FY: i32 = 72;
        let (buf, len) = Self::label_u32(b"SCORE ", self.s_score);
        self.draw_text(24, 24, 2, C_WHITE, &buf[..len]);
        let (buf, len) = Self::label_u32(b"BEST ", self.best[2]);
        let x = W as i32 - 24 - Self::text_width(&buf[..len], 2);
        self.draw_text(x, 24, 2, C_WHITE, &buf[..len]);
        self.fill_rect(24, 48, 248, 1, C_GREY);
        self.rect_outline(
            FX - 1,
            FY - 1,
            SNAKE_COLS as i32 * CELL + 2,
            SNAKE_ROWS as i32 * CELL + 2,
            C_GREY,
        );
        let food = self.s_food;
        if food != SNAKE_FOOD_NONE && usize::from(food) < SNAKE_MAX {
            let cx = FX + i32::from(food % SNAKE_COLS as u16) * CELL;
            let cy = FY + i32::from(food / SNAKE_COLS as u16) * CELL;
            self.fill_rect(cx, cy, CELL, CELL, C_RED);
        }
        for i in (0..usize::from(self.s_len)).rev() {
            let cur = self.s_body[i];
            let nx = i32::from(cur % SNAKE_COLS as u16) * CELL;
            let ny = i32::from(cur / SNAKE_COLS as u16) * CELL;
            self.fill_rect(
                FX + nx,
                FY + ny,
                CELL,
                CELL,
                if i == 0 { C_CYAN } else { C_GREEN },
            );
        }
        // Show the queued direction on this frame. The head advances on the next grid tick.
        if self.s_turn_n != 0 && !self.s_paused && !self.over {
            let (dx, dy) = [(3, 0), (6, 3), (3, 6), (0, 3)][usize::from(self.s_turn[0])];
            let x = FX + i32::from(self.s_body[0] % SNAKE_COLS as u16) * CELL;
            let y = FY + i32::from(self.s_body[0] / SNAKE_COLS as u16) * CELL;
            self.fill_rect(x + dx, y + dy, 2, 2, C_WHITE);
        }
    }

    fn draw_paused(&mut self) {
        self.fill_rect(68, 92, 160, 56, C_BLACK);
        self.rect_outline(68, 92, 160, 56, C_GREY);
        self.draw_text_center(108, 3, C_WHITE, b"PAUSED");
    }

    // ── state machine ─────────────────────────────────────────────────────────────────────

    /// A logical key action (menu / game).
    pub fn key(&mut self, key: Key) {
        if self.view == View::Quit {
            return;
        }
        if self.view == View::Menu {
            match key {
                Key::Left => {
                    self.menu = (self.menu + 3) % 4;
                    self.dirty = true;
                }
                Key::Right => {
                    self.menu = (self.menu + 1) % 4;
                    self.dirty = true;
                }
                Key::Click => {
                    if self.menu == 0 {
                        self.start_tetris();
                    } else if self.menu == 1 {
                        self.start_pong();
                    } else if self.menu == 2 {
                        self.start_snake();
                    } else {
                        self.view = View::Quit;
                    }
                }
            }
            return;
        }
        if self.over {
            if key == Key::Click {
                self.over = false;
                self.over_ms = 0;
                self.view = View::Menu;
                self.full_pending = true;
                self.dirty = true;
            }
            return;
        }
        match self.view {
            View::Tetris => match key {
                Key::Left => self.tetris_move(-1),
                Key::Right => self.tetris_move(1),
                Key::Click => self.tetris_rotate(),
            },
            View::Pong => match key {
                Key::Left => self.pong_move_paddle(-10),
                Key::Right => self.pong_move_paddle(10),
                Key::Click => {}
            },
            View::Snake => {
                if key == Key::Click {
                    self.s_paused = !self.s_paused;
                    self.s_acc = 0;
                    self.dirty = true;
                } else {
                    self.snake_turn(if key == Key::Left { -1 } else { 1 });
                }
            }
            View::Menu | View::Quit => {}
        }
    }

    /// A HID key from a KEY packet; only presses act (each wheel detent is a press).
    pub fn hid_key(&mut self, usage: u8, down: bool) {
        if !down {
            return;
        }
        if self.view == View::Menu {
            // wheel detents and PC Up/Down arrows move the menu (Up = previous)
            if usage == 0x5C || usage == 0x52 {
                self.key(Key::Left);
            } else if usage == 0x5E || usage == 0x51 {
                self.key(Key::Right);
            } else if usage == 0x28 || usage == 0x2C {
                self.key(Key::Click);
            }
            return;
        }
        if usage == 0x5C || usage == 0x50 {
            self.key(Key::Left);
        } else if usage == 0x5E || usage == 0x4F {
            self.key(Key::Right);
        } else if usage == 0x28 || usage == 0x2C {
            self.key(Key::Click);
        }
    }

    fn rx_text_byte(b: u8) -> bool {
        b == b'\r' || b == b'\n' || b == b'\t' || (0x20..0x7F).contains(&b)
    }

    fn rx_process_run(&mut self) {
        let n0 = usize::from(self.rx_len);
        self.rx_len = 0;
        if n0 == 0 {
            return;
        }
        let text = self.rx[..n0].iter().all(|&b| Self::rx_text_byte(b));
        if text {
            let mut n = n0;
            while n > 0 && (self.rx[n - 1] == b'\r' || self.rx[n - 1] == b'\n') {
                n -= 1;
            }
            if n == 0 {
                return;
            }
            if n == 5 && &self.rx[..5] == b"hello" {
                self.request_hello();
            } else {
                self.quit();
            }
            return;
        }
        if n0 == 1 && self.rx[0] == 0x03 {
            self.quit(); // a raw Ctrl-C delimited by 0x00
            return;
        }
        let mut dec = [0u8; 32];
        let Some(m) = cobs_decode(&self.rx[..n0], &mut dec) else {
            return;
        };
        if m < 5 {
            return;
        }
        let crc = crc16(&dec[..m - 2], 0xFFFF);
        let got = u16::from(dec[m - 2]) | u16::from(dec[m - 1]) << 8;
        if crc != got {
            return;
        }
        if dec[0] == 0x10 && m == 5 {
            self.hid_key(dec[1], dec[2] != 0);
        }
    }

    /// One raw byte from the UART.
    pub fn rx_byte(&mut self, b: u8) {
        if b == 0 {
            if self.rx_len != 0 || self.rx_text == 0 {
                self.rx_process_run();
            }
            self.rx_len = 0;
            self.rx_text = 1;
            return;
        }
        if self.rx_len == 1 && self.rx[0] == 0x03 && (b == 0 || Self::rx_text_byte(b)) {
            // a raw Ctrl-C followed by a delimiter / text: it ends the games
            self.quit();
            self.rx_len = 0;
            self.rx_text = 1;
            if b == 0 {
                return;
            }
        } else if b == 0x03 && self.rx_len == 0 && self.rx_text != 0 {
            // could be a raw Ctrl-C or the COBS code byte of a packet starting with 0x03
            self.rx[0] = 0x03;
            self.rx_len = 1;
            self.rx_text = 0;
            return;
        }
        if (b == b'\r' || b == b'\n') && (self.rx_len == 0 || self.rx_text != 0) {
            if self.rx_len != 0 {
                self.rx_process_run();
            }
            self.rx_len = 0;
            self.rx_text = 1;
            return;
        }
        if usize::from(self.rx_len) < self.rx.len() {
            if self.rx_len == 0 {
                self.rx_text = u8::from(Self::rx_text_byte(b));
            } else if !Self::rx_text_byte(b) {
                self.rx_text = 0;
            }
            self.rx[usize::from(self.rx_len)] = b;
            self.rx_len += 1;
        } else {
            self.rx_text = 0;
        }
    }

    /// Advances time to `now_ms`.
    pub fn tick(&mut self, now_ms: u32) {
        let dt;
        if !self.have_time {
            self.have_time = true;
            self.last_ms = now_ms;
            dt = 0;
        } else {
            dt = now_ms.wrapping_sub(self.last_ms).min(500);
            self.last_ms = now_ms;
        }
        // a lone raw Ctrl-C has no delimiter: take it after a short quiet time
        if self.rx_len != self.rx_last_len {
            self.rx_last_len = self.rx_len;
            self.rx_change_ms = now_ms;
        } else if self.rx_len == 1
            && self.rx[0] == 0x03
            && now_ms.wrapping_sub(self.rx_change_ms) >= 50
        {
            self.quit();
            self.rx_len = 0;
            self.rx_text = 1;
            self.rx_last_len = 0;
        }
        if matches!(self.view, View::Menu | View::Quit) {
            return;
        }
        if self.over {
            if dt >= self.over_ms {
                self.over = false;
                self.over_ms = 0;
                self.view = View::Menu;
                self.full_pending = true;
                self.dirty = true;
            } else {
                self.over_ms -= dt;
            }
            return;
        }
        self.frame_acc += dt;
        while self.frame_acc >= 33 {
            self.frame_acc -= 33;
            self.frame_due = true;
            self.dirty = true;
        }
        match self.view {
            View::Tetris => {
                self.t_acc += dt;
                let mut interval = tetris_drop_ms(self.t_lines);
                while self.t_acc >= interval && !self.over {
                    self.t_acc -= interval;
                    self.tetris_drop();
                    interval = tetris_drop_ms(self.t_lines);
                }
            }
            View::Pong => {
                self.p_acc += dt;
                let mut changed = false;
                while self.p_acc >= PONG_STEP_MS && !self.over {
                    self.p_acc -= PONG_STEP_MS;
                    self.pong_step();
                    changed = true;
                }
                if changed && !self.over {
                    self.dirty = true;
                }
            }
            View::Snake => {
                if !self.s_paused {
                    self.s_acc += dt;
                    let mut changed = false;
                    let mut step = snake_step_ms(self.s_len);
                    while self.s_acc >= step && !self.over {
                        self.s_acc -= step;
                        self.snake_step();
                        step = snake_step_ms(self.s_len);
                        changed = true;
                    }
                    if changed && !self.over {
                        self.dirty = true;
                    }
                }
            }
            View::Menu | View::Quit => {}
        }
    }

    /// Renders the current state into [`Game::fb`].
    pub fn draw(&mut self) {
        self.dirty = false;
        if self.view == View::Menu && !self.full_pending {
            // Moving within the menu changes only its palette.
            return;
        } // cleared first: a key received during the draw marks it again
        self.fill_rect(0, 0, W as i32, H as i32, C_BLACK);
        match self.view {
            View::Menu => self.draw_menu(),
            View::Tetris => self.draw_tetris(),
            View::Pong => self.draw_pong(),
            View::Snake => {
                self.draw_snake();
                if self.s_paused && !self.over {
                    self.draw_paused();
                }
            }
            View::Quit => {}
        }
        if self.over && matches!(self.view, View::Tetris | View::Pong | View::Snake) {
            self.draw_over_overlay();
        }
        self.mask_rounded();
    }

    /// Sends HELLO/PALETTE/a whole frame when due, else only the changed spans of each row and
    /// FRAME. Returns whether anything was sent. `buf` is [`dispenc::PACKET_MAX`] bytes of scratch.
    pub fn send(&mut self, buf: &mut [u8], mut put: impl FnMut(&[u8])) -> bool {
        let full = self.full_pending;
        let menu = self.view == View::Menu;
        let selected = self.menu;
        let mut sent = full;
        if full {
            self.full_pending = false;
            self.frame_due = false;
            let n = dispenc::hello_pkt(W as u16, H as u16, 0, 0, buf);
            put(&buf[..n]);
            let n = dispenc::palette_pkt(0, &PALETTE, buf);
            put(&buf[..n]);
            // HELLO already clears the receiver to index zero.
            self.shown.fill(C_BLACK);
            self.shown_menu = None;
        }
        if menu && self.shown_menu != Some(selected) {
            let mut colors = [0; 4 * 3];
            let at = usize::from(selected) * 3;
            let blue = usize::from(C_BLUE) * 3;
            colors[at..at + 3].copy_from_slice(&PALETTE[blue..blue + 3]);
            let n = dispenc::palette_pkt((PALETTE.len() / 3) as u8, &colors, buf);
            put(&buf[..n]);
            self.shown_menu = Some(selected);
            sent = true;
        }
        if !menu || full {
            for y in 0..H {
                self.poll_input();
                if self.done() {
                    return sent;
                }
                let row = y * W;
                let mut x = 0;
                while x < W {
                    if self.fb[row + x] == self.shown[row + x] {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    let mut last = x;
                    let mut i = x + 1;
                    while i < W && i - last <= 2 {
                        if self.fb[row + i] != self.shown[row + i] {
                            last = i;
                        }
                        i += 1;
                    }
                    let range = row + start..row + last + 1;
                    let n = dispenc::pixels_pkt(range.start as u32, &self.fb[range.clone()], buf);
                    put(&buf[..n]);
                    self.poll_input();
                    self.shown[range.clone()].copy_from_slice(&self.fb[range]);
                    sent = true;
                    x = last + 1;
                    if self.done() {
                        return sent;
                    }
                }
            }
        } else {
            // Moving within the menu changes only the palette.
            self.poll_input();
        }
        if sent || self.frame_due {
            self.frame_due = false;
            let fr = self.frame_no;
            self.frame_no = fr.wrapping_add(1);
            let n = dispenc::frame_pkt(fr, buf);
            put(&buf[..n]);
            return true;
        }
        false
    }
}

impl Default for Game {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use dm_core::display::{Rx, RxEvent, Screen};
    use std::boxed::Box;
    use std::vec;
    use std::vec::Vec;

    fn fnv(p: &[u8]) -> u32 {
        let mut h = 2_166_136_261u32;
        for &b in p {
            h = (h ^ u32::from(b)).wrapping_mul(16_777_619);
        }
        h
    }

    fn fb_hash(g: &Game) -> u32 {
        fnv(&g.fb)
    }

    fn feed_key(g: &mut Game, usage: u8, down: bool) {
        let mut pkt = [0u8; 16];
        let n = dm_core::display::key(usage, down, &mut pkt).unwrap();
        for &b in &pkt[..n] {
            g.rx_byte(b);
        }
    }

    fn draw_send(g: &mut Game, wire: &mut Vec<u8>) {
        let mut buf = [0u8; dispenc::PACKET_MAX];
        g.draw();
        g.send(&mut buf, |p| wire.extend_from_slice(p));
    }

    #[test]
    fn menu() {
        let mut g = Game::new();
        g.init(0x1234_5678);
        assert_eq!(g.view, View::Menu);
        assert_eq!(g.menu, 0);
        assert_eq!(g.best, [0, 0, 0]);
        g.draw();
        assert!(!g.dirty);
        let h0 = fb_hash(&g);
        g.key(Key::Right);
        assert_eq!(g.menu, 1);
        assert!(g.dirty);
        g.draw();
        assert_eq!(fb_hash(&g), h0);
        g.key(Key::Left);
        assert_eq!(g.menu, 0);
        g.key(Key::Left);
        assert_eq!(g.menu, 3);
        g.key(Key::Click);
        assert!(g.done());
    }

    #[test]
    fn hello_and_frames() {
        let mut g = Game::new();
        g.init(0x1234_5678);
        let mut wire = Vec::new();
        draw_send(&mut g, &mut wire);
        assert_eq!(g.frame_no, 1);
        assert!(
            (40..35000).contains(&wire.len()),
            "full frame {} B",
            wire.len()
        );

        let mut build = vec![0u8; W * H];
        let mut shown = vec![0u8; W * H];
        let mut scr = Screen::new(&mut build[..], &mut shown[..]);
        let mut rx = Box::new(Rx::new());
        let mut frames = 0;
        for &b in &wire {
            if let RxEvent::Packet { ty, payload } = rx.byte(b)
                && scr.apply(ty, payload, true)
            {
                frames += 1;
            }
        }
        assert_eq!(frames, 1);
        assert_eq!((scr.lost, scr.bad, rx.errors), (0, 0, 0));
        assert_eq!((scr.w, scr.h, scr.aspect_w, scr.aspect_h), (296, 240, 0, 0));
        assert_eq!(
            (scr.pal[1], scr.pal[4], scr.pal[9]),
            (
                dm_core::display::rgb565(255, 255, 255),
                dm_core::display::rgb565(0, 200, 0),
                dm_core::display::rgb565(255, 140, 0)
            )
        );
        assert_eq!(scr.shown(), &g.fb[..]);

        // no change: no packet, no frame
        wire.clear();
        let mut buf = [0u8; dispenc::PACKET_MAX];
        g.draw();
        assert!(!g.send(&mut buf, |p| wire.extend_from_slice(p)));
        assert!(wire.is_empty());
        assert_eq!(g.frame_no, 1);

        // Menu movement sends a palette update and a frame marker.
        g.key(Key::Right);
        wire.clear();
        draw_send(&mut g, &mut wire);
        assert_eq!(g.frame_no, 2);
        assert!(!wire.is_empty() && wire.len() < 40, "diff {} B", wire.len());
        let mut rx = Box::new(Rx::new());
        for &b in &wire {
            if let RxEvent::Packet { ty, payload } = rx.byte(b) {
                scr.apply(ty, payload, true);
            }
        }
        assert_eq!(scr.shown(), &g.fb[..]);
        assert_eq!(scr.shown_pal[PALETTE.len() / 3], 0);
        assert_eq!(scr.shown_pal[PALETTE.len() / 3 + 1], scr.shown_pal[5]);
        assert_eq!((scr.lost, scr.bad, rx.errors), (0, 0, 0));

        // hello asks for HELLO + PALETTE + a whole frame again
        g.full_pending = false;
        wire.clear();
        draw_send(&mut g, &mut wire);
        assert!(wire.is_empty());
        g.request_hello();
        assert!(g.full_pending && g.dirty);
        wire.clear();
        draw_send(&mut g, &mut wire);
        assert_eq!(g.frame_no, 3);
        assert!((40..35000).contains(&wire.len()));
    }

    #[test]
    fn rx() {
        let mut g = Game::new();
        g.init(1);
        feed_key(&mut g, 0x5E, true);
        assert_eq!(g.menu, 1);
        feed_key(&mut g, 0x5E, false);
        assert_eq!(g.menu, 1);
        feed_key(&mut g, 0xE0, true);
        assert_eq!(g.menu, 1);
        feed_key(&mut g, 0x28, true);
        assert_eq!(g.view, View::Pong);
        feed_key(&mut g, 0x28, false);
        feed_key(&mut g, 0xE0, false);
        g.full_pending = false;
        for &b in &[0, b'h', b'e', b'l', b'l', b'o', b'\r', b'\n', 0] {
            g.rx_byte(b);
        }
        assert!(g.full_pending);
        g.init(1);
        feed_key(&mut g, 0x51, true);
        assert_eq!(g.menu, 1);
        feed_key(&mut g, 0x2C, true);
        assert_eq!(g.view, View::Pong);
        g.init(1);
        for &b in b"help\r\n" {
            g.rx_byte(b);
        }
        assert!(g.done());
        g.init(1);
        for &b in &[0x03u8, b'\r', b'\n'] {
            g.rx_byte(b);
        }
        assert!(g.done());
        g.init(1);
        g.rx_byte(0x03);
        assert!(!g.done());
        g.tick(0);
        g.tick(50);
        assert!(g.done());
        g.init(1);
        let mut pkt = [0u8; 16];
        let n = dm_core::display::key(0x5E, true, &mut pkt).unwrap();
        pkt[n / 2] ^= 0x55;
        for &b in &pkt[..n] {
            g.rx_byte(b);
        }
        assert_eq!(g.menu, 0);
    }

    #[test]
    fn tetris() {
        assert_eq!(tetris_drop_ms(0), 700);
        assert_eq!(tetris_drop_ms(9), 700);
        assert_eq!(tetris_drop_ms(10), 640);
        assert_eq!(tetris_drop_ms(20), 580);
        assert_eq!(tetris_drop_ms(100_000), 100);

        let mut g = Game::new();
        g.init(0x1234_5678);
        g.key(Key::Click);
        assert_eq!(g.view, View::Tetris);
        assert!(!g.over);
        g.draw();
        assert_eq!(
            fb_hash(&g),
            0x0c1b_0435,
            "tetris hash 0x{:08x}",
            fb_hash(&g)
        );

        for _ in 0..10 {
            g.key(Key::Left);
        }
        let x_min = g.t_x;
        assert!(x_min >= 0);
        g.draw();
        g.key(Key::Left);
        assert_eq!(g.t_x, x_min);
        assert!(!g.dirty);
        for _ in 0..20 {
            g.key(Key::Right);
        }
        let x_max = g.t_x;
        g.draw();
        g.key(Key::Right);
        assert_eq!(g.t_x, x_max);
        assert!(!g.dirty);

        let rot0 = g.t_rot;
        g.key(Key::Click);
        assert!(g.t_rot != rot0 || g.t_piece == 1);

        let mut g2 = Game::new();
        g2.init(0x1234_5678);
        g2.key(Key::Click);
        g2.tick(1000);
        let y0 = g2.t_y;
        g2.tick(1000 + 400);
        g2.tick(1000 + 650);
        assert_eq!(g2.t_y, y0);
        g2.tick(1000 + 800);
        assert_eq!(g2.t_y, y0 + 1);
        assert!(g2.dirty);

        let mut t = Game::new();
        t.init(0x1234_5678);
        t.key(Key::Click);
        t.board = [0; TETRIS_COLS * TETRIS_ROWS];
        for c in 0..10usize {
            if !(3..=6).contains(&c) {
                t.board[19 * 10 + c] = 1;
            }
        }
        t.t_piece = 0;
        t.t_rot = 0;
        t.t_x = 3;
        t.t_y = 18;
        t.t_acc = 0;
        t.dirty = false;
        t.tick(0);
        t.tick(400);
        t.tick(700);
        assert_eq!((t.t_score, t.t_lines, t.best[0]), (100, 1, 100));
        for c in 0..10 {
            assert_eq!(t.board[19 * 10 + c], 0);
        }
        assert_eq!(t.t_y, 0);
        assert!(!t.over);

        let mut o = Game::new();
        o.init(0x1234_5678);
        o.key(Key::Click);
        for r in 0..4 {
            for c in 3..=6 {
                o.board[r * 10 + c] = 1;
            }
        }
        o.t_piece = 0;
        o.t_rot = 0;
        o.t_x = 3;
        o.t_y = 18;
        o.t_acc = 0;
        o.tick(0);
        o.tick(400);
        o.tick(700);
        assert!(o.over && o.view == View::Tetris);
        o.draw();
        assert_eq!(
            fb_hash(&o),
            0x473c_5599,
            "tetris over hash 0x{:08x}",
            fb_hash(&o)
        );
        o.key(Key::Left);
        assert!(o.over && o.view == View::Tetris);
        o.key(Key::Click);
        assert!(!o.over && o.view == View::Menu);

        let mut o2 = Game::new();
        o2.init(0x1234_5678);
        o2.key(Key::Click);
        for r in 0..4 {
            for c in 3..=6 {
                o2.board[r * 10 + c] = 1;
            }
        }
        o2.t_piece = 0;
        o2.t_rot = 0;
        o2.t_x = 3;
        o2.t_y = 18;
        o2.t_acc = 0;
        o2.tick(0);
        o2.tick(400);
        o2.tick(700);
        assert!(o2.over);
        for t in [1200, 1700, 2200, 2700, 3199] {
            o2.tick(t);
        }
        assert!(o2.over && o2.view == View::Tetris);
        o2.tick(3200);
        assert!(!o2.over && o2.view == View::Menu);
    }

    #[test]
    fn pong() {
        let mut g = Game::new();
        g.init(0x1234_5678);
        g.key(Key::Right);
        g.key(Key::Click);
        assert_eq!(g.view, View::Pong);
        assert_eq!((g.p_score, g.p_cpu_score, g.p_paddle_y), (0, 0, 126));
        g.draw();
        assert_eq!(fb_hash(&g), 0x2d5a_6ba5, "pong hash 0x{:08x}", fb_hash(&g));
        g.tick(0);
        g.key(Key::Left);
        assert_eq!(g.p_paddle_y, 116);
        g.key(Key::Right);
        assert_eq!(g.p_paddle_y, 126);
        for _ in 0..20 {
            g.key(Key::Left);
        }
        assert_eq!(g.p_paddle_y, 76);
        for _ in 0..20 {
            g.key(Key::Right);
        }
        assert_eq!(g.p_paddle_y, 176);

        let mut w = Game::new();
        w.init(1);
        w.key(Key::Right);
        w.key(Key::Click);
        w.tick(0);
        w.p_ball_x = 140;
        w.p_ball_y = 77;
        w.p_vx = 0;
        w.p_vy = -2;
        w.tick(33);
        assert_eq!((w.p_ball_y, w.p_vy), (76, 2));

        let mut p = Game::new();
        p.init(1);
        p.key(Key::Right);
        p.key(Key::Click);
        p.tick(0);
        p.p_paddle_y = 126;
        p.p_ball_x = 40;
        p.p_ball_y = 140;
        p.p_vx = -4;
        p.p_vy = 0;
        p.tick(33);
        assert_eq!((p.p_ball_x, p.p_vx), (46, 4));

        let mut c = Game::new();
        c.init(1);
        c.key(Key::Right);
        c.key(Key::Click);
        c.tick(0);
        c.p_cpu_y = 126;
        c.p_ball_x = 244;
        c.p_ball_y = 140;
        c.p_vx = 4;
        c.p_vy = 0;
        c.tick(33);
        assert_eq!((c.p_ball_x, c.p_vx), (244, -4));

        let mut l = Game::new();
        l.init(1);
        l.key(Key::Right);
        l.key(Key::Click);
        l.tick(0);
        l.p_ball_x = -3;
        l.p_ball_y = 140;
        l.p_vx = -4;
        l.p_vy = 0;
        l.tick(33);
        assert_eq!(
            (l.p_cpu_score, l.p_score, l.p_ball_x, l.p_vx),
            (1, 0, 144, -4)
        );

        let mut s = Game::new();
        s.init(1);
        s.key(Key::Right);
        s.key(Key::Click);
        s.tick(0);
        s.p_score = 4;
        s.p_ball_x = 270;
        s.p_ball_y = 140;
        s.p_vx = 4;
        s.p_vy = 0;
        s.tick(33);
        assert_eq!((s.p_score, s.best[1]), (5, 5));
        assert!(s.over && s.view == View::Pong);
        s.draw();
        assert_eq!(
            fb_hash(&s),
            0x284f_dadd,
            "pong over hash 0x{:08x}",
            fb_hash(&s)
        );
        for i in 1..=5 {
            s.tick(33 + i * 500);
        }
        assert!(!s.over && s.view == View::Menu);
    }

    #[test]
    fn snake() {
        let mut g = Game::new();
        g.init(0x1234_5678);
        g.key(Key::Right);
        g.key(Key::Right);
        g.key(Key::Click);
        assert_eq!(g.view, View::Snake);
        assert_eq!((g.s_len, g.s_dir, g.s_score), (3, 1, 0));
        assert_ne!(g.s_food, 0xFFFF);
        g.draw();
        assert_eq!(fb_hash(&g), 0x4915_a3cd, "snake hash 0x{:08x}", fb_hash(&g));

        g.key(Key::Left);
        assert_eq!((g.s_turn_n, g.s_turn[0]), (1, 0));
        let head = g.s_body[0];
        assert!(g.dirty);
        g.draw();
        assert_eq!((g.s_body[0], g.s_dir), (head, 1));
        assert_ne!(fb_hash(&g), 0x4915_a3cd);
        g.key(Key::Left);
        assert_eq!((g.s_turn_n, g.s_turn[1]), (2, 3));
        g.key(Key::Right); // third detent is discarded
        assert_eq!((g.s_turn_n, g.s_turn[0], g.s_turn[1]), (2, 0, 3));
        g.key(Key::Right);
        assert_eq!((g.s_turn_n, g.s_turn[0], g.s_turn[1]), (2, 0, 3));

        let head = g.s_body[0];
        let ahead = head + 1;
        g.s_turn_n = 0;
        g.s_dir = 1;
        g.s_food = ahead;
        g.tick(0);
        g.tick(220);
        assert_eq!(g.s_body[0], ahead);
        assert_eq!((g.s_len, g.s_score, g.best[2]), (4, 10, 10));
        assert_ne!(g.s_food, g.s_body[0]);
        assert!(usize::from(g.s_food) < SNAKE_MAX);

        let before = g.s_body[0];
        g.key(Key::Click);
        assert!(g.s_paused);
        g.key(Key::Right);
        assert_eq!(g.s_turn_n, 1);
        g.tick(2000);
        assert_eq!(g.s_body[0], before);
        g.key(Key::Click);
        assert!(!g.s_paused);
        g.tick(2220);
        assert_ne!(g.s_body[0], before);

        // step interval starts at 220 ms for length 3, speeds up 10 ms per food, floors at 150 ms
        assert_eq!(snake_step_ms(3), 220);
        assert_eq!(snake_step_ms(4), 210);
        assert_eq!(snake_step_ms(9), 160);
        assert_eq!(snake_step_ms(10), 150);
        assert_eq!(snake_step_ms(50), 150);
        let mut sp = Game::new();
        sp.init(1);
        sp.key(Key::Right);
        sp.key(Key::Right);
        sp.key(Key::Click);
        sp.tick(0);
        let start_head = sp.s_body[0];
        sp.tick(219);
        assert_eq!(sp.s_body[0], start_head, "no Snake step before 220 ms");
        sp.tick(220);
        assert_ne!(sp.s_body[0], start_head, "first Snake step at 220 ms");

        let mut w = Game::new();
        w.init(1);
        w.key(Key::Right);
        w.key(Key::Right);
        w.key(Key::Click);
        w.tick(0);
        w.s_dir = 1;
        w.s_turn_n = 0;
        let edge = (9 * SNAKE_COLS + SNAKE_COLS - 1) as u16;
        w.s_body[0] = edge;
        w.s_body[1] = edge - 1;
        w.s_body[2] = edge - 2;
        w.tick(220);
        assert!(w.over && w.view == View::Snake);
        w.draw();
        assert_eq!(
            fb_hash(&w),
            0x1bce_6c85,
            "snake over hash 0x{:08x}",
            fb_hash(&w)
        );

        let mut c = Game::new();
        c.init(1);
        c.key(Key::Right);
        c.key(Key::Right);
        c.key(Key::Click);
        c.tick(0);
        c.s_dir = 2;
        c.s_turn_n = 0;
        c.s_len = 4;
        let h = (10 * SNAKE_COLS + 16) as u16;
        c.s_body[0] = h;
        c.s_body[1] = h - 1;
        c.s_body[2] = h + SNAKE_COLS as u16;
        c.s_body[3] = h + SNAKE_COLS as u16 - 1;
        c.s_food = 0;
        c.tick(210);
        assert!(c.over);
    }

    static POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn poll_count(_: &mut Game) {
        POLLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    #[test]
    fn wheel_and_pc_keys() {
        let mut g = Game::new();
        g.init(1);
        for i in 0..20 {
            feed_key(&mut g, 0x5E, true);
            feed_key(&mut g, 0x5E, false);
            assert_eq!(g.menu, ((i + 1) % 4) as u8, "detent {}", i + 1);
        }
        g.init(1);
        feed_key(&mut g, 0x52, true);
        feed_key(&mut g, 0x52, false);
        assert_eq!(g.menu, 3, "Up = previous");
        feed_key(&mut g, 0x51, true);
        feed_key(&mut g, 0x51, false);
        assert_eq!(g.menu, 0, "Down = next");
        feed_key(&mut g, 0x4F, true);
        feed_key(&mut g, 0x50, true);
        assert_eq!(g.menu, 0, "Left/Right ignored in menu");
        g.key(Key::Right);
        g.key(Key::Click); // Pong
        assert_eq!(g.view, View::Pong);
        let y0 = g.p_paddle_y;
        feed_key(&mut g, 0x51, true);
        assert_eq!(g.p_paddle_y, y0, "Down ignored in game");
        feed_key(&mut g, 0x50, true);
        assert_eq!(g.p_paddle_y, y0 - 10, "Left moves paddle");
        feed_key(&mut g, 0x52, true);
        assert_eq!(g.p_paddle_y, y0 - 10, "Up ignored in game");
        feed_key(&mut g, 0x4F, true);
        assert_eq!(g.p_paddle_y, y0, "Right moves paddle");
        g.init(0x1234_5678);
        g.key(Key::Click); // Tetris
        let mut moves = 0;
        for _ in 0..20 {
            let before = g.t_x;
            feed_key(&mut g, 0x5E, true);
            feed_key(&mut g, 0x5E, false);
            if g.t_x != before {
                moves += 1;
            }
        }
        assert!(moves > 0, "wheel moves Tetris");
        g.init(0x1234_5678);
        g.key(Key::Click);
        g.draw();
        let h0 = fb_hash(&g);
        g.tick(1000);
        g.tick(1350); // 350 ms into a 700 ms gravity interval
        g.draw();
        assert_eq!(
            fb_hash(&g),
            h0,
            "Tetris piece stays on the logical grid (no vertical interpolation)"
        );
        let x0 = g.t_x;
        g.key(Key::Right);
        assert_eq!(g.t_x, x0 + 1);
        g.draw();
        let h1 = fb_hash(&g);
        assert_ne!(h1, h0, "move redraws one cell over");
        g.tick(1351);
        g.draw();
        assert_eq!(
            fb_hash(&g),
            h1,
            "no horizontal interpolation; exact logical cell"
        );
        POLLS.store(0, std::sync::atomic::Ordering::Relaxed);
        let mut p = Game::new();
        p.init(1);
        p.set_rx_poll(Some(poll_count));
        p.draw();
        let before = POLLS.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(before, 0, "draw has a stable game state");
        let mut buf = [0u8; dispenc::PACKET_MAX];
        p.send(&mut buf, |_| {});
        assert!(
            POLLS.load(std::sync::atomic::Ordering::Relaxed) > before,
            "rx_poll during send"
        );
    }

    #[test]
    fn cadence_and_transitions() {
        let mut g = Game::new();
        g.init(0x1234_5678);
        let mut wire = Vec::new();
        draw_send(&mut g, &mut wire);
        assert_eq!(g.frame_no, 1);
        assert!((40..35000).contains(&wire.len()));
        g.key(Key::Click); // Tetris: a screen transition
        assert!(g.full_pending);
        wire.clear();
        draw_send(&mut g, &mut wire);
        assert_eq!(g.frame_no, 2);
        assert!(
            (40..35000).contains(&wire.len()),
            "transition full frame {} B",
            wire.len()
        );
        wire.clear();
        let mut buf = [0u8; dispenc::PACKET_MAX];
        g.draw();
        assert!(!g.send(&mut buf, |p| wire.extend_from_slice(p)));
        assert!(wire.is_empty());
        g.tick(1000);
        g.tick(1032);
        assert!(!g.frame_due);
        g.tick(1033);
        assert!(g.frame_due && g.dirty);
        wire.clear();
        draw_send(&mut g, &mut wire);
        assert_eq!(g.frame_no, 3);
        assert!(
            !wire.is_empty() && wire.len() < 40,
            "empty FRAME {} B",
            wire.len()
        );

        let mut p = Game::new();
        p.init(1);
        p.key(Key::Right);
        p.key(Key::Click);
        wire.clear();
        draw_send(&mut p, &mut wire);
        p.dirty = false;
        wire.clear();
        p.tick(0);
        p.tick(33);
        draw_send(&mut p, &mut wire);
        assert_eq!(p.frame_no, 2);
        assert!(
            !wire.is_empty() && wire.len() < 1000,
            "Pong 30 Hz {} B",
            wire.len()
        );
        let mut s = Game::new();
        s.init(1);
        s.key(Key::Right);
        s.key(Key::Right);
        s.key(Key::Click);
        wire.clear();
        draw_send(&mut s, &mut wire);
        s.dirty = false;
        wire.clear();
        s.tick(0);
        s.tick(33);
        draw_send(&mut s, &mut wire);
        assert_eq!(s.frame_no, 2);
        assert!(
            !wire.is_empty() && wire.len() < 1000,
            "Snake 30 Hz {} B",
            wire.len()
        );
        assert_eq!(s.fb[0], 0);
        assert_eq!(s.fb[(H - 1) * W + W - 1], 0);
        assert_ne!(s.fb[71 * W + 35], 0);
    }

    #[test]
    fn bench_unchanged() {
        let mut g = Game::new();
        g.init(0x1234_5678);
        g.key(Key::Click);
        assert_eq!(g.view, View::Tetris);
        g.key(Key::Click);
        g.quit();
        assert!(g.done());
    }
}
