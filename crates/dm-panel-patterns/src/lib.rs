//! Panel test patterns for a 296 x 240 palette-indexed display.
//!
//! The crate is pure `no_std` with no allocation and no hardware access. Hosts supply the
//! framebuffer and the previously shown frame; after rendering they get back the change
//! rectangles so only changed areas have to be transmitted. Input arrives as whole wheel
//! detents, short presses and millisecond ticks; long presses stay with the host, which either
//! leaves the view or calls [`Panel::pause`] for the shared Resume / Quit overlay.
//!
//! * [`frames`]: palette, [`Canvas`], [`DirtyRects`], [`Rect`], text and the rounded cut-out.
//! * [`patterns`]: the individual pattern state machines.
//! * [`sequences`]: [`Selector`] and [`Panel`], the menu and pattern driver.
//!
//! ```text
//! let mut frame = [0u8; PIXELS];
//! let mut shown = [0u8; PIXELS];
//! let mut panel = Panel::new(seed);
//! panel.input(Input::Tick(33));
//! let mut canvas = Canvas::new(&mut frame, &shown).unwrap();
//! panel.render(&mut canvas);
//! let dirty = canvas.finish();
//! // Transmit the pixels inside dirty.rects() from `frame`, then update `shown`.
//! ```

#![no_std]
#![allow(clippy::many_single_char_names)]
#![cfg_attr(test, allow(clippy::large_stack_arrays))]

pub mod frames;
pub mod patterns;
pub mod sequences;
mod strings;

/// An input event from the host.
///
/// Long presses are reserved for the host (exit or pause) and never delivered here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// One wheel detent counter-clockwise (a whole step).
    WheelLeft,
    /// One wheel detent clockwise (a whole step).
    WheelRight,
    /// A short press of the button.
    ShortPress,
    /// Elapsed time since the previous tick, in milliseconds.
    Tick(u32),
}

pub use frames::{
    BLACK, BLUE, CORNER_RADIUS, CYAN, Canvas, DirtyRects, GREEN, GREY, HEIGHT, MAGENTA,
    MAX_DIRTY_RECTS, ORANGE, PALETTE, PALETTE_ENTRIES, PIXELS, RED, Rect, SAFE_RADIUS, WHITE,
    WIDTH, YELLOW, inside_cutout, palette_rgb,
};
pub use patterns::{PATTERN_COUNT, PatternId, Rng};
pub use sequences::{Entry, Panel, Selector};
