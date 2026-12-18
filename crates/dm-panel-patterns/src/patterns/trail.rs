//! Growing trail on a grid.
//!
//! Wheel detents queue relative turns (at most two), the trail advances one cell per step and
//! grows by one cell with every token taken. A short press pauses or resumes the run.

use crate::Input;
use crate::frames::{BLACK, CYAN, Canvas, GREEN, GREY, RED, WHITE};
use crate::patterns::Rng;
use crate::strings;

/// Grid width in cells.
pub const COLS: usize = 28;
/// Grid height in cells.
pub const ROWS: usize = 18;
/// Largest possible trail length in cells.
pub const MAX_LEN: usize = COLS * ROWS;

const CELL: i32 = 8;
const FX: i32 = 36;
const FY: i32 = 72;
const START_MS: u32 = 220;
const MIN_MS: u32 = 150;
const RAMP_MS: u32 = 10;
const MAX_TURNS: usize = 2;
const BEAD_NONE: u16 = 0xFFFF;
const START_HEAD: u16 = (9 * COLS + 14) as u16;

/// Step interval in milliseconds for a trail of `len` cells.
///
/// Starts at 220 ms for the initial length of three, shortens by 10 ms per cell taken and is
/// floored at 150 ms from length ten on.
#[must_use]
pub fn step_interval_ms(len: u16) -> u32 {
    let extra = u32::from(len.saturating_sub(3));
    START_MS.saturating_sub(extra * RAMP_MS).max(MIN_MS)
}

/// The trail-and-token pattern.
pub struct Trail {
    rng: Rng,
    body: [u16; MAX_LEN],
    len: u16,
    dir: u8,
    turn: [u8; MAX_TURNS],
    turn_n: u8,
    bead: u16,
    tally: u32,
    acc: u32,
    paused: bool,
    over: bool,
}

