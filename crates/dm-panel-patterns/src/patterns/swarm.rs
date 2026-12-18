//! Descending formation of targets.
//!
//! Wheel detents move the cannon in whole steps; a short press fires a projectile while none
//! is in flight. The formation marches sideways, drops one row and reverses at the edges.
//! Clearing every target or letting the formation reach the cannon ends the session.

use crate::Input;
use crate::frames::{CYAN, Canvas, GREEN, GREY, MAGENTA, RED, WHITE, YELLOW};
use crate::strings;

const COLS: usize = 6;
const ROWS: usize = 5;
const COUNT: usize = COLS * ROWS;
const TILE_W: i32 = 16;
const TILE_H: i32 = 10;
const SPACING_X: i32 = 32;
const SPACING_Y: i32 = 20;
const GRID_MIN: i32 = 24;
const GRID_MAX: i32 = crate::WIDTH as i32 - 24 - ((COLS as i32 - 1) * SPACING_X + TILE_W);
const TILE_STEP_MS: u32 = 400;
const TILE_STEP_MS_MIN: u32 = 100;
const TILE_DX: i32 = 6;
const TILE_DY: i32 = 10;
const FRAME_MS: u32 = 33;
const CANNON_W: i32 = 24;
const CANNON_Y: i32 = 200;
const CANNON_STEP: i32 = 8;
const SPARK_W: i32 = 4;
const SPARK_H: i32 = 8;
const SPARK_DY: i32 = 8;
const TOP: i32 = 40;
const ROW_COLORS: [u8; ROWS] = [MAGENTA, RED, YELLOW, GREEN, CYAN];

/// The formation-and-cannon pattern.
pub struct Swarm {
    alive: [bool; COUNT],
    remaining: usize,
    grid_x: i16,
    grid_y: i16,
    dir: i8,
    cannon_x: i16,
    spark_x: i16,
    spark_y: i16,
    spark_active: bool,
    tally: u32,
    frame_acc: u32,
    tile_acc: u32,
    over: bool,
}

impl Swarm {
    /// Starts a fresh session.
    #[must_use]
    pub fn new(_seed: u32) -> Self {
        Self {
            alive: [true; COUNT],
            remaining: COUNT,
            grid_x: 60,
            grid_y: 46,
            dir: 1,
            cannon_x: ((crate::WIDTH as i32 - CANNON_W) / 2) as i16,
            spark_x: 0,
            spark_y: 0,
            spark_active: false,
            tally: 0,
            frame_acc: 0,
            tile_acc: 0,
            over: false,
        }
    }

    /// Current tally.
    #[must_use]
    pub const fn tally(&self) -> u32 {
        self.tally
    }

