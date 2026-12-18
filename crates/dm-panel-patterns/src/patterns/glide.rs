//! Side-scrolling gap runner.
//!
//! The craft hovers until the first short press; from then on a short press lifts it upward and
//! gravity otherwise pulls it down. Pairs of vertical
//! columns scroll left with a gap; passing a column tallies a point. Touching a column, the
//! ceiling or the ground ends the session.

use crate::Input;
use crate::frames::{Canvas, GREEN, GREY, ORANGE, WHITE, YELLOW};
use crate::patterns::Rng;

const FRAME_MS: u32 = 33;
const SCALE: i32 = 256;
const BIRD_X: i32 = 56;
const BIRD_W: i32 = 14;
const BIRD_H: i32 = 10;
const START_Y: i32 = 110 * SCALE;
const GRAVITY_Q8: i32 = 36;
const LIFT_Q8: i32 = -560;
const VMAX_Q8: i32 = 600;
const TOP: i32 = 8;
const GROUND_Y: i32 = 220;
const PIPES: usize = 4;
const PIPE_W: i32 = 24;
const PIPE_SPACING: i32 = 150;
const PIPE_SPEED: i32 = 2;
const GAP_H: i32 = 72;
const GAP_MIN: i32 = 24;
const GAP_MAX: i32 = GROUND_Y - 24 - GAP_H;

#[derive(Clone, Copy, Debug)]
struct Pipe {
    x: i16,
    gap_y: i16,
    tallied: bool,
}

/// The gap-runner pattern.
pub struct Glide {
    rng: Rng,
    pipes: [Pipe; PIPES],
    y: i32,
    vy: i32,
    tally: u32,
    acc: u32,
    started: bool,
    over: bool,
}

impl Glide {
    /// Starts a fresh session.
    #[must_use]
    pub fn new(seed: u32) -> Self {
        let mut rng = Rng::new(seed);
        let mut pipes = [Pipe {
            x: 0,
            gap_y: 0,
            tallied: false,
        }; PIPES];
        for (i, p) in pipes.iter_mut().enumerate() {
            p.x = (180 + i as i32 * PIPE_SPACING) as i16;
            p.gap_y = gap_y(&mut rng);
        }
        Self {
            rng,
            pipes,
            y: START_Y,
            vy: 0,
            tally: 0,
            acc: 0,
            started: false,
            over: false,
        }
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
            Input::ShortPress => {
                self.started = true;
                self.vy = LIFT_Q8;
            }
            Input::WheelLeft | Input::WheelRight | Input::Tick(_) => {}
        }
    }

    /// Advances time by `dt_ms`.
    pub fn tick(&mut self, dt_ms: u32) {
        if self.over || !self.started {
            return;
        }
        self.acc += dt_ms.min(500);
        while self.acc >= FRAME_MS && !self.over {
            self.acc -= FRAME_MS;
            self.step();
        }
    }

    /// Draws the columns, ground and craft over the current canvas contents.
    pub fn draw(&self, canvas: &mut Canvas, _best: u32) {
        canvas.fill_rect(
            0,
            GROUND_Y,
            crate::WIDTH as i32,
            crate::HEIGHT as i32 - GROUND_Y,
            GREY,
        );
        for p in &self.pipes {
            let px = i32::from(p.x);
            if px + PIPE_W < 0 || px > crate::WIDTH as i32 {
                continue;
            }
            let gy = i32::from(p.gap_y);
            canvas.fill_rect(px, 0, PIPE_W, gy, GREEN);
            canvas.fill_rect(px, gy + GAP_H, PIPE_W, GROUND_Y - (gy + GAP_H), GREEN);
        }
        let py = (self.y / SCALE).max(0);
        canvas.fill_rect(BIRD_X, py, BIRD_W, BIRD_H, YELLOW);
        canvas.fill_rect(BIRD_X + 9, py + 2, 2, 2, WHITE);
        canvas.fill_rect(BIRD_X + BIRD_W, py + 4, 3, 3, ORANGE);
        canvas.draw_uint_center(crate::WIDTH as i32 / 2, 8, 3, WHITE, self.tally);
    }

    fn step(&mut self) {
        self.vy = (self.vy + GRAVITY_Q8).clamp(-VMAX_Q8, VMAX_Q8);
        self.y += self.vy;
        for i in 0..PIPES {
            let mut p = self.pipes[i];
            let old_x = i32::from(p.x);
            p.x -= PIPE_SPEED as i16;
            if !p.tallied && old_x + PIPE_W >= BIRD_X && i32::from(p.x) + PIPE_W < BIRD_X {
                p.tallied = true;
                self.tally += 1;
            }
            if i32::from(p.x) + PIPE_W < 0 {
                let max_x = self
                    .pipes
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .map(|(_, q)| i32::from(q.x))
                    .max()
                    .unwrap_or(0);
                p.x = (max_x + PIPE_SPACING) as i16;
                p.gap_y = gap_y(&mut self.rng);
                p.tallied = false;
            }
            self.pipes[i] = p;
        }
        let top = self.y / SCALE;
        let bottom = top + BIRD_H;
        if top < TOP || bottom > GROUND_Y {
            self.over = true;
            return;
        }
        for p in &self.pipes {
            let px = i32::from(p.x);
            if px < BIRD_X + BIRD_W && px + PIPE_W > BIRD_X {
                let gy = i32::from(p.gap_y);
                if top < gy || bottom > gy + GAP_H {
                    self.over = true;
                    return;
                }
            }
        }
    }
}

