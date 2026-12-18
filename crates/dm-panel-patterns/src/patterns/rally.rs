//! Two paddles and a bouncing ball.
//!
//! Wheel detents move the left paddle in whole steps; the right paddle tracks the ball. A point
//! is tallied when the ball crosses an end line; the first side to five wins the session.

use crate::Input;
use crate::frames::{CYAN, Canvas, GREY, ORANGE, WHITE};
use crate::patterns::Rng;

const STEP_MS: u32 = 33;
const WIN: u32 = 5;
const PADDLE_STEP: i32 = 10;
const PADDLE_H: i32 = 36;
const PADDLE_MIN: i32 = 76;
const PADDLE_MAX: i32 = 212 - PADDLE_H;
const BALL: i32 = 8;

/// The paddle-and-ball pattern.
pub struct Rally {
    rng: Rng,
    paddle_y: i16,
    auto_y: i16,
    ball_x: i16,
    ball_y: i16,
    vx: i16,
    vy: i16,
    tally: u32,
    auto_tally: u32,
    acc: u32,
    over: bool,
}

impl Rally {
    /// Starts a fresh session.
    #[must_use]
    pub fn new(seed: u32) -> Self {
        let mut rng = Rng::new(seed);
        let r = rng.next_u32();
        let mut s = Self {
            rng,
            paddle_y: 126,
            auto_y: 126,
            ball_x: 144,
            ball_y: 140,
            vx: 4,
            vy: 2,
            tally: 0,
            auto_tally: 0,
            acc: 0,
            over: false,
        };
        s.serve(if r & 1 != 0 { 4 } else { -4 });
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

    /// Draws the court and ball over the current canvas contents.
    pub fn draw(&self, canvas: &mut Canvas, _best: u32) {
        canvas.draw_uint_center(78, 20, 4, WHITE, self.tally);
        canvas.draw_uint_center(218, 20, 4, WHITE, self.auto_tally);
        canvas.fill_rect(24, 58, 248, 1, GREY);
        canvas.rect_outline(24, 72, 248, 144, GREY);
        let mut y = PADDLE_MIN + 6;
        while y <= 212 - 16 {
            canvas.fill_rect(147, y, 2, 8, GREY);
            y += 16;
        }
        canvas.fill_rect(36, i32::from(self.paddle_y), 10, PADDLE_H, CYAN);
        canvas.fill_rect(252, i32::from(self.auto_y), 10, PADDLE_H, ORANGE);
        canvas.fill_rect(
            i32::from(self.ball_x),
            i32::from(self.ball_y),
            BALL,
            BALL,
            WHITE,
        );
    }

    fn serve(&mut self, vx: i32) {
        self.ball_x = 144;
        self.ball_y = 140;
        self.vx = vx as i16;
        self.vy = if self.rng.next_u32() & 1 != 0 { 2 } else { -2 };
    }

    fn move_paddle(&mut self, dy: i32) {
        let ny = (i32::from(self.paddle_y) + dy).clamp(PADDLE_MIN, PADDLE_MAX);
        self.paddle_y = ny as i16;
    }

    fn bounce_off_paddle(&mut self, paddle_y: i16) {
        let rel = i32::from(self.ball_y) + 4 - (i32::from(paddle_y) + PADDLE_H / 2);
        if rel < -9 {
            self.vy = -4;
        } else if rel > 9 {
            self.vy = 4;
        } else if self.vy == 0 {
            self.vy = if rel < 0 { -2 } else { 2 };
        }
    }

    fn step(&mut self) {
        let target = (i32::from(self.ball_y) + 4 - PADDLE_H / 2).clamp(PADDLE_MIN, PADDLE_MAX);
        if target > i32::from(self.auto_y) {
            self.auto_y += 2;
        } else if target < i32::from(self.auto_y) {
            self.auto_y -= 2;
        }
        self.ball_x += self.vx;
        self.ball_y += self.vy;
        if i32::from(self.ball_y) <= PADDLE_MIN {
            self.ball_y = PADDLE_MIN as i16;
            self.vy = -self.vy;
        }
        if i32::from(self.ball_y) >= 212 - BALL {
            self.ball_y = (212 - BALL) as i16;
            self.vy = -self.vy;
        }
        if i32::from(self.vx) < 0
            && i32::from(self.ball_x) <= 36 + 10
            && i32::from(self.ball_x) + BALL >= 36
            && i32::from(self.ball_y) + BALL > i32::from(self.paddle_y)
            && i32::from(self.ball_y) < i32::from(self.paddle_y) + PADDLE_H
        {
            self.ball_x = 36 + 10;
            self.vx = 4;
            self.bounce_off_paddle(self.paddle_y);
        }
        if i32::from(self.vx) > 0
            && i32::from(self.ball_x) + BALL >= 252
            && i32::from(self.ball_x) <= 252 + 10
            && i32::from(self.ball_y) + BALL > i32::from(self.auto_y)
            && i32::from(self.ball_y) < i32::from(self.auto_y) + PADDLE_H
        {
            self.ball_x = (252 - BALL) as i16;
            self.vx = -4;
            self.bounce_off_paddle(self.auto_y);
        }
        if i32::from(self.ball_x) + BALL <= 24 {
            self.auto_tally += 1;
            if self.auto_tally >= WIN {
                self.over = true;
                return;
            }
            self.serve(-4);
        } else if i32::from(self.ball_x) >= 24 + 248 {
            self.tally += 1;
            if self.tally >= WIN {
                self.over = true;
                return;
            }
            self.serve(4);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Input;
    use crate::frames::PIXELS;

    #[test]
    fn wheel_moves_paddle_in_steps_and_clamps() {
        let mut r = Rally::new(1);
        assert_eq!(r.paddle_y, 126);
        r.input(Input::WheelLeft);
        assert_eq!(r.paddle_y, 116);
        r.input(Input::WheelRight);
        assert_eq!(r.paddle_y, 126);
        for _ in 0..20 {
            r.input(Input::WheelLeft);
        }
        assert_eq!(r.paddle_y, 76);
        for _ in 0..20 {
            r.input(Input::WheelRight);
        }
        assert_eq!(r.paddle_y, 176);
        r.input(Input::ShortPress);
        assert_eq!(r.paddle_y, 176);
    }

    #[test]
    fn ball_bounces_off_walls_and_paddles() {
        let mut r = Rally::new(1);
        r.ball_x = 140;
        r.ball_y = 77;
        r.vx = 0;
        r.vy = -2;
        r.acc = 0;
        r.tick(STEP_MS);
        assert_eq!((r.ball_y, r.vy), (76, 2));

        let mut p = Rally::new(1);
        p.paddle_y = 126;
        p.ball_x = 40;
        p.ball_y = 140;
        p.vx = -4;
        p.vy = 0;
        p.tick(STEP_MS);
        assert_eq!((p.ball_x, p.vx), (46, 4));

        let mut c = Rally::new(1);
        c.auto_y = 126;
        c.ball_x = 244;
        c.ball_y = 140;
        c.vx = 4;
        c.vy = 0;
        c.tick(STEP_MS);
        assert_eq!((c.ball_x, c.vx), (244, -4));
    }

    #[test]
    fn tallies_points_and_ends_at_five() {
        let mut r = Rally::new(1);
        r.ball_x = -3;
        r.ball_y = 140;
        r.vx = -4;
        r.vy = 0;
        r.tick(STEP_MS);
        assert_eq!((r.auto_tally, r.tally, r.ball_x, r.vx), (1, 0, 144, -4));

        let mut s = Rally::new(1);
        s.tally = 4;
        s.ball_x = 270;
        s.ball_y = 140;
        s.vx = 4;
        s.vy = 0;
        s.tick(STEP_MS);
        assert_eq!(s.tally, 5);
        assert!(s.over);
        let tally = s.tally;
        s.input(Input::WheelLeft);
        assert_eq!(s.tally, tally);
    }

    #[test]
    fn draws_into_framebuffer() {
        let mut fb = [0u8; PIXELS];
        let shown = [0u8; PIXELS];
        let r = Rally::new(1);
        let dirty = {
            let mut c = Canvas::new(&mut fb, &shown).unwrap();
            r.draw(&mut c, 0);
            c.finish()
        };
        assert!(fb.iter().any(|&p| p != 0));
        assert!(!dirty.is_empty());
    }
}