    /// Targets still standing.
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.remaining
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
            Input::WheelLeft => self.move_cannon(-CANNON_STEP),
            Input::WheelRight => self.move_cannon(CANNON_STEP),
            Input::ShortPress => self.fire(),
            Input::Tick(_) => {}
        }
    }

    /// Advances time by `dt_ms`.
    pub fn tick(&mut self, dt_ms: u32) {
        if self.over {
            return;
        }
        let dt = dt_ms.min(500);
        self.frame_acc += dt;
        while self.frame_acc >= FRAME_MS && !self.over {
            self.frame_acc -= FRAME_MS;
            self.step_frame();
        }
        if self.over {
            return;
        }
        self.tile_acc += dt;
        while self.tile_acc >= self.march_ms() && !self.over {
            self.tile_acc -= self.march_ms();
            self.move_formation();
        }
    }

    /// Draws the formation and cannon over the current canvas contents.
    pub fn draw(&self, canvas: &mut Canvas, _best: u32) {
        canvas.draw_encoded_u32((32, 18), 2, WHITE, &strings::TXT_10, self.tally);
        canvas.fill_rect(24, TOP - 2, crate::WIDTH as i32 - 48, 1, GREY);
        for (r, &color) in ROW_COLORS.iter().enumerate() {
            for c in 0..COLS {
                if self.alive[r * COLS + c] {
                    let x = i32::from(self.grid_x) + c as i32 * SPACING_X;
                    let y = i32::from(self.grid_y) + r as i32 * SPACING_Y;
                    draw_tile(canvas, x, y, color);
                }
            }
        }
        let cx = i32::from(self.cannon_x);
        canvas.fill_rect(cx, CANNON_Y, CANNON_W, 8, CYAN);
        canvas.fill_rect(cx + 10, CANNON_Y - 6, 4, 6, CYAN);
        if self.spark_active {
            canvas.fill_rect(
                i32::from(self.spark_x),
                i32::from(self.spark_y),
                SPARK_W,
                SPARK_H,
                WHITE,
            );
        }
    }

    /// The formation's march interval: [`TILE_STEP_MS`] at full strength, faster as it thins out.
    fn march_ms(&self) -> u32 {
        TILE_STEP_MS_MIN + (TILE_STEP_MS - TILE_STEP_MS_MIN) * self.remaining as u32 / COUNT as u32
    }

    fn move_cannon(&mut self, dx: i32) {
        let nx = (i32::from(self.cannon_x) + dx).clamp(24, crate::WIDTH as i32 - 24 - CANNON_W);
        self.cannon_x = nx as i16;
    }

    fn fire(&mut self) {
        if self.spark_active {
            return;
        }
        self.spark_active = true;
        self.spark_x = (i32::from(self.cannon_x) + CANNON_W / 2 - SPARK_W / 2) as i16;
        self.spark_y = (CANNON_Y - 12) as i16;
    }

    fn step_frame(&mut self) {
        if !self.spark_active {
            return;
        }
        self.spark_y -= SPARK_DY as i16;
        if i32::from(self.spark_y) + SPARK_H < TOP {
            self.spark_active = false;
            return;
        }
        let bx = i32::from(self.spark_x);
        let by = i32::from(self.spark_y);
        for r in 0..ROWS {
            for c in 0..COLS {
                let idx = r * COLS + c;
                if !self.alive[idx] {
                    continue;
                }
                let ax = i32::from(self.grid_x) + c as i32 * SPACING_X;
                let ay = i32::from(self.grid_y) + r as i32 * SPACING_Y;
                if bx < ax + TILE_W && bx + SPARK_W > ax && by < ay + TILE_H && by + SPARK_H > ay {
                    self.alive[idx] = false;
                    self.remaining -= 1;
                    self.tally += 10;
                    self.spark_active = false;
                    if self.remaining == 0 {
                        self.over = true;
                    }
                    return;
                }
            }
        }
    }

    fn move_formation(&mut self) {
        let nx = i32::from(self.grid_x) + i32::from(self.dir) * TILE_DX;
        if (GRID_MIN..=GRID_MAX).contains(&nx) {
            self.grid_x = nx as i16;
        } else {
            self.dir = -self.dir;
            self.grid_y += TILE_DY as i16;
            if i32::from(self.grid_y) + (ROWS as i32 - 1) * SPACING_Y + TILE_H >= CANNON_Y - 8 {
                self.over = true;
            }
        }
    }
}

