//! Full-screen panel sequences (`dm-panel-patterns`, the crate the XIAO test console sends over
//! the display protocol) drawn on the LCD by the UI task while it runs them instead of its pages.
//!
//! The sequence renders into a palette-indexed frame (PSRAM, taken once and kept), compares it
//! with the one shown and only the changed rectangles go to the panel, in wire order, straight
//! from the [`Frame`] (whose other rows are left alone: the UI sends its whole picture again when
//! the sequence ends). The wheel's detents and the click are its input; a long press goes back
//! from the menu or opens the pause overlay (Resume / Quit) during playback.

use dm_core::ui::Ev;
use dm_panel_patterns::{Canvas, Input, PALETTE_ENTRIES, PIXELS, Panel, palette_rgb};

use crate::display::{Display, Error, Frame, Rect, WIDTH};

/// The sequence's frame interval (30 Hz).
pub const FRAME_MS: u64 = 33;

/// The palette in the panel's wire order.
fn wire_palette() -> [u16; PALETTE_ENTRIES] {
    let mut lut = [0u16; PALETTE_ENTRIES];
    for (i, out) in lut.iter_mut().enumerate() {
        let [r, g, b] = palette_rgb(i as u8);
        *out = dm_core::display::rgb565(r, g, b).to_be();
    }
    lut
}

/// The two palette frames: drawn and shown.
pub struct Buffers {
    fb: &'static mut [u8],
    shown: &'static mut [u8],
}

impl Buffers {
    /// Takes them from PSRAM; `None` when it is used up.
    pub fn take() -> Option<Self> {
        Some(Self {
            fb: crate::psram::take(PIXELS, 0u8)?,
            shown: crate::psram::take(PIXELS, 0u8)?,
        })
    }
}

/// A running sequence.
pub struct Seq {
    panel: Panel,
    bufs: Buffers,
    lut: [u16; PALETTE_ENTRIES],
    last_ms: u64,
    /// The panel shows something else (a page): the first frame goes out whole.
    fresh: bool,
}

impl Seq {
    /// Starts at the sequence's menu; `radius` = the calibrated corner radius.
    pub fn new(bufs: Buffers, seed: u32, radius: i32, now_ms: u64) -> Self {
        let mut panel = Panel::new(seed);
        panel.set_corner_radius(radius);
        Self {
            panel,
            bufs,
            lut: wire_palette(),
            last_ms: now_ms,
            fresh: true,
        }
    }

    /// Gives the frames back for the next run.
    pub fn into_buffers(self) -> Buffers {
        self.bufs
    }

    /// Whether it has ended (Quit).
    pub fn done(&self) -> bool {
        self.panel.done()
    }

    /// Ends it.
    pub fn finish(&mut self) {
        self.panel.finish();
    }

    /// A wheel detent, a click, or a long press.
    pub fn event(&mut self, ev: Ev) {
        match ev {
            Ev::Cw => self.panel.input(Input::WheelRight),
            Ev::Ccw => self.panel.input(Input::WheelLeft),
            Ev::Click => self.panel.input(Input::ShortPress),
            Ev::Long => self.panel.back(),
        }
    }

    /// Advances time, renders and sends what changed.
    pub async fn frame(
        &mut self,
        now_ms: u64,
        display: &mut Display,
        frame: &mut Frame,
    ) -> Result<(u32, u32), Error> {
        let dt = now_ms.saturating_sub(self.last_ms).min(500) as u32;
        self.last_ms = now_ms;
        if dt > 0 {
            self.panel.input(Input::Tick(dt));
        }
        let Some(mut canvas) = Canvas::new(self.bufs.fb, self.bufs.shown) else {
            return Ok((0, 0));
        };
        self.panel.render(&mut canvas);
        let changed = canvas.finish();
        let whole = [dm_panel_patterns::Rect::new(
            0,
            0,
            WIDTH as i32,
            crate::display::HEIGHT as i32,
        )];
        let rects = if self.fresh {
            &whole[..]
        } else {
            changed.rects()
        };
        let (mut flushes, mut pixels) = (0, 0);
        for r in rects {
            let (x0, x1) = (r.x as usize, r.right() as usize);
            for y in r.y as usize..r.bottom() as usize {
                let row = y * WIDTH;
                for (out, &px) in frame.pixels_mut()[row + x0..row + x1]
                    .iter_mut()
                    .zip(&self.bufs.fb[row + x0..row + x1])
                {
                    *out = self.lut[usize::from(px).min(PALETTE_ENTRIES - 1)];
                }
                self.bufs.shown[row + x0..row + x1]
                    .copy_from_slice(&self.bufs.fb[row + x0..row + x1]);
            }
            let rect = Rect {
                x: r.x as u16,
                y: r.y as u16,
                w: r.w as u16,
                h: r.h as u16,
            };
            display.flush(frame, rect).await?;
            flushes += 1;
            pixels += r.w as u32 * r.h as u32;
        }
        self.fresh = false;
        Ok((flushes, pixels))
    }

    /// The picture as a screenshot (native-endian RGB565).
    pub fn screenshot(&self, dst: &mut [u16]) {
        for (out, &px) in dst.iter_mut().zip(self.bufs.fb.iter()) {
            *out = u16::from_be(self.lut[usize::from(px).min(PALETTE_ENTRIES - 1)]);
        }
    }
}
