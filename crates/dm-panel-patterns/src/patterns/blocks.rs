//! Falling block stack on a ten-by-twenty grid.
//!
//! The piece moves by whole cells: wheel detents shift it one column, a short press rotates it
//! clockwise with wall kicks, and gravity drops one row per interval. Completed rows clear.

use crate::Input;
use crate::frames::{BLUE, CYAN, Canvas, GREEN, GREY, MAGENTA, ORANGE, RED, WHITE, YELLOW};
use crate::patterns::Rng;
use crate::strings;

/// Field width in cells.
pub const COLS: usize = 10;
/// Field height in cells.
pub const ROWS: usize = 20;

const CELL: i32 = 12;
const FIELD_X: i32 = 88;
const PIECE_COLOR: [u8; 7] = [CYAN, YELLOW, MAGENTA, GREEN, RED, BLUE, ORANGE];
const KICKS: [i32; 5] = [0, -1, 1, -2, 2];
const CLEAR_TALLY: [u32; 5] = [0, 100, 300, 500, 800];

/* 4x4 bit masks (bit r*4+c), rotations 0..3 clockwise: the three-wide pieces turn about the
 * centre of their 3x3 box, the long one inside its 4x4 box, so a turn never shifts the piece. */
const SHAPES: [[u16; 4]; 7] = [
    [0x00f0, 0x4444, 0x0f00, 0x2222],
    [0x0660, 0x0660, 0x0660, 0x0660],
    [0x0072, 0x0262, 0x0270, 0x0232],
    [0x0036, 0x0462, 0x0360, 0x0231],
    [0x0063, 0x0264, 0x0630, 0x0132],
    [0x0071, 0x0226, 0x0470, 0x0322],
    [0x0074, 0x0622, 0x0170, 0x0223],
];

/// Gravity interval in milliseconds for a given cleared-line count.
///
/// Level 1 (0..9 lines) drops every 700 ms; every further level is 60 ms shorter, floored at
/// 100 ms.
#[must_use]
pub fn drop_interval_ms(lines: u32) -> u32 {
    let level = 1 + lines / 10;
    let dec = if level > 1 { (level - 1) * 60 } else { 0 };
    let ms = if dec >= 600 { 100 } else { 700 - dec };
    if ms < 100 { 100 } else { ms }
}

/// The falling block stack pattern.
pub struct Blocks {
    rng: Rng,
    board: [u8; COLS * ROWS],
    piece: u8,
    next: u8,
    rot: u8,
    x: i16,
    y: i16,
    tally: u32,
    lines: u32,
    acc: u32,
    over: bool,
}

impl Blocks {
    /// Starts a fresh session.
    #[must_use]
    pub fn new(seed: u32) -> Self {
        let mut rng = Rng::new(seed);
        let next = rng.below(7) as u8;
        let mut s = Self {
            rng,
            board: [0; COLS * ROWS],
            piece: 0,
            next,
            rot: 0,
            x: 3,
            y: 0,
            tally: 0,
            lines: 0,
            acc: 0,
            over: false,
        };
        s.spawn();
        s
    }

    /// Current tally.
    #[must_use]
    pub const fn tally(&self) -> u32 {
        self.tally
    }

    /// Whether the session has ended.
    #[must_use]
    pub const fn over(&self) -> bool {
        self.over
    }

    /// Applies an input event.
    pub fn input(&mut self, input: Input) {
        if self.over {
            return;
        }
        match input {
            Input::WheelLeft => self.move_piece(-1),
            Input::WheelRight => self.move_piece(1),
            Input::ShortPress => self.rotate(),
            Input::Tick(_) => {}
        }
    }

    /// Advances time by `dt_ms`.
    pub fn tick(&mut self, dt_ms: u32) {
        if self.over {
            return;
        }
        self.acc += dt_ms.min(500);
        let mut interval = drop_interval_ms(self.lines);
        while self.acc >= interval && !self.over {
            self.acc -= interval;
            self.drop();
            interval = drop_interval_ms(self.lines);
        }
    }

