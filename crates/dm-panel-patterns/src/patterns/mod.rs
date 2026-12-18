//! Self-contained pattern state machines.
//!
//! Each pattern is a small deterministic state machine driven by [`crate::Input`] events and
//! time steps, drawing into a [`crate::Canvas`]. None of them allocates.

pub mod blocks;
pub mod bricks;
pub mod descent;
pub mod glide;
pub mod rally;
pub mod swarm;
pub mod trail;

pub use blocks::Blocks;
pub use bricks::Bricks;
pub use descent::Descent;
pub use glide::Glide;
pub use rally::Rally;
pub use swarm::Swarm;
pub use trail::Trail;

/// The identifiers of the available patterns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatternId {
    /// Falling block stack.
    Blocks,
    /// Two paddles and a bouncing ball.
    Rally,
    /// Growing trail on a grid.
    Trail,
    /// Brick wall and a paddle.
    Bricks,
    /// Descending formation of targets.
    Swarm,
    /// Rotating craft with thrust against gravity.
    Descent,
    /// Side-scrolling gap runner.
    Glide,
}

/// Number of patterns.
pub const PATTERN_COUNT: usize = 7;

impl PatternId {
    /// The pattern at menu index `index` (`0..PATTERN_COUNT`), if any.
    #[must_use]
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Blocks),
            1 => Some(Self::Rally),
            2 => Some(Self::Trail),
            3 => Some(Self::Bricks),
            4 => Some(Self::Swarm),
            5 => Some(Self::Descent),
            6 => Some(Self::Glide),
            _ => None,
        }
    }

    /// The menu index of this pattern.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Blocks => 0,
            Self::Rally => 1,
            Self::Trail => 2,
            Self::Bricks => 3,
            Self::Swarm => 4,
            Self::Descent => 5,
            Self::Glide => 6,
        }
    }
}

/// A small deterministic xorshift generator seeded by the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rng {
    state: u32,
}

impl Rng {
    /// A generator seeded with `seed` (zero is replaced by a fixed non-zero seed).
    #[must_use]
    pub const fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0x1234_5678 } else { seed },
        }
    }

    /// Advances the generator and returns the next 32-bit value.
    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        x
    }

    /// A value in `0..bound` (`bound` must be non-zero).
    pub(crate) fn below(&mut self, bound: u32) -> u32 {
        self.next_u32() % bound
    }
}
