//! Rotating craft against gravity with a landing pad.
//!
//! Wheel detents turn the craft in 15-degree steps; a short press fires a 200 ms thrust burn.
//! A slow, upright touch inside the pad tallies and starts the next round with the pad somewhere
//! else; any other touch of the ground faults and ends the session. Positions and velocities use
//! 1/256-pixel fixed point.

use crate::Input;
use crate::frames::{CYAN, Canvas, GREEN, GREY, ORANGE, WHITE, YELLOW};
use crate::patterns::Rng;
use crate::strings;

const FRAME_MS: u32 = 33;
const GROUND_Y: i32 = 216;
/* The flight area stays inside the rounded cut-out (`frames::SAFE_RADIUS`). */
const LEFT: i32 = 28;
const RIGHT: i32 = 268;
const CEILING: i32 = 40;
const START_Y: i32 = 44;
const LAND_TALLY: u32 = 100;
const PAD_W: i32 = 60;
const CRAFT_W: i32 = 10;
const CRAFT_H: i32 = 10;
const SCALE: i32 = 256;
const GRAVITY_Q8: i32 = 10;
const THRUST_Q8: i32 = 30;
const VMAX_Q8: i32 = 700;
const THRUST_MS: u32 = 200;
const SAFE_VX_Q8: i32 = 120;
const SAFE_VY_Q8: i32 = 200;
const ANGLES: usize = 24;

const SIN: [i32; ANGLES] = [
    0, 265, 512, 724, 887, 989, 1024, 989, 887, 724, 512, 265, 0, -265, -512, -724, -887, -989,
    -1024, -989, -887, -724, -512, -265,
];
const COS: [i32; ANGLES] = [
    1024, 989, 887, 724, 512, 265, 0, -265, -512, -724, -887, -989, -1024, -989, -887, -724, -512,
    -265, 0, 265, 512, 724, 887, 989,
];

/// The rotating-craft pattern.
pub struct Descent {
    rng: Rng,
    pad_x: i32,
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    angle: u8,
    thrust_ms: u32,
    acc: u32,
    tally: u32,
    over: bool,
}

impl Descent {
    /// Starts a fresh session above the pad.
    #[must_use]
    pub fn new(seed: u32) -> Self {
        let mut s = Self {
            rng: Rng::new(seed),
            pad_x: (crate::WIDTH as i32 - PAD_W) / 2,
            x: ((crate::WIDTH as i32 - CRAFT_W) / 2) * SCALE,
            y: START_Y * SCALE,
            vx: 0,
            vy: 0,
            angle: 0,
            thrust_ms: 0,
            acc: 0,
            tally: 0,
            over: false,
        };
        s.round();
        s
    }

