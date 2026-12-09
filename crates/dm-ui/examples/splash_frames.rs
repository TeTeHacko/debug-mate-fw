//! The boot splash as the firmware draws it, frame by frame, into PNGs — for an animated GIF of it
//! (docs / wiki). Same timing as `dm-fw`'s UI task: the trace draws itself over the first 60 % of
//! `SPLASH_MS` in 30 ms steps, then the finished picture stays; the enclosure's corner mask on.
//!
//! ```text
//! cargo run -p dm-ui --example splash_frames -- OUT_DIR [VERSION]
//! cd OUT_DIR && magick f*.png hold.png -append -unique-colors pal.png
//! magick -delay 3 -loop 0 f*.png -delay 150 hold.png -filter point -resize 200% \
//!     -dither None -remap pal.png -layers OptimizeFrame splash.gif
//! ```
//!
//! The frames' own palette (~120 colours, fits a GIF exactly) and `OptimizeFrame` (crops only):
//! `-layers Optimize` re-quantized for transparency and the black background came out #000408.
#![allow(missing_docs, clippy::cast_possible_truncation)]

use std::path::Path;

use dm_core::ui::Ui;
use dm_ui::model::Splash;
use dm_ui::pages::splash::TRACE_POINTS;
use dm_ui::{Canvas, HEIGHT, Model, WIDTH, render};

/// `dm-fw` `ui.rs`: the splash's length and the draw step.
const SPLASH_MS: u64 = 1200;
const STEP_MS: u64 = 30;
/// The calibrated corner radius of the owner's unit (`dmctl corner`).
const CORNER_R: i32 = 80;

fn write_png(path: &Path, px: &[u16]) {
    let mut rgb = Vec::with_capacity(px.len() * 3);
    for &p in px {
        let (r, g, b) = (p >> 11 & 0x1F, p >> 5 & 0x3F, p & 0x1F);
        rgb.extend([
            (r << 3 | r >> 2) as u8,
            (g << 2 | g >> 4) as u8,
            (b << 3 | b >> 2) as u8,
        ]);
    }
    let file = std::fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), WIDTH as u32, HEIGHT as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(&rgb))
        .expect("write png");
}

fn main() {
    let mut args = std::env::args().skip(1);
    let out = args.next().expect("usage: splash_frames OUT_DIR [VERSION]");
    let version = args.next().unwrap_or_else(|| "v0.3.4".into());
    std::fs::create_dir_all(&out).expect("out dir");
    let ui = Ui::new();
    let mut m = Model::new();
    m.corner_r = CORNER_R;
    m.version = dm_core::target::FixedStr::from_bytes(version.as_bytes());
    let mut px = vec![0u16; WIDTH * HEIGHT];
    let mut frame = |points: usize, name: &str| {
        m.splash = Some(Splash { points });
        let mut c = Canvas::screen(&mut px).expect("screen buffer");
        render(&ui, &m, &mut c);
        write_png(&Path::new(&out).join(name), &px);
    };
    let mut n = 0;
    let mut ms = 0;
    while ms * 100 < SPLASH_MS * 60 {
        let drawn = (ms * 100 / (SPLASH_MS * 60 / 100)).min(100) as usize;
        frame(
            (2 + (TRACE_POINTS - 2) * drawn / 100).min(TRACE_POINTS),
            &format!("f{n:03}.png"),
        );
        n += 1;
        ms += STEP_MS;
    }
    frame(TRACE_POINTS, "hold.png");
    println!("{n} frames + hold.png in {out}");
}