    /// Draws the field and side labels over the current canvas contents.
    pub fn draw(&self, canvas: &mut Canvas, best: u32) {
        canvas.fill_rect(87, 0, 1, crate::HEIGHT as i32, GREY);
        canvas.fill_rect(208, 0, 1, crate::HEIGHT as i32, GREY);
        for r in 0..ROWS {
            for c in 0..COLS {
                let col = self.board[r * COLS + c];
                if col != 0 {
                    canvas.fill_rect(
                        FIELD_X + c as i32 * CELL,
                        r as i32 * CELL,
                        CELL - 1,
                        CELL - 1,
                        col,
                    );
                }
            }
        }
        let m = SHAPES[usize::from(self.piece)][usize::from(self.rot)];
        let col = PIECE_COLOR[usize::from(self.piece)];
        for r in 0..4usize {
            for c in 0..4usize {
                if m & (1u16 << (r * 4 + c)) != 0 {
                    let bx = i32::from(self.x) + c as i32;
                    let by = i32::from(self.y) + r as i32;
                    if (0..COLS as i32).contains(&bx) && (0..ROWS as i32).contains(&by) {
                        canvas.fill_rect(FIELD_X + bx * CELL, by * CELL, CELL - 1, CELL - 1, col);
                    }
                }
            }
        }
        canvas.draw_encoded(14, 54, 2, GREY, &strings::TXT_12);
        canvas.draw_uint(14, 70, 2, WHITE, self.tally);
        canvas.draw_encoded(14, 110, 2, GREY, &strings::TXT_13);
        canvas.draw_uint(14, 126, 2, WHITE, best);
        canvas.draw_encoded(14, 166, 2, GREY, &strings::TXT_14);
        canvas.draw_uint(14, 182, 2, WHITE, 1 + self.lines / 10);
        canvas.draw_encoded(229, 54, 2, GREY, &strings::TXT_15);
        let nm = SHAPES[usize::from(self.next)][0];
        let ncol = PIECE_COLOR[usize::from(self.next)];
        for r in 0..4usize {
            for c in 0..4usize {
                if nm & (1u16 << (r * 4 + c)) != 0 {
                    canvas.fill_rect(236 + c as i32 * 8, 78 + r as i32 * 8, 8, 8, ncol);
                }
            }
        }
    }