    /// A new round: the pad somewhere along the ground, the craft at rest at the top, upright.
    fn round(&mut self) {
        let span = (RIGHT - LEFT - PAD_W - 16) as u32;
        self.pad_x = LEFT + 8 + self.rng.below(span) as i32;
        self.x = ((crate::WIDTH as i32 - CRAFT_W) / 2) * SCALE;
        self.y = START_Y * SCALE;
        self.vx = 0;
        self.vy = 0;
        self.angle = 0;
        self.thrust_ms = 0;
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
            Input::WheelLeft => self.angle = (self.angle + (ANGLES as u8 - 1)) % ANGLES as u8,
            Input::WheelRight => self.angle = (self.angle + 1) % ANGLES as u8,
            Input::ShortPress => self.thrust_ms = THRUST_MS,
            Input::Tick(_) => {}
        }
    }

    /// Advances time by `dt_ms`.
    pub fn tick(&mut self, dt_ms: u32) {
        if self.over {
            return;
        }
        self.acc += dt_ms.min(500);
        while self.acc >= FRAME_MS && !self.over {
            self.acc -= FRAME_MS;
            self.step();
        }
    }

    /// Draws the ground, pad and craft over the current canvas contents.
    pub fn draw(&self, canvas: &mut Canvas, _best: u32) {
        canvas.draw_encoded_u32((32, 18), 2, WHITE, &strings::TXT_10, self.tally);
        canvas.fill_rect(LEFT, GROUND_Y, RIGHT - LEFT, 2, GREY);
        canvas.fill_rect(self.pad_x, GROUND_Y, PAD_W, 4, GREEN);
        canvas.fill_rect(self.pad_x, GROUND_Y, 2, 4, CYAN);
        canvas.fill_rect(self.pad_x + PAD_W - 2, GROUND_Y, 2, 4, CYAN);
        let px = self.x / SCALE;
        let py = self.y / SCALE;
        let cx = px + CRAFT_W / 2;
        let cy = py + CRAFT_H / 2;
        canvas.fill_rect(px + 2, py + 2, 6, 6, WHITE);
        let a = usize::from(self.angle);
        let nx = cx + (SIN[a] * 7) / 1024;
        let ny = cy - (COS[a] * 7) / 1024;
        canvas.line(cx, cy, nx, ny, YELLOW);
        if self.thrust_ms > 0 {
            canvas.fill_rect(px + 3, py + CRAFT_H, 4, 3, ORANGE);
        }
    }

    fn step(&mut self) {
        if self.thrust_ms > 0 {
            let a = usize::from(self.angle);
            self.vx += (SIN[a] * THRUST_Q8) >> 10;
            self.vy -= (COS[a] * THRUST_Q8) >> 10;
            self.thrust_ms = self.thrust_ms.saturating_sub(FRAME_MS);
        }
        self.vy += GRAVITY_Q8;
        self.vx = self.vx.clamp(-VMAX_Q8, VMAX_Q8);
        self.vy = self.vy.clamp(-VMAX_Q8, VMAX_Q8);
        self.x += self.vx;
        self.y += self.vy;
        let min_x = LEFT * SCALE;
        let max_x = (RIGHT - CRAFT_W) * SCALE;
        if self.x < min_x {
            self.x = min_x;
            self.vx = 0;
        } else if self.x > max_x {
            self.x = max_x;
            self.vx = 0;
        }
        if self.y < CEILING * SCALE {
            self.y = CEILING * SCALE;
            self.vy = self.vy.max(0);
        }
        let ground = GROUND_Y * SCALE;
        if self.y + CRAFT_H * SCALE >= ground {
            self.y = ground - CRAFT_H * SCALE;
            let center = self.x + (CRAFT_W * SCALE) / 2;
            let on_pad = (self.pad_x * SCALE..=(self.pad_x + PAD_W) * SCALE).contains(&center);
            let upright = self.angle == 0;
            let soft = self.vy.abs() <= SAFE_VY_Q8 && self.vx.abs() <= SAFE_VX_Q8;
            if on_pad && upright && soft {
                self.tally += LAND_TALLY;
                self.round();
            } else {
                self.over = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::PIXELS;

    #[test]
    fn rotation_steps_by_fifteen_degrees_and_wraps() {
        let mut d = Descent::new(1);
        assert_eq!(d.angle, 0);
        d.input(Input::WheelRight);
        assert_eq!(d.angle, 1);
        d.input(Input::WheelLeft);
        assert_eq!(d.angle, 0);
        d.input(Input::WheelLeft);
        assert_eq!(d.angle, 23);
        for _ in 0..23 {
            d.input(Input::WheelRight);
        }
        assert_eq!(d.angle, 22);
    }

    #[test]
    fn gravity_pulls_down_and_thrust_pushes_up() {
        let mut plain = Descent::new(1);
        plain.tick(FRAME_MS);
        assert!(plain.vy > 0);
        assert!(plain.y > START_Y * SCALE);

        let mut thrust = Descent::new(1);
        thrust.input(Input::ShortPress);
        thrust.tick(FRAME_MS);
        assert!(thrust.vy < plain.vy);
        assert!(thrust.vy < 0);
        assert!(thrust.y < plain.y);
    }

    #[test]
    fn thrust_burns_for_a_bounded_time_and_respects_angle() {
        let mut d = Descent::new(1);
        d.angle = 6;
        d.input(Input::ShortPress);
        d.tick(FRAME_MS);
        assert!(d.vx > 0);
        for _ in 0..10 {
            d.tick(FRAME_MS);
        }
        assert_eq!(d.thrust_ms, 0);
    }

    #[test]
    fn safe_landing_on_pad_tallies_and_starts_the_next_round() {
        let mut d = Descent::new(1);
        d.x = (d.pad_x + PAD_W / 2 - CRAFT_W / 2) * SCALE;
        d.y = (GROUND_Y - CRAFT_H) * SCALE - 10;
        d.vy = 50;
        d.vx = 0;
        d.angle = 0;
        d.acc = 0;
        d.tick(FRAME_MS);
        assert!(!d.over);
        assert_eq!(d.tally, LAND_TALLY);
        assert_eq!((d.y, d.vx, d.vy), (START_Y * SCALE, 0, 0));
        assert!(d.pad_x >= LEFT && d.pad_x + PAD_W <= RIGHT);
    }

    #[test]
    fn ceiling_and_side_walls_hold_the_craft() {
        let mut d = Descent::new(1);
        d.y = CEILING * SCALE;
        d.vy = -VMAX_Q8;
        d.x = LEFT * SCALE;
        d.vx = -VMAX_Q8;
        d.tick(FRAME_MS);
        assert_eq!((d.x, d.y), (LEFT * SCALE, CEILING * SCALE));
        assert!(d.vy >= 0);
    }

    #[test]
    fn fault_off_pad_or_too_fast_tallies_zero() {
        let mut off = Descent::new(1);
        off.x = if off.pad_x > LEFT + CRAFT_W {
            LEFT * SCALE
        } else {
            (RIGHT - CRAFT_W) * SCALE
        };
        off.y = (GROUND_Y - CRAFT_H) * SCALE - 10;
        off.vy = 50;
        off.tick(FRAME_MS);
        assert!(off.over);
        assert_eq!(off.tally, 0);

        let mut fast = Descent::new(1);
        fast.x = (fast.pad_x + PAD_W / 2 - CRAFT_W / 2) * SCALE;
        fast.y = (GROUND_Y - CRAFT_H) * SCALE - 10;
        fast.vy = 400;
        fast.tick(FRAME_MS);
        assert!(fast.over);
        assert_eq!(fast.tally, 0);

        let mut tilted = Descent::new(1);
        tilted.x = (tilted.pad_x + PAD_W / 2 - CRAFT_W / 2) * SCALE;
        tilted.y = (GROUND_Y - CRAFT_H) * SCALE - 10;
        tilted.vy = 50;
        tilted.angle = 1;
        tilted.tick(FRAME_MS);
        assert!(tilted.over);
        assert_eq!(tilted.tally, 0);
    }

    #[test]
    fn draws_into_framebuffer() {
        let mut fb = [0u8; PIXELS];
        let shown = [0u8; PIXELS];
        let d = Descent::new(1);
        let dirty = {
            let mut c = Canvas::new(&mut fb, &shown).unwrap();
            d.draw(&mut c, 0);
            c.finish()
        };
        assert!(fb.iter().any(|&p| p != 0));
        assert!(!dirty.is_empty());
    }
}
