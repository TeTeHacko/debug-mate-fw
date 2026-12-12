//! The pages: one module per screen of `ui.c`. Each `draw` function paints its whole screen
//! (background included) from the navigation state and the [`crate::Model`]; the corner mask is
//! applied by [`crate::render`] afterwards. A page that is not ported yet draws [`placeholder`].
//!
//! To add a page: write `pages/<name>.rs` with `pub fn draw(ui, model, canvas)`, then replace
//! its [`placeholder`] arm in `crate::render`.

pub mod board;
pub mod dispview;
pub mod menu;
pub mod pattern;
pub mod placeholder;
pub mod port;
pub mod power;
pub mod settings;
pub mod splash;
pub mod util;