fn gap_y(rng: &mut Rng) -> i16 {
    (GAP_MIN + rng.below((GAP_MAX - GAP_MIN + 1) as u32) as i32) as i16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::PIXELS;

    #[test]
    fn gravity_pulls_down_and_lift_lifts() {
        let mut idle = Glide::new(1);
        idle.tick(10 * FRAME_MS);
        assert_eq!(
            (idle.y, idle.vy),
            (START_Y, 0),
            "hovers until the first press"
        );
        let mut plain = Glide::new(1);
        plain.started = true;
        plain.tick(FRAME_MS);
        assert!(plain.vy > 0);
        assert!(plain.y > START_Y);

        let mut lift = Glide::new(1);
        lift.input(Input::ShortPress);
        lift.tick(FRAME_MS);
        assert!(lift.vy < 0);
        assert!(lift.y < START_Y);
        assert!(lift.y < plain.y);
    }

    #[test]
    fn passing_a_column_tallies_once() {
        let mut g = Glide::new(1);
        g.started = true;
        g.y = 80 * SCALE;
        g.vy = 0;
        g.pipes[0] = Pipe {
            x: (BIRD_X - PIPE_W) as i16,
            gap_y: GAP_MIN as i16,
            tallied: false,
        };
        for p in &mut g.pipes[1..] {
            p.x = 1000;
        }
        g.tick(FRAME_MS);
        assert_eq!(g.tally, 1);
        assert!(!g.over);
        g.tick(FRAME_MS);
        assert_eq!(g.tally, 1);
    }

    #[test]
    fn column_collision_ends_session() {
        let mut g = Glide::new(1);
        g.started = true;
        g.y = 150 * SCALE;
        g.vy = 0;
        g.pipes[0] = Pipe {
            x: BIRD_X as i16,
            gap_y: GAP_MIN as i16,
            tallied: false,
        };
        g.tick(FRAME_MS);
        assert!(g.over);
    }

    #[test]
    fn ceiling_and_ground_end_session() {
        let mut g = Glide::new(1);
        g.started = true;
        g.y = GROUND_Y * SCALE;
        g.tick(FRAME_MS);
        assert!(g.over);

        let mut c = Glide::new(1);
        c.started = true;
        c.y = 0;
        c.vy = -100;
        c.tick(FRAME_MS);
        assert!(c.over);
    }

    #[test]
    fn column_recycles_to_the_right_with_a_fresh_gap() {
        let mut g = Glide::new(1);
        g.started = true;
        g.y = 100 * SCALE;
        g.pipes[0] = Pipe {
            x: -(PIPE_W as i16),
            gap_y: 40,
            tallied: false,
        };
        g.pipes[1].x = 50;
        g.pipes[2].x = 200;
        g.pipes[3].x = 350;
        g.tick(FRAME_MS);
        assert_eq!(g.pipes[0].x, 350 + PIPE_SPACING as i16);
        let gy = i32::from(g.pipes[0].gap_y);
        assert!((GAP_MIN..=GAP_MAX).contains(&gy));
        assert!(!g.pipes[0].tallied);
    }

    #[test]
    fn draws_into_framebuffer() {
        let mut fb = [0u8; PIXELS];
        let shown = [0u8; PIXELS];
        let g = Glide::new(1);
        let dirty = {
            let mut c = Canvas::new(&mut fb, &shown).unwrap();
            g.draw(&mut c, 0);
            c.finish()
        };
        assert!(fb.iter().any(|&p| p != 0));
        assert!(!dirty.is_empty());
    }
}