fn draw_tile(canvas: &mut Canvas, x: i32, y: i32, color: u8) {
    canvas.fill_rect(x + 4, y, 8, 2, color);
    canvas.fill_rect(x + 2, y + 2, 12, 4, color);
    canvas.fill_rect(x, y + 6, 16, 2, color);
    canvas.fill_rect(x + 2, y + 8, 4, 2, color);
    canvas.fill_rect(x + 10, y + 8, 4, 2, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::PIXELS;

    #[test]
    fn cannon_moves_and_clamps() {
        let mut s = Swarm::new(1);
        let x0 = s.cannon_x;
        s.input(Input::WheelLeft);
        assert_eq!(s.cannon_x, x0 - CANNON_STEP as i16);
        s.input(Input::WheelRight);
        assert_eq!(s.cannon_x, x0);
        for _ in 0..60 {
            s.input(Input::WheelLeft);
        }
        assert_eq!(s.cannon_x, 24);
        for _ in 0..60 {
            s.input(Input::WheelRight);
        }
        assert_eq!(s.cannon_x, (crate::WIDTH as i32 - 24 - CANNON_W) as i16);
    }

    #[test]
    fn fire_sends_one_spark_upward() {
        let mut s = Swarm::new(1);
        assert!(!s.spark_active);
        s.input(Input::ShortPress);
        assert!(s.spark_active);
        let y0 = s.spark_y;
        s.input(Input::ShortPress);
        s.tick(FRAME_MS);
        assert_eq!(s.spark_y, y0 - SPARK_DY as i16);
        assert!(s.spark_active);
    }

    #[test]
    fn spark_destroys_target_and_tallies() {
        let mut s = Swarm::new(1);
        let idx = 0;
        let ax = i32::from(s.grid_x);
        let ay = i32::from(s.grid_y);
        s.spark_active = true;
        s.spark_x = (ax + 4) as i16;
        s.spark_y = (ay + TILE_H + SPARK_DY - 1) as i16;
        s.frame_acc = 0;
        s.tick(FRAME_MS);
        assert!(!s.alive[idx]);
        assert_eq!(s.tally, 10);
        assert_eq!(s.remaining, COUNT - 1);
        assert!(!s.spark_active);
    }

    #[test]
    fn clearing_all_targets_ends_session() {
        let mut s = Swarm::new(1);
        s.alive = [false; COUNT];
        s.alive[0] = true;
        s.remaining = 1;
        let ax = i32::from(s.grid_x);
        let ay = i32::from(s.grid_y);
        s.spark_active = true;
        s.spark_x = (ax + 4) as i16;
        s.spark_y = (ay + TILE_H + SPARK_DY - 1) as i16;
        s.tick(FRAME_MS);
        assert!(s.over);
        assert_eq!(s.tally, 10);
    }

    #[test]
    fn formation_marches_and_descends_at_edges() {
        let mut s = Swarm::new(1);
        let x0 = s.grid_x;
        s.tile_acc = 0;
        s.tick(TILE_STEP_MS);
        assert_eq!(s.grid_x, x0 + TILE_DX as i16);
        s.grid_x = GRID_MAX as i16;
        let y0 = s.grid_y;
        s.tile_acc = 0;
        s.tick(TILE_STEP_MS);
        assert_eq!(s.dir, -1);
        assert_eq!(s.grid_y, y0 + TILE_DY as i16);
        assert_eq!(s.grid_x, GRID_MAX as i16);
    }

    #[test]
    fn formation_speeds_up_as_it_thins_out() {
        let mut s = Swarm::new(1);
        assert_eq!(s.march_ms(), TILE_STEP_MS);
        s.remaining = 1;
        assert!(s.march_ms() < TILE_STEP_MS / 3);
        assert!(s.march_ms() >= TILE_STEP_MS_MIN);
    }

    #[test]
    fn formation_reaching_cannon_ends_session() {
        let mut s = Swarm::new(1);
        s.grid_y = (CANNON_Y - 8 - (ROWS as i32 - 1) * SPACING_Y - TILE_H) as i16;
        s.grid_x = GRID_MAX as i16;
        s.dir = 1;
        s.tile_acc = 0;
        s.tick(TILE_STEP_MS);
        assert!(s.over);
    }

    #[test]
    fn draws_into_framebuffer() {
        let mut fb = [0u8; PIXELS];
        let shown = [0u8; PIXELS];
        let s = Swarm::new(1);
        let dirty = {
            let mut c = Canvas::new(&mut fb, &shown).unwrap();
            s.draw(&mut c, 0);
            c.finish()
        };
        assert!(fb.iter().any(|&p| p != 0));
        assert!(!dirty.is_empty());
    }
}
