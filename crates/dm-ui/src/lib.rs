//! Display UI of the XIAO Debug Mate firmware: Montserrat fonts, text rendering and the
//! pages of `main/ui.c` drawn into an RGB565 framebuffer. Pure `no_std`, no allocation, no
//! hardware access; it is host-tested and the display driver in `dm-fw` only has to ship the
//! finished frame.
//!
//! * [`fonts`]: the generated Montserrat 14/20/28/48 tables (`tools/gen_rust_fonts.py`) and [`Font`].
//! * [`fb`]: [`Canvas`], a 296 x 240 RGB565 framebuffer view with clipping.
//! * [`text`]: [`text::draw_text`] / [`text::draw_text_aligned`], 4 bpp alpha-blended glyphs.
//! * [`draw`]: rounded boxes, lines, icons, colors and LVGL-like labels: the primitives of the look.
//! * [`model`]: [`Model`], the data the pages show, filled by the firmware.
//! * [`pages`]: one module per screen; [`render`] is the entry point.
//!
//! ```text
//! let mut frame = [0u16; WIDTH * HEIGHT];
//! let mut canvas = Canvas::screen(&mut frame).unwrap();
//! dm_ui::render(&ui, &model, &mut canvas);   // ui: dm_core::ui::Ui, model: dm_ui::Model
//! ```
#![no_std]
#![allow(clippy::many_single_char_names)] // geometry code: x, y, w, h, r

pub mod draw;
pub mod fb;
pub mod fonts;
pub mod model;
pub mod pages;
pub mod text;

pub use fb::{Canvas, HEIGHT, Rect, WIDTH, rgb565};
pub use fonts::{Font, Glyph};
pub use model::Model;
pub use text::Align;

use dm_core::ui::{Page, Ui};

/// Draws the whole screen for the navigation state `ui` and the data `model`: the calibration
/// pattern while `model.pattern` is set, else the splash while `model.splash` is set, else the
/// current page; then the enclosure's corner mask (`model.corner_r`; the pattern is drawn above
/// it, so it gets none). Same as [`render_with_frame`] without a frame from the board.
pub fn render(ui: &Ui, model: &Model, canvas: &mut Canvas) {
    render_with_frame(ui, model, canvas, None);
}

/// Like [`render`]; `frame` is the newest picture the board sent in the Mate display protocol,
/// shown by the port page's display view (without one it says "no frames at <baud> Bd"). The
/// picture is drawn before the corner mask, so the mask covers it like the C overlay does.
pub fn render_with_frame(
    ui: &Ui,
    model: &Model,
    canvas: &mut Canvas,
    frame: Option<&dyn pages::dispview::FrameSource>,
) {
    if let Some(p) = model.pattern {
        pages::pattern::draw(canvas, p.radius, p.inset);
        return;
    }
    if let Some(s) = model.splash {
        pages::splash::draw(canvas, model.version.as_str(), s.points);
    } else {
        match ui.page {
            Page::Menu => pages::menu::draw(ui, model, canvas),
            Page::Power => pages::power::draw(ui, model, canvas),
            Page::Port => pages::port::draw(ui, model, canvas, frame),
            Page::Board => pages::board::draw(ui, model, canvas),
        }
    }
    if model.corner_r > 0 {
        draw::corner_mask(canvas, model.corner_r);
    }
    // the Settings list's corner radius row: the calibration frame over the page (and the mask)
    if model.splash.is_none() && ui.corner_editing() {
        pages::pattern::draw_frame(canvas, i32::from(ui.corner_r), 0);
    }
}
