//! Brick wall and a paddle.
//!
//! Wheel detents move the paddle in whole steps. The ball bounces off the walls, the paddle and
//! a grid of bricks; clearing all bricks ends the session with a win, while letting the ball
//! fall past the paddle costs one of three spares.

use crate::Input;
use crate::frames::{CYAN, Canvas, GREEN, GREY, ORANGE, RED, WHITE, YELLOW};
use crate::patterns::Rng;
use crate::strings;

const STEP_MS: u32 = 33;
/* The field and the tally line stay inside the rounded cut-out of the largest calibrated
 * corner radius (`frames::SAFE_RADIUS`); only the ball falling out past the paddle leaves it. */
const HUD_X: i32 = 32;
const HUD_Y: i32 = 18;
const LEFT: i32 = 24;
const RIGHT: i32 = 272;
const TOP: i32 = 40;
const BOTTOM: i32 = 236;
/// The side walls end at the paddle: below it the ball is lost anyway.
const WALL_BOTTOM: i32 = PADDLE_Y + PADDLE_H;
const PADDLE_W: i32 = 44;
const PADDLE_H: i32 = 8;
const PADDLE_Y: i32 = 200;
const PADDLE_STEP: i32 = 10;
const BALL: i32 = 6;
const SPARES: u32 = 3;
const BRICK_COLS: usize = 8;
const BRICK_ROWS: usize = 5;
const BRICK_COUNT: usize = BRICK_COLS * BRICK_ROWS;
const BRICK_W: i32 = 27;
const BRICK_H: i32 = 10;
const BRICK_STEP_X: i32 = 31;
const BRICK_STEP_Y: i32 = 14;
const BRICK_X: i32 = 26;
const BRICK_Y: i32 = 52;
const ROW_COLORS: [u8; BRICK_ROWS] = [RED, ORANGE, YELLOW, GREEN, CYAN];

/// The brick-wall pattern.
pub struct Bricks {
    rng: Rng,
    cells: [bool; BRICK_COUNT],
    paddle_x: i16,
    ball_x: i16,
    ball_y: i16,
    vx: i16,
    vy: i16,
    tally: u32,
    spares: u32,
    acc: u32,
    over: bool,
}

impl Bricks {
    /// Starts a fresh session.
    #[must_use]
    pub fn new(seed: u32) -> Self {
        let rng = Rng::new(seed);
        let mut s = Self {
            rng,
            cells: [true; BRICK_COUNT],
            paddle_x: ((crate::WIDTH as i32 - PADDLE_W) / 2) as i16,
            ball_x: 0,
            ball_y: 0,
            vx: 0,
            vy: 0,
            tally: 0,
            spares: SPARES,
            acc: 0,
            over: false,
        };
        s.serve();
        s
    }

    /// Current tally.
    #[must_use]
    pub const fn tally(&self) -> u32 {
        self.tally
    }

