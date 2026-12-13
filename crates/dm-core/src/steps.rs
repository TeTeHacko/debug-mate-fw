//! A setup in steps with undo, and the state of the port sampler built with it.
//!
//! The sampler's setup acquires several things one after the other (a ring, a queue, a DMA
//! channel, a clock, …). When step `k` fails, the `k` steps before it must be given back, newest
//! first, so that a later attempt starts from nothing — a failure halfway used to leave
//! everything held and every retry took it all again.

/// Runs `step(0)`, `step(1)`, … `step(n - 1)` until one fails (returns false). Then `undo(k - 1)`
/// … `undo(0)` run (only the steps that succeeded, newest first) and the failed step's index is
/// the error. The failed step itself is not undone: it cleans up after itself.
///
/// # Errors
/// The index of the step that failed and its error.
pub fn run<E>(
    n: usize,
    mut step: impl FnMut(usize) -> Result<(), E>,
    mut undo: impl FnMut(usize),
) -> Result<(), (usize, E)> {
    for k in 0..n {
        if let Err(e) = step(k) {
            for j in (0..k).rev() {
                undo(j);
            }
            return Err((k, e));
        }
    }
    Ok(())
}

/// What the port sampler (the I²C sniffer and the logic analyzer share it) is doing; the wire
/// value is the byte the host reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum SamplerState {
    /// Not sampling: nothing wanted, or not started yet.
    #[default]
    Stopped = 0,
    /// Sampling.
    Running = 1,
    /// Its setup failed: nothing samples; arming the analyzer is refused.
    Failed = 2,
}

impl SamplerState {
    /// From the wire byte (unknown values read as [`Failed`](Self::Failed): not usable).
    #[must_use]
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Stopped,
            1 => Self::Running,
            _ => Self::Failed,
        }
    }
}