    fn collide_at(&self, ox: i32, oy: i32, rot: u8) -> bool {
        let m = SHAPES[usize::from(self.piece)][usize::from(rot)];
        for r in 0..4usize {
            for c in 0..4usize {
                if m & (1u16 << (r * 4 + c)) != 0 {
                    let bx = ox + c as i32;
                    let by = oy + r as i32;
                    if !(0..COLS as i32).contains(&bx) || by >= ROWS as i32 {
                        return true;
                    }
                    if by >= 0 && self.board[by as usize * COLS + bx as usize] != 0 {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn spawn(&mut self) {
        self.piece = self.next;
        self.next = self.rng.below(7) as u8;
        self.rot = 0;
        self.x = 3;
        self.y = 0;
        if self.collide_at(3, 0, 0) {
            self.over = true;
        }
    }

    fn move_piece(&mut self, dx: i32) {
        let nx = i32::from(self.x) + dx;
        if !self.collide_at(nx, i32::from(self.y), self.rot) {
            self.x = nx as i16;
        }
    }

    fn rotate(&mut self) {
        let nr = (self.rot + 1) & 3;
        for k in KICKS {
            let nx = i32::from(self.x) + k;
            if !self.collide_at(nx, i32::from(self.y), nr) {
                self.x = nx as i16;
                self.rot = nr;
                return;
            }
        }
    }

    fn drop(&mut self) {
        let ny = i32::from(self.y) + 1;
        if self.collide_at(i32::from(self.x), ny, self.rot) {
            self.lock();
        } else {
            self.y = ny as i16;
        }
    }

    fn lock(&mut self) {
        let m = SHAPES[usize::from(self.piece)][usize::from(self.rot)];
        let col = PIECE_COLOR[usize::from(self.piece)];
        for r in 0..4usize {
            for c in 0..4usize {
                if m & (1u16 << (r * 4 + c)) != 0 {
                    let bx = i32::from(self.x) + c as i32;
                    let by = i32::from(self.y) + r as i32;
                    if (0..COLS as i32).contains(&bx) && (0..ROWS as i32).contains(&by) {
                        self.board[by as usize * COLS + bx as usize] = col;
                    }
                }
            }
        }
        let mut cleared = 0u32;
        let mut r = ROWS as i32 - 1;
        while r >= 0 {
            let ru = r as usize;
            let full = (0..COLS).all(|c| self.board[ru * COLS + c] != 0);
            if full {
                for rr in (1..=ru).rev() {
                    for c in 0..COLS {
                        self.board[rr * COLS + c] = self.board[(rr - 1) * COLS + c];
                    }
                }
                self.board[..COLS].fill(0);
                cleared += 1;
            } else {
                r -= 1;
            }
        }
        if cleared > 0 {
            let level = 1 + self.lines / 10;
            let idx = if cleared < 4 { cleared as usize } else { 4 };
            self.tally += CLEAR_TALLY[idx] * level;
            self.lines += cleared;
        }
        self.spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Input;
    use crate::frames::{PIXELS, WIDTH};

    fn panel_pixels() -> [u8; PIXELS] {
        [0; PIXELS]
    }

    #[test]
    fn drop_intervals() {
        assert_eq!(drop_interval_ms(0), 700);
        assert_eq!(drop_interval_ms(9), 700);
        assert_eq!(drop_interval_ms(10), 640);
        assert_eq!(drop_interval_ms(20), 580);
        assert_eq!(drop_interval_ms(100_000), 100);
    }

    #[test]
    fn moves_by_whole_cells_and_clamps() {
        let mut b = Blocks::new(0x1234_5678);
        for _ in 0..10 {
            b.input(Input::WheelLeft);
        }
        assert_eq!(b.x, 0);
        let x = b.x;
        b.input(Input::WheelLeft);
        assert_eq!(b.x, x);
        for _ in 0..20 {
            b.input(Input::WheelRight);
        }
        assert!(i32::from(b.x) < COLS as i32);
        let x = b.x;
        b.input(Input::WheelRight);
        assert_eq!(b.x, x);
    }

    #[test]
    fn gravity_waits_for_interval_then_drops_one_cell() {
        let mut b = Blocks::new(0x1234_5678);
        let y0 = b.y;
        b.tick(400);
        b.tick(299);
        assert_eq!(b.y, y0);
        b.tick(1);
        assert_eq!(b.y, y0 + 1);
    }

    #[test]
    fn draws_into_framebuffer() {
        let mut fb = panel_pixels();
        let shown = [0u8; PIXELS];
        let b = Blocks::new(1);
        let dirty = {
            let mut c = Canvas::new(&mut fb, &shown).unwrap();
            b.draw(&mut c, 0);
            c.finish()
        };
        assert!(!dirty.is_empty());
        assert!(fb.iter().any(|&p| p != 0));
        assert_eq!(fb.len(), WIDTH * crate::HEIGHT);
    }

    #[test]
    fn clears_a_line_and_tallies() {
        let mut b = Blocks::new(0x1234_5678);
        b.board = [0; COLS * ROWS];
        for c in 0..COLS {
            if !(3..=6).contains(&c) {
                b.board[(ROWS - 1) * COLS + c] = 1;
            }
        }
        b.piece = 0;
        b.rot = 0;
        b.x = 3;
        b.y = (ROWS - 2) as i16;
        b.acc = 0;
        b.tick(400);
        b.tick(700);
        assert_eq!((b.tally, b.lines), (100, 1));
        for c in 0..COLS {
            assert_eq!(b.board[(ROWS - 1) * COLS + c], 0);
        }
        assert!(!b.over);
    }

    #[test]
    fn spawn_collision_ends_session() {
        let mut b = Blocks::new(0x1234_5678);
        for r in 0..4 {
            for c in 3..=6 {
                b.board[r * COLS + c] = 1;
            }
        }
        b.piece = 0;
        b.rot = 0;
        b.x = 3;
        b.y = 18;
        b.acc = 0;
        b.tick(400);
        b.tick(700);
        assert!(b.over);
        let tally = b.tally;
        b.input(Input::WheelLeft);
        assert!(b.over);
        assert_eq!(b.tally, tally);
    }

    /// Each rotation is the previous one turned clockwise inside the piece's box (3x3, the long
    /// piece 4x4, the square unchanged), and every shape has four cells.
    #[test]
    fn rotations_turn_about_the_box_centre() {
        fn turn(m: u16, n: usize) -> u16 {
            let mut out = 0;
            for r in 0..4 {
                for c in 0..4 {
                    if m & (1 << (r * 4 + c)) != 0 {
                        out |= 1 << (c * 4 + (n - 1 - r));
                    }
                }
            }
            out
        }
        for (i, rots) in SHAPES.iter().enumerate() {
            let n = match i {
                0 => 4,
                1 => 2,
                _ => 3,
            };
            for k in 0..4 {
                assert_eq!(rots[k].count_ones(), 4);
                let want = if i == 1 { rots[k] } else { turn(rots[k], n) };
                assert_eq!(rots[(k + 1) % 4], want, "shape {i} rotation {k}");
            }
        }
    }

    #[test]
    fn rotation_keeps_piece_legal() {
        let mut b = Blocks::new(3);
        let rot0 = b.rot;
        b.input(Input::ShortPress);
        assert_ne!(b.rot, rot0);
        assert!(!b.collide_at(i32::from(b.x), i32::from(b.y), b.rot));
    }
}