impl Trail {
    /// Starts a fresh session.
    #[must_use]
    pub fn new(seed: u32) -> Self {
        let mut s = Self {
            rng: Rng::new(seed),
            body: [0; MAX_LEN],
            len: 3,
            dir: 1,
            turn: [0; MAX_TURNS],
            turn_n: 0,
            bead: BEAD_NONE,
            tally: 0,
            acc: 0,
            paused: false,
            over: false,
        };
        s.body[0] = START_HEAD;
        s.body[1] = START_HEAD - 1;
        s.body[2] = START_HEAD - 2;
        s.bead = s.find_bead();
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

    /// Whether the run is paused.
    #[must_use]
    pub const fn paused(&self) -> bool {
        self.paused
    }

    /// Number of queued turns.
    #[must_use]
    pub const fn queued_turns(&self) -> u8 {
        self.turn_n
    }

    /// Applies an input event.
    pub fn input(&mut self, input: Input) {
        if self.over {
            return;
        }
        match input {
            Input::WheelLeft => self.queue_turn(-1),
            Input::WheelRight => self.queue_turn(1),
            Input::ShortPress => {
                self.paused = !self.paused;
                self.acc = 0;
            }
            Input::Tick(_) => {}
        }
    }

    /// Advances time by `dt_ms`.
    pub fn tick(&mut self, dt_ms: u32) {
        if self.over || self.paused {
            return;
        }
        self.acc += dt_ms.min(500);
        let mut step = step_interval_ms(self.len);
        while self.acc >= step && !self.over {
            self.acc -= step;
            self.step_once();
            step = step_interval_ms(self.len);
        }
    }

    /// Draws the grid and trail over the current canvas contents.
    pub fn draw(&self, canvas: &mut Canvas, best: u32) {
        canvas.draw_encoded_u32((24, 24), 2, WHITE, &strings::TXT_10, self.tally);
        canvas.draw_encoded_u32_right(
            crate::WIDTH as i32 - 24,
            24,
            2,
            WHITE,
            &strings::TXT_11,
            best,
        );
        canvas.fill_rect(24, 48, 248, 1, GREY);
        canvas.rect_outline(
            FX - 1,
            FY - 1,
            COLS as i32 * CELL + 2,
            ROWS as i32 * CELL + 2,
            GREY,
        );
        if self.bead != BEAD_NONE && usize::from(self.bead) < MAX_LEN {
            let cx = FX + i32::from(self.bead % COLS as u16) * CELL;
            let cy = FY + i32::from(self.bead / COLS as u16) * CELL;
            canvas.fill_rect(cx, cy, CELL, CELL, RED);
        }
        for i in (0..usize::from(self.len)).rev() {
            let cur = self.body[i];
            let nx = i32::from(cur % COLS as u16) * CELL;
            let ny = i32::from(cur / COLS as u16) * CELL;
            canvas.fill_rect(
                FX + nx,
                FY + ny,
                CELL,
                CELL,
                if i == 0 { CYAN } else { GREEN },
            );
        }
        if self.turn_n != 0 && !self.paused && !self.over {
            let (dx, dy) = [(3, 0), (6, 3), (3, 6), (0, 3)][usize::from(self.turn[0])];
            let x = FX + i32::from(self.body[0] % COLS as u16) * CELL;
            let y = FY + i32::from(self.body[0] / COLS as u16) * CELL;
            canvas.fill_rect(x + dx, y + dy, 2, 2, WHITE);
        }
        if self.paused && !self.over {
            canvas.fill_rect(68, 92, 160, 56, BLACK);
            canvas.rect_outline(68, 92, 160, 56, GREY);
            canvas.draw_encoded_center(108, 3, WHITE, &strings::TXT_16);
        }
    }

    fn occupied(&self, cell: u16) -> bool {
        self.body[..usize::from(self.len)].contains(&cell)
    }

    fn find_bead(&mut self) -> u16 {
        let start = self.rng.below(MAX_LEN as u32);
        for k in 0..MAX_LEN as u32 {
            let cell = ((start + k) % MAX_LEN as u32) as u16;
            if !self.occupied(cell) {
                return cell;
            }
        }
        BEAD_NONE
    }

    fn queue_turn(&mut self, delta: i32) {
        if usize::from(self.turn_n) >= MAX_TURNS {
            return;
        }
        let base = if self.turn_n != 0 {
            self.turn[usize::from(self.turn_n - 1)]
        } else {
            self.dir
        };
        let nd = (base + if delta > 0 { 1 } else { 3 }) & 3;
        self.turn[usize::from(self.turn_n)] = nd;
        self.turn_n += 1;
    }

    fn step_once(&mut self) {
        if self.turn_n != 0 {
            self.dir = self.turn[0];
            for i in 1..usize::from(self.turn_n) {
                self.turn[i - 1] = self.turn[i];
            }
            self.turn_n -= 1;
        }
        let head = self.body[0];
        let col = i32::from(head % COLS as u16);
        let row = i32::from(head / COLS as u16);
        let (dx, dy) = match self.dir {
            0 => (0, -1),
            1 => (1, 0),
            2 => (0, 1),
            _ => (-1, 0),
        };
        let nc = col + dx;
        let nr = row + dy;
        if !(0..COLS as i32).contains(&nc) || !(0..ROWS as i32).contains(&nr) {
            self.over = true;
            return;
        }
        let next = (nr * COLS as i32 + nc) as u16;
        let grow = next == self.bead;
        let limit = if grow { self.len } else { self.len - 1 };
        for i in 0..usize::from(limit) {
            if self.body[i] == next {
                self.over = true;
                return;
            }
        }
        if grow {
            if self.len >= MAX_LEN as u16 {
                self.over = true;
                return;
            }
            let n = usize::from(self.len);
            for i in (1..=n).rev() {
                self.body[i] = self.body[i - 1];
            }
            self.body[0] = next;
            self.len += 1;
            self.tally += 10;
            self.bead = self.find_bead();
            if self.bead == BEAD_NONE {
                self.over = true;
            }
        } else {
            let n = usize::from(self.len);
            for i in (1..n).rev() {
                self.body[i] = self.body[i - 1];
            }
            self.body[0] = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::PIXELS;

    #[test]
    fn step_intervals() {
        assert_eq!(step_interval_ms(3), 220);
        assert_eq!(step_interval_ms(4), 210);
        assert_eq!(step_interval_ms(9), 160);
        assert_eq!(step_interval_ms(10), 150);
        assert_eq!(step_interval_ms(50), 150);
    }

    #[test]
    fn turn_queue_keeps_two() {
        let mut t = Trail::new(0x1234_5678);
        t.input(Input::WheelLeft);
        assert_eq!((t.turn_n, t.turn[0]), (1, 0));
        t.input(Input::WheelLeft);
        assert_eq!((t.turn_n, t.turn[1]), (2, 3));
        t.input(Input::WheelRight);
        assert_eq!((t.turn_n, t.turn[0], t.turn[1]), (2, 0, 3));
        t.input(Input::WheelRight);
        assert_eq!((t.turn_n, t.turn[0], t.turn[1]), (2, 0, 3));
    }

    #[test]
    fn first_step_waits_for_interval() {
        let mut t = Trail::new(1);
        let head = t.body[0];
        t.tick(219);
        assert_eq!(t.body[0], head);
        t.tick(1);
        assert_ne!(t.body[0], head);
    }

    #[test]
    fn taking_grows_tallies_and_speeds_up() {
        let mut t = Trail::new(0x1234_5678);
        let head = t.body[0];
        t.turn_n = 0;
        t.dir = 1;
        t.bead = head + 1;
        t.tick(220);
        assert_eq!(t.body[0], head + 1);
        assert_eq!((t.len, t.tally), (4, 10));
        assert_ne!(t.bead, t.body[0]);
        assert!(usize::from(t.bead) < MAX_LEN);
        let head = t.body[0];
        t.bead = head + 1;
        t.tick(209);
        assert_eq!(t.body[0], head);
        t.tick(1);
        assert_eq!(t.body[0], head + 1);
    }

    #[test]
    fn pause_freezes_motion_but_queue_still_works() {
        let mut t = Trail::new(1);
        let before = t.body[0];
        t.input(Input::ShortPress);
        assert!(t.paused);
        t.input(Input::WheelRight);
        assert_eq!(t.turn_n, 1);
        t.tick(2000);
        assert_eq!(t.body[0], before);
        t.input(Input::ShortPress);
        assert!(!t.paused);
        t.tick(220);
        assert_ne!(t.body[0], before);
    }

    #[test]
    fn wall_and_self_collision_end_session() {
        let mut t = Trail::new(1);
        t.dir = 1;
        t.turn_n = 0;
        let edge = (9 * COLS + COLS - 1) as u16;
        t.body[0] = edge;
        t.body[1] = edge - 1;
        t.body[2] = edge - 2;
        t.tick(220);
        assert!(t.over);

        let mut c = Trail::new(1);
        c.dir = 2;
        c.turn_n = 0;
        c.len = 4;
        let h = (10 * COLS + 16) as u16;
        c.body[0] = h;
        c.body[1] = h - 1;
        c.body[2] = h + COLS as u16;
        c.body[3] = h + COLS as u16 - 1;
        c.bead = 0;
        c.tick(210);
        assert!(c.over);
    }

    #[test]
    fn draws_into_framebuffer() {
        let mut fb = [0u8; PIXELS];
        let shown = [0u8; PIXELS];
        let t = Trail::new(1);
        let dirty = {
            let mut cv = Canvas::new(&mut fb, &shown).unwrap();
            t.draw(&mut cv, 0);
            cv.finish()
        };
        assert!(fb.iter().any(|&p| p != 0));
        assert!(!dirty.is_empty());
    }
}