    /// Spares left.
    #[must_use]
    pub const fn spares(&self) -> u32 {
        self.spares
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
            Input::WheelLeft => self.move_paddle(-PADDLE_STEP),
            Input::WheelRight => self.move_paddle(PADDLE_STEP),
            Input::ShortPress | Input::Tick(_) => {}
        }
    }

    /// Advances time by `dt_ms`.
    pub fn tick(&mut self, dt_ms: u32) {
        if self.over {
            return;
        }
        self.acc += dt_ms.min(500);
        while self.acc >= STEP_MS && !self.over {
            self.acc -= STEP_MS;
            self.step();
        }
    }

    /// Draws the wall, paddle and ball over the current canvas contents.
    pub fn draw(&self, canvas: &mut Canvas, _best: u32) {
        canvas.draw_encoded_u32((HUD_X, HUD_Y), 2, WHITE, &strings::TXT_10, self.tally);
        canvas.draw_encoded_u32_right(
            crate::WIDTH as i32 - HUD_X,
            HUD_Y,
            2,
            WHITE,
            &strings::TXT_17,
            self.spares,
        );
        canvas.fill_rect(LEFT - 1, TOP - 2, RIGHT - LEFT + 2, 1, GREY);
        canvas.fill_rect(LEFT - 1, TOP - 2, 1, WALL_BOTTOM - (TOP - 2), GREY);
        canvas.fill_rect(RIGHT, TOP - 2, 1, WALL_BOTTOM - (TOP - 2), GREY);
        for (r, &color) in ROW_COLORS.iter().enumerate() {
            for c in 0..BRICK_COLS {
                if self.cells[r * BRICK_COLS + c] {
                    canvas.fill_rect(
                        BRICK_X + c as i32 * BRICK_STEP_X,
                        BRICK_Y + r as i32 * BRICK_STEP_Y,
                        BRICK_W,
                        BRICK_H,
                        color,
                    );
                }
            }
        }
        canvas.fill_rect(i32::from(self.paddle_x), PADDLE_Y, PADDLE_W, PADDLE_H, CYAN);
        canvas.fill_rect(
            i32::from(self.ball_x),
            i32::from(self.ball_y),
            BALL,
            BALL,
            WHITE,
        );
    }

    fn move_paddle(&mut self, dx: i32) {
        let nx = (i32::from(self.paddle_x) + dx).clamp(LEFT, RIGHT - PADDLE_W);
        self.paddle_x = nx as i16;
    }

    fn serve(&mut self) {
        self.ball_x = ((crate::WIDTH as i32 - BALL) / 2) as i16;
        self.ball_y = 160;
        self.vx = if self.rng.next_u32() & 1 != 0 { 3 } else { -3 };
        self.vy = -3;
    }

    fn hit_brick(&mut self) -> bool {
        let bx0 = i32::from(self.ball_x);
        let by0 = i32::from(self.ball_y);
        for r in 0..BRICK_ROWS {
            for c in 0..BRICK_COLS {
                let idx = r * BRICK_COLS + c;
                if !self.cells[idx] {
                    continue;
                }
                let x = BRICK_X + c as i32 * BRICK_STEP_X;
                let y = BRICK_Y + r as i32 * BRICK_STEP_Y;
                if bx0 < x + BRICK_W && bx0 + BALL > x && by0 < y + BRICK_H && by0 + BALL > y {
                    self.cells[idx] = false;
                    self.tally += 10;
                    if !self.cells.contains(&true) {
                        self.over = true;
                    }
                    return true;
                }
            }
        }
        false
    }

    fn step(&mut self) {
        self.ball_x += self.vx;
        if i32::from(self.ball_x) < LEFT {
            self.ball_x = LEFT as i16;
            self.vx = self.vx.abs();
        }
        if i32::from(self.ball_x) + BALL > RIGHT {
            self.ball_x = (RIGHT - BALL) as i16;
            self.vx = -self.vx.abs();
        }
        if self.hit_brick() {
            self.vx = -self.vx;
            if self.over {
                return;
            }
        }
        self.ball_y += self.vy;
        if i32::from(self.ball_y) < TOP {
            self.ball_y = TOP as i16;
            self.vy = self.vy.abs();
        }
        if self.hit_brick() {
            self.vy = -self.vy;
            if self.over {
                return;
            }
        }
        if i32::from(self.vy) > 0
            && i32::from(self.ball_y) + BALL >= PADDLE_Y
            && i32::from(self.ball_y) <= PADDLE_Y + PADDLE_H
            && i32::from(self.ball_x) + BALL > i32::from(self.paddle_x)
            && i32::from(self.ball_x) < i32::from(self.paddle_x) + PADDLE_W
        {
            self.ball_y = (PADDLE_Y - BALL) as i16;
            self.vy = -self.vy.abs();
            let center = i32::from(self.paddle_x) + PADDLE_W / 2;
            let rel = i32::from(self.ball_x) + BALL / 2 - center;
            if rel < -14 {
                self.vx = -4;
            } else if rel > 14 {
                self.vx = 4;
            } else if self.vx == 0 {
                self.vx = if rel < 0 { -3 } else { 3 };
            }
        }
        if i32::from(self.ball_y) >= BOTTOM {
            self.spares -= 1;
            if self.spares == 0 {
                self.over = true;
            } else {
                self.serve();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::PIXELS;

    #[test]
    fn paddle_moves_in_steps_and_clamps() {
        let mut b = Bricks::new(1);
        let x0 = b.paddle_x;
        b.input(Input::WheelLeft);
        assert_eq!(b.paddle_x, x0 - 10);
        b.input(Input::WheelRight);
        assert_eq!(b.paddle_x, x0);
        for _ in 0..40 {
            b.input(Input::WheelLeft);
        }
        assert_eq!(b.paddle_x, LEFT as i16);
        for _ in 0..40 {
            b.input(Input::WheelRight);
        }
        assert_eq!(b.paddle_x, (RIGHT - PADDLE_W) as i16);
    }

    #[test]
    fn ball_bounces_off_walls_and_paddle() {
        let mut b = Bricks::new(1);
        b.cells = [false; BRICK_COUNT];
        b.ball_x = LEFT as i16;
        b.ball_y = 150;
        b.vx = -3;
        b.vy = 0;
        b.acc = 0;
        b.tick(STEP_MS);
        assert_eq!((b.ball_x, b.vx), (LEFT as i16, 3));

        let mut p = Bricks::new(1);
        p.cells = [false; BRICK_COUNT];
        p.paddle_x = 100;
        p.ball_x = 110;
        p.ball_y = PADDLE_Y as i16 - BALL as i16;
        p.vx = 0;
        p.vy = 3;
        p.tick(STEP_MS);
        assert_eq!(p.vy, -3);
        assert_eq!(p.ball_y, (PADDLE_Y - BALL) as i16);
    }

    #[test]
    fn hitting_a_brick_tallies_and_removes_it() {
        let mut b = Bricks::new(1);
        b.ball_x = (BRICK_X + BRICK_STEP_X) as i16;
        b.ball_y = BRICK_Y as i16;
        b.vx = 1;
        b.vy = -3;
        b.tick(STEP_MS);
        assert_eq!(b.tally, 10);
        assert!(!b.cells[1]);
        assert!(!b.over);
    }

    #[test]
    fn clearing_all_bricks_ends_session() {
        let mut b = Bricks::new(1);
        b.cells = [false; BRICK_COUNT];
        b.cells[0] = true;
        b.ball_x = BRICK_X as i16;
        b.ball_y = BRICK_Y as i16;
        b.vx = 3;
        b.vy = 0;
        b.tick(STEP_MS);
        assert_eq!(b.tally, 10);
        assert!(b.over);
    }

    #[test]
    fn losses_cost_spares_and_fourth_miss_ends() {
        let mut b = Bricks::new(1);
        assert_eq!(b.spares, SPARES);
        b.cells = [false; BRICK_COUNT];
        for expected in (1..SPARES).rev() {
            b.ball_x = 145;
            b.ball_y = (BOTTOM - 1) as i16;
            b.vx = 0;
            b.vy = 3;
            b.acc = 0;
            b.tick(STEP_MS);
            assert_eq!(b.spares, expected);
            assert!(!b.over);
        }
        b.ball_x = 145;
        b.ball_y = (BOTTOM - 1) as i16;
        b.vx = 0;
        b.vy = 3;
        b.acc = 0;
        b.tick(STEP_MS);
        assert_eq!(b.spares, 0);
        assert!(b.over);
    }

    #[test]
    fn draws_into_framebuffer() {
        let mut fb = [0u8; PIXELS];
        let shown = [0u8; PIXELS];
        let b = Bricks::new(1);
        let dirty = {
            let mut c = Canvas::new(&mut fb, &shown).unwrap();
            b.draw(&mut c, 0);
            c.finish()
        };
        assert!(fb.iter().any(|&p| p != 0));
        assert!(!dirty.is_empty());
    }
}
