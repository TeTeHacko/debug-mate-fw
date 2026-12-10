//! The README's screenshots drawn by the firmware's UI code on the host, from the data a real Mate
//! showed (`tools/screens.py capture` on branch main took the screenshots and the data, `tools/screens.py
//! rust` wrote `data.rs`). Every release renders them, so the README always shows the latest UI.
//!
//! ```text
//! cargo run -p dm-ui --example screens -- OUT_DIR     # OUT_DIR/<name>.png at 2× (592×480), like dmctl screenshot
//! ```
#![allow(
    missing_docs,
    clippy::cast_possible_truncation,
    clippy::unreadable_literal,
    clippy::too_many_lines,
    clippy::field_reassign_with_default,
    clippy::many_single_char_names
)]

mod data;

use std::path::Path;

use dm_core::uartlog::{LINE_MAX, Line};
use dm_ui::{Canvas, HEIGHT, WIDTH, render};

/// A scrollback line (`data.rs`): its time, flags and text.
fn line(t_ms: u32, flags: u8, text: &str) -> Line {
    let mut l = Line::EMPTY;
    let b = text.as_bytes();
    let n = b.len().min(LINE_MAX);
    l.text[..n].copy_from_slice(&b[..n]);
    l.len = n as u8;
    l.t_ms = t_ms;
    l.flags = flags;
    l
}

/// The display's RGB565 at 2×, nearest neighbour (`dmctl screenshot`).
fn write_png(path: &Path, px: &[u16]) {
    let (w, h) = (WIDTH * 2, HEIGHT * 2);
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let p = px[(y / 2) * WIDTH + x / 2];
            let (r, g, b) = (p >> 11 & 0x1F, p >> 5 & 0x3F, p & 0x1F);
            // the same expansion as tools/screens.py (and dmctl): v * 255 / max
            rgb.extend([
                (u32::from(r) * 255 / 31) as u8,
                (u32::from(g) * 255 / 63) as u8,
                (u32::from(b) * 255 / 31) as u8,
            ]);
        }
    }
    let file = std::fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut wr| wr.write_image_data(&rgb))
        .expect("write png");
}

fn main() {
    let out = std::env::args().nth(1).expect("usage: screens OUT_DIR");
    std::fs::create_dir_all(&out).expect("out dir");
    let mut px = vec![0u16; WIDTH * HEIGHT];
    for (name, ui, model) in data::screens() {
        px.fill(0);
        let mut c = Canvas::screen(&mut px).expect("screen buffer");
        render(&ui, &model, &mut c);
        write_png(&Path::new(&out).join(format!("{name}.png")), c.pixels());
        println!("{out}/{name}.png");
    }
}
